//! Fire mission state: shooter, tagged targets, relative spotter corrections,
//! barrage sheaves, and live in-flight salvo countdowns.

use pr_core::Vec2;

/// Enough for a barrage line; more would not be readable on the map.
pub const MAX_TARGETS: usize = 12;
const MAX_ACTIVE_SALVOS: usize = 16;
/// Keep `SPLASH` visible briefly after impact before pruning the salvo.
const SPLASH_HOLD_S: f64 = 2.0;

/// Short one-tap tactical label attached to a target pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetTag {
    Fob,
    Hab,
    Tow,
    Roof,
    Inf,
}

impl TargetTag {
    pub const ALL: [Self; 5] = [Self::Fob, Self::Hab, Self::Tow, Self::Roof, Self::Inf];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Fob => "FOB",
            Self::Hab => "HAB",
            Self::Tow => "TOW",
            Self::Roof => "ROOF",
            Self::Inf => "INF",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Target {
    pub at: Vec2,
    /// Height above the ground there, e.g. a rooftop (m).
    pub offset_m: f64,
    /// Optional short tactical tag (`FOB`, `HAB`, `TOW`, `ROOF`, `INF`).
    pub tag: Option<TargetTag>,
}

impl Target {
    fn on_ground(at: Vec2) -> Self {
        Self {
            at,
            offset_m: 0.0,
            tag: None,
        }
    }

    /// Display code for pins and comms (`T1` or `T1 FOB`).
    pub fn code(&self, number: usize) -> String {
        match self.tag {
            Some(tag) => format!("T{number} {}", tag.label()),
            None => format!("T{number}"),
        }
    }
}

/// One round or salvo currently in the air.
#[derive(Debug, Clone, PartialEq)]
pub struct Salvo {
    pub label: String,
    pub impact_time_s: f64,
    pub tof_s: f64,
}

impl Salvo {
    /// Seconds until splash (`<= 0.0` means impacted).
    pub fn remaining_s(&self, now_s: f64) -> f64 {
        self.impact_time_s - now_s
    }
}

/// Tracks multiple simultaneous rounds in flight using egui monotonic time.
#[derive(Debug, Default, Clone)]
pub struct SalvoTracker {
    salvos: Vec<Salvo>,
}

impl SalvoTracker {
    pub fn fire(&mut self, now_s: f64, tof_s: f64, label: String) {
        if tof_s <= 0.0 {
            return;
        }
        if self.salvos.len() >= MAX_ACTIVE_SALVOS {
            self.salvos.remove(0);
        }
        self.salvos.push(Salvo {
            label,
            impact_time_s: now_s + tof_s,
            tof_s,
        });
    }

    pub fn prune(&mut self, now_s: f64) {
        self.salvos
            .retain(|salvo| now_s <= salvo.impact_time_s + SPLASH_HOLD_S);
    }

    pub fn active(&self) -> &[Salvo] {
        &self.salvos
    }

    pub fn clear(&mut self) {
        self.salvos.clear();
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

    /// Shift the active target relative to the current launcher -> target
    /// firing line (`add_m > 0` pushes farther, `right_m > 0` shifts right
    /// looking downrange). Returns `false` if either pin is missing/coincident.
    pub fn shift_active_relative(&mut self, add_m: f64, right_m: f64, map_size: f64) -> bool {
        let Some(launcher) = self.launcher else {
            return false;
        };
        let Some(target) = self.targets.get_mut(self.active) else {
            return false;
        };
        let dx = target.at.x - launcher.x;
        let dy = target.at.y - launcher.y;
        let dist = dx.hypot(dy);
        if dist < 1e-3 {
            return false;
        }
        let (fx, fy) = (dx / dist, dy / dist);
        // PR map coordinates: +X East, +Y South -> clockwise right vector is (-fy, fx).
        let (rx, ry) = (-fy, fx);
        target.at = Vec2::new(
            (target.at.x + fx * add_m + rx * right_m).clamp(0.0, map_size),
            (target.at.y + fy * add_m + ry * right_m).clamp(0.0, map_size),
        );
        true
    }

    /// Toggle a tactical tag on the active target (clicking the same tag clears it).
    pub fn toggle_active_tag(&mut self, tag: TargetTag) {
        if let Some(target) = self.active_target_mut() {
            target.tag = if target.tag == Some(tag) {
                None
            } else {
                Some(tag)
            };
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
                tag: if step == 0 {
                    from.tag
                } else if step + 1 == rounds {
                    to.tag
                } else {
                    None
                },
            })
            .collect();
        self.active = 0;
    }

    /// Auto-generate a linear sheaf between the first and last targets spaced
    /// roughly by `spacing_m` (e.g. weapon splash radius), clamped to `2..=MAX_TARGETS`.
    pub fn line_by_spacing(&mut self, spacing_m: f64) {
        let (Some(&from), Some(&to)) = (self.targets.first(), self.targets.last()) else {
            return;
        };
        if self.targets.len() < 2 {
            return;
        }
        let span = (to.at.x - from.at.x).hypot(to.at.y - from.at.y);
        let step = spacing_m.max(5.0);
        let rounds = ((span / step).round() as usize + 1).clamp(2, MAX_TARGETS);
        self.line(rounds);
    }
}
