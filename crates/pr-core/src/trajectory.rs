//! Flight of a PR projectile:
//! - Unpowered shells/grenades/autocannons: closed-form constant gravity plus
//!   linear drag (`dv/dt = -drag * v`). With `drag == 0` it is the ordinary parabola.
//! - Powered dumb-fired missiles (`sa3_missile`, `igla_9k38`, `stinger_missile`):
//!   exact Refractor 2 30 Hz trapezoidal integration matching `PRBF2_w32ded.exe`
//!   (`GenericProjectile::update` velocity-aligned thrust up to `max_speed` +
//!   `ForceObject` perpendicular downward acceleration + linear drag + `ttl_s`).
//!
//! Angles are radians above horizontal, distances are horizontal metres from
//! the muzzle, heights are metres above it.

use std::f64::consts::FRAC_PI_2;

use crate::ArcMode;

/// Halvings of an angle or time bracket; far below `f64` noise for our spans.
const BISECTIONS: u32 = 50;
/// PR:BF2 dedicated server physics tick (`30 Hz`, verified from `PRBF2_w32ded.exe`).
const POWERED_DT_S: f64 = 1.0 / 30.0;
/// Squared-speed threshold above which `GenericProjectile` aligns nose to velocity.
const FOLLOW_SPEED_SQ: f64 = 0.025;

/// Optional rocket motor and `ForceObject` parameters for powered ballistic missiles.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PoweredMotor {
    /// Forward rocket acceleration along velocity vector (m/s²).
    pub acceleration: f64,
    /// Speed cap along forward axis (m/s).
    pub max_speed: f64,
    /// Delay before motor thrust engages (`GenericProjectile.startDelay`, s).
    pub motor_delay_s: f64,
    /// Downward perpendicular `ForceObject.constantForce` acceleration (m/s²).
    pub perp_accel: f64,
    /// Delay before `ForceObject` engages (`ForceObject.startDelay`, s).
    pub perp_delay_s: f64,
    /// Projectile lifetime cutoff (`timeToLive`, s).
    pub ttl_s: f64,
}

/// Everything that shapes a flight path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Trajectory {
    /// Muzzle velocity (m/s).
    pub velocity: f64,
    /// Downward acceleration (m/s²).
    pub gravity: f64,
    /// Linear drag per second: the game's `drag / (32 * mass)`.
    pub drag: f64,
    /// Rocket motor / `ForceObject` parameters (`None` for ordinary ballistic shells).
    pub motor: Option<PoweredMotor>,
}

impl Trajectory {
    /// True when this trajectory uses numerical powered-missile integration.
    pub fn is_powered(&self) -> bool {
        self.motor.is_some()
    }

    /// Step a powered missile at PR:BF2's 30 Hz server tick rate, invoking
    /// `visit(x0, z0, t0, x1, z1, t1)` after each tick. Returning `true` stops early.
    fn step_powered(
        &self,
        m: PoweredMotor,
        angle: f64,
        mut visit: impl FnMut(f64, f64, f64, f64, f64, f64) -> bool,
    ) {
        if !(angle.is_finite() && m.ttl_s.is_finite() && m.ttl_s > 0.0) {
            return;
        }
        let (sin_a, cos_a) = angle.sin_cos();
        let mut vx = self.velocity * cos_a;
        let mut vz = self.velocity * sin_a;
        let mut fx = cos_a;
        let mut fz = sin_a;
        let mut x = 0.0_f64;
        let mut z = 0.0_f64;
        let mut t = 0.0_f64;
        while t < m.ttl_s - 1e-9 {
            let dt = POWERED_DT_S.min(m.ttl_s - t);
            let spd2 = vx * vx + vz * vz;
            if spd2 > FOLLOW_SPEED_SQ {
                let inv = spd2.sqrt().recip();
                fx = vx * inv;
                fz = vz * inv;
            }
            let (mut ax, mut az) = (0.0, -self.gravity);
            if t >= m.motor_delay_s - 1e-9
                && m.acceleration > 0.0
                && (vx * fx + vz * fz) < m.max_speed
            {
                // `GenericProjectile::update` calls `PointPhysicsNode::setForce`,
                // setting acceleration directly along forward axis.
                ax = m.acceleration * fx;
                az = m.acceleration * fz;
            }
            if t >= m.perp_delay_s - 1e-9 && m.perp_accel != 0.0 {
                // `ForceObject` rotated `0/90/0` pushes along local `-Y = (fz, -fx)`.
                ax += m.perp_accel * fz;
                az -= m.perp_accel * fx;
            }
            ax -= self.drag * vx;
            az -= self.drag * vz;
            let nvx = vx + ax * dt;
            let nvz = vz + az * dt;
            let nx = x + 0.5 * (vx + nvx) * dt;
            let nz = z + 0.5 * (vz + nvz) * dt;
            let nt = t + dt;
            if visit(x, z, t, nx, nz, nt) {
                break;
            }
            vx = nvx;
            vz = nvz;
            x = nx;
            z = nz;
            t = nt;
        }
    }

    /// Maximum forward horizontal distance reached by a powered missile within `ttl_s`.
    pub fn powered_end_x(&self, angle: f64) -> f64 {
        let Some(m) = self.motor else {
            return f64::INFINITY;
        };
        let mut max_x = 0.0_f64;
        self.step_powered(m, angle, |_x0, _z0, _t0, x1, _z1, _t1| {
            if x1 > max_x {
                max_x = x1;
            }
            false
        });
        max_x
    }

    /// Sample heights at sorted horizontal distances in a single pass.
    pub fn sample_heights_at(&self, angle: f64, distances: &[f64]) -> Vec<f64> {
        let Some(m) = self.motor else {
            return distances
                .iter()
                .map(|&d| self.height_at(angle, d))
                .collect();
        };
        let mut out = vec![f64::NEG_INFINITY; distances.len()];
        let mut idx = 0usize;
        while idx < distances.len() && distances[idx] <= 0.0 {
            out[idx] = 0.0;
            idx += 1;
        }
        if idx >= distances.len() {
            return out;
        }
        self.step_powered(m, angle, |x0, z0, _t0, x1, z1, _t1| {
            while idx < distances.len() && x1 >= distances[idx] && x1 > x0 {
                let frac = (distances[idx] - x0) / (x1 - x0);
                out[idx] = z0 + frac * (z1 - z0);
                idx += 1;
            }
            idx >= distances.len()
        });
        out
    }

    /// Height once the shell has covered `distance`; `-inf` if drag or TTL stops it first.
    pub fn height_at(&self, angle: f64, distance: f64) -> f64 {
        if distance <= 0.0 {
            return 0.0;
        }
        if let Some(m) = self.motor {
            let mut hit = f64::NEG_INFINITY;
            self.step_powered(m, angle, |x0, z0, _t0, x1, z1, _t1| {
                if x1 >= distance && x1 > x0 {
                    let frac = (distance - x0) / (x1 - x0);
                    hit = z0 + frac * (z1 - z0);
                    return true;
                }
                false
            });
            return hit;
        }
        let vx = self.velocity * angle.cos();
        if vx <= 0.0 {
            return f64::NEG_INFINITY;
        }
        if self.drag <= 0.0 {
            return distance * angle.tan() - 0.5 * self.gravity * (distance / vx).powi(2);
        }
        let k = self.drag;
        let used = k * distance / vx;
        if used >= 1.0 {
            return f64::NEG_INFINITY;
        }
        distance * angle.tan()
            + self.gravity * distance / (k * vx)
            + self.gravity / (k * k) * (-used).ln_1p()
    }

    /// Seconds needed to cover `distance` horizontally.
    pub fn time_to(&self, angle: f64, distance: f64) -> f64 {
        if let Some(m) = self.motor {
            if distance <= 0.0 {
                return 0.0;
            }
            let mut hit = f64::INFINITY;
            self.step_powered(m, angle, |x0, _z0, t0, x1, _z1, t1| {
                if x1 >= distance && x1 > x0 {
                    let frac = (distance - x0) / (x1 - x0);
                    hit = t0 + frac * (t1 - t0);
                    return true;
                }
                false
            });
            return hit;
        }
        let vx = self.velocity * angle.cos();
        if self.drag <= 0.0 {
            distance / vx
        } else {
            -(-self.drag * distance / vx).ln_1p() / self.drag
        }
    }

    /// Highest point of the path above the muzzle (zero when fired downwards).
    pub fn apex_height(&self, angle: f64) -> f64 {
        if let Some(m) = self.motor {
            let mut apex = 0.0_f64;
            self.step_powered(m, angle, |_x0, _z0, _t0, _x1, z1, _t1| {
                if z1 > apex {
                    apex = z1;
                }
                false
            });
            return apex;
        }
        let vy = self.velocity * angle.sin();
        if vy <= 0.0 {
            return 0.0;
        }
        let (g, k) = (self.gravity, self.drag);
        if k <= 0.0 {
            vy * vy / (2.0 * g)
        } else {
            vy / k - g / (k * k) * (k * vy / g).ln_1p()
        }
    }

    /// Elevation whose path passes through (`distance`, `height`) on the chosen arc.
    pub fn angle_to(&self, distance: f64, height: f64, arc: ArcMode) -> Option<f64> {
        if let Some(m) = self.motor {
            return self.powered_angle_to(m, distance, height, arc);
        }
        if !(self.gravity.is_finite()
            && self.gravity > 0.0
            && self.velocity.is_finite()
            && self.velocity > 0.0
            && self.drag.is_finite()
            && distance.is_finite()
            && distance > 0.0
            && height.is_finite())
        {
            return None;
        }
        if self.drag <= 0.0 {
            return self.vacuum_angle(distance, height, arc);
        }
        // Share of the drag-limited range already used up by a level shot.
        let used = self.drag * distance / self.velocity;
        if !used.is_finite() || used >= 1.0 {
            return None;
        }
        // Height at `distance` rises to one peak as the barrel lifts, then falls.
        let reach = self.gravity * distance / (self.velocity * self.velocity);
        let peak = (used / reach.hypot(1.0)).acos() - reach.atan();
        if !peak.is_finite() || self.height_at(peak, distance) < height {
            return None;
        }
        // Bisect between a barrel that passes under the target and the peak.
        let (mut under, mut over) = match arc {
            ArcMode::Low => (-FRAC_PI_2, peak),
            ArcMode::High => (used.acos(), peak),
        };
        for _ in 0..BISECTIONS {
            let middle = 0.5 * (under + over);
            if self.height_at(middle, distance) < height {
                under = middle;
            } else {
                over = middle;
            }
        }
        over.is_finite().then_some(over)
    }

    fn powered_angle_to(
        &self,
        m: PoweredMotor,
        distance: f64,
        height: f64,
        arc: ArcMode,
    ) -> Option<f64> {
        if !(distance.is_finite()
            && distance > 0.0
            && height.is_finite()
            && self.velocity.is_finite()
            && self.velocity >= 0.0
            && m.acceleration.is_finite()
            && (self.velocity > 0.0 || m.acceleration > 0.0)
            && m.ttl_s > 0.0)
        {
            return None;
        }
        // Coarse sweep every 2° across [-80°, +84°] to bracket the root cleanly.
        const MIN_DEG: i32 = -80;
        const MAX_DEG: i32 = 84;
        const STEP_DEG: i32 = 2;
        let mut samples: Vec<(f64, f64)> = Vec::with_capacity(84);
        let mut peak: Option<(usize, f64)> = None;
        let mut deg = MIN_DEG;
        while deg <= MAX_DEG {
            let rad = f64::from(deg).to_radians();
            let h = self.height_at(rad, distance);
            if h.is_finite() {
                let idx = samples.len();
                if peak.is_none_or(|(_, ph)| h > ph) {
                    peak = Some((idx, h));
                }
                samples.push((rad, h));
            }
            deg += STEP_DEG;
        }
        let (peak_idx, peak_h) = peak?;
        if peak_h < height {
            return None;
        }
        let (mut under, mut over) = match arc {
            ArcMode::Low => {
                let pair = samples[..=peak_idx]
                    .windows(2)
                    .find(|w| w[0].1 <= height && w[1].1 >= height);
                if let Some(w) = pair {
                    (w[0].0, w[1].0)
                } else if samples[0].1 >= height {
                    // Check just below the first valid sample in case reach began mid-step.
                    let below = (samples[0].0 - f64::from(STEP_DEG).to_radians()).max(-FRAC_PI_2);
                    let hb = self.height_at(below, distance);
                    if hb.is_finite() && hb <= height {
                        (below, samples[0].0)
                    } else {
                        return None;
                    }
                } else {
                    return None;
                }
            }
            ArcMode::High => {
                let pair = samples[peak_idx..]
                    .windows(2)
                    .find(|w| w[0].1 >= height && w[1].1 <= height)?;
                (pair[1].0, pair[0].0)
            }
        };
        for _ in 0..42 {
            let mid = 0.5 * (under + over);
            let h = self.height_at(mid, distance);
            if h.is_finite() && h >= height {
                over = mid;
            } else {
                under = mid;
            }
        }
        let solved = over;
        let err = (self.height_at(solved, distance) - height).abs();
        (solved.is_finite() && err <= 2.0).then_some(solved)
    }

    fn vacuum_angle(&self, distance: f64, height: f64, arc: ArcMode) -> Option<f64> {
        let (g, v2) = (self.gravity, self.velocity * self.velocity);
        if !(g.is_finite() && g > 0.0 && v2.is_finite() && v2 > 0.0 && distance.is_finite() && distance > 0.0 && height.is_finite()) {
            return None;
        }
        let discriminant = v2 * v2 - g * (g * distance * distance + 2.0 * v2 * height);
        if discriminant < 0.0 {
            return None;
        }
        let root = discriminant.sqrt();
        let numerator = match arc {
            ArcMode::High => v2 + root,
            ArcMode::Low => v2 - root,
        };
        Some((numerator / (g * distance)).atan())
    }

    /// Horizontal distance at which the falling shell passes `height`.
    pub fn range_to_height(&self, angle: f64, height: f64) -> Option<f64> {
        if let Some(m) = self.motor {
            if !(angle.is_finite() && height.is_finite()) {
                return None;
            }
            let mut hit: Option<f64> = None;
            self.step_powered(m, angle, |x0, z0, t0, x1, z1, _t1| {
                if z1 < z0 && z0 >= height && z1 <= height && (t0 > 0.05 || height < 0.0) {
                    let frac = (z0 - height) / (z0 - z1);
                    hit = Some(x0 + frac * (x1 - x0));
                    return true;
                }
                false
            });
            return hit;
        }
        let (g, k) = (self.gravity, self.drag);
        if !(g.is_finite() && g > 0.0 && self.velocity.is_finite() && self.velocity > 0.0 && k.is_finite() && k >= 0.0 && angle.is_finite() && height.is_finite()) {
            return None;
        }
        let (vx, vy) = (self.velocity * angle.cos(), self.velocity * angle.sin());
        // Position after `t` seconds.
        let at = |t: f64| {
            if k <= 0.0 {
                (vx * t, vy * t - 0.5 * g * t * t)
            } else {
                let decay = -(-k * t).exp_m1() / k;
                (vx * decay, (vy + g / k) * decay - g * t / k)
            }
        };
        let apex_time = match (vy > 0.0, k > 0.0) {
            (false, _) => 0.0,
            (true, false) => vy / g,
            (true, true) => (k * vy / g).ln_1p() / k,
        };
        if at(apex_time).1 < height {
            return None;
        }
        let (mut early, mut late) = (apex_time, apex_time + 1.0);
        let mut guard = 0u32;
        while at(late).1 > height {
            late *= 2.0;
            guard += 1;
            if !late.is_finite() || guard > 64 {
                return None;
            }
        }
        for _ in 0..BISECTIONS {
            let middle = 0.5 * (early + late);
            if at(middle).1 > height {
                early = middle;
            } else {
                late = middle;
            }
        }
        Some(at(late).0)
    }
}
