//! Extract PR:BF2 Dome of Death (DOD) polygons AND per-layer asset availability
//! from `Levels/<map>/server.zip`, `mods/pr/python/game/realityconfig_local.py`,
//! and `mods/pr/content/objects_*_server.zip` into a compact `data/dod_layers.bin`.
//!
//! Verified PR:BF2 v1.9.0.1 engine rules applied:
//! - `realityassets.pyc`: `MORTAR_MAPAREA = [INSANE, HUGE, BIG]` (`map_size >= 2000 m`),
//!   `ASSET_SUPPLY_COST['mortar'] = 2` (only for factions listed in `SUPPLIES_TEMPLATES`).
//! - `gamemodes/skirmish.pyc`: `ASSET_TEAMS = []` (no deployables / mortars).
//! - `gamemodes/vehicles.pyc`: `ASSET_TEAMS = []`, `VEHICLES_KITS` (no mortars or grenadiers).
//! - `gamemodes/cnc.pyc`: `setAssetMapMaximum('mortar', 0)` (mortars disabled).
//! - `gamemodes/insurgency.pyc`: `checkAssetPlacementRestrictions` blocks mortars for
//!   attacking Team 2; only Insurgent Team 1 can build mortars.
//! - `realityconfig_local.py`: `MORTAR_TEMPLATES` (empty for `arf` and all `ww2*` factions)
//!   and `SUPPLIES_TEMPLATES` (unconventional `taliban`/`hamas`/`meinsurgent` need 0 crates).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::error::Error;
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::Path;

use pr_assets::encode_dod_catalog;
use pr_core::{
    DodCatalog, DodLayer, DodTeam, DodZone, LayerAssets, LayerEmplacement, LayerVehicleSpawn,
    MapCatalog, MortarStatus, WeaponCategory, WeaponsConfig,
};
use zip::ZipArchive;

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const VARIANT_SUFFIXES: [&str; 6] = ["_sp", "_night", "_vehicles", "_ziptie", "_iron", "_para"];

struct RawArea {
    team: Option<u8>,
    inverted: bool,
    vehicles: Option<u8>,
    points: Vec<[f32; 2]>,
}

/// Strip variant suffixes (`_sp`, `_night`, `_ziptie`, etc.) matching `extract.py`.
fn base_faction(raw: &str) -> String {
    let mut name = raw.trim_matches('"').to_ascii_lowercase();
    loop {
        let mut trimmed = false;
        for suffix in VARIANT_SUFFIXES {
            if let Some(stripped) = name.strip_suffix(suffix) {
                name = stripped.to_owned();
                trimmed = true;
                break;
            }
        }
        if !trimmed {
            return name;
        }
    }
}

/// Read the PR version string from `mods/pr/mod.desc`.
fn read_game_version(mod_dir: &Path) -> String {
    let Ok(bytes) = fs::read(mod_dir.join("mod.desc")) else {
        return "unknown".to_owned();
    };
    let text = String::from_utf8_lossy(&bytes);
    if let Some(start) = text.find("<version>") {
        let after = &text[start + "<version>".len()..];
        if let Some(end) = after.find('<') {
            return after[..end].trim().to_owned();
        }
    }
    "unknown".to_owned()
}

struct DeployableConfig {
    mortar_by_faction: HashMap<String, Option<String>>,
    crate_factions: HashSet<String>,
}

/// Parse `C['MORTAR_TEMPLATES']` and `C['SUPPLIES_TEMPLATES']` from `realityconfig_local.py`.
fn parse_python_deployable_config(mod_dir: &Path) -> Result<DeployableConfig> {
    let path = mod_dir.join("python/game/realityconfig_local.py");
    let raw = fs::read(&path)?;
    let text: String = raw.into_iter().map(char::from).collect();

    let extract_dict = |key: &str| -> Result<&str> {
        let marker = format!("C['{key}'] = {{");
        let start = text
            .find(&marker)
            .ok_or_else(|| format!("{marker} missing in {}", path.display()))?;
        let rest = &text[start + marker.len()..];
        let end = rest
            .find("\n}")
            .ok_or_else(|| format!("unterminated {key} dict"))?;
        Ok(&rest[..end])
    };

    let mut mortar_by_faction: HashMap<String, Option<String>> = HashMap::new();
    for line in extract_dict("MORTAR_TEMPLATES")?.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((lhs, rhs)) = trimmed.split_once(':') else {
            continue;
        };
        let Some(faction) = single_quoted(lhs) else {
            continue;
        };
        let template = single_quoted(rhs).and_then(mortar_template_to_weapon_id);
        mortar_by_faction.insert(faction.to_ascii_lowercase(), template.map(str::to_owned));
    }

    let mut crate_factions: HashSet<String> = HashSet::new();
    for line in extract_dict("SUPPLIES_TEMPLATES")?.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        if trimmed.is_empty() {
            continue;
        }
        let Some((lhs, rhs)) = trimmed.split_once(':') else {
            continue;
        };
        if rhs.trim().trim_end_matches(',').trim() == "[]" {
            continue;
        }
        if let Some(faction) = single_quoted(lhs) {
            crate_factions.insert(faction.to_ascii_lowercase());
        }
    }

    Ok(DeployableConfig {
        mortar_by_faction,
        crate_factions,
    })
}

fn single_quoted(text: &str) -> Option<&str> {
    let start = text.find('\'')? + 1;
    let rest = &text[start..];
    let end = rest.find('\'')?;
    Some(&rest[..end])
}

fn mortar_template_to_weapon_id(template: &str) -> Option<&'static str> {
    match template.to_ascii_lowercase().as_str() {
        "deployable_mortar_m252" => Some("mortar_m252"),
        "deployable_mortar_pp87" => Some("mortar_pp87"),
        "deployable_mortar_2b141_podnos" => Some("mortar_2b14"),
        "deployable_mortar_m252_ins" => Some("mortar_insurgent"),
        _ => None,
    }
}

/// Discover every PR:BF2 vehicle template that carries large or light supply crates
/// by scanning `.tweak` files in `mods/pr/content/objects_*_server.zip`.
fn discover_supply_carriers(mod_dir: &Path) -> Result<HashSet<String>> {
    let content = mod_dir.join("content");
    let mut droppers: HashSet<String> = HashSet::new();
    let mut vehicle_archives = Vec::new();

    for entry in fs::read_dir(&content)?.flatten() {
        let path = entry.path();
        let Some(fname) = path.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let lower = fname.to_ascii_lowercase();
        if !lower.ends_with("_server.zip") {
            continue;
        }
        if lower.starts_with("objects_vehicles") {
            vehicle_archives.push(path.clone());
        }
        if !(lower.starts_with("objects_vehicles")
            || lower.starts_with("objects_weapons")
            || lower.starts_with("objects_common"))
        {
            continue;
        }
        let mut zip = ZipArchive::new(BufReader::new(File::open(&path)?))?;
        for idx in 0..zip.len() {
            let mut file = zip.by_index(idx)?;
            if !file.name()?.to_ascii_lowercase().ends_with(".tweak") {
                continue;
            }
            let mut raw = Vec::new();
            file.read_to_end(&mut raw)?;
            let text: String = raw.into_iter().map(char::from).collect();
            let mut active_tpl: Option<String> = None;
            for line in bf2_active_lines(&text) {
                let lower_line = line.to_ascii_lowercase();
                if let Some(rest) = lower_line
                    .strip_prefix("objecttemplate.create ")
                    .or_else(|| lower_line.strip_prefix("objecttemplate.activesafe "))
                {
                    let mut parts = rest.split_whitespace();
                    let _kind = parts.next();
                    if let Some(name) = parts.next() {
                        active_tpl = Some(name.to_owned());
                    }
                } else if let Some(rest) = lower_line.strip_prefix("objecttemplate.projectiletemplate ")
                {
                    let proj = rest.trim();
                    if proj.contains("pr_supply_crate") || proj.contains("light_supply_crate") {
                        if let Some(tpl) = &active_tpl {
                            droppers.insert(tpl.clone());
                        }
                    }
                }
            }
        }
    }

    // Pass 2: walk vehicle `.tweak` files to find every vehicle attaching one of those droppers
    // (or directly referencing a supply crate projectile).
    let mut carriers: HashSet<String> = HashSet::new();
    for path in vehicle_archives {
        let mut zip = ZipArchive::new(BufReader::new(File::open(&path)?))?;
        for idx in 0..zip.len() {
            let mut file = zip.by_index(idx)?;
            let entry_lower = file.name()?.to_ascii_lowercase();
            if !entry_lower.ends_with(".tweak") {
                continue;
            }
            let mut raw = Vec::new();
            file.read_to_end(&mut raw)?;
            let text: String = raw.into_iter().map(char::from).collect();
            let mut root_pco: Option<String> = None;
            let mut carries = false;
            for line in bf2_active_lines(&text) {
                let lower_line = line.to_ascii_lowercase();
                if root_pco.is_none() {
                    if let Some(rest) = lower_line
                        .strip_prefix("objecttemplate.activesafe playercontrolobject ")
                        .or_else(|| lower_line.strip_prefix("objecttemplate.create playercontrolobject "))
                    {
                        if let Some(name) = rest.split_whitespace().next() {
                            root_pco = Some(name.to_owned());
                        }
                    }
                }
                if let Some(rest) = lower_line.strip_prefix("objecttemplate.addtemplate ") {
                    if let Some(child) = rest.split_whitespace().next() {
                        if droppers.contains(child)
                            || child.contains("supply_drop_truck")
                            || child.contains("supply_drop_heli")
                            || child.contains("supply_drop_light")
                            || child.contains("supply_drop_boat")
                            || child.contains("supply_drop_apc")
                            || child.contains("pr_supply_crate")
                            || child.contains("light_supply_crate")
                        {
                            carries = true;
                        }
                    }
                } else if let Some(rest) =
                    lower_line.strip_prefix("objecttemplate.projectiletemplate ")
                {
                    let proj = rest.trim();
                    if proj.contains("pr_supply_crate") || proj.contains("light_supply_crate") {
                        carries = true;
                    }
                }
            }
            if carries {
                if let Some(veh) = root_pco {
                    carriers.insert(veh);
                } else if let Some(stem) = Path::new(&entry_lower)
                    .file_stem()
                    .and_then(|s| s.to_str())
                {
                    carriers.insert(stem.to_owned());
                }
            }
        }
    }
    Ok(carriers)
}

/// Parse `<mode type="..."><maptype players="..." type="..."/></mode>` from `info/*.desc`.
fn read_desc_maptypes(level_dir: &Path) -> HashMap<(String, u32), String> {
    let mut map = HashMap::new();
    let info_dir = level_dir.join("info");
    let Ok(entries) = fs::read_dir(info_dir) else {
        return map;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_none_or(|ext| !ext.eq_ignore_ascii_case("desc"))
        {
            continue;
        }
        let Ok(bytes) = fs::read(&path) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        let mut current_mode: Option<String> = None;
        for line in text.lines() {
            let trimmed = line.trim();
            let lower = trimmed.to_ascii_lowercase();
            if let Some(pos) = lower.find("<mode ") {
                current_mode = attr_value(&trimmed[pos..], "type").map(|s| s.to_ascii_lowercase());
            } else if lower.contains("</mode>") {
                current_mode = None;
            } else if let Some(mode) = &current_mode {
                if lower.contains("<maptype") {
                    if let (Some(players), Some(mtype)) = (
                        attr_value(trimmed, "players").and_then(|p| p.parse::<u32>().ok()),
                        attr_value(trimmed, "type"),
                    ) {
                        map.insert((mode.clone(), players), mtype.to_ascii_lowercase());
                    }
                }
            }
        }
    }
    map
}

fn attr_value<'a>(tag: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("{key}=\"");
    let lower = tag.to_ascii_lowercase();
    let start = lower.find(&needle)? + needle.len();
    let rest = &tag[start..];
    let end = rest.find('"')?;
    Some(&rest[..end])
}

/// Maximum uncompressed bytes read from any single ZIP archive entry (64 MiB).
pub(crate) const MAX_ZIP_ENTRY_BYTES: u64 = 64 * 1024 * 1024;

/// Yields trimmed, non-empty BF2 script lines outside `beginrem`/`endrem` and `rem` comments.
pub(crate) fn bf2_active_lines(text: &str) -> impl Iterator<Item = &str> {
    let mut in_rem = false;
    text.lines().filter_map(move |raw| {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let head = trimmed
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        if in_rem {
            if head == "endrem" {
                in_rem = false;
            }
            return None;
        }
        if head == "beginrem" {
            in_rem = true;
            return None;
        }
        if head == "rem" {
            return None;
        }
        Some(trimmed)
    })
}

/// Read raw bytes from a named ZIP entry up to `max_bytes`.
///
/// Returns `Ok(None)` when the entry is absent (`ZipError::FileNotFound`) and
/// `Err` if the entry exceeds `max_bytes` or fails to decompress.
pub(crate) fn read_zip_bytes_capped(
    archive: &mut ZipArchive<BufReader<File>>,
    name: &str,
    max_bytes: u64,
) -> std::result::Result<Option<Vec<u8>>, String> {
    let file = match archive.by_name(name) {
        Ok(file) => file,
        Err(zip::result::ZipError::FileNotFound) => return Ok(None),
        Err(err) => return Err(format!("zip entry {name}: {err}")),
    };
    read_zip_entry_capped(file, name, max_bytes).map(Some)
}

/// Read an already-opened ZIP entry up to `max_bytes`.
pub(crate) fn read_zip_entry_capped<R: Read>(
    file: zip::read::ZipFile<'_, R>,
    label: &str,
    max_bytes: u64,
) -> std::result::Result<Vec<u8>, String> {
    let declared = file.size();
    if declared > max_bytes {
        return Err(format!(
            "zip entry {label} too large ({declared} bytes, max {max_bytes})"
        ));
    }
    let prealloc = usize::try_from(declared).unwrap_or(0).min(1024 * 1024);
    let mut buf = Vec::with_capacity(prealloc);
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|err| format!("read zip entry {label}: {err}"))?;
    if buf.len() as u64 > max_bytes {
        return Err(format!(
            "zip entry {label} exceeded {max_bytes}-byte limit"
        ));
    }
    Ok(buf)
}

/// Read a named ZIP entry as Latin-1 text up to `max_bytes`.
pub(crate) fn read_zip_text_capped(
    archive: &mut ZipArchive<BufReader<File>>,
    name: &str,
    max_bytes: u64,
) -> std::result::Result<Option<String>, String> {
    let Some(bytes) = read_zip_bytes_capped(archive, name, max_bytes)? else {
        return Ok(None);
    };
    Ok(Some(bytes.into_iter().map(char::from).collect()))
}

fn read_zip_text(archive: &mut ZipArchive<BufReader<File>>, name: &str) -> Option<String> {
    read_zip_text_capped(archive, name, MAX_ZIP_ENTRY_BYTES)
        .ok()
        .flatten()
}

/// Read `GamePlayObjects.con` and recursively inline any `run`/`include` `.con`
/// scripts referenced within the same `server.zip`.
fn read_gpo_expanded(
    archive: &mut ZipArchive<BufReader<File>>,
    names: &HashMap<String, String>,
    exact_path: &str,
    depth: usize,
) -> Option<String> {
    let text = read_zip_text(archive, exact_path)?;
    let dir = exact_path
        .rsplit_once('/')
        .map(|(d, _)| d.to_ascii_lowercase())
        .unwrap_or_default();
    let mut out = String::with_capacity(text.len());
    for trimmed in bf2_active_lines(&text) {
        out.push_str(trimmed);
        out.push('\n');
        if depth >= 3 {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(kw) = parts.next() else {
            continue;
        };
        if !(kw.eq_ignore_ascii_case("run") || kw.eq_ignore_ascii_case("include")) {
            continue;
        }
        let Some(target_raw) = parts.next() else {
            continue;
        };
        let target = target_raw
            .trim_matches('"')
            .replace('\\', "/")
            .to_ascii_lowercase();
        if !target.ends_with(".con") {
            continue;
        }
        let rel_key = if dir.is_empty() {
            target.clone()
        } else {
            format!("{dir}/{target}")
        };
        let resolved = names
            .get(&rel_key)
            .or_else(|| names.get(target.trim_start_matches('/')))
            .cloned();
        if let Some(child_exact) = resolved {
            if !child_exact.eq_ignore_ascii_case(exact_path) {
                if let Some(child_text) = read_gpo_expanded(archive, names, &child_exact, depth + 1)
                {
                    out.push_str(&child_text);
                    out.push('\n');
                }
            }
        }
    }
    Some(out)
}

/// Evaluate `init.con` (+ nested `init*.con` includes) to recover `(team1, team2)` factions.
fn layer_factions(
    archive: &mut ZipArchive<BufReader<File>>,
    names: &HashMap<String, String>,
    mode: &str,
    size: &str,
) -> (Option<String>, Option<String>) {
    let mut team1 = None;
    let mut team2 = None;

    #[allow(clippy::too_many_arguments)]
    fn run_script(
        archive: &mut ZipArchive<BufReader<File>>,
        names: &HashMap<String, String>,
        script_lower: &str,
        mode: &str,
        size: &str,
        depth: usize,
        team1: &mut Option<String>,
        team2: &mut Option<String>,
    ) {
        let Some(exact) = names.get(script_lower).cloned() else {
            return;
        };
        let Some(text) = read_zip_text(archive, &exact) else {
            return;
        };
        let mut stack: Vec<(bool, bool)> = Vec::new();
        for line in bf2_active_lines(&text) {
            let tokens: Vec<&str> = line.split_whitespace().collect();
            if tokens.is_empty() {
                continue;
            }
            let kw = tokens[0].to_ascii_lowercase();
            if (kw == "if" || kw == "elseif") && tokens.len() >= 4 {
                let var = tokens[1].to_ascii_lowercase();
                let op = tokens[2];
                let expected = tokens[3].trim_matches('"');
                let actual = match var.as_str() {
                    "v_arg1" => "host",
                    "v_mode" => mode,
                    "v_layer" => size,
                    _ => "",
                };
                let eq = actual.eq_ignore_ascii_case(expected);
                let truth = if op == "==" { eq } else { !eq };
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
            } else if stack.iter().all(|&(active, _)| active)
                && (kw == "run" || kw == "include")
                && tokens.len() >= 2
            {
                let target = tokens[1].trim_matches('"').to_ascii_lowercase();
                if target.ends_with("faction_init.con") && tokens.len() >= 4 {
                    let faction = base_faction(tokens[3].trim_matches('"'));
                    match tokens[2] {
                        "1" => *team1 = Some(faction),
                        "2" => *team2 = Some(faction),
                        _ => {}
                    }
                } else if target.starts_with("init")
                    && target.ends_with(".con")
                    && depth < 3
                    && names.contains_key(&target)
                {
                    run_script(archive, names, &target, mode, size, depth + 1, team1, team2);
                }
            }
        }
    }

    run_script(
        archive,
        names,
        "init.con",
        mode,
        size,
        0,
        &mut team1,
        &mut team2,
    );
    (team1, team2)
}

fn round1(v: f32) -> f32 {
    (v * 10.0).round() / 10.0
}

fn parse_dod_zones(text: &str, half_map: f32) -> Vec<DodZone> {
    let mut areas: Vec<RawArea> = Vec::new();
    let mut current: Option<RawArea> = None;

    for line in bf2_active_lines(text) {
        let lower = line.to_ascii_lowercase();
        let rest = if let Some(r) = lower.strip_prefix("combatarea.") {
            r
        } else if let Some(r) = lower.strip_prefix("combatareapython.") {
            r
        } else {
            continue;
        };

        if rest.starts_with("create ") {
            if let Some(area) = current.take() {
                areas.push(area);
            }
            current = Some(RawArea {
                team: None,
                inverted: false,
                vehicles: None,
                points: Vec::new(),
            });
        } else if let Some(area) = current.as_mut() {
            if let Some(coords) = rest.strip_prefix("addareapoint ") {
                if let Some((xs, zs)) = coords.trim().split_once('/') {
                    if let (Ok(x), Ok(z)) = (xs.trim().parse::<f32>(), zs.trim().parse::<f32>()) {
                        let pt = [round1(x), round1(z)];
                        let dup = area
                            .points
                            .last()
                            .is_some_and(|p| (p[0] - pt[0]).hypot(p[1] - pt[1]) < 0.05);
                        if !dup {
                            area.points.push(pt);
                        }
                    }
                }
            } else if let Some(v) = rest.strip_prefix("team ") {
                area.team = v.trim().parse::<u8>().ok();
            } else if let Some(v) = rest.strip_prefix("inverted ") {
                area.inverted = v.trim() == "1";
            } else if let Some(v) = rest.strip_prefix("vehicles ") {
                area.vehicles = v.trim().parse::<u8>().ok();
            }
        }
    }
    if let Some(area) = current {
        areas.push(area);
    }

    let mut zones = Vec::new();
    for mut area in areas {
        while area.points.len() >= 2 {
            let first = area.points[0];
            let last = *area.points.last().unwrap();
            if (first[0] - last[0]).hypot(first[1] - last[1]) < 0.05 {
                area.points.pop();
            } else {
                break;
            }
        }
        if !area.inverted || area.points.len() < 3 || matches!(area.vehicles, Some(2 | 5)) {
            continue;
        }
        let protected = match area.team {
            Some(1) => DodTeam::Team2,
            Some(2) => DodTeam::Team1,
            _ => continue,
        };
        let (mut min_x, mut max_x) = (f32::INFINITY, f32::NEG_INFINITY);
        let (mut min_z, mut max_z) = (f32::INFINITY, f32::NEG_INFINITY);
        for &[x, z] in &area.points {
            min_x = min_x.min(x);
            max_x = max_x.max(x);
            min_z = min_z.min(z);
            max_z = max_z.max(z);
        }
        if max_x < -half_map || min_x > half_map || max_z < -half_map || min_z > half_map {
            continue;
        }
        zones.push(DodZone {
            team: protected,
            bf2_points: area.points,
        });
    }
    zones
}

struct SpawnerSummary {
    vehicles: Vec<LayerVehicleSpawn>,
    team1_has_logistics: bool,
    team2_has_logistics: bool,
    team1_static_mortar: Option<String>,
    team2_static_mortar: Option<String>,
}

fn static_mortar_weapon_id(tpl: &str) -> Option<&'static str> {
    if tpl == "stationary_m252" || tpl == "fixed_mortar" || tpl.starts_with("deployable_mortar_m252")
    {
        if tpl.contains("_ins") {
            Some("mortar_insurgent")
        } else {
            Some("mortar_m252")
        }
    } else if tpl == "fixed_mortar_ins" {
        Some("mortar_insurgent")
    } else if tpl.starts_with("deployable_mortar_pp87") {
        Some("mortar_pp87")
    } else if tpl.starts_with("deployable_mortar_2b14") {
        Some("mortar_2b14")
    } else {
        None
    }
}

pub(crate) fn parse_vec3_slash(raw: &str) -> Option<[f32; 3]> {
    let mut parts = raw.trim().split('/');
    let x = parts.next()?.trim().parse::<f32>().ok()?;
    let y = parts.next()?.trim().parse::<f32>().ok()?;
    let z = parts.next()?.trim().parse::<f32>().ok()?;
    Some([x, y, z])
}

/// Map BF2 spawner template names -> `(primary_weapon_id, optional_alt_ammo_weapon_id)`.
fn build_emplacement_asset_map(weapons: &WeaponsConfig) -> HashMap<String, (String, Option<String>)> {
    let mut map: HashMap<String, (String, Option<String>)> = HashMap::new();
    for weapon in &weapons.weapons {
        if weapon.category != WeaponCategory::Emplacement {
            continue;
        }
        for asset in &weapon.assets {
            let key = asset.to_ascii_lowercase();
            map.entry(key)
                .and_modify(|(_, alt)| {
                    if alt.is_none() {
                        *alt = Some(weapon.id.clone());
                    }
                })
                .or_insert_with(|| (weapon.id.clone(), None));
        }
    }
    // Player-usable static ATGMs & stationary M252 mortar (bot-only fixed_mortar* excluded).
    for (tpl, weapon_id) in [
        ("ats_tow", "atgm_tow"),
        ("ats_tow_ndl", "atgm_tow"),
        ("mec_ats_milan", "atgm_milan"),
        ("mec_ats_milan_ndl", "atgm_milan"),
        ("ats_hj8", "atgm_hj8"),
        ("ats_hj8_ndl", "atgm_hj8"),
        ("deployable_spike_sp", "atgm_spike"),
        ("stationary_m252", "mortar_m252"),
        ("deployable_mortar_m252_sp", "mortar_m252"),
    ] {
        map.entry(tpl.to_owned())
            .or_insert_with(|| (weapon_id.to_owned(), None));
    }
    map
}

#[derive(Debug, Clone, PartialEq)]
struct ChildMount {
    child_template: String,
    local_pos: [f32; 3],
    local_yaw_deg: f32,
}

/// Compose a parent PCO's BF2 world `(x, y, z)` + compass `yaw_deg` with a child
/// emplacement's local `setPosition` + `setRotation` yaw in BF2's left-handed frame
/// (`+X` East, `+Y` Up, `+Z` North; `yaw = 0°` North, `+90°` East).
fn compose_child_pose(
    parent_pos: [f32; 3],
    parent_yaw_deg: f32,
    local_pos: [f32; 3],
    local_yaw_deg: f32,
) -> ([f32; 3], f32) {
    let rad = f64::from(parent_yaw_deg).to_radians();
    let (sin_y, cos_y) = rad.sin_cos();
    let lx = f64::from(local_pos[0]);
    let lz = f64::from(local_pos[2]);
    let wx = f64::from(parent_pos[0]) + lx * cos_y + lz * sin_y;
    let wy = f64::from(parent_pos[1]) + f64::from(local_pos[1]);
    let wz = f64::from(parent_pos[2]) - lx * sin_y + lz * cos_y;
    let yaw = (parent_yaw_deg + local_yaw_deg).rem_euclid(360.0);
    let yaw = round1(yaw);
    let yaw = if yaw >= 360.0 { 0.0 } else { yaw };
    ([round1(wx as f32), round1(wy as f32), round1(wz as f32)], yaw)
}

/// Scan `.con`/`.tweak` files inside `zip_path` for parent `PlayerControlObject`s
/// (ships, carriers, island ATCs) that attach known static emplacements via
/// `ObjectTemplate.addTemplate` + local `setPosition` / `setRotation`.
fn parse_child_mounts_from_zip(
    zip_path: &Path,
    emplacement_map: &HashMap<String, (String, Option<String>)>,
    out: &mut HashMap<String, Vec<ChildMount>>,
) -> Result<()> {
    if !zip_path.is_file() {
        return Ok(());
    }
    let mut archive = ZipArchive::new(BufReader::new(File::open(zip_path)?))?;
    for idx in 0..archive.len() {
        let mut file = archive.by_index(idx)?;
        let lower_name = file.name()?.to_ascii_lowercase();
        if !(lower_name.ends_with(".con") || lower_name.ends_with(".tweak")) {
            continue;
        }
        let mut raw = Vec::new();
        file.read_to_end(&mut raw)?;
        let text: String = raw.into_iter().map(char::from).collect();
        parse_child_mounts_from_text(&text, emplacement_map, out);
    }
    Ok(())
}

fn parse_child_mounts_from_text(
    text: &str,
    emplacement_map: &HashMap<String, (String, Option<String>)>,
    out: &mut HashMap<String, Vec<ChildMount>>,
) {
    let mut active_parent: Option<String> = None;
    let mut pending: Option<(String, ChildMount)> = None;

    let flush = |pending: &mut Option<(String, ChildMount)>,
                 out: &mut HashMap<String, Vec<ChildMount>>| {
        if let Some((parent, mount)) = pending.take() {
            let entry = out.entry(parent).or_default();
            if !entry.contains(&mount) {
                entry.push(mount);
            }
        }
    };

    for trimmed in bf2_active_lines(text) {
        let lower = trimmed.to_ascii_lowercase();
        if let Some(rest) = lower
            .strip_prefix("objecttemplate.create ")
            .or_else(|| lower.strip_prefix("objecttemplate.activesafe "))
        {
            flush(&mut pending, out);
            let mut parts = rest.split_whitespace();
            let kind = parts.next().unwrap_or("");
            let name = parts.next().unwrap_or("");
            active_parent = if kind == "playercontrolobject" && !emplacement_map.contains_key(name) {
                Some(name.to_owned())
            } else {
                None
            };
        } else if let Some(rest) = lower.strip_prefix("objecttemplate.active ") {
            flush(&mut pending, out);
            let name = rest.split_whitespace().next().unwrap_or("");
            active_parent = if !name.is_empty() && !emplacement_map.contains_key(name) {
                Some(name.to_owned())
            } else {
                None
            };
        } else if let Some(rest) = lower.strip_prefix("objecttemplate.addtemplate ") {
            flush(&mut pending, out);
            if let (Some(parent), Some(child)) = (&active_parent, rest.split_whitespace().next()) {
                let child_base = child.strip_suffix("_bf2").unwrap_or(child);
                if child_base != parent && emplacement_map.contains_key(child_base) {
                    pending = Some((
                        parent.clone(),
                        ChildMount {
                            child_template: child_base.to_owned(),
                            local_pos: [0.0, 0.0, 0.0],
                            local_yaw_deg: 0.0,
                        },
                    ));
                }
            }
        } else if let Some((_, mount)) = pending.as_mut() {
            if let Some(rest) = lower.strip_prefix("objecttemplate.setposition ") {
                if let Some(pos) = parse_vec3_slash(rest) {
                    mount.local_pos = pos;
                }
            } else if let Some(rest) = lower.strip_prefix("objecttemplate.setrotation ") {
                if let Some(rot) = parse_vec3_slash(rest) {
                    mount.local_yaw_deg = rot[0];
                }
            }
        }
    }
    flush(&mut pending, out);
}

#[derive(Default)]
struct RawInstance {
    template: String,
    pos: Option<[f32; 3]>,
    rot: Option<[f32; 3]>,
    cp_id: Option<i32>,
    team: Option<u8>,
}

/// Extract exact map-spawned static emplacement pins (`weapon_id`, `alt_weapon_id`,
/// `team`, BF2 `(x, y, z)`, compass `yaw_deg`) from a layer's `GamePlayObjects.con`,
/// expanding composite ship/ATC parents (e.g. `gb_carrier_illustrious`, `ru_atc_cuba`)
/// into their nested child weapon world positions.
fn parse_emplacements(
    text: &str,
    emplacement_map: &HashMap<String, (String, Option<String>)>,
    nested_mounts: &HashMap<String, Vec<ChildMount>>,
    half_map: f32,
) -> Vec<LayerEmplacement> {
    enum ActiveTpl {
        ControlPoint(String),
        ObjectSpawner(String),
        Other,
    }

    let mut active_tpl = ActiveTpl::Other;
    let mut cp_id_by_name: HashMap<String, i32> = HashMap::new();
    let mut cp_team_by_name: HashMap<String, u8> = HashMap::new();
    let mut spawners: HashMap<String, [Option<String>; 2]> = HashMap::new();
    let mut instances: Vec<RawInstance> = Vec::new();
    let mut cur_inst: Option<RawInstance> = None;

    for trimmed in bf2_active_lines(text) {
        if trimmed.len() < 6 {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();

        if let Some(rest) = lower
            .strip_prefix("objecttemplate.create ")
            .or_else(|| lower.strip_prefix("objecttemplate.activesafe "))
        {
            let mut parts = rest.split_whitespace();
            if let (Some(kind), Some(name)) = (parts.next(), parts.next()) {
                active_tpl = match kind {
                    "controlpoint" => ActiveTpl::ControlPoint(name.to_owned()),
                    "objectspawner" => ActiveTpl::ObjectSpawner(name.to_owned()),
                    _ => ActiveTpl::Other,
                };
            }
            continue;
        }

        match &active_tpl {
            ActiveTpl::ControlPoint(cp_name) => {
                if let Some(v) = lower.strip_prefix("objecttemplate.controlpointid ") {
                    if let Ok(id) = v.trim().parse::<i32>() {
                        cp_id_by_name.insert(cp_name.clone(), id);
                    }
                } else if let Some(v) = lower.strip_prefix("objecttemplate.team ") {
                    if let Ok(team) = v.trim().parse::<u8>() {
                        cp_team_by_name.insert(cp_name.clone(), team);
                    }
                }
            }
            ActiveTpl::ObjectSpawner(sp_name) => {
                if let Some(rest) = lower.strip_prefix("objecttemplate.setobjecttemplate ") {
                    let mut parts = rest.split_whitespace();
                    if let (Some(t_str), Some(tpl)) = (parts.next(), parts.next()) {
                        if let Ok(t) = t_str.parse::<usize>() {
                            if t == 1 || t == 2 {
                                let base = tpl.strip_suffix("_bf2").unwrap_or(tpl).to_owned();
                                spawners.entry(sp_name.clone()).or_default()[t - 1] = Some(base);
                            }
                        }
                    }
                }
            }
            ActiveTpl::Other => {}
        }

        if let Some(rest) = lower.strip_prefix("object.create ") {
            if let Some(inst) = cur_inst.take() {
                instances.push(inst);
            }
            if let Some(tpl) = rest.split_whitespace().next() {
                cur_inst = Some(RawInstance {
                    template: tpl.to_owned(),
                    ..RawInstance::default()
                });
            }
        } else if let Some(inst) = cur_inst.as_mut() {
            if let Some(rest) = lower.strip_prefix("object.absoluteposition ") {
                inst.pos = parse_vec3_slash(rest);
            } else if let Some(rest) = lower.strip_prefix("object.rotation ") {
                inst.rot = parse_vec3_slash(rest);
            } else if let Some(rest) = lower.strip_prefix("object.setcontrolpointid ") {
                inst.cp_id = rest.trim().parse::<i32>().ok();
            } else if let Some(rest) = lower.strip_prefix("object.team ") {
                inst.team = rest.trim().parse::<u8>().ok();
            }
        }
    }
    if let Some(inst) = cur_inst {
        instances.push(inst);
    }

    let mut cp_team_by_id: HashMap<i32, u8> = HashMap::new();
    for (name, id) in cp_id_by_name {
        let team = cp_team_by_name.get(&name).copied().unwrap_or(0);
        cp_team_by_id.insert(id, team);
    }

    let mut out = Vec::new();
    for inst in instances {
        let Some([x, y, z]) = inst.pos else {
            continue;
        };
        if x.abs() > half_map || z.abs() > half_map {
            continue;
        }
        let cp_team = inst
            .cp_id
            .and_then(|id| cp_team_by_id.get(&id).copied())
            .filter(|&t| t <= 2);

        let (team, spawned_tpl): (u8, Option<&str>) =
            if let Some([tpl1, tpl2]) = spawners.get(&inst.template) {
                let team = inst.team.or(cp_team).unwrap_or(match (tpl1, tpl2) {
                    (Some(_), None) => 1,
                    (None, Some(_)) => 2,
                    _ => 0,
                });
                let picked = match team {
                    1 => tpl1.as_deref(),
                    2 => tpl2.as_deref(),
                    _ => tpl1.as_deref().or(tpl2.as_deref()),
                };
                (team, picked)
            } else {
                let base = inst.template.strip_suffix("_bf2").unwrap_or(&inst.template);
                (inst.team.or(cp_team).unwrap_or(0), Some(base))
            };

        let Some(tpl_name) = spawned_tpl else {
            continue;
        };
        let parent_yaw_raw = inst.rot.map_or(0.0, |r| r[0]);

        if let Some((weapon_id, alt_weapon_id)) = emplacement_map.get(tpl_name) {
            let yaw = parent_yaw_raw.rem_euclid(360.0);
            let yaw = round1(yaw);
            let yaw = if yaw >= 360.0 { 0.0 } else { yaw };
            out.push(LayerEmplacement {
                weapon_id: weapon_id.clone(),
                alt_weapon_id: alt_weapon_id.clone(),
                team,
                bf2_x: round1(x),
                bf2_y: round1(y),
                bf2_z: round1(z),
                yaw_deg: yaw,
            });
        } else if let Some(children) = nested_mounts.get(tpl_name) {
            for mount in children {
                let Some((weapon_id, alt_weapon_id)) = emplacement_map.get(&mount.child_template)
                else {
                    continue;
                };
                let ([wx, wy, wz], wyaw) = compose_child_pose(
                    [x, y, z],
                    parent_yaw_raw,
                    mount.local_pos,
                    mount.local_yaw_deg,
                );
                if wx.abs() > half_map || wz.abs() > half_map {
                    continue;
                }
                out.push(LayerEmplacement {
                    weapon_id: weapon_id.clone(),
                    alt_weapon_id: alt_weapon_id.clone(),
                    team,
                    bf2_x: wx,
                    bf2_y: wy,
                    bf2_z: wz,
                    yaw_deg: wyaw,
                });
            }
        }
    }

    out.sort_by(|a, b| {
        a.weapon_id
            .cmp(&b.weapon_id)
            .then_with(|| a.team.cmp(&b.team))
            .then_with(|| a.bf2_x.total_cmp(&b.bf2_x))
            .then_with(|| a.bf2_z.total_cmp(&b.bf2_z))
    });
    out
}

/// Inspect `ObjectTemplate.setObjectTemplate <team> <template>` inside `GamePlayObjects.con`.
fn parse_spawners(
    text: &str,
    vehicle_asset_map: &HashMap<String, String>,
    supply_carriers: &HashSet<String>,
) -> SpawnerSummary {
    let mut counts: BTreeMap<(String, u8), u8> = BTreeMap::new();
    let mut team1_has_logistics = false;
    let mut team2_has_logistics = false;
    let mut team1_static_mortar: Option<String> = None;
    let mut team2_static_mortar: Option<String> = None;

    for trimmed in bf2_active_lines(text) {
        let lower = trimmed.to_ascii_lowercase();
        let Some(rest) = lower.strip_prefix("objecttemplate.setobjecttemplate ") else {
            continue;
        };
        let mut parts = rest.split_whitespace();
        let (Some(team_str), Some(tpl)) = (parts.next(), parts.next()) else {
            continue;
        };
        let Ok(team_num) = team_str.parse::<u8>() else {
            continue;
        };
        if team_num != 1 && team_num != 2 {
            continue;
        }
        let base_tpl = tpl.strip_suffix("_bf2").unwrap_or(tpl);
        if let Some(weapon_id) = vehicle_asset_map
            .get(tpl)
            .or_else(|| vehicle_asset_map.get(base_tpl))
        {
            let entry = counts.entry((weapon_id.clone(), team_num)).or_insert(0);
            *entry = entry.saturating_add(1);
        }
        let is_supply = supply_carriers.contains(tpl)
            || supply_carriers.contains(base_tpl)
            || tpl.contains("pr_supply_crate")
            || tpl.contains("light_supply_crate");
        if is_supply {
            if team_num == 1 {
                team1_has_logistics = true;
            } else {
                team2_has_logistics = true;
            }
        }
        if let Some(static_id) = static_mortar_weapon_id(tpl) {
            if team_num == 1 {
                team1_static_mortar = Some(static_id.to_owned());
            } else {
                team2_static_mortar = Some(static_id.to_owned());
            }
        }
    }

    let vehicles = counts
        .into_iter()
        .map(|((weapon_id, team_num), count)| LayerVehicleSpawn {
            weapon_id,
            team: if team_num == 1 {
                DodTeam::Team1
            } else {
                DodTeam::Team2
            },
            count,
        })
        .collect();

    SpawnerSummary {
        vehicles,
        team1_has_logistics,
        team2_has_logistics,
        team1_static_mortar,
        team2_static_mortar,
    }
}

#[allow(clippy::too_many_arguments)]
fn evaluate_layer_assets(
    mode: &str,
    map_size: f64,
    team1: Option<&str>,
    team2: Option<&str>,
    spawners: SpawnerSummary,
    mortar_by_faction: &HashMap<String, Option<String>>,
    crate_factions: &HashSet<String>,
) -> LayerAssets {
    let no_infantry_kits = mode == "gpm_vehicles";
    let vehicles = spawners.vehicles;

    // 1. Gamemodes that globally disable deployable mortars in PR:BF2 Python scripts.
    if matches!(mode, "gpm_skirmish" | "gpm_vehicles" | "gpm_cnc") {
        let note = match mode {
            "gpm_skirmish" => "Skirmish mode",
            "gpm_vehicles" => "Vehicle Warfare",
            "gpm_cnc" => "C&C mode",
            _ => "Layer config",
        };
        return LayerAssets {
            mortars: MortarStatus::DisabledByLayerConfig,
            mortar_note: Some(note.to_owned()),
            team1_mortar: None,
            team2_mortar: None,
            no_infantry_kits,
            vehicles,
        };
    }

    // 2. Map area rule (`realityassets.MORTAR_MAPAREA`: BIG/HUGE/INSANE => >= 2000 m).
    if map_size < 2000.0
        && spawners.team1_static_mortar.is_none()
        && spawners.team2_static_mortar.is_none()
    {
        return LayerAssets {
            mortars: MortarStatus::DisabledByMapSize,
            mortar_note: Some("Map < 2 km".to_owned()),
            team1_mortar: None,
            team2_mortar: None,
            no_infantry_kits,
            vehicles,
        };
    }

    // 3. Per-team mortar template, Insurgency attacker restriction, static mortars, and crates.
    let check_team = |faction: Option<&str>,
                      is_team2: bool,
                      has_logi: bool,
                      static_mortar: Option<&str>|
     -> (Option<String>, Option<&'static str>) {
        // Pre-placed map mortars (e.g. Omaha Beach WN71/WN73 `stationary_m252`) bypass deployable rules.
        if let Some(static_id) = static_mortar {
            return (Some(static_id.to_owned()), None);
        }
        if mode == "gpm_insurgency" && is_team2 {
            return (None, Some("insurgency_attacker"));
        }
        let Some(code) = faction else {
            return (None, Some("unknown_faction"));
        };
        let Some(mortar_opt) = mortar_by_faction.get(code) else {
            return (None, Some("no_template"));
        };
        let Some(mortar_id) = mortar_opt.as_ref() else {
            return (None, Some("no_template"));
        };
        if map_size < 2000.0 {
            return (None, Some("map_size"));
        }
        let needs_crates = crate_factions.contains(code);
        if needs_crates && !has_logi {
            return (None, Some("no_logistics"));
        }
        (Some(mortar_id.clone()), None)
    };

    let (t1_mortar, t1_block) = check_team(
        team1,
        false,
        spawners.team1_has_logistics,
        spawners.team1_static_mortar.as_deref(),
    );
    let (t2_mortar, t2_block) = check_team(
        team2,
        true,
        spawners.team2_has_logistics,
        spawners.team2_static_mortar.as_deref(),
    );

    let (mortars, mortar_note) = match (&t1_mortar, &t2_mortar) {
        (Some(_), Some(_)) => (MortarStatus::Available, None),
        (Some(_), None) => {
            let note = if mode == "gpm_insurgency" {
                "Insurgent team only".to_owned()
            } else if let Some(f1) = team1 {
                format!("{} only", f1.to_ascii_uppercase())
            } else {
                "Team 1 only".to_owned()
            };
            (MortarStatus::Available, Some(note))
        }
        (None, Some(_)) => {
            let note = if let Some(f2) = team2 {
                format!("{} only", f2.to_ascii_uppercase())
            } else {
                "Team 2 only".to_owned()
            };
            (MortarStatus::Available, Some(note))
        }
        (None, None) => {
            if t1_block == Some("no_logistics") || t2_block == Some("no_logistics") {
                (MortarStatus::NoLogistics, Some("No logistics".to_owned()))
            } else if t1_block == Some("no_template") && t2_block == Some("no_template") {
                let is_ww2 = [team1, team2]
                    .into_iter()
                    .flatten()
                    .any(|f| f.starts_with("ww2"));
                let note = if is_ww2 {
                    "WW2 factions (no mortars)"
                } else {
                    "Factions have no mortars"
                };
                (MortarStatus::DisabledByLayerConfig, Some(note.to_owned()))
            } else if mode == "gpm_insurgency" {
                (
                    MortarStatus::DisabledByLayerConfig,
                    Some("No mortars on this INS layer".to_owned()),
                )
            } else {
                (
                    MortarStatus::DisabledByLayerConfig,
                    Some("No mortars on this layer".to_owned()),
                )
            }
        }
    };

    LayerAssets {
        mortars,
        mortar_note,
        team1_mortar: t1_mortar,
        team2_mortar: t2_mortar,
        no_infantry_kits,
        vehicles,
    }
}

fn mode_priority(mode: &str) -> u8 {
    match mode {
        "gpm_cq" => 0,
        "gpm_insurgency" => 1,
        "gpm_vehicles" => 2,
        "gpm_cnc" => 3,
        "gpm_skirmish" => 4,
        "gpm_coop" => 5,
        _ => 6,
    }
}

fn size_priority(size: u32) -> u8 {
    // PR:BF2 standard layer order (`realitycore.getMapLayerName`):
    // 64 = Standard (primary), 128 = Large, 32 = Alternative, 16 = Infantry.
    match size {
        64 => 0,
        128 => 1,
        32 => 2,
        16 => 3,
        _ => 4,
    }
}

fn format_layer_label(mode: &str, size: u32, maptype: Option<&str>) -> String {
    let prefix = match mode {
        "gpm_cq" => "AAS",
        "gpm_insurgency" => "INS",
        "gpm_skirmish" => "SKIRMISH",
        "gpm_cnc" => "CNC",
        "gpm_vehicles" => "VW",
        "gpm_coop" => "COOP",
        other => other.strip_prefix("gpm_").unwrap_or(other),
    };
    let variant = match maptype {
        Some("headon") => Some("Head-On"),
        Some("aasinfantry" | "coopinfantry") => Some("Inf"),
        Some("aasalternative" | "coopalternative") => Some("Alt"),
        Some("aasfulllarge" | "aaslarge" | "coopfulllarge" | "cooplarge") => Some("Lrg"),
        _ => match size {
            16 => Some("Inf"),
            32 => Some("Alt"),
            64 => Some("Std"),
            128 => Some("Lrg"),
            _ => None,
        },
    };
    match variant {
        Some(tag) => format!("{prefix} {size} ({tag})"),
        None => format!("{prefix} {size}"),
    }
}

pub fn extract_all(game_root: &Path, out_path: &Path, catalog: &MapCatalog) -> Result<()> {
    let mod_dir = game_root.join("mods/pr");
    let levels_dir = mod_dir.join("levels");
    if !levels_dir.is_dir() {
        return Err(format!("not a PR install: {} missing", levels_dir.display()).into());
    }
    let game_version = read_game_version(&mod_dir);
    let deployable_cfg = parse_python_deployable_config(&mod_dir)?;
    let (mortar_by_faction, crate_factions) = (
        deployable_cfg.mortar_by_faction,
        deployable_cfg.crate_factions,
    );
    let supply_carriers = discover_supply_carriers(&mod_dir)?;
    let weapons_cfg = WeaponsConfig::load_default()?;
    let emplacement_asset_map = build_emplacement_asset_map(&weapons_cfg);
    let mut global_nested_mounts: HashMap<String, Vec<ChildMount>> = HashMap::new();
    parse_child_mounts_from_zip(
        &mod_dir.join("content/objects_common_server.zip"),
        &emplacement_asset_map,
        &mut global_nested_mounts,
    )?;
    let mut vehicle_asset_map: HashMap<String, String> = HashMap::new();
    for weapon in &weapons_cfg.weapons {
        if matches!(
            weapon.category,
            WeaponCategory::Vehicle | WeaponCategory::Rocket
        ) {
            for asset in &weapon.assets {
                vehicle_asset_map.insert(asset.to_ascii_lowercase(), weapon.id.clone());
            }
        }
    }

    let mut maps: BTreeMap<String, Vec<DodLayer>> = BTreeMap::new();
    let (mut total_layers, mut total_zones, mut total_verts, mut total_emplacements) =
        (0usize, 0usize, 0usize, 0usize);

    for (map_id, info) in &catalog.maps {
        let level_dir = levels_dir.join(map_id);
        let server_zip = level_dir.join("server.zip");
        if !server_zip.is_file() {
            continue;
        }
        let desc_types = read_desc_maptypes(&level_dir);
        let mut archive = ZipArchive::new(BufReader::new(File::open(&server_zip)?))?;
        let names: HashMap<String, String> = (0..archive.len())
            .filter_map(|i| {
                let file = archive.by_index(i).ok()?;
                let name = file.name().ok()?.into_owned();
                Some((name.to_ascii_lowercase(), name))
            })
            .collect();

        let mut gpo_entries: Vec<(String, u32, String)> = Vec::new();
        for (lower, exact) in &names {
            let parts: Vec<&str> = lower.split('/').collect();
            if parts.len() == 4
                && parts[0] == "gamemodes"
                && parts[3] == "gameplayobjects.con"
            {
                let mode = parts[1];
                if mode == "gpm_gungame" || mode == "gpm_tutorial" {
                    continue;
                }
                if let Ok(size) = parts[2].parse::<u32>() {
                    gpo_entries.push((mode.to_owned(), size, exact.clone()));
                }
            }
        }
        gpo_entries.sort_by(|a, b| {
            mode_priority(&a.0)
                .cmp(&mode_priority(&b.0))
                .then_with(|| size_priority(a.1).cmp(&size_priority(b.1)))
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| a.0.cmp(&b.0))
        });

        let half_map = (info.size * 0.5) as f32;
        let level_objects_zip = level_dir.join("objects_server.zip");
        let level_nested_mounts;
        let nested_mounts = if level_objects_zip.is_file() {
            let mut merged = global_nested_mounts.clone();
            parse_child_mounts_from_zip(
                &level_objects_zip,
                &emplacement_asset_map,
                &mut merged,
            )?;
            level_nested_mounts = merged;
            &level_nested_mounts
        } else {
            &global_nested_mounts
        };
        let mut layers = Vec::new();
        for (mode, size, exact_path) in gpo_entries {
            let Some(gpo_text) = read_gpo_expanded(&mut archive, &names, &exact_path, 0) else {
                continue;
            };
            let zones = parse_dod_zones(&gpo_text, half_map);
            let emplacements =
                parse_emplacements(&gpo_text, &emplacement_asset_map, nested_mounts, half_map);
            let spawners = parse_spawners(&gpo_text, &vehicle_asset_map, &supply_carriers);
            let size_str = size.to_string();
            let (team1, team2) = layer_factions(&mut archive, &names, &mode, &size_str);
            let assets = evaluate_layer_assets(
                &mode,
                info.size,
                team1.as_deref(),
                team2.as_deref(),
                spawners,
                &mortar_by_faction,
                &crate_factions,
            );
            let maptype = desc_types.get(&(mode.clone(), size)).map(String::as_str);
            let label = format_layer_label(&mode, size, maptype);
            total_layers += 1;
            total_zones += zones.len();
            total_verts += zones.iter().map(|z| z.bf2_points.len()).sum::<usize>();
            total_emplacements += emplacements.len();
            layers.push(DodLayer {
                id: format!("{mode}/{size}"),
                label,
                team1,
                team2,
                zones,
                emplacements,
                assets,
            });
        }
        if !layers.is_empty() {
            maps.insert(map_id.clone(), layers);
        }
    }

    let dod_catalog = DodCatalog { game_version, maps };
    let raw_json = serde_json::to_vec(&dod_catalog)?;
    let encoded = encode_dod_catalog(&dod_catalog)?;
    if let Some(parent) = out_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(out_path, &encoded)?;
    println!(
        "extracted PR {} layers -> {}: {} maps, {} layers, {} DOD zones ({} verts), {} static emplacements, {} supply carriers ({} B raw JSON -> {} B / {:.1} KB compressed)",
        dod_catalog.game_version,
        out_path.display(),
        dod_catalog.maps.len(),
        total_layers,
        total_zones,
        total_verts,
        total_emplacements,
        supply_carriers.len(),
        raw_json.len(),
        encoded.len(),
        encoded.len() as f64 / 1024.0,
    );

    // Spot-check diverse maps & layers for immediate sanity verification.
    println!("\n--- Spot-Check Summary ---");
    for (map_id, layer_id) in [
        ("adak", "gpm_cq/64"),
        ("adak", "gpm_cq/128"),
        ("adak", "gpm_skirmish/64"),
        ("lashkar_valley", "gpm_insurgency/64"),
        ("assault_on_grozny", "gpm_cq/64"),
        ("kafar_halab", "gpm_cq/64"),
        ("albasrah_2", "gpm_coop/128"),
        ("omaha_beach", "gpm_cq/64"),
        ("fields_of_kassel", "gpm_cq/64"),
        ("op_barracuda", "gpm_cq/64"),
        ("ramiel", "gpm_coop/128"),
        ("operation_soul_rebel", "gpm_cq/64"),
        ("road_to_damascus", "gpm_cq/64"),
        ("test_airfield", "gpm_cq/64"),
    ] {
        if let Some(layer) = dod_catalog.layer(map_id, Some(layer_id)) {
            if layer.id == layer_id {
                let vehs: Vec<String> = layer
                    .assets
                    .vehicles
                    .iter()
                    .map(|v| format!("{}({})x{}", v.weapon_id, v.team.short_label(), v.count))
                    .collect();
                let mut emp_counts: BTreeMap<&str, usize> = BTreeMap::new();
                for e in &layer.emplacements {
                    *emp_counts.entry(e.weapon_id.as_str()).or_insert(0) += 1;
                }
                let emps: Vec<String> = emp_counts
                    .into_iter()
                    .map(|(w, c)| format!("{w}x{c}"))
                    .collect();
                println!(
                    "  {map_id:18} {:18} | {:?} vs {:?} | mortars={:?} | dods={} | veh=[{}] | static=[{}]",
                    layer.id,
                    layer.team1,
                    layer.team2,
                    layer.assets.mortars,
                    layer.zones.len(),
                    vehs.join(", "),
                    emps.join(", "),
                );
                for e in layer.emplacements.iter().take(3) {
                    println!(
                        "      pin: {} alt={:?} team={} pos=({:.1},{:.1},{:.1}) yaw={:.1}°",
                        e.weapon_id, e.alt_weapon_id, e.team, e.bf2_x, e.bf2_y, e.bf2_z, e.yaw_deg
                    );
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bf2_active_lines_skips_rem_and_beginrem_blocks() {
        let sample = "\
rem single line comment
rem\ttab-delimited comment
ObjectTemplate.create ControlPoint cp_a
beginrem_object active_line
beginrem
ObjectTemplate.create ControlPoint cp_commented
endremark still_commented
rem nested comment
endrem
  REM uppercase comment
CombatArea.create ca_live
";
        let lines: Vec<&str> = bf2_active_lines(sample).collect();
        assert_eq!(
            lines,
            vec![
                "ObjectTemplate.create ControlPoint cp_a",
                "beginrem_object active_line",
                "CombatArea.create ca_live",
            ]
        );
    }

    #[test]
    fn parse_dod_zones_ignores_beginrem_combat_areas() {
        let sample = "\
beginrem
CombatArea.create ca_disabled
CombatArea.team 1
CombatArea.addAreaPoint 0/0
CombatArea.addAreaPoint 100/0
CombatArea.addAreaPoint 100/100
endrem
CombatArea.create ca_live
CombatArea.team 2
CombatArea.inverted 1
CombatArea.addAreaPoint -50/-50
CombatArea.addAreaPoint 50/-50
CombatArea.addAreaPoint 50/50
";
        let zones = parse_dod_zones(sample, 1024.0);
        assert_eq!(zones.len(), 1);
        // `CombatArea.team 2` forbids Team 2, so the protected DOD belongs to Team 1.
        assert_eq!(zones[0].team, DodTeam::Team1);
        assert_eq!(zones[0].bf2_points.len(), 3);
    }

    #[test]
    fn compose_child_pose_matches_hms_illustrious_and_ru_atc_cuba_ground_truth() {
        // HMS Illustrious on operation_soul_rebel AAS 64: parent at (1488.09, 29.23, -1696.425), yaw -26°.
        let (back_pos, back_yaw) = compose_child_pose(
            [1488.09, 29.23, -1696.425],
            -26.0,
            [129.2, -5.882, -2.436],
            180.0,
        );
        assert!((back_pos[0] - 1605.3).abs() < 0.15, "back_pos={back_pos:?}");
        assert!((back_pos[1] - 23.3).abs() < 0.15, "back_pos={back_pos:?}");
        assert!((back_pos[2] - (-1642.0)).abs() < 0.15, "back_pos={back_pos:?}");
        assert!((back_yaw - 154.0).abs() < 0.1, "back_yaw={back_yaw}");

        let (front_pos, front_yaw) = compose_child_pose(
            [1488.09, 29.23, -1696.425],
            -26.0,
            [-32.294, 3.044, 11.343],
            0.0,
        );
        assert!((front_pos[0] - 1454.1).abs() < 0.15, "front_pos={front_pos:?}");
        assert!((front_pos[1] - 32.3).abs() < 0.15, "front_pos={front_pos:?}");
        assert!((front_pos[2] - (-1700.4)).abs() < 0.15, "front_pos={front_pos:?}");
        assert!((front_yaw - 334.0).abs() < 0.1, "front_yaw={front_yaw}");

        // ru_atc_cuba on operation_soul_rebel AAS 64: parent at (76.0, 8.0, 1912.01), yaw 0°.
        let (sa3_pos, sa3_yaw) = compose_child_pose(
            [76.0, 8.0, 1912.01],
            0.0,
            [-516.0, 0.1, 60.0],
            -90.0,
        );
        assert_eq!(sa3_pos, [-440.0, 8.1, 1972.0]);
        assert_eq!(sa3_yaw, 270.0);
    }

    #[test]
    fn parse_child_mounts_discovers_nested_carrier_and_island_sams() {
        let mut emp_map = HashMap::new();
        emp_map.insert(
            "wasp_defence_back_atc".to_owned(),
            ("static_seasparrow".to_owned(), Some("static_phalanx_ciws".to_owned())),
        );
        emp_map.insert("sam_sa3_atc".to_owned(), ("static_sa3_goa".to_owned(), None));
        let sample = "\
ObjectTemplate.activeSafe PlayerControlObject gb_carrier_illustrious
ObjectTemplate.addTemplate wasp_defence_back_atc
ObjectTemplate.setPosition 129.2/-5.882/-2.436
ObjectTemplate.setRotation 180/0/0
ObjectTemplate.activeSafe PlayerControlObject ru_atc_cuba
ObjectTemplate.addTemplate sam_sa3_atc
ObjectTemplate.setPosition -516/0.1/60
ObjectTemplate.setRotation -90/0/0
";
        let mut mounts = HashMap::new();
        parse_child_mounts_from_text(sample, &emp_map, &mut mounts);
        assert_eq!(mounts["gb_carrier_illustrious"].len(), 1);
        assert_eq!(mounts["ru_atc_cuba"].len(), 1);
        assert_eq!(mounts["ru_atc_cuba"][0].local_yaw_deg, -90.0);
    }

    #[test]
    fn read_zip_capped_enforces_limit_and_handles_missing_entries() {
        use std::io::Write;
        use zip::write::SimpleFileOptions;

        let path = std::env::temp_dir().join(format!("pr_pack_cap_{}.zip", std::process::id()));
        {
            let file = File::create(&path).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            writer
                .start_file("small.txt", SimpleFileOptions::default())
                .unwrap();
            writer.write_all(b"hello").unwrap();
            writer
                .start_file("big.bin", SimpleFileOptions::default())
                .unwrap();
            writer.write_all(&[b'A'; 64]).unwrap();
            writer.finish().unwrap();
        }

        let mut archive = ZipArchive::new(BufReader::new(File::open(&path).unwrap())).unwrap();
        assert_eq!(
            read_zip_text_capped(&mut archive, "small.txt", 16).unwrap(),
            Some("hello".to_owned())
        );
        assert_eq!(
            read_zip_bytes_capped(&mut archive, "missing.txt", 16).unwrap(),
            None
        );
        assert!(read_zip_bytes_capped(&mut archive, "big.bin", 16).is_err());
        assert!(read_zip_text_capped(&mut archive, "big.bin", 16).is_err());
        assert_eq!(
            read_zip_bytes_capped(&mut archive, "big.bin", 64)
                .unwrap()
                .unwrap()
                .len(),
            64
        );

        let _ = fs::remove_file(&path);
    }
}
