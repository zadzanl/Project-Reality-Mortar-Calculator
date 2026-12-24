//! BF5 monochrome firing-solution telemetry: stark white hero numerals,
//! cool-grey uppercase micro-labels, 1px hairlines, and crimson warnings.

use eframe::egui::{vec2, Align, Context, Frame, Grid, Label, Layout, Margin, RichText, Stroke, Ui};
use pr_core::{
    xy_to_grid, FiringSolution, SightSetting, SolutionError, SolutionWarning, Vec2, WeaponProfile,
};

use crate::app::CalcApp;
use crate::fire::{elevation_text, radio_call, tilt_hint, Shot};
use crate::theme::{self, semibold_family, Palette};

fn big_number(ui: &mut Ui, title: &str, value: String, other: String, colours: &Palette) {
    ui.label(
        RichText::new(title)
            .family(semibold_family())
            .size(10.5)
            .color(colours.muted),
    );
    ui.label(
        RichText::new(value.to_ascii_uppercase())
            .monospace()
            .size(32.0)
            .color(colours.text),
    );
    ui.label(
        RichText::new(other.to_ascii_uppercase())
            .monospace()
            .size(12.5)
            .color(colours.muted),
    );
}

fn headline(ui: &mut Ui, weapon: &WeaponProfile, solution: &FiringSolution, colours: &Palette) {
    let (elevation, other) = elevation_text(weapon, solution);
    ui.columns(2, |columns| {
        big_number(
            &mut columns[0],
            "AZIMUTH",
            format!("{:.1}°", solution.azimuth_deg),
            format!("{:.0} MIL", solution.azimuth_mils),
            colours,
        );
        big_number(&mut columns[1], "ELEVATION", elevation, other, colours);
    });
}

/// Which range-sight picture gives the barrel the angle it needs.
fn sight_advice(sight: SightSetting) -> String {
    let marks = match (sight.lower, sight.upper) {
        (Some(low), Some(high)) if low == high => format!("ON {low} M MARK"),
        (Some(low), Some(high)) => format!("BETWEEN {low} AND {high} M"),
        (Some(low), None) => format!("PAST {low} M MARK"),
        (None, Some(high)) => format!("SHORT OF {high} M MARK"),
        (None, None) => "NO MARKS".to_owned(),
    };
    format!("SIGHT {:.0} M  |  {marks}", sight.equivalent_range_m)
}

fn compact_error(error: &SolutionError) -> String {
    match error {
        SolutionError::OutOfRangeMin {
            distance,
            min_distance,
        } => format!("TOO CLOSE · {distance:.0}M (MIN {min_distance:.0}M)"),
        SolutionError::OutOfRangeMax {
            distance,
            height_delta,
        } => format!("{distance:.0}M ({height_delta:+.0}M)"),
        SolutionError::AngleTooHigh {
            required_deg,
            max_deg,
        } => format!("{required_deg:.1}° > MAX {max_deg:.1}°"),
        SolutionError::AngleTooLow {
            required_deg,
            min_deg,
        } => format!("{required_deg:.1}° < MIN {min_deg:.1}°"),
        SolutionError::InvalidCoordinate(msg) => msg.to_ascii_uppercase(),
    }
}

fn blocked_banner(ui: &mut Ui, text: &str, colours: &Palette) {
    Frame::NONE
        .fill(colours.danger)
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new(text)
                    .family(semibold_family())
                    .size(12.5)
                    .color(colours.inverted_bg),
            );
        });
}

fn details(ui: &mut Ui, solution: &FiringSolution, colours: &Palette) {
    let row = |ui: &mut Ui, name: &str, value: String| {
        ui.label(
            RichText::new(name)
                .family(semibold_family())
                .size(11.0)
                .color(colours.muted),
        );
        ui.label(RichText::new(value).monospace().size(13.5).color(colours.text));
        ui.end_row();
    };
    Grid::new("details")
        .num_columns(2)
        .spacing(vec2(14.0, 3.0))
        .show(ui, |ui| {
            row(ui, "DISTANCE", format!("{:.0} M", solution.distance));
            row(ui, "TIME OF FLIGHT", format!("{:.1} S", solution.time_of_flight));
            row(ui, "HEIGHT DELTA", format!("{:+.1} M", solution.height_delta));
            let peak = solution.trajectory.apex_height(solution.elevation_radians);
            row(ui, "APEX", format!("{peak:.0} M"));
            if solution.chassis_pitch_deg != 0.0 {
                let tilt = format!(
                    "{:+.1}° (MOUNT {:.1}°)",
                    solution.chassis_pitch_deg, solution.sight_elevation_degrees
                );
                row(ui, "VEHICLE TILT", tilt);
            }
            let spread = solution.dispersion;
            let area = format!(
                "±{:.0} M LONG  ·  ±{:.0} M WIDE",
                spread.semi_major_m, spread.semi_minor_m
            );
            row(ui, "DISPERSION", area);
        });
    for warning in &solution.warnings {
        let SolutionWarning::ExtremeElevation { height_delta_m } = warning;
        ui.label(
            RichText::new(format!("EXTREME ELEVATION DELTA ({height_delta_m:+.0} M)"))
                .family(semibold_family())
                .size(11.5)
                .color(colours.danger),
        );
    }
}

impl CalcApp {
    pub(crate) fn grid_label(&self, spot: Vec2) -> String {
        self.map
            .as_ref()
            .and_then(|m| xy_to_grid(spot.x, spot.y, m.info.size).ok())
            .map_or_else(|| "OFF GRID".to_owned(), |g| g.to_string())
    }

    fn call_for_active(&self, shots: &[Shot]) -> Option<String> {
        let target = self.mission.active_target()?;
        let shot = shots.get(self.mission.active)?;
        let grid = self.grid_label(target.at);
        Some(radio_call(self.mission.active + 1, &grid, self.weapon(), shot))
    }

    pub(crate) fn copy_call(&mut self, context: &Context) {
        if let Some(call) = self.call_for_active(&self.shots()) {
            self.message = Some(format!("Copied: {call}"));
            context.copy_text(call);
        }
    }

    /// Azimuth and elevation, plus anything that would spoil the shot.
    fn solution_card(&self, ui: &mut Ui, shot: &Shot, full: bool) {
        let colours = theme::palette(self.settings.dark);
        let solution = match &shot.solution {
            Ok(solution) => solution,
            Err(error) => {
                ui.label(
                    RichText::new("NO SHOT")
                        .monospace()
                        .size(28.0)
                        .color(colours.danger),
                );
                ui.label(RichText::new(error.to_string()).color(colours.muted));
                if let Some(hint) = tilt_hint(shot) {
                    ui.label(RichText::new(hint).color(colours.danger));
                }
                return;
            }
        };
        if let Some(hit) = solution.collision {
            blocked_banner(
                ui,
                &format!("BLOCKED  |  TERRAIN AT {:.0} M", hit.distance_m),
                colours,
            );
            let weapon = self.weapon();
            if solution.arc == pr_core::ArcMode::Low && weapon.arcs.contains(&pr_core::ArcMode::High)
            {
                ui.label(
                    RichText::new("SWITCH TO HIGH (INDIRECT) ARC TO CLEAR OBSTACLE")
                        .family(semibold_family())
                        .size(11.0)
                        .color(colours.muted),
                );
            }
            ui.add_space(4.0);
        }
        headline(ui, self.weapon(), solution, colours);
        if let Some(sight) = shot.sight {
            let blocked = solution.collision.is_some();
            let text = if blocked {
                RichText::new(format!("{} (BLOCKED)", sight_advice(sight)))
                    .monospace()
                    .size(12.5)
                    .color(colours.muted)
            } else {
                RichText::new(sight_advice(sight))
                    .monospace()
                    .size(13.5)
                    .color(colours.text)
            };
            ui.add_space(2.0);
            Frame::NONE
                .fill(colours.idle_fill)
                .stroke(Stroke::new(1.0, colours.hairline))
                .inner_margin(Margin::symmetric(6, 3))
                .show(ui, |ui| {
                    ui.label(text);
                });
        }
        if full {
            ui.add_space(4.0);
            details(ui, solution, colours);
        }
    }

    pub(crate) fn readout(&mut self, ui: &mut Ui, shots: &[Shot]) {
        let colours = theme::palette(self.settings.dark);
        theme::section_header(ui, "FIRE SOLUTION", colours);
        let Some(shot) = shots.get(self.mission.active) else {
            let hint = if self.mission.launcher.is_none() {
                "Shift+click the map to place shooter."
            } else {
                "Click the map to designate a target."
            };
            ui.label(RichText::new(hint).color(colours.muted));
            return;
        };
        self.solution_card(ui, shot, true);
        if shot.solution.is_ok() {
            ui.add_space(4.0);
            if ui
                .add(theme::action("COPY CALL", vec2(96.0, 26.0)))
                .on_hover_text("Ctrl+C")
                .clicked()
            {
                self.copy_call(ui.ctx());
            }
        }
    }

    pub(crate) fn compact_hud(&mut self, ui: &mut Ui, shots: &[Shot]) {
        let count = self.mission.targets.len();
        ui.horizontal(|ui| {
            if ui.add(theme::action("<", vec2(26.0, 24.0))).clicked() {
                self.mission.cycle(-1);
            }
            let title = self.mission.active_target().map_or_else(
                || "NO TARGET".to_owned(),
                |t| {
                    let number = self.mission.active + 1;
                    format!("T{number}/{count}  {}", self.grid_label(t.at))
                },
            );
            ui.monospace(title);
            if ui.add(theme::action(">", vec2(26.0, 24.0))).clicked() {
                self.mission.cycle(1);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.add(theme::action("FULL VIEW", vec2(78.0, 24.0))).clicked() {
                    self.set_compact(ui.ctx(), false);
                }
            });
        });
        ui.separator();
        match shots.get(self.mission.active) {
            Some(shot) => self.solution_card(ui, shot, false),
            None => {
                ui.weak("Set shooter and target in full view.");
            }
        }
    }

    /// Permanent top live firing-solution bar for narrow (`< 720 pt`) screens.
    pub(crate) fn mobile_readout_bar(&mut self, ui: &mut Ui, shots: &[Shot]) {
        let colours = theme::palette(self.settings.dark);
        let Some(shot) = shots.get(self.mission.active) else {
            ui.horizontal(|ui| {
                let hint = if self.mission.launcher.is_none() {
                    "TAP SET LAUNCHER, THEN SET TARGET"
                } else {
                    "TAP SET TARGET ON MAP OR KEYPAD"
                };
                ui.label(
                    RichText::new(hint)
                        .family(semibold_family())
                        .size(11.5)
                        .color(colours.muted),
                );
            });
            return;
        };

        let mut copy_clicked = false;
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 34.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                match &shot.solution {
                    Ok(solution) => {
                        let (elev_primary, elev_secondary) = elevation_text(self.weapon(), solution);
                        ui.label(
                            RichText::new(format!("{:.1}°", solution.azimuth_deg))
                                .monospace()
                                .size(21.0)
                                .color(colours.text),
                        );
                        ui.label(
                            RichText::new(elev_primary.to_ascii_uppercase())
                                .monospace()
                                .size(21.0)
                                .color(colours.text),
                        );
                        ui.label(
                            RichText::new(elev_secondary.to_ascii_uppercase())
                                .monospace()
                                .size(12.5)
                                .color(colours.muted),
                        );
                        ui.label(
                            RichText::new(format!("{:.0} M", solution.distance))
                                .monospace()
                                .size(13.5)
                                .color(colours.muted),
                        );
                        if solution.collision.is_some() {
                            Frame::NONE
                                .fill(colours.danger)
                                .inner_margin(Margin::symmetric(5, 2))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new("BLOCKED")
                                            .family(semibold_family())
                                            .size(11.0)
                                            .color(colours.inverted_bg),
                                    );
                                });
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(theme::action("COPY", vec2(52.0, 34.0))).clicked() {
                                copy_clicked = true;
                            }
                        });
                    }
                    Err(error) => {
                        ui.label(
                            RichText::new("NO SHOT")
                                .monospace()
                                .size(18.0)
                                .color(colours.danger),
                        );
                        ui.add(
                            Label::new(
                                RichText::new(format!("· {}", compact_error(error)))
                                    .monospace()
                                    .size(13.0)
                                    .color(colours.muted),
                            )
                            .truncate(),
                        );
                    }
                }
            },
        );
        if copy_clicked {
            self.copy_call(ui.ctx());
        }
    }
}
