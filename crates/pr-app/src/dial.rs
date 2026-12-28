//! Procedural BF5 Sight & Elevation Preview widget (`egui::Painter`, zero textures).
//!
//! Automatically switches between PR:BF2's four verified sight models:
//! - [`SightMode::MortarDrum`]: vertical `BARREL ELEVATION` 6400-mil/degree drum + `DEFLECTION` tape.
//! - [`SightMode::LadderZero`]: horizon viewport + 3D ladder/leaf sight + discrete `RANGE` zero override.
//! - [`SightMode::OpticReticle`]: zoom-FOV-scaled 2D optic reticle vs. horizon/target/crest.
//! - [`SightMode::PodTimed`]: UB-32 Rocket Technical timed `Hold S -> Hold W`, roll warning, and 3rd-person pod profile.

use eframe::egui::{
    pos2, vec2, Align2, Color32, FontId, Frame, Margin, Painter, Pos2, Rect, RichText, Sense,
    Shape, Stroke, StrokeKind, Ui, Vec2,
};
use pr_core::{
    degrees_to_mils, solve_zero_aim, FiringSolution, PodTimedCue, SightMode, WeaponProfile,
    ZeroAimSolution,
};

use crate::app::CalcApp;
use crate::fire::Shot;
use crate::theme::{self, semibold_family, Palette};

/// Visible mil span above and below the mortar drum's center lubber line
/// (matches PR:BF2's `m252_elv_cir.dds` window: ~±130 mils).
pub const DRUM_HALF_SPAN_MILS: f64 = 130.0;

/// Map a mil value onto a vertical screen coordinate inside `rect`.
///
/// Matches PR:BF2's mortar drum: larger mil numbers appear **below** smaller
/// ones (e.g., `1200` above `1300` above `1400`), with `center_mil` anchored
/// dead-center on `rect.center().y`.
pub fn mil_to_y(rect: Rect, center_mil: f64, tick_mil: f64) -> f32 {
    let half_h = rect.height() * 0.5;
    rect.center().y + ((tick_mil - center_mil) / DRUM_HALF_SPAN_MILS) as f32 * half_h
}

/// Map a degree value onto the mortar drum using the 6400-mil scale (`75° == 1333.33 mil`).
pub fn deg_to_y(rect: Rect, center_mil: f64, deg: f64) -> f32 {
    mil_to_y(rect, center_mil, degrees_to_mils(deg))
}

/// Map an elevation angle (deg, positive up) into a horizon viewport centered on `center_deg`.
pub fn pitch_to_y(rect: Rect, center_deg: f64, half_fov_deg: f64, angle_deg: f64) -> f32 {
    let half_h = rect.height() * 0.5;
    let span = half_fov_deg.max(2.0);
    rect.center().y - ((angle_deg - center_deg) / span) as f32 * half_h
}

fn faded(color: Color32, alpha: u8) -> Color32 {
    let [r, g, b, _] = color.to_array();
    Color32::from_rgba_unmultiplied(r, g, b, alpha)
}

fn cardinal_label(deg_norm: i32) -> Option<&'static str> {
    match deg_norm.rem_euclid(360) {
        0 => Some("N"),
        45 => Some("NE"),
        90 => Some("E"),
        135 => Some("SE"),
        180 => Some("S"),
        225 => Some("SW"),
        270 => Some("W"),
        315 => Some("NW"),
        _ => None,
    }
}

/// Horizontal compass tape centered on `azimuth_deg`.
///
/// When `increase_left` is true, bearings increase to the left (`SW | 220° | 210° | 200°`),
/// matching PR:BF2's top mortar `DEFLECTION` dial; otherwise bearings increase to the
/// right (`330 | 345 | N | 15 | 30`), matching PR's bottom compass bar.
fn draw_compass_tape(
    painter: &Painter,
    rect: Rect,
    azimuth_deg: f64,
    half_span_deg: f64,
    increase_left: bool,
    blocked: bool,
    colours: &Palette,
) {
    painter.rect_filled(rect, 0.0, colours.background);
    let clip = painter.with_clip_rect(rect);
    let px_per_deg = (rect.width() * 0.5) / half_span_deg as f32;
    let center_x = rect.center().x;
    let dir = if increase_left { -1.0_f32 } else { 1.0_f32 };
    let tick_base = rect.bottom() - 2.0;

    let min_deg = (azimuth_deg - half_span_deg - 1.0).floor() as i32;
    let max_deg = (azimuth_deg + half_span_deg + 1.0).ceil() as i32;
    let major_step = if half_span_deg <= 25.0 { 10 } else { 15 };

    for d in min_deg..=max_deg {
        let delta = (f64::from(d) - azimuth_deg) as f32;
        let x = center_x + dir * delta * px_per_deg;
        if x < rect.left() - 12.0 || x > rect.right() + 12.0 {
            continue;
        }
        let norm = d.rem_euclid(360);
        let is_cardinal = cardinal_label(norm).is_some();
        let is_major = norm % major_step == 0;
        let is_mid = norm % 5 == 0;
        let len = if is_cardinal || is_major {
            7.0
        } else if is_mid {
            5.0
        } else {
            3.0
        };
        let alpha = if is_cardinal || is_major {
            210
        } else if is_mid {
            135
        } else {
            75
        };
        clip.line_segment(
            [pos2(x, tick_base - len), pos2(x, tick_base)],
            Stroke::new(1.0, faded(colours.text, alpha)),
        );
        if let Some(card) = cardinal_label(norm) {
            clip.text(
                pos2(x, rect.top() + 3.0),
                Align2::CENTER_TOP,
                card,
                FontId::new(11.0, semibold_family()),
                colours.text,
            );
        } else if is_major {
            clip.text(
                pos2(x, rect.top() + 3.5),
                Align2::CENTER_TOP,
                format!("{norm}°"),
                FontId::monospace(10.0),
                colours.muted,
            );
        }
    }

    // Subtle left/right recess edge vignette.
    for (i, alpha) in [(0, 170u8), (1, 95), (2, 40)] {
        let band = 8.0;
        let left_r = Rect::from_min_max(
            pos2(rect.left() + i as f32 * band, rect.top()),
            pos2(rect.left() + (i + 1) as f32 * band, rect.bottom()),
        );
        let right_r = Rect::from_min_max(
            pos2(rect.right() - (i + 1) as f32 * band, rect.top()),
            pos2(rect.right() - i as f32 * band, rect.bottom()),
        );
        clip.rect_filled(left_r, 0.0, faded(colours.background, alpha));
        clip.rect_filled(right_r, 0.0, faded(colours.background, alpha));
    }

    // Center index lubber tick.
    let index_color = if blocked { colours.danger } else { colours.text };
    clip.line_segment(
        [pos2(center_x, rect.top()), pos2(center_x, rect.bottom())],
        Stroke::new(1.5, faded(index_color, 210)),
    );
    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, colours.hairline),
        StrokeKind::Inside,
    );
}

/// Mechanical tick damping state for the mortar drum and deflection tape.
/// Hero 32pt numerals and numeric labels always read exact 0ms un-damped values.
#[derive(Default)]
pub(crate) struct DialAnim {
    weapon_id: String,
    display_mil: Option<f64>,
    display_az_deg: Option<f64>,
    last_time_s: f64,
}

impl DialAnim {
    /// Update and return `(tick_center_mil, tick_azimuth_deg)` for painting ticks only.
    fn step(
        &mut self,
        ctx: &eframe::egui::Context,
        weapon_id: &str,
        target_mil: f64,
        target_az_deg: f64,
        invalid: bool,
        anim_time_s: f32,
    ) -> (f64, f64) {
        let now_s = ctx.input(|i| i.time);
        if invalid || anim_time_s <= 0.0 || !target_mil.is_finite() || !target_az_deg.is_finite() {
            self.weapon_id.clear();
            self.display_mil = None;
            self.display_az_deg = None;
            self.last_time_s = now_s;
            return (target_mil, target_az_deg);
        }
        let dt = now_s - self.last_time_s;
        let same_weapon = self.weapon_id == weapon_id;
        let (Some(cur_mil), Some(cur_az)) = (self.display_mil, self.display_az_deg) else {
            weapon_id.clone_into(&mut self.weapon_id);
            self.display_mil = Some(target_mil);
            self.display_az_deg = Some(target_az_deg);
            self.last_time_s = now_s;
            return (target_mil, target_az_deg);
        };
        let d_mil = target_mil - cur_mil;
        let d_az = (target_az_deg - cur_az + 540.0).rem_euclid(360.0) - 180.0;
        if !same_weapon || d_mil.abs() > 400.0 {
            weapon_id.clone_into(&mut self.weapon_id);
            self.display_mil = Some(target_mil);
            self.display_az_deg = Some(target_az_deg);
            self.last_time_s = now_s;
            return (target_mil, target_az_deg);
        }
        if d_mil.abs() < 0.15 && d_az.abs() < 0.05 {
            self.display_mil = Some(target_mil);
            self.display_az_deg = Some(target_az_deg);
            self.last_time_s = now_s;
            return (target_mil, target_az_deg);
        }
        // Clamp dt so a single spotter nudge after idle still glides smoothly over ~140ms
        // instead of snapping instantaneously when dt > 250ms.
        let step_dt = dt.clamp(1.0 / 120.0, 1.0 / 30.0);
        let alpha = 1.0 - (-step_dt / 0.045).exp();
        let next_mil = cur_mil + d_mil * alpha;
        let next_az = (cur_az + d_az * alpha).rem_euclid(360.0);
        self.last_time_s = now_s;
        if (target_mil - next_mil).abs() < 0.15
            && ((target_az_deg - next_az + 540.0).rem_euclid(360.0) - 180.0).abs() < 0.05
        {
            self.display_mil = Some(target_mil);
            self.display_az_deg = Some(target_az_deg);
            (target_mil, target_az_deg)
        } else {
            self.display_mil = Some(next_mil);
            self.display_az_deg = Some(next_az);
            ctx.request_repaint();
            (next_mil, next_az)
        }
    }
}

/// PR:BF2 `BARREL ELEVATION` vertical 6400-mil / degree drum + top `DEFLECTION` strip.
fn draw_mortar_drum(
    ui: &mut Ui,
    weapon: &WeaponProfile,
    shot: &Shot,
    dial_anim: &mut DialAnim,
    colours: &Palette,
) {
    let (center_mil, azimuth_deg, invalid, blocked) = match &shot.solution {
        Ok(sol) => (
            sol.elevation_mils,
            sol.azimuth_deg,
            false,
            sol.collision.is_some() || shot.obstacle.is_some_and(|o| !o.clears),
        ),
        Err(_) => (
            degrees_to_mils(0.5 * (weapon.min_elev_deg + weapon.max_elev_deg)),
            0.0,
            true,
            true,
        ),
    };
    let anim_time_s = ui.style().animation_time;
    let (tick_mil, tick_az) = dial_anim.step(
        ui.ctx(),
        &weapon.id,
        center_mil,
        azimuth_deg,
        invalid,
        anim_time_s,
    );

    let width = ui.available_width().max(180.0);

    // 1. Companion DEFLECTION dial above the barrel elevation drum (matches PR mortar HUD).
    if !invalid {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("DEFLECTION")
                    .family(semibold_family())
                    .size(10.0)
                    .color(colours.muted),
            );
            ui.label(
                RichText::new(format!("{azimuth_deg:.1}°"))
                    .monospace()
                    .size(11.0)
                    .color(colours.text),
            );
        });
        let (tape_rect, _) = ui.allocate_exact_size(vec2(width, 24.0), Sense::hover());
        draw_compass_tape(
            ui.painter(),
            tape_rect,
            tick_az,
            22.0,
            true,
            blocked,
            colours,
        );
        ui.add_space(4.0);
    }

    // 2. Vertical BARREL ELEVATION dual-scale drum.
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("BARREL ELEVATION")
                .family(semibold_family())
                .size(10.0)
                .color(colours.muted),
        );
        let readout = if invalid {
            "OUT OF RANGE".to_owned()
        } else {
            format!(
                "{center_mil:.0} MIL  /  {:.1}°",
                shot.solution
                    .as_ref()
                    .map_or(0.0, |s| s.elevation_degrees)
            )
        };
        ui.label(
            RichText::new(readout)
                .monospace()
                .size(11.0)
                .color(if invalid || blocked {
                    colours.danger
                } else {
                    colours.text
                }),
        );
    });

    let (rect, _) = ui.allocate_exact_size(vec2(width, 96.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, colours.background);
    let clip = painter.with_clip_rect(rect);

    let min_stop_mil = degrees_to_mils(weapon.min_elev_deg);
    let max_stop_mil = degrees_to_mils(weapon.max_elev_deg);

    // Subtle crimson limit zones outside mechanical tube stops (45°..88.4°).
    let y_min_stop = mil_to_y(rect, tick_mil, min_stop_mil);
    if y_min_stop > rect.top() {
        let stop_zone = Rect::from_min_max(rect.min, pos2(rect.right(), y_min_stop.min(rect.bottom())));
        clip.rect_filled(stop_zone, 0.0, faded(colours.danger, 32));
        clip.line_segment(
            [pos2(rect.left(), y_min_stop), pos2(rect.right(), y_min_stop)],
            Stroke::new(1.0, faded(colours.danger, 175)),
        );
    }
    let y_max_stop = mil_to_y(rect, tick_mil, max_stop_mil);
    if y_max_stop < rect.bottom() {
        let stop_zone = Rect::from_min_max(pos2(rect.left(), y_max_stop.max(rect.top())), rect.max);
        clip.rect_filled(stop_zone, 0.0, faded(colours.danger, 32));
        clip.line_segment(
            [pos2(rect.left(), y_max_stop), pos2(rect.right(), y_max_stop)],
            Stroke::new(1.0, faded(colours.danger, 175)),
        );
    }

    let spine_x = rect.center().x + 4.0;
    let dim = if invalid { 0.50 } else { 1.0 };
    clip.line_segment(
        [pos2(spine_x, rect.top()), pos2(spine_x, rect.bottom())],
        Stroke::new(1.5, colours.text.gamma_multiply(0.85 * dim)),
    );

    // Left scale: Mils increasing downward (10-mil fine, 50-mil medium, 100-mil labeled major).
    let first_mil = (((tick_mil - DRUM_HALF_SPAN_MILS) / 10.0).floor() as i32 - 1) * 10;
    let last_mil = (((tick_mil + DRUM_HALF_SPAN_MILS) / 10.0).ceil() as i32 + 1) * 10;
    for m in (first_mil..=last_mil).step_by(10) {
        if !(0..=1600).contains(&m) {
            continue;
        }
        let y = mil_to_y(rect, tick_mil, f64::from(m));
        if y < rect.top() - 8.0 || y > rect.bottom() + 8.0 {
            continue;
        }
        let is_major = m % 100 == 0;
        let is_mid = m % 50 == 0;
        let len = if is_major {
            22.0
        } else if is_mid {
            14.0
        } else {
            7.0
        };
        let stroke_w = if is_major { 1.6 } else { 1.0 };
        let alpha = if is_major { 235 } else if is_mid { 175 } else { 110 };
        clip.line_segment(
            [pos2(spine_x - len, y), pos2(spine_x, y)],
            Stroke::new(stroke_w, faded(colours.text, alpha).gamma_multiply(dim)),
        );
        if is_major {
            clip.text(
                pos2(spine_x - len - 6.0, y),
                Align2::RIGHT_CENTER,
                format!("{m}"),
                FontId::monospace(14.0),
                colours.text.gamma_multiply(dim),
            );
        }
    }

    // Right scale: Degrees increasing downward, mathematically locked to 6400 mils.
    let first_deg = ((tick_mil - DRUM_HALF_SPAN_MILS) * 360.0 / 6400.0).floor() as i32 - 1;
    let last_deg = ((tick_mil + DRUM_HALF_SPAN_MILS) * 360.0 / 6400.0).ceil() as i32 + 1;
    for d in first_deg..=last_deg {
        if !(0..=90).contains(&d) {
            continue;
        }
        let y = deg_to_y(rect, tick_mil, f64::from(d));
        if y < rect.top() - 8.0 || y > rect.bottom() + 8.0 {
            continue;
        }
        let is_major = d % 5 == 0;
        let len = if is_major { 16.0 } else { 7.0 };
        let stroke_w = if is_major { 1.6 } else { 1.0 };
        let alpha = if is_major { 235 } else { 115 };
        clip.line_segment(
            [pos2(spine_x, y), pos2(spine_x + len, y)],
            Stroke::new(stroke_w, faded(colours.text, alpha).gamma_multiply(dim)),
        );
        if is_major {
            clip.text(
                pos2(spine_x + len + 6.0, y),
                Align2::LEFT_CENTER,
                format!("{d}°"),
                FontId::monospace(14.0),
                colours.text.gamma_multiply(dim),
            );
        }
    }

    // Subtle top/bottom vignette bands to evoke curved drum depth.
    let band = (rect.height() * 0.055).min(6.0);
    for (i, alpha) in [(0, 185u8), (1, 115), (2, 55), (3, 22)] {
        let top_r = Rect::from_min_max(
            pos2(rect.left(), rect.top() + i as f32 * band),
            pos2(rect.right(), rect.top() + (i + 1) as f32 * band),
        );
        let bot_r = Rect::from_min_max(
            pos2(rect.left(), rect.bottom() - (i + 1) as f32 * band),
            pos2(rect.right(), rect.bottom() - i as f32 * band),
        );
        clip.rect_filled(top_r, 0.0, faded(colours.background, alpha));
        clip.rect_filled(bot_r, 0.0, faded(colours.background, alpha));
    }

    // Fixed horizontal center index lubber line + left/right triangular notches.
    let cy = rect.center().y;
    let index_color = if invalid || blocked {
        colours.danger
    } else {
        colours.text
    };
    clip.line_segment(
        [pos2(rect.left(), cy), pos2(rect.right(), cy)],
        Stroke::new(1.5, index_color),
    );
    clip.add(Shape::convex_polygon(
        vec![
            pos2(rect.left(), cy - 4.5),
            pos2(rect.left() + 6.0, cy),
            pos2(rect.left(), cy + 4.5),
        ],
        index_color,
        Stroke::NONE,
    ));
    clip.add(Shape::convex_polygon(
        vec![
            pos2(rect.right(), cy - 4.5),
            pos2(rect.right() - 6.0, cy),
            pos2(rect.right(), cy + 4.5),
        ],
        index_color,
        Stroke::NONE,
    ));

    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, colours.hairline),
        StrokeKind::Inside,
    );
    if invalid {
        let galley = clip.layout_no_wrap(
            "OUT OF RANGE".to_owned(),
            FontId::new(11.0, semibold_family()),
            colours.on_danger,
        );
        let badge = Rect::from_center_size(rect.center(), galley.size() + vec2(12.0, 6.0));
        clip.rect_filled(badge, 0.0, colours.danger_bg);
        clip.galley(badge.center() - galley.size() * 0.5, galley, colours.on_danger);
    }
}

fn aim_cue_text(weapon: &WeaponProfile, aim: &ZeroAimSolution, los_clear: bool) -> (String, bool) {
    if weapon.is_guided() {
        let dir = if aim.aim_above_horizon_deg >= 0.0 {
            "ABOVE"
        } else {
            "BELOW"
        };
        let cue = if aim.aim_above_horizon_deg.abs() < 0.15 {
            "HOLD LEVEL ON HORIZON".to_owned()
        } else {
            format!(
                "HOLD {:.1}° ({:.0} MIL) {dir} HORIZON",
                aim.aim_above_horizon_deg.abs(),
                degrees_to_mils(aim.aim_above_horizon_deg.abs())
            )
        };
        return (cue, los_clear);
    }

    if los_clear && aim.aim_above_target_deg.abs() <= 0.35 {
        return ("AIM ON TARGET".to_owned(), true);
    }
    if aim.aim_above_horizon_deg.abs() <= 0.35 {
        return ("HOLD ON HORIZON".to_owned(), true);
    }
    if los_clear {
        let dir = if aim.aim_above_target_deg >= 0.0 {
            "OVER"
        } else {
            "UNDER"
        };
        (
            format!(
                "HOLD {:.1}° {dir} TGT ({:+.1}° HORIZ)",
                aim.aim_above_target_deg.abs(),
                aim.aim_above_horizon_deg
            ),
            false,
        )
    } else {
        let dir = if aim.aim_above_horizon_deg >= 0.0 {
            "ABOVE"
        } else {
            "BELOW"
        };
        (
            format!("HOLD {:.1}° {dir} HORIZON", aim.aim_above_horizon_deg.abs()),
            false,
        )
    }
}

/// Horizon & Sight Picture preview for `LadderZero` (Mk 19 RHIB/HMMWV/Land Rover, UGLs)
/// and `OpticReticle` (Fennek, Stryker, AAVP-7A1, BMP-2M, SACLOS ATGMs).
fn draw_horizon_sight(
    ui: &mut Ui,
    weapon: &WeaponProfile,
    solution: &FiringSolution,
    shot: &Shot,
    base_gravity: f64,
    manual_zero_m: &mut Option<u32>,
    colours: &Palette,
) {
    let steps = weapon.zero_steps();
    let aim = solve_zero_aim(weapon, base_gravity, solution, shot.los, *manual_zero_m);
    let los_clear = if weapon.is_guided() {
        solution.collision.is_none()
    } else {
        shot.los.exposed
    };
    let blocked = solution.collision.is_some() || shot.obstacle.is_some_and(|o| !o.clears);

    // 1. Header with SET RANGE + optional - / AUTO / + manual zeroing override.
    if !steps.is_empty() {
        let active_z = aim.zero_m.unwrap_or(steps[0]);
        let idx = steps.iter().position(|&z| z == active_z).unwrap_or(0);
        ui.horizontal(|ui| {
            let prefix = if weapon.zero_step_m.is_some() {
                format!("RANGE: {active_z:04}")
            } else {
                format!("SIGHT: {active_z}M")
            };
            ui.label(
                RichText::new(prefix)
                    .monospace()
                    .size(12.0)
                    .color(colours.text),
            );
            if let Some(clicks) = aim.clicks_from_default {
                if clicks != 0 {
                    let step = weapon.zero_step_m.unwrap_or(100);
                    ui.label(
                        RichText::new(format!("({clicks:+}×{step}M)"))
                            .monospace()
                            .size(10.0)
                            .color(colours.muted),
                    );
                }
            }
            ui.with_layout(eframe::egui::Layout::right_to_left(eframe::egui::Align::Center), |ui| {
                if ui
                    .add_enabled(idx + 1 < steps.len(), theme::action("+", vec2(22.0, 20.0)))
                    .clicked()
                {
                    *manual_zero_m = Some(steps[idx + 1]);
                }
                if ui
                    .add(theme::tile(aim.is_auto, "AUTO", colours, vec2(40.0, 20.0)))
                    .clicked()
                {
                    *manual_zero_m = None;
                }
                if ui
                    .add_enabled(idx > 0, theme::action("-", vec2(22.0, 20.0)))
                    .clicked()
                {
                    *manual_zero_m = Some(steps[idx - 1]);
                }
            });
        });
    } else {
        let mode_title = if weapon.is_guided() {
            "ATGM SIGHTLINE"
        } else if weapon.sight_mode == SightMode::OpticReticle {
            "OPTIC HOLD-OVER"
        } else {
            "FIXED SIGHT"
        };
        ui.label(
            RichText::new(mode_title)
                .family(semibold_family())
                .size(10.0)
                .color(colours.muted),
        );
    }

    let (cue, on_mark) = aim_cue_text(weapon, &aim, los_clear);
    let cue_color = if blocked {
        colours.danger
    } else if on_mark {
        colours.friendly
    } else {
        colours.text
    };
    ui.label(
        RichText::new(cue)
            .family(semibold_family())
            .size(11.0)
            .color(cue_color),
    );

    // 2. Horizon viewport scaled to weapon's verified ADS vertical FOV.
    let width = ui.available_width().max(180.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 100.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, colours.background);
    let clip = painter.with_clip_rect(rect);

    let max_needed = aim
        .aim_above_horizon_deg
        .abs()
        .max(aim.target_los_deg.abs())
        .max(aim.crest_angle_deg.map_or(0.0, f64::abs));
    let half_fov = (weapon.ads_fov_deg * 0.5).max(5.0).max(max_needed * 1.32);
    let center_deg = 0.0;

    // Sky vs. ground split at HORIZON 0°.
    let y_horizon = pitch_to_y(rect, center_deg, half_fov, 0.0);
    if y_horizon < rect.bottom() {
        let ground_rect = Rect::from_min_max(
            pos2(rect.left(), y_horizon.max(rect.top())),
            rect.max,
        );
        clip.rect_filled(ground_rect, 0.0, faded(colours.text, 14));
    }
    if (rect.top()..=rect.bottom()).contains(&y_horizon) {
        clip.line_segment(
            [pos2(rect.left(), y_horizon), pos2(rect.right(), y_horizon)],
            Stroke::new(1.0, faded(colours.text, 115)),
        );
        clip.text(
            pos2(rect.left() + 4.0, y_horizon - 2.0),
            Align2::LEFT_BOTTOM,
            "HORIZON 0°",
            FontId::monospace(9.5),
            colours.muted,
        );
    }

    // Right-edge angular pitch ticks.
    let tick_step = if half_fov <= 10.0 {
        2
    } else if half_fov <= 25.0 {
        5
    } else {
        10
    };
    let max_tick = (half_fov.ceil() as i32 / tick_step) * tick_step;
    for d in (-max_tick..=max_tick).step_by(tick_step as usize) {
        if d == 0 {
            continue;
        }
        let y = pitch_to_y(rect, center_deg, half_fov, f64::from(d));
        if y < rect.top() + 8.0 || y > rect.bottom() - 8.0 {
            continue;
        }
        clip.line_segment(
            [pos2(rect.right() - 7.0, y), pos2(rect.right(), y)],
            Stroke::new(1.0, faded(colours.text, 110)),
        );
        clip.text(
            pos2(rect.right() - 10.0, y),
            Align2::RIGHT_CENTER,
            format!("{d:+}°"),
            FontId::monospace(9.5),
            colours.muted,
        );
    }

    // Blocking terrain crest band (indirect fire over ridge) OR crimson target diamond (LOS clear).
    let cx = rect.center().x;
    if let Some(crest_deg) = aim.crest_angle_deg {
        let y_crest = pitch_to_y(rect, center_deg, half_fov, crest_deg)
            .clamp(rect.top() + 4.0, rect.bottom() - 4.0);
        let crest_band = Rect::from_min_max(pos2(rect.left(), y_crest), rect.max);
        clip.rect_filled(crest_band, 0.0, faded(colours.muted, 24));
        clip.line_segment(
            [pos2(rect.left(), y_crest), pos2(rect.right(), y_crest)],
            Stroke::new(1.0, faded(colours.muted, 175)),
        );
        let near_horizon = (y_crest - y_horizon).abs() < 12.0;
        let (ridge_pos, ridge_anchor) = if near_horizon {
            (pos2(rect.left() + 4.0, y_crest + 2.0), Align2::LEFT_TOP)
        } else {
            (pos2(rect.left() + 4.0, y_crest - 2.0), Align2::LEFT_BOTTOM)
        };
        let crest_prefix = match shot.los.crest_kind {
            Some(pr_core::CollisionKind::Building) => "BLDG",
            _ => "RIDGE",
        };
        clip.text(
            ridge_pos,
            ridge_anchor,
            format!("{crest_prefix} {crest_deg:+.1}°"),
            FontId::monospace(9.5),
            colours.muted,
        );
    } else if los_clear {
        let y_tgt = pitch_to_y(rect, center_deg, half_fov, aim.target_los_deg);
        let r = 4.5_f32;
        let diamond = vec![
            pos2(cx, y_tgt - r),
            pos2(cx + r, y_tgt),
            pos2(cx, y_tgt + r),
            pos2(cx - r, y_tgt),
        ];
        clip.add(Shape::closed_line(diamond, Stroke::new(1.5, colours.danger)));
        clip.circle_filled(pos2(cx, y_tgt), 1.5, colours.danger);
    }

    // Weapon-matched sight overlay centered at y(aim_above_horizon_deg).
    let y_aim = pitch_to_y(rect, center_deg, half_fov, aim.aim_above_horizon_deg);
    let sight_color = if blocked { colours.danger } else { colours.text };
    match weapon.sight_mode {
        SightMode::LadderZero => {
            // Crisp rectangular ladder frame + sliding range bar + front post bead.
            let frame_w = 34.0_f32;
            let frame_h = 54.0_f32;
            let frame = Rect::from_center_size(pos2(cx, y_aim - 10.0), vec2(frame_w, frame_h));
            clip.rect_stroke(frame, 0.0, Stroke::new(2.0, faded(sight_color, 185)), StrokeKind::Middle);
            // Notch ticks along the right ladder rail (like Mk 19 RHIB leaf sight).
            for step in 1..=6 {
                let ny = frame.top() + (step as f32 / 7.0) * frame.height();
                clip.line_segment(
                    [pos2(frame.right() - 5.0, ny), pos2(frame.right(), ny)],
                    Stroke::new(1.0, faded(sight_color, 150)),
                );
            }
            // Sliding range crossbar right on y_aim.
            clip.line_segment(
                [pos2(frame.left() - 6.0, y_aim), pos2(frame.right() + 6.0, y_aim)],
                Stroke::new(2.0, sight_color),
            );
            // Front sight post rising to the exact aim dot.
            clip.line_segment(
                [pos2(cx, y_aim + 10.0), pos2(cx, y_aim)],
                Stroke::new(2.0, sight_color),
            );
            clip.circle_filled(pos2(cx, y_aim), 2.0, colours.friendly);
        }
        _ => {
            // 2D vehicle/ATGM stadia optic crosshair + corner frame brackets.
            let gap = 5.0_f32;
            let arm = 24.0_f32;
            let st = Stroke::new(1.5, sight_color);
            clip.line_segment([pos2(cx - arm, y_aim), pos2(cx - gap, y_aim)], st);
            clip.line_segment([pos2(cx + gap, y_aim), pos2(cx + arm, y_aim)], st);
            clip.line_segment([pos2(cx, y_aim - arm * 0.75), pos2(cx, y_aim - gap)], st);
            clip.line_segment([pos2(cx, y_aim + gap), pos2(cx, y_aim + arm * 0.75)], st);
            clip.circle_filled(pos2(cx, y_aim), 1.8, sight_color);
            // 1° stadia drop ticks below the crosshair.
            for deg_drop in 1..=3 {
                let ty = pitch_to_y(
                    rect,
                    center_deg,
                    half_fov,
                    aim.aim_above_horizon_deg - f64::from(deg_drop),
                );
                if ty <= rect.bottom() - 4.0 {
                    let hw = if deg_drop == 2 { 7.0 } else { 4.5 };
                    clip.line_segment(
                        [pos2(cx - hw, ty), pos2(cx + hw, ty)],
                        Stroke::new(1.0, faded(sight_color, 165)),
                    );
                }
            }
            // Corner CROWS/RWS framing brackets.
            let b = 8.0_f32;
            let m = 5.0_f32;
            let brk = Stroke::new(1.0, faded(colours.muted, 150));
            for (sx, sy, x0, y0) in [
                (1.0, 1.0, rect.left() + m, rect.top() + m),
                (-1.0, 1.0, rect.right() - m, rect.top() + m),
                (1.0, -1.0, rect.left() + m, rect.bottom() - m),
                (-1.0, -1.0, rect.right() - m, rect.bottom() - m),
            ] {
                clip.line_segment([pos2(x0, y0), pos2(x0 + sx * b, y0)], brk);
                clip.line_segment([pos2(x0, y0), pos2(x0, y0 + sy * b)], brk);
            }
        }
    }

    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, colours.hairline),
        StrokeKind::Inside,
    );

    // 3. Minimal bottom compass tape centered on firing azimuth.
    ui.add_space(3.0);
    let (tape_rect, _) = ui.allocate_exact_size(vec2(width, 24.0), Sense::hover());
    draw_compass_tape(
        ui.painter(),
        tape_rect,
        solution.azimuth_deg,
        35.0,
        false,
        blocked,
        colours,
    );
}

/// UB-32 Rocket Technical timed-aim cue + 3rd-person `C`-camera pod silhouette.
fn draw_pod_timed(
    ui: &mut Ui,
    weapon: &WeaponProfile,
    solution: &FiringSolution,
    pod: PodTimedCue,
    blocked: bool,
    colours: &Palette,
) {
    ui.label(
        RichText::new(format!(
            "TRUCK HDG {:.1}°  ·  TRAVERSE ±2°",
            solution.azimuth_deg
        ))
        .family(semibold_family())
        .size(10.0)
        .color(colours.muted),
    );
    Frame::NONE
        .fill(colours.idle_fill)
        .stroke(Stroke::new(1.0, colours.hairline))
        .inner_margin(Margin::symmetric(6, 4))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new(format!(
                    "HOLD S (TOP {:.0}°) -> HOLD W {:.2} S",
                    weapon.max_elev_deg, pod.hold_down_from_top_s
                ))
                .monospace()
                .size(12.0)
                .color(if blocked { colours.danger } else { colours.text }),
            );
            ui.label(
                RichText::new(format!(
                    "OR FROM {:.0}° STOP: HOLD S {:.2} S  (MOUNT {:.1}°)",
                    weapon.min_elev_deg, pod.hold_up_from_bottom_s, pod.mount_elev_deg
                ))
                .monospace()
                .size(10.0)
                .color(colours.muted),
            );
        });
    if pod.roll_warning {
        ui.label(
            RichText::new(format!(
                "ROLL {:+.1}°  |  SIDEWAYS SLOPE SKEWS SALVO",
                pod.roll_deg
            ))
            .family(semibold_family())
            .size(11.0)
            .color(colours.danger),
        );
    }
    if pod.ttl_fraction > 0.85 {
        ui.label(
            RichText::new(format!(
                "TTL {:.1} / {:.0} S  |  NEAR AIRBURST LIMIT",
                solution.time_of_flight, weapon.ttl_s
            ))
            .family(semibold_family())
            .size(11.0)
            .color(colours.danger),
        );
    }

    // Compact 3rd-person `C`-camera side silhouette (ground slope + pickup + pivoted UB-32 pod).
    let width = ui.available_width().max(180.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 84.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, colours.background);
    let clip = painter.with_clip_rect(rect);

    let pitch_rad = (pod.pitch_deg.clamp(-20.0, 20.0) as f32).to_radians();
    let (sp, cp) = pitch_rad.sin_cos();
    let pivot_base = pos2(rect.center().x - 6.0, rect.bottom() - 22.0);
    let rot = |dx: f32, dy: f32| -> Pos2 {
        // Vehicle local frame: +dx forward (right), +dy up.
        pos2(
            pivot_base.x + dx * cp - dy * sp,
            pivot_base.y - dx * sp - dy * cp,
        )
    };

    // Sloped ground plane.
    clip.line_segment(
        [rot(-120.0, -8.0), rot(120.0, -8.0)],
        Stroke::new(1.0, faded(colours.muted, 140)),
    );
    // Pickup chassis + cab silhouette.
    let hull = vec![
        rot(-34.0, 0.0),
        rot(34.0, 0.0),
        rot(34.0, 10.0),
        rot(18.0, 10.0),
        rot(12.0, 20.0),
        rot(-4.0, 20.0),
        rot(-4.0, 10.0),
        rot(-34.0, 10.0),
    ];
    clip.add(Shape::closed_line(hull, Stroke::new(1.5, colours.muted)));
    clip.circle_stroke(rot(-20.0, -2.0), 6.0, Stroke::new(1.5, colours.muted));
    clip.circle_stroke(rot(20.0, -2.0), 6.0, Stroke::new(1.5, colours.muted));

    // UB-32 pod pivot in truck bed + faint 3° / 30° mechanical stop rays.
    let pod_hinge = rot(-18.0, 15.0);
    for stop_deg in [weapon.min_elev_deg, weapon.max_elev_deg] {
        let a = ((stop_deg + pod.pitch_deg) as f32).to_radians();
        let tip = pod_hinge + Vec2::new(a.cos() * 44.0, -a.sin() * 44.0);
        clip.line_segment([pod_hinge, tip], Stroke::new(1.0, faded(colours.muted, 75)));
    }
    let world_rad = (solution.elevation_degrees as f32).to_radians();
    let dir = Vec2::new(world_rad.cos(), -world_rad.sin());
    let perp = Vec2::new(-dir.y, dir.x);
    let pod_color = if blocked { colours.danger } else { colours.text };
    let pod_box = vec![
        pod_hinge - dir * 10.0 - perp * 5.0,
        pod_hinge + dir * 24.0 - perp * 5.0,
        pod_hinge + dir * 24.0 + perp * 5.0,
        pod_hinge - dir * 10.0 + perp * 5.0,
    ];
    clip.add(Shape::convex_polygon(
        pod_box.clone(),
        faded(pod_color, 45),
        Stroke::new(1.5, pod_color),
    ));
    // Aim ray from pod nose.
    clip.line_segment(
        [pod_hinge + dir * 24.0, pod_hinge + dir * 72.0],
        Stroke::new(1.25, colours.friendly),
    );
    let clean_deg = |v: f64| if v.abs() < 0.05 { 0.0 } else { v };
    clip.text(
        rect.left_top() + vec2(5.0, 3.0),
        Align2::LEFT_TOP,
        format!(
            "POD {:.1}° (WORLD {:.1}°)",
            clean_deg(pod.mount_elev_deg),
            clean_deg(solution.elevation_degrees)
        ),
        FontId::monospace(10.0),
        colours.text,
    );
    clip.text(
        rect.right_top() + vec2(-5.0, 3.0),
        Align2::RIGHT_TOP,
        format!(
            "PITCH {:+.1}°  ROLL {:+.1}°",
            clean_deg(pod.pitch_deg),
            clean_deg(pod.roll_deg)
        ),
        FontId::monospace(9.5),
        if pod.roll_warning {
            colours.danger
        } else {
            colours.muted
        },
    );

    painter.rect_stroke(
        rect,
        0.0,
        Stroke::new(1.0, colours.hairline),
        StrokeKind::Inside,
    );

    ui.add_space(3.0);
    let (tape_rect, _) = ui.allocate_exact_size(vec2(width, 24.0), Sense::hover());
    draw_compass_tape(
        ui.painter(),
        tape_rect,
        solution.azimuth_deg,
        35.0,
        false,
        blocked,
        colours,
    );
}

impl CalcApp {
    /// Unified procedural Sight Preview matching the selected weapon's real PR:BF2 HUD.
    pub(crate) fn sight_preview(&mut self, ui: &mut Ui, shot: &Shot) {
        if !self.settings.sight_preview {
            return;
        }
        let weapon = self.weapon().clone();
        let base_gravity = self.setup().base_gravity();
        let colours = theme::palette(self.settings.dark);
        ui.add_space(4.0);
        match weapon.sight_mode {
            SightMode::MortarDrum => {
                draw_mortar_drum(ui, &weapon, shot, &mut self.dial_anim, colours);
            }
            SightMode::LadderZero | SightMode::OpticReticle => {
                if let Ok(solution) = &shot.solution {
                    draw_horizon_sight(
                        ui,
                        &weapon,
                        solution,
                        shot,
                        base_gravity,
                        &mut self.inputs.manual_zero_m,
                        colours,
                    );
                }
            }
            SightMode::PodTimed => {
                if let (Ok(solution), Some(pod)) = (&shot.solution, shot.pod) {
                    let blocked =
                        solution.collision.is_some() || shot.obstacle.is_some_and(|o| !o.clears);
                    draw_pod_timed(ui, &weapon, solution, pod, blocked, colours);
                }
            }
        }
    }
}
