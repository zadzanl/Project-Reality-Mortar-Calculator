//! Firing solutions: angle, azimuth, arc limits, terrain clearance, dispersion
//! and the range-sight setting. Flight maths lives in [`crate::trajectory`].

use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::{
    Heightmap, Trajectory, Vec2, Vec3, WeaponProfile, DEGREES_PER_CIRCLE, MILS_PER_CIRCLE,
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
    if weapon.is_guided() {
        let far = weapon.guided_max_range();
        return (far > 10.0).then_some((10.0, far));
    }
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

/// Result of a straight line-of-sight raycast between launcher and target
/// (reverse-slope defilade vs. direct enemy exposure).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DirectLosCheck {
    /// True when no terrain rises above the straight sightline between launcher and target.
    pub exposed: bool,
    /// Horizontal distance from launcher to the first terrain crest blocking LOS (m).
    pub crest_distance_m: Option<f64>,
    /// Terrain elevation at that blocking crest (m ASL).
    pub crest_z: Option<f64>,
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
            launcher_eye_z,
            target_eye_z,
        };
    }
    let cell = heightmap.map_size / (heightmap.resolution - 1) as f64;
    let steps = ((distance / cell).ceil() as usize).clamp(32, 1024);
    let margin = TERRAIN_MARGIN_M.min(distance * 0.05);
    let mut crest_distance_m = None;
    let mut crest_z = None;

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
            crest_distance_m = Some(along);
            crest_z = Some(ground_z);
            break;
        }
    }

    DirectLosCheck {
        exposed: crest_distance_m.is_none(),
        crest_distance_m,
        crest_z,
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

    let rays = rays.max(12);
    let (_, flat_far) = range_envelope(weapon, base_gravity)?;
    let trajectory = weapon.trajectory(base_gravity);
    let launcher_z =
        heightmap.elevation_at(launcher_xy.x, launcher_xy.y) + muzzle_above_ground_m;

    // Upper bound on horizontal range if ground dropped all the way to z = 0.
    let mut r_cap = if weapon.is_guided() {
        flat_far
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
