//! Offline PR:BF2 1 m building/structure Digital Surface Model (`.prdsm`) extractor.
//!
//! Reads PR:BF2 v1.9.0.1 global server zips (`objects_common_server.zip`,
//! `objects_statics_server.zip`), per-map `objects_server.zip`, and confined
//! `serverarchives.con` mounts, rasterizes man-made structures (`col2` primary
//! with blacklisted `col0` fallback) using exact DirectX 9 `ZXY (+yaw,+pitch,+roll)`
//! transforms and conservative triangle + supercover edge coverage, subtracts
//! water-floored bare `Heightmap` elevations, and encodes sparse `32x32` `.prdsm`
//! sidecars (`>= 1.5 m` AGL, `0.5 m` height step).

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use pr_assets::encode_dsm;
use pr_core::{DsmGrid, DsmTile, Heightmap, MapCatalog, MapInfo, DSM_TILE_CELLS, DSM_TILE_DIM};
use zip::ZipArchive;

use crate::colmesh::{parse_colmesh, ColMesh};
use crate::dod::{
    bf2_active_lines, parse_vec3_slash, read_zip_bytes_capped, read_zip_entry_capped,
    read_zip_text_capped, MAX_ZIP_ENTRY_BYTES,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

pub(crate) const MAX_SERVERARCHIVE_MOUNTS: usize = 16;
pub(crate) const MAX_TEMPLATE_DEPTH: usize = 16;
pub(crate) const MAX_INSTANCES_PER_PLACEMENT: usize = 4096;
const MIN_AGL_M: f64 = 1.5;
const HEIGHT_STEP_M: f64 = 0.5;
const MAX_AGL_M: f64 = 127.5;

#[derive(Debug, Clone)]
pub(crate) struct ChildRef {
    pub(crate) template: String,
    pub(crate) pos: [f64; 3],
    pub(crate) rot: [f64; 3],
}

#[derive(Debug, Clone, Default)]
pub(crate) struct TemplateDef {
    pub(crate) source_path: String,
    pub(crate) collision_mesh: Option<String>,
    pub(crate) geometry: Option<String>,
    pub(crate) collision_part: Option<usize>,
    pub(crate) children: Vec<ChildRef>,
}

#[derive(Debug, Clone)]
pub(crate) struct MeshEntry {
    pub(crate) archive_idx: usize,
    pub(crate) entry_name: String,
    pub(crate) norm_path: String,
}

#[derive(Debug, Clone)]
pub(crate) struct Placement {
    pub(crate) template: String,
    pub(crate) pos: [f64; 3],
    pub(crate) rot: [f64; 3],
    pub(crate) is_overgrowth: bool,
    pub(crate) disable_children: bool,
}

#[derive(Default)]
pub(crate) struct AssetIndex {
    pub(crate) archives: Vec<PathBuf>,
    pub(crate) templates: HashMap<String, TemplateDef>,
    pub(crate) meshes_by_path: HashMap<String, MeshEntry>,
    pub(crate) meshes_by_stem: HashMap<String, Vec<MeshEntry>>,
}

pub(crate) struct MeshCache {
    loaded: HashMap<(usize, String), Option<Arc<ColMesh>>>,
}

impl MeshCache {
    pub(crate) fn new() -> Self {
        Self {
            loaded: HashMap::new(),
        }
    }

    pub(crate) fn get_or_load(
        &mut self,
        archives: &[PathBuf],
        opened: &mut HashMap<usize, ZipArchive<BufReader<File>>>,
        entry: &MeshEntry,
    ) -> Option<Arc<ColMesh>> {
        let key = (entry.archive_idx, entry.entry_name.clone());
        if let Some(cached) = self.loaded.get(&key) {
            return cached.clone();
        }
        let archive_path = archives.get(entry.archive_idx)?;
        if let std::collections::hash_map::Entry::Vacant(slot) = opened.entry(entry.archive_idx) {
            let Ok(file) = File::open(archive_path) else {
                self.loaded.insert(key, None);
                return None;
            };
            let Ok(zip) = ZipArchive::new(BufReader::new(file)) else {
                self.loaded.insert(key, None);
                return None;
            };
            slot.insert(zip);
        }
        let zip = opened.get_mut(&entry.archive_idx)?;
        let parsed = match read_zip_bytes_capped(zip, &entry.entry_name, MAX_ZIP_ENTRY_BYTES) {
            Ok(Some(bytes)) => match parse_colmesh(&bytes) {
                Ok(mesh) => Some(Arc::new(mesh)),
                Err(err) => {
                    eprintln!("warning: skipping malformed colmesh {}: {err}", entry.norm_path);
                    None
                }
            },
            Ok(None) => None,
            Err(err) => {
                eprintln!("warning: skipping oversized/unreadable colmesh {}: {err}", entry.norm_path);
                None
            }
        };
        self.loaded.insert(key, parsed.clone());
        parsed
    }
}

/// Strictly resolve a relative `serverarchives.con` mount path inside `<game>/mods/pr`.
///
/// Rejects empty paths, NUL bytes, drive letters (`:`), UNC prefixes (`//`),
/// absolute paths, parent-directory traversals (`..`), non-`.zip` targets, and
/// symlinks escaping `mod_dir`. Returns `Ok(None)` when the valid target file
/// simply does not exist on disk (e.g. `albasrah_2`'s nonexistent `custom.zip`).
pub(crate) fn resolve_serverarchive_mount(
    mod_dir: &Path,
    raw_mount: &str,
) -> std::result::Result<Option<PathBuf>, String> {
    let trimmed = raw_mount.trim().trim_matches('"').trim_matches('\'');
    if trimmed.is_empty() {
        return Err("empty serverarchives mount path".to_owned());
    }
    if trimmed.contains('\0') {
        return Err("NUL byte in serverarchives mount path".to_owned());
    }
    let normalized = trimmed.replace('\\', "/");
    if normalized.starts_with('/') || normalized.starts_with("//") || normalized.contains(':') {
        return Err(format!(
            "absolute/drive/UNC serverarchives mount rejected: {raw_mount:?}"
        ));
    }
    let mut rel = PathBuf::new();
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(format!(
                "parent traversal in serverarchives mount rejected: {raw_mount:?}"
            ));
        }
        rel.push(seg);
    }
    if !normalized.to_ascii_lowercase().ends_with(".zip") {
        return Err(format!(
            "non-zip serverarchives mount rejected: {raw_mount:?}"
        ));
    }
    let candidate = mod_dir.join(&rel);
    if !candidate.exists() {
        return Ok(None);
    }
    let canon_root = fs::canonicalize(mod_dir)
        .map_err(|e| format!("canonicalize {}: {e}", mod_dir.display()))?;
    let canon_target = fs::canonicalize(&candidate)
        .map_err(|e| format!("canonicalize {}: {e}", candidate.display()))?;
    if !canon_target.starts_with(&canon_root) {
        return Err(format!(
            "serverarchives mount escapes mods/pr root: {raw_mount:?}"
        ));
    }
    if !canon_target.is_file() {
        return Err(format!(
            "serverarchives mount is not a regular file: {raw_mount:?}"
        ));
    }
    Ok(Some(canon_target))
}

/// Exact verified PR:BF2 blacklist applied to both `col2` and `col0` fallback.
///
/// Excludes invisible protection domes, water planes, skyboxes, editor probes,
/// triggers, decals, vegetation/overgrowth, and natural terrain boulders while
/// preserving man-made templates such as `rocket_silo`.
pub(crate) fn is_blacklisted_template(name: &str, source_path: &str) -> bool {
    let n = name.to_ascii_lowercase();
    let norm = source_path.replace('\\', "/").to_ascii_lowercase();
    let p = format!("/{norm}");

    if n.starts_with("base_protection")
        || n.ends_with("_protection")
        || n == "generic_airbase_static"
        || n.contains("waterplane")
        || n.contains("skybox")
        || n.contains("spectator_camera")
        || n.contains("envmap")
        || n.contains("soundtrigger")
        || n.contains("flag_invisible")
        || n.starts_with("rock0")
        || n.starts_with("rock_armour")
    {
        return true;
    }

    p.contains("/water/")
        || p.contains("waterplane")
        || p.contains("skybox")
        || p.contains("spectator_camera")
        || p.contains("/dummy_objects/")
        || p.contains("/effects/")
        || p.contains("envmap")
        || p.contains("soundtrigger")
        || p.contains("/decals/")
        || p.contains("flag_invisible")
        || p.contains("/vegitation/")
        || p.contains("/vegetation/")
        || p.contains("/rocks/")
}

/// DirectX 9 left-handed row-vector `D3DXMatrixRotationYawPitchRoll`:
/// `M = Rz(roll) * Rx(pitch) * Ry(yaw)`, so `v_world = v_local * M + wpos`.
///
/// Adapted from Microsoft Learn `D3DXMatrixRotationYawPitchRoll` and empirically
/// verified across 28 PR:BF2 maps / 933 chained sloped static pairs.
pub(crate) fn compose_bf2_rotation(yaw_deg: f64, pitch_deg: f64, roll_deg: f64) -> [[f64; 3]; 3] {
    let (sy, cy) = yaw_deg.to_radians().sin_cos();
    let (sp, cp) = pitch_deg.to_radians().sin_cos();
    let (sr, cr) = roll_deg.to_radians().sin_cos();

    let rz = [[cr, sr, 0.0], [-sr, cr, 0.0], [0.0, 0.0, 1.0]];
    let rx = [[1.0, 0.0, 0.0], [0.0, cp, sp], [0.0, -sp, cp]];
    let ry = [[cy, 0.0, -sy], [0.0, 1.0, 0.0], [sy, 0.0, cy]];

    mul_mat3(mul_mat3(rz, rx), ry)
}

pub(crate) fn mul_mat3(a: [[f64; 3]; 3], b: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut out = [[0.0; 3]; 3];
    for r in 0..3 {
        for c in 0..3 {
            out[r][c] = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
        }
    }
    out
}

pub(crate) fn mul_vec3_mat3(v: [f64; 3], m: [[f64; 3]; 3]) -> [f64; 3] {
    [
        v[0] * m[0][0] + v[1] * m[1][0] + v[2] * m[2][0],
        v[0] * m[0][1] + v[1] * m[1][1] + v[2] * m[2][1],
        v[0] * m[0][2] + v[1] * m[1][2] + v[2] * m[2][2],
    ]
}

/// Evaluate BF2 `if`/`elseif`/`else`/`endif` lines, skipping `v_arg1 == BF2Editor` blocks.
pub(crate) fn bf2_non_editor_lines(text: &str) -> Vec<&str> {
    let mut stack: Vec<(bool, bool)> = Vec::new();
    let mut out = Vec::new();
    for line in bf2_active_lines(text) {
        let mut iter = line.split_whitespace();
        let Some(head) = iter.next() else {
            continue;
        };
        let kw = head.to_ascii_lowercase();
        if kw == "if" || kw == "elseif" {
            let var = iter.next().unwrap_or("");
            let op = iter.next().unwrap_or("");
            let val = iter.next().unwrap_or("").trim_matches('"');
            let truth = if var.eq_ignore_ascii_case("v_arg1") {
                let eq = val.eq_ignore_ascii_case("host");
                if op == "==" {
                    eq
                } else if op == "!=" {
                    !eq
                } else {
                    true
                }
            } else {
                true
            };
            if kw == "if" {
                stack.push((truth, truth));
            } else if let Some(top) = stack.last_mut() {
                let done = top.1;
                *top = (truth && !done, truth || done);
            }
        } else if kw == "else" {
            if let Some(top) = stack.last_mut() {
                *top = (!top.1, true);
            }
        } else if kw == "endif" {
            stack.pop();
        } else if stack.iter().all(|&(active, _)| active) {
            out.push(line);
        }
    }
    out
}

fn parse_templates_from_text(
    text: &str,
    source_path: &str,
    is_tweak: bool,
    templates: &mut HashMap<String, TemplateDef>,
) {
    let mut active_tpl: Option<String> = None;
    let mut pending_child: Option<(String, ChildRef)> = None;

    let flush_child = |pending: &mut Option<(String, ChildRef)>,
                       templates: &mut HashMap<String, TemplateDef>| {
        if let Some((parent, child)) = pending.take() {
            let def = templates.entry(parent).or_default();
            let dup = def.children.iter().any(|existing| {
                existing.template == child.template
                    && existing.pos == child.pos
                    && existing.rot == child.rot
            });
            if !dup {
                def.children.push(child);
            }
        }
    };

    for line in bf2_non_editor_lines(text) {
        let lower = line.to_ascii_lowercase();
        if let Some(rest) = lower
            .strip_prefix("objecttemplate.create ")
            .or_else(|| lower.strip_prefix("objecttemplate.activesafe "))
        {
            flush_child(&mut pending_child, templates);
            let mut parts = rest.split_whitespace();
            let _kind = parts.next();
            if let Some(name) = parts.next() {
                let name = name.trim_matches('"').to_owned();
                let entry = templates.entry(name.clone()).or_default();
                if entry.source_path.is_empty() || !is_tweak {
                    entry.source_path = source_path.to_owned();
                }
                active_tpl = Some(name);
            } else {
                active_tpl = None;
            }
        } else if let Some(rest) = lower.strip_prefix("objecttemplate.active ") {
            flush_child(&mut pending_child, templates);
            if let Some(name) = rest.split_whitespace().next() {
                let name = name.trim_matches('"').to_owned();
                let entry = templates.entry(name.clone()).or_default();
                if entry.source_path.is_empty() {
                    entry.source_path = source_path.to_owned();
                }
                active_tpl = Some(name);
            } else {
                active_tpl = None;
            }
        } else if let Some(rest) = lower.strip_prefix("objecttemplate.collisionmesh ") {
            flush_child(&mut pending_child, templates);
            if let (Some(tpl), Some(mesh)) = (&active_tpl, rest.split_whitespace().next()) {
                let mesh = mesh.trim_matches('"');
                if !mesh.is_empty() {
                    templates.entry(tpl.clone()).or_default().collision_mesh = Some(mesh.to_owned());
                }
            }
        } else if let Some(rest) = lower.strip_prefix("objecttemplate.setcollisionmesh ") {
            flush_child(&mut pending_child, templates);
            if let (Some(tpl), Some(mesh)) = (&active_tpl, rest.split_whitespace().next()) {
                let mesh = mesh.trim_matches('"');
                if !mesh.is_empty() {
                    templates.entry(tpl.clone()).or_default().collision_mesh = Some(mesh.to_owned());
                }
            }
        } else if let Some(rest) = lower.strip_prefix("objecttemplate.geometry ") {
            flush_child(&mut pending_child, templates);
            if let (Some(tpl), Some(geom)) = (&active_tpl, rest.split_whitespace().next()) {
                let geom = geom.trim_matches('"');
                if !geom.is_empty() {
                    templates.entry(tpl.clone()).or_default().geometry = Some(geom.to_owned());
                }
            }
        } else if let Some(rest) = lower.strip_prefix("objecttemplate.collisionpart ") {
            flush_child(&mut pending_child, templates);
            if let (Some(tpl), Some(part)) = (
                &active_tpl,
                rest.split_whitespace()
                    .next()
                    .and_then(|s| s.parse::<usize>().ok()),
            ) {
                templates.entry(tpl.clone()).or_default().collision_part = Some(part);
            }
        } else if let Some(rest) = lower.strip_prefix("objecttemplate.addtemplate ") {
            flush_child(&mut pending_child, templates);
            if let (Some(parent), Some(child)) = (&active_tpl, rest.split_whitespace().next()) {
                let child = child.trim_matches('"');
                if !child.is_empty() {
                    pending_child = Some((
                        parent.clone(),
                        ChildRef {
                            template: child.to_owned(),
                            pos: [0.0, 0.0, 0.0],
                            rot: [0.0, 0.0, 0.0],
                        },
                    ));
                }
            }
        } else if let Some((_, child)) = pending_child.as_mut() {
            if let Some(rest) = lower.strip_prefix("objecttemplate.setposition ") {
                if let Some(p) = parse_vec3_slash(rest) {
                    child.pos = [f64::from(p[0]), f64::from(p[1]), f64::from(p[2])];
                }
            } else if let Some(rest) = lower.strip_prefix("objecttemplate.setrotation ") {
                if let Some(r) = parse_vec3_slash(rest) {
                    child.rot = [f64::from(r[0]), f64::from(r[1]), f64::from(r[2])];
                }
            }
        }
    }

    flush_child(&mut pending_child, templates);
}

pub(crate) fn index_zip_archive(zip_path: &Path, index: &mut AssetIndex) -> Result<()> {
    if !zip_path.is_file() {
        return Ok(());
    }
    let archive_idx = index.archives.len();
    index.archives.push(zip_path.to_path_buf());

    let mut archive = ZipArchive::new(BufReader::new(File::open(zip_path)?))?;
    let mut con_indices = Vec::new();
    let mut tweak_indices = Vec::new();

    for idx in 0..archive.len() {
        let entry_name = {
            let file = archive.by_index(idx)?;
            file.name()?.into_owned()
        };
        let norm = entry_name.replace('\\', "/").to_ascii_lowercase();
        if norm.ends_with(".con") {
            con_indices.push((idx, norm));
        } else if norm.ends_with(".tweak") {
            tweak_indices.push((idx, norm));
        } else if norm.ends_with(".collisionmesh") {
            let stem = Path::new(&norm)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_owned();
            let entry = MeshEntry {
                archive_idx,
                entry_name,
                norm_path: norm.clone(),
            };
            index.meshes_by_path.insert(norm, entry.clone());
            if !stem.is_empty() {
                index.meshes_by_stem.entry(stem).or_default().push(entry);
            }
        }
    }

    // Parse `.con` before `.tweak` so `.tweak` `setCollisionMesh` cleanly overrides `.con`.
    for (is_tweak, list) in [(false, con_indices), (true, tweak_indices)] {
        for (idx, norm) in list {
            let file = archive.by_index(idx)?;
            let bytes = match read_zip_entry_capped(file, &norm, MAX_ZIP_ENTRY_BYTES) {
                Ok(b) => b,
                Err(err) => {
                    eprintln!("warning: skipping script {norm}: {err}");
                    continue;
                }
            };
            let text: String = bytes.into_iter().map(char::from).collect();
            parse_templates_from_text(&text, &norm, is_tweak, &mut index.templates);
        }
    }

    Ok(())
}

pub(crate) fn parse_staticobjects(text: &str) -> Vec<Placement> {
    let mut out = Vec::new();
    let mut current: Option<Placement> = None;

    for line in bf2_non_editor_lines(text) {
        let lower = line.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("object.create ") {
            if let Some(p) = current.take() {
                out.push(p);
            }
            if let Some(tpl) = rest.split_whitespace().next() {
                let tpl = tpl.trim_matches('"');
                if !tpl.is_empty() {
                    current = Some(Placement {
                        template: tpl.to_owned(),
                        pos: [0.0, 0.0, 0.0],
                        rot: [0.0, 0.0, 0.0],
                        is_overgrowth: false,
                        disable_children: false,
                    });
                }
            }
        } else if let Some(p) = current.as_mut() {
            if let Some(rest) = lower.strip_prefix("object.absoluteposition ") {
                if let Some(v) = parse_vec3_slash(rest) {
                    p.pos = [f64::from(v[0]), f64::from(v[1]), f64::from(v[2])];
                }
            } else if let Some(rest) = lower.strip_prefix("object.rotation ") {
                if let Some(v) = parse_vec3_slash(rest) {
                    p.rot = [f64::from(v[0]), f64::from(v[1]), f64::from(v[2])];
                }
            } else if let Some(rest) = lower.strip_prefix("object.isovergrowth ") {
                p.is_overgrowth = rest.trim() == "1";
            } else if let Some(rest) = lower.strip_prefix("object.disablechildren ") {
                p.disable_children = rest.trim() == "1";
            }
        }
    }
    if let Some(p) = current {
        out.push(p);
    }
    out
}

pub(crate) fn parse_serverarchives_mounts(text: &str, mod_dir: &Path) -> Vec<PathBuf> {
    let mut mounts = Vec::new();
    for line in bf2_non_editor_lines(text) {
        let tokens: Vec<&str> = line.split_whitespace().collect();
        if tokens.len() < 2 {
            continue;
        }
        if !tokens[0].eq_ignore_ascii_case("filemanager.mountarchive") {
            continue;
        }
        if mounts.len() >= MAX_SERVERARCHIVE_MOUNTS {
            eprintln!("warning: serverarchives.con exceeded {MAX_SERVERARCHIVE_MOUNTS} mount cap");
            break;
        }
        match resolve_serverarchive_mount(mod_dir, tokens[1]) {
            Ok(Some(path)) => {
                if !mounts.contains(&path) {
                    mounts.push(path);
                }
            }
            Ok(None) => {}
            Err(err) => {
                eprintln!("warning: ignoring unsafe serverarchives mount: {err}");
            }
        }
    }
    mounts
}

pub(crate) fn resolve_mesh_entry<'a>(
    tpl: &TemplateDef,
    local: &'a AssetIndex,
    global: &'a AssetIndex,
) -> Option<(&'a AssetIndex, &'a MeshEntry)> {
    let tpl_dir = tpl
        .source_path
        .rsplit_once('/')
        .map(|(d, _)| d)
        .unwrap_or("");

    let candidates = [tpl.collision_mesh.as_deref(), tpl.geometry.as_deref()];
    for stem in candidates.into_iter().flatten() {
        let stem = stem.trim().trim_matches('"').to_ascii_lowercase();
        if stem.is_empty() {
            continue;
        }
        let same_dir = if tpl_dir.is_empty() {
            format!("meshes/{stem}.collisionmesh")
        } else {
            format!("{tpl_dir}/meshes/{stem}.collisionmesh")
        };
        if let Some(entry) = local.meshes_by_path.get(&same_dir) {
            return Some((local, entry));
        }
        if let Some(list) = local.meshes_by_stem.get(&stem) {
            if let Some(entry) = list.last() {
                return Some((local, entry));
            }
        }
        if let Some(entry) = global.meshes_by_path.get(&same_dir) {
            return Some((global, entry));
        }
        if let Some(list) = global.meshes_by_stem.get(&stem) {
            if let Some(entry) = list.last() {
                return Some((global, entry));
            }
        }
    }
    None
}

/// 2D Liang-Barsky / slab clipping of segment `(ax, ay) -> (bx, by)` against `[0, extent]^2`.
pub(crate) fn clip_edge_2d(ax: f64, ay: f64, bx: f64, by: f64, extent: f64) -> Option<(f64, f64)> {
    let dx = bx - ax;
    let dy = by - ay;
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;

    for (o, d) in [(ax, dx), (ay, dy)] {
        if d == 0.0 {
            if o < 0.0 || o > extent {
                return None;
            }
        } else {
            let p0 = -o / d;
            let p1 = (extent - o) / d;
            let (lo, hi) = if p0 <= p1 { (p0, p1) } else { (p1, p0) };
            t0 = t0.max(lo);
            t1 = t1.min(hi);
            if t0 > t1 {
                return None;
            }
        }
    }
    Some((t0, t1))
}

#[inline]
fn stamp_max(max_asl: &mut [f32], grid_size: usize, ix: usize, iy: usize, z: f64) {
    if ix < grid_size && iy < grid_size && z.is_finite() {
        let idx = iy * grid_size + ix;
        let zf = z as f32;
        if zf > max_asl[idx] {
            max_asl[idx] = zf;
        }
    }
}

/// Supercover 2D edge rasterizer clipped to `[0, grid_size]^2` with a hard `2*grid_size + 4` cap.
fn rasterize_edge_supercover(
    a: [f64; 3],
    b: [f64; 3],
    grid_size: usize,
    max_asl: &mut [f32],
) {
    let extent = grid_size as f64;
    let Some((t0, t1)) = clip_edge_2d(a[0], a[1], b[0], b[1], extent) else {
        return;
    };
    let sx = (a[0] + (b[0] - a[0]) * t0).clamp(0.0, extent);
    let sy = (a[1] + (b[1] - a[1]) * t0).clamp(0.0, extent);
    let sz = a[2] + (b[2] - a[2]) * t0;

    let ex = (a[0] + (b[0] - a[0]) * t1).clamp(0.0, extent);
    let ey = (a[1] + (b[1] - a[1]) * t1).clamp(0.0, extent);
    let ez = a[2] + (b[2] - a[2]) * t1;

    let gs_i = grid_size as isize;
    let dx = ex - sx;
    let dy = ey - sy;
    let dist = dx.hypot(dy);
    if !dist.is_finite() || dist <= 1e-12 {
        let ix = (sx.floor() as isize).clamp(0, gs_i - 1) as usize;
        let iy = (sy.floor() as isize).clamp(0, gs_i - 1) as usize;
        stamp_max(max_asl, grid_size, ix, iy, sz.max(ez));
        return;
    }

    let init_idx = |pos: f64, delta: f64| -> isize {
        let f = pos.floor();
        let idx = if delta < 0.0 && pos == f && f > 0.0 {
            (f as isize) - 1
        } else {
            f as isize
        };
        idx.clamp(0, gs_i - 1)
    };
    let mut ix = init_idx(sx, dx);
    let mut iy = init_idx(sy, dy);

    let dir_x = dx / dist;
    let dir_y = dy / dist;

    let axis = |start: f64, dir: f64, idx: isize| -> (isize, f64, f64) {
        if dir > 0.0 {
            let next_b = (idx + 1) as f64;
            (1, ((next_b - start) / dir).max(0.0), 1.0 / dir)
        } else if dir < 0.0 {
            let next_b = idx as f64;
            (-1, ((next_b - start) / dir).max(0.0), -1.0 / dir)
        } else {
            (0, f64::INFINITY, f64::INFINITY)
        }
    };
    let (step_x, mut t_max_x, t_delta_x) = axis(sx, dir_x, ix);
    let (step_y, mut t_max_y, t_delta_y) = axis(sy, dir_y, iy);

    let max_steps = 2 * grid_size + 4;
    let mut s_curr = 0.0_f64;

    for _ in 0..max_steps {
        if ix < 0 || iy < 0 || ix >= gs_i || iy >= gs_i {
            break;
        }
        let next_s = t_max_x.min(t_max_y);
        let s_out = next_s.min(dist).max(s_curr);
        let f_in = (s_curr / dist).clamp(0.0, 1.0);
        let f_out = (s_out / dist).clamp(0.0, 1.0);
        let z_in = sz + (ez - sz) * f_in;
        let z_out = sz + (ez - sz) * f_out;
        stamp_max(max_asl, grid_size, ix as usize, iy as usize, z_in.max(z_out));

        if next_s >= dist {
            break;
        }
        s_curr = next_s;

        if t_max_x < t_max_y {
            ix += step_x;
            t_max_x += t_delta_x;
        } else if t_max_y < t_max_x {
            iy += step_y;
            t_max_y += t_delta_y;
        } else {
            // Supercover corner crossing: also stamp both orthogonal neighbors before stepping diagonally.
            let z_corner = sz + (ez - sz) * (next_s / dist).clamp(0.0, 1.0);
            let nx = ix + step_x;
            let ny = iy + step_y;
            if nx >= 0 && nx < gs_i {
                stamp_max(max_asl, grid_size, nx as usize, iy as usize, z_corner);
            }
            if ny >= 0 && ny < gs_i {
                stamp_max(max_asl, grid_size, ix as usize, ny as usize, z_corner);
            }
            ix = nx;
            t_max_x += t_delta_x;
            iy = ny;
            t_max_y += t_delta_y;
        }
    }
}

/// Rasterize one triangle in `pr-core` map space (`[map_x, map_y, elev_asl]`)
/// with cell-center interior fill plus clipped supercover edges so thin `0.3 m`
/// vertical compound walls never vanish between `1 m` cell centers.
pub(crate) fn rasterize_triangle_conservative(
    p0: [f64; 3],
    p1: [f64; 3],
    p2: [f64; 3],
    grid_size: usize,
    max_asl: &mut [f32],
) {
    for p in [p0, p1, p2] {
        if !p[0].is_finite() || !p[1].is_finite() || !p[2].is_finite() {
            return;
        }
    }
    let extent = grid_size as f64;
    let min_x = p0[0].min(p1[0]).min(p2[0]);
    let max_x = p0[0].max(p1[0]).max(p2[0]);
    let min_y = p0[1].min(p1[1]).min(p2[1]);
    let max_y = p0[1].max(p1[1]).max(p2[1]);
    if max_x < 0.0 || min_x > extent || max_y < 0.0 || min_y > extent {
        return;
    }

    // Pass A: interior fill at cell centers (cx + 0.5, cy + 0.5).
    let det = (p1[0] - p0[0]) * (p2[1] - p0[1]) - (p1[1] - p0[1]) * (p2[0] - p0[0]);
    if det.abs() > 1e-9 {
        let inv_det = 1.0 / det;
        let ix0 = (min_x.floor().max(0.0) as usize).min(grid_size - 1);
        let ix1 = (max_x.floor().clamp(0.0, extent - 1.0)) as usize;
        let iy0 = (min_y.floor().max(0.0) as usize).min(grid_size - 1);
        let iy1 = (max_y.floor().clamp(0.0, extent - 1.0)) as usize;

        for iy in iy0..=iy1 {
            let cy = iy as f64 + 0.5;
            for ix in ix0..=ix1 {
                let cx = ix as f64 + 0.5;
                let w0 = ((p1[0] - cx) * (p2[1] - cy) - (p1[1] - cy) * (p2[0] - cx)) * inv_det;
                let w1 = ((p2[0] - cx) * (p0[1] - cy) - (p2[1] - cy) * (p0[0] - cx)) * inv_det;
                let w2 = 1.0 - w0 - w1;
                if w0 >= -1e-7 && w1 >= -1e-7 && w2 >= -1e-7 {
                    let z = w0 * p0[2] + w1 * p1[2] + w2 * p2[2];
                    stamp_max(max_asl, grid_size, ix, iy, z);
                }
            }
        }
    }

    // Pass B: conservative supercover edges (catches thin vertical/sloped walls).
    rasterize_edge_supercover(p0, p1, grid_size, max_asl);
    rasterize_edge_supercover(p1, p2, grid_size, max_asl);
    rasterize_edge_supercover(p2, p0, grid_size, max_asl);
}

#[allow(clippy::too_many_arguments)]
fn emit_template_instances(
    template_name: &str,
    wpos: [f64; 3],
    wrot: [[f64; 3]; 3],
    allow_children: bool,
    depth: usize,
    emitted: &mut usize,
    visiting: &mut HashSet<String>,
    local: &AssetIndex,
    global: &AssetIndex,
    local_cache: &mut MeshCache,
    global_cache: &mut MeshCache,
    local_opened: &mut HashMap<usize, ZipArchive<BufReader<File>>>,
    global_opened: &mut HashMap<usize, ZipArchive<BufReader<File>>>,
    map_size: f64,
    grid_size: usize,
    max_asl: &mut [f32],
) {
    if depth > MAX_TEMPLATE_DEPTH || *emitted >= MAX_INSTANCES_PER_PLACEMENT {
        return;
    }
    let key = template_name.to_ascii_lowercase();
    if visiting.contains(&key) {
        return;
    }
    let Some(tpl) = local.templates.get(&key).or_else(|| global.templates.get(&key)) else {
        return;
    };
    if is_blacklisted_template(&key, &tpl.source_path) {
        return;
    }

    visiting.insert(key.clone());
    *emitted += 1;

    if let Some((owner_idx, entry)) = resolve_mesh_entry(tpl, local, global) {
        if !is_blacklisted_template(&key, &entry.norm_path) {
            let mesh = if std::ptr::eq(owner_idx, local) {
                local_cache.get_or_load(&local.archives, local_opened, entry)
            } else {
                global_cache.get_or_load(&global.archives, global_opened, entry)
            };
            if let Some(mesh) = mesh {
                if let Some(channel) = mesh.select_channel(tpl.collision_part) {
                    let half = 0.5 * map_size;
                    let world_verts: Vec<[f64; 3]> = channel
                        .verts
                        .iter()
                        .map(|&v| {
                            let r = mul_vec3_mat3(
                                [f64::from(v[0]), f64::from(v[1]), f64::from(v[2])],
                                wrot,
                            );
                            let wx = r[0] + wpos[0];
                            let wy = r[1] + wpos[1];
                            let wz = r[2] + wpos[2];
                            [wx + half, half - wz, wy]
                        })
                        .collect();
                    for &[i0, i1, i2] in &channel.faces {
                        rasterize_triangle_conservative(
                            world_verts[usize::from(i0)],
                            world_verts[usize::from(i1)],
                            world_verts[usize::from(i2)],
                            grid_size,
                            max_asl,
                        );
                    }
                }
            }
        }
    }

    if allow_children && !tpl.children.is_empty() {
        let children = tpl.children.clone();
        for child in &children {
            if *emitted >= MAX_INSTANCES_PER_PLACEMENT {
                break;
            }
            let offset = mul_vec3_mat3(child.pos, wrot);
            let child_wpos = [
                wpos[0] + offset[0],
                wpos[1] + offset[1],
                wpos[2] + offset[2],
            ];
            let child_wrot = mul_mat3(
                compose_bf2_rotation(child.rot[0], child.rot[1], child.rot[2]),
                wrot,
            );
            emit_template_instances(
                &child.template,
                child_wpos,
                child_wrot,
                true,
                depth + 1,
                emitted,
                visiting,
                local,
                global,
                local_cache,
                global_cache,
                local_opened,
                global_opened,
                map_size,
                grid_size,
                max_asl,
            );
        }
    }

    visiting.remove(&key);
}

/// Quantize a dense `max_asl` grid against a water-floored bare [`Heightmap`] into a sparse [`DsmGrid`].
pub(crate) fn quantize_max_asl_to_dsm(
    max_asl: &[f32],
    grid_size: usize,
    heightmap: &Heightmap,
) -> Result<(DsmGrid, f64, usize, usize)> {
    let grid_size_u16 = u16::try_from(grid_size)?;
    let tiles_per_edge = usize::from(grid_size_u16.div_ceil(DSM_TILE_DIM as u16));
    let mut tiles = Vec::new();
    let mut max_agl_seen = 0.0_f64;
    let mut occupied_cells = 0usize;
    let mut clipped_cells = 0usize;

    for ty in 0..tiles_per_edge {
        for tx in 0..tiles_per_edge {
            let mut heights = Box::new([0u8; DSM_TILE_CELLS]);
            let mut any_nonzero = false;
            for ly in 0..DSM_TILE_DIM {
                let iy = ty * DSM_TILE_DIM + ly;
                if iy >= grid_size {
                    continue;
                }
                for lx in 0..DSM_TILE_DIM {
                    let ix = tx * DSM_TILE_DIM + lx;
                    if ix >= grid_size {
                        continue;
                    }
                    let asl = max_asl[iy * grid_size + ix];
                    if !asl.is_finite() {
                        continue;
                    }
                    let ground = heightmap.elevation_at(ix as f64 + 0.5, iy as f64 + 0.5);
                    let agl = f64::from(asl) - ground;
                    if agl < MIN_AGL_M {
                        continue;
                    }
                    if agl > max_agl_seen {
                        max_agl_seen = agl;
                    }
                    if agl > MAX_AGL_M {
                        clipped_cells += 1;
                    }
                    let q = (agl / HEIGHT_STEP_M).round().clamp(3.0, 255.0) as u8;
                    heights[ly * DSM_TILE_DIM + lx] = q;
                    any_nonzero = true;
                    occupied_cells += 1;
                }
            }
            if any_nonzero {
                tiles.push(DsmTile {
                    tx: tx as u16,
                    ty: ty as u16,
                    heights,
                });
            }
        }
    }

    let grid = DsmGrid::new(grid_size_u16, 1.0, HEIGHT_STEP_M, tiles)?;
    Ok((grid, max_agl_seen, occupied_cells, clipped_cells))
}

struct MapDsmReport {
    bytes_len: usize,
    tiles: usize,
    occupied_cells: usize,
    max_agl_m: f64,
    clipped_cells: usize,
}

#[allow(clippy::too_many_arguments)]
fn extract_map_dsm(
    game: &Path,
    mod_dir: &Path,
    map: &str,
    info: &MapInfo,
    out_dir: &Path,
    global: &AssetIndex,
    global_cache: &mut MeshCache,
    global_opened: &mut HashMap<usize, ZipArchive<BufReader<File>>>,
) -> Result<MapDsmReport> {
    if !pr_assets::is_valid_map_id(map) {
        return Err(format!("invalid map id '{map}'").into());
    }
    let level_dir = mod_dir.join("levels").join(map);
    let server_zip_path = level_dir.join("server.zip");
    if !server_zip_path.is_file() {
        return Err(format!("missing {}", server_zip_path.display()).into());
    }

    let raw_heights = crate::game_heights(game, map)?
        .ok_or_else(|| format!("missing heightmapprimary.raw for {map}"))?;
    let heightmap = Heightmap::new(info.resolution, info.size, info.height_scale, raw_heights)?
        .with_water_level(info.water_level);

    let mut server_zip = ZipArchive::new(BufReader::new(File::open(&server_zip_path)?))?;
    let mut staticobjects_name: Option<String> = None;
    let mut serverarchives_name: Option<String> = None;
    for name in server_zip.file_names().filter_map(std::result::Result::ok) {
        if name.eq_ignore_ascii_case("staticobjects.con") {
            staticobjects_name = Some(name.into_owned());
        } else if name.eq_ignore_ascii_case("serverarchives.con") {
            serverarchives_name = Some(name.into_owned());
        }
    }

    let mut local = AssetIndex::default();
    let mut extra_zips: Vec<PathBuf> = Vec::new();
    let local_objects_zip = level_dir.join("objects_server.zip");
    if local_objects_zip.is_file() {
        if let Ok(canon) = fs::canonicalize(&local_objects_zip) {
            extra_zips.push(canon);
        }
    }

    // Parse serverarchives.con both from server.zip and loose level directory if present.
    if let Some(sa_name) = serverarchives_name {
        if let Some(sa_text) =
            read_zip_text_capped(&mut server_zip, &sa_name, MAX_ZIP_ENTRY_BYTES)?
        {
            for path in parse_serverarchives_mounts(&sa_text, mod_dir) {
                if !extra_zips.contains(&path) {
                    extra_zips.push(path);
                }
            }
        }
    }
    let loose_sa = level_dir.join("serverarchives.con");
    if loose_sa.is_file() {
        if let Ok(bytes) = fs::read(&loose_sa) {
            let text: String = bytes.into_iter().map(char::from).collect();
            for path in parse_serverarchives_mounts(&text, mod_dir) {
                if !extra_zips.contains(&path) {
                    extra_zips.push(path);
                }
            }
        }
    }
    extra_zips.truncate(MAX_SERVERARCHIVE_MOUNTS);
    for zp in &extra_zips {
        index_zip_archive(zp, &mut local)?;
    }

    let grid_size = info.size.round() as usize;
    let mut max_asl = vec![f32::NEG_INFINITY; grid_size * grid_size];

    if let Some(so_name) = staticobjects_name {
        if let Some(so_text) =
            read_zip_text_capped(&mut server_zip, &so_name, MAX_ZIP_ENTRY_BYTES)?
        {
            let placements = parse_staticobjects(&so_text);
            let mut local_cache = MeshCache::new();
            let mut local_opened = HashMap::new();
            let mut visiting = HashSet::new();

            for pl in placements {
                if pl.is_overgrowth {
                    continue;
                }
                let wrot = compose_bf2_rotation(pl.rot[0], pl.rot[1], pl.rot[2]);
                let mut emitted = 0usize;
                visiting.clear();
                emit_template_instances(
                    &pl.template,
                    pl.pos,
                    wrot,
                    !pl.disable_children,
                    0,
                    &mut emitted,
                    &mut visiting,
                    &local,
                    global,
                    &mut local_cache,
                    global_cache,
                    &mut local_opened,
                    global_opened,
                    info.size,
                    grid_size,
                    &mut max_asl,
                );
            }
        }
    }

    let (grid, max_agl_m, occupied_cells, clipped_cells) =
        quantize_max_asl_to_dsm(&max_asl, grid_size, &heightmap)?;
    if clipped_cells > 0 {
        eprintln!(
            "warning: {map}: {clipped_cells} cell(s) exceeded {MAX_AGL_M:.1} m AGL (max {max_agl_m:.2} m)"
        );
    }

    let bytes = encode_dsm(&grid)?;
    fs::write(out_dir.join(format!("{map}.prdsm")), &bytes)?;

    Ok(MapDsmReport {
        bytes_len: bytes.len(),
        tiles: grid.tile_count(),
        occupied_cells,
        max_agl_m,
        clipped_cells,
    })
}

/// Extract `.prdsm` sidecars for all requested catalog maps (or all 84 maps when `only` is empty).
pub(crate) fn extract_dsm_all(
    game: &Path,
    out_dir: &Path,
    catalog: &MapCatalog,
    only: &[String],
) -> Result<()> {
    let mod_dir = game.join("mods/pr");
    let content_dir = mod_dir.join("content");
    if !content_dir.is_dir() {
        return Err(format!("PR:BF2 content directory not found: {}", content_dir.display()).into());
    }

    let mut global = AssetIndex::default();
    for archive_name in ["objects_common_server.zip", "objects_statics_server.zip"] {
        let path = content_dir.join(archive_name);
        if !path.is_file() {
            return Err(format!("missing required PR:BF2 archive: {}", path.display()).into());
        }
        index_zip_archive(&path, &mut global)?;
    }
    eprintln!(
        "indexed {} templates and {} .collisionmesh paths from global server zips",
        global.templates.len(),
        global.meshes_by_path.len()
    );

    fs::create_dir_all(out_dir)?;

    let jobs: Vec<(&String, &MapInfo)> = catalog
        .maps
        .iter()
        .filter(|(name, _)| only.is_empty() || only.contains(name))
        .collect();

    let mut global_cache = MeshCache::new();
    let mut global_opened = HashMap::new();
    let mut total_bytes = 0usize;
    let mut failed = Vec::new();

    for (name, info) in jobs {
        match extract_map_dsm(
            game,
            &mod_dir,
            name,
            info,
            out_dir,
            &global,
            &mut global_cache,
            &mut global_opened,
        ) {
            Ok(report) => {
                total_bytes += report.bytes_len;
                let clip_note = if report.clipped_cells > 0 {
                    format!(" ({} clipped)", report.clipped_cells)
                } else {
                    String::new()
                };
                println!(
                    "{name}: {:.1} KB ({} tiles, {} cells, max {:.1} m AGL){clip_note}",
                    report.bytes_len as f64 / 1024.0,
                    report.tiles,
                    report.occupied_cells,
                    report.max_agl_m,
                );
            }
            Err(err) => failed.push(format!("{name}: {err}")),
        }
    }

    if !failed.is_empty() {
        return Err(format!("DSM extraction failed:\n  {}", failed.join("\n  ")).into());
    }

    let has_prmaps = catalog
        .maps
        .keys()
        .any(|id| out_dir.join(format!("{id}.prmap")).is_file());
    if has_prmaps {
        let count = crate::write_manifest(out_dir, catalog)?;
        println!(
            "extracted DSMs ({:.2} MiB total) and refreshed {}/manifest.json ({count} maps)",
            total_bytes as f64 / (1024.0 * 1024.0),
            out_dir.display()
        );
    } else {
        println!(
            "extracted DSMs ({:.2} MiB total; manifest.json not rewritten because {} has no .prmap files)",
            total_bytes as f64 / (1024.0 * 1024.0),
            out_dir.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serverarchive_mount_rejects_traversal_drive_unc_and_non_zip() {
        let root = std::env::temp_dir().join(format!("pr_sa_root_{}", std::process::id()));
        let inside = root.join("levels/dovre");
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&inside).unwrap();
        let zip_path = inside.join("objects_server.zip");
        fs::write(&zip_path, b"PK").unwrap();

        // Valid existing relative mount inside mod_dir.
        let resolved = resolve_serverarchive_mount(&root, "levels/dovre/objects_server.zip")
            .expect("valid mount")
            .expect("file exists");
        assert_eq!(resolved, fs::canonicalize(&zip_path).unwrap());

        // Valid relative mount that doesn't exist on disk -> Ok(None).
        assert_eq!(
            resolve_serverarchive_mount(&root, "levels/albasrah_2/custom.zip").unwrap(),
            None
        );

        // Cross-OS attacks must all be rejected.
        for bad in [
            "",
            "../outside.zip",
            "levels/../../outside.zip",
            "/etc/passwd.zip",
            "\\windows\\evil.zip",
            "//server/share/evil.zip",
            "\\\\server\\share\\evil.zip",
            "C:/evil.zip",
            "C:\\evil.zip",
            "levels/dovre/objects_server.con",
            "levels/dovre/evil\0.zip",
        ] {
            assert!(
                resolve_serverarchive_mount(&root, bad).is_err(),
                "expected Err for {bad:?}"
            );
        }

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn blacklist_excludes_hazards_and_rocks_while_keeping_rocket_silo() {
        assert!(is_blacklisted_template("base_protection_400m", "staticobjects/common/base.con"));
        assert!(is_blacklisted_template("us_carrier_wasp_protection", "staticobjects/pr/us.con"));
        assert!(is_blacklisted_template("generic_airbase_static", "staticobjects/pr/air.con"));
        assert!(is_blacklisted_template("waterplane_128", "water/waterplane.con"));
        assert!(is_blacklisted_template("poolwater_big", "staticobjects/water/pool.con"));
        assert!(is_blacklisted_template("rock01", "staticobjects/common/rock01.con"));
        assert!(is_blacklisted_template("rock_armour_02", "staticobjects/pr/rock.con"));
        assert!(is_blacklisted_template("boulder", "staticobjects/common/rocks/boulder.con"));
        assert!(is_blacklisted_template("palm_tree", "vegitation/middle-east/palm.con"));
        assert!(is_blacklisted_template("bush_01", "objects/vegetation/bush.con"));
        assert!(is_blacklisted_template("defaultenvmap", "common/envmap/default.con"));

        // Must keep man-made structures including rocket* templates!
        assert!(!is_blacklisted_template("rocket_silo", "staticobjects/pr/military/rocket_silo.con"));
        assert!(!is_blacklisted_template("hotel", "staticobjects/_middle-east/city/hotel/hotel.con"));
        assert!(!is_blacklisted_template("us_carrier_wasp_mid_nl", "staticobjects/pr/us/carrier.con"));
    }

    #[test]
    fn bf2_rotation_matches_dx9_yaw_pitch_roll_reference() {
        // Verified reference from find_col2_and_rotation.md for (yaw=30, pitch=10, roll=5).
        let m = compose_bf2_rotation(30.0, 10.0, 5.0);
        let expected = [
            [0.870297, 0.085832, -0.484991],
            [0.011015, 0.981060, 0.193389],
            [0.492404, -0.173648, 0.852869],
        ];
        for r in 0..3 {
            for c in 0..3 {
                assert!(
                    (m[r][c] - expected[r][c]).abs() < 1e-5,
                    "m[{r}][{c}] = {} vs {}",
                    m[r][c],
                    expected[r][c]
                );
            }
        }
    }

    #[test]
    fn cyclic_and_deep_add_template_terminates_safely() {
        let mut local = AssetIndex::default();
        local.templates.insert(
            "loop_a".into(),
            TemplateDef {
                source_path: "staticobjects/a.con".into(),
                children: vec![ChildRef {
                    template: "loop_b".into(),
                    pos: [1.0, 0.0, 0.0],
                    rot: [0.0, 0.0, 0.0],
                }],
                ..Default::default()
            },
        );
        local.templates.insert(
            "loop_b".into(),
            TemplateDef {
                source_path: "staticobjects/b.con".into(),
                children: vec![ChildRef {
                    template: "loop_a".into(),
                    pos: [1.0, 0.0, 0.0],
                    rot: [0.0, 0.0, 0.0],
                }],
                ..Default::default()
            },
        );
        let global = AssetIndex::default();
        let mut local_cache = MeshCache::new();
        let mut global_cache = MeshCache::new();
        let mut local_opened = HashMap::new();
        let mut global_opened = HashMap::new();
        let mut visiting = HashSet::new();
        let mut emitted = 0usize;
        let mut max_asl = vec![f32::NEG_INFINITY; 64 * 64];

        emit_template_instances(
            "loop_a",
            [0.0, 0.0, 0.0],
            compose_bf2_rotation(0.0, 0.0, 0.0),
            true,
            0,
            &mut emitted,
            &mut visiting,
            &local,
            &global,
            &mut local_cache,
            &mut global_cache,
            &mut local_opened,
            &mut global_opened,
            64.0,
            64,
            &mut max_asl,
        );
        assert_eq!(emitted, 2);
        assert!(visiting.is_empty());
    }

    #[test]
    fn water_level_prevents_inflated_bridge_agl() {
        // Underwater riverbed at 5 m ASL, water_level at 25 m ASL, bridge deck at 35 m ASL -> AGL must be 10 m, not 30 m.
        let hm = Heightmap::new(3, 64.0, 100.0, vec![3277; 9])
            .unwrap()
            .with_water_level(Some(25.0));
        let mut max_asl = vec![f32::NEG_INFINITY; 64 * 64];
        max_asl[10 * 64 + 10] = 35.0; // 10 m above water surface
        max_asl[10 * 64 + 11] = 26.4; // 1.4 m above water surface -> dropped (< 1.5 m cutoff)

        let (grid, max_agl, occ, clipped) = quantize_max_asl_to_dsm(&max_asl, 64, &hm).unwrap();
        assert_eq!(occ, 1);
        assert_eq!(clipped, 0);
        assert!((max_agl - 10.0).abs() < 1e-6);
        assert_eq!(grid.height_agl_at(10.5, 10.5), 10.0);
        assert_eq!(grid.height_agl_at(11.5, 10.5), 0.0);
    }

    #[test]
    fn huge_oob_triangle_supercover_clips_and_terminates_fast() {
        let grid_size = 64;
        let mut max_asl = vec![f32::NEG_INFINITY; grid_size * grid_size];
        // Giant finite triangle spanning ±1e12 with an edge slicing diagonally across the 64x64 grid.
        rasterize_triangle_conservative(
            [-1e12, -1e12, 20.0],
            [1e12, 1e12, 20.0],
            [1e12, 1e12 + 0.1, 20.0],
            grid_size,
            &mut max_asl,
        );
        // Diagonal cells should be stamped cleanly without hanging.
        assert_eq!(max_asl[10 * grid_size + 10], 20.0);
        assert_eq!(max_asl[50 * grid_size + 50], 20.0);
    }
}
