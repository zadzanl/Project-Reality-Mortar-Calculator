//! Weapon and map data generated from the game by
//! `tools/extract-game-data/extract.py` (`data/weapons.toml`, `data/maps.toml`).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{ArcMode, PoweredMotor, Trajectory};

const DEFAULT_WEAPONS_TOML: &str = include_str!("../../../data/weapons.toml");
const DEFAULT_MAPS_TOML: &str = include_str!("../../../data/maps.toml");

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SightMode {
    #[default]
    MortarDrum,
    LadderZero,
    OpticReticle,
    PodTimed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WeaponCategory {
    Mortar,
    Rocket,
    Vehicle,
    Grenadier,
    Atgm,
    Emplacement,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WeaponProfile {
    pub id: String,
    pub name: String,
    pub category: WeaponCategory,
    /// Muzzle / initial launch velocity (m/s).
    pub velocity: f64,
    /// Rocket motor acceleration for guided or powered ballistic missiles (m/s²).
    #[serde(default)]
    pub acceleration: f64,
    /// Cruise speed cap for guided or powered ballistic missiles (m/s).
    #[serde(default)]
    pub max_speed: f64,
    /// Motor ignition delay (`GenericProjectile.startDelay`, s).
    #[serde(default)]
    pub motor_delay_s: f64,
    /// Perpendicular downward `ForceObject.constantForce` acceleration (m/s²).
    #[serde(default)]
    pub perp_accel: f64,
    /// Delay before `ForceObject` engages (`ForceObject.startDelay`, s).
    #[serde(default)]
    pub perp_delay_s: f64,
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
    /// Horizontal swivel limits relative to emplacement facing (degrees).
    /// Omitted (`None`) means full 360° traverse.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yaw_min_deg: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yaw_max_deg: Option<f64>,
    /// Mount muzzle height above ground/origin (m), when defined by `.tweak`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub muzzle_height_m: Option<f64>,
    pub arcs: Vec<ArcMode>,
    /// Procedural sight preview mode matching PR:BF2's in-game HUD/optic.
    #[serde(default)]
    pub sight_mode: SightMode,
    /// Gunner ADS vertical FOV (degrees) used for sight-vs-horizon scaling.
    #[serde(default = "default_ads_fov_deg")]
    pub ads_fov_deg: f64,
    /// Discrete zeroing range parameters (m) for iron-FCS / auto-FCS mounts.
    #[serde(default)]
    pub zero_min_m: Option<u32>,
    #[serde(default)]
    pub zero_max_m: Option<u32>,
    #[serde(default)]
    pub zero_step_m: Option<u32>,
    #[serde(default)]
    pub zero_default_m: Option<u32>,
    /// Pitch travel speed (deg/s) for timed elevation mounts (UB-32 Rocket Technical).
    #[serde(default)]
    pub pitch_deg_per_sec: Option<f64>,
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

fn default_ads_fov_deg() -> f64 {
    38.0
}

impl WeaponProfile {
    /// Flight model for this weapon under `base_gravity`.
    pub fn trajectory(&self, base_gravity: f64) -> Trajectory {
        Trajectory {
            velocity: self.velocity,
            gravity: base_gravity * self.gravity_modifier,
            drag: self.drag,
            motor: self.is_powered_ballistic().then_some(PoweredMotor {
                acceleration: self.acceleration,
                max_speed: self.max_speed,
                motor_delay_s: self.motor_delay_s,
                perp_accel: self.perp_accel,
                perp_delay_s: self.perp_delay_s,
                ttl_s: self.ttl_s,
            }),
        }
    }

    pub fn default_arc(&self) -> ArcMode {
        self.arcs.first().copied().unwrap_or(ArcMode::High)
    }

    /// Mounted on a vehicle, so the ground it stands on tilts the barrel.
    pub fn follows_chassis(&self) -> bool {
        matches!(self.category, WeaponCategory::Vehicle | WeaponCategory::Rocket)
    }

    /// Straight-line SACLOS guided missile (zero ballistic drop; tracks crosshair LOS).
    pub fn is_guided(&self) -> bool {
        self.category == WeaponCategory::Atgm
    }

    /// Dumb-fireable powered rocket/SAM whose trajectory integrates motor thrust
    /// and/or a perpendicular `ForceObject` (`missile_gravity_force`).
    pub fn is_powered_ballistic(&self) -> bool {
        !self.is_guided() && (self.acceleration > 0.0 || self.perp_accel > 0.0)
    }

    /// True when the mount has a restricted horizontal swivel arc (`< 360°`).
    pub fn has_limited_traverse(&self) -> bool {
        matches!((self.yaw_min_deg, self.yaw_max_deg), (Some(lo), Some(hi)) if (hi - lo) < 359.0)
    }

    /// Supported discrete zeroing ranges (m), empty for fixed-zero weapons.
    pub fn zero_steps(&self) -> Vec<u32> {
        if let (Some(min), Some(max), Some(step)) =
            (self.zero_min_m, self.zero_max_m, self.zero_step_m)
        {
            if step > 0 && max >= min {
                return (min..=max).step_by(step as usize).collect();
            }
        }
        self.sight_marks.clone()
    }

    /// Exact maximum slant distance covered before `ttl_s` expires (boost + cruise).
    pub fn guided_max_range(&self) -> f64 {
        if self.ttl_s <= 0.0 {
            return 0.0;
        }
        let v0 = self.velocity.max(0.0);
        let vmax = self.max_speed.max(v0);
        if self.acceleration > 0.0 && vmax > v0 {
            let t_acc = ((vmax - v0) / self.acceleration).min(self.ttl_s);
            let d_acc = v0 * t_acc + 0.5 * self.acceleration * t_acc * t_acc;
            let d_cruise = vmax * (self.ttl_s - t_acc).max(0.0);
            d_acc + d_cruise
        } else {
            v0 * self.ttl_s
        }
    }

    /// Exact flight time (s) for a guided missile to cover `slant_distance` (m),
    /// or `None` if it exceeds `ttl_s`.
    pub fn guided_time_to(&self, slant_distance: f64) -> Option<f64> {
        if slant_distance <= 0.0 || self.ttl_s <= 0.0 {
            return None;
        }
        if slant_distance > self.guided_max_range() + 1e-6 {
            return None;
        }
        let v0 = self.velocity.max(0.0);
        let vmax = self.max_speed.max(v0);
        let t = if self.acceleration > 0.0 && vmax > v0 {
            let t_acc = ((vmax - v0) / self.acceleration).min(self.ttl_s);
            let d_acc = v0 * t_acc + 0.5 * self.acceleration * t_acc * t_acc;
            if slant_distance <= d_acc {
                let disc = (v0 * v0 + 2.0 * self.acceleration * slant_distance).max(0.0);
                (-v0 + disc.sqrt()) / self.acceleration
            } else {
                t_acc + (slant_distance - d_acc) / vmax
            }
        } else if v0 > 0.0 {
            slant_distance / v0
        } else {
            return None;
        };
        (t <= self.ttl_s + 1e-6).then_some(t.min(self.ttl_s))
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
