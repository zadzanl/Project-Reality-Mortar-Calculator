//! Extract PR:BF2 Dome of Death (DOD) polygons from `Levels/<map>/server.zip`
//! into a compact deflate-compressed `data/dod_layers.bin`.
//!
//! Parses both `CombatArea.*` and `CombatAreaPython.*` blocks from every
//! `GameModes/<mode>/<size>/GamePlayObjects.con` across all maps in `data/maps.toml`.

use std::collections::{BTreeMap, HashMap};
use std::error::Error;
use std::fs::{self, File};
use std::io::{BufReader, Read};
use std::path::Path;

use pr_assets::encode_dod_catalog;
use pr_core::{DodCatalog, DodLayer, DodTeam, DodZone, MapCatalog};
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

fn read_zip_text(archive: &mut ZipArchive<BufReader<File>>, name: &str) -> Option<String> {
    let mut file = archive.by_name(name).ok()?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf).ok()?;
    // Latin-1 decode (byte-preserving into UTF-8) for BF2 `.con` files.
    Some(buf.into_iter().map(char::from).collect())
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
        let mut stack: Vec<(bool, bool)> = Vec::new(); // (active, matched_any_branch)
        for raw in text.lines() {
            let line = raw.trim();
            if line.is_empty() || line.to_ascii_lowercase().starts_with("rem ") {
                continue;
            }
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
                let target = tokens[1].to_ascii_lowercase();
                if target.ends_with("faction_init.con") && tokens.len() >= 4 {
                    let faction = base_faction(tokens[3]);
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

    for raw in text.lines() {
        let line = raw.trim();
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
        // Drop closing duplicate vertex equal to first.
        while area.points.len() >= 2 {
            let first = area.points[0];
            let last = *area.points.last().unwrap();
            if (first[0] - last[0]).hypot(first[1] - last[1]) < 0.05 {
                area.points.pop();
            } else {
                break;
            }
        }
        // Main-base DODs: Inverted=1, team in {1, 2}, not air-only (2 or 5), >= 3 verts.
        if !area.inverted || area.points.len() < 3 || matches!(area.vehicles, Some(2 | 5)) {
            continue;
        }
        // BF2 polarity: Inverted=1 + team=1 kills Team 1 -> protects Team 2 (Blue).
        let protected = match area.team {
            Some(1) => DodTeam::Team2,
            Some(2) => DodTeam::Team1,
            _ => continue,
        };
        // Skip polygons completely outside the playable map square (e.g. distant airbases).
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
        Some("aasinfantry" | "coopinfantry") => Some("Inf"),
        Some("aasalternative" | "coopalternative") => Some("Alt"),
        Some("aasfullassets" | "coopfullassets") if size == 64 => Some("Std"),
        Some("aasfulllarge" | "aaslarge" | "coopfulllarge" | "cooplarge") => Some("Lrg"),
        Some("aasfullassets") if size == 128 => Some("Lrg"),
        Some("headon") => Some("Head-On"),
        _ => None,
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
    let mut maps: BTreeMap<String, Vec<DodLayer>> = BTreeMap::new();
    let (mut total_layers, mut total_zones, mut total_verts) = (0usize, 0usize, 0usize);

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
                let name = archive.by_index(i).ok()?.name().to_owned();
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
                .then_with(|| b.1.cmp(&a.1))
                .then_with(|| a.0.cmp(&b.0))
        });

        let half_map = (info.size * 0.5) as f32;
        let mut layers = Vec::new();
        for (mode, size, exact_path) in gpo_entries {
            let Some(gpo_text) = read_zip_text(&mut archive, &exact_path) else {
                continue;
            };
            let zones = parse_dod_zones(&gpo_text, half_map);
            if zones.is_empty() {
                continue;
            }
            let size_str = size.to_string();
            let (team1, team2) = layer_factions(&mut archive, &names, &mode, &size_str);
            let maptype = desc_types.get(&(mode.clone(), size)).map(String::as_str);
            let label = format_layer_label(&mode, size, maptype);
            total_layers += 1;
            total_zones += zones.len();
            total_verts += zones.iter().map(|z| z.bf2_points.len()).sum::<usize>();
            layers.push(DodLayer {
                id: format!("{mode}/{size}"),
                label,
                team1,
                team2,
                zones,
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
        "extracted PR {} DOD layers -> {}: {} maps, {} layers, {} zones, {} verts ({} B raw JSON -> {} B / {:.1} KB compressed)",
        dod_catalog.game_version,
        out_path.display(),
        dod_catalog.maps.len(),
        total_layers,
        total_zones,
        total_verts,
        raw_json.len(),
        encoded.len(),
        encoded.len() as f64 / 1024.0,
    );
    Ok(())
}
