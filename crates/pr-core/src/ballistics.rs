//! Firing solutions: angle, azimuth, arc limits, terrain clearance, dispersion
//! and the range-sight setting. Flight maths lives in [`crate::trajectory`].

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{
    DodLayer, DsmCellSpan, DsmGrid, Heightmap, Trajectory, Vec2, Vec3, WeaponCategory,
    WeaponProfile, DEGREES_PER_CIRCLE, MILS_PER_CIRCLE, PR_GAME_GRAVITY,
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

/// Whether an obstruction along the arc or sightline is bare terrain or a DSM structure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollisionKind {
    Terrain,
    Building,
}

/// One sample of the launcher-to-target cross-section.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TrajectoryPoint {
    pub distance_m: f64,
    pub ground_z: f64,
    pub arc_z: f64,
    /// Maximum DSM structure height above `ground_z` within this profile bin (m AGL).
    pub building_agl: f64,
}

/// First point where the arc runs into terrain or a DSM structure.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TerrainCollision {
    pub x: f64,
    pub y: f64,
    pub z: f64,
    /// Bare terrain elevation beneath the strike (m ASL).
    pub ground_z: f64,
    /// Blocking surface top elevation (`ground_z` for terrain, `ground_z + building_agl` for buildings, m ASL).
    pub surface_z: f64,
    pub distance_m: f64,
    pub kind: CollisionKind,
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
    if !obstacle.distance_m.is_finite()
        || !obstacle.height_m.is_finite()
        || !solution.distance.is_finite()
        || obstacle.distance_m <= 0.0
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
    if !distance.is_finite()
        || !launcher.x.is_finite()
        || !launcher.y.is_finite()
        || !launcher.z.is_finite()
        || !target.x.is_finite()
        || !target.y.is_finite()
        || !target.z.is_finite()
        || !opts.target_height_offset_m.is_finite()
        || !opts.chassis_pitch_deg.is_finite()
        || !opts.base_gravity.is_finite()
        || opts.base_gravity <= 0.0
        || !weapon.velocity.is_finite()
        || weapon.velocity < 0.0
        || (weapon.velocity <= 0.0 && weapon.acceleration <= 0.0)
        || !weapon.gravity_modifier.is_finite()
        || (!weapon.is_guided() && weapon.gravity_modifier <= 0.0 && weapon.perp_accel <= 0.0)
        || !weapon.drag.is_finite()
        || weapon.drag < 0.0
        || !weapon.min_elev_deg.is_finite()
        || !weapon.max_elev_deg.is_finite()
    {
        return Err(SolutionError::InvalidCoordinate(
            "non-finite coordinates/options/weapon or non-positive gravity".into(),
        ));
    }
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
    if weapon.is_guided() {
        let slant = distance.hypot(height_delta);
        let angle = height_delta.atan2(distance);
        let degrees = radians_to_degrees(angle);
        if degrees > weapon.max_elev_deg {
            return Err(SolutionError::AngleTooHigh {
                required_deg: degrees,
                max_deg: weapon.max_elev_deg,
            });
        }
        if degrees < weapon.min_elev_deg {
            return Err(SolutionError::AngleTooLow {
                required_deg: degrees,
                min_deg: weapon.min_elev_deg,
            });
        }
        let Some(time_of_flight) = weapon.guided_time_to(slant) else {
            return Err(unreachable);
        };
        let azimuth_deg = calculate_azimuth(launcher.x, launcher.y, target.x, target.y);
        let mut warnings = Vec::new();
        if height_delta.abs() > 200.0 {
            warnings.push(SolutionWarning::ExtremeElevation {
                height_delta_m: height_delta,
            });
        }
        return Ok(FiringSolution {
            distance,
            azimuth_deg,
            azimuth_mils: degrees_to_mils(azimuth_deg),
            height_delta,
            elevation_radians: angle,
            elevation_mils: radians_to_mils(angle),
            elevation_degrees: degrees,
            sight_elevation_degrees: degrees,
            sight_elevation_mils: radians_to_mils(angle),
            chassis_pitch_deg: 0.0,
            time_of_flight,
            apex_height_m: launcher.z.max(target.z + opts.target_height_offset_m),
            arc: ArcMode::Low,
            trajectory: Trajectory {
                velocity: weapon.max_speed.max(weapon.velocity),
                gravity: 0.0,
                drag: 0.0,
                motor: None,
            },
            dispersion: DispersionEllipse {
                semi_major_m: 0.0,
                semi_minor_m: 0.0,
                splash_radius_m: weapon.splash_m,
            },
            warnings,
            collision: None,
            profile: Vec::new(),
        });
    }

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
    if !time_of_flight.is_finite() || (weapon.ttl_s > 0.0 && time_of_flight > weapon.ttl_s) {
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

/// Fast envelope + peak elevation scan for powered trajectories (`motor.is_some()`).
/// `range_to_height` already enforces `ttl_s`, avoiding redundant `time_to` ODE passes
/// and bisecting the sharp TTL cliff to `< 1 m` precision.
fn powered_range_peak(traj: &Trajectory, low: f64, high: f64) -> Option<(f64, f64, f64)> {
    const STEPS: usize = 64;
    const BISECT: usize = 12;
    let mut near = f64::INFINITY;
    let mut far = 0.0_f64;
    let mut best_deg = low;
    let mut last_valid: Option<f64> = None;
    let mut first_drop: Option<f64> = None;

    for step in 0..=STEPS {
        let deg = low + (high - low) * (step as f64) / (STEPS as f64);
        if let Some(r) = traj.range_to_height(deg.to_radians(), 0.0) {
            near = near.min(r);
            if r >= far {
                far = r;
                best_deg = deg;
            }
            last_valid = Some(deg);
        } else if last_valid.is_some() && first_drop.is_none() {
            first_drop = Some(deg);
            break;
        }
    }
    if let (Some(mut lo), Some(mut hi)) = (last_valid, first_drop) {
        for _ in 0..BISECT {
            let mid = 0.5 * (lo + hi);
            if let Some(r) = traj.range_to_height(mid.to_radians(), 0.0) {
                near = near.min(r);
                if r >= far {
                    far = r;
                    best_deg = mid;
                }
                lo = mid;
            } else {
                hi = mid;
            }
        }
    }
    (far > 0.0 && near.is_finite()).then_some((near, far, best_deg))
}

/// Nearest and farthest level-ground distances within the weapon's elevation
/// limits and projectile lifetime.
pub fn range_envelope(weapon: &WeaponProfile, base_gravity: f64) -> Option<(f64, f64)> {
    if weapon.is_guided() {
        let far = weapon.guided_max_range();
        return (far > 10.0).then_some((10.0, far));
    }
    let trajectory = weapon.trajectory(base_gravity);
    let low = weapon.min_elev_deg.max(0.05);
    let high = weapon.max_elev_deg.min(89.9);
    if high <= low {
        return None;
    }
    if trajectory.is_powered() {
        return powered_range_peak(&trajectory, low, high).map(|(near, far, _)| (near, far));
    }
    // Dense sub-scan at shallow angles (0.05°..10°) captures high-velocity TTL-capped
    // guns (ZPU-4, ZU-23-2, ZiS-3, PaK 40) to sub-metre precision alongside high arcs.
    let split = high.min(10.0);
    let mut envelope: Option<(f64, f64)> = None;
    let mut probe = |deg: f64| {
        let angle = deg.to_radians();
        if let Some(range) = trajectory.range_to_height(angle, 0.0) {
            let alive = weapon.ttl_s <= 0.0 || trajectory.time_to(angle, range) <= weapon.ttl_s;
            if alive {
                let (near, far) = envelope.unwrap_or((range, range));
                envelope = Some((near.min(range), far.max(range)));
            }
        }
    };
    const SHALLOW_STEPS: u32 = 250;
    const MAIN_STEPS: u32 = 400;
    if split > low {
        for step in 0..=SHALLOW_STEPS {
            probe(low + (split - low) * f64::from(step) / f64::from(SHALLOW_STEPS));
        }
    }
    if high > split {
        for step in 0..=MAIN_STEPS {
            probe(split + (high - split) * f64::from(step) / f64::from(MAIN_STEPS));
        }
    }
    envelope
}

/// Shortest signed angular difference from `from_deg` to `to_deg` in `[-180°, +180°]`
/// (positive = clockwise / right, negative = counter-clockwise / left).
pub fn shortest_angle_diff_deg(from_deg: f64, to_deg: f64) -> f64 {
    ((to_deg - from_deg + 540.0).rem_euclid(360.0)) - 180.0
}

/// Horizontal traverse arc check for a fixed-facing static emplacement.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TraverseCheck {
    /// True when the target azimuth lies within `[yaw_min_deg, yaw_max_deg]`.
    pub within_arc: bool,
    /// Signed target bearing relative to emplacement center facing (`[-180°, +180°]`).
    pub relative_deg: f64,
    /// Signed overshoot past the nearest traverse stop (`0.0` when inside arc;
    /// positive = past Right stop, negative = past Left stop).
    pub outside_deg: f64,
}

/// Check whether `target_azimuth_deg` falls within an emplacement's horizontal
/// swivel arc `[yaw_min_deg, yaw_max_deg]` around `emplacement_yaw_deg`.
pub fn check_traverse(
    emplacement_yaw_deg: f64,
    target_azimuth_deg: f64,
    yaw_min_deg: f64,
    yaw_max_deg: f64,
) -> TraverseCheck {
    let relative_deg = shortest_angle_diff_deg(emplacement_yaw_deg, target_azimuth_deg);
    if (yaw_max_deg - yaw_min_deg) >= 359.0 {
        return TraverseCheck {
            within_arc: true,
            relative_deg,
            outside_deg: 0.0,
        };
    }
    if relative_deg >= yaw_min_deg && relative_deg <= yaw_max_deg {
        return TraverseCheck {
            within_arc: true,
            relative_deg,
            outside_deg: 0.0,
        };
    }
    // Pick the nearest mechanical stop (handling wrap-around across ±180° cleanly).
    let past_right = (relative_deg - yaw_max_deg).rem_euclid(360.0);
    let past_left = (yaw_min_deg - relative_deg).rem_euclid(360.0);
    let outside_deg = if past_right <= past_left {
        past_right
    } else {
        -past_left
    };
    TraverseCheck {
        within_arc: false,
        relative_deg,
        outside_deg,
    }
}

/// Convenience predicate returning whether `target_azimuth_deg` is inside the gun's swivel limits.
pub fn is_within_traverse(
    emplacement_yaw_deg: f64,
    target_azimuth_deg: f64,
    yaw_min_deg: f64,
    yaw_max_deg: f64,
) -> bool {
    check_traverse(emplacement_yaw_deg, target_azimuth_deg, yaw_min_deg, yaw_max_deg).within_arc
}

/// Result of a straight line-of-sight raycast between launcher and target
/// (reverse-slope defilade vs. direct enemy exposure).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirectLosCheck {
    /// True when neither terrain nor DSM structures rise above the straight sightline.
    pub exposed: bool,
    /// Horizontal distance from launcher to the first crest blocking LOS (m).
    pub crest_distance_m: Option<f64>,
    /// Blocking surface elevation at that crest (m ASL).
    pub crest_z: Option<f64>,
    /// Whether the earliest LOS blocker is bare terrain or a DSM building (`None` when exposed).
    pub crest_kind: Option<CollisionKind>,
    /// Launcher sightline elevation (m ASL).
    pub launcher_eye_z: f64,
    /// Target sightline elevation (m ASL).
    pub target_eye_z: f64,
}

/// Raycast a straight sightline across `heightmap` from `launcher_xy`
/// (`+launcher_eye_above_ground_m`) to `target_xy` (`+target_eye_above_ground_m`).
pub fn check_direct_los(
    heightmap: &Heightmap,
    launcher_xy: Vec2,
    launcher_eye_above_ground_m: f64,
    target_xy: Vec2,
    target_eye_above_ground_m: f64,
) -> DirectLosCheck {
    check_direct_los_with_dsm(
        heightmap,
        None,
        launcher_xy,
        launcher_eye_above_ground_m,
        target_xy,
        target_eye_above_ground_m,
    )
}

/// Raycast a straight sightline across bare `heightmap` and optional `dsm` structures.
///
/// Bare terrain is never mutated; when both terrain and a DSM structure block the
/// sightline, the strictly earliest crest along the horizontal ray wins.
pub fn check_direct_los_with_dsm(
    heightmap: &Heightmap,
    dsm: Option<&DsmGrid>,
    launcher_xy: Vec2,
    launcher_eye_above_ground_m: f64,
    target_xy: Vec2,
    target_eye_above_ground_m: f64,
) -> DirectLosCheck {
    let launcher_eye_z =
        heightmap.elevation_at(launcher_xy.x, launcher_xy.y) + launcher_eye_above_ground_m;
    let target_eye_z =
        heightmap.elevation_at(target_xy.x, target_xy.y) + target_eye_above_ground_m;
    let distance = calculate_distance(launcher_xy.x, launcher_xy.y, target_xy.x, target_xy.y);
    if distance < 1.0 {
        return DirectLosCheck {
            exposed: true,
            crest_distance_m: None,
            crest_z: None,
            crest_kind: None,
            launcher_eye_z,
            target_eye_z,
        };
    }
    let cell = heightmap.map_size / (heightmap.resolution - 1) as f64;
    let steps = ((distance / cell).ceil() as usize).clamp(32, 1024);
    let margin = TERRAIN_MARGIN_M.min(distance * 0.05);
    let mut crest: Option<(f64, f64, CollisionKind)> = None;

    for step in 1..steps {
        let fraction = step as f64 / steps as f64;
        let along = fraction * distance;
        if along <= margin || along >= distance - margin {
            continue;
        }
        let x = launcher_xy.x + (target_xy.x - launcher_xy.x) * fraction;
        let y = launcher_xy.y + (target_xy.y - launcher_xy.y) * fraction;
        let ground_z = heightmap.elevation_at(x, y);
        let los_z = launcher_eye_z + (target_eye_z - launcher_eye_z) * fraction;
        if ground_z > los_z {
            crest = Some((along, ground_z, CollisionKind::Terrain));
            break;
        }
    }

    if let Some(dsm) = dsm {
        let mut dsm_crest: Option<(f64, f64)> = None;
        let los_delta = target_eye_z - launcher_eye_z;
        dsm.visit_segment_cells(launcher_xy, target_xy, |span| {
            if dsm_crest.is_some() {
                return;
            }
            if span.exit_dist_m <= margin || span.entry_dist_m >= distance - margin {
                return;
            }
            let a = span.entry_dist_m.max(margin);
            let b = span.exit_dist_m.min(distance - margin);
            if a > b {
                return;
            }
            let ground_z = heightmap.elevation_at(span.cell_center.x, span.cell_center.y);
            let surface_z = ground_z + span.agl_m;
            let los_a = launcher_eye_z + los_delta * (a / distance);
            if surface_z > los_a {
                dsm_crest = Some((a, surface_z));
                return;
            }
            let los_b = launcher_eye_z + los_delta * (b / distance);
            if surface_z > los_b {
                dsm_crest = Some((b, surface_z));
            }
        });

        if let Some((dsm_dist, dsm_z)) = dsm_crest {
            let dsm_earlier = crest.is_none_or(|(terr_dist, _, _)| dsm_dist < terr_dist);
            if dsm_earlier {
                crest = Some((dsm_dist, dsm_z, CollisionKind::Building));
            }
        }
    }

    let (crest_distance_m, crest_z, crest_kind) = match crest {
        Some((d, z, kind)) => (Some(d), Some(z), Some(kind)),
        None => (None, None, None),
    };

    DirectLosCheck {
        exposed: crest_distance_m.is_none(),
        crest_distance_m,
        crest_z,
        crest_kind,
        launcher_eye_z,
        target_eye_z,
    }
}

/// Closed-form O(1) reachability test for `(distance, height_delta)` respecting
/// allowed arcs, elevation mount limits, chassis pitch, linear drag, and TTL.
fn can_reach_offset(
    weapon: &WeaponProfile,
    trajectory: &Trajectory,
    distance: f64,
    height_delta: f64,
    chassis_pitch_deg: f64,
) -> bool {
    if distance < 1.0 {
        return false;
    }
    if weapon.is_guided() {
        let slant = distance.hypot(height_delta);
        if slant > weapon.guided_max_range() {
            return false;
        }
        let pitch_deg = height_delta.atan2(distance).to_degrees();
        return pitch_deg >= weapon.min_elev_deg && pitch_deg <= weapon.max_elev_deg;
    }
    if trajectory.is_powered() {
        return weapon.arcs.iter().any(|&arc| {
            trajectory
                .angle_to(distance, height_delta, arc)
                .is_some_and(|rad| {
                    let mount_deg = radians_to_degrees(rad) - chassis_pitch_deg;
                    mount_deg >= weapon.min_elev_deg
                        && mount_deg <= weapon.max_elev_deg
                        && (weapon.ttl_s <= 0.0 || trajectory.time_to(rad, distance) <= weapon.ttl_s)
                })
        });
    }
    let (v, g, k) = (trajectory.velocity, trajectory.gravity, trajectory.drag);
    let max_ttl_rad = if weapon.ttl_s > 0.0 {
        let max_horiz = if k <= 0.0 {
            v * weapon.ttl_s
        } else {
            v * (-(-k * weapon.ttl_s).exp_m1()) / k
        };
        let ratio = distance / max_horiz;
        if ratio >= 1.0 {
            return false;
        }
        ratio.acos()
    } else if k > 0.0 {
        let used = k * distance / v;
        if used >= 1.0 {
            return false;
        }
        (used * (1.0 + 1e-9)).min(1.0).acos()
    } else {
        FRAC_PI_2 - 1e-6
    };

    let peak_rad = if k <= 0.0 {
        (v * v / (g * distance)).atan()
    } else {
        let used = k * distance / v;
        if used >= 1.0 {
            return false;
        }
        let reach = g * distance / (v * v);
        (used / reach.hypot(1.0)).acos() - reach.atan()
    };

    if !weapon.min_elev_deg.is_finite()
        || !weapon.max_elev_deg.is_finite()
        || !chassis_pitch_deg.is_finite()
        || !distance.is_finite()
        || !height_delta.is_finite()
    {
        return false;
    }
    let min_rad = (weapon.min_elev_deg + chassis_pitch_deg)
        .clamp(-89.5, 89.5)
        .to_radians();
    let max_rad = (weapon.max_elev_deg + chassis_pitch_deg)
        .clamp(-89.5, 89.5)
        .to_radians();
    let lo_limit = min_rad.max(-max_ttl_rad);
    let hi_limit = max_rad.min(max_ttl_rad);
    if lo_limit > hi_limit {
        return false;
    }

    if weapon.arcs.contains(&ArcMode::Low) {
        let a = lo_limit;
        let b = hi_limit.min(peak_rad);
        if a <= b {
            let h_lo = trajectory.height_at(a, distance);
            let h_hi = trajectory.height_at(b, distance);
            if height_delta >= h_lo && height_delta <= h_hi {
                return true;
            }
        }
    }
    if weapon.arcs.contains(&ArcMode::High) {
        let a = lo_limit.max(peak_rad);
        let b = hi_limit;
        if a <= b {
            let h_hi = trajectory.height_at(a, distance);
            let h_lo = trajectory.height_at(b, distance);
            if height_delta >= h_lo && height_delta <= h_hi {
                return true;
            }
        }
    }
    false
}

/// Compute a terrain-adjusted outer maximum-range polygon around `launcher_xy`
/// by casting `rays` radial bearings across `heightmap` (e.g. `144` = 2.5° steps).
///
/// Accounts for launcher-to-terrain `ΔZ` (high-ground range extension / uphill
/// shrinkage), projectile `TTL` cutoffs, and vehicle chassis slope along each bearing.
pub fn terrain_range_envelope(
    weapon: &WeaponProfile,
    heightmap: &Heightmap,
    launcher_xy: Vec2,
    muzzle_above_ground_m: f64,
    base_gravity: f64,
    pitch_offset_deg: f64,
    rays: usize,
) -> Option<Vec<Vec2>> {
    const COARSE_STEPS: usize = 48;
    const REFINE_BISECTIONS: usize = 8;
    const HALF_WHEELBASE_M: f64 = 2.5;

    if !launcher_xy.x.is_finite()
        || !launcher_xy.y.is_finite()
        || !muzzle_above_ground_m.is_finite()
        || !pitch_offset_deg.is_finite()
    {
        return Some(Vec::new());
    }
    let rays = rays.max(12);
    let (_, flat_far) = range_envelope(weapon, base_gravity)?;
    let trajectory = weapon.trajectory(base_gravity);
    let launcher_z =
        heightmap.elevation_at(launcher_xy.x, launcher_xy.y) + muzzle_above_ground_m;

    // Upper bound on horizontal range if ground dropped all the way to z = 0.
    let mut r_cap = if weapon.is_guided() {
        flat_far
    } else if trajectory.is_powered() {
        let diag = heightmap.map_size * std::f64::consts::SQRT_2;
        (flat_far * 1.15).min(diag)
    } else {
        let drop_floor = -launcher_z.max(0.0);
        let slope_margin = if weapon.follows_chassis() { 20.0 } else { 0.0 };
        let scan_lo = (weapon.min_elev_deg - slope_margin).clamp(0.5, 88.0);
        let scan_hi = (weapon.max_elev_deg + slope_margin).clamp(scan_lo, 89.0);
        let mut cap = flat_far * 1.15;
        for step in 0..=24 {
            let angle = (scan_lo + (scan_hi - scan_lo) * f64::from(step) / 24.0).to_radians();
            if let Some(range) = trajectory.range_to_height(angle, drop_floor) {
                let alive =
                    weapon.ttl_s <= 0.0 || trajectory.time_to(angle, range) <= weapon.ttl_s;
                if alive {
                    cap = cap.max(range * 1.03);
                }
            }
        }
        if weapon.ttl_s > 0.0 {
            let max_horiz = if trajectory.drag <= 0.0 {
                trajectory.velocity * weapon.ttl_s
            } else {
                trajectory.velocity * (-(-trajectory.drag * weapon.ttl_s).exp_m1())
                    / trajectory.drag
            };
            cap = cap.min(max_horiz);
        }
        cap
    };
    r_cap = r_cap.max(10.0);
    let step_len = r_cap / COARSE_STEPS as f64;

    let mut points = Vec::with_capacity(rays);
    if trajectory.is_powered() {
        // Pre-sample powered trajectories once across the weapon's elevation band
        // so all 144 radial terrain rays resolve in < 1 ms without per-ray ODE loops.
        let lo_deg = weapon.min_elev_deg.clamp(-80.0, 85.0);
        let hi_deg = weapon.max_elev_deg.clamp(lo_deg, 85.0);
        const ANG_SAMPLES: usize = 64;
        const RAD_SAMPLES: usize = 48;
        let dists: Vec<f64> = (1..=RAD_SAMPLES)
            .map(|s| r_cap * s as f64 / RAD_SAMPLES as f64)
            .collect();
        let mut h_min = vec![f64::INFINITY; RAD_SAMPLES];
        let mut h_max = vec![f64::NEG_INFINITY; RAD_SAMPLES];
        for a in 0..=ANG_SAMPLES {
            let deg = lo_deg + (hi_deg - lo_deg) * a as f64 / ANG_SAMPLES as f64;
            let hs = trajectory.sample_heights_at(deg.to_radians(), &dists);
            for (i, h) in hs.into_iter().enumerate() {
                if h.is_finite() {
                    h_min[i] = h_min[i].min(h);
                    h_max[i] = h_max[i].max(h);
                }
            }
        }
        for i in 0..rays {
            let az_rad = TAU * (i as f64) / (rays as f64);
            let (dx, dy) = (az_rad.sin(), -az_rad.cos());
            let mut max_r = 0.0_f64;
            for (s, &r) in dists.iter().enumerate() {
                if !h_max[s].is_finite() {
                    continue;
                }
                let dz =
                    heightmap.elevation_at(launcher_xy.x + dx * r, launcher_xy.y + dy * r)
                        - launcher_z;
                if dz >= h_min[s] && dz <= h_max[s] {
                    max_r = r;
                }
            }
            points.push(Vec2::new(
                launcher_xy.x + dx * max_r,
                launcher_xy.y + dy * max_r,
            ));
        }
        return Some(points);
    }
    for i in 0..rays {
        let az_rad = TAU * (i as f64) / (rays as f64);
        let (dx, dy) = (az_rad.sin(), -az_rad.cos());
        let pitch_deg = if weapon.follows_chassis() {
            heightmap.slope_along_azimuth_deg(
                launcher_xy.x,
                launcher_xy.y,
                az_rad.to_degrees(),
                HALF_WHEELBASE_M,
            ) + pitch_offset_deg
        } else {
            0.0
        };
        let reachable = |r: f64| {
            let gx = launcher_xy.x + dx * r;
            let gy = launcher_xy.y + dy * r;
            let dz = heightmap.elevation_at(gx, gy) - launcher_z;
            can_reach_offset(weapon, &trajectory, r, dz, pitch_deg)
        };

        let mut last_ok = 0.0;
        for step in 1..=COARSE_STEPS {
            let r = step_len * step as f64;
            if reachable(r) {
                last_ok = r;
            }
        }
        let max_r = if last_ok <= 0.0 {
            0.0
        } else if last_ok >= r_cap {
            r_cap
        } else {
            let mut lo = last_ok;
            let mut hi = (last_ok + step_len).min(r_cap);
            for _ in 0..REFINE_BISECTIONS {
                let mid = 0.5 * (lo + hi);
                if reachable(mid) {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            lo
        };
        points.push(Vec2::new(
            launcher_xy.x + dx * max_r,
            launcher_xy.y + dy * max_r,
        ));
    }
    Some(points)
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
    check_terrain_and_dsm_clearance(heightmap, None, launcher, target, solution)
}

/// Sample the cross-section under the arc across bare `heightmap` and optional `dsm`
/// structures, reporting the strictly earliest ground or building strike.
///
/// Unclamped 2D DDA spans across `[0, distance]` max-pool `TrajectoryPoint::building_agl`
/// so rooftop pins and thin walls appear cleanly in the 2D profile; collision detection
/// separately clamps to `[margin, distance - margin]` and evaluates all occupied cell
/// entry/exit distances in one batched [`Trajectory::sample_heights_at`] call.
pub fn check_terrain_and_dsm_clearance(
    heightmap: &Heightmap,
    dsm: Option<&DsmGrid>,
    launcher: Vec3,
    target: Vec3,
    solution: &FiringSolution,
) -> (Vec<TrajectoryPoint>, Option<TerrainCollision>) {
    let distance = solution.distance;
    let cell = heightmap.map_size / (heightmap.resolution - 1) as f64;
    let steps = ((distance / cell).ceil() as usize).clamp(32, 1024);
    let margin = TERRAIN_MARGIN_M.min(distance * 0.05);
    let mut terrain_collision = None;
    let distances: Vec<f64> = (0..=steps)
        .map(|step| (step as f64 / steps as f64) * distance)
        .collect();
    let arc_heights = solution
        .trajectory
        .sample_heights_at(solution.elevation_radians, &distances);

    let mut profile: Vec<TrajectoryPoint> = (0..=steps)
        .map(|step| {
            let fraction = step as f64 / steps as f64;
            let along = distances[step];
            let x = launcher.x + (target.x - launcher.x) * fraction;
            let y = launcher.y + (target.y - launcher.y) * fraction;
            let ground_z = heightmap.elevation_at(x, y);
            let arc_z = launcher.z + arc_heights[step];
            let between_ends = along > margin && along < distance - margin;
            if terrain_collision.is_none() && between_ends && arc_z < ground_z {
                terrain_collision = Some(TerrainCollision {
                    x,
                    y,
                    z: arc_z,
                    ground_z,
                    surface_z: ground_z,
                    distance_m: along,
                    kind: CollisionKind::Terrain,
                });
            }
            TrajectoryPoint {
                distance_m: along,
                ground_z,
                arc_z,
                building_agl: 0.0,
            }
        })
        .collect();

    let mut dsm_collision = None;
    if let Some(dsm) = dsm {
        if distance <= 1e-6 {
            let agl = dsm.height_agl_at(launcher.x, launcher.y);
            for p in &mut profile {
                p.building_agl = agl;
            }
        } else {
            let bin_width = distance / steps as f64;
            let mut collision_spans: Vec<(DsmCellSpan, f64, f64)> = Vec::new();
            dsm.visit_segment_cells(
                Vec2::new(launcher.x, launcher.y),
                Vec2::new(target.x, target.y),
                |span| {
                    let first_bin = ((span.entry_dist_m / bin_width + 0.5).floor().max(0.0)
                        as usize)
                        .min(steps);
                    let last_bin = ((span.exit_dist_m / bin_width + 0.5).floor().max(0.0)
                        as usize)
                        .min(steps);
                    for p in &mut profile[first_bin..=last_bin] {
                        p.building_agl = p.building_agl.max(span.agl_m);
                    }

                    if span.exit_dist_m > margin && span.entry_dist_m < distance - margin {
                        let a = span.entry_dist_m.max(margin);
                        let b = span.exit_dist_m.min(distance - margin);
                        if a <= b {
                            collision_spans.push((span, a, b));
                        }
                    }
                },
            );

            if !collision_spans.is_empty() {
                let mut query_dists = Vec::with_capacity(collision_spans.len() * 2);
                let mut prev = 0.0_f64;
                for &(_, a, b) in &collision_spans {
                    let qa = a.max(prev);
                    let qb = b.max(qa);
                    query_dists.push(qa);
                    query_dists.push(qb);
                    prev = qb;
                }
                let query_heights = solution
                    .trajectory
                    .sample_heights_at(solution.elevation_radians, &query_dists);

                for (idx, &(span, a, b)) in collision_spans.iter().enumerate() {
                    let ground_z =
                        heightmap.elevation_at(span.cell_center.x, span.cell_center.y);
                    let surface_z = ground_z + span.agl_m;
                    let arc_a = launcher.z + query_heights[2 * idx];
                    let arc_b = launcher.z + query_heights[2 * idx + 1];

                    let hit = if arc_a < surface_z {
                        Some((a, arc_a))
                    } else if arc_b < surface_z {
                        Some((b, arc_b))
                    } else {
                        None
                    };

                    if let Some((hit_dist, hit_z)) = hit {
                        let frac = (hit_dist / distance).clamp(0.0, 1.0);
                        dsm_collision = Some(TerrainCollision {
                            x: launcher.x + (target.x - launcher.x) * frac,
                            y: launcher.y + (target.y - launcher.y) * frac,
                            z: hit_z,
                            ground_z,
                            surface_z,
                            distance_m: hit_dist,
                            kind: CollisionKind::Building,
                        });
                        break;
                    }
                }
            }
        }
    }

    let collision = match (terrain_collision, dsm_collision) {
        (Some(terr), Some(bldg)) => {
            if bldg.distance_m < terr.distance_m {
                Some(bldg)
            } else {
                Some(terr)
            }
        }
        (Some(terr), None) => Some(terr),
        (None, Some(bldg)) => Some(bldg),
        (None, None) => None,
    };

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
    solve_with_terrain_and_dsm(weapon, heightmap, None, launcher, target, opts)
}

/// [`solve_firing_solution`] plus bare terrain and optional DSM obstruction checks.
pub fn solve_with_terrain_and_dsm(
    weapon: &WeaponProfile,
    heightmap: &Heightmap,
    dsm: Option<&DsmGrid>,
    launcher: Vec3,
    target: Vec3,
    opts: SolveOptions,
) -> Result<FiringSolution, SolutionError> {
    let mut solution = solve_firing_solution(weapon, launcher, target, opts)?;
    let (profile, collision) =
        check_terrain_and_dsm_clearance(heightmap, dsm, launcher, target, &solution);
    solution.profile = profile;
    solution.collision = collision;
    Ok(solution)
}

/// Sight-picture geometry combining a weapon's discrete range zero with the
/// solved barrel elevation and target/ridge line-of-sight angles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ZeroAimSolution {
    /// Active discrete zeroing setting (m), or `None` for fixed-zero optics.
    pub zero_m: Option<u32>,
    /// Whether `zero_m` was auto-selected (`true`) or manually overridden (`false`).
    pub is_auto: bool,
    /// Step clicks relative to the weapon's default zero (e.g. `+4` for 300 -> 700 m).
    pub clicks_from_default: Option<i32>,
    /// Flat-ground barrel angle baked into `zero_m` (deg); `0.0` for fixed sights.
    pub zero_angle_deg: f64,
    /// Where to hold the sight center relative to the level `0°` horizon (deg, positive up).
    pub aim_above_horizon_deg: f64,
    /// Where to hold the sight center relative to the target's LOS angle (deg, positive up).
    pub aim_above_target_deg: f64,
    /// Target's true straight-line elevation angle `atan2(ΔZ, d)` (deg).
    pub target_los_deg: f64,
    /// Elevation angle of the blocking terrain crest if direct LOS is obstructed (deg).
    pub crest_angle_deg: Option<f64>,
}

/// Timed-elevation and vehicle-attitude cue for the UB-32 Rocket Technical.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PodTimedCue {
    /// Required elevation relative to the truck chassis (deg).
    pub mount_elev_deg: f64,
    /// Seconds to hold `W` (depress) after running `S` to the upper stop (`max_elev_deg`).
    pub hold_down_from_top_s: f64,
    /// Seconds to hold `S` (elevate) after running `W` to the lower stop (`min_elev_deg`).
    pub hold_up_from_bottom_s: f64,
    /// Truck nose-up pitch along firing azimuth (deg).
    pub pitch_deg: f64,
    /// Sideways terrain roll perpendicular to firing azimuth (deg, right-down positive).
    pub roll_deg: f64,
    /// True when `|roll_deg| >= 3.0°` (lateral pod lean skews salvo off azimuth).
    pub roll_warning: bool,
    /// Fraction of the rocket's `ttl_s` consumed (`time_of_flight / ttl_s`).
    pub ttl_fraction: f64,
}

/// Compute discrete zeroing recommendation (or honor `manual_zero_m`) and exact
/// angular hold-off relative to both the level `0°` horizon and target LOS.
pub fn solve_zero_aim(
    weapon: &WeaponProfile,
    base_gravity: f64,
    solution: &FiringSolution,
    los: DirectLosCheck,
    manual_zero_m: Option<u32>,
) -> ZeroAimSolution {
    let target_los_deg = solution.height_delta.atan2(solution.distance).to_degrees();
    let crest_angle_deg = if los.exposed {
        None
    } else {
        los.crest_distance_m
            .zip(los.crest_z)
            .filter(|&(d, _)| d > 0.5)
            .map(|(d, z)| (z - los.launcher_eye_z).atan2(d).to_degrees())
    };

    if weapon.is_guided() {
        return ZeroAimSolution {
            zero_m: None,
            is_auto: true,
            clicks_from_default: None,
            zero_angle_deg: 0.0,
            aim_above_horizon_deg: solution.elevation_degrees,
            aim_above_target_deg: 0.0,
            target_los_deg,
            crest_angle_deg,
        };
    }

    let steps = weapon.zero_steps();
    let sight_traj = Trajectory {
        velocity: weapon.sight_velocity.unwrap_or(weapon.velocity),
        ..weapon.trajectory(base_gravity)
    };
    let zero_angle_for = |range_m: u32| -> Option<f64> {
        sight_traj
            .angle_to(f64::from(range_m), 0.0, ArcMode::Low)
            .map(radians_to_degrees)
    };

    let (zero_m, is_auto, zero_angle_deg) = if steps.is_empty() {
        (None, true, 0.0)
    } else if let Some(forced) = manual_zero_m {
        let clamped = steps
            .iter()
            .copied()
            .min_by_key(|&z| z.abs_diff(forced))
            .unwrap_or(forced);
        (Some(clamped), false, zero_angle_for(clamped).unwrap_or(0.0))
    } else {
        // When LOS is clear, align zeroing so the gunner aims right on the target
        // (minimizing |aim_above_target| = |theta_req - theta_zero - theta_los|).
        // When LOS is blocked (indirect over hill/fog), align zeroing to the horizon
        // (minimizing |theta_req - theta_zero|).
        let desired_zero_angle = if los.exposed {
            solution.elevation_degrees - target_los_deg
        } else {
            solution.elevation_degrees
        };
        let best = steps
            .iter()
            .copied()
            .filter_map(|z| zero_angle_for(z).map(|ang| (z, ang)))
            .min_by(|a, b| {
                (a.1 - desired_zero_angle)
                    .abs()
                    .total_cmp(&(b.1 - desired_zero_angle).abs())
            });
        match best {
            Some((z, ang)) => (Some(z), true, ang),
            None => (None, true, 0.0),
        }
    };

    let clicks_from_default = match (zero_m, weapon.zero_default_m, weapon.zero_step_m) {
        (Some(z), Some(def), Some(step)) if step > 0 => {
            Some((z as i32 - def as i32) / step as i32)
        }
        _ => None,
    };

    let aim_above_horizon_deg = solution.elevation_degrees - zero_angle_deg;
    let aim_above_target_deg = aim_above_horizon_deg - target_los_deg;

    ZeroAimSolution {
        zero_m,
        is_auto,
        clicks_from_default,
        zero_angle_deg,
        aim_above_horizon_deg,
        aim_above_target_deg,
        target_los_deg,
        crest_angle_deg,
    }
}

/// Compute timed pod elevation (`Hold S -> Hold W X.XXs`), sideways roll warning,
/// and TTL airburst fraction for the UB-32 Rocket Technical.
pub fn solve_pod_timed(
    weapon: &WeaponProfile,
    heightmap: &Heightmap,
    launcher_xy: Vec2,
    solution: &FiringSolution,
) -> PodTimedCue {
    const HALF_TRACK_M: f64 = 2.0;
    let speed = weapon.pitch_deg_per_sec.unwrap_or(5.0).max(0.1);
    let mount_elev_deg = solution.sight_elevation_degrees;
    let hold_down_from_top_s = (weapon.max_elev_deg - mount_elev_deg).max(0.0) / speed;
    let hold_up_from_bottom_s = (mount_elev_deg - weapon.min_elev_deg).max(0.0) / speed;
    // Terrain slope perpendicular to firing azimuth (+90° right): positive means right wheels uphill.
    let right_az = (solution.azimuth_deg + 90.0) % 360.0;
    let roll_deg = -heightmap.slope_along_azimuth_deg(
        launcher_xy.x,
        launcher_xy.y,
        right_az,
        HALF_TRACK_M,
    );
    let ttl_fraction = if weapon.ttl_s > 0.0 {
        solution.time_of_flight / weapon.ttl_s
    } else {
        0.0
    };
    PodTimedCue {
        mount_elev_deg,
        hold_down_from_top_s,
        hold_up_from_bottom_s,
        pitch_deg: solution.chassis_pitch_deg,
        roll_deg,
        roll_warning: roll_deg.abs() >= 3.0,
        ttl_fraction,
    }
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

/// Feasibility classification of one solved parking spot on the Fire-From Ring.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParkStatus {
    /// Clear trajectory to target, outside all DODs, and within flat slope/roll limits.
    Clear,
    /// Clear trajectory and outside DODs, but ground pitch or side-roll exceeds flat tolerance.
    Sloped,
    /// Obstructed by intervening terrain ridge or inside a DOD zone.
    BlockedOrDod,
}

/// Parameters for reverse-solving a Fire-From Ring around a target.
#[derive(Debug, Clone, Copy)]
pub struct FireFromOptions<'a> {
    /// Gravity before the weapon's own modifier (m/s²).
    pub base_gravity: f64,
    /// Height of the muzzle above bare ground at the parking spot (m).
    pub muzzle_above_ground_m: f64,
    /// Extra height offset on the target (e.g. rooftop/building floors, m).
    pub target_offset_m: f64,
    /// Locked barrel/mount elevation angle (degrees).
    pub locked_elev_deg: f64,
    /// Add local terrain pitch along `P -> T1` to `locked_elev_deg` (hull-fixed launchers).
    pub include_terrain_slope: bool,
    /// Optional active layer for DOD zone classification.
    pub dod_layer: Option<&'a DodLayer>,
    /// Number of radial bearings around `T1` (clamped to `>= 12`, typically `144`).
    pub rays: usize,
}

/// One radial sample on the reverse-solved Fire-From Ring around a target.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FireFromSample {
    /// Outward bearing from target `T1` toward candidate parking spot `P` (degrees, 0°=N, 90°=E).
    pub bearing_deg: f64,
    /// Solved parking position `P`, or `None` if unreachable / off-map / TTL airburst.
    pub point: Option<Vec2>,
    /// Horizontal distance `|P - T1|` (m); zero if `point` is `None`.
    pub distance_m: f64,
    /// Local terrain pitch at `P` facing `T1` (degrees, nose-up positive).
    pub pitch_deg: f64,
    /// Local terrain sideways roll at `P` facing `T1` (degrees).
    pub roll_deg: f64,
    /// Tactical feasibility of parking at `P`.
    pub status: ParkStatus,
}

/// Complete reverse-solved Fire-From Ring around a target at a locked barrel angle.
#[derive(Debug, Clone, PartialEq)]
pub struct FireFromRing {
    pub target: Vec2,
    pub locked_elev_deg: f64,
    pub include_terrain_slope: bool,
    /// Level-ground range at `locked_elev_deg` (m) for reference.
    pub flat_range_m: f64,
    pub samples: Vec<FireFromSample>,
}

/// Driver adjustment cue comparing the shooter's position `YOU` against the
/// ideal Fire-From Ring distance along the current `T1 -> YOU` bearing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ParkingDelta {
    /// Current horizontal distance from `YOU` to `T1` (m).
    pub current_distance_m: f64,
    /// Ideal parking distance on the current `T1 -> YOU` bearing (m).
    pub ideal_distance_m: f64,
    /// Signed radial adjustment (`current - ideal`):
    /// positive = `YOU` is too far (`DRIVE FWD`), negative = too close (`REVERSE`),
    /// within `±10 m` = `ON RING`.
    pub drive_forward_m: f64,
    /// Tactical feasibility at the ideal parking spot on this bearing.
    pub ring_status: ParkStatus,
    /// Local ground pitch at `YOU` facing `T1` (degrees).
    pub pitch_deg: f64,
    /// Local ground sideways roll at `YOU` facing `T1` (degrees).
    pub roll_deg: f64,
}

/// Default locked max-range elevation (deg) for Fire-From Ring mode.
///
/// Uses the mechanical max-range stop (`max_elev_deg` when it yields max range
/// within TTL, e.g. `30.0°` UB-32, `19.4°` Fennek, `29.0°` RHIB, `45.0°` mortars)
/// and caps automatically below `ttl_s` airburst for high-elevation drag weapons
/// like the Stryker / AAVP-7A1 Mk 19.
pub fn default_locked_elev_deg(weapon: &WeaponProfile, base_gravity: f64) -> f64 {
    if weapon.category == WeaponCategory::Mortar {
        return weapon.min_elev_deg.max(45.0).min(weapon.max_elev_deg);
    }
    if weapon.is_guided() {
        return 0.0;
    }
    let traj = weapon.trajectory(base_gravity);
    let low = weapon.min_elev_deg.max(0.05);
    let high = weapon.max_elev_deg.min(45.0);
    if high <= low {
        return weapon.max_elev_deg.clamp(0.5, 45.0);
    }
    if traj.is_powered() {
        return powered_range_peak(&traj, low, high)
            .map(|(_, _, deg)| deg)
            .unwrap_or(high);
    }
    let mut best_deg = high;
    let mut best_range = 0.0_f64;
    let mut probe = |deg: f64| {
        let rad = deg.to_radians();
        if let Some(range) = traj.range_to_height(rad, 0.0) {
            let alive = weapon.ttl_s <= 0.0 || traj.time_to(rad, range) <= weapon.ttl_s;
            if alive && range >= best_range {
                best_range = range;
                best_deg = deg;
            }
        }
    };
    let split = high.min(10.0);
    for step in 0..=200 {
        probe(low + (split - low) * f64::from(step) / 200.0);
    }
    if high > split {
        for step in 0..=200 {
            probe(split + (high - split) * f64::from(step) / 200.0);
        }
    }
    best_deg
}

/// Flat-ground launch elevation (deg) baked into a weapon's discrete `RANGE` zero (m).
pub fn zero_locked_elev_deg(
    weapon: &WeaponProfile,
    base_gravity: f64,
    zero_m: u32,
) -> Option<f64> {
    if weapon.is_guided() || zero_m == 0 {
        return None;
    }
    let sight_traj = Trajectory {
        velocity: weapon.sight_velocity.unwrap_or(weapon.velocity),
        ..weapon.trajectory(base_gravity)
    };
    let deg = sight_traj
        .angle_to(f64::from(zero_m), 0.0, ArcMode::Low)
        .map(radians_to_degrees)?;
    (deg >= weapon.min_elev_deg && deg <= weapon.max_elev_deg).then_some(deg)
}

fn ttl_horizontal_limit(traj: &Trajectory, angle_rad: f64, ttl_s: f64) -> f64 {
    if traj.is_powered() {
        return traj.powered_end_x(angle_rad);
    }
    let vx = traj.velocity * angle_rad.cos();
    if vx <= 0.0 {
        return 0.0;
    }
    if ttl_s <= 0.0 {
        return if traj.drag <= 0.0 {
            f64::INFINITY
        } else {
            vx / traj.drag
        };
    }
    if traj.drag <= 0.0 {
        vx * ttl_s
    } else {
        vx * (-(-traj.drag * ttl_s).exp_m1()) / traj.drag
    }
}

fn has_terrain_obstruction(
    heightmap: &Heightmap,
    traj: &Trajectory,
    from: Vec3,
    to: Vec3,
    angle_rad: f64,
    distance: f64,
) -> bool {
    let cell = heightmap.map_size / (heightmap.resolution - 1) as f64;
    let steps = ((distance / cell).ceil() as usize).clamp(24, 1024);
    let margin = TERRAIN_MARGIN_M.min(distance * 0.05);
    let distances: Vec<f64> = (1..steps)
        .map(|step| (step as f64 / steps as f64) * distance)
        .collect();
    let heights = traj.sample_heights_at(angle_rad, &distances);
    for (idx, &along) in distances.iter().enumerate() {
        if along <= margin || along >= distance - margin {
            continue;
        }
        let fraction = (idx + 1) as f64 / steps as f64;
        let x = from.x + (to.x - from.x) * fraction;
        let y = from.y + (to.y - from.y) * fraction;
        let ground_z = heightmap.elevation_at(x, y);
        let arc_z = from.z + heights[idx];
        if arc_z < ground_z {
            return true;
        }
    }
    false
}

fn solve_fire_from_ray(
    heightmap: &Heightmap,
    target: Vec3,
    weapon: &WeaponProfile,
    traj: &Trajectory,
    opts: &FireFromOptions<'_>,
    bearing_deg: f64,
    r_cap: f64,
) -> FireFromSample {
    const COARSE_STEP_M: f64 = 15.0;
    const BISECT_ITERS: usize = 10;
    const HALF_WHEELBASE_M: f64 = 2.5;
    const HALF_TRACK_M: f64 = 2.0;

    let bearing_rad = bearing_deg.to_radians();
    let (dx, dy) = (bearing_rad.sin(), -bearing_rad.cos());
    let fire_az = (bearing_deg + 180.0) % 360.0;
    let right_az = (fire_az + 90.0) % 360.0;
    let map_size = heightmap.map_size;

    let eff_angle_rad = |px: f64, py: f64| -> (f64, f64) {
        let pitch = heightmap.slope_along_azimuth_deg(px, py, fire_az, HALF_WHEELBASE_M);
        let eff_deg =
            opts.locked_elev_deg + if opts.include_terrain_slope { pitch } else { 0.0 };
        (eff_deg.clamp(-80.0, 89.0).to_radians(), pitch)
    };

    let steps = ((r_cap / COARSE_STEP_M).ceil() as usize).max(2);
    // Pre-sample fixed-angle powered curves once per ray so coarse scanning does not
    // re-integrate the 30 Hz ODE at every 15 m step.
    let fixed_powered_heights: Option<(f64, Vec<f64>)> =
        (traj.is_powered() && !opts.include_terrain_slope).then(|| {
            let locked_rad = opts.locked_elev_deg.clamp(-80.0, 89.0).to_radians();
            let rs: Vec<f64> = (1..=steps)
                .map(|step| (COARSE_STEP_M * step as f64).min(r_cap))
                .collect();
            (locked_rad, traj.sample_heights_at(locked_rad, &rs))
        });

    let eval = |r: f64| -> Option<(f64, f64, f64)> {
        if !target.x.is_finite() || !target.y.is_finite() {
            return None;
        }
        let px = target.x + dx * r;
        let py = target.y + dy * r;
        if !px.is_finite() || !py.is_finite() || px < 0.0 || px > map_size || py < 0.0 || py > map_size {
            return None;
        }
        let (theta_rad, pitch) = eff_angle_rad(px, py);
        if !traj.is_powered() {
            let r_lim = ttl_horizontal_limit(traj, theta_rad, weapon.ttl_s);
            if r >= r_lim {
                return None;
            }
        }
        let h = traj.height_at(theta_rad, r);
        if !h.is_finite() {
            return None;
        }
        let z_muzzle = heightmap.elevation_at(px, py) + opts.muzzle_above_ground_m;
        Some((z_muzzle + h - target.z, theta_rad, pitch))
    };

    let mut prev: Option<(f64, f64, f64)> = None; // (r, residual, theta_rad)
    let mut best_r: Option<f64> = None;

    for step in 1..=steps {
        let r = (COARSE_STEP_M * step as f64).min(r_cap);
        let curr = if let Some((locked_rad, ref hs)) = fixed_powered_heights {
            let h = hs[step - 1];
            let px = target.x + dx * r;
            let py = target.y + dy * r;
            if h.is_finite()
                && px.is_finite()
                && py.is_finite()
                && (0.0..=map_size).contains(&px)
                && (0.0..=map_size).contains(&py)
            {
                let z_muzzle = heightmap.elevation_at(px, py) + opts.muzzle_above_ground_m;
                Some((z_muzzle + h - target.z, locked_rad, 0.0))
            } else {
                None
            }
        } else {
            eval(r)
        };
        match (prev, curr) {
            (Some((r0, res0, _)), Some((res1, _, _))) if res0 >= 0.0 && res1 <= 0.0 => {
                let (mut lo, mut hi) = (r0, r);
                for _ in 0..BISECT_ITERS {
                    let mid = 0.5 * (lo + hi);
                    match eval(mid) {
                        Some((res, _, _)) if res >= 0.0 => lo = mid,
                        _ => hi = mid,
                    }
                }
                let hit_r = 0.5 * (lo + hi);
                if let Some((res, _, _)) = eval(hit_r) {
                    if res.abs() <= 4.0 {
                        best_r = Some(hit_r);
                    }
                }
            }
            (Some((r0, res0, prev_theta)), None) if res0 >= 0.0 => {
                // Check whether the shell crossed `z_target` just inside the TTL cutoff
                // between `r0` and `r`, without fabricating a hit past TTL.
                let r_ttl = (ttl_horizontal_limit(traj, prev_theta, weapon.ttl_s) - 0.05).min(r);
                if r_ttl > r0 {
                    if let Some((res_ttl, _, _)) = eval(r_ttl) {
                        if res_ttl <= 0.0 {
                            let (mut lo, mut hi) = (r0, r_ttl);
                            for _ in 0..BISECT_ITERS {
                                let mid = 0.5 * (lo + hi);
                                match eval(mid) {
                                    Some((res, _, _)) if res >= 0.0 => lo = mid,
                                    _ => hi = mid,
                                }
                            }
                            let hit_r = 0.5 * (lo + hi);
                            if let Some((res, _, _)) = eval(hit_r) {
                                if res.abs() <= 4.0 {
                                    best_r = Some(hit_r);
                                }
                            }
                        }
                    }
                }
            }
            _ => {}
        }
        prev = curr.map(|(res, theta, _)| (r, res, theta));
    }

    let Some(distance_m) = best_r else {
        return FireFromSample {
            bearing_deg,
            point: None,
            distance_m: 0.0,
            pitch_deg: 0.0,
            roll_deg: 0.0,
            status: ParkStatus::BlockedOrDod,
        };
    };

    let px = target.x + dx * distance_m;
    let py = target.y + dy * distance_m;
    let point = Vec2::new(px, py);
    let (theta_rad, pitch_deg) = eff_angle_rad(px, py);
    let roll_deg = -heightmap.slope_along_azimuth_deg(px, py, right_az, HALF_TRACK_M);

    let in_dod = opts
        .dod_layer
        .is_some_and(|layer| layer.contains(point, map_size).is_some());
    let from_z = heightmap.elevation_at(px, py) + opts.muzzle_above_ground_m;
    let blocked = in_dod
        || has_terrain_obstruction(
            heightmap,
            traj,
            Vec3::new(px, py, from_z),
            target,
            theta_rad,
            distance_m,
        );

    let (pitch_limit, roll_limit) = if weapon.follows_chassis() {
        (4.0, 3.0)
    } else {
        (12.0, 12.0)
    };
    let status = if blocked {
        ParkStatus::BlockedOrDod
    } else if pitch_deg.abs() >= pitch_limit || roll_deg.abs() >= roll_limit {
        ParkStatus::Sloped
    } else {
        ParkStatus::Clear
    };

    FireFromSample {
        bearing_deg,
        point: Some(point),
        distance_m,
        pitch_deg,
        roll_deg,
        status,
    }
}

fn fire_from_scan_cap(
    heightmap: &Heightmap,
    z_target: f64,
    weapon: &WeaponProfile,
    traj: &Trajectory,
    opts: &FireFromOptions<'_>,
) -> (f64, f64) {
    if !opts.locked_elev_deg.is_finite() {
        let diag = heightmap.map_size * std::f64::consts::SQRT_2;
        return (0.0, 30.0_f64.min(diag));
    }
    let flat_range_m = if opts.locked_elev_deg > 0.0 {
        let locked_rad = opts.locked_elev_deg.clamp(0.01, 89.0).to_radians();
        let flat_raw = traj.range_to_height(locked_rad, 0.0).unwrap_or(0.0);
        let flat_ttl = ttl_horizontal_limit(traj, locked_rad, weapon.ttl_s);
        if flat_raw <= flat_ttl { flat_raw } else { 0.0 }
    } else {
        0.0
    };

    let drop_floor = z_target - (heightmap.height_scale + opts.muzzle_above_ground_m);
    let slope_margin = if opts.include_terrain_slope { 18.0 } else { 0.0 };
    let lo_deg = (opts.locked_elev_deg - slope_margin).clamp(-80.0, 88.5);
    let hi_deg = (opts.locked_elev_deg + slope_margin).clamp(lo_deg, 88.5);

    let mut r_cap = flat_range_m * 1.25;
    for step in 0..=8 {
        let deg = lo_deg + (hi_deg - lo_deg) * f64::from(step) / 8.0;
        let rad = deg.to_radians();
        let r_ttl = ttl_horizontal_limit(traj, rad, weapon.ttl_s);
        if let Some(r) = traj.range_to_height(rad, drop_floor) {
            r_cap = r_cap.max(r.min(r_ttl) * 1.04);
        } else if r_ttl.is_finite() {
            r_cap = r_cap.max(r_ttl);
        }
    }
    let diag = heightmap.map_size * std::f64::consts::SQRT_2;
    (flat_range_m, r_cap.clamp(30.0_f64.min(diag), diag))
}

/// Reverse-solve a terrain-aware **Fire-From Ring** around `target_xy` for a
/// fixed barrel/mount elevation (`opts.locked_elev_deg`).
///
/// Sweeps `opts.rays` radial bearings (typically `144` = 2.5° steps) outward
/// from `target_xy`, bisecting each descending shell-height crossing to `< 1 m`
/// accuracy, capping at `weapon.ttl_s`, and classifying each parking spot as
/// [`ParkStatus::Clear`], [`ParkStatus::Sloped`], or [`ParkStatus::BlockedOrDod`].
pub fn compute_fire_from_ring(
    heightmap: &Heightmap,
    target_xy: Vec2,
    weapon: &WeaponProfile,
    opts: FireFromOptions<'_>,
) -> Option<FireFromRing> {
    if weapon.is_guided() {
        return None;
    }
    let traj = weapon.trajectory(opts.base_gravity);
    let z_target = heightmap.elevation_at(target_xy.x, target_xy.y) + opts.target_offset_m;
    let target = Vec3::new(target_xy.x, target_xy.y, z_target);
    let (flat_range_m, r_cap) = fire_from_scan_cap(heightmap, z_target, weapon, &traj, &opts);
    let rays = opts.rays.max(12);
    let mut samples = Vec::with_capacity(rays);
    for i in 0..rays {
        let bearing_deg = 360.0 * (i as f64) / (rays as f64);
        samples.push(solve_fire_from_ray(
            heightmap,
            target,
            weapon,
            &traj,
            &opts,
            bearing_deg,
            r_cap,
        ));
    }
    Some(FireFromRing {
        target: target_xy,
        locked_elev_deg: opts.locked_elev_deg,
        include_terrain_slope: opts.include_terrain_slope,
        flat_range_m,
        samples,
    })
}

/// Compute the live driver forward/reverse adjustment along the current
/// `T1 -> YOU` bearing to park directly on the Fire-From Ring.
pub fn parking_delta_for_shooter(
    heightmap: &Heightmap,
    shooter_xy: Vec2,
    target_xy: Vec2,
    weapon: &WeaponProfile,
    opts: FireFromOptions<'_>,
) -> Option<ParkingDelta> {
    const HALF_WHEELBASE_M: f64 = 2.5;
    const HALF_TRACK_M: f64 = 2.0;

    if weapon.is_guided() {
        return None;
    }
    if !shooter_xy.x.is_finite() || !shooter_xy.y.is_finite() {
        return None;
    }
    let current_distance_m = calculate_distance(target_xy.x, target_xy.y, shooter_xy.x, shooter_xy.y);
    if !current_distance_m.is_finite() || current_distance_m < 1.0 {
        return None;
    }
    let traj = weapon.trajectory(opts.base_gravity);
    let z_target = heightmap.elevation_at(target_xy.x, target_xy.y) + opts.target_offset_m;
    let target = Vec3::new(target_xy.x, target_xy.y, z_target);
    let (_, r_cap) = fire_from_scan_cap(heightmap, z_target, weapon, &traj, &opts);
    let bearing_deg = calculate_azimuth(target_xy.x, target_xy.y, shooter_xy.x, shooter_xy.y);
    let sample = solve_fire_from_ray(
        heightmap,
        target,
        weapon,
        &traj,
        &opts,
        bearing_deg,
        r_cap,
    );
    sample.point?;

    let fire_az = (bearing_deg + 180.0) % 360.0;
    let right_az = (fire_az + 90.0) % 360.0;
    let pitch_deg = heightmap.slope_along_azimuth_deg(
        shooter_xy.x,
        shooter_xy.y,
        fire_az,
        HALF_WHEELBASE_M,
    );
    let roll_deg = -heightmap.slope_along_azimuth_deg(
        shooter_xy.x,
        shooter_xy.y,
        right_az,
        HALF_TRACK_M,
    );

    Some(ParkingDelta {
        current_distance_m,
        ideal_distance_m: sample.distance_m,
        drive_forward_m: current_distance_m - sample.distance_m,
        ring_status: sample.status,
        pitch_deg,
        roll_deg,
    })
}
