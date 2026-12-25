//! Closed-form flight of a PR projectile: constant gravity plus linear drag
//! (`dv/dt = -drag * v`). With `drag == 0` it is the ordinary parabola.
//!
//! Angles are radians above horizontal, distances are horizontal metres from
//! the muzzle, heights are metres above it.

use std::f64::consts::FRAC_PI_2;

use crate::ArcMode;

/// Halvings of an angle or time bracket; far below `f64` noise for our spans.
const BISECTIONS: u32 = 50;

/// Everything that shapes a flight path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Trajectory {
    /// Muzzle velocity (m/s).
    pub velocity: f64,
    /// Downward acceleration (m/s²).
    pub gravity: f64,
    /// Linear drag per second: the game's `drag / (32 * mass)`.
    pub drag: f64,
}

impl Trajectory {
    /// Height once the shell has covered `distance`; `-inf` if drag stops it first.
    pub fn height_at(&self, angle: f64, distance: f64) -> f64 {
        if distance <= 0.0 {
            return 0.0;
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
        let vx = self.velocity * angle.cos();
        if self.drag <= 0.0 {
            distance / vx
        } else {
            -(-self.drag * distance / vx).ln_1p() / self.drag
        }
    }

    /// Highest point of the path above the muzzle (zero when fired downwards).
    pub fn apex_height(&self, angle: f64) -> f64 {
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
