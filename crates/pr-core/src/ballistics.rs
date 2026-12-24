//! Firing solutions: angle, azimuth, arc limits, terrain clearance, dispersion
//! and the range-sight setting. Flight maths lives in [`crate::trajectory`].

use std::f64::consts::{FRAC_PI_4, PI};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{
    Heightmap, Trajectory, Vec3, WeaponProfile, DEGREES_PER_CIRCLE, MILS_PER_CIRCLE,
    PR_GAME_GRAVITY,
};

/// Ignore ground contact this close to the muzzle and the target (metres).
const TERRAIN_MARGIN_M: f64 = 3.0;

/// Trajectory arc branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArcMode {
    High,
    Low,
}

/// Non-fatal firing solution warnings.
#[derive(Debug, Clone, PartialEq)]
pub enum SolutionWarning {
    /// `|target.z - launcher.z| > 200 m` (parity with the web calculator).
    ExtremeElevation { height_delta_m: f64 },
}

/// Why there is no firing solution.
#[derive(Debug, Clone, PartialEq)]
pub enum SolutionError {
    /// Launcher and target are less than a metre apart.
    OutOfRangeMin { distance: f64, min_distance: f64 },
    /// The projectile cannot get there on this arc before its lifetime ends.
    OutOfRangeMax { distance: f64, height_delta: f64 },
    /// Required elevation exceeds the mount's upper limit.
    AngleTooHigh { required_deg: f64, max_deg: f64 },
    /// Required elevation is below the mount's lower limit.
    AngleTooLow { required_deg: f64, min_deg: f64 },
    /// Invalid grid reference, coordinate, or heightmap parameter.
    InvalidCoordinate(String),
}

impl fmt::Display for SolutionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::OutOfRangeMin { distance, min_distance } => {
                write!(f, "target too close ({distance:.1}m < min {min_distance:.1}m)")
            }
            Self::OutOfRangeMax { distance, height_delta } => write!(
                f,
                "target unreachable (distance {distance:.0}m, height {height_delta:+.0}m)"
            ),
            Self::AngleTooHigh { required_deg, max_deg } => {
                write!(f, "elevation too high ({required_deg:.1}° > max {max_deg:.1}°)")
            }
            Self::AngleTooLow { required_deg, min_deg } => {
                write!(f, "elevation too low ({required_deg:.1}° < min {min_deg:.1}°)")
            }
            Self::InvalidCoordinate(message) => write!(f, "invalid coordinate: {message}"),
        }
    }
}

impl std::error::Error for SolutionError {}

/// Per-shot choices.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SolveOptions {
    pub arc: ArcMode,
    /// Gravity before the weapon's own modifier (m/s²).
    pub base_gravity: f64,
    /// Extra height above the target point, e.g. building floors.
    pub target_height_offset_m: f64,
    /// Vehicle pitch along the firing azimuth (degrees, nose-up positive).
    /// Only applies to vehicle-mounted weapons.
    pub chassis_pitch_deg: f64,
}

impl Default for SolveOptions {
    fn default() -> Self {
        Self {
            arc: ArcMode::High,
            base_gravity: PR_GAME_GRAVITY,
            target_height_offset_m: 0.0,
            chassis_pitch_deg: 0.0,
        }
    }
}

/// Expected impact spread around the target.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DispersionEllipse {
    /// Half-length along the firing azimuth (metres).
    pub semi_major_m: f64,
    /// Half-width across it (metres).
    pub semi_minor_m: f64,
    /// Explosion radius of one round (metres).
    pub splash_radius_m: f64,
}

/// One sample of the launcher-to-target cross-section.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrajectoryPoint {
    pub distance_m: f64,
    pub ground_z: f64,
    pub arc_z: f64,
}

/// First point where the arc runs into the ground.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainCollision {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub ground_z: f64,
    pub distance_m: f64,
}

/// Manual near-field obstacle (building, wall, or treeline) directly in front
/// of the shooter along the line of fire, since heightmaps only model terrain.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NearObstacle {
    /// Horizontal distance from shooter along the line of fire (m).
    pub distance_m: f64,
    /// Height of the obstacle above the shooter's bare ground (m).
    pub height_m: f64,
}

/// Clearance of a firing solution over a [`NearObstacle`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ObstacleCheck {
    /// Projectile height above the shooter's bare ground at `distance_m` (m).
    pub arc_height_m: f64,
    /// `arc_height_m - obstacle_height_m`; negative means the round strikes the obstacle.
    pub clearance_m: f64,
    /// True when the round clears the obstacle (`clearance_m >= 0.0`).
    pub clears: bool,
    pub distance_m: f64,
    pub obstacle_height_m: f64,
}

/// Check whether `solution` clears a near-field obstacle in front of the shooter.
///
/// `muzzle_above_ground_m` is the launch height above bare ground under the
/// shooter (standing/turret muzzle height + any building-floor offset).
pub fn check_near_obstacle(
    solution: &FiringSolution,
    muzzle_above_ground_m: f64,
    obstacle: NearObstacle,
) -> Option<ObstacleCheck> {
    if obstacle.distance_m <= 0.0
        || obstacle.height_m <= 0.0
        || obstacle.distance_m >= solution.distance
    {
        return None;
    }
    let arc_height_m = muzzle_above_ground_m
        + solution
            .trajectory
            .height_at(solution.elevation_radians, obstacle.distance_m);
    let clearance_m = arc_height_m - obstacle.height_m;
    Some(ObstacleCheck {
        arc_height_m,
        clearance_m,
        clears: clearance_m >= 0.0,
        distance_m: obstacle.distance_m,
        obstacle_height_m: obstacle.height_m,
    })
}

/// A complete firing solution.
#[derive(Debug, Clone, PartialEq)]
pub struct FiringSolution {
    pub distance: f64,
    pub azimuth_deg: f64,
    pub azimuth_mils: f64,
    pub height_delta: f64,
    /// Launch elevation above horizontal.
    pub elevation_radians: f64,
    pub elevation_mils: f64,
    pub elevation_degrees: f64,
    /// Elevation relative to the mount: launch elevation minus chassis pitch.
    pub sight_elevation_degrees: f64,
    pub sight_elevation_mils: f64,
    pub chassis_pitch_deg: f64,
    pub time_of_flight: f64,
    pub apex_height_m: f64,
    pub arc: ArcMode,
    pub trajectory: Trajectory,
    pub dispersion: DispersionEllipse,
    pub warnings: Vec<SolutionWarning>,
    /// Filled by [`solve_with_terrain`].
    pub collision: Option<TerrainCollision>,
    /// Filled by [`solve_with_terrain`].
    pub profile: Vec<TrajectoryPoint>,
}

/// What to do with a grenade launcher's range sight.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SightSetting {
    /// Level range whose sight setting gives the needed barrel angle.
    pub equivalent_range_m: f64,
    /// Nearest mark at or below that range.
    pub lower: Option<u32>,
    /// Nearest mark at or above it.
    pub upper: Option<u32>,
}

/// Horizontal distance (metres).
pub fn calculate_distance(x1: f64, y1: f64, x2: f64, y2: f64) -> f64 {
    (x2 - x1).hypot(y2 - y1)
}

/// Compass azimuth in degrees `[0, 360)`; 0° is north (-Y), 90° east (+X).
pub fn calculate_azimuth(x1: f64, y1: f64, x2: f64, y2: f64) -> f64 {
    let degrees = (x2 - x1).atan2(y1 - y2).to_degrees();
    if degrees < 0.0 {
        degrees + 360.0
    } else {
        degrees
    }
}

pub fn radians_to_mils(rad: f64) -> f64 {
    rad * (MILS_PER_CIRCLE / (2.0 * PI))
}

pub fn radians_to_degrees(rad: f64) -> f64 {
    rad * (DEGREES_PER_CIRCLE / (2.0 * PI))
}

pub fn degrees_to_mils(deg: f64) -> f64 {
    deg * (MILS_PER_CIRCLE / DEGREES_PER_CIRCLE)
}

pub fn mils_to_degrees(mils: f64) -> f64 {
    mils * (DEGREES_PER_CIRCLE / MILS_PER_CIRCLE)
}

/// Solve one shot on open ground (no terrain between the two points).
pub fn solve_firing_solution(
    weapon: &WeaponProfile,
    launcher: Vec3,
    target: Vec3,
    opts: SolveOptions,
) -> Result<FiringSolution, SolutionError> {
    let distance = calculate_distance(launcher.x, launcher.y, target.x, target.y);
    if distance < 1.0 {
        return Err(SolutionError::OutOfRangeMin {
            distance,
            min_distance: 1.0,
        });
    }
    let height_delta = target.z + opts.target_height_offset_m - launcher.z;
    let unreachable = SolutionError::OutOfRangeMax {
        distance,
        height_delta,
    };

    let trajectory = weapon.trajectory(opts.base_gravity);
    let Some(angle) = trajectory.angle_to(distance, height_delta, opts.arc) else {
        return Err(unreachable);
    };
    let degrees = radians_to_degrees(angle);
    let pitch = if weapon.follows_chassis() {
        opts.chassis_pitch_deg
    } else {
        0.0
    };
    let mount_degrees = degrees - pitch;
    if mount_degrees > weapon.max_elev_deg {
        return Err(SolutionError::AngleTooHigh {
            required_deg: mount_degrees,
            max_deg: weapon.max_elev_deg,
        });
    }
    if mount_degrees < weapon.min_elev_deg {
        return Err(SolutionError::AngleTooLow {
            required_deg: mount_degrees,
            min_deg: weapon.min_elev_deg,
        });
    }
    let time_of_flight = trajectory.time_to(angle, distance);
    if weapon.ttl_s > 0.0 && time_of_flight > weapon.ttl_s {
        return Err(unreachable);
    }

    let azimuth_deg = calculate_azimuth(launcher.x, launcher.y, target.x, target.y);
    let mut warnings = Vec::new();
    if height_delta.abs() > 200.0 {
        warnings.push(SolutionWarning::ExtremeElevation {
            height_delta_m: height_delta,
        });
    }

    Ok(FiringSolution {
        distance,
        azimuth_deg,
        azimuth_mils: degrees_to_mils(azimuth_deg),
        height_delta,
        elevation_radians: angle,
        elevation_mils: radians_to_mils(angle),
        elevation_degrees: degrees,
        sight_elevation_degrees: mount_degrees,
        sight_elevation_mils: degrees_to_mils(mount_degrees),
        chassis_pitch_deg: pitch,
        time_of_flight,
        apex_height_m: launcher.z + trajectory.apex_height(angle),
        arc: opts.arc,
        trajectory,
        dispersion: compute_dispersion(weapon, &trajectory, distance, height_delta, angle),
        warnings,
        collision: None,
        profile: Vec::new(),
    })
}

/// Nearest and farthest level-ground distances within the weapon's elevation
/// limits and projectile lifetime.
pub fn range_envelope(weapon: &WeaponProfile, base_gravity: f64) -> Option<(f64, f64)> {
    const STEPS: u32 = 600;
    let trajectory = weapon.trajectory(base_gravity);
    let low = weapon.min_elev_deg.max(0.1);
    let span = weapon.max_elev_deg.min(89.9) - low;
    (0..=STEPS)
        .filter_map(|step| {
            let angle = (low + span * f64::from(step) / f64::from(STEPS)).to_radians();
            let range = trajectory.range_to_height(angle, 0.0)?;
            let alive = weapon.ttl_s <= 0.0 || trajectory.time_to(angle, range) <= weapon.ttl_s;
            alive.then_some(range)
        })
        .fold(None, |envelope, range| {
            let (near, far) = envelope.unwrap_or((range, range));
            Some((near.min(range), far.max(range)))
        })
}

/// Impact spread from the weapon's deviation cone.
pub fn compute_dispersion(
    weapon: &WeaponProfile,
    trajectory: &Trajectory,
    distance: f64,
    height_delta: f64,
    angle: f64,
) -> DispersionEllipse {
    let deviation = weapon.dispersion_deg.max(0.0).to_radians();
    let across = distance * deviation.tan();
    let range = |elevation: f64| {
        trajectory.range_to_height(elevation.min(PI / 2.0 - 1e-6), height_delta)
    };
    // A target met on the way up (steeply uphill) has no meaningful falling range.
    let falls_on_target = range(angle).is_some_and(|r| (r - distance).abs() < 1.0);
    let along = match (range(angle + deviation), range(angle - deviation)) {
        (Some(one), Some(other)) if falls_on_target => 0.5 * (one - other).abs(),
        _ => across,
    };
    DispersionEllipse {
        semi_major_m: along.max(across),
        semi_minor_m: across,
        splash_radius_m: weapon.splash_m,
    }
}

/// Sample the cross-section under the arc and report the first ground strike.
pub fn check_terrain_clearance(
    heightmap: &Heightmap,
    launcher: Vec3,
    target: Vec3,
    solution: &FiringSolution,
) -> (Vec<TrajectoryPoint>, Option<TerrainCollision>) {
    let distance = solution.distance;
    let cell = heightmap.map_size / (heightmap.resolution - 1) as f64;
    let steps = ((distance / cell).ceil() as usize).clamp(32, 1024);
    let margin = TERRAIN_MARGIN_M.min(distance * 0.05);
    let mut collision = None;

    let profile = (0..=steps)
        .map(|step| {
            let fraction = step as f64 / steps as f64;
            let along = fraction * distance;
            let x = launcher.x + (target.x - launcher.x) * fraction;
            let y = launcher.y + (target.y - launcher.y) * fraction;
            let ground_z = heightmap.elevation_at(x, y);
            let arc_z = launcher.z
                + solution
                    .trajectory
                    .height_at(solution.elevation_radians, along);
            let between_ends = along > margin && along < distance - margin;
            if collision.is_none() && between_ends && arc_z < ground_z {
                collision = Some(TerrainCollision {
                    x,
                    y,
                    z: arc_z,
                    ground_z,
                    distance_m: along,
                });
            }
            TrajectoryPoint {
                distance_m: along,
                ground_z,
                arc_z,
            }
        })
        .collect();

    (profile, collision)
}

/// [`solve_firing_solution`] plus the cross-section and obstruction check.
/// A blocked shot is still returned, with [`FiringSolution::collision`] set.
pub fn solve_with_terrain(
    weapon: &WeaponProfile,
    heightmap: &Heightmap,
    launcher: Vec3,
    target: Vec3,
    opts: SolveOptions,
) -> Result<FiringSolution, SolutionError> {
    let mut solution = solve_firing_solution(weapon, launcher, target, opts)?;
    let (profile, collision) = check_terrain_clearance(heightmap, launcher, target, &solution);
    solution.profile = profile;
    solution.collision = collision;
    Ok(solution)
}

/// Which range-sight mark produces `solution`, for weapons that have marks.
///
/// Aiming the sight picture at the target already covers the slope of the line
/// of sight; the mark only has to supply the remaining holdover.
pub fn sight_setting(
    weapon: &WeaponProfile,
    base_gravity: f64,
    solution: &FiringSolution,
) -> Option<SightSetting> {
    if solution.arc != ArcMode::Low {
        return None;
    }
    let sight = Trajectory {
        velocity: weapon.sight_velocity?,
        ..weapon.trajectory(base_gravity)
    };
    let holdover = solution.elevation_radians - solution.height_delta.atan2(solution.distance);
    if !(holdover > 0.0 && holdover <= FRAC_PI_4) {
        return None;
    }
    let range = sight.range_to_height(holdover, 0.0)?;
    let marks = weapon.sight_marks.iter().copied();
    Some(SightSetting {
        equivalent_range_m: range,
        lower: marks.clone().filter(|&m| f64::from(m) <= range + 1.0).max(),
        upper: marks.filter(|&m| f64::from(m) >= range - 1.0).min(),
    })
}
