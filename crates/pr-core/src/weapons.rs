//! Weapon and map data generated from the game by
//! `tools/extract-game-data/extract.py` (`data/weapons.toml`, `data/maps.toml`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{ArcMode, Trajectory};

const DEFAULT_WEAPONS_TOML: &str = include_str!("../../../data/weapons.toml");
const DEFAULT_MAPS_TOML: &str = include_str!("../../../data/maps.toml");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeaponCategory {
    Mortar,
    Rocket,
    Vehicle,
    Grenadier,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WeaponProfile {
    pub id: String,
    pub name: String,
    pub category: WeaponCategory,
    /// Muzzle velocity (m/s).
    pub velocity: f64,
    pub gravity_modifier: f64,
    /// Linear drag per second.
    #[serde(default)]
    pub drag: f64,
    /// Projectile lifetime (s); zero means unlimited.
    pub ttl_s: f64,
    #[serde(default)]
    pub splash_m: f64,
    #[serde(default)]
    pub dispersion_deg: f64,
    /// Elevation limits relative to the mount (degrees).
    pub min_elev_deg: f64,
    pub max_elev_deg: f64,
    pub arcs: Vec<ArcMode>,
    /// Faction codes that field this weapon.
    #[serde(default)]
    pub factions: Vec<String>,
    /// Game template names behind this entry.
    #[serde(default)]
    pub assets: Vec<String>,
    /// Range-sight settings the launcher offers (m).
    #[serde(default)]
    pub sight_marks: Vec<u32>,
    /// Velocity those marks were drawn for.
    #[serde(default)]
    pub sight_velocity: Option<f64>,
}

impl WeaponProfile {
    /// Flight model for this weapon under `base_gravity`.
    pub fn trajectory(&self, base_gravity: f64) -> Trajectory {
        Trajectory {
            velocity: self.velocity,
            gravity: base_gravity * self.gravity_modifier,
            drag: self.drag,
        }
    }

    pub fn default_arc(&self) -> ArcMode {
        self.arcs.first().copied().unwrap_or(ArcMode::High)
    }

    /// Mounted on a vehicle, so the ground it stands on tilts the barrel.
    pub fn follows_chassis(&self) -> bool {
        matches!(self.category, WeaponCategory::Vehicle | WeaponCategory::Rocket)
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct WeaponsConfig {
    pub game_version: String,
    /// The engine's gravity, before weapon modifiers (m/s²).
    pub gravity: f64,
    /// Faction code to display name.
    #[serde(default)]
    pub factions: BTreeMap<String, String>,
    pub weapons: Vec<WeaponProfile>,
}

impl WeaponsConfig {
    pub fn from_toml_str(src: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(src)
    }

    /// The data bundled into the binary.
    pub fn load_default() -> Result<Self, toml::de::Error> {
        Self::from_toml_str(DEFAULT_WEAPONS_TOML)
    }

    pub fn by_id(&self, id: &str) -> Option<&WeaponProfile> {
        self.weapons.iter().find(|w| w.id == id)
    }
}

/// What the game files say about one map.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MapInfo {
    /// Edge length of the playable square (m).
    pub size: f64,
    /// Elevation of the highest heightmap value (m).
    pub height_scale: f64,
    pub resolution: usize,
    #[serde(default)]
    pub water_level: Option<f64>,
    /// Factions that play on this map in any layer.
    #[serde(default)]
    pub factions: Vec<String>,
    /// Ids of vehicle-mounted weapons that spawn here.
    #[serde(default)]
    pub vehicle_weapons: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MapCatalog {
    pub maps: BTreeMap<String, MapInfo>,
}

impl MapCatalog {
    pub fn from_toml_str(src: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(src)
    }

    pub fn load_default() -> Result<Self, toml::de::Error> {
        Self::from_toml_str(DEFAULT_MAPS_TOML)
    }

    pub fn get(&self, map_name: &str) -> Option<&MapInfo> {
        self.maps.get(map_name)
    }
}
