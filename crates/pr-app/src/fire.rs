//! Turning a weapon, a map and two points into something a player can dial in.

use pr_core::{
    calculate_azimuth, check_direct_los_with_dsm, check_near_obstacle, sight_setting,
    solve_pod_timed, solve_with_terrain_and_dsm, ArcMode, CollisionKind, DirectLosCheck, DsmGrid,
    FiringSolution, Heightmap, NearObstacle, ObstacleCheck, PodTimedCue, SightMode, SightSetting,
    SolutionError, SolveOptions, Vec2, Vec3, WeaponCategory, WeaponProfile, PROJECT_GRAVITY,
    PR_GAME_GRAVITY,
};
use serde::{Deserialize, Serialize};

use crate::mission::Target;

/// Half the length over which a vehicle's tilt is read from the ground.
const HALF_WHEELBASE_M: f64 = 2.5;

/// Default height of the muzzle above the ground under the shooter (m).
///
/// Mortars keep ground-to-ground height to match PR's range table and the
/// legacy calculator; static emplacements honor their `.tweak`-extracted
/// mount height; low-angle infantry and vehicle weapons need real muzzle
/// height so gentle terrain swells near the shooter do not falsely trip the
/// terrain-obstruction check.
pub fn muzzle_height_m(weapon: &WeaponProfile) -> f64 {
    if let Some(h) = weapon.muzzle_height_m {
        return h;
    }
    match weapon.category {
        WeaponCategory::Mortar => 0.0,
        WeaponCategory::Grenadier => 1.5,
        WeaponCategory::Vehicle => 2.2,
        WeaponCategory::Rocket => 2.0,
        WeaponCategory::Atgm => 1.8,
        WeaponCategory::Emplacement => 1.2,
    }
}

/// Which gravity the mortar is solved with. Other weapons always use the game's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum MortarGravity {
    /// 14.86 m/s², as the original web calculator (legacy parity option).
    Project,
    /// 14.73 m/s², matching the game's M252 table and live `.PRdemo` mortar arcs.
    #[default]
    Game,
}

pub struct Setup<'a> {
    pub weapon: &'a WeaponProfile,
    pub arc: ArcMode,
    pub mortar_gravity: MortarGravity,
    /// Added to the vehicle pitch read from the terrain (degrees).
    pub pitch_offset_deg: f64,
    /// Optional manual building/wall/treeline in front of the shooter.
    pub near_obstacle: Option<NearObstacle>,
}

/// Minimum shooter eye/mount height for direct enemy line-of-sight checks (m).
const LAUNCHER_LOS_MIN_M: f64 = 1.8;
/// Target eye/turret height for direct enemy line-of-sight checks (m).
const TARGET_LOS_HEIGHT_M: f64 = 2.0;

pub struct Shot {
    pub solution: Result<FiringSolution, SolutionError>,
    pub sight: Option<SightSetting>,
    /// Clearance against the optional manual near-field obstacle.
    pub obstacle: Option<ObstacleCheck>,
    /// Direct sightline check between shooter and target (reverse-slope defilade).
    pub los: DirectLosCheck,
    /// Timed-aim and roll cue for UB-32 Rocket Technical (`SightMode::PodTimed`).
    pub pod: Option<PodTimedCue>,
    /// Ground height at the target (m).
    pub ground_m: f64,
    /// Nose-up tilt of a vehicle mount (degrees); zero for hand-held and
    /// deployed weapons.
    pub tilt_deg: f64,
}

/// Why a vehicle mount cannot reach, when the ground under it is the cause.
pub fn tilt_hint(shot: &Shot) -> Option<String> {
    let at_a_limit = matches!(
        shot.solution,
        Err(SolutionError::AngleTooLow { .. } | SolutionError::AngleTooHigh { .. })
    );
    (at_a_limit && shot.tilt_deg.abs() >= 1.0).then(|| {
        format!(
            "The ground here tilts your vehicle {:+.0}° toward the target. \
             Try flatter ground.",
            shot.tilt_deg
        )
    })
}

/// The preferred arc if the weapon has it, else the weapon's usual one.
pub fn arc_for(weapon: &WeaponProfile, preferred: Option<ArcMode>) -> ArcMode {
    preferred
        .filter(|arc| weapon.arcs.contains(arc))
        .unwrap_or_else(|| weapon.default_arc())
}

impl Setup<'_> {
    pub fn base_gravity(&self) -> f64 {
        match (self.weapon.category, self.mortar_gravity) {
            (WeaponCategory::Mortar, MortarGravity::Project) => PROJECT_GRAVITY,
            _ => PR_GAME_GRAVITY,
        }
    }

    pub fn solve(
        &self,
        ground: &Heightmap,
        launcher: Vec2,
        launcher_offset_m: f64,
        target: &Target,
    ) -> Shot {
        self.solve_with_dsm(ground, None, launcher, launcher_offset_m, target)
    }

    /// Solve firing solution and direct LOS against bare `ground` plus optional building `dsm`.
    ///
    /// Bare terrain `ground` remains sole source of truth for `stands_at`, `ground_m`,
    /// and vehicle `tilt_deg` so roof heights never corrupt chassis pitch or double-count offsets.
    pub fn solve_with_dsm(
        &self,
        ground: &Heightmap,
        dsm: Option<&DsmGrid>,
        launcher: Vec2,
        launcher_offset_m: f64,
        target: &Target,
    ) -> Shot {
        let muzzle_above_ground = muzzle_height_m(self.weapon) + launcher_offset_m;
        let stands_at = ground.elevation_at(launcher.x, launcher.y) + muzzle_above_ground;
        let ground_m = ground.elevation_at(target.at.x, target.at.y);
        let from = Vec3::new(launcher.x, launcher.y, stands_at);
        let to = Vec3::new(target.at.x, target.at.y, ground_m);
        let tilt_deg = self.pitch(ground, from, to);
        let target_offset = target.offset_m
            + if self.weapon.is_guided() {
                TARGET_LOS_HEIGHT_M
            } else {
                0.0
            };
        let options = SolveOptions {
            arc: self.arc,
            base_gravity: self.base_gravity(),
            target_height_offset_m: target_offset,
            chassis_pitch_deg: tilt_deg,
        };
        let solution = solve_with_terrain_and_dsm(self.weapon, ground, dsm, from, to, options);
        let sight = solution
            .as_ref()
            .ok()
            .and_then(|s| sight_setting(self.weapon, self.base_gravity(), s));
        let obstacle = solution
            .as_ref()
            .ok()
            .zip(self.near_obstacle)
            .and_then(|(sol, obs)| check_near_obstacle(sol, muzzle_above_ground, obs));
        let launcher_eye =
            muzzle_height_m(self.weapon).max(LAUNCHER_LOS_MIN_M) + launcher_offset_m;
        let target_eye = TARGET_LOS_HEIGHT_M + target.offset_m;
        let los = check_direct_los_with_dsm(ground, dsm, launcher, launcher_eye, target.at, target_eye);
        let pod = (self.weapon.sight_mode == SightMode::PodTimed)
            .then(|| {
                solution
                    .as_ref()
                    .ok()
                    .map(|sol| solve_pod_timed(self.weapon, ground, launcher, sol))
            })
            .flatten();
        Shot {
            solution,
            sight,
            obstacle,
            los,
            pod,
            ground_m,
            tilt_deg,
        }
    }

    /// Nose-up tilt of a vehicle mount along the line of fire.
    fn pitch(&self, ground: &Heightmap, from: Vec3, to: Vec3) -> f64 {
        if !self.weapon.follows_chassis() {
            return 0.0;
        }
        let azimuth = calculate_azimuth(from.x, from.y, to.x, to.y);
        ground.slope_along_azimuth_deg(from.x, from.y, azimuth, HALF_WHEELBASE_M)
            + self.pitch_offset_deg
    }
}

/// Elevation the way the weapon's user reads it: mils for mortars, signed
/// LOS pitch for guided ATGMs, degrees otherwise.
pub fn elevation_text(weapon: &WeaponProfile, solution: &FiringSolution) -> (String, String) {
    if weapon.is_guided() {
        return (
            format!("{:+.1}°", solution.elevation_degrees),
            format!("{:+.0} mil", solution.elevation_mils),
        );
    }
    let mils = format!("{:.0} mil", solution.elevation_mils);
    let degrees = format!("{:.1}°", solution.elevation_degrees);
    if weapon.category == WeaponCategory::Mortar {
        (mils, degrees)
    } else {
        (degrees, mils)
    }
}

/// One line to read out or paste into squad chat.
pub fn radio_call(number: usize, grid: &str, weapon: &WeaponProfile, shot: &Shot) -> String {
    let solution = match &shot.solution {
        Ok(solution) => solution,
        Err(error) => return format!("T{number} [{grid}] | NO SOLUTION: {error}"),
    };
    let (main, other) = elevation_text(weapon, solution);
    let elevation = match weapon.category {
        WeaponCategory::Mortar => format!("EL {main} ({other})"),
        WeaponCategory::Atgm => format!("PITCH {main}"),
        _ => format!("EL {main}"),
    };
    let mut call = format!(
        "T{number} [{grid}] | AZ {:.1}° | {elevation} | D {:.0} m | TOF {:.1} s",
        solution.azimuth_deg, solution.distance, solution.time_of_flight
    );
    if let Some(sight) = shot.sight {
        call += &format!(" | SIGHT {:.0} m", sight.equivalent_range_m);
    }
    if let Some(hit) = solution.collision {
        let prefix = match (weapon.is_guided(), hit.kind) {
            (true, CollisionKind::Building) => "LOS BUILDING BLOCKED",
            (true, CollisionKind::Terrain) => "LOS BLOCKED",
            (false, CollisionKind::Building) => "BUILDING BLOCKED",
            (false, CollisionKind::Terrain) => "BLOCKED",
        };
        call += &format!(" | {prefix} at {:.0} m", hit.distance_m);
    } else if weapon.is_guided() {
        call += " | LOS CLEAR";
    } else if weapon.category == WeaponCategory::Emplacement {
        call += if shot.los.exposed {
            " | LOS CLEAR"
        } else {
            " | INDIRECT"
        };
    }
    if let Some(obs) = shot.obstacle.filter(|o| !o.clears) {
        call += &format!(" | OBSTACLE at {:.0} m", obs.distance_m);
    }
    call
}
