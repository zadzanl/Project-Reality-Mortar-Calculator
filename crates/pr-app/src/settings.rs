//! Preferences kept between runs.

use pr_core::ArcMode;
use serde::{Deserialize, Serialize};

use crate::fire::MortarGravity;

pub const STORAGE_KEY: &str = "pr-mortar-settings";

/// Vertical mapping used by the elevation profile's Y axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ProfileScale {
    /// Compresses high arcs while keeping low-relief terrain readable.
    #[default]
    ShiftedLog,
    /// Uses equal screen distance for equal metres of elevation.
    Linear,
}

/// Which team's Opening Flow corridors are displayed on the map.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum FlowTeams {
    Team1,
    Team2,
    #[default]
    Both,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub map: Option<String>,
    /// Selected map layer ID for DOD overlay (e.g. `"gpm_cq/128"`).
    pub layer: Option<String>,
    pub weapon: String,
    /// Preferred arc for weapons that offer both.
    pub arc: Option<ArcMode>,
    /// List every faction's weapons, not only the map's.
    pub all_factions: bool,
    pub mortar_gravity: MortarGravity,
    pub dark: bool,
    pub grid: bool,
    /// Overlay viewport-edge A-M / 1-13 grid indices (off by default to avoid
    /// doubling up on minimaps with baked-in PR grid borders).
    pub grid_labels: bool,
    /// Render main-base Dome of Death (DOD) boundaries for the selected layer.
    pub dod: bool,
    /// Render map-spawned static emplacement pins for the selected layer (`E`).
    pub emplacements: bool,
    pub contours: bool,
    pub contour_opacity: f32,
    /// Render the `.prdsm` building-height overlay on the map (`B`).
    pub buildings: bool,
    /// Include `.prdsm` buildings in trajectory and direct-LOS occlusion checks.
    pub building_occlusion: bool,
    pub rings: bool,
    /// Show the reverse-solved Fire-From Ring around `T1` (`P`).
    pub park_ring: bool,
    /// Include local terrain pitch under the chassis for Fire-From Ring
    /// (`None` = on for hull-fixed vehicles, off otherwise).
    pub park_ring_slope: Option<bool>,
    /// Lock the active discrete `RANGE` zero instead of max-range elevation.
    pub park_ring_use_zero: bool,
    pub dispersion: bool,
    pub profile: bool,
    pub profile_scale: ProfileScale,
    pub sight_preview: bool,
    /// Fetch PRSPY once on startup and load the top populated English server
    /// (only when no CLI `--map` or pins are present).
    pub auto_sync_prspy: bool,
    pub always_on_top: bool,
    /// Only the readout, in a small window over the game.
    pub compact: bool,
    /// Render the Opening Flow reachability/corridor overlay on the map (`O`).
    pub flow_enabled: bool,
    /// Opening Flow reachability horizon in minutes (`0..=7.5`, legacy key kept in minutes).
    pub flow_horizon_min: f32,
    /// Which team's Opening Flow corridors are shown.
    pub flow_teams: FlowTeams,
    /// Optional single mover class filter (`None` = merged across all movers).
    pub flow_mover: Option<pr_core::MoverKind>,
    /// Show corridor likelihood heatmap instead of time-to-arrival bands.
    pub flow_likelihood: bool,
    /// Exponent applied to corridor likelihood weights.
    pub flow_exponent: f32,
    /// Include land ground vehicles/infantry in Opening Flow.
    #[serde(default = "default_true")]
    pub flow_land: bool,
    /// Include sea/amphibious watercraft in Opening Flow.
    #[serde(default = "default_true")]
    pub flow_sea: bool,
    /// Include air transport helicopters in Opening Flow.
    #[serde(default)]
    pub flow_air: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            map: None,
            layer: None,
            weapon: "mortar_m252".to_owned(),
            arc: None,
            all_factions: false,
            mortar_gravity: MortarGravity::default(),
            dark: true,
            grid: true,
            grid_labels: false,
            dod: true,
            emplacements: true,
            contours: false,
            contour_opacity: 0.32,
            buildings: false,
            building_occlusion: true,
            rings: true,
            park_ring: false,
            park_ring_slope: None,
            park_ring_use_zero: false,
            dispersion: true,
            profile: true,
            profile_scale: ProfileScale::default(),
            sight_preview: true,
            auto_sync_prspy: false,
            always_on_top: false,
            compact: false,
            flow_enabled: false,
            flow_horizon_min: 5.0,
            flow_teams: FlowTeams::Both,
            flow_mover: None,
            flow_likelihood: true,
            flow_exponent: 4.0,
            flow_land: true,
            flow_sea: true,
            flow_air: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_defaults_and_legacy_json_deserialization() {
        let defaults = Settings::default();
        assert!(!defaults.flow_enabled);
        assert_eq!(defaults.flow_horizon_min, 5.0);
        assert_eq!(defaults.flow_teams, FlowTeams::Both);
        assert_eq!(defaults.flow_mover, None);
        assert!(defaults.flow_likelihood);
        assert_eq!(defaults.flow_exponent, 4.0);
        assert!(defaults.flow_land);
        assert!(defaults.flow_sea);
        assert!(!defaults.flow_air);

        // Older persisted settings JSON without any `flow_*` keys must decode cleanly.
        let legacy_json = r#"{"map":"muttrah_city_2","compact":true}"#;
        let decoded: Settings = serde_json::from_str(legacy_json).expect("legacy json decodes");
        assert_eq!(decoded.map.as_deref(), Some("muttrah_city_2"));
        assert!(decoded.compact);
        assert!(!decoded.flow_enabled);
        assert_eq!(decoded.flow_horizon_min, 5.0);
        assert_eq!(decoded.flow_teams, FlowTeams::Both);
        assert_eq!(decoded.flow_mover, None);
        assert!(decoded.flow_likelihood);
        assert_eq!(decoded.flow_exponent, 4.0);
        assert!(decoded.flow_land);
        assert!(decoded.flow_sea);
        assert!(!decoded.flow_air);
    }

    #[test]
    fn settings_flow_fields_roundtrip() {
        let settings = Settings {
            flow_enabled: true,
            flow_horizon_min: 8.5,
            flow_teams: FlowTeams::Team2,
            flow_mover: Some(pr_core::MoverKind::ApcWheeled),
            flow_likelihood: false,
            flow_exponent: 2.5,
            flow_land: false,
            flow_sea: false,
            flow_air: true,
            ..Settings::default()
        };
        let encoded = serde_json::to_string(&settings).expect("encodes");
        let decoded: Settings = serde_json::from_str(&encoded).expect("decodes");
        assert_eq!(decoded, settings);
    }
}
