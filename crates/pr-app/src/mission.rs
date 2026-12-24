//! Where the shooter stands and what they are shooting at.

use pr_core::Vec2;

/// Enough for a barrage line; more would not be readable on the map.
pub const MAX_TARGETS: usize = 12;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Target {
    pub at: Vec2,
    /// Height above the ground there, e.g. a rooftop (m).
    pub offset_m: f64,
}

impl Target {
    fn on_ground(at: Vec2) -> Self {
        Self { at, offset_m: 0.0 }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Mission {
    pub launcher: Option<Vec2>,
    /// Shooter's height above the ground, e.g. a rooftop (m).
    pub launcher_offset_m: f64,
    pub targets: Vec<Target>,
    /// Index of the selected target; meaningless while there are none.
    pub active: usize,
}

impl Mission {
    pub fn active_target(&self) -> Option<&Target> {
        self.targets.get(self.active)
    }

    pub fn active_target_mut(&mut self) -> Option<&mut Target> {
        self.targets.get_mut(self.active)
    }

    /// Move the selected target, or create the first one.
    pub fn aim_at(&mut self, at: Vec2) {
        match self.active_target_mut() {
            Some(target) => target.at = at,
            None => {
                self.add_target(at);
            }
        }
    }

    /// Add and select a target. `false` when the list is full.
    pub fn add_target(&mut self, at: Vec2) -> bool {
        if self.targets.len() >= MAX_TARGETS {
            return false;
        }
        self.targets.push(Target::on_ground(at));
        self.active = self.targets.len() - 1;
        true
    }

    pub fn remove(&mut self, index: usize) {
        if index >= self.targets.len() {
            return;
        }
        self.targets.remove(index);
        if index < self.active {
            self.active -= 1;
        }
        self.active = self.active.min(self.targets.len().saturating_sub(1));
    }

    pub fn clear_targets(&mut self) {
        self.targets.clear();
        self.active = 0;
    }

    /// Select the next (`step` 1) or previous (`step` -1) target.
    pub fn cycle(&mut self, step: isize) {
        if !self.targets.is_empty() {
            let count = self.targets.len() as isize;
            self.active = (self.active as isize + step).rem_euclid(count) as usize;
        }
    }

    /// Replace the targets with `rounds` points spaced evenly from the first
    /// target to the last: a barrage line or one pass of a creeping sheaf.
    pub fn line(&mut self, rounds: usize) {
        let (Some(&from), Some(&to)) = (self.targets.first(), self.targets.last()) else {
            return;
        };
        if self.targets.len() < 2 {
            return;
        }
        let rounds = rounds.clamp(2, MAX_TARGETS);
        let blend = |a: f64, b: f64, step: usize| a + (b - a) * step as f64 / (rounds - 1) as f64;
        self.targets = (0..rounds)
            .map(|step| Target {
                at: Vec2::new(
                    blend(from.at.x, to.at.x, step),
                    blend(from.at.y, to.at.y, step),
                ),
                offset_m: blend(from.offset_m, to.offset_m, step),
            })
            .collect();
        self.active = 0;
    }
}
