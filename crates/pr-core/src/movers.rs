//! Mover profiles bundled from `data/movers.toml` (7 ground + Boat + Transport Heli).
//!
//! Speeds in `data/movers.toml` are calibrated PR-derived estimates with
//! per-field provenance tags because PR:BF2 v1.9.0.1 `.tweak` files do not
//! expose an absolute ground top-speed field and infantry speeds live in
//! `PRBF2.exe`.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

const DEFAULT_MOVERS_TOML: &str = include_str!("../../../data/movers.toml");
const DEFAULT_HELICOPTERS_TOML: &str = include_str!("../../../data/helicopters.toml");

/// Fixed pilot kit request, deck run, and squad loading delay before liftoff on PR:BF2
/// transport helicopters.
pub const HELI_PILOT_ENTRY_S: f64 = 10.0;

/// Practical idle warmup safety margin added on top of `heli_sim.py`'s bare `ay > g`
/// cold-start liftoff tick so pilots clear carrier decks/pads without over-torquing.
pub const HELI_WARMUP_MARGIN_S: f64 = 5.0;

/// Ratio of practical point-to-point opening cruise speed to `heli_sim.py`'s idealized
/// maximum-pitch steady-state terminal velocity.
pub const HELI_CRUISE_EFFICIENCY: f64 = 0.72;

/// Ratio of practical takeoff/flare acceleration and deceleration to `heli_sim.py`'s
/// idealized bang-bang 3-DOF trim.
pub const HELI_MANEUVER_EFFICIENCY: f64 = 0.60;

/// Physical traversal domain of a [`MoverKind`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum MoverDomain {
    Land,
    Sea,
    Air,
}

/// Mover classes modelled by Opening Flow reachability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoverKind {
    Foot,
    Bike,
    Jeep,
    Truck,
    ApcWheeled,
    ApcTracked,
    Tank,
    Boat,
    Heli,
}

impl MoverKind {
    pub const COUNT: usize = 9;

    pub const ALL: [MoverKind; Self::COUNT] = [
        Self::Foot,
        Self::Bike,
        Self::Jeep,
        Self::Truck,
        Self::ApcWheeled,
        Self::ApcTracked,
        Self::Tank,
        Self::Boat,
        Self::Heli,
    ];

    pub const GROUND: [MoverKind; 7] = [
        Self::Foot,
        Self::Bike,
        Self::Jeep,
        Self::Truck,
        Self::ApcWheeled,
        Self::ApcTracked,
        Self::Tank,
    ];

    pub const fn domain(self) -> MoverDomain {
        match self {
            Self::Boat => MoverDomain::Sea,
            Self::Heli => MoverDomain::Air,
            Self::Foot
            | Self::Bike
            | Self::Jeep
            | Self::Truck
            | Self::ApcWheeled
            | Self::ApcTracked
            | Self::Tank => MoverDomain::Land,
        }
    }

    pub const fn index(self) -> usize {
        match self {
            Self::Foot => 0,
            Self::Bike => 1,
            Self::Jeep => 2,
            Self::Truck => 3,
            Self::ApcWheeled => 4,
            Self::ApcTracked => 5,
            Self::Tank => 6,
            Self::Boat => 7,
            Self::Heli => 8,
        }
    }

    pub const fn from_index(idx: u8) -> Option<Self> {
        match idx {
            0 => Some(Self::Foot),
            1 => Some(Self::Bike),
            2 => Some(Self::Jeep),
            3 => Some(Self::Truck),
            4 => Some(Self::ApcWheeled),
            5 => Some(Self::ApcTracked),
            6 => Some(Self::Tank),
            7 => Some(Self::Boat),
            8 => Some(Self::Heli),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Foot => "foot",
            Self::Bike => "bike",
            Self::Jeep => "jeep",
            Self::Truck => "truck",
            Self::ApcWheeled => "apc_wheeled",
            Self::ApcTracked => "apc_tracked",
            Self::Tank => "tank",
            Self::Boat => "boat",
            Self::Heli => "heli",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Foot => "Infantry",
            Self::Bike => "Bike / ATV",
            Self::Jeep => "Jeep / Light",
            Self::Truck => "Truck / Logi",
            Self::ApcWheeled => "Wheeled APC",
            Self::ApcTracked => "Tracked APC / IFV",
            Self::Tank => "Tank / MBT",
            Self::Boat => "Boat",
            Self::Heli => "Transport Heli",
        }
    }
}

/// Per-field provenance tags for one [`MoverProfile`].
///
/// Expected prefixes in `data/movers.toml` are `"published:<url>"`,
/// `"extracted:<archive!entry>"`, or `"assumed"`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MoverSources {
    #[serde(default)]
    pub road_paved_mps: String,
    #[serde(default)]
    pub road_dirt_mps: String,
    #[serde(default)]
    pub offroad_mps: String,
    #[serde(default)]
    pub max_grade_deg: String,
    #[serde(default)]
    pub grade_k: String,
    #[serde(default, alias = "width_m")]
    pub min_width_m: String,
    #[serde(default, alias = "boarding_s")]
    pub boarding_delay_s: String,
    #[serde(default)]
    pub water_mps: String,
    #[serde(default)]
    pub air_mps: String,
    #[serde(default)]
    pub disembark_s: String,
    #[serde(default)]
    pub lz_radius_m: String,
    #[serde(default)]
    pub lz_max_grade_deg: String,
    #[serde(default)]
    pub min_depth_m: String,
    #[serde(default)]
    pub min_bridge_clearance_m: String,
}

impl MoverSources {
    /// Returns the first active field for `kind` (and `profile`) missing a provenance tag.
    pub fn first_missing_for(&self, kind: MoverKind, profile: &MoverProfile) -> Option<&'static str> {
        let missing = |value: &str| value.trim().is_empty();
        match kind.domain() {
            MoverDomain::Land => {
                let ground = [
                    ("road_paved_mps", self.road_paved_mps.as_str()),
                    ("road_dirt_mps", self.road_dirt_mps.as_str()),
                    ("offroad_mps", self.offroad_mps.as_str()),
                    ("max_grade_deg", self.max_grade_deg.as_str()),
                    ("grade_k", self.grade_k.as_str()),
                    ("min_width_m", self.min_width_m.as_str()),
                    ("boarding_delay_s", self.boarding_delay_s.as_str()),
                ]
                .into_iter()
                .find_map(|(field, value)| missing(value).then_some(field));
                if ground.is_some() {
                    return ground;
                }
                if profile.water_mps > 0.0 {
                    return [
                        ("water_mps", self.water_mps.as_str()),
                        ("min_depth_m", self.min_depth_m.as_str()),
                        ("min_bridge_clearance_m", self.min_bridge_clearance_m.as_str()),
                    ]
                    .into_iter()
                    .find_map(|(field, value)| missing(value).then_some(field));
                }
                None
            }
            MoverDomain::Sea => [
                ("water_mps", self.water_mps.as_str()),
                ("min_width_m", self.min_width_m.as_str()),
                ("boarding_delay_s", self.boarding_delay_s.as_str()),
                ("disembark_s", self.disembark_s.as_str()),
                ("min_depth_m", self.min_depth_m.as_str()),
                ("min_bridge_clearance_m", self.min_bridge_clearance_m.as_str()),
            ]
            .into_iter()
            .find_map(|(field, value)| missing(value).then_some(field)),
            MoverDomain::Air => [
                ("air_mps", self.air_mps.as_str()),
                ("boarding_delay_s", self.boarding_delay_s.as_str()),
                ("disembark_s", self.disembark_s.as_str()),
                ("lz_radius_m", self.lz_radius_m.as_str()),
                ("lz_max_grade_deg", self.lz_max_grade_deg.as_str()),
            ]
            .into_iter()
            .find_map(|(field, value)| missing(value).then_some(field)),
        }
    }
}

/// Optional extracted PR:BF2 drivetrain or stamina reference metadata.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MoverReference {
    #[serde(default)]
    pub representative_template: Option<String>,
    #[serde(default)]
    pub mass_kg: Option<f64>,
    #[serde(default)]
    pub torque: Option<f64>,
    #[serde(default)]
    pub differential: Option<f64>,
    #[serde(default)]
    pub wheel_radius_m: Option<f64>,
    #[serde(default)]
    pub slope_torque_mod: Option<f64>,
    #[serde(default)]
    pub sprint_recover_s: Option<f64>,
    #[serde(default)]
    pub sprint_dissipation_s: Option<f64>,
    #[serde(default)]
    pub sprint_limit: Option<f64>,
}

/// Calibrated speed, slope, width, and startup profile for one mover class.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MoverProfile {
    pub id: MoverKind,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub road_paved_mps: f64,
    #[serde(default)]
    pub road_dirt_mps: f64,
    #[serde(default)]
    pub offroad_mps: f64,
    #[serde(default)]
    pub max_grade_deg: f64,
    #[serde(default)]
    pub grade_k: f64,
    #[serde(default, alias = "width_m")]
    pub min_width_m: f64,
    #[serde(default, alias = "boarding_s")]
    pub boarding_delay_s: f64,
    #[serde(default)]
    pub water_mps: f64,
    #[serde(default)]
    pub air_mps: f64,
    #[serde(default)]
    pub disembark_s: f64,
    #[serde(default)]
    pub lz_radius_m: f64,
    #[serde(default)]
    pub lz_max_grade_deg: f64,
    #[serde(default)]
    pub min_depth_m: f64,
    #[serde(default)]
    pub min_bridge_clearance_m: f64,
    #[serde(default)]
    pub sources: MoverSources,
    #[serde(default)]
    pub reference: Option<MoverReference>,
}

impl MoverProfile {
    /// Speed multiplier for a signed rise-over-run `slope` (`dz / ds`).
    ///
    /// Returns `0.0` for non-finite inputs, invalid `max_grade_deg`, or slopes
    /// steeper than `max_grade_deg`.
    ///
    /// - `MoverKind::Foot` uses a Tobler-shaped curve normalized to `1.0` on
    ///   flat ground (`slope == 0.0`), peaking at `exp(0.175) ≈ 1.1912462` at
    ///   `slope == -0.05`.
    /// - Vehicles use a floored hyperbolic penalty uphill and a bounded linear
    ///   braking taper downhill (avoiding the `-1 / grade_k` pole of the uphill
    ///   formula). Valid vehicle outputs stay strictly in `[0.2, 1.0]`.
    pub fn grade_factor(&self, slope: f64) -> f64 {
        if self.id.domain() != MoverDomain::Land
            || !slope.is_finite()
            || !self.max_grade_deg.is_finite()
            || self.max_grade_deg <= 0.0
            || self.max_grade_deg >= 90.0
        {
            return 0.0;
        }
        let max_slope = self.max_grade_deg.to_radians().tan();
        if slope.abs() > max_slope {
            return 0.0;
        }
        if self.id == MoverKind::Foot {
            // Shift inside the exponent so slope = 0.0 evaluates to exp(0.0) = 1.0.
            return (-3.5 * ((slope + 0.05).abs() - 0.05)).exp();
        }
        if slope >= 0.0 {
            if !self.grade_k.is_finite() || self.grade_k < 0.0 {
                return 0.0;
            }
            (1.0 / (1.0 + self.grade_k * slope)).max(0.2)
        } else {
            let abs_deg = slope.abs().atan().to_degrees();
            if self.max_grade_deg <= 12.0 || abs_deg <= 12.0 {
                1.0
            } else {
                let t = (abs_deg - 12.0) / (self.max_grade_deg - 12.0);
                (1.0 - 0.4 * t).clamp(0.6, 1.0)
            }
        }
    }
}

/// Errors produced when parsing or validating a [`MoversConfig`].
#[derive(Debug, Clone, PartialEq)]
pub enum MoversError {
    Parse(String),
    EmptyLabel {
        id: MoverKind,
    },
    InvalidSpeed {
        id: MoverKind,
        field: &'static str,
        value: f64,
    },
    MissingSource {
        id: MoverKind,
        field: &'static str,
    },
    InvalidMaxGradeDeg {
        id: MoverKind,
        value: f64,
    },
    InvalidGradeK {
        id: MoverKind,
        value: f64,
    },
    InvalidMinWidthM {
        id: MoverKind,
        value: f64,
    },
    InvalidBoardingDelayS {
        id: MoverKind,
        value: f64,
    },
    InvalidField {
        id: MoverKind,
        field: &'static str,
        value: f64,
        expected: &'static str,
    },
    DuplicateMover {
        id: MoverKind,
    },
    MissingMover {
        id: MoverKind,
    },
}

impl fmt::Display for MoversError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(msg) => write!(f, "failed to parse movers TOML: {msg}"),
            Self::EmptyLabel { id } => {
                write!(f, "mover '{}' has an empty label", id.as_str())
            }
            Self::InvalidSpeed { id, field, value } => write!(
                f,
                "mover '{}' field '{field}' must be finite and > 0.0, got {value}",
                id.as_str()
            ),
            Self::MissingSource { id, field } => write!(
                f,
                "mover '{}' is missing provenance source for '{field}'",
                id.as_str()
            ),
            Self::InvalidMaxGradeDeg { id, value } => write!(
                f,
                "mover '{}' max_grade_deg must be finite and in (0, 90), got {value}",
                id.as_str()
            ),
            Self::InvalidGradeK { id, value } => write!(
                f,
                "mover '{}' grade_k must be finite and >= 0.0, got {value}",
                id.as_str()
            ),
            Self::InvalidMinWidthM { id, value } => write!(
                f,
                "mover '{}' min_width_m must be finite and in (0, 8.0], got {value}",
                id.as_str()
            ),
            Self::InvalidBoardingDelayS { id, value } => write!(
                f,
                "mover '{}' boarding_delay_s must be finite and >= 0.0, got {value}",
                id.as_str()
            ),
            Self::InvalidField {
                id,
                field,
                value,
                expected,
            } => write!(
                f,
                "mover '{}' field '{field}' must be {expected}, got {value}",
                id.as_str()
            ),
            Self::DuplicateMover { id } => {
                write!(f, "duplicate mover entry for '{}'", id.as_str())
            }
            Self::MissingMover { id } => {
                write!(f, "missing mover entry for '{}'", id.as_str())
            }
        }
    }
}

impl std::error::Error for MoversError {}

fn default_version() -> u32 {
    1
}

/// Complete catalog of all 9 mover profiles (7 ground + Boat + Transport Heli).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MoversConfig {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(rename = "mover", default)]
    pub movers: Vec<MoverProfile>,
}

impl MoversConfig {
    /// Parses a TOML catalog string and runs [`Self::validate`].
    pub fn from_toml_str(src: &str) -> Result<Self, MoversError> {
        let cfg: Self = toml::from_str(src).map_err(|e| MoversError::Parse(e.to_string()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Loads and validates the catalog bundled into the binary (`data/movers.toml`).
    pub fn load_default() -> Result<Self, MoversError> {
        Self::from_toml_str(DEFAULT_MOVERS_TOML)
    }

    pub fn by_kind(&self, kind: MoverKind) -> Option<&MoverProfile> {
        self.movers.iter().find(|m| m.id == kind)
    }

    /// Checks completeness, uniqueness, finite domain bounds, labels, and provenance tags.
    pub fn validate(&self) -> Result<(), MoversError> {
        let mut seen = [false; MoverKind::COUNT];
        for m in &self.movers {
            let idx = m.id.index();
            if seen[idx] {
                return Err(MoversError::DuplicateMover { id: m.id });
            }
            seen[idx] = true;

            if m.label.trim().is_empty() {
                return Err(MoversError::EmptyLabel { id: m.id });
            }

            match m.id.domain() {
                MoverDomain::Land => {
                    for (field, value) in [
                        ("road_paved_mps", m.road_paved_mps),
                        ("road_dirt_mps", m.road_dirt_mps),
                        ("offroad_mps", m.offroad_mps),
                    ] {
                        if !value.is_finite() || value <= 0.0 {
                            return Err(MoversError::InvalidSpeed {
                                id: m.id,
                                field,
                                value,
                            });
                        }
                    }

                    if !m.max_grade_deg.is_finite()
                        || m.max_grade_deg <= 0.0
                        || m.max_grade_deg >= 90.0
                    {
                        return Err(MoversError::InvalidMaxGradeDeg {
                            id: m.id,
                            value: m.max_grade_deg,
                        });
                    }

                    if !m.grade_k.is_finite() || m.grade_k < 0.0 {
                        return Err(MoversError::InvalidGradeK {
                            id: m.id,
                            value: m.grade_k,
                        });
                    }

                    if !m.min_width_m.is_finite() || m.min_width_m <= 0.0 || m.min_width_m > 8.0
                    {
                        return Err(MoversError::InvalidMinWidthM {
                            id: m.id,
                            value: m.min_width_m,
                        });
                    }

                    if !m.boarding_delay_s.is_finite() || m.boarding_delay_s < 0.0 {
                        return Err(MoversError::InvalidBoardingDelayS {
                            id: m.id,
                            value: m.boarding_delay_s,
                        });
                    }

                    if m.water_mps > 0.0 {
                        if !m.water_mps.is_finite() {
                            return Err(MoversError::InvalidSpeed {
                                id: m.id,
                                field: "water_mps",
                                value: m.water_mps,
                            });
                        }
                        for (field, value) in [
                            ("min_depth_m", m.min_depth_m),
                            ("min_bridge_clearance_m", m.min_bridge_clearance_m),
                        ] {
                            if !value.is_finite() || value < 0.0 {
                                return Err(MoversError::InvalidField {
                                    id: m.id,
                                    field,
                                    value,
                                    expected: "finite and >= 0.0",
                                });
                            }
                        }
                    }
                }
                MoverDomain::Sea => {
                    if !m.water_mps.is_finite() || m.water_mps <= 0.0 {
                        return Err(MoversError::InvalidSpeed {
                            id: m.id,
                            field: "water_mps",
                            value: m.water_mps,
                        });
                    }
                    if !m.min_width_m.is_finite() || m.min_width_m <= 0.0 {
                        return Err(MoversError::InvalidField {
                            id: m.id,
                            field: "min_width_m",
                            value: m.min_width_m,
                            expected: "finite and > 0.0",
                        });
                    }
                    if !m.boarding_delay_s.is_finite() || m.boarding_delay_s < 0.0 {
                        return Err(MoversError::InvalidBoardingDelayS {
                            id: m.id,
                            value: m.boarding_delay_s,
                        });
                    }
                    for (field, value) in [
                        ("disembark_s", m.disembark_s),
                        ("min_depth_m", m.min_depth_m),
                        ("min_bridge_clearance_m", m.min_bridge_clearance_m),
                    ] {
                        if !value.is_finite() || value < 0.0 {
                            return Err(MoversError::InvalidField {
                                id: m.id,
                                field,
                                value,
                                expected: "finite and >= 0.0",
                            });
                        }
                    }
                }
                MoverDomain::Air => {
                    if !m.air_mps.is_finite() || m.air_mps <= 0.0 {
                        return Err(MoversError::InvalidSpeed {
                            id: m.id,
                            field: "air_mps",
                            value: m.air_mps,
                        });
                    }
                    if !m.boarding_delay_s.is_finite() || m.boarding_delay_s < 0.0 {
                        return Err(MoversError::InvalidBoardingDelayS {
                            id: m.id,
                            value: m.boarding_delay_s,
                        });
                    }
                    if !m.disembark_s.is_finite() || m.disembark_s < 0.0 {
                        return Err(MoversError::InvalidField {
                            id: m.id,
                            field: "disembark_s",
                            value: m.disembark_s,
                            expected: "finite and >= 0.0",
                        });
                    }
                    if !m.lz_radius_m.is_finite() || m.lz_radius_m <= 0.0 {
                        return Err(MoversError::InvalidField {
                            id: m.id,
                            field: "lz_radius_m",
                            value: m.lz_radius_m,
                            expected: "finite and > 0.0",
                        });
                    }
                    if !m.lz_max_grade_deg.is_finite()
                        || m.lz_max_grade_deg <= 0.0
                        || m.lz_max_grade_deg > 45.0
                    {
                        return Err(MoversError::InvalidField {
                            id: m.id,
                            field: "lz_max_grade_deg",
                            value: m.lz_max_grade_deg,
                            expected: "finite and in (0, 45.0]",
                        });
                    }
                }
            }

            // [S1:S3-03] Reject non-finite or negative values on all numeric fields,
            // including inactive defaulted fields for a given mover domain.
            for (field, value) in [
                ("road_paved_mps", m.road_paved_mps),
                ("road_dirt_mps", m.road_dirt_mps),
                ("offroad_mps", m.offroad_mps),
                ("max_grade_deg", m.max_grade_deg),
                ("grade_k", m.grade_k),
                ("min_width_m", m.min_width_m),
                ("boarding_delay_s", m.boarding_delay_s),
                ("water_mps", m.water_mps),
                ("air_mps", m.air_mps),
                ("disembark_s", m.disembark_s),
                ("lz_radius_m", m.lz_radius_m),
                ("lz_max_grade_deg", m.lz_max_grade_deg),
                ("min_depth_m", m.min_depth_m),
                ("min_bridge_clearance_m", m.min_bridge_clearance_m),
            ] {
                if !value.is_finite() || value < 0.0 {
                    return Err(MoversError::InvalidField {
                        id: m.id,
                        field,
                        value,
                        expected: "finite and >= 0.0",
                    });
                }
            }

            if let Some(field) = m.sources.first_missing_for(m.id, m) {
                return Err(MoversError::MissingSource { id: m.id, field });
            }
        }

        for kind in MoverKind::ALL {
            if !seen[kind.index()] {
                return Err(MoversError::MissingMover { id: kind });
            }
        }

        Ok(())
    }
}

/// Flight-physics architecture classification in `data/helicopters.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeliArchitecture {
    PureHeli,
    HybridRocket,
    Tiltrotor,
    Fallback,
}

/// Optional extracted PR:BF2 reference telemetry for one helicopter template.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HeliReference {
    #[serde(default)]
    pub mass_kg: Option<f64>,
    #[serde(default)]
    pub drag: Option<f64>,
    #[serde(default)]
    pub hover_throttle: Option<f64>,
    #[serde(default)]
    pub colmesh_bbox_m: Option<[f64; 3]>,
}

/// Per-airframe flight characteristics loaded from `data/helicopters.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeliProfile {
    pub label: String,
    pub cruise_mps: f64,
    pub accel_mps2: f64,
    pub decel_mps2: f64,
    pub climb_mps: f64,
    pub spool_s: f64,
    pub architecture: HeliArchitecture,
    pub source: String,
    #[serde(default)]
    pub reference: Option<HeliReference>,
}

/// Resolved flight-phase parameters passed to the air routing solver.
#[derive(Debug, Clone, PartialEq)]
pub struct AirFlightProfile {
    pub template: Option<String>,
    pub label: Option<String>,
    pub cruise_mps: f64,
    pub accel_mps2: f64,
    pub decel_mps2: f64,
    pub climb_mps: f64,
    pub spool_s: f64,
    pub disembark_s: f64,
}

/// Errors produced when parsing or validating a [`HeliCatalog`].
#[derive(Debug, Clone, PartialEq)]
pub enum HeliCatalogError {
    Parse(String),
    EmptyLabel {
        template: String,
    },
    EmptySource {
        template: String,
    },
    InvalidField {
        template: String,
        field: &'static str,
        value: f64,
        expected: &'static str,
    },
    NonCanonicalKey {
        template: String,
    },
}

impl fmt::Display for HeliCatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Parse(msg) => write!(f, "failed to parse helicopters TOML: {msg}"),
            Self::EmptyLabel { template } => {
                write!(f, "helicopter '{template}' has an empty label")
            }
            Self::EmptySource { template } => {
                write!(f, "helicopter '{template}' has an empty source")
            }
            Self::InvalidField {
                template,
                field,
                value,
                expected,
            } => write!(
                f,
                "helicopter '{template}' field '{field}' must be {expected}, got {value}"
            ),
            Self::NonCanonicalKey { template } => {
                write!(
                    f,
                    "helicopter key '{template}' must be non-empty, trimmed, and lowercase"
                )
            }
        }
    }
}

impl std::error::Error for HeliCatalogError {}

/// Per-airframe transport helicopter catalog bundled from `data/helicopters.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HeliCatalog {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub helicopters: BTreeMap<String, HeliProfile>,
}

impl HeliCatalog {
    /// Parses a TOML helicopter catalog string and runs [`Self::validate`].
    pub fn from_toml_str(src: &str) -> Result<Self, HeliCatalogError> {
        let cfg: Self =
            toml::from_str(src).map_err(|e| HeliCatalogError::Parse(e.to_string()))?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Loads and validates the catalog bundled into the binary (`data/helicopters.toml`).
    pub fn load_default() -> Result<Self, HeliCatalogError> {
        Self::from_toml_str(DEFAULT_HELICOPTERS_TOML)
    }

    /// Checks canonical lowercase keys, non-empty metadata, and finite flight bounds.
    pub fn validate(&self) -> Result<(), HeliCatalogError> {
        for (template, profile) in &self.helicopters {
            if template.is_empty()
                || template.trim() != template
                || *template != template.to_ascii_lowercase()
            {
                return Err(HeliCatalogError::NonCanonicalKey {
                    template: template.clone(),
                });
            }
            if profile.label.trim().is_empty() {
                return Err(HeliCatalogError::EmptyLabel {
                    template: template.clone(),
                });
            }
            if profile.source.trim().is_empty() {
                return Err(HeliCatalogError::EmptySource {
                    template: template.clone(),
                });
            }
            for (field, value) in [
                ("cruise_mps", profile.cruise_mps),
                ("accel_mps2", profile.accel_mps2),
                ("decel_mps2", profile.decel_mps2),
                ("climb_mps", profile.climb_mps),
            ] {
                if !value.is_finite() || value <= 0.0 {
                    return Err(HeliCatalogError::InvalidField {
                        template: template.clone(),
                        field,
                        value,
                        expected: "finite and > 0.0",
                    });
                }
            }
            if !profile.spool_s.is_finite() || profile.spool_s < 0.0 {
                return Err(HeliCatalogError::InvalidField {
                    template: template.clone(),
                    field: "spool_s",
                    value: profile.spool_s,
                    expected: "finite and >= 0.0",
                });
            }
        }
        Ok(())
    }

    /// Look up a helicopter profile by template name (case-insensitive, `_bf2` suffix fallback).
    pub fn by_template(&self, template: &str) -> Option<&HeliProfile> {
        let normalized = template.trim().to_ascii_lowercase();
        if let Some(p) = self.helicopters.get(&normalized) {
            return Some(p);
        }
        normalized
            .strip_suffix("_bf2")
            .and_then(|stem| self.helicopters.get(stem))
    }

    /// Resolve a template into a gameplay-calibrated [`AirFlightProfile`], falling back to
    /// `fallback` while preserving `fallback.disembark_s` in both branches.
    ///
    /// `data/helicopters.toml` stores pure PR:BF2 steady-state physics from `heli_sim.py`;
    /// this method applies [`HELI_CRUISE_EFFICIENCY`], [`HELI_MANEUVER_EFFICIENCY`], and
    /// [`HELI_WARMUP_MARGIN_S`] so opening ETAs reflect practical pilot flight and warmup.
    pub fn resolve_or_fallback(
        &self,
        template: &str,
        fallback: &MoverProfile,
    ) -> AirFlightProfile {
        let normalized = template.trim().to_ascii_lowercase();
        if let Some(p) = self.by_template(&normalized) {
            AirFlightProfile {
                template: Some(normalized),
                label: Some(p.label.clone()),
                cruise_mps: p.cruise_mps * HELI_CRUISE_EFFICIENCY,
                accel_mps2: p.accel_mps2 * HELI_MANEUVER_EFFICIENCY,
                decel_mps2: p.decel_mps2 * HELI_MANEUVER_EFFICIENCY,
                climb_mps: p.climb_mps,
                spool_s: p.spool_s + HELI_WARMUP_MARGIN_S,
                disembark_s: fallback.disembark_s,
            }
        } else {
            AirFlightProfile {
                template: Some(normalized),
                label: None,
                cruise_mps: fallback.air_mps,
                accel_mps2: 5.0 * HELI_MANEUVER_EFFICIENCY,
                decel_mps2: 5.0 * HELI_MANEUVER_EFFICIENCY,
                climb_mps: 10.0,
                spool_s: (fallback.boarding_delay_s - HELI_PILOT_ENTRY_S).max(0.0),
                disembark_s: fallback.disembark_s,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn domains_counts_labels_and_indices_match_spec() {
        assert_eq!(MoverKind::COUNT, 9);
        assert_eq!(MoverKind::ALL.len(), 9);
        assert_eq!(MoverKind::GROUND.len(), 7);
        for (idx, kind) in MoverKind::ALL.into_iter().enumerate() {
            assert_eq!(kind.index(), idx);
            assert_eq!(MoverKind::from_index(idx as u8), Some(kind));
            assert!(!kind.label().is_empty());
        }
        assert_eq!(MoverKind::from_index(9), None);
        assert_eq!(MoverKind::Boat.domain(), MoverDomain::Sea);
        assert_eq!(MoverKind::Heli.domain(), MoverDomain::Air);
        for kind in MoverKind::GROUND {
            assert_eq!(kind.domain(), MoverDomain::Land);
        }
    }

    #[test]
    fn default_toml_loads_all_nine_movers_and_validates_bounds() {
        let cfg = MoversConfig::load_default().expect("data/movers.toml should validate");
        assert_eq!(cfg.movers.len(), 9);

        let boat = cfg.by_kind(MoverKind::Boat).expect("boat");
        assert_eq!(boat.water_mps, 15.0);
        assert_eq!(boat.boarding_delay_s, 10.0);
        assert_eq!(boat.disembark_s, 5.0);
        assert_eq!(boat.min_width_m, 3.5);
        assert_eq!(boat.min_depth_m, 0.5);
        assert_eq!(boat.min_bridge_clearance_m, 5.0);

        let heli = cfg.by_kind(MoverKind::Heli).expect("heli");
        assert_eq!(heli.air_mps, 36.0);
        assert_eq!(heli.boarding_delay_s, 45.0);
        assert_eq!(heli.disembark_s, 15.0);
        assert_eq!(heli.lz_radius_m, 10.0);
        assert_eq!(heli.lz_max_grade_deg, 12.0);
    }

    #[test]
    fn inactive_and_domain_specific_bounds_are_enforced() {
        let base = MoversConfig::load_default().expect("default");

        // Inactive field negative / NaN / Inf rejected on Land, Sea, Air.
        for bad in [-0.1, f64::NAN, f64::INFINITY] {
            let mut c1 = base.clone();
            c1.movers[0].air_mps = bad; // Foot inactive field
            assert!(matches!(
                c1.validate(),
                Err(MoversError::InvalidField { field: "air_mps", .. })
            ));

            let mut c2 = base.clone();
            let boat = c2.movers.iter_mut().find(|m| m.id == MoverKind::Boat).unwrap();
            boat.road_paved_mps = bad; // Boat inactive field
            assert!(matches!(
                c2.validate(),
                Err(MoversError::InvalidField { field: "road_paved_mps", .. })
            ));
        }

        // Amphibious land mover requires water_mps/min_depth_m/min_bridge_clearance_m provenance.
        let mut c3 = base.clone();
        let jeep = c3.movers.iter_mut().find(|m| m.id == MoverKind::Jeep).unwrap();
        jeep.sources.min_depth_m.clear();
        assert_eq!(
            c3.validate(),
            Err(MoversError::MissingSource {
                id: MoverKind::Jeep,
                field: "min_depth_m",
            })
        );

        // Heli lz_max_grade_deg <= 0 or > 45 rejected.
        let mut c4 = base.clone();
        c4.movers
            .iter_mut()
            .find(|m| m.id == MoverKind::Heli)
            .unwrap()
            .lz_max_grade_deg = 45.1;
        assert!(matches!(
            c4.validate(),
            Err(MoversError::InvalidField {
                id: MoverKind::Heli,
                field: "lz_max_grade_deg",
                ..
            })
        ));
    }
}
