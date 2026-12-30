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
        if !map_size.is_finite() || map_size <= 0.0 {
            return Vec::new();
        }
        let converted: Vec<Vec2> = self
            .bf2_points
            .iter()
            .filter(|&&[x, z]| x.is_finite() && z.is_finite())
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

fn is_zero_u16(value: &u16) -> bool {
    *value == 0
}

fn is_zero_pair(pair: &[u8; 2]) -> bool {
    *pair == [0, 0]
}

/// Origin category for an opening-flow infantry spawn cluster.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpawnKind {
    MainBase,
    MapperRally,
    SkirmishStart,
}

/// Compact infantry spawn cluster extracted from `GamePlayObjects.con`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerSpawnCluster {
    pub team: DodTeam,
    pub cp: i32,
    pub group: u8,
    pub n: u16,
    /// BF2 centered world X coordinate (m, +X East).
    pub bf2_x: f32,
    /// BF2 centered world Z coordinate (m, +Z North).
    pub bf2_z: f32,
    pub radius_m: f32,
    pub kind: SpawnKind,
}

impl LayerSpawnCluster {
    /// Convert BF2 centered `(X, Z)` into top-left map metres `(x, y)`.
    pub fn map_xy(&self, map_size: f64) -> Vec2 {
        bf2_to_map(f64::from(self.bf2_x), f64::from(self.bf2_z), map_size)
    }
}

/// Control point extracted from `GamePlayObjects.con` for opening-flow seeding
/// and objective selection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerControlPoint {
    pub id: i32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub team: Option<DodTeam>,
    /// BF2 centered world X coordinate (m, +X East).
    pub bf2_x: f32,
    /// BF2 centered world Z coordinate (m, +Z North).
    pub bf2_z: f32,
    pub sgid: u32,
    #[serde(default)]
    pub fixed: bool,
}

impl LayerControlPoint {
    /// Convert BF2 centered `(X, Z)` into top-left map metres `(x, y)`.
    pub fn map_xy(&self, map_size: f64) -> Vec2 {
        bf2_to_map(f64::from(self.bf2_x), f64::from(self.bf2_z), map_size)
    }
}

/// Ground transport spawner extracted from `GamePlayObjects.con`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LayerTransportSpawn {
    pub template: String,
    pub kind: MoverKind,
    pub team: DodTeam,
    /// BF2 centered world X coordinate (m, +X East).
    pub bf2_x: f32,
    /// BF2 centered world Z coordinate (m, +Z North).
    pub bf2_z: f32,
    pub yaw_deg: f32,
    pub seats: u8,
    pub cp: i32,
    #[serde(default, skip_serializing_if = "is_zero_u16")]
    pub delay_s: u16,
    #[serde(default, skip_serializing_if = "is_false")]
    pub once: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub amphibious: bool,
}

impl LayerTransportSpawn {
    /// Convert BF2 centered `(X, Z)` into top-left map metres `(x, y)`.
    pub fn map_xy(&self, map_size: f64) -> Vec2 {
        bf2_to_map(f64::from(self.bf2_x), f64::from(self.bf2_z), map_size)
    }
}

/// Resolved opening-flow routing seed derived from a [`DodLayer`].
#[derive(Debug, Clone, PartialEq)]
pub struct OpeningSource {
    pub kind: MoverKind,
    pub source: Source,
    pub template: Option<String>,
    pub seats: u8,
    pub amphibious: bool,
    pub raw_delay_s: u16,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spawns: Vec<LayerSpawnCluster>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub control_points: Vec<LayerControlPoint>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub transports: Vec<LayerTransportSpawn>,
    /// Unmodelled helicopter spawner counts indexed as `[team1_count, team2_count]`
    /// (index `0` = `DodTeam::Team1`, `1` = `DodTeam::Team2`).
    #[serde(default, skip_serializing_if = "is_zero_pair")]
    pub unmodelled_helis: [u8; 2],
    /// Unmodelled boat/ship spawner counts indexed as `[team1_count, team2_count]`
    /// (index `0` = `DodTeam::Team1`, `1` = `DodTeam::Team2`).
    #[serde(default, skip_serializing_if = "is_zero_pair")]
    pub unmodelled_boats: [u8; 2],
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

    /// Return `(unmodelled_helis, unmodelled_boats)` counts for `team`.
    pub const fn unmodelled_counts(&self, team: DodTeam) -> (u8, u8) {
        let idx = match team {
            DodTeam::Team1 => 0,
            DodTeam::Team2 => 1,
        };
        (self.unmodelled_helis[idx], self.unmodelled_boats[idx])
    }

    /// Derive deterministic opening-flow routing sources for `team` up to `max_horizon_s`.
    ///
    /// Applies locked defaults:
    /// - Foot spawn clusters (`n > 0`) start at `t = 0.0` with `radius_m` clamped to `[0, 100]`
    ///   (non-finite `radius_m` sanitized to `0.0`) and `weight = n`.
    /// - Transport spawners (`kind != MoverKind::Foot`, `seats > 0`) are included when their
    ///   owning control point exists and is held by `Some(team)` at `t = 0` (excluding
    ///   neutral/enemy/missing CPs), including `once == true` single-spawn vehicles, with
    ///   `start_s = delay_s + profile.boarding_delay_s` and `weight = 1.0`, omitted when
    ///   `start_s >= max_horizon_s`.
    /// - Non-finite coordinates are rejected. `Land` movers must lie within `[0.0, map_size]`;
    ///   `Sea` and `Air` movers are accepted within `±AIR_SEA_OOB_HALF_MAP_MULT * (map_size / 2)`.
    pub fn opening_sources(
        &self,
        team: DodTeam,
        map_size: f64,
        movers: &MoversConfig,
        max_horizon_s: f64,
    ) -> Vec<OpeningSource> {
        if !map_size.is_finite()
            || map_size <= 0.0
            || !max_horizon_s.is_finite()
            || max_horizon_s <= 0.0
        {
            return Vec::new();
        }

        let half_map = map_size * 0.5;
        let mut out = Vec::with_capacity(self.spawns.len() + self.transports.len());

        for spawn in &self.spawns {
            if spawn.team != team || spawn.n == 0 {
                continue;
            }
            if !spawn.bf2_x.is_finite() || !spawn.bf2_z.is_finite() {
                continue;
            }
            let at = spawn.map_xy(map_size);
            if !(0.0..=map_size).contains(&at.x) || !(0.0..=map_size).contains(&at.y) {
                continue;
            }
            let radius_m = if spawn.radius_m.is_finite() {
                f64::from(spawn.radius_m).clamp(0.0, 100.0)
            } else {
                0.0
            };
            out.push(OpeningSource {
                kind: MoverKind::Foot,
                source: Source {
                    at,
                    radius_m,
                    start_s: 0.0,
                    weight: f64::from(spawn.n),
                },
                template: None,
                seats: 1,
                amphibious: false,
                raw_delay_s: 0,
            });
        }

        for transport in &self.transports {
            if transport.team != team || transport.kind == MoverKind::Foot || transport.seats == 0 {
                continue;
            }
            let Some(profile) = movers.by_kind(transport.kind) else {
                continue;
            };
            let Some(at) = self.transport_map_xy(transport, team, map_size, half_map) else {
                continue;
            };
            let start_s = f64::from(transport.delay_s) + profile.boarding_delay_s;
            if !start_s.is_finite() || start_s < 0.0 || start_s >= max_horizon_s {
                continue;
            }
            out.push(OpeningSource {
                kind: transport.kind,
                source: Source {
                    at,
                    radius_m: 0.0,
                    start_s,
                    weight: 1.0,
                },
                template: Some(transport.template.clone()),
                seats: transport.seats,
                amphibious: transport.amphibious && transport.kind.domain() == MoverDomain::Land,
                raw_delay_s: transport.delay_s,
            });
        }

        out
    }

    /// Derive deterministic opening-flow helicopter seeds for `team` without adding
    /// speculative global `boarding_delay_s` (so per-airframe spool delays are evaluated
    /// against `max_horizon_s` downstream).
    pub fn opening_heli_sources(
        &self,
        team: DodTeam,
        map_size: f64,
        max_horizon_s: f64,
    ) -> Vec<OpeningSource> {
        if !map_size.is_finite()
            || map_size <= 0.0
            || !max_horizon_s.is_finite()
            || max_horizon_s <= 0.0
        {
            return Vec::new();
        }

        let half_map = map_size * 0.5;
        let mut out = Vec::new();

        for transport in &self.transports {
            if transport.team != team || transport.kind != MoverKind::Heli || transport.seats == 0
            {
                continue;
            }
            let Some(at) = self.transport_map_xy(transport, team, map_size, half_map) else {
                continue;
            };
            let start_s = f64::from(transport.delay_s);
            if start_s >= max_horizon_s {
                continue;
            }
            out.push(OpeningSource {
                kind: MoverKind::Heli,
                source: Source {
                    at,
                    radius_m: 0.0,
                    start_s,
                    weight: 1.0,
                },
                template: Some(transport.template.clone()),
                seats: transport.seats,
                amphibious: false,
                raw_delay_s: transport.delay_s,
            });
        }

        out
    }

    fn transport_map_xy(
        &self,
        transport: &LayerTransportSpawn,
        team: DodTeam,
        map_size: f64,
        half_map: f64,
    ) -> Option<Vec2> {
        let cp_owned_by_team = self
            .control_points
            .iter()
            .find(|cp| cp.id == transport.cp)
            .is_some_and(|cp| cp.team == Some(team));
        if !cp_owned_by_team {
            return None;
        }
        if !transport.bf2_x.is_finite() || !transport.bf2_z.is_finite() {
            return None;
        }
        let at = transport.map_xy(map_size);
        match transport.kind.domain() {
            MoverDomain::Land => {
                if !(0.0..=map_size).contains(&at.x) || !(0.0..=map_size).contains(&at.y) {
                    return None;
                }
            }
            MoverDomain::Sea | MoverDomain::Air => {
                let max_oob = AIR_SEA_OOB_HALF_MAP_MULT * half_map;
                if f64::from(transport.bf2_x).abs() > max_oob
                    || f64::from(transport.bf2_z).abs() > max_oob
                {
                    return None;
                }
            }
        }
        Some(at)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_layer() -> DodLayer {
        DodLayer {
            id: "gpm_cq/64".to_owned(),
            label: "AAS 64".to_owned(),
            team1: Some("mec".to_owned()),
            team2: Some("usa".to_owned()),
            zones: Vec::new(),
            emplacements: Vec::new(),
            assets: LayerAssets::default(),
            spawns: Vec::new(),
            control_points: Vec::new(),
            transports: Vec::new(),
            unmodelled_helis: [0, 0],
            unmodelled_boats: [0, 0],
        }
    }

    fn foot_spawn(team: DodTeam, bf2_x: f32, bf2_z: f32, radius_m: f32, n: u16) -> LayerSpawnCluster {
        LayerSpawnCluster {
            team,
            cp: 1,
            group: 1,
            n,
            bf2_x,
            bf2_z,
            radius_m,
            kind: SpawnKind::MainBase,
        }
    }

    fn transport_spawn(
        team: DodTeam,
        kind: MoverKind,
        cp: i32,
        bf2_x: f32,
        bf2_z: f32,
        delay_s: u16,
        once: bool,
    ) -> LayerTransportSpawn {
        LayerTransportSpawn {
            template: format!("veh_{}", kind.as_str()),
            kind,
            team,
            bf2_x,
            bf2_z,
            yaw_deg: 90.0,
            seats: 4,
            cp,
            delay_s,
            once,
            amphibious: false,
        }
    }

    #[test]
    fn opening_sources_rejects_bad_bounds_and_non_finite_coords() {
        let movers = MoversConfig::load_default().expect("default movers");
        let mut layer = empty_layer();
        layer.control_points.push(LayerControlPoint {
            id: 1,
            name: "Main".to_owned(),
            team: Some(DodTeam::Team1),
            bf2_x: 0.0,
            bf2_z: 0.0,
            sgid: 1,
            fixed: true,
        });
        layer.spawns = vec![
            foot_spawn(DodTeam::Team1, f32::NAN, 0.0, 5.0, 4),
            foot_spawn(DodTeam::Team1, 0.0, f32::INFINITY, 5.0, 4),
            foot_spawn(DodTeam::Team1, 1e38, 0.0, 5.0, 4),
            foot_spawn(DodTeam::Team1, -1024.1, 0.0, 5.0, 4),
            foot_spawn(DodTeam::Team1, -1024.0, 1024.0, 5.0, 4),
        ];
        layer.transports = vec![
            transport_spawn(DodTeam::Team1, MoverKind::Jeep, 1, f32::NAN, 0.0, 0, false),
            transport_spawn(DodTeam::Team1, MoverKind::Jeep, 1, 0.0, f32::NEG_INFINITY, 0, false),
            transport_spawn(DodTeam::Team1, MoverKind::Jeep, 1, 1e38, 0.0, 0, false),
            transport_spawn(DodTeam::Team1, MoverKind::Jeep, 1, 0.0, -1024.5, 0, false),
            transport_spawn(DodTeam::Team1, MoverKind::Jeep, 1, 1024.0, -1024.0, 0, false),
        ];

        assert!(layer.opening_sources(DodTeam::Team1, 0.0, &movers, 900.0).is_empty());
        assert!(layer.opening_sources(DodTeam::Team1, f64::NAN, &movers, 900.0).is_empty());
        assert!(layer.opening_sources(DodTeam::Team1, 2048.0, &movers, 0.0).is_empty());
        assert!(layer.opening_sources(DodTeam::Team1, 2048.0, &movers, f64::INFINITY).is_empty());

        let got = layer.opening_sources(DodTeam::Team1, 2048.0, &movers, 900.0);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].kind, MoverKind::Foot);
        assert_eq!(got[0].source.at, Vec2::new(0.0, 0.0));
        assert_eq!(got[1].kind, MoverKind::Jeep);
        assert_eq!(got[1].source.at, Vec2::new(2048.0, 2048.0));
    }

    #[test]
    fn opening_sources_sanitizes_radius_and_skips_zero_count_spawns() {
        let movers = MoversConfig::load_default().expect("default movers");
        let mut layer = empty_layer();
        layer.spawns = vec![
            foot_spawn(DodTeam::Team2, 0.0, 0.0, 10.0, 0),
            foot_spawn(DodTeam::Team2, 10.0, 20.0, -15.0, 2),
            foot_spawn(DodTeam::Team2, 20.0, 30.0, 250.0, 6),
            foot_spawn(DodTeam::Team2, 30.0, 40.0, f32::NAN, 1),
            foot_spawn(DodTeam::Team2, 40.0, 50.0, f32::INFINITY, 3),
            foot_spawn(DodTeam::Team1, 0.0, 0.0, 12.0, 8),
        ];

        let got = layer.opening_sources(DodTeam::Team2, 2048.0, &movers, 900.0);
        assert_eq!(got.len(), 4);
        assert_eq!(got[0].source.radius_m, 0.0);
        assert_eq!(got[0].source.weight, 2.0);
        assert_eq!(got[0].source.start_s, 0.0);
        assert_eq!(got[0].template, None);
        assert_eq!(got[0].seats, 1);

        assert_eq!(got[1].source.radius_m, 100.0);
        assert_eq!(got[1].source.weight, 6.0);
        assert_eq!(got[2].source.radius_m, 0.0);
        assert_eq!(got[3].source.radius_m, 0.0);
    }

    #[test]
    fn opening_sources_filters_cp_ownership_delays_once_and_horizon() {
        let movers = MoversConfig::load_default().expect("default movers");
        let jeep_delay = movers.by_kind(MoverKind::Jeep).expect("jeep").boarding_delay_s;
        let tank_delay = movers.by_kind(MoverKind::Tank).expect("tank").boarding_delay_s;

        let mut layer = empty_layer();
        layer.control_points = vec![
            LayerControlPoint {
                id: 1,
                name: "Team1 Main".to_owned(),
                team: Some(DodTeam::Team1),
                bf2_x: -500.0,
                bf2_z: 0.0,
                sgid: 10,
                fixed: true,
            },
            LayerControlPoint {
                id: 2,
                name: "Neutral Flag".to_owned(),
                team: None,
                bf2_x: 0.0,
                bf2_z: 0.0,
                sgid: 20,
                fixed: false,
            },
            LayerControlPoint {
                id: 3,
                name: "Team2 Main".to_owned(),
                team: Some(DodTeam::Team2),
                bf2_x: 500.0,
                bf2_z: 0.0,
                sgid: 30,
                fixed: true,
            },
        ];
        layer.transports = vec![
            // Included: owned by Team1, delay 0, once = true (one-time t=0 vehicle)
            transport_spawn(DodTeam::Team1, MoverKind::Jeep, 1, -480.0, 10.0, 0, true),
            // Included: owned by Team1, delayed but < max_horizon_s (120 + 30 = 150 < 200)
            transport_spawn(DodTeam::Team1, MoverKind::Tank, 1, -470.0, 20.0, 120, false),
            // Omitted: start_s == max_horizon_s (170 + 30 = 200 >= 200)
            transport_spawn(DodTeam::Team1, MoverKind::Jeep, 1, -460.0, 30.0, (200.0 - jeep_delay) as u16, false),
            // Excluded: neutral CP
            transport_spawn(DodTeam::Team1, MoverKind::Jeep, 2, 0.0, 0.0, 0, false),
            // Excluded: enemy CP
            transport_spawn(DodTeam::Team1, MoverKind::Jeep, 3, 500.0, 0.0, 0, false),
            // Excluded: missing CP
            transport_spawn(DodTeam::Team1, MoverKind::Jeep, 99, 0.0, 0.0, 0, false),
            // Excluded: wrong team
            transport_spawn(DodTeam::Team2, MoverKind::Jeep, 3, 500.0, 0.0, 0, false),
            // Excluded: invalid transport kind Foot
            transport_spawn(DodTeam::Team1, MoverKind::Foot, 1, -450.0, 0.0, 0, false),
        ];

        let got = layer.opening_sources(DodTeam::Team1, 2048.0, &movers, 200.0);
        assert_eq!(got.len(), 2);

        assert_eq!(got[0].kind, MoverKind::Jeep);
        assert_eq!(got[0].source.start_s, jeep_delay);
        assert_eq!(got[0].source.radius_m, 0.0);
        assert_eq!(got[0].source.weight, 1.0);
        assert_eq!(got[0].template.as_deref(), Some("veh_jeep"));
        assert_eq!(got[0].seats, 4);

        assert_eq!(got[1].kind, MoverKind::Tank);
        assert_eq!(got[1].source.start_s, 120.0 + tank_delay);
        assert_eq!(got[1].template.as_deref(), Some("veh_tank"));
    }

    #[test]
    fn opening_sources_serde_backward_compat_and_zero_pair_skip() {
        let legacy_json = r#"{"id":"gpm_cq/64","label":"AAS 64"}"#;
        let decoded: DodLayer = serde_json::from_str(legacy_json).expect("decode legacy");
        assert!(decoded.spawns.is_empty());
        assert!(decoded.control_points.is_empty());
        assert!(decoded.transports.is_empty());
        assert_eq!(decoded.unmodelled_helis, [0, 0]);
        assert_eq!(decoded.unmodelled_boats, [0, 0]);
        assert_eq!(decoded.unmodelled_counts(DodTeam::Team1), (0, 0));

        let reencoded = serde_json::to_string(&decoded).expect("encode legacy");
        assert!(!reencoded.contains("spawns"));
        assert!(!reencoded.contains("control_points"));
        assert!(!reencoded.contains("transports"));
        assert!(!reencoded.contains("unmodelled_helis"));
        assert!(!reencoded.contains("unmodelled_boats"));

        let mut populated = decoded;
        populated.spawns.push(LayerSpawnCluster {
            team: DodTeam::Team1,
            cp: 1,
            group: 2,
            n: 8,
            bf2_x: -100.0,
            bf2_z: 200.0,
            radius_m: 6.0,
            kind: SpawnKind::MapperRally,
        });
        populated.control_points.push(LayerControlPoint {
            id: 1,
            name: "Rally".to_owned(),
            team: None,
            bf2_x: 0.0,
            bf2_z: 0.0,
            sgid: 7,
            fixed: false,
        });
        populated
            .transports
            .push(transport_spawn(DodTeam::Team2, MoverKind::Truck, 2, 10.0, -20.0, 45, true));
        populated.unmodelled_helis = [1, 2];
        populated.unmodelled_boats = [0, 3];

        assert_eq!(populated.unmodelled_counts(DodTeam::Team1), (1, 0));
        assert_eq!(populated.unmodelled_counts(DodTeam::Team2), (2, 3));

        let roundtrip: DodLayer =
            serde_json::from_str(&serde_json::to_string(&populated).expect("encode"))
                .expect("decode roundtrip");
        assert_eq!(roundtrip, populated);
    }

    #[test]
    fn dod_zone_map_points_rejects_bad_map_size_and_non_finite_vertices() {
        let zone = DodZone {
            team: DodTeam::Team1,
            bf2_points: vec![
                [0.0, 0.0],
                [f32::NAN, 10.0],
                [100.0, 0.0],
                [50.0, f32::INFINITY],
                [100.0, 100.0],
            ],
        };
        assert!(zone.map_points(f64::NAN).is_empty());
        assert!(zone.map_points(0.0).is_empty());
        assert!(zone.map_points(-512.0).is_empty());

        let pts = zone.map_points(2048.0);
        assert_eq!(
            pts,
            vec![
                Vec2::new(1024.0, 1024.0),
                Vec2::new(1124.0, 1024.0),
                Vec2::new(1124.0, 924.0),
            ]
        );
    }

    #[test]
    fn opening_sources_handles_seats_zero_air_sea_oob_and_amphibious() {
        let movers = MoversConfig::load_default().expect("default movers");
        let mut layer = empty_layer();
        layer.control_points.push(LayerControlPoint {
            id: 1,
            name: "Main".to_owned(),
            team: Some(DodTeam::Team1),
            bf2_x: 0.0,
            bf2_z: 0.0,
            sgid: 1,
            fixed: true,
        });

        let mut zero_seats = transport_spawn(DodTeam::Team1, MoverKind::Jeep, 1, 0.0, 0.0, 0, false);
        zero_seats.seats = 0;

        let mut amphib_apc =
            transport_spawn(DodTeam::Team1, MoverKind::ApcWheeled, 1, 10.0, 20.0, 0, false);
        amphib_apc.amphibious = true;

        // 2048 m map => half_map = 1024 m, OOB limit = 4.0 * 1024 = 4096 m.
        let mut boat_oob_ok =
            transport_spawn(DodTeam::Team1, MoverKind::Boat, 1, -4096.0, 4096.0, 0, false);
        boat_oob_ok.amphibious = true; // Sea mover should not surface amphibious=true on OpeningSource.
        let boat_oob_too_far =
            transport_spawn(DodTeam::Team1, MoverKind::Boat, 1, 4096.1, 0.0, 0, false);
        let heli_oob_ok =
            transport_spawn(DodTeam::Team1, MoverKind::Heli, 1, 4096.0, -4096.0, 0, false);
        let heli_oob_too_far =
            transport_spawn(DodTeam::Team1, MoverKind::Heli, 1, 0.0, -4096.1, 0, false);
        let land_oob =
            transport_spawn(DodTeam::Team1, MoverKind::Jeep, 1, 1024.5, 0.0, 0, false);

        layer.transports = vec![
            zero_seats,
            amphib_apc,
            boat_oob_ok,
            boat_oob_too_far,
            heli_oob_ok,
            heli_oob_too_far,
            land_oob,
        ];

        let got = layer.opening_sources(DodTeam::Team1, 2048.0, &movers, 900.0);
        assert_eq!(got.len(), 3);

        assert_eq!(got[0].kind, MoverKind::ApcWheeled);
        assert!(got[0].amphibious);

        assert_eq!(got[1].kind, MoverKind::Boat);
        assert!(!got[1].amphibious);
        assert_eq!(got[1].source.at, Vec2::new(-3072.0, -3072.0));

        assert_eq!(got[2].kind, MoverKind::Heli);
        assert!(!got[2].amphibious);
        assert_eq!(got[2].source.at, Vec2::new(5120.0, 5120.0));
    }

    #[test]
    fn transport_spawn_skips_default_fields_in_json() {
        let default_spawn =
            transport_spawn(DodTeam::Team1, MoverKind::Jeep, 1, 0.0, 0.0, 0, false);
        let encoded = serde_json::to_string(&default_spawn).expect("encode");
        assert!(!encoded.contains("delay_s"));
        assert!(!encoded.contains("once"));
        assert!(!encoded.contains("amphibious"));

        let mut custom = default_spawn;
        custom.delay_s = 15;
        custom.once = true;
        custom.amphibious = true;
        let encoded_custom = serde_json::to_string(&custom).expect("encode custom");
        assert!(encoded_custom.contains("delay_s"));
        assert!(encoded_custom.contains("once"));
        assert!(encoded_custom.contains("amphibious"));
        let decoded: LayerTransportSpawn =
            serde_json::from_str(&encoded_custom).expect("decode custom");
        assert_eq!(decoded, custom);
    }
}
