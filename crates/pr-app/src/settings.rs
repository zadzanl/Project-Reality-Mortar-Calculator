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
        }
    }
}
