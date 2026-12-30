//! BF5 monochrome firing-solution telemetry: stark white hero numerals,
//! cool-grey uppercase micro-labels, 1px hairlines, and crimson warnings.

use eframe::egui::{
    vec2, Align, Color32, Context, Frame, Grid, Label, Layout, Margin, RichText, Stroke, Ui,
};
use pr_core::{
    calculate_azimuth, xy_to_grid, DodTeam, FiringSolution, MoverKind, MoversConfig, ParkStatus,
    ParkingDelta, Route, RouteFailure, SightSetting, SolutionError, SolutionWarning, Vec2,
    WeaponAvailability, WeaponCategory, WeaponProfile,
};

use crate::app::{CalcApp, MOBILE_WIDTH};
use crate::fire::{elevation_text, radio_call, tilt_hint, Shot};
use crate::theme::{self, semibold_family, Palette};

fn big_number(ui: &mut Ui, title: &str, value: String, other: String, colours: &Palette) {
    ui.label(
        RichText::new(title)
            .family(semibold_family())
            .size(10.0)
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
            .size(12.0)
            .color(colours.muted),
    );
}

fn headline(ui: &mut Ui, weapon: &WeaponProfile, solution: &FiringSolution, colours: &Palette) {
    let (elevation, other) = elevation_text(weapon, solution);
    let pitch_title = if weapon.is_guided() {
        "LOS PITCH"
    } else {
        "ELEVATION"
    };
    ui.columns(2, |columns| {
        big_number(
            &mut columns[0],
            "AZIMUTH",
            format!("{:.1}°", solution.azimuth_deg),
            format!("{:.0} MIL", solution.azimuth_mils),
            colours,
        );
        big_number(&mut columns[1], pitch_title, elevation, other, colours);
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

/// Alert priority used for mobile `Ok` badge and `PARK RING` cue gating.
/// Order: 1. NO SHOT -> 2. IN DOD / TGT DOD -> 3. TRAVERSE / BLOCKED / OBS -> 4. WEAPON UNAVAIL.
/// Desktop/compact `dod_warnings()` stacks alongside `park_ring_banner()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum TopAlert {
    NoShot,
    InDod,
    TargetDod,
    Traverse,
    Blocked,
    BuildingBlocked,
    Obstacle,
    WeaponUnavailable(&'static str),
}

impl TopAlert {
    pub(crate) fn badge_text(&self) -> &'static str {
        match self {
            Self::NoShot => "NO SHOT",
            Self::InDod => "IN DOD",
            Self::TargetDod => "TGT DOD",
            Self::Traverse => "TRAVERSE",
            Self::Blocked => "BLOCKED",
            Self::BuildingBlocked => "BLDG BLK",
            Self::Obstacle => "OBS",
            Self::WeaponUnavailable(badge) => badge,
        }
    }
}

fn danger_badge(ui: &mut Ui, text: &str, colours: &Palette) {
    Frame::NONE
        .fill(colours.danger_bg)
        .inner_margin(Margin::symmetric(4, 2))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text)
                    .family(semibold_family())
                    .size(10.0)
                    .color(colours.on_danger),
            );
        });
}

fn blocked_banner(ui: &mut Ui, text: &str, colours: &Palette) {
    Frame::NONE
        .fill(colours.danger_bg)
        .inner_margin(Margin::symmetric(8, 4))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new(text)
                    .family(semibold_family())
                    .size(12.0)
                    .color(colours.on_danger),
            );
        });
}

fn driver_cue_text(
    locked_label: &str,
    delta: &ParkingDelta,
    follows_chassis: bool,
    colours: &Palette,
) -> (String, Color32) {
    let amber = if colours.background.r() > 128 {
        Color32::from_rgb(0x9A, 0x5B, 0x00)
    } else {
        Color32::from_rgb(0xF5, 0xA6, 0x23)
    };
    let move_cmd = if delta.drive_forward_m > 10.0 {
        format!("DRIVE FWD {:.0}M", delta.drive_forward_m)
    } else if delta.drive_forward_m < -10.0 {
        format!("REVERSE {:.0}M", -delta.drive_forward_m)
    } else {
        "ON RING · FIRE".to_owned()
    };
    let (suffix, color) = if delta.ring_status == ParkStatus::BlockedOrDod {
        (" · BLOCKED/DOD".to_owned(), colours.danger)
    } else if follows_chassis && delta.roll_deg.abs() >= 3.0 {
        (format!(" · ROLL {:+.1}°", delta.roll_deg), amber)
    } else if delta.ring_status == ParkStatus::Sloped {
        (" · SLOPED".to_owned(), amber)
    } else if delta.drive_forward_m.abs() <= 10.0 {
        (String::new(), colours.friendly)
    } else {
        (String::new(), colours.text)
    };
    (format!("{locked_label} · {move_cmd}{suffix}"), color)
}

fn details(
    ui: &mut Ui,
    weapon: &WeaponProfile,
    shot: &Shot,
    solution: &FiringSolution,
    colours: &Palette,
) {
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
            if weapon.is_guided() {
                row(ui, "MAX RANGE", format!("{:.0} M", weapon.guided_max_range()));
            } else {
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
            }
            let (los_text, los_colour) = if weapon.is_guided() {
                if let Some(hit) = solution.collision {
                    let what = match hit.kind {
                        pr_core::CollisionKind::Building => "BUILDING",
                        pr_core::CollisionKind::Terrain => "BLOCKED",
                    };
                    (format!("{what} AT {:.0} M", hit.distance_m), colours.danger)
                } else {
                    ("LOS CLEAR".to_owned(), colours.friendly)
                }
            } else if weapon.category == WeaponCategory::Emplacement {
                if let Some(hit) = solution.collision {
                    let what = match hit.kind {
                        pr_core::CollisionKind::Building => "BUILDING BLOCKED",
                        pr_core::CollisionKind::Terrain => "TERRAIN BLOCKED",
                    };
                    (what.to_owned(), colours.danger)
                } else if shot.los.exposed {
                    ("LOS CLEAR · SNIPE".to_owned(), colours.friendly)
                } else {
                    let label = match shot.los.crest_kind {
                        Some(pr_core::CollisionKind::Building) => "INDIRECT OVER BLDG",
                        _ => "INDIRECT OVER CREST",
                    };
                    (label.to_owned(), colours.text)
                }
            } else if shot.los.exposed {
                ("EXPOSED LOS".to_owned(), colours.danger)
            } else if solution.collision.is_none() {
                let label = match shot.los.crest_kind {
                    Some(pr_core::CollisionKind::Building) => "DEFILADE (BLDG)",
                    _ => "DEFILADE (HIDDEN)",
                };
                (label.to_owned(), colours.friendly)
            } else if solution
                .collision
                .is_some_and(|h| h.kind == pr_core::CollisionKind::Building)
            {
                ("BUILDING BLOCKED".to_owned(), colours.danger)
            } else {
                ("SHIELDED".to_owned(), colours.muted)
            };
            ui.label(
                RichText::new("SIGHTLINE")
                    .family(semibold_family())
                    .size(11.0)
                    .color(colours.muted),
            );
            ui.label(
                RichText::new(los_text)
                    .family(semibold_family())
                    .size(12.0)
                    .color(los_colour),
            );
            ui.end_row();
        });
    for warning in &solution.warnings {
        let SolutionWarning::ExtremeElevation { height_delta_m } = warning;
        ui.label(
            RichText::new(format!("EXTREME ELEVATION DELTA ({height_delta_m:+.0} M)"))
                .family(semibold_family())
                .size(11.0)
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

    /// Highest-priority safety/validity alert for the active shot.
    /// `PARK RING` cues only surface when this returns `None`.
    pub(crate) fn top_alert(&self, shot: Option<&Shot>) -> Option<TopAlert> {
        if shot.is_some_and(|s| s.solution.is_err()) {
            return Some(TopAlert::NoShot);
        }
        if self.launcher_dod().is_some() {
            return Some(TopAlert::InDod);
        }
        if self.active_target_dod().is_some() {
            return Some(TopAlert::TargetDod);
        }
        if self.active_traverse().is_some_and(|t| !t.within_arc) {
            return Some(TopAlert::Traverse);
        }
        if let Some(Ok(solution)) = shot.map(|s| &s.solution) {
            if let Some(hit) = solution.collision {
                return Some(match hit.kind {
                    pr_core::CollisionKind::Building => TopAlert::BuildingBlocked,
                    pr_core::CollisionKind::Terrain => TopAlert::Blocked,
                });
            }
        }
        if shot.is_some_and(|s| s.obstacle.is_some_and(|o| !o.clears)) {
            return Some(TopAlert::Obstacle);
        }
        if let WeaponAvailability::Unavailable { short_badge, .. } =
            self.active_weapon_availability()
        {
            return Some(TopAlert::WeaponUnavailable(short_badge));
        }
        None
    }

    fn call_for_active(&self, shots: &[Shot]) -> Option<String> {
        let target = self.mission.active_target()?;
        let shot = shots.get(self.mission.active)?;
        let grid = self.grid_label(target.at);
        let label = match target.tag {
            Some(tag) => format!("{} {grid}", tag.label()),
            None => grid,
        };
        Some(radio_call(self.mission.active + 1, &label, self.weapon(), shot))
    }

    pub(crate) fn copy_call(&mut self, context: &Context) {
        if let Some(call) = self.call_for_active(&self.shots()) {
            self.message = Some(format!("Copied: {call}"));
            context.copy_text(call);
        }
    }

    /// Azimuth and elevation, plus anything that would spoil the shot.
    fn solution_card(&mut self, ui: &mut Ui, shot: &Shot, full: bool) {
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
        let mut offer_high_arc = false;
        let can_switch_high = solution.arc == pr_core::ArcMode::Low
            && self.weapon().arcs.contains(&pr_core::ArcMode::High);
        if let Some(hit) = solution.collision {
            let banner = match (self.weapon().is_guided(), hit.kind) {
                (true, pr_core::CollisionKind::Building) => format!(
                    "LOS BLOCKED  |  BUILDING AT {:.0} M ({:.0} M ASL)",
                    hit.distance_m, hit.surface_z
                ),
                (true, pr_core::CollisionKind::Terrain) => format!(
                    "LOS BLOCKED  |  RIDGE AT {:.0} M ({:.0} M ASL)",
                    hit.distance_m, hit.ground_z
                ),
                (false, pr_core::CollisionKind::Building) => {
                    format!("BUILDING BLOCKED  |  AT {:.0} M", hit.distance_m)
                }
                (false, pr_core::CollisionKind::Terrain) => {
                    format!("BLOCKED  |  TERRAIN AT {:.0} M", hit.distance_m)
                }
            };
            blocked_banner(ui, &banner, colours);
            offer_high_arc |= can_switch_high;
            ui.add_space(4.0);
        }
        if let Some(obs) = shot.obstacle {
            if !obs.clears {
                blocked_banner(
                    ui,
                    &format!(
                        "OBSTACLE BLOCKED  |  SHORT {:.1} M AT {:.0} M",
                        -obs.clearance_m, obs.distance_m
                    ),
                    colours,
                );
                offer_high_arc |= can_switch_high;
                ui.add_space(4.0);
            } else {
                Frame::NONE
                    .fill(colours.idle_fill)
                    .stroke(Stroke::new(1.0, colours.hairline))
                    .inner_margin(Margin::symmetric(6, 3))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!(
                                "CLEARS {:.0}M OBSTACLE BY +{:.1} M",
                                obs.obstacle_height_m, obs.clearance_m
                            ))
                            .monospace()
                            .size(12.0)
                            .color(colours.text),
                        );
                    });
                ui.add_space(3.0);
            }
        }
        if offer_high_arc {
            if ui
                .add(theme::action("SWITCH TO HIGH ARC", vec2(150.0, 24.0)))
                .clicked()
            {
                self.settings.arc = Some(pr_core::ArcMode::High);
            }
            ui.add_space(4.0);
        }
        headline(ui, self.weapon(), solution, colours);
        if let Some(sight) = shot.sight {
            let blocked = solution.collision.is_some();
            let text = if blocked {
                RichText::new(format!("{} (BLOCKED)", sight_advice(sight)))
                    .monospace()
                    .size(12.0)
                    .color(colours.muted)
            } else {
                RichText::new(sight_advice(sight))
                    .monospace()
                    .size(14.0)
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
            details(ui, self.weapon(), shot, solution, colours);
        }
    }

    /// Non-blocking BF5 warning banners when shooter/target sit in a DOD,
    /// the target falls outside a snapped emplacement's traverse arc, or
    /// the selected weapon is unavailable on the active map layer.
    fn dod_warnings(&self, ui: &mut Ui) {
        let colours = theme::palette(self.settings.dark);
        if let Some(tr) = self.active_traverse().filter(|t| !t.within_arc) {
            let dir = if tr.outside_deg < 0.0 { 'L' } else { 'R' };
            blocked_banner(
                ui,
                &format!("OUT OF TRAVERSE (+{:.0}° {dir})", tr.outside_deg.abs()),
                colours,
            );
            ui.add_space(3.0);
        }
        if let WeaponAvailability::Unavailable { reason, .. } = self.active_weapon_availability() {
            blocked_banner(ui, &reason, colours);
            ui.add_space(3.0);
        }
        if let Some(team) = self.launcher_dod() {
            let label = self.dod_team_label(team);
            blocked_banner(ui, &format!("IN {label}  |  NO MORTAR / BUILD"), colours);
            ui.add_space(3.0);
        }
        if let Some(team) = self.active_target_dod() {
            let label = self.dod_team_label(team);
            blocked_banner(ui, &format!("TARGET IN {label}"), colours);
            ui.add_space(3.0);
        }
    }

    /// Live Fire-From Ring driver cue strip when `PARK RING` is enabled.
    fn park_ring_banner(&self, ui: &mut Ui) {
        if !self.settings.park_ring {
            return;
        }
        let colours = theme::palette(self.settings.dark);
        let weapon = self.weapon();
        if weapon.is_guided() {
            return;
        }
        let (text, accent) = if let Some(delta) = self.parking_delta() {
            let locked = self
                .park_ring_cache
                .as_ref()
                .map(|c| c.locked_label.clone())
                .unwrap_or_else(|| self.park_ring_locked_angle().1);
            let (line, col) = driver_cue_text(&locked, &delta, weapon.follows_chassis(), colours);
            (line, col)
        } else if let Some(cached) = &self.park_ring_cache {
            let slope_note = if weapon.follows_chassis() {
                if cached.ring.include_terrain_slope {
                    " · SLOPE"
                } else {
                    " · FLAT ROAD"
                }
            } else {
                ""
            };
            (
                format!(
                    "FIRE FROM · {}{slope_note} (~{:.0} M)",
                    cached.locked_label, cached.ring.flat_range_m
                ),
                colours.friendly,
            )
        } else {
            (
                "FIRE FROM · PLACE TARGET T1 TO COMPUTE CONTOUR".to_owned(),
                colours.muted,
            )
        };
        Frame::NONE
            .fill(colours.inset)
            .stroke(Stroke::new(1.0, accent))
            .inner_margin(Margin::symmetric(8, 4))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.label(
                    RichText::new(text)
                        .family(semibold_family())
                        .size(12.0)
                        .color(accent),
                );
            });
        ui.add_space(4.0);
    }

    /// Compact pinned firing-solution strip kept visible above desktop `ScrollArea`.
    pub(crate) fn desktop_pinned_readout(&mut self, ui: &mut Ui, shot: &Shot, shots: &[Shot]) {
        let colours = theme::palette(self.settings.dark);
        let top_alert = self.top_alert(Some(shot));
        let active_num = self.mission.active + 1;
        let mut copy_clicked = false;
        let mut fired_clicked = false;
        let now_s = ui.input(|i| i.time);
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 32.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                match &shot.solution {
                    Ok(solution) => {
                        let (elev_primary, _) = elevation_text(self.weapon(), solution);
                        let avail_w = ui.available_width();
                        let btns_w = 44.0 + 46.0 + 2.0 * ui.spacing().item_spacing.x;
                        let left_w = (avail_w - btns_w).max(0.0);
                        let num_sz = if top_alert.is_some() && left_w < 210.0 {
                            14.0
                        } else {
                            16.0
                        };
                        ui.allocate_ui_with_layout(
                            vec2(left_w, 32.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
                                ui.label(
                                    RichText::new(format!("T{active_num}"))
                                        .family(semibold_family())
                                        .size(11.0)
                                        .color(colours.danger),
                                );
                                ui.label(
                                    RichText::new(format!("{:.1}°", solution.azimuth_deg))
                                        .monospace()
                                        .size(num_sz)
                                        .color(colours.text),
                                );
                                ui.label(
                                    RichText::new(elev_primary.to_ascii_uppercase())
                                        .monospace()
                                        .size(num_sz)
                                        .color(colours.text),
                                );
                                if let Some(alert) = &top_alert {
                                    danger_badge(ui, alert.badge_text(), colours);
                                }
                            },
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(theme::action("COPY", vec2(44.0, 24.0))).clicked() {
                                copy_clicked = true;
                            }
                            if ui.add(theme::action("FIRED", vec2(46.0, 24.0))).clicked() {
                                fired_clicked = true;
                            }
                        });
                    }
                    Err(_) => {
                        ui.label(
                            RichText::new(format!("T{active_num}"))
                                .family(semibold_family())
                                .size(11.0)
                                .color(colours.danger),
                        );
                        ui.label(
                            RichText::new("NO SHOT")
                                .monospace()
                                .size(16.0)
                                .color(colours.danger),
                        );
                    }
                }
            },
        );
        if copy_clicked {
            self.copy_call(ui.ctx());
        }
        if fired_clicked {
            self.fire_active_salvo(now_s, shots);
        }
    }

    pub(crate) fn readout(&mut self, ui: &mut Ui, shots: &[Shot]) {
        let colours = theme::palette(self.settings.dark);
        theme::section_header(ui, "FIRE SOLUTION", colours);
        self.dod_warnings(ui);
        self.park_ring_banner(ui);
        if let Some(shot) = shots.get(self.mission.active) {
            self.solution_card(ui, shot, true);
            self.sight_preview(ui, shot);
            if shot.solution.is_ok() {
                ui.add_space(4.0);
                let now_s = ui.input(|i| i.time);
                ui.horizontal(|ui| {
                    if ui
                        .add(theme::action("COPY CALL", vec2(92.0, 26.0)))
                        .on_hover_text("Ctrl+C")
                        .clicked()
                    {
                        self.copy_call(ui.ctx());
                    }
                    if ui
                        .add(theme::action("FIRED", vec2(66.0, 26.0)))
                        .on_hover_text("Start live Time-of-Flight splash countdown")
                        .clicked()
                    {
                        self.fire_active_salvo(now_s, shots);
                    }
                });
            }
            self.salvo_strip(ui, ui.input(|i| i.time));
        } else {
            let narrow = ui.ctx().content_rect().width() < MOBILE_WIDTH;
            let hint = match (self.mission.launcher.is_none(), narrow) {
                (true, true) => "Tap SHOOTER, then tap map",
                (true, false) => "Shift+click map to place shooter",
                (false, true) => "Tap TARGET, then tap map",
                (false, false) => "Click map to designate target",
            };
            ui.label(RichText::new(hint).color(colours.muted));
        }
        self.opening_flow_eta_card(ui);
    }

    fn opening_flow_eta_card(&self, ui: &mut Ui) {
        if !self.settings.flow_enabled {
            return;
        }
        let Some(target) = self.mission.active_target() else {
            return;
        };
        let colours = theme::palette(self.settings.dark);
        let layer = self.active_dod_layer();
        let dsm = self.map.as_ref().and_then(|m| m.dsm.as_ref());

        ui.add_space(6.0);
        Frame::NONE
            .fill(colours.inset)
            .stroke(Stroke::new(1.0, colours.hairline))
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("OPENING ROUTE ETA")
                            .family(semibold_family())
                            .size(11.0)
                            .color(colours.muted),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new("PR-derived estimate")
                                .size(10.0)
                                .color(colours.muted),
                        );
                    });
                });
                ui.add_space(3.0);

                for team in [DodTeam::Team1, DodTeam::Team2] {
                    if !crate::flow::team_enabled(self.settings.flow_teams, team) {
                        continue;
                    }
                    let team_name = crate::flow::team_label(team, layer);
                    let team_color = if team == DodTeam::Team1 {
                        colours.danger
                    } else {
                        colours.friendly
                    };
                    match self.flow.route_eta(
                        team,
                        self.settings.flow_mover,
                        target.at,
                        &self.movers,
                        dsm,
                    ) {
                        Ok((mover, route)) => {
                            let mover_label = flow_route_label(&self.movers, mover, &route);
                            let eta = format_mm_ss(route.eta_s);
                            let dist = format!("{:.0} m", route.distance_m);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(team_name)
                                        .family(semibold_family())
                                        .size(11.5)
                                        .color(team_color),
                                );
                                ui.label(
                                    RichText::new(mover_label)
                                        .size(11.5)
                                        .color(colours.text),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(
                                        RichText::new(format!("{eta} · {dist}"))
                                            .monospace()
                                            .size(12.0)
                                            .color(colours.text),
                                    );
                                });
                            });
                            if let Some(breakdown) = flow_route_breakdown(mover, &route) {
                                ui.horizontal(|ui| {
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(breakdown)
                                            .monospace()
                                            .size(10.0)
                                            .color(colours.muted),
                                    );
                                });
                            }
                        }
                        Err(reason) => {
                            let err_text = route_failure_text(
                                reason,
                                self.settings.flow_mover,
                                self.flow.domains(),
                            );
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(team_name)
                                        .family(semibold_family())
                                        .size(11.5)
                                        .color(team_color),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(
                                        RichText::new(err_text)
                                            .size(11.5)
                                            .color(colours.muted),
                                    );
                                });
                            });
                        }
                    }
                }
            });
    }

    pub(crate) fn salvo_strip(&mut self, ui: &mut Ui, now_s: f64) {
        if self.salvos.active().is_empty() {
            return;
        }
        let colours = theme::palette(self.settings.dark);
        let mut clear = false;
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| {
            for salvo in self.salvos.active() {
                let rem = salvo.remaining_s(now_s);
                let (bg, fg, text) = if rem <= 0.0 {
                    (
                        colours.inverted_bg,
                        colours.inverted_fg,
                        format!("{} SPLASH", salvo.label),
                    )
                } else if rem <= 5.0 {
                    // Flash crimson/white cleanly at 2 Hz under 5 seconds.
                    let pulse = ((rem * 4.0) as i32) % 2 == 0;
                    let bg = if pulse {
                        colours.danger_bg
                    } else {
                        colours.inverted_bg
                    };
                    let fg = if pulse {
                        colours.on_danger
                    } else {
                        colours.inverted_fg
                    };
                    (bg, fg, format!("{} IN {:.1}S", salvo.label, rem))
                } else {
                    (
                        colours.idle_fill,
                        colours.text,
                        format!("{} {:.1}S", salvo.label, rem),
                    )
                };
                let chip = Frame::NONE
                    .fill(bg)
                    .stroke(Stroke::new(1.0, colours.hairline))
                    .inner_margin(Margin::symmetric(6, 3))
                    .show(ui, |ui| {
                        ui.label(RichText::new(text).monospace().size(12.0).color(fg));
                    });
                // 2px remaining-TOF progress bar riding the existing 100ms salvo repaint.
                if rem > 0.0 && salvo.tof_s > 0.0 {
                    let frac = (rem / salvo.tof_s).clamp(0.0, 1.0) as f32;
                    let r = chip.response.rect;
                    let bar = eframe::egui::Rect::from_min_max(
                        eframe::egui::pos2(r.left() + 1.0, r.bottom() - 2.0),
                        eframe::egui::pos2(r.left() + 1.0 + (r.width() - 2.0) * frac, r.bottom()),
                    );
                    ui.painter()
                        .rect_filled(bar, 0.0, fg.gamma_multiply(0.85));
                }
            }
            if ui.add(theme::action("×", vec2(22.0, 22.0))).clicked() {
                clear = true;
            }
        });
        if clear {
            self.salvos.clear();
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
        self.dod_warnings(ui);
        match shots.get(self.mission.active) {
            Some(shot) => self.solution_card(ui, shot, false),
            None => {
                ui.weak("Set shooter and target in full view");
            }
        }
    }

    /// Permanent top live firing-solution bar for narrow (`< 720 pt`) screens.
    pub(crate) fn mobile_readout_bar(&mut self, ui: &mut Ui, shots: &[Shot]) {
        let colours = theme::palette(self.settings.dark);
        let active_shot = shots.get(self.mission.active);
        let top_alert = self.top_alert(active_shot);
        let launcher_dod = self.launcher_dod();
        let target_dod = self.active_target_dod();
        let weapon_badge = match self.active_weapon_availability() {
            WeaponAvailability::Available => None,
            WeaponAvailability::Unavailable { short_badge, .. } => Some(short_badge),
        };
        // Safety warnings (NO SHOT, DOD, TRAVERSE, BLOCKED, OBS, WEAPON UNAVAIL)
        // always take precedence over PARK RING driver cues.
        if self.settings.park_ring && top_alert.is_none() {
            if let (Some(delta), Some(you), Some(target)) = (
                self.parking_delta(),
                self.mission.launcher,
                self.mission.active_target(),
            ) {
                let az = calculate_azimuth(you.x, you.y, target.at.x, target.at.y);
                let locked = self
                    .park_ring_cache
                    .as_ref()
                    .map(|c| c.locked_label.clone())
                    .unwrap_or_else(|| self.park_ring_locked_angle().1);
                let (cue, col) =
                    driver_cue_text(&locked, &delta, self.weapon().follows_chassis(), colours);
                ui.allocate_ui_with_layout(
                    vec2(ui.available_width(), 36.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.label(
                            RichText::new(format!("{az:.1}°"))
                                .monospace()
                                .size(19.0)
                                .color(colours.text),
                        );
                        ui.add(
                            Label::new(
                                RichText::new(cue)
                                    .family(semibold_family())
                                    .size(12.0)
                                    .color(col),
                            )
                            .truncate(),
                        );
                    },
                );
                self.salvo_strip(ui, ui.input(|i| i.time));
                return;
            }
        }
        let Some(shot) = active_shot else {
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 36.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    let badge = launcher_dod
                        .map(|team| format!("IN {} DOD", team.short_label()))
                        .or_else(|| {
                            target_dod.map(|team| format!("TGT {} DOD", team.short_label()))
                        })
                        .or_else(|| weapon_badge.map(str::to_owned));
                    if let Some(text) = badge {
                        danger_badge(ui, &text, colours);
                    }
                    let hint = if self.mission.launcher.is_none() {
                        "SELECT SHOOTER → TAP MAP"
                    } else {
                        "TAP TARGET ON MAP OR KEYPAD"
                    };
                    ui.add(
                        Label::new(
                            RichText::new(hint)
                                .family(semibold_family())
                                .size(11.0)
                                .color(colours.muted),
                        )
                        .truncate(),
                    );
                },
            );
            self.salvo_strip(ui, ui.input(|i| i.time));
            return;
        };

        let target_stepper = |ui: &mut Ui, active: usize, count: usize| -> isize {
            let mut dir = 0;
            if ui.add(theme::action("<", vec2(16.0, 26.0))).clicked() {
                dir = -1;
            }
            ui.label(
                RichText::new(format!("T{}/{}", active + 1, count))
                    .monospace()
                    .size(10.0)
                    .color(colours.muted),
            );
            if ui.add(theme::action(">", vec2(16.0, 26.0))).clicked() {
                dir = 1;
            }
            dir
        };
        let active_idx = self.mission.active;
        let mut copy_clicked = false;
        let mut fired_clicked = false;
        let mut cycle_dir: isize = 0;
        let target_count = self.mission.targets.len();
        let show_stepper = target_count > 1;
        let now_s = ui.input(|i| i.time);
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 36.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                match &shot.solution {
                    Ok(solution) => {
                        let (elev_primary, elev_secondary) = elevation_text(self.weapon(), solution);
                        let badge = top_alert.as_ref().map(TopAlert::badge_text);
                        let avail_w = ui.available_width();
                        let btns_w = 44.0 + 46.0 + 2.0 * ui.spacing().item_spacing.x;
                        let left_w = (avail_w - btns_w).max(0.0);
                        let min_for_sol = if badge.is_some() { 205.0 } else { 145.0 };
                        // Show inline stepper only when it cannot clip azimuth, elevation, or badges.
                        let stepper_w = if show_stepper && (left_w - 84.0) >= min_for_sol {
                            84.0
                        } else {
                            0.0
                        };
                        let content_w = (left_w - stepper_w).max(0.0);
                        let show_distance = if badge.is_some() {
                            content_w >= 270.0
                        } else {
                            content_w >= 210.0
                        };
                        let hero_sz = if (badge.is_some() || stepper_w > 0.0) && content_w < 220.0 {
                            16.0
                        } else {
                            18.0
                        };
                        ui.allocate_ui_with_layout(
                            vec2(left_w, 36.0),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
                                if stepper_w > 0.0 {
                                    cycle_dir = target_stepper(ui, active_idx, target_count);
                                }
                                ui.label(
                                    RichText::new(format!("{:.1}°", solution.azimuth_deg))
                                        .monospace()
                                        .size(hero_sz)
                                        .color(colours.text),
                                );
                                ui.label(
                                    RichText::new(elev_primary.to_ascii_uppercase())
                                        .monospace()
                                        .size(hero_sz)
                                        .color(colours.text),
                                );
                                if badge.is_none() && content_w >= 260.0 {
                                    ui.label(
                                        RichText::new(elev_secondary.to_ascii_uppercase())
                                            .monospace()
                                            .size(11.0)
                                            .color(colours.muted),
                                    );
                                }
                                if show_distance {
                                    ui.label(
                                        RichText::new(format!("{:.0}M", solution.distance))
                                            .monospace()
                                            .size(11.0)
                                            .color(colours.muted),
                                    );
                                }
                                if let Some(label) = badge {
                                    danger_badge(ui, label, colours);
                                }
                            },
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if ui.add(theme::action("COPY", vec2(44.0, 36.0))).clicked() {
                                copy_clicked = true;
                            }
                            if ui.add(theme::action("FIRED", vec2(46.0, 36.0))).clicked() {
                                fired_clicked = true;
                            }
                        });
                    }
                    Err(error) => {
                        if show_stepper && ui.available_width() >= 320.0 {
                            cycle_dir = target_stepper(ui, active_idx, target_count);
                        }
                        ui.label(
                            RichText::new("NO SHOT")
                                .monospace()
                                .size(18.0)
                                .color(colours.danger),
                        );
                        let badge = if launcher_dod.is_some() {
                            Some("IN DOD")
                        } else if target_dod.is_some() {
                            Some("TGT DOD")
                        } else {
                            weapon_badge
                        };
                        if let Some(label) = badge {
                            danger_badge(ui, label, colours);
                        }
                        ui.add(
                            Label::new(
                                RichText::new(format!("· {}", compact_error(error)))
                                    .monospace()
                                    .size(12.0)
                                    .color(colours.muted),
                            )
                            .truncate(),
                        );
                    }
                }
            },
        );
        if cycle_dir != 0 {
            self.mission.cycle(cycle_dir);
        }
        if copy_clicked {
            self.copy_call(ui.ctx());
        }
        if fired_clicked {
            self.fire_active_salvo(now_s, shots);
        }
        self.salvo_strip(ui, now_s);
    }
}

/// Format an elapsed duration in seconds as `mm:ss` (`--:--` for invalid values).
pub(crate) fn format_mm_ss(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "--:--".to_owned();
    }
    let total = seconds.round() as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

/// Display label for a resolved Opening Flow route (`Boat→Foot`, `Transport Heli (LZ)`,
/// `<Class> (Amphib)`, or the mover profile label).
pub(crate) fn flow_route_label(
    movers: &MoversConfig,
    mover: MoverKind,
    route: &Route,
) -> String {
    if route.legs.len() >= 2 && route.transition.is_some() {
        "Boat→Foot".to_owned()
    } else if mover == MoverKind::Heli {
        match route.airframe_label.as_deref().map(str::trim) {
            Some(label) if !label.is_empty() => format!("{label} (LZ)"),
            _ => "Transport Heli (LZ)".to_owned(),
        }
    } else if route.amphibious {
        format!("{} (Amphib)", mover.label())
    } else {
        movers
            .by_kind(mover)
            .map(|p| p.label.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| mover.label())
            .to_owned()
    }
}

/// Compact phase timing breakdown (`warmup 43s + flight 51s + land 15s` or
/// `board 10s + drive 95s`) for the `OPENING ROUTE ETA` card.
fn flow_route_breakdown(mover: MoverKind, route: &Route) -> Option<String> {
    let startup = route.startup_s.max(0.0).round() as u64;
    let transit = route.transit_s().max(0.0).round() as u64;
    let disembark = route.disembark_s.max(0.0).round() as u64;
    if startup == 0 && disembark == 0 {
        return None;
    }
    if mover == MoverKind::Heli {
        Some(format!(
            "warmup {startup}s + flight {transit}s + land {disembark}s"
        ))
    } else if route.legs.len() >= 2 && route.transition.is_some() {
        Some(format!(
            "board {startup}s + transit {transit}s + beach {disembark}s"
        ))
    } else if disembark > 0 {
        Some(format!(
            "board {startup}s + transit {transit}s + land {disembark}s"
        ))
    } else {
        Some(format!("board {startup}s + drive {transit}s"))
    }
}

fn route_failure_text(
    failure: RouteFailure,
    flow_mover: Option<MoverKind>,
    domains: crate::flow::FlowDomains,
) -> &'static str {
    match failure {
        RouteFailure::OutOfBounds => "Out of bounds",
        RouteFailure::StartBlocked => "No valid start",
        RouteFailure::GoalBlocked => {
            if flow_mover == Some(MoverKind::Heli) || domains.air_only() {
                "No clear LZ"
            } else {
                "Target blocked"
            }
        }
        RouteFailure::NoPath => "No path",
        RouteFailure::BeyondHorizon => "Beyond 7m30s horizon",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::FlowDomains;
    use pr_core::{RouteLeg, RouteLegKind};

    fn dummy_route(legs: Vec<RouteLeg>, transition: Option<Vec2>, amphibious: bool) -> Route {
        Route {
            polyline: Vec::new(),
            distance_m: 100.0,
            eta_s: 30.0,
            startup_s: 0.0,
            disembark_s: 0.0,
            source_index: Some(0),
            legs,
            transition,
            amphibious,
            airframe_label: None,
        }
    }

    #[test]
    fn flow_route_breakdown_formats_ground_heli_and_boat_phases() {
        let mut foot = dummy_route(Vec::new(), None, false);
        foot.eta_s = 60.0;
        assert_eq!(flow_route_breakdown(MoverKind::Foot, &foot), None);

        let mut truck = dummy_route(Vec::new(), None, false);
        truck.startup_s = 10.0;
        truck.eta_s = 105.2;
        assert_eq!(
            flow_route_breakdown(MoverKind::Truck, &truck).as_deref(),
            Some("board 10s + drive 95s")
        );

        let mut heli = dummy_route(Vec::new(), None, false);
        heli.startup_s = 43.1;
        heli.disembark_s = 15.0;
        heli.eta_s = 109.3;
        assert_eq!(
            flow_route_breakdown(MoverKind::Heli, &heli).as_deref(),
            Some("warmup 43s + flight 51s + land 15s")
        );
    }

    #[test]
    fn flow_route_labels_cover_boat_foot_heli_and_amphib() {
        let movers = MoversConfig::load_default().expect("movers");
        let boat_foot = dummy_route(
            vec![
                RouteLeg {
                    kind: RouteLegKind::Sea,
                    points: vec![Vec2::new(0.0, 0.0), Vec2::new(50.0, 0.0)],
                    duration_s: 10.0,
                    distance_m: 50.0,
                },
                RouteLeg {
                    kind: RouteLegKind::Ground,
                    points: vec![Vec2::new(50.0, 0.0), Vec2::new(100.0, 0.0)],
                    duration_s: 20.0,
                    distance_m: 50.0,
                },
            ],
            Some(Vec2::new(50.0, 0.0)),
            false,
        );
        assert_eq!(flow_route_label(&movers, MoverKind::Boat, &boat_foot), "Boat→Foot");

        let heli = dummy_route(Vec::new(), None, false);
        assert_eq!(
            flow_route_label(&movers, MoverKind::Heli, &heli),
            "Transport Heli (LZ)"
        );

        let mut named_heli = dummy_route(Vec::new(), None, false);
        named_heli.airframe_label = Some("UH-60L".to_owned());
        assert_eq!(
            flow_route_label(&movers, MoverKind::Heli, &named_heli),
            "UH-60L (LZ)"
        );

        let mut blank_heli = dummy_route(Vec::new(), None, false);
        blank_heli.airframe_label = Some("   ".to_owned());
        assert_eq!(
            flow_route_label(&movers, MoverKind::Heli, &blank_heli),
            "Transport Heli (LZ)"
        );

        let amphib_apc = dummy_route(Vec::new(), None, true);
        assert_eq!(
            flow_route_label(&movers, MoverKind::ApcWheeled, &amphib_apc),
            "Wheeled APC (Amphib)"
        );

        let regular_apc = dummy_route(Vec::new(), None, false);
        assert_eq!(
            flow_route_label(&movers, MoverKind::ApcWheeled, &regular_apc),
            "Wheeled APC"
        );
    }

    #[test]
    fn route_failure_text_reports_no_clear_lz_for_heli_or_air_only() {
        let mixed = FlowDomains {
            land: true,
            sea: true,
            air: true,
        };
        let air_only = FlowDomains {
            land: false,
            sea: false,
            air: true,
        };
        assert_eq!(
            route_failure_text(RouteFailure::GoalBlocked, Some(MoverKind::Heli), mixed),
            "No clear LZ"
        );
        assert_eq!(
            route_failure_text(RouteFailure::GoalBlocked, None, air_only),
            "No clear LZ"
        );
        assert_eq!(
            route_failure_text(RouteFailure::GoalBlocked, None, mixed),
            "Target blocked"
        );
    }
}
