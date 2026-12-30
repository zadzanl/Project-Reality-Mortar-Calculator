//! Offline PR:BF2 road & vehicle-bridge `.prroad` grid extractor.
//!
//! Reads `levels/<map>/server.zip!compiledroads.con` + `client.zip!roads/*_compiled.mesh`,
//! resolves `RoadTemplate` surface classes from `content/objects_statics_server.zip`
//! (`roads/splines/*.con`) and per-map `objects_server.zip`, extracts static
//! `VehicleBridge` upward deck triangles (`col2` primary / `col0` fallback) from
//! `staticobjects.con` + `.collisionmesh`, and rasterizes everything conservatively
//! onto a `2.0 m`-cell sparse `32x32` [`pr_core::RoadGrid`] (`Bridge > Paved > Dirt`).

use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::fs::{self, File};
use std::io::BufReader;
use std::path::{Path, PathBuf};

use pr_assets::encode_roads;
use pr_core::{
    bf2_to_map, MapCatalog, MapInfo, RoadClass, RoadGrid, RoadTile, MAX_ROAD_GRID, ROAD_TILE_CELLS,
    ROAD_TILE_DIM,
};
use zip::ZipArchive;

use crate::dod::{
    bf2_active_lines, parse_vec3_slash, read_zip_bytes_capped, read_zip_entry_capped,
    read_zip_text_capped, MAX_ZIP_ENTRY_BYTES,
};
use crate::dsm::{
    bf2_non_editor_lines, clip_edge_2d, compose_bf2_rotation, index_zip_archive,
    is_blacklisted_template, mul_mat3, mul_vec3_mat3, parse_serverarchives_mounts,
    parse_staticobjects, resolve_mesh_entry, AssetIndex, MeshCache, MAX_INSTANCES_PER_PLACEMENT,
    MAX_SERVERARCHIVE_MOUNTS, MAX_TEMPLATE_DEPTH,
};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

/// Cell resolution of the packed road/bridge grid in metres.
pub const ROAD_CELL_SIZE_M: f64 = 2.0;

pub(crate) const MAX_ROAD_VERTS: usize = 1_000_000;
pub(crate) const MAX_ROAD_INDICES: usize = 3_000_000;
pub(crate) const MAX_ROAD_BATCHES: usize = 10_000;

/// Minimum `normal.y` for bridge deck faces (`cos(35 deg)`).
const COS_35_DEG: f64 = 0.819_152_044_288_991_8;

#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(dead_code)]
pub(crate) struct RoadVertex {
    pub(crate) local_pos: [f32; 3],
    pub(crate) tex0: [f32; 2],
    pub(crate) tex1: [f32; 2],
    pub(crate) alpha: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(dead_code)]
pub(crate) struct RoadBatch {
    pub(crate) idx_start: u32,
    pub(crate) idx_count: u32,
    pub(crate) radius: f32,
    pub(crate) center: [f32; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub(crate) enum RoadMeshAnomaly {
    EmptyZeroBytes,
    OmittedNidx,
}

#[derive(Debug, Clone, PartialEq)]
#[allow(dead_code)]
pub(crate) struct RoadCompiledMesh {
    pub(crate) version_major: u16,
    pub(crate) version_minor: u16,
    pub(crate) pos: [f32; 3],
    pub(crate) radius: f32,
    pub(crate) bbox_min: [f32; 3],
    pub(crate) bbox_max: [f32; 3],
    pub(crate) unk44: u32,
    pub(crate) verts: Vec<RoadVertex>,
    pub(crate) indices: Vec<u16>,
    pub(crate) batches: Vec<RoadBatch>,
    pub(crate) anomaly: Option<RoadMeshAnomaly>,
}

struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    const fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    const fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    fn take(&mut self, n: usize) -> std::result::Result<&'a [u8], String> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or_else(|| "road mesh offset overflow".to_owned())?;
        if end > self.data.len() {
            return Err(format!(
                "road mesh truncated at {} (needed {n}, remaining {})",
                self.pos,
                self.remaining()
            ));
        }
        let s = &self.data[self.pos..end];
        self.pos = end;
        Ok(s)
    }

    fn read_u16(&mut self) -> std::result::Result<u16, String> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }

    fn read_u32(&mut self) -> std::result::Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_f32_raw(&mut self) -> std::result::Result<f32, String> {
        let b = self.take(4)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn read_f32_finite(&mut self) -> std::result::Result<f32, String> {
        let v = self.read_f32_raw()?;
        if !v.is_finite() {
            return Err(format!(
                "non-finite float in road mesh at offset {}",
                self.pos - 4
            ));
        }
        Ok(v)
    }

    fn read_vec3_finite(&mut self) -> std::result::Result<[f32; 3], String> {
        Ok([
            self.read_f32_finite()?,
            self.read_f32_finite()?,
            self.read_f32_finite()?,
        ])
    }
}

/// Parse a PR:BF2 `RoadCompiled` (`04 00 01 00`) binary mesh with strict caps,
/// checked byte-size math, exact EOF verification, and defensive handling of the
/// two zero-index anomalies (`EmptyZeroBytes`, `OmittedNidx`) plus partial quiet
/// `NaN` vertex attributes (`tex0`/`tex1`/`alpha` on `talbisah!roads/road40_compiled.mesh`).
pub(crate) fn parse_road_compiled(bytes: &[u8]) -> std::result::Result<RoadCompiledMesh, String> {
    if bytes.is_empty() {
        return Ok(RoadCompiledMesh {
            version_major: 4,
            version_minor: 1,
            pos: [0.0; 3],
            radius: 0.0,
            bbox_min: [0.0; 3],
            bbox_max: [0.0; 3],
            unk44: 0,
            verts: Vec::new(),
            indices: Vec::new(),
            batches: Vec::new(),
            anomaly: Some(RoadMeshAnomaly::EmptyZeroBytes),
        });
    }

    let mut cur = Cursor::new(bytes);
    let version_major = cur.read_u16()?;
    let version_minor = cur.read_u16()?;
    if version_major != 4 || version_minor != 1 {
        return Err(format!(
            "unexpected RoadCompiled version ({version_major}, {version_minor})"
        ));
    }

    let pos = cur.read_vec3_finite()?;
    let radius = cur.read_f32_finite()?;
    let bbox_min = cur.read_vec3_finite()?;
    let bbox_max = cur.read_vec3_finite()?;
    let unk44 = cur.read_u32()?;
    let nverts = cur.read_u32()? as usize;
    if nverts > MAX_ROAD_VERTS {
        return Err(format!("nverts {nverts} exceeds cap {MAX_ROAD_VERTS}"));
    }
    let vert_bytes = nverts
        .checked_mul(32)
        .ok_or_else(|| "vert_bytes overflow".to_owned())?;
    if vert_bytes > cur.remaining() {
        return Err(format!(
            "nverts {nverts} requires {vert_bytes} B, only {} B remaining",
            cur.remaining()
        ));
    }

    let mut verts = Vec::with_capacity(nverts);
    for _ in 0..nverts {
        let local_pos = cur.read_vec3_finite()?;
        let t0_u = cur.read_f32_raw()?;
        let t0_v = cur.read_f32_raw()?;
        let t1_u = cur.read_f32_raw()?;
        let t1_v = cur.read_f32_raw()?;
        let alpha_raw = cur.read_f32_raw()?;
        verts.push(RoadVertex {
            local_pos,
            tex0: [
                if t0_u.is_finite() { t0_u } else { f32::NAN },
                if t0_v.is_finite() { t0_v } else { f32::NAN },
            ],
            tex1: [
                if t1_u.is_finite() { t1_u } else { f32::NAN },
                if t1_v.is_finite() { t1_v } else { f32::NAN },
            ],
            alpha: if alpha_raw.is_finite() { alpha_raw } else { 0.0 },
        });
    }

    let mut anomaly = None;
    let first_u32 = cur.read_u32()? as usize;
    let rem_after_u32 = cur.remaining();

    let (indices, nbatch) = {
        let is_omitted_nidx = if let Some(idx_bytes) = first_u32
            .checked_mul(2)
            .filter(|&ib| {
                first_u32 <= MAX_ROAD_INDICES
                    && ib.checked_add(4).is_some_and(|min_rem| min_rem <= rem_after_u32)
            }) {
            let nbatch_off = cur
                .pos
                .checked_add(idx_bytes)
                .ok_or_else(|| "road mesh batch offset overflow".to_owned())?;
            if let Some(nb_end) = nbatch_off.checked_add(4) {
                if nb_end <= bytes.len() {
                    let nb = u32::from_le_bytes([
                        bytes[nbatch_off],
                        bytes[nbatch_off + 1],
                        bytes[nbatch_off + 2],
                        bytes[nbatch_off + 3],
                    ]) as usize;
                    let expected_end = nb
                        .checked_mul(24)
                        .and_then(|bb| nb_end.checked_add(bb));
                    expected_end != Some(bytes.len()) || nb > MAX_ROAD_BATCHES
                } else {
                    true
                }
            } else {
                true
            }
        } else {
            true
        };

        if !is_omitted_nidx {
            let mut indices = Vec::with_capacity(first_u32);
            for _ in 0..first_u32 {
                let idx = cur.read_u16()?;
                if usize::from(idx) >= nverts {
                    return Err(format!(
                        "road mesh index {idx} out of bounds for {nverts} verts"
                    ));
                }
                indices.push(idx);
            }
            let nb = cur.read_u32()? as usize;
            (indices, nb)
        } else {
            let expected_batch_bytes = first_u32
                .checked_mul(24)
                .ok_or_else(|| "batch_bytes overflow".to_owned())?;
            if rem_after_u32 == expected_batch_bytes && first_u32 <= MAX_ROAD_BATCHES {
                anomaly = Some(RoadMeshAnomaly::OmittedNidx);
                (Vec::new(), first_u32)
            } else {
                return Err(format!(
                    "road mesh failed standard and omitted-nidx EOF checks (first_u32={first_u32}, rem={rem_after_u32})"
                ));
            }
        }
    };

    if nbatch > MAX_ROAD_BATCHES {
        return Err(format!("nbatch {nbatch} exceeds cap {MAX_ROAD_BATCHES}"));
    }
    let batch_bytes = nbatch
        .checked_mul(24)
        .ok_or_else(|| "batch_bytes overflow".to_owned())?;
    if batch_bytes != cur.remaining() {
        return Err(format!(
            "road mesh batch bytes mismatch: expected {batch_bytes}, remaining {}",
            cur.remaining()
        ));
    }

    let mut batches = Vec::with_capacity(nbatch);
    for _ in 0..nbatch {
        let idx_start = cur.read_u32()?;
        let idx_count = cur.read_u32()?;
        let b_radius = cur.read_f32_finite()?;
        let center = cur.read_vec3_finite()?;
        let end_idx = idx_start
            .checked_add(idx_count)
            .ok_or_else(|| "batch index range overflow".to_owned())?;
        if (end_idx as usize) > indices.len() {
            return Err(format!(
                "batch range {}..{} exceeds indices len {}",
                idx_start,
                end_idx,
                indices.len()
            ));
        }
        batches.push(RoadBatch {
            idx_start,
            idx_count,
            radius: b_radius,
            center,
        });
    }

    if cur.remaining() != 0 {
        return Err(format!(
            "road mesh has {} trailing bytes",
            cur.remaining()
        ));
    }

    Ok(RoadCompiledMesh {
        version_major,
        version_minor,
        pos,
        radius,
        bbox_min,
        bbox_max,
        unk44,
        verts,
        indices,
        batches,
        anomaly,
    })
}

/// Strictly normalize a `compiledroads.con` mesh path for lookup inside `client.zip`.
///
/// Rejects empty paths, `:`, `\0`, leading `/`/`\`, and any `..` segment, then
/// strips an optional `levels/<map>/` prefix (case-insensitive) and returns a
/// lowercase forward-slash relative path.
pub(crate) fn normalize_client_mesh_path(
    raw: &str,
    map_id: &str,
) -> std::result::Result<String, String> {
    let trimmed = raw.trim().trim_matches('"').trim_matches('\'');
    if trimmed.is_empty() {
        return Err("empty road mesh path".to_owned());
    }
    if trimmed.contains('\0') || trimmed.contains(':') {
        return Err(format!("unsafe road mesh path rejected: {raw:?}"));
    }
    let normalized = trimmed.replace('\\', "/");
    if normalized.starts_with('/') {
        return Err(format!("absolute road mesh path rejected: {raw:?}"));
    }
    let mut parts = Vec::new();
    for seg in normalized.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(format!("parent traversal in road mesh path rejected: {raw:?}"));
        }
        parts.push(seg.to_ascii_lowercase());
    }
    if parts.is_empty() {
        return Err(format!("empty normalized road mesh path: {raw:?}"));
    }
    let joined = parts.join("/");
    let map_lower = map_id.to_ascii_lowercase();
    let dir_only = format!("levels/{map_lower}");
    let prefix = format!("{dir_only}/");
    let stripped = if joined == dir_only {
        ""
    } else {
        joined.strip_prefix(&prefix).unwrap_or(&joined)
    };
    if stripped.is_empty() {
        return Err(format!("road mesh path resolves to empty entry: {raw:?}"));
    }
    Ok(stripped.to_owned())
}

#[derive(Debug, Clone, Default, PartialEq)]
#[allow(dead_code)]
pub(crate) struct RoadTemplateDef {
    pub(crate) name: String,
    pub(crate) width_m: Option<f64>,
    pub(crate) material: Option<String>,
    pub(crate) primary_texture: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RoadSurface {
    Excluded,
    Dirt,
    Paved,
}

/// Parse `RoadTemplate` definitions from a `.con` script.
///
/// Note: PR:BF2 `roads/splines/*.con` files wrap `RoadTemplate.*` inside
/// `if v_arg1 == BF2Editor ... endIf`, so this uses [`bf2_active_lines`]
/// (not `bf2_non_editor_lines`).
pub(crate) fn parse_road_templates_from_text(
    text: &str,
    out: &mut HashMap<String, RoadTemplateDef>,
) {
    let mut current: Option<RoadTemplateDef> = None;
    let mut is_primary_tex = true;

    let flush = |cur: &mut Option<RoadTemplateDef>, out: &mut HashMap<String, RoadTemplateDef>| {
        if let Some(def) = cur.take() {
            if !def.name.is_empty() {
                out.insert(def.name.to_ascii_lowercase(), def);
            }
        }
    };

    for line in bf2_active_lines(text) {
        let lower = line.to_ascii_lowercase();
        if lower == "roadtemplate.createinstance" || lower.starts_with("roadtemplate.createinstance ")
        {
            flush(&mut current, out);
            current = Some(RoadTemplateDef::default());
            is_primary_tex = true;
            continue;
        }
        let Some(def) = current.as_mut() else {
            // Some hand-edited `.con` files start directly with `RoadTemplate.SetName`
            // without `CreateInstance`; initialize lazily if we see `RoadTemplate.SetName`.
            if lower.starts_with("roadtemplate.setname ") {
                if let Some((_, raw_name)) = line.split_once(char::is_whitespace) {
                    let name = raw_name.trim().trim_matches('"').trim_matches('\'');
                    if !name.is_empty() {
                        current = Some(RoadTemplateDef {
                            name: name.to_owned(),
                            ..Default::default()
                        });
                        is_primary_tex = true;
                    }
                }
            }
            continue;
        };

        if lower.starts_with("roadtemplate.setname ") {
            if let Some((_, raw_name)) = line.split_once(char::is_whitespace) {
                let name = raw_name.trim().trim_matches('"').trim_matches('\'');
                if !name.is_empty() {
                    def.name = name.to_owned();
                }
            }
        } else if let Some(rest) = lower.strip_prefix("roadtemplate.setwidth ") {
            if let Ok(w) = rest.trim().parse::<f64>() {
                if w.is_finite() {
                    def.width_m = Some(w.clamp(0.5, 100.0));
                }
            }
        } else if let Some(rest) = lower.strip_prefix("roadtemplate.setmaterial ") {
            let mat = rest.trim().trim_matches('"').trim_matches('\'');
            if !mat.is_empty() {
                def.material = Some(mat.to_owned());
            }
        } else if let Some(rest) = lower.strip_prefix("roadtemplate.setisprimarytexture ") {
            is_primary_tex = rest.trim() == "1";
        } else if let Some(rest) = lower.strip_prefix("roadtemplatetexture.settexturefile ") {
            let tex = rest
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .replace('\\', "/");
            if !tex.is_empty() && (is_primary_tex || def.primary_texture.is_none()) {
                def.primary_texture = Some(tex);
            }
        }
    }

    flush(&mut current, out);
}

fn load_road_templates_from_zip(
    zip_path: &Path,
    splines_only: bool,
    out: &mut HashMap<String, RoadTemplateDef>,
) -> Result<()> {
    if !zip_path.is_file() {
        return Ok(());
    }
    let mut zip = ZipArchive::new(BufReader::new(File::open(zip_path)?))?;
    for idx in 0..zip.len() {
        let (norm, is_con) = {
            let file = zip.by_index(idx)?;
            let norm = file.name()?.replace('\\', "/").to_ascii_lowercase();
            let is_con = norm.ends_with(".con") && !norm.ends_with("_compiled.con");
            (norm, is_con)
        };
        if !is_con {
            continue;
        }
        if splines_only && !norm.starts_with("roads/splines/") {
            continue;
        }
        let file = zip.by_index(idx)?;
        let bytes = match read_zip_entry_capped(file, &norm, MAX_ZIP_ENTRY_BYTES) {
            Ok(b) => b,
            Err(err) => {
                eprintln!("warning: skipping RoadTemplate {norm}: {err}");
                continue;
            }
        };
        let text: String = bytes.into_iter().map(char::from).collect();
        if text.to_ascii_lowercase().contains("roadtemplate.") {
            parse_road_templates_from_text(&text, out);
        }
    }
    Ok(())
}

/// Explicit non-road decal/marking/crater/court/helipad/line/parking/track deny-list
/// verified across all 111 `compiledroads.con` templates in PR:BF2 v1.9.0.1.
fn is_excluded_road_decal(name_lower: &str) -> bool {
    matches!(
        name_lower,
        "2cratercircle"
            | "cratercircle"
            | "2explosion_markbig_xpack"
            | "explosion_markbig_xpack"
            | "explosion_mark_xpack"
            | "stains_xpack"
            | "oilstain"
            | "leaf_xpack"
            | "manhole"
            | "trench"
            | "rubber_matting_3x4"
            | "rubber_matting_6x8"
            | "tennis_court"
            | "basket_court"
            | "helipad"
            | "parkinglots"
            | "parallel_parking"
            | "parellel_parking_xpack"
            | "rr_parkingspaces_single_xp2"
            | "pedestriancrossing"
            | "road_edge_xpack"
            | "dashedlines_roads_xpack"
            | "airport_dashedline_xpack"
            | "airport_dashedmulti_xpack"
            | "airport_solidline_xpack"
            | "industrial"
            | "industrial_line"
            | "industrial_line_dashed1"
            | "industrial_line_dashed2"
            | "industrial_line_stripes"
            | "industrial_line_thick"
            | "industrial_arrow_up"
            | "industrial_arrow_left"
            | "industrial_arrow_right"
            | "skidmark_tracks_xpack"
            | "tracks01_xpack"
            | "tracks"
            | "construction_tracks_xpack"
    ) || name_lower.contains("explosion_mark")
        || name_lower.contains("cratercircle")
        || name_lower.contains("oilstain")
        || name_lower.contains("skidmark")
        || name_lower.contains("rubber_matting")
        || name_lower.contains("parkinglots")
        || name_lower.contains("parallel_parking")
        || name_lower.contains("parellel_parking")
        || name_lower.contains("parkingspaces")
        || name_lower.contains("pedestriancrossing")
        || name_lower.contains("industrial_line")
        || name_lower.contains("industrial_arrow")
        || name_lower.contains("dashedline")
        || name_lower.contains("solidline")
        || name_lower.contains("dashedmulti")
}

/// Classify a `compiledroads.con` `RoadTemplate` into `Excluded`, `Dirt`, or `Paved`.
pub(crate) fn classify_road_template(name: &str, def: Option<&RoadTemplateDef>) -> RoadSurface {
    let n = name.trim().to_ascii_lowercase();
    if is_excluded_road_decal(&n) {
        return RoadSurface::Excluded;
    }

    if let Some(d) = def {
        if let Some(mat) = d.material.as_deref() {
            match mat.to_ascii_lowercase().as_str() {
                "tarmac" => return RoadSurface::Paved,
                "dirt" | "gravel" | "sand" | "rock" => return RoadSurface::Dirt,
                _ => {}
            }
        }
        if let Some(tex) = d.primary_texture.as_deref() {
            let tl = tex.to_ascii_lowercase();
            if tl.contains("tarmac_sandy") {
                return RoadSurface::Dirt;
            }
            if tl.contains("tarmac")
                || tl.contains("road_desert_2lane")
                || tl.contains("runway")
                || tl.contains("taxiway")
                || tl.contains("highway")
            {
                return RoadSurface::Paved;
            }
            if tl.contains("dirt")
                || tl.contains("sand")
                || tl.contains("gravel")
                || tl.contains("mud")
                || tl.contains("stone")
            {
                return RoadSurface::Dirt;
            }
        }
    }

    // Explicit paved names precede generic `sand` checks so `*_burning_sands`
    // tarmac roads aren't misclassified by the substring `"sand"`.
    if n.contains("tarmac")
        || n.contains("highway")
        || n.contains("runway")
        || n.contains("taxiway")
        || n.contains("paved")
        || n.contains("onramp")
        || n.contains("onlaneroad")
        || n.contains("kartoshechka")
        || n.contains("city_temp_road")
        || n.contains("airport_road")
        || n.contains("testroadtemplate")
        || n.contains("muttrah_")
        || n == "afghan1"
        || n.contains("afghan_wide")
        || n.contains("burning_sands")
    {
        return RoadSurface::Paved;
    }

    if n.contains("sandyroad")
        || n.contains("dirt")
        || n.contains("sand")
        || n.contains("gravel")
        || n.contains("mud")
        || n.contains("stone")
        || n.contains("path")
    {
        return RoadSurface::Dirt;
    }

    RoadSurface::Dirt
}

#[derive(Debug, Clone)]
struct CompiledRoadEntry {
    template: String,
    mesh_path: String,
}

fn parse_compiledroads_con(text: &str) -> Vec<CompiledRoadEntry> {
    let mut out = Vec::new();
    let mut cur_tpl: Option<String> = None;
    let mut cur_mesh: Option<String> = None;

    let flush = |tpl: &mut Option<String>,
                 mesh: &mut Option<String>,
                 out: &mut Vec<CompiledRoadEntry>| {
        if let (Some(t), Some(m)) = (tpl.take(), mesh.take()) {
            out.push(CompiledRoadEntry {
                template: t,
                mesh_path: m,
            });
        } else {
            *tpl = None;
            *mesh = None;
        }
    };

    for line in bf2_non_editor_lines(text) {
        let lower = line.to_ascii_lowercase();
        if let Some(rest) = lower.strip_prefix("object.create ") {
            flush(&mut cur_tpl, &mut cur_mesh, &mut out);
            if let Some(tpl) = rest.split_whitespace().next() {
                let tpl = tpl.trim_matches('"').trim_matches('\'');
                if !tpl.is_empty() {
                    cur_tpl = Some(tpl.to_owned());
                }
            }
        } else if cur_tpl.is_some() {
            if lower.starts_with("object.geometry.loadmesh ") {
                if let Some((_, raw_mesh)) = line.split_once(char::is_whitespace) {
                    let mesh = raw_mesh.trim().trim_matches('"').trim_matches('\'');
                    if !mesh.is_empty() {
                        cur_mesh = Some(mesh.to_owned());
                    }
                }
            } else if let Some(rest) = lower.strip_prefix("object.absoluteposition ") {
                if let Some(v) = parse_vec3_slash(rest) {
                    if !v[0].is_finite() || !v[1].is_finite() || !v[2].is_finite() {
                        eprintln!("warning: ignoring non-finite absoluteposition in compiledroads.con");
                    }
                }
            }
        }
    }
    flush(&mut cur_tpl, &mut cur_mesh, &mut out);
    out
}

/// Exact PR:BF2 v1.9.0.1 `VehicleBridge` whitelist verified across all 84 maps.
///
/// Includes `deployable_csb_*` non-keyword assault bridges while excluding
/// `roadbridge3` (21 m concrete pier cap), `*_support`, `eod_bridgepole`, ship/carrier
/// bridges, docks/piers/buoys/ladders/`trestle01_dest`, and all narrow `Footbridge`
/// templates (`rope_bridge*`, `eod_ropebridge*`, `corrugated_footbridge`, `*_walkway*`).
pub(crate) fn is_vehicle_bridge_template(name: &str) -> bool {
    matches!(
        name.trim().to_ascii_lowercase().as_str(),
        "roadbridge1"
            | "roadbridge2"
            | "bridge_section"
            | "bridge_end"
            | "highway_bridge_head"
            | "highway_bridge_low_head"
            | "highway_bridge_low_segment"
            | "highway_bridge_low_segment_nondest"
            | "highway_bridge_low_segment_static"
            | "highway_bridge_middle"
            | "highway_bridge_segment"
            | "highway_bridge_segment_nondest"
            | "highway_bridge_slipway"
            | "wooden_bridge_head1"
            | "wooden_bridge_head2"
            | "wooden_bridge_segment"
            | "wooden_bridge_segment_nondest"
            | "woodsteel_bridge_head"
            | "woodsteel_bridge_segment"
            | "woodsteel_bridge_segment_static"
            | "rural_bridge_5m"
            | "rural_bridge_10m"
            | "stonebridge"
            | "stonebridge_dest"
            | "stonebridge_nondest"
            | "stonebridge_nondest_fix"
            | "lrg_stonebridge"
            | "lrg_stonebridge_head"
            | "lrg_stonebridge_nondest"
            | "afghannorth_stonebridgedest"
            | "bgf_stonebridge_3w_part"
            | "musa_qala_bridge"
            | "eod_bridge_big"
            | "termez_bridge_end"
            | "termez_bridge_span"
            | "dam_bridge_base1"
            | "dam_bridge_base2"
            | "dam_bridge_part1"
            | "dam_bridge_part2"
            | "xp2_coveredbridge_01"
            | "xp2_highwaybridge_01"
            | "xp2_highwaybridge_02"
            | "xp2_interchange_01"
            | "xp2_interchange_02"
            | "xp2_interchange_03"
            | "xp2_metalbridge"
            | "xp2_metalbridge_ramp"
            | "deployable_csb_no10"
            | "deployable_csb_no10_dds"
            | "deployable_csb_no10_sds"
            | "deployable_csb_no10_trestle"
            | "deployable_csb_no10_trestle_sds"
            | "deployable_csb_no11"
            | "deployable_csb_no11_dds"
            | "deployable_csb_no11_sds"
    )
}

#[inline]
fn stamp_max_road(buf: &mut [u8], gs: usize, ix: usize, iy: usize, val: u8) {
    if ix < gs && iy < gs {
        let idx = iy * gs + ix;
        if val > buf[idx] {
            buf[idx] = val;
        }
    }
}

fn rasterize_edge_supercover_road(
    a: [f64; 2],
    b: [f64; 2],
    gs: usize,
    buf: &mut [u8],
    val: u8,
) {
    let extent = gs as f64;
    let Some((t0, t1)) = clip_edge_2d(a[0], a[1], b[0], b[1], extent) else {
        return;
    };
    let sx = (a[0] + (b[0] - a[0]) * t0).clamp(0.0, extent);
    let sy = (a[1] + (b[1] - a[1]) * t0).clamp(0.0, extent);
    let ex = (a[0] + (b[0] - a[0]) * t1).clamp(0.0, extent);
    let ey = (a[1] + (b[1] - a[1]) * t1).clamp(0.0, extent);

    let gs_i = gs as isize;
    let dx = ex - sx;
    let dy = ey - sy;
    let dist = dx.hypot(dy);
    if !dist.is_finite() || dist <= 1e-12 {
        let ix = (sx.floor() as isize).clamp(0, gs_i - 1) as usize;
        let iy = (sy.floor() as isize).clamp(0, gs_i - 1) as usize;
        stamp_max_road(buf, gs, ix, iy, val);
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
    let max_steps = 2 * gs + 4;

    for _ in 0..max_steps {
        if ix < 0 || iy < 0 || ix >= gs_i || iy >= gs_i {
            break;
        }
        stamp_max_road(buf, gs, ix as usize, iy as usize, val);
        let next_s = t_max_x.min(t_max_y);
        if next_s >= dist {
            break;
        }
        if t_max_x < t_max_y {
            ix += step_x;
            t_max_x += t_delta_x;
        } else if t_max_y < t_max_x {
            iy += step_y;
            t_max_y += t_delta_y;
        } else {
            let nx = ix + step_x;
            let ny = iy + step_y;
            if nx >= 0 && nx < gs_i {
                stamp_max_road(buf, gs, nx as usize, iy as usize, val);
            }
            if ny >= 0 && ny < gs_i {
                stamp_max_road(buf, gs, ix as usize, ny as usize, val);
            }
            ix = nx;
            t_max_x += t_delta_x;
            iy = ny;
            t_max_y += t_delta_y;
        }
    }
}

/// Conservatively rasterize one 2D triangle in cell units `[0, gs]^2` with max-priority merge.
pub(crate) fn rasterize_triangle_2d_max(
    p0: [f64; 2],
    p1: [f64; 2],
    p2: [f64; 2],
    gs: usize,
    buf: &mut [u8],
    val: u8,
) {
    if gs == 0 {
        return;
    }
    for p in [p0, p1, p2] {
        if !p[0].is_finite() || !p[1].is_finite() {
            return;
        }
    }
    let extent = gs as f64;
    let min_x = p0[0].min(p1[0]).min(p2[0]);
    let max_x = p0[0].max(p1[0]).max(p2[0]);
    let min_y = p0[1].min(p1[1]).min(p2[1]);
    let max_y = p0[1].max(p1[1]).max(p2[1]);
    if max_x < 0.0 || min_x > extent || max_y < 0.0 || min_y > extent {
        return;
    }

    let det = (p1[0] - p0[0]) * (p2[1] - p0[1]) - (p1[1] - p0[1]) * (p2[0] - p0[0]);
    if det.abs() > 1e-9 {
        let inv_det = 1.0 / det;
        let ix0 = (min_x.floor().max(0.0) as usize).min(gs - 1);
        let ix1 = (max_x.floor().clamp(0.0, extent - 1.0)) as usize;
        let iy0 = (min_y.floor().max(0.0) as usize).min(gs - 1);
        let iy1 = (max_y.floor().clamp(0.0, extent - 1.0)) as usize;

        for iy in iy0..=iy1 {
            let cy = iy as f64 + 0.5;
            for ix in ix0..=ix1 {
                let cx = ix as f64 + 0.5;
                let w0 = ((p1[0] - cx) * (p2[1] - cy) - (p1[1] - cy) * (p2[0] - cx)) * inv_det;
                let w1 = ((p2[0] - cx) * (p0[1] - cy) - (p2[1] - cy) * (p0[0] - cx)) * inv_det;
                let w2 = 1.0 - w0 - w1;
                if w0 >= -1e-7 && w1 >= -1e-7 && w2 >= -1e-7 {
                    stamp_max_road(buf, gs, ix, iy, val);
                }
            }
        }
    }

    rasterize_edge_supercover_road(p0, p1, gs, buf, val);
    rasterize_edge_supercover_road(p1, p2, gs, buf, val);
    rasterize_edge_supercover_road(p2, p0, gs, buf, val);
}

/// Rasterize upward-facing deck triangles of a bridge mesh in BF2 world space.
///
/// Uses DirectX left-handed outward normal `(c - a) × (b - a)` so top deck faces
/// point `+Y` and underside faces point `-Y` (`normal.y >= cos(35 deg)`).
pub(crate) fn rasterize_bridge_col_triangles(
    world_verts: &[[f64; 3]],
    faces: &[[u16; 3]],
    map_size_m: f64,
    gs: usize,
    buf: &mut [u8],
) {
    let grid_pts: Vec<[f64; 2]> = world_verts
        .iter()
        .map(|&v| {
            let mp = bf2_to_map(v[0], v[2], map_size_m);
            [mp.x / ROAD_CELL_SIZE_M, mp.y / ROAD_CELL_SIZE_M]
        })
        .collect();

    for &[i0, i1, i2] in faces {
        let (Some(&a), Some(&b), Some(&c)) = (
            world_verts.get(usize::from(i0)),
            world_verts.get(usize::from(i1)),
            world_verts.get(usize::from(i2)),
        ) else {
            continue;
        };
        let e1 = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
        let e2 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
        let nx = e1[1] * e2[2] - e1[2] * e2[1];
        let ny = e1[2] * e2[0] - e1[0] * e2[2];
        let nz = e1[0] * e2[1] - e1[1] * e2[0];
        let len = (nx * nx + ny * ny + nz * nz).sqrt();
        if !len.is_finite() || len <= 1e-8 {
            continue;
        }
        if ny / len >= COS_35_DEG {
            rasterize_triangle_2d_max(
                grid_pts[usize::from(i0)],
                grid_pts[usize::from(i1)],
                grid_pts[usize::from(i2)],
                gs,
                buf,
                RoadClass::Bridge as u8,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_bridge_instances(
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
    map_size_m: f64,
    gs: usize,
    buf: &mut [u8],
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

    if is_vehicle_bridge_template(&key) {
        if let Some((owner_idx, entry)) = resolve_mesh_entry(tpl, local, global) {
            if !is_blacklisted_template(&key, &entry.norm_path) {
                let mesh = if std::ptr::eq(owner_idx, local) {
                    local_cache.get_or_load(&local.archives, local_opened, entry)
                } else {
                    global_cache.get_or_load(&global.archives, global_opened, entry)
                };
                if let Some(mesh) = mesh {
                    if let Some(channel) = mesh.select_channel(tpl.collision_part) {
                        let world_verts: Vec<[f64; 3]> = channel
                            .verts
                            .iter()
                            .map(|&v| {
                                let r = mul_vec3_mat3(
                                    [f64::from(v[0]), f64::from(v[1]), f64::from(v[2])],
                                    wrot,
                                );
                                [r[0] + wpos[0], r[1] + wpos[1], r[2] + wpos[2]]
                            })
                            .collect();
                        rasterize_bridge_col_triangles(
                            &world_verts,
                            &channel.faces,
                            map_size_m,
                            gs,
                            buf,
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
            emit_bridge_instances(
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
                map_size_m,
                gs,
                buf,
            );
        }
    }

    visiting.remove(&key);
}

/// Pre-indexed global PR:BF2 static/common archives and `RoadTemplate` definitions
/// shared across all map extractions in a batch run.
pub(crate) struct GlobalRoadAssets {
    pub(crate) asset_index: AssetIndex,
    pub(crate) road_templates: HashMap<String, RoadTemplateDef>,
}

/// Index global PR:BF2 archives (`objects_common_server.zip`, `objects_statics_server.zip`)
/// and global `RoadTemplate` definitions from `objects_statics_server.zip!roads/splines/*.con`.
pub(crate) fn load_global_road_assets(content_dir: &Path) -> Result<GlobalRoadAssets> {
    if !content_dir.is_dir() {
        return Err(format!("PR:BF2 content directory not found: {}", content_dir.display()).into());
    }
    let mut asset_index = AssetIndex::default();
    for archive_name in ["objects_common_server.zip", "objects_statics_server.zip"] {
        let path = content_dir.join(archive_name);
        if !path.is_file() {
            return Err(format!("missing required PR:BF2 archive: {}", path.display()).into());
        }
        index_zip_archive(&path, &mut asset_index)?;
    }

    let mut road_templates = HashMap::new();
    let statics_zip = content_dir.join("objects_statics_server.zip");
    load_road_templates_from_zip(&statics_zip, true, &mut road_templates)?;

    Ok(GlobalRoadAssets {
        asset_index,
        road_templates,
    })
}

pub(crate) fn validate_road_grid_size(map_size_m: f64) -> Result<u16> {
    if !map_size_m.is_finite() || map_size_m <= 0.0 {
        return Err(format!("invalid map_size_m {map_size_m}").into());
    }
    let raw = (map_size_m / ROAD_CELL_SIZE_M).round();
    if !raw.is_finite() || raw <= 0.0 || raw > f64::from(MAX_ROAD_GRID) {
        return Err(format!(
            "road grid size {raw} out of range 1..={MAX_ROAD_GRID} for map_size_m={map_size_m}"
        )
        .into());
    }
    let grid_size = raw as u16;
    if (f64::from(grid_size) * ROAD_CELL_SIZE_M - map_size_m).abs() > 1e-3 {
        return Err(format!(
            "map_size_m={map_size_m} is not an integer multiple of {ROAD_CELL_SIZE_M} m"
        )
        .into());
    }
    Ok(grid_size)
}

fn build_sparse_road_grid(grid_size: u16, buf: &[u8]) -> Result<RoadGrid> {
    let gs = usize::from(grid_size);
    let tiles_per_edge = usize::from(grid_size.div_ceil(ROAD_TILE_DIM as u16));
    let mut tiles = Vec::new();

    for ty in 0..tiles_per_edge {
        for tx in 0..tiles_per_edge {
            let mut classes = Box::new([0u8; ROAD_TILE_CELLS]);
            let mut any_nonzero = false;
            for ly in 0..ROAD_TILE_DIM {
                let iy = ty * ROAD_TILE_DIM + ly;
                if iy >= gs {
                    continue;
                }
                for lx in 0..ROAD_TILE_DIM {
                    let ix = tx * ROAD_TILE_DIM + lx;
                    if ix >= gs {
                        continue;
                    }
                    let val = buf[iy * gs + ix];
                    if val != 0 {
                        classes[ly * ROAD_TILE_DIM + lx] = val;
                        any_nonzero = true;
                    }
                }
            }
            if any_nonzero {
                tiles.push(RoadTile {
                    tx: tx as u16,
                    ty: ty as u16,
                    classes,
                });
            }
        }
    }

    Ok(RoadGrid::new(grid_size, ROAD_CELL_SIZE_M, tiles)?)
}

/// Extract road splines and static vehicle bridges for one map using pre-loaded global assets.
pub(crate) fn extract_roads_with_global(
    mod_dir: &Path,
    map: &str,
    map_size_m: f64,
    global: &GlobalRoadAssets,
    global_cache: &mut MeshCache,
    global_opened: &mut HashMap<usize, ZipArchive<BufReader<File>>>,
) -> Result<RoadGrid> {
    if !pr_assets::is_valid_map_id(map) {
        return Err(format!("invalid map id '{map}'").into());
    }
    let grid_size = validate_road_grid_size(map_size_m)?;
    let gs = usize::from(grid_size);
    let mut buf = vec![0u8; gs * gs];

    let level_dir = mod_dir.join("levels").join(map);
    let server_zip_path = level_dir.join("server.zip");
    if !server_zip_path.is_file() {
        return Err(format!("missing {}", server_zip_path.display()).into());
    }

    let mut server_zip = ZipArchive::new(BufReader::new(File::open(&server_zip_path)?))?;
    let mut compiledroads_name: Option<String> = None;
    let mut staticobjects_name: Option<String> = None;
    let mut serverarchives_name: Option<String> = None;
    for name in server_zip.file_names().filter_map(std::result::Result::ok) {
        if name.eq_ignore_ascii_case("compiledroads.con") {
            compiledroads_name = Some(name.into_owned());
        } else if name.eq_ignore_ascii_case("staticobjects.con") {
            staticobjects_name = Some(name.into_owned());
        } else if name.eq_ignore_ascii_case("serverarchives.con") {
            serverarchives_name = Some(name.into_owned());
        }
    }

    let mut local = AssetIndex::default();
    let mut extra_zips: Vec<PathBuf> = Vec::new();
    let local_objects_zip = level_dir.join("objects_server.zip");
    let local_objects_canon = if local_objects_zip.is_file() {
        let canon = fs::canonicalize(&local_objects_zip)?;
        extra_zips.push(canon.clone());
        Some(canon)
    } else {
        None
    };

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

    let mut local_road_templates = HashMap::new();
    if let Some(local_obj) = local_objects_canon.as_deref() {
        load_road_templates_from_zip(local_obj, false, &mut local_road_templates)?;
    }

    // 1. Rasterize compiled road splines from `compiledroads.con` + `client.zip`.
    if let Some(cr_name) = compiledroads_name {
        if let Some(cr_text) =
            read_zip_text_capped(&mut server_zip, &cr_name, MAX_ZIP_ENTRY_BYTES)?
        {
            let entries = parse_compiledroads_con(&cr_text);
            if !entries.is_empty() {
                let client_zip_path = level_dir.join("client.zip");
                if !client_zip_path.is_file() {
                    return Err(format!("missing {}", client_zip_path.display()).into());
                }
                let mut client_zip =
                    ZipArchive::new(BufReader::new(File::open(&client_zip_path)?))?;
                let mut client_entries: HashMap<String, String> = HashMap::new();
                for name in client_zip.file_names().filter_map(std::result::Result::ok) {
                    let norm = name.replace('\\', "/").to_ascii_lowercase();
                    client_entries.insert(norm, name.into_owned());
                }

                for entry in entries {
                    let tpl_key = entry.template.to_ascii_lowercase();
                    let tpl_def = local_road_templates
                        .get(&tpl_key)
                        .or_else(|| global.road_templates.get(&tpl_key));
                    let surface = classify_road_template(&entry.template, tpl_def);
                    let class_byte = match surface {
                        RoadSurface::Excluded => continue,
                        RoadSurface::Dirt => RoadClass::Dirt as u8,
                        RoadSurface::Paved => RoadClass::Paved as u8,
                    };

                    let norm_mesh = normalize_client_mesh_path(&entry.mesh_path, map)
                        .map_err(|err| format!("{map}: {err}"))?;
                    let Some(exact_name) = client_entries.get(&norm_mesh) else {
                        return Err(format!(
                            "{map}: compiledroads.con references missing client.zip mesh {norm_mesh:?}"
                        )
                        .into());
                    };
                    let Some(bytes) =
                        read_zip_bytes_capped(&mut client_zip, exact_name, MAX_ZIP_ENTRY_BYTES)?
                    else {
                        return Err(format!(
                            "{map}: failed to read client.zip mesh {exact_name:?}"
                        )
                        .into());
                    };
                    let mesh = parse_road_compiled(&bytes)
                        .map_err(|err| format!("{map}!{norm_mesh}: {err}"))?;
                    if mesh.indices.is_empty() || mesh.verts.is_empty() {
                        continue;
                    }

                    let grid_pts: Vec<[f64; 2]> = mesh
                        .verts
                        .iter()
                        .map(|v| {
                            let wx = f64::from(mesh.pos[0]) + f64::from(v.local_pos[0]);
                            let wz = f64::from(mesh.pos[2]) + f64::from(v.local_pos[2]);
                            let mp = bf2_to_map(wx, wz, map_size_m);
                            [mp.x / ROAD_CELL_SIZE_M, mp.y / ROAD_CELL_SIZE_M]
                        })
                        .collect();

                    for tri in mesh.indices.as_chunks::<3>().0 {
                        rasterize_triangle_2d_max(
                            grid_pts[usize::from(tri[0])],
                            grid_pts[usize::from(tri[1])],
                            grid_pts[usize::from(tri[2])],
                            gs,
                            &mut buf,
                            class_byte,
                        );
                    }
                }
            }
        }
    }

    // 2. Rasterize upward VehicleBridge deck faces from `staticobjects.con` + `.collisionmesh`.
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
                emit_bridge_instances(
                    &pl.template,
                    pl.pos,
                    wrot,
                    !pl.disable_children,
                    0,
                    &mut emitted,
                    &mut visiting,
                    &local,
                    &global.asset_index,
                    &mut local_cache,
                    global_cache,
                    &mut local_opened,
                    global_opened,
                    map_size_m,
                    gs,
                    &mut buf,
                );
            }
        }
    }

    build_sparse_road_grid(grid_size, &buf)
}

/// Extract road splines and static vehicle bridges for a single PR:BF2 map.
#[allow(dead_code)]
pub fn extract_roads(game: &Path, map: &str, map_size_m: f64) -> Result<RoadGrid> {
    let mod_dir = game.join("mods/pr");
    let global = load_global_road_assets(&mod_dir.join("content"))?;
    let mut global_cache = MeshCache::new();
    let mut global_opened = HashMap::new();
    extract_roads_with_global(
        &mod_dir,
        map,
        map_size_m,
        &global,
        &mut global_cache,
        &mut global_opened,
    )
}

/// Extract `.prroad` sidecars for all requested catalog maps (or all maps when `only` is empty).
pub(crate) fn extract_roads_all(
    game: &Path,
    out_dir: &Path,
    catalog: &MapCatalog,
    only: &[String],
) -> Result<()> {
    let mod_dir = game.join("mods/pr");
    let content_dir = mod_dir.join("content");
    let global = load_global_road_assets(&content_dir)?;
    eprintln!(
        "indexed {} templates, {} .collisionmesh paths, and {} road templates from global server zips",
        global.asset_index.templates.len(),
        global.asset_index.meshes_by_path.len(),
        global.road_templates.len()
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
        let outcome = extract_roads_with_global(
            &mod_dir,
            name,
            info.size,
            &global,
            &mut global_cache,
            &mut global_opened,
        )
        .and_then(|grid| {
            let encoded = encode_roads(&grid)?;
            let path = out_dir.join(format!("{name}.prroad"));
            fs::write(&path, &encoded)?;
            Ok((grid, encoded.len()))
        });

        match outcome {
            Ok((grid, bytes_len)) => {
                total_bytes += bytes_len;
                let (mut dirt_cells, mut paved_cells, mut bridge_cells) = (0usize, 0usize, 0usize);
                for idx in 0..grid.tile_count() {
                    if let Some(cells) = grid.tile_classes(idx) {
                        for &c in cells {
                            match RoadClass::from_u8(c) {
                                Some(RoadClass::Dirt) => dirt_cells += 1,
                                Some(RoadClass::Paved) => paved_cells += 1,
                                Some(RoadClass::Bridge) => bridge_cells += 1,
                                _ => {}
                            }
                        }
                    }
                }
                println!(
                    "{name}: {:.1} KB ({} tiles; dirt={dirt_cells}, paved={paved_cells}, bridge={bridge_cells})",
                    bytes_len as f64 / 1024.0,
                    grid.tile_count(),
                );
            }
            Err(err) => failed.push(format!("{name}: {err}")),
        }
    }

    if !failed.is_empty() {
        return Err(format!("road extraction failed:\n  {}", failed.join("\n  ")).into());
    }

    let has_prmaps = catalog
        .maps
        .keys()
        .any(|id| out_dir.join(format!("{id}.prmap")).is_file());
    if has_prmaps {
        let count = crate::write_manifest(out_dir, catalog)?;
        println!(
            "extracted roads ({:.2} MiB total) and refreshed {}/manifest.json ({count} maps)",
            total_bytes as f64 / (1024.0 * 1024.0),
            out_dir.display()
        );
    } else {
        println!(
            "extracted roads ({:.2} MiB total; manifest.json not rewritten because {} has no .prmap files)",
            total_bytes as f64 / (1024.0 * 1024.0),
            out_dir.display()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestVert = ([f32; 3], [f32; 2], [f32; 2], f32);

    fn build_road_compiled_bytes(
        verts: &[TestVert],
        indices: &[u16],
        batches: &[(u32, u32, f32, [f32; 3])],
        omit_nidx: bool,
    ) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&4u16.to_le_bytes()); // version_major
        out.extend_from_slice(&1u16.to_le_bytes()); // version_minor
        out.extend_from_slice(&10.0f32.to_le_bytes()); // pos.x
        out.extend_from_slice(&20.0f32.to_le_bytes()); // pos.y
        out.extend_from_slice(&30.0f32.to_le_bytes()); // pos.z
        out.extend_from_slice(&5.0f32.to_le_bytes()); // radius
        for v in [-1.0f32, -1.0, -1.0, 1.0, 1.0, 1.0] {
            out.extend_from_slice(&v.to_le_bytes()); // bbox_min, bbox_max
        }
        out.extend_from_slice(&0u32.to_le_bytes()); // unk44
        out.extend_from_slice(&(verts.len() as u32).to_le_bytes());
        for &(pos, t0, t1, alpha) in verts {
            for c in pos {
                out.extend_from_slice(&c.to_le_bytes());
            }
            for c in t0 {
                out.extend_from_slice(&c.to_le_bytes());
            }
            for c in t1 {
                out.extend_from_slice(&c.to_le_bytes());
            }
            out.extend_from_slice(&alpha.to_le_bytes());
        }
        if !omit_nidx {
            out.extend_from_slice(&(indices.len() as u32).to_le_bytes());
            for &idx in indices {
                out.extend_from_slice(&idx.to_le_bytes());
            }
        }
        out.extend_from_slice(&(batches.len() as u32).to_le_bytes());
        for &(start, count, rad, center) in batches {
            out.extend_from_slice(&start.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&rad.to_le_bytes());
            for c in center {
                out.extend_from_slice(&c.to_le_bytes());
            }
        }
        out
    }

    #[test]
    fn road_compiled_parses_standard_empty_and_omitted_nidx() {
        // 1. Standard layout
        let verts = vec![
            ([0.0, 0.0, 0.0], [0.0, 0.0], [0.0, 0.0], 1.0),
            ([2.0, 0.0, 0.0], [1.0, 0.0], [1.0, 0.0], 1.0),
            ([0.0, 0.0, 2.0], [0.5, 1.0], [0.5, 1.0], 0.5),
        ];
        let bytes = build_road_compiled_bytes(&verts, &[0, 1, 2], &[(0, 3, 5.0, [10.0, 20.0, 30.0])], false);
        let parsed = parse_road_compiled(&bytes).expect("standard road mesh");
        assert_eq!(parsed.anomaly, None);
        assert_eq!(parsed.verts.len(), 3);
        assert_eq!(parsed.indices, vec![0, 1, 2]);
        assert_eq!(parsed.batches.len(), 1);

        // 2. EmptyZeroBytes anomaly
        let empty = parse_road_compiled(&[]).expect("0-byte road mesh");
        assert_eq!(empty.anomaly, Some(RoadMeshAnomaly::EmptyZeroBytes));
        assert!(empty.verts.is_empty());
        assert!(empty.indices.is_empty());

        // 3. OmittedNidx anomaly (carentan!roads/usmaintracks6_compiled.mesh)
        let omitted = build_road_compiled_bytes(&verts, &[], &[(0, 0, 5.0, [10.0, 20.0, 30.0])], true);
        let parsed_omitted = parse_road_compiled(&omitted).expect("omitted-nidx anomaly");
        assert_eq!(parsed_omitted.anomaly, Some(RoadMeshAnomaly::OmittedNidx));
        assert_eq!(parsed_omitted.verts.len(), 3);
        assert!(parsed_omitted.indices.is_empty());
        assert_eq!(parsed_omitted.batches.len(), 1);
    }

    #[test]
    fn road_compiled_talbisah_nan_attributes_allowed_while_nan_geometry_rejected() {
        // Active road talbisah!roads/road40_compiled.mesh has finite geometry + quiet NaN in tex0/tex1/alpha.
        let nan_attr_verts = vec![
            ([0.0, 0.0, 0.0], [f32::NAN, 0.0], [f32::INFINITY, f32::NAN], f32::NAN),
            ([2.0, 0.0, 0.0], [1.0, f32::NEG_INFINITY], [0.0, 0.0], f32::INFINITY),
            ([0.0, 0.0, 2.0], [0.5, 0.5], [0.5, 0.5], 0.75),
        ];
        let ok_bytes = build_road_compiled_bytes(
            &nan_attr_verts,
            &[0, 1, 2],
            &[(0, 3, 5.0, [10.0, 20.0, 30.0])],
            false,
        );
        let parsed = parse_road_compiled(&ok_bytes).expect("talbisah partial-NaN attrs must succeed");
        assert!(parsed.verts[0].tex0[0].is_nan());
        assert_eq!(parsed.verts[0].alpha, 0.0);
        assert_eq!(parsed.verts[1].alpha, 0.0);
        assert_eq!(parsed.verts[2].alpha, 0.75);

        // Non-finite local_pos MUST be rejected.
        let nan_pos_verts = vec![
            ([f32::NAN, 0.0, 0.0], [0.0, 0.0], [0.0, 0.0], 1.0),
            ([2.0, 0.0, 0.0], [1.0, 0.0], [1.0, 0.0], 1.0),
            ([0.0, 0.0, 2.0], [0.5, 1.0], [0.5, 1.0], 1.0),
        ];
        let bad_pos = build_road_compiled_bytes(
            &nan_pos_verts,
            &[0, 1, 2],
            &[(0, 3, 5.0, [10.0, 20.0, 30.0])],
            false,
        );
        assert!(parse_road_compiled(&bad_pos).is_err());

        // Non-finite header pos MUST be rejected.
        let mut bad_hdr = ok_bytes.clone();
        bad_hdr[4..8].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(parse_road_compiled(&bad_hdr).is_err());

        // Non-finite batch center MUST be rejected.
        let bad_batch = build_road_compiled_bytes(
            &[
                ([0.0, 0.0, 0.0], [0.0, 0.0], [0.0, 0.0], 1.0),
                ([2.0, 0.0, 0.0], [1.0, 0.0], [1.0, 0.0], 1.0),
                ([0.0, 0.0, 2.0], [0.5, 1.0], [0.5, 1.0], 1.0),
            ],
            &[0, 1, 2],
            &[(0, 3, 5.0, [10.0, f32::INFINITY, 30.0])],
            false,
        );
        assert!(parse_road_compiled(&bad_batch).is_err());
    }

    #[test]
    fn road_compiled_rejects_malformed_truncated_overflow_and_trailing_bytes() {
        let verts = vec![
            ([0.0, 0.0, 0.0], [0.0, 0.0], [0.0, 0.0], 1.0),
            ([2.0, 0.0, 0.0], [1.0, 0.0], [1.0, 0.0], 1.0),
            ([0.0, 0.0, 2.0], [0.5, 1.0], [0.5, 1.0], 1.0),
        ];
        let valid = build_road_compiled_bytes(
            &verts,
            &[0, 1, 2],
            &[(0, 3, 5.0, [10.0, 20.0, 30.0])],
            false,
        );

        // Wrong version
        let mut bad_ver = valid.clone();
        bad_ver[0..2].copy_from_slice(&3u16.to_le_bytes());
        assert!(parse_road_compiled(&bad_ver).is_err());

        // Truncated header & trailing byte
        assert!(parse_road_compiled(&valid[..10]).is_err());
        assert!(parse_road_compiled(&valid[..valid.len() - 1]).is_err());
        let mut trailing = valid.clone();
        trailing.push(0);
        assert!(parse_road_compiled(&trailing).is_err());

        // u32::MAX nverts bomb
        let mut bomb = valid.clone();
        bomb[48..52].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(parse_road_compiled(&bomb).is_err());

        // OOB vertex index
        let bad_idx = build_road_compiled_bytes(
            &verts,
            &[0, 1, 9],
            &[(0, 3, 5.0, [10.0, 20.0, 30.0])],
            false,
        );
        assert!(parse_road_compiled(&bad_idx).is_err());

        // Batch range exceeds indices.len() or overflows u32
        let bad_batch_len = build_road_compiled_bytes(
            &verts,
            &[0, 1, 2],
            &[(0, 6, 5.0, [10.0, 20.0, 30.0])],
            false,
        );
        assert!(parse_road_compiled(&bad_batch_len).is_err());

        let bad_batch_wrap = build_road_compiled_bytes(
            &verts,
            &[0, 1, 2],
            &[(u32::MAX, 1, 5.0, [10.0, 20.0, 30.0])],
            false,
        );
        assert!(parse_road_compiled(&bad_batch_wrap).is_err());
    }

    #[test]
    fn normalize_client_mesh_path_strips_map_prefix_and_rejects_traversal() {
        assert_eq!(
            normalize_client_mesh_path(
                r"Levels\muttrah_city_2\Roads\Seafront_road1_1_compiled.mesh",
                "muttrah_city_2"
            )
            .unwrap(),
            "roads/seafront_road1_1_compiled.mesh"
        );
        assert_eq!(
            normalize_client_mesh_path("roads/2342_compiled.mesh", "adak").unwrap(),
            "roads/2342_compiled.mesh"
        );

        for bad in [
            "",
            "   ",
            "../foo.mesh",
            "levels/muttrah_city_2/../other/foo.mesh",
            "/roads/a.mesh",
            "\\roads\\a.mesh",
            "//server/share/a.mesh",
            "C:\\a.mesh",
            "roads/a\0.mesh",
            "levels/adak/",
        ] {
            assert!(
                normalize_client_mesh_path(bad, "adak").is_err(),
                "expected Err for {bad:?}"
            );
        }
    }

    #[test]
    fn road_template_parser_reads_editor_wrapped_con_and_clamps_width() {
        let con = r#"
if v_arg1 == BF2Editor
rem ** [RoadTemplate] - Muttrah_road **
RoadTemplate.CreateInstance
RoadTemplate.SetName "Muttrah_road"
RoadTemplate.SetWidth 10
RoadTemplate.SetMaterial Tarmac
RoadTemplate.SetIsPrimaryTexture 1
RoadTemplateTexture.SetTextureFile "objects\roads\textures\tarmac_mirror_muttrah"
RoadTemplate.SetIsPrimaryTexture 0
RoadTemplateTexture.SetTextureFile "objects\roads\textures\oman_tarmac_overlay"
endIf
if v_arg1 == BF2Editor
RoadTemplate.CreateInstance
RoadTemplate.SetName "tiny_wide"
RoadTemplate.SetWidth 999
RoadTemplate.SetMaterial Dirt
endIf
"#;
        let mut map = HashMap::new();
        parse_road_templates_from_text(con, &mut map);
        let muttrah = map.get("muttrah_road").expect("muttrah_road parsed");
        assert_eq!(muttrah.width_m, Some(10.0));
        assert_eq!(muttrah.material.as_deref(), Some("tarmac"));
        assert_eq!(
            muttrah.primary_texture.as_deref(),
            Some("objects/roads/textures/tarmac_mirror_muttrah")
        );
        let clamped = map.get("tiny_wide").expect("tiny_wide parsed");
        assert_eq!(clamped.width_m, Some(100.0));
        assert_eq!(clamped.material.as_deref(), Some("dirt"));
    }

    #[test]
    fn classifies_all_111_documented_road_templates_deterministically() {
        // Every single one of the 111 templates from docs / research-002-road-formats.md.
        let expected: [(&str, Option<&str>, RoadSurface); 111] = [
            ("2cratercircle", Some("Default"), RoadSurface::Excluded),
            ("2explosion_markbig_xpack", Some("Gravel"), RoadSurface::Excluded),
            ("ad_tarmac", Some("Tarmac"), RoadSurface::Paved),
            ("ad_tarmac_ason", Some("Tarmac"), RoadSurface::Paved),
            ("ad_tarmac_ason_small", Some("Tarmac"), RoadSurface::Paved),
            ("ad_tarmac_small", Some("Tarmac"), RoadSurface::Paved),
            ("afghan1", Some("Tarmac"), RoadSurface::Paved),
            ("afghan_road_tarmac", Some("Default"), RoadSurface::Paved),
            ("afghan_wide", Some("Tarmac"), RoadSurface::Paved),
            ("airport_dashedline_xpack", Some("Default"), RoadSurface::Excluded),
            ("airport_dashedmulti_xpack", Some("Default"), RoadSurface::Excluded),
            ("airport_road_01", Some("Default"), RoadSurface::Paved),
            ("airport_road_burning_sands", Some("Tarmac"), RoadSurface::Paved),
            ("airport_solidline_xpack", Some("Default"), RoadSurface::Excluded),
            ("basket_court", Some("Default"), RoadSurface::Excluded),
            ("bel_dirt_road", Some("Default"), RoadSurface::Dirt),
            ("BS_highway_burning", Some("Tarmac"), RoadSurface::Paved),
            ("bs_small_highway_xp2", Some("Tarmac"), RoadSurface::Paved),
            ("burning_sands", Some("Tarmac"), RoadSurface::Paved),
            ("burning_sands_airport_road", Some("Tarmac"), RoadSurface::Paved),
            ("burning_sands_small", Some("Tarmac"), RoadSurface::Paved),
            ("city_temp_road", Some("Default"), RoadSurface::Paved),
            ("construction_tracks_xpack", Some("Default"), RoadSurface::Excluded),
            ("cratercircle", Some("Default"), RoadSurface::Excluded),
            ("dashedlines_roads_xpack", Some("Default"), RoadSurface::Excluded),
            ("dirt_path_xpack", Some("Default"), RoadSurface::Dirt),
            ("dirt_road_dry", Some("Dirt"), RoadSurface::Dirt),
            ("dirt_road_dry_wet", Some("Dirt"), RoadSurface::Dirt),
            ("dirt_road_taraba", Some("Gravel"), RoadSurface::Dirt),
            ("Dirt_wetlands", Some("Dirt"), RoadSurface::Dirt),
            ("dirtroad", Some("Default"), RoadSurface::Dirt),
            ("dirtroad01_xpack", Some("Default"), RoadSurface::Dirt),
            ("dirtroad02_xpack", Some("Default"), RoadSurface::Dirt),
            ("dirtroad_bobcat", Some("Dirt"), RoadSurface::Dirt),
            ("Dirtroad_Dalian", Some("Default"), RoadSurface::Dirt),
            ("dirtroad_Daqing", Some("Default"), RoadSurface::Dirt),
            ("dirtroad_hades", Some("Dirt"), RoadSurface::Dirt),
            ("dirtroad_khamisiyah", Some("Sand"), RoadSurface::Dirt),
            ("Dirtroad_Kubra", Some("Default"), RoadSurface::Dirt),
            ("Dirtroad_Oman", Some("Default"), RoadSurface::Dirt),
            ("Dirtroad_underwater", Some("Default"), RoadSurface::Dirt),
            ("dirtroad_xpack_warlord", Some("Default"), RoadSurface::Dirt),
            ("dry_mud", Some("Default"), RoadSurface::Dirt),
            ("explosion_mark_xpack", Some("Default"), RoadSurface::Excluded),
            ("explosion_markbig_xpack", Some("Default"), RoadSurface::Excluded),
            ("forestPath_Daqing", Some("Default"), RoadSurface::Dirt),
            ("gravel_road_xpack", Some("Default"), RoadSurface::Dirt),
            ("helipad", Some("Default"), RoadSurface::Excluded),
            ("highway", Some("Default"), RoadSurface::Paved),
            ("highway_1x_marlin", Some("Tarmac"), RoadSurface::Paved),
            ("highway_marlin", Some("Tarmac"), RoadSurface::Paved),
            ("highway_xp2", Some("Default"), RoadSurface::Paved),
            ("hill_tarmac_fall", Some("Tarmac"), RoadSurface::Paved),
            ("industrial", Some("Default"), RoadSurface::Excluded),
            ("industrial_arrow_left", Some("Default"), RoadSurface::Excluded),
            ("industrial_arrow_right", Some("Default"), RoadSurface::Excluded),
            ("industrial_arrow_up", Some("Default"), RoadSurface::Excluded),
            ("industrial_line", Some("Default"), RoadSurface::Excluded),
            ("industrial_line_dashed1", Some("Default"), RoadSurface::Excluded),
            ("industrial_line_dashed2", Some("Default"), RoadSurface::Excluded),
            ("industrial_line_stripes", Some("Default"), RoadSurface::Excluded),
            ("industrial_line_thick", Some("Default"), RoadSurface::Excluded),
            ("kartoshechka", Some("Default"), RoadSurface::Paved),
            ("leaf_xpack", Some("Default"), RoadSurface::Excluded),
            ("manhole", Some("Default"), RoadSurface::Excluded),
            ("Muttrah_gasstaion", Some("Tarmac"), RoadSurface::Paved),
            ("Muttrah_road", Some("Tarmac"), RoadSurface::Paved),
            ("Muttrah_road_nocurb", Some("Default"), RoadSurface::Paved),
            ("Muttrah_street", Some("Tarmac"), RoadSurface::Paved),
            ("oilstain", Some("Default"), RoadSurface::Excluded),
            ("Onlaneroad", Some("Default"), RoadSurface::Paved),
            ("onramp", Some("Default"), RoadSurface::Paved),
            ("OSS_road_xpack2", Some("Default"), RoadSurface::Dirt),
            ("parallel_parking", Some("Default"), RoadSurface::Excluded),
            ("parellel_parking_xpack", Some("Default"), RoadSurface::Excluded),
            ("ParkingLots", Some("Default"), RoadSurface::Excluded),
            ("paved1lane", Some("Default"), RoadSurface::Paved),
            ("PedestrianCrossing", Some("Default"), RoadSurface::Excluded),
            ("road_dirt", Some("Dirt"), RoadSurface::Dirt),
            ("road_dry", Some("Dirt"), RoadSurface::Dirt),
            ("road_dry2", Some("Dirt"), RoadSurface::Dirt),
            ("road_dry_medium", Some("Dirt"), RoadSurface::Dirt),
            ("road_dry_small", Some("Dirt"), RoadSurface::Dirt),
            ("road_edge_xpack", Some("Default"), RoadSurface::Excluded),
            ("road_mud", Some("Dirt"), RoadSurface::Dirt),
            ("RR_ParkingSpaces_Single_XP2", Some("Tarmac"), RoadSurface::Excluded),
            ("Rubber_Matting_3x4", Some("Default"), RoadSurface::Excluded),
            ("Rubber_Matting_6x8", Some("Default"), RoadSurface::Excluded),
            ("runway", Some("Default"), RoadSurface::Paved),
            ("runway2", Some("Default"), RoadSurface::Paved),
            ("sand", Some("Sand"), RoadSurface::Dirt),
            ("sandyishdirt_xpack", Some("Default"), RoadSurface::Dirt),
            ("sandyroad", Some("Default"), RoadSurface::Dirt),
            ("sandyroad_02", Some("Sand"), RoadSurface::Dirt),
            ("skidmark_tracks_xpack", Some("Default"), RoadSurface::Excluded),
            ("stains_xpack", Some("Default"), RoadSurface::Excluded),
            ("stonePath_Daqing", Some("Default"), RoadSurface::Dirt),
            ("stonePath_Qinling", Some("Default"), RoadSurface::Dirt),
            ("stoneRoad_Qinling", Some("Default"), RoadSurface::Dirt),
            ("tarmac_Daqing", Some("Default"), RoadSurface::Paved),
            ("tarmac_large_marlin", Some("Tarmac"), RoadSurface::Paved),
            ("tarmac_marlin", Some("Tarmac"), RoadSurface::Paved),
            ("tarmac_muttrah_singlelane", Some("Tarmac"), RoadSurface::Paved),
            ("tarmac_oman", Some("Default"), RoadSurface::Paved),
            ("tarmac_snow_hiberna", Some("PR_snow_ground"), RoadSurface::Paved),
            ("taxiway", Some("Tarmac"), RoadSurface::Paved),
            ("tennis_court", Some("Default"), RoadSurface::Excluded),
            ("TestRoadTemplate", Some("Default"), RoadSurface::Paved),
            ("tracks", Some("Default"), RoadSurface::Excluded),
            ("tracks01_xpack", Some("Default"), RoadSurface::Excluded),
            ("Trench", Some("Default"), RoadSurface::Excluded),
        ];

        for &(name, mat, want) in &expected {
            let def = RoadTemplateDef {
                name: name.to_owned(),
                width_m: Some(10.0),
                material: mat.map(str::to_owned),
                primary_texture: None,
            };
            assert_eq!(
                classify_road_template(name, Some(&def)),
                want,
                "with def mismatch for {name}"
            );
            assert_eq!(
                classify_road_template(name, None),
                want,
                "fallback mismatch for {name}"
            );
        }

        // Map override (e.g. grostok overriding `road_dirt` with `afghan_tarmacV2`) promotes to Paved.
        let grostok_override = RoadTemplateDef {
            name: "road_dirt".to_owned(),
            width_m: Some(12.0),
            material: Some("Default".to_owned()),
            primary_texture: Some("objects/roads/textures/afghan_tarmacv2".to_owned()),
        };
        assert_eq!(
            classify_road_template("road_dirt", Some(&grostok_override)),
            RoadSurface::Paved
        );
    }

    #[test]
    fn bridge_lh_winding_accepts_cw_top_deck_and_rejects_ccw_underside() {
        let map_size_m = 128.0;
        let gs = 64usize; // 2.0 m cells; BF2 (0, 0) -> map (64, 64) -> cell (32, 32)

        // DirectX LH outward normal (c - a) x (b - a):
        // Top deck triangle matching real `roadbridge2.collisionmesh` winding:
        // a = (0, 5, 0) -> b = (4, 5, 0) -> c = (0, 5, 4) => (0,0,4) x (4,0,0) = (0, +16, 0) (+Y).
        let top_verts = [[0.0, 5.0, 0.0], [4.0, 5.0, 0.0], [0.0, 5.0, 4.0]];
        let mut buf_top = vec![0u8; gs * gs];
        rasterize_bridge_col_triangles(&top_verts, &[[0, 1, 2]], map_size_m, gs, &mut buf_top);
        assert!(
            buf_top.contains(&(RoadClass::Bridge as u8)),
            "top deck triangle must rasterize as Bridge"
        );

        // Opposite-winding underside triangle:
        // a = (0, 3, 0) -> b = (0, 3, 4) -> c = (4, 3, 0) => (4,0,0) x (0,0,4) = (0, -16, 0) (-Y).
        let bot_verts = [[0.0, 3.0, 0.0], [0.0, 3.0, 4.0], [4.0, 3.0, 0.0]];
        let mut buf_bot = vec![0u8; gs * gs];
        rasterize_bridge_col_triangles(&bot_verts, &[[0, 1, 2]], map_size_m, gs, &mut buf_bot);
        assert!(
            buf_bot.iter().all(|&v| v == 0),
            "CCW underside triangle must NOT rasterize"
        );

        // Vertical wall face (normal.y == 0) must also be rejected.
        let wall_verts = [[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 4.0, 0.0]];
        let mut buf_wall = vec![0u8; gs * gs];
        rasterize_bridge_col_triangles(&wall_verts, &[[0, 1, 2]], map_size_m, gs, &mut buf_wall);
        assert!(buf_wall.iter().all(|&v| v == 0));
    }

    #[test]
    fn bridge_classification_covers_csb_and_excludes_piers_and_footbridges() {
        for included in [
            "roadbridge1",
            "roadbridge2",
            "bridge_section",
            "bridge_end",
            "highway_bridge_segment",
            "wooden_bridge_head1",
            "woodsteel_bridge_segment",
            "rural_bridge_10m",
            "stonebridge_nondest",
            "musa_qala_bridge",
            "termez_bridge_end",
            "xp2_interchange_01",
            "deployable_csb_no10",
            "deployable_csb_no10_dds",
            "deployable_csb_no10_trestle_sds",
            "deployable_csb_no11",
            "deployable_csb_no11_sds",
        ] {
            assert!(
                is_vehicle_bridge_template(included),
                "expected VehicleBridge for {included}"
            );
        }

        for excluded in [
            "roadbridge3",
            "bridge_support",
            "highway_bridge_support",
            "wooden_bridge_support",
            "eod_bridgepole",
            "us_carrier_wasp_bridge",
            "gb_carrier_invincible_bridge",
            "xp1_ac_bridge_ext",
            "ch_ship_type75_lpd_bridge",
            "dock_straight_30m",
            "pier",
            "large_pier",
            "bouy",
            "crane_ladder",
            "trestle01_dest",
            "rope_bridge",
            "rope_bridge_v2",
            "eod_ropebridge_4",
            "eod_ropebridge_5",
            "corrugated_footbridge",
            "afghan_compbridge_8m",
            "bgf_woodbridge_simple_44m",
            "highway_bridge_walkway1",
            "highway_bridge_walkway2",
            "roadbridge_walkway",
            "xp1_walkway",
            "xp1_submarinepen_walkway",
        ] {
            assert!(
                !is_vehicle_bridge_template(excluded),
                "expected exclusion for {excluded}"
            );
        }
    }

    #[test]
    fn road_grid_priority_merge_and_sparse_tile_assembly() {
        let gs = 64usize;
        let mut buf = vec![0u8; gs * gs];

        // Dirt triangle over cells around (10..14, 10..14)
        rasterize_triangle_2d_max(
            [10.0, 10.0],
            [14.0, 10.0],
            [10.0, 14.0],
            gs,
            &mut buf,
            RoadClass::Dirt as u8,
        );
        // Paved overlaps part of Dirt
        rasterize_triangle_2d_max(
            [10.0, 10.0],
            [12.0, 10.0],
            [10.0, 12.0],
            gs,
            &mut buf,
            RoadClass::Paved as u8,
        );
        // Bridge overlaps a single corner, then Dirt tries to overwrite it -> Bridge must win!
        rasterize_triangle_2d_max(
            [10.0, 10.0],
            [10.8, 10.0],
            [10.0, 10.8],
            gs,
            &mut buf,
            RoadClass::Bridge as u8,
        );
        rasterize_triangle_2d_max(
            [10.0, 10.0],
            [14.0, 10.0],
            [10.0, 14.0],
            gs,
            &mut buf,
            RoadClass::Dirt as u8,
        );
        // Far tile (tx=1, ty=1)
        rasterize_triangle_2d_max(
            [40.0, 40.0],
            [42.0, 40.0],
            [40.0, 42.0],
            gs,
            &mut buf,
            RoadClass::Paved as u8,
        );

        let grid = build_sparse_road_grid(gs as u16, &buf).expect("valid RoadGrid");
        assert_eq!(grid.grid_size(), 64);
        assert_eq!(grid.cell_size_m(), 2.0);
        assert_eq!(grid.tile_coords(), &[(0, 0), (1, 1)]);
        assert_eq!(grid.class_at(20.5, 20.5), RoadClass::Bridge);
        assert_eq!(grid.class_at(22.5, 20.5), RoadClass::Paved);
        assert_eq!(grid.class_at(25.0, 21.0), RoadClass::Dirt);
        assert_eq!(grid.class_at(81.0, 81.0), RoadClass::Paved);
        assert_eq!(grid.class_at(2.0, 2.0), RoadClass::None);
    }

    #[test]
    fn validate_road_grid_size_rejects_invalid_map_extents() {
        assert_eq!(validate_road_grid_size(2048.0).unwrap(), 1024);
        assert_eq!(validate_road_grid_size(8192.0).unwrap(), 4096);
        assert!(validate_road_grid_size(0.0).is_err());
        assert!(validate_road_grid_size(-512.0).is_err());
        assert!(validate_road_grid_size(f64::NAN).is_err());
        assert!(validate_road_grid_size(f64::INFINITY).is_err());
        assert!(validate_road_grid_size(16384.0).is_err());
        assert!(validate_road_grid_size(1001.0).is_err());
    }
}
