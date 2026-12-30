//! PR:BF2 Dome of Death (DOD) polygons, coordinate conversion, point-in-polygon
//! containment, and zero-dependency ear-clipping triangulation.
//!
//! BF2 `CombatArea` coordinates are centered world metres `[-map_size/2, +map_size/2]`
//! with +X East and +Z North. In PR:BF2, `CombatArea.Inverted 1` with `CombatArea.team 1`
//! kills Team 1 inside the polygon — meaning it protects **Team 2's** base (Blue).
//! Conversely, `Inverted 1` with `team 2` protects **Team 1's** base (Red).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    MoverDomain, MoverKind, MoversConfig, Source, Vec2, WeaponCategory, WeaponProfile,
};

/// Symmetric out-of-bounds allowance (in half-map multiples from map centre)
/// for air and sea transport spawners placed off the playable terrain square.
pub const AIR_SEA_OOB_HALF_MAP_MULT: f64 = 4.0;

/// Which team's main base a Dome of Death protects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum DodTeam {
    /// Protected base for Team 1 (typically OPFOR / Red in PR:BF2).
    #[serde(rename = "1")]
    Team1,
    /// Protected base for Team 2 (typically BLUFOR / Blue in PR:BF2).
    #[serde(rename = "2")]
    Team2,
}

impl DodTeam {
    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Team1 => "RED",
            Self::Team2 => "BLUE",
        }
    }
}

/// One main-base Dome of Death polygon stored in original BF2 centered `(X, Z)` metres.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DodZone {
    #[serde(rename = "t")]
    pub team: DodTeam,
    /// Polygon vertices in BF2 centered world metres `[bf2_x, bf2_z]`.
    #[serde(rename = "p")]
    pub bf2_points: Vec<[f32; 2]>,
}

impl DodZone {
    /// Convert vertices from BF2 centered `(X, Z)` into top-left map metres `(x, y)`
    /// and remove consecutive duplicate points.
    pub fn map_points(&self, map_size: f64) -> Vec<Vec2> {
        let converted: Vec<Vec2> = self
            .bf2_points
            .iter()
            .map(|&[x, z]| bf2_to_map(f64::from(x), f64::from(z), map_size))
            .collect();
        clean_polygon(&converted)
    }

    pub fn contains(&self, point: Vec2, map_size: f64) -> bool {
        let poly = self.map_points(map_size);
        point_in_polygon(point, &poly)
    }
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// Deployable mortar availability on a specific PR:BF2 map layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MortarStatus {
    /// At least one team can build deployable mortars on this layer.
    Available,
    /// Map area is smaller than 2 km x 2 km (`realityassets.MORTAR_MAPAREA`).
    DisabledByMapSize,
    /// Disabled by gamemode (`gpm_skirmish`, `gpm_vehicles`, `gpm_cnc`) or
    /// neither team's faction has a mortar template (`MORTAR_TEMPLATES`, e.g. WW2/ARF).
    DisabledByLayerConfig,
    /// Crate-dependent factions have zero logistics/supply vehicles spawned on this layer.
    NoLogistics,
    #[default]
    Unknown,
}

/// One indirect-fire vehicle weapon spawned on a layer (`GamePlayObjects.con`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerVehicleSpawn {
    /// Weapon ID matching `data/weapons.toml` (e.g. `"rocket_technical_ub_32_57_mm"`).
    #[serde(rename = "w")]
    pub weapon_id: String,
    /// Team owning the spawner.
    #[serde(rename = "t")]
    pub team: DodTeam,
    /// Number of spawners for this weapon and team on the layer.
    #[serde(rename = "n")]
    pub count: u8,
}

/// One map-spawned static emplacement with exact world position and facing
/// extracted from `GamePlayObjects.con`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerEmplacement {
    /// Primary weapon ID matching `data/weapons.toml` (e.g. `"static_zis3_he"`, `"static_zpu4"`, `"atgm_tow"`).
    #[serde(rename = "w")]
    pub weapon_id: String,
    /// Optional secondary ammo variant ID (e.g. `"static_zis3_ap"`, `"static_spg9_heat"`).
    #[serde(rename = "a", default, skip_serializing_if = "Option::is_none")]
    pub alt_weapon_id: Option<String>,
    /// Initial owning team: `1` = Team 1 (Red), `2` = Team 2 (Blue), `0` = Neutral.
    #[serde(rename = "t")]
    pub team: u8,
    /// BF2 centered world X coordinate (m, +X East).
    #[serde(rename = "x")]
    pub bf2_x: f32,
    /// BF2 world Y altitude (m ASL from `Object.absolutePosition`).
    #[serde(rename = "y")]
    pub bf2_y: f32,
    /// BF2 centered world Z coordinate (m, +Z North).
    #[serde(rename = "z")]
    pub bf2_z: f32,
    /// Compass facing direction in degrees `[0, 360)` (0°=N, 90°=E).
    #[serde(rename = "r")]
    pub yaw_deg: f32,
}

impl LayerEmplacement {
    /// Convert BF2 centered `(X, Z)` into top-left map metres `(x, y)`.
    pub fn map_xy(&self, map_size: f64) -> Vec2 {
        bf2_to_map(f64::from(self.bf2_x), f64::from(self.bf2_z), map_size)
    }

    pub fn matches_weapon(&self, weapon_id: &str) -> bool {
        self.weapon_id == weapon_id || self.alt_weapon_id.as_deref() == Some(weapon_id)
    }
}

/// Per-layer asset availability extracted from PR:BF2 Python configs & `.con` spawners.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LayerAssets {
    #[serde(default)]
    pub mortars: MortarStatus,
    /// Short factual reason when mortars are unavailable or restricted to one team.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mortar_note: Option<String>,
    /// Exact mortar weapon ID buildable by Team 1 on this layer, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team1_mortar: Option<String>,
    /// Exact mortar weapon ID buildable by Team 2 on this layer, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team2_mortar: Option<String>,
    /// True on `gpm_vehicles` where infantry grenadier kits are stripped (`VEHICLES_KITS`).
    #[serde(default, skip_serializing_if = "is_false")]
    pub no_infantry_kits: bool,
    /// Indirect-fire vehicle weapons spawned on this layer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vehicles: Vec<LayerVehicleSpawn>,
}

/// Result of checking whether a weapon is fielded on the active map layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WeaponAvailability {
    Available,
    Unavailable {
        short_badge: &'static str,
        reason: String,
    },
}

impl WeaponAvailability {
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available)
    }
}

/// DOD polygons and asset availability for one map layer (e.g. `gpm_cq/128`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DodLayer {
    /// Canonical layer key, e.g. `"gpm_cq/128"`.
    pub id: String,
    /// Compact display name, e.g. `"AAS 128 (Lrg)"`.
    pub label: String,
    /// Team 1 faction code from `init.con`, e.g. `"ch"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team1: Option<String>,
    /// Team 2 faction code from `init.con`, e.g. `"usa"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team2: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zones: Vec<DodZone>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub emplacements: Vec<LayerEmplacement>,
    #[serde(default)]
    pub assets: LayerAssets,
}

impl DodLayer {
    pub fn has_dods(&self) -> bool {
        !self.zones.is_empty()
    }

    /// Return which team's DOD contains `point` (in map metres), if any.
    pub fn contains(&self, point: Vec2, map_size: f64) -> Option<DodTeam> {
        self.zones
            .iter()
            .find(|zone| zone.contains(point, map_size))
            .map(|zone| zone.team)
    }

    pub fn team_faction(&self, team: DodTeam) -> Option<&str> {
        match team {
            DodTeam::Team1 => self.team1.as_deref(),
            DodTeam::Team2 => self.team2.as_deref(),
        }
    }

    /// Check whether `weapon` is actually fielded on this layer (non-blocking warning info).
    pub fn check_weapon(&self, weapon: &WeaponProfile) -> WeaponAvailability {
        match weapon.category {
            WeaponCategory::Mortar => {
                let fielded = self.assets.team1_mortar.as_deref() == Some(weapon.id.as_str())
                    || self.assets.team2_mortar.as_deref() == Some(weapon.id.as_str());
                if fielded {
                    return WeaponAvailability::Available;
                }
                match self.assets.mortars {
                    MortarStatus::Unknown => WeaponAvailability::Available,
                    MortarStatus::DisabledByMapSize => WeaponAvailability::Unavailable {
                        short_badge: "NO MORTAR",
                        reason: "NO MORTARS ON THIS LAYER (MAP < 2KM)".to_owned(),
                    },
                    MortarStatus::DisabledByLayerConfig => {
                        let reason = match self.assets.mortar_note.as_deref() {
                            Some(note) => {
                                format!(
                                    "MORTARS DISABLED ON THIS LAYER ({})",
                                    note.to_ascii_uppercase()
                                )
                            }
                            None => "MORTARS DISABLED ON THIS LAYER".to_owned(),
                        };
                        WeaponAvailability::Unavailable {
                            short_badge: "NO MORTAR",
                            reason,
                        }
                    }
                    MortarStatus::NoLogistics => WeaponAvailability::Unavailable {
                        short_badge: "NO LOGI",
                        reason: "NO MORTARS ON THIS LAYER (NO LOGISTICS)".to_owned(),
                    },
                    MortarStatus::Available => {
                        let reason = match self.assets.mortar_note.as_deref() {
                            Some(note) => {
                                format!(
                                    "MORTAR NOT ON THIS LAYER ({})",
                                    note.to_ascii_uppercase()
                                )
                            }
                            None => "MORTAR TUBE NOT FIELDED ON THIS LAYER".to_owned(),
                        };
                        WeaponAvailability::Unavailable {
                            short_badge: "NO MORTAR",
                            reason,
                        }
                    }
                }
            }
            WeaponCategory::Vehicle | WeaponCategory::Rocket => {
                if self.assets.vehicles.iter().any(|v| v.weapon_id == weapon.id) {
                    WeaponAvailability::Available
                } else {
                    let reason = if weapon.category == WeaponCategory::Rocket {
                        "ROCKET TECHNICAL NOT SPAWNED ON THIS LAYER"
                    } else {
                        "VEHICLE NOT SPAWNED ON THIS LAYER"
                    };
                    WeaponAvailability::Unavailable {
                        short_badge: "NO VEH",
                        reason: reason.to_owned(),
                    }
                }
            }
            WeaponCategory::Grenadier => {
                if self.assets.no_infantry_kits {
                    return WeaponAvailability::Unavailable {
                        short_badge: "VEH ONLY",
                        reason: "NO INFANTRY GRENADIERS (VEHICLE WARFARE)".to_owned(),
                    };
                }
                if self.team1.is_none() && self.team2.is_none() {
                    return WeaponAvailability::Available;
                }
                let matches_team = [self.team1.as_deref(), self.team2.as_deref()]
                    .into_iter()
                    .flatten()
                    .any(|code| weapon.factions.iter().any(|f| f == code));
                if matches_team {
                    WeaponAvailability::Available
                } else {
                    WeaponAvailability::Unavailable {
                        short_badge: "OFF LAYER",
                        reason: "FACTION WEAPON NOT ON THIS LAYER".to_owned(),
                    }
                }
            }
            WeaponCategory::Atgm => {
                if self.emplacements.iter().any(|e| e.matches_weapon(&weapon.id)) {
                    return WeaponAvailability::Available;
                }
                if self.team1.is_none() && self.team2.is_none() {
                    return WeaponAvailability::Available;
                }
                let matches_team = [self.team1.as_deref(), self.team2.as_deref()]
                    .into_iter()
                    .flatten()
                    .any(|code| weapon.factions.iter().any(|f| f == code));
                if matches_team {
                    WeaponAvailability::Available
                } else {
                    WeaponAvailability::Unavailable {
                        short_badge: "OFF LAYER",
                        reason: "ATGM NOT IN LAYER FACTIONS".to_owned(),
                    }
                }
            }
            WeaponCategory::Emplacement => {
                if self.emplacements.iter().any(|e| e.matches_weapon(&weapon.id)) {
                    WeaponAvailability::Available
                } else {
                    WeaponAvailability::Unavailable {
                        short_badge: "NO STATIC",
                        reason: "EMPLACEMENT NOT SPAWNED ON THIS LAYER".to_owned(),
                    }
                }
            }
        }
    }

    pub fn is_weapon_available(&self, weapon: &WeaponProfile) -> bool {
        self.check_weapon(weapon).is_available()
    }
}

/// Complete catalog of DOD layers across all PR:BF2 maps.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct DodCatalog {
    pub game_version: String,
    pub maps: BTreeMap<String, Vec<DodLayer>>,
}

impl DodCatalog {
    /// All extracted layers for `map_id` (empty slice if none).
    pub fn layers_for(&self, map_id: &str) -> &[DodLayer] {
        self.maps
            .get(&map_id.to_lowercase())
            .map_or(&[], Vec::as_slice)
    }

    /// Look up `layer_id` on `map_id`, falling back to the map's default (first) layer.
    pub fn layer(&self, map_id: &str, layer_id: Option<&str>) -> Option<&DodLayer> {
        let layers = self.layers_for(map_id);
        layer_id
            .and_then(|wanted| layers.iter().find(|l| l.id == wanted))
            .or_else(|| layers.first())
    }
}

/// Convert BF2 centered world coordinates `(X, Z)` (`[-map_size/2, +map_size/2]`,
/// +X East, +Z North) into our top-left map coordinates `(x, y)` (+X East, +Y South).
pub fn bf2_to_map(bf2_x: f64, bf2_z: f64, map_size: f64) -> Vec2 {
    let half = map_size * 0.5;
    Vec2::new(bf2_x + half, half - bf2_z)
}

/// Remove consecutive duplicate points (including a closing vertex equal to the first).
pub fn clean_polygon(points: &[Vec2]) -> Vec<Vec2> {
    let mut cleaned: Vec<Vec2> = Vec::with_capacity(points.len());
    for &pt in points {
        let same_as_prev = cleaned
            .last()
            .is_some_and(|prev| (prev.x - pt.x).hypot(prev.y - pt.y) < 1e-4);
        if !same_as_prev {
            cleaned.push(pt);
        }
    }
    while cleaned.len() >= 2 {
        let first = cleaned[0];
        let last = *cleaned.last().unwrap();
        if (first.x - last.x).hypot(first.y - last.y) < 1e-4 {
            cleaned.pop();
        } else {
            break;
        }
    }
    cleaned
}

/// Even-odd ray-casting test; works on arbitrary concave polygons regardless of winding.
pub fn point_in_polygon(point: Vec2, polygon: &[Vec2]) -> bool {
    if polygon.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = polygon.len() - 1;
    for i in 0..polygon.len() {
        let a = polygon[i];
        let b = polygon[j];
        let crosses_y = (a.y > point.y) != (b.y > point.y);
        if crosses_y {
            let x_hit = (b.x - a.x) * (point.y - a.y) / (b.y - a.y) + a.x;
            if point.x < x_hit {
                inside = !inside;
            }
        }
        j = i;
    }
    inside
}

/// Twice the signed shoelace area (`> 0` for CW in screen coords where +Y is down).
pub fn signed_area2(polygon: &[Vec2]) -> f64 {
    if polygon.len() < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    let mut j = polygon.len() - 1;
    for i in 0..polygon.len() {
        sum += polygon[j].x * polygon[i].y - polygon[i].x * polygon[j].y;
        j = i;
    }
    sum
}

fn cross(a: Vec2, b: Vec2, c: Vec2) -> f64 {
    (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x)
}

fn point_in_triangle(p: Vec2, a: Vec2, b: Vec2, c: Vec2, winding: f64) -> bool {
    let eps = -1e-7;
    cross(a, b, p) * winding >= eps
        && cross(b, c, p) * winding >= eps
        && cross(c, a, p) * winding >= eps
}

fn same_point(a: Vec2, b: Vec2) -> bool {
    (a.x - b.x).hypot(a.y - b.y) < 1e-6
}

/// Triangulate a simple (possibly concave) polygon via ear clipping.
///
/// Returns index triples into `polygon` suitable for `egui::epaint::Mesh`.
pub fn triangulate_polygon(polygon: &[Vec2]) -> Vec<[usize; 3]> {
    let n = polygon.len();
    if n < 3 {
        return Vec::new();
    }
    if n == 3 {
        return vec![[0, 1, 2]];
    }
    let area2 = signed_area2(polygon);
    if area2.abs() < 1e-9 {
        return Vec::new();
    }
    let winding = if area2 > 0.0 { 1.0 } else { -1.0 };
    let mut ring: Vec<usize> = (0..n).collect();
    let mut triangles = Vec::with_capacity(n - 2);

    while ring.len() > 3 {
        let len = ring.len();
        let mut clipped = false;

        // Pass 1: standard strict convex ear with no other vertex inside.
        for i in 0..len {
            let prev = ring[(i + len - 1) % len];
            let curr = ring[i];
            let next = ring[(i + 1) % len];
            let (a, b, c) = (polygon[prev], polygon[curr], polygon[next]);
            if cross(a, b, c) * winding <= 1e-7 {
                continue;
            }
            let blocked = ring.iter().copied().any(|idx| {
                if idx == prev || idx == curr || idx == next {
                    return false;
                }
                let p = polygon[idx];
                if same_point(p, a) || same_point(p, b) || same_point(p, c) {
                    return false;
                }
                point_in_triangle(p, a, b, c, winding)
            });
            if !blocked {
                triangles.push([prev, curr, next]);
                ring.remove(i);
                clipped = true;
                break;
            }
        }
        if clipped {
            continue;
        }

        // Pass 2: drop collinear / zero-area vertices that stall strict clipping.
        if let Some(collinear) = (0..len).find(|&i| {
            let prev = ring[(i + len - 1) % len];
            let curr = ring[i];
            let next = ring[(i + 1) % len];
            cross(polygon[prev], polygon[curr], polygon[next]).abs() <= 1e-7
        }) {
            ring.remove(collinear);
            continue;
        }

        // Pass 3: graceful fallback for slightly self-touching BF2 mapper polygons
        // (clip the sharpest convex ear with the fewest enclosed points).
        let best = (0..len)
            .filter_map(|i| {
                let prev = ring[(i + len - 1) % len];
                let curr = ring[i];
                let next = ring[(i + 1) % len];
                let (a, b, c) = (polygon[prev], polygon[curr], polygon[next]);
                let cr = cross(a, b, c) * winding;
                if cr <= 0.0 {
                    return None;
                }
                let inside_count = ring
                    .iter()
                    .copied()
                    .filter(|&idx| {
                        idx != prev
                            && idx != curr
                            && idx != next
                            && point_in_triangle(polygon[idx], a, b, c, winding)
                    })
                    .count();
                Some((inside_count, cr, i, [prev, curr, next]))
            })
            .min_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));

        if let Some((_, _, idx, tri)) = best {
            triangles.push(tri);
            ring.remove(idx);
        } else {
            break;
        }
    }

    if ring.len() == 3 {
        let [a, b, c] = [ring[0], ring[1], ring[2]];
        if cross(polygon[a], polygon[b], polygon[c]).abs() > 1e-9 {
            triangles.push([a, b, c]);
        }
    }
    triangles
}
