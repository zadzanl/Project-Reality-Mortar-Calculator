//! BF5 smoked-glass elevation cross-section along the line of fire.

use eframe::egui::{
    pos2, Align2, Color32, CornerRadius, FontId, Mesh, Painter, Pos2, Rect, Sense, Shape, Stroke,
    StrokeKind, Ui, Vec2,
};
use pr_core::{
    CollisionKind, DirectLosCheck, FiringSolution, ObstacleCheck, TerrainCollision,
    TrajectoryPoint, WeaponCategory,
};

use crate::app::CalcApp;
use crate::contours::terrain_rgb;
use crate::fire::Shot;
use crate::settings::ProfileScale;
use crate::theme::{self, Palette};

struct ProfileView<'a> {
    solution: &'a FiringSolution,
    obstacle: Option<ObstacleCheck>,
    los: Option<DirectLosCheck>,
    category: WeaponCategory,
    elev_bounds: (f64, f64),
    water_level: Option<f64>,
    hover_pos: Option<Pos2>,
    dark: bool,
    scale: ProfileScale,
    colours: &'a Palette,
}

/// Maps distance along the shot and height to the strip.
struct Scale {
    rect: Rect,
    distance: f64,
    low: f64,
    high: f64,
    mode: ProfileScale,
    log_span: f64,
}

impl Scale {
    fn around(
        rect: Rect,
        profile: &[TrajectoryPoint],
        los: Option<DirectLosCheck>,
        mode: ProfileScale,
    ) -> Self {
        let heights = profile
            .iter()
            .flat_map(|p| [p.ground_z, p.ground_z + p.building_agl, p.arc_z])
            .chain(los.into_iter().flat_map(|l| [l.launcher_eye_z, l.target_eye_z]));
        let (mut low, mut high) = heights.filter(|z| z.is_finite()).fold(
            (f64::INFINITY, f64::NEG_INFINITY),
            |(low, high), z| (low.min(z), high.max(z)),
        );
        if !low.is_finite() || !high.is_finite() {
            low = 0.0;
            high = 20.0;
        }
        low -= 3.0;
        high = (high + 3.0).max(low + 20.0);
        let log_span = (high - low).ln_1p();
        Self {
            rect,
            distance: profile.last().map_or(1.0, |p| p.distance_m).max(1.0),
            low,
            high,
            mode,
            log_span,
        }
    }

    fn at(&self, distance: f64, height: f64) -> Pos2 {
        let x = distance / self.distance;
        let y = self.normalized_height(height);
        pos2(
            self.rect.left() + self.rect.width() * x as f32,
            self.rect.bottom() - self.rect.height() * y as f32,
        )
    }

    fn normalized_height(&self, height: f64) -> f64 {
        let span = self.high - self.low;
        if !height.is_finite() || !span.is_finite() || span <= 0.0 {
            return 0.0;
        }
        let relative = (height - self.low).max(0.0);
        let fraction = match self.mode {
            ProfileScale::Linear => relative / span,
            ProfileScale::ShiftedLog if self.log_span.is_finite() && self.log_span > 0.0 => {
                relative.ln_1p() / self.log_span
            }
            ProfileScale::ShiftedLog => return 0.0,
        };
        fraction.clamp(0.0, 1.0)
    }

    fn height_at_fraction(&self, fraction: f64) -> f64 {
        let fraction = fraction.clamp(0.0, 1.0);
        match self.mode {
            ProfileScale::Linear => self.low + fraction * (self.high - self.low),
            ProfileScale::ShiftedLog if self.log_span.is_finite() && self.log_span > 0.0 => {
                self.low + (fraction * self.log_span).exp_m1()
            }
            ProfileScale::ShiftedLog => self.low,
        }
    }
}

fn terrain_color(z: f64, elev_bounds: (f64, f64)) -> Option<Color32> {
    let span = elev_bounds.1 - elev_bounds.0;
    if !span.is_finite() || span < 1e-3 {
        return None;
    }
    let t = ((z - elev_bounds.0) / span) as f32;
    let [r, g, b] = terrain_rgb(t);
    Some(Color32::from_rgb(r, g, b))
}

fn ground_fill(
    scale: &Scale,
    profile: &[TrajectoryPoint],
    elev_bounds: (f64, f64),
    fallback: Color32,
) -> Mesh {
    let mut mesh = Mesh::default();
    let floor = scale.rect.bottom();
    for (index, point) in profile.iter().enumerate() {
        let top = scale.at(point.distance_m, point.ground_z);
        let (top_col, bottom_col) = match terrain_color(point.ground_z, elev_bounds) {
            Some(base) => (base.gamma_multiply(0.45), base.gamma_multiply(0.16)),
            None => (fallback.gamma_multiply(0.24), fallback.gamma_multiply(0.10)),
        };
        mesh.colored_vertex(top, top_col);
        mesh.colored_vertex(pos2(top.x, floor), bottom_col);
        if index > 0 {
            let last = index as u32 * 2 + 1;
            mesh.add_triangle(last - 3, last - 2, last - 1);
            mesh.add_triangle(last - 2, last, last - 1);
        }
    }
    mesh
}

fn sample_at_distance(profile: &[TrajectoryPoint], dist_m: f64) -> Option<TrajectoryPoint> {
    if profile.is_empty() {
        return None;
    }
    if profile.len() == 1 || dist_m <= profile[0].distance_m {
        return Some(profile[0]);
    }
    let last = *profile.last()?;
    if dist_m >= last.distance_m {
        return Some(last);
    }
    let hi = profile.partition_point(|p| p.distance_m < dist_m);
    let lo = hi.saturating_sub(1);
    let a = profile[lo];
    let b = profile[hi];
    let span = b.distance_m - a.distance_m;
    if !span.is_finite() || span <= 1e-9 {
        return Some(a);
    }
    let t = ((dist_m - a.distance_m) / span).clamp(0.0, 1.0);
    let building_agl = if t < 0.5 { a.building_agl } else { b.building_agl };
    Some(TrajectoryPoint {
        distance_m: a.distance_m + (b.distance_m - a.distance_m) * t,
        ground_z: a.ground_z + (b.ground_z - a.ground_z) * t,
        arc_z: a.arc_z + (b.arc_z - a.arc_z) * t,
        building_agl,
    })
}

fn diamond(centre: Pos2, r: f32) -> Vec<Pos2> {
    vec![
        centre + Vec2::new(0.0, -r),
        centre + Vec2::new(r, 0.0),
        centre + Vec2::new(0.0, r),
        centre + Vec2::new(-r, 0.0),
    ]
}

fn fmt_meters(meters: f64) -> String {
    let rounded = meters.round();
    format!("{:.0}m", if rounded == 0.0 { 0.0 } else { rounded })
}

/// Plot elevation for a collision marker (`X` and trajectory split).
/// Side-wall strikes clamp `hit.z` into `[hit.ground_z, hit.surface_z]`.
fn collision_plot_z(hit: TerrainCollision) -> f64 {
    match hit.kind {
        CollisionKind::Building => hit.z.clamp(hit.ground_z, hit.surface_z),
        CollisionKind::Terrain => hit.ground_z,
    }
}

/// Header status badge for all weapon categories in the 2D profile strip.
fn header_status(
    category: WeaponCategory,
    collision: Option<TerrainCollision>,
    los: Option<DirectLosCheck>,
    colours: &Palette,
) -> Option<(&'static str, Color32)> {
    let guided = category == WeaponCategory::Atgm;
    let emplacement = category == WeaponCategory::Emplacement;
    if guided {
        return Some(match collision {
            Some(hit) if hit.kind == CollisionKind::Building => {
                ("LOS BLOCKED · BLDG", colours.danger)
            }
            Some(_) => ("LOS BLOCKED", colours.danger),
            None => ("LOS CLEAR", colours.friendly),
        });
    }
    if let Some(hit) = collision {
        return Some(match hit.kind {
            CollisionKind::Building => ("BUILDING BLOCKED", colours.danger),
            CollisionKind::Terrain => ("TERRAIN BLOCKED", colours.danger),
        });
    }
    if emplacement {
        return Some(if los.is_some_and(|l| l.exposed) {
            ("LOS CLEAR · SNIPE", colours.friendly)
        } else {
            ("INDIRECT OVER CREST", colours.text)
        });
    }
    let los = los?;
    if los.exposed {
        Some(("EXPOSED LOS", colours.danger))
    } else {
        Some(("DEFILADE", colours.friendly))
    }
}

fn label(painter: &Painter, at: Pos2, anchor: Align2, text: String, colour: Color32) {
    painter.text(at, anchor, text, FontId::monospace(11.0), colour);
}

fn dashed_line(painter: &Painter, from: Pos2, to: Pos2, dash: f32, gap: f32, stroke: Stroke) {
    let delta = to - from;
    let total = delta.length();
    if total < 1.0 {
        return;
    }
    let dir = delta / total;
    let step = dash + gap;
    let mut dist = 0.0;
    while dist < total {
        let end = (dist + dash).min(total);
        painter.line_segment([from + dir * dist, from + dir * end], stroke);
        dist += step;
    }
}

fn dashed_polyline(
    painter: &Painter,
    points: impl IntoIterator<Item = Pos2>,
    dash: f32,
    gap: f32,
    stroke: Stroke,
) {
    let mut points = points.into_iter();
    let Some(mut previous) = points.next() else {
        return;
    };
    for current in points {
        dashed_line(painter, previous, current, dash, gap, stroke);
        previous = current;
    }
}

fn draw(painter: &Painter, rect: Rect, view: &ProfileView<'_>) {
    const HEADER_H: f32 = 16.0;
    const AXIS_LEFT_W: f32 = 42.0;
    const AXIS_BOTTOM_H: f32 = 14.0;
    let solution = view.solution;
    let obstacle = view.obstacle;
    let los = view.los;
    let category = view.category;
    let colours = view.colours;
    let guided = category == WeaponCategory::Atgm;
    let emplacement = category == WeaponCategory::Emplacement;
    let profile = &solution.profile;
    // Reserve header, Y-axis, and X-axis strips so labels never collide with the plot.
    let plot_left = (rect.left() + AXIS_LEFT_W).min(rect.right());
    let plot_top = (rect.top() + HEADER_H).min(rect.bottom());
    let plot_bottom = (rect.bottom() - AXIS_BOTTOM_H).max(plot_top);
    let plot_rect = Rect::from_min_max(pos2(plot_left, plot_top), pos2(rect.right(), plot_bottom));
    if plot_rect.width() < 2.0 || plot_rect.height() < 2.0 {
        return;
    }
    let scale = Scale::around(
        plot_rect,
        profile,
        (!guided).then_some(los).flatten(),
        view.scale,
    );

    // Subtle horizontal altitude gridlines and Y-axis altitude labels.
    let grid_stroke = Stroke::new(1.0, colours.hairline.gamma_multiply(0.55));
    let axis_font = FontId::monospace(10.0);
    for fraction in [0.0_f32, 0.5, 1.0] {
        let y = plot_rect.bottom() - plot_rect.height() * fraction;
        painter.line_segment([pos2(plot_rect.left(), y), pos2(plot_rect.right(), y)], grid_stroke);
        let z = scale.height_at_fraction(f64::from(fraction));
        let anchor = if fraction == 0.0 {
            Align2::RIGHT_BOTTOM
        } else if fraction == 1.0 {
            Align2::RIGHT_TOP
        } else {
            Align2::RIGHT_CENTER
        };
        painter.text(
            pos2(plot_rect.left() - 4.0, y),
            anchor,
            fmt_meters(z),
            axis_font.clone(),
            colours.muted,
        );
    }

    // X-axis distance ticks & labels (3 ticks narrow, 5 ticks wide).
    let x_fractions: &[f32] = if plot_rect.width() < 380.0 {
        &[0.0, 0.5, 1.0]
    } else {
        &[0.0, 0.25, 0.5, 0.75, 1.0]
    };
    for &fraction in x_fractions {
        let x = plot_rect.left() + plot_rect.width() * fraction;
        painter.line_segment(
            [pos2(x, plot_rect.bottom()), pos2(x, plot_rect.bottom() + 3.0)],
            Stroke::new(1.0, colours.muted.gamma_multiply(0.6)),
        );
        let dist = scale.distance * f64::from(fraction);
        let anchor = if fraction == 0.0 {
            Align2::LEFT_TOP
        } else if fraction == 1.0 {
            Align2::RIGHT_TOP
        } else {
            Align2::CENTER_TOP
        };
        painter.text(
            pos2(x, plot_rect.bottom() + 3.0),
            anchor,
            fmt_meters(dist),
            axis_font.clone(),
            colours.muted,
        );
    }

    // Optional water-level reference line (dedicated water blue, distinct from friendly).
    if let Some(water) = view.water_level {
        if water >= scale.low && water <= scale.high {
            let y = scale.at(0.0, water).y;
            let water_col = if view.dark {
                Color32::from_rgb(56, 152, 255).gamma_multiply(0.45)
            } else {
                Color32::from_rgb(24, 112, 210).gamma_multiply(0.45)
            };
            painter.line_segment(
                [pos2(plot_rect.left(), y), pos2(plot_rect.right(), y)],
                Stroke::new(1.0, water_col),
            );
        }
    }

    // Hypsometric 2D terrain cross-section matching the map contour ramp.
    painter.add(ground_fill(&scale, profile, view.elev_bounds, colours.text));
    let line = |height: fn(&TrajectoryPoint) -> f64| -> Vec<Pos2> {
        profile
            .iter()
            .map(|p| scale.at(p.distance_m, height(p)))
            .collect()
    };
    let ground = line(|p| p.ground_z);
    let arc = line(|p| p.arc_z);
    if terrain_color(view.elev_bounds.0, view.elev_bounds).is_some() {
        for pair in profile.windows(2) {
            let a = pair[0];
            let b = pair[1];
            let mid_z = 0.5 * (a.ground_z + b.ground_z);
            let seg_col = terrain_color(mid_z, view.elev_bounds).unwrap_or(colours.muted);
            let stroke_col = if view.dark {
                seg_col
            } else {
                Color32::from_rgb(
                    (f32::from(seg_col.r()) * 0.72).round() as u8,
                    (f32::from(seg_col.g()) * 0.72).round() as u8,
                    (f32::from(seg_col.b()) * 0.72).round() as u8,
                )
            };
            painter.line_segment(
                [scale.at(a.distance_m, a.ground_z), scale.at(b.distance_m, b.ground_z)],
                Stroke::new(1.5, stroke_col),
            );
        }
    } else {
        painter.add(Shape::line(ground.clone(), Stroke::new(1.5, colours.muted)));
    }

    // Crisp stepped vertical-walled building silhouettes atop bare terrain.
    let (bldg_fill, bldg_roof) = if view.dark {
        (
            Color32::from_rgba_unmultiplied(235, 165, 65, 140),
            Color32::from_rgb(245, 190, 90),
        )
    } else {
        (
            Color32::from_rgba_unmultiplied(185, 105, 25, 145),
            Color32::from_rgb(155, 80, 15),
        )
    };
    for (idx, pt) in profile.iter().enumerate() {
        if !pt.building_agl.is_finite() || pt.building_agl <= 0.0 {
            continue;
        }
        let left_d = if idx == 0 {
            pt.distance_m
        } else {
            0.5 * (profile[idx - 1].distance_m + pt.distance_m)
        };
        let right_d = if idx + 1 == profile.len() {
            pt.distance_m
        } else {
            0.5 * (pt.distance_m + profile[idx + 1].distance_m)
        };
        let top_left = scale.at(left_d, pt.ground_z + pt.building_agl);
        let bot_right = scale.at(right_d, pt.ground_z);
        let x_max = bot_right.x.max(top_left.x + 1.5).min(plot_rect.right());
        let bldg_rect = Rect::from_min_max(pos2(top_left.x, top_left.y), pos2(x_max, bot_right.y));
        if bldg_rect.height() > 0.25 {
            painter.rect_filled(bldg_rect, 0.0, bldg_fill);
            painter.line_segment(
                [bldg_rect.left_top(), bldg_rect.right_top()],
                Stroke::new(1.25, bldg_roof),
            );
        }
    }

    // Subtle straight dashed direct-LOS sightline (reverse-slope defilade check
    // for ballistic weapons; guided ATGMs draw the LOS beam as the primary line).
    if !guided {
        if let Some(los) = los {
            let los_colour = if emplacement {
                if los.exposed {
                    colours.friendly.gamma_multiply(0.6)
                } else {
                    colours.muted.gamma_multiply(0.55)
                }
            } else if los.exposed {
                colours.danger.gamma_multiply(0.6)
            } else {
                colours.friendly.gamma_multiply(0.55)
            };
            const LOS_SAMPLES: usize = 24;
            let los_points = (0..=LOS_SAMPLES).map(|index| {
                let fraction = index as f64 / LOS_SAMPLES as f64;
                let distance = solution.distance * fraction;
                let height = los.launcher_eye_z
                    + (los.target_eye_z - los.launcher_eye_z) * fraction;
                scale.at(distance, height)
            });
            dashed_polyline(
                painter,
                los_points,
                6.0,
                5.0,
                Stroke::new(1.0, los_colour),
            );
        }
    }

    // Crisp monochrome white trajectory arc; crimson past impact if blocked.
    if let Some(hit) = solution.collision {
        let split = profile
            .partition_point(|p| p.distance_m <= hit.distance_m)
            .clamp(1, arc.len());
        let impact = scale.at(hit.distance_m, collision_plot_z(hit));
        let mut live: Vec<Pos2> = arc[..split].to_vec();
        live.push(impact);
        painter.add(Shape::line(live, Stroke::new(2.0, colours.vector)));
        if split < arc.len() {
            let mut ghost = Vec::with_capacity(arc.len() - split + 1);
            ghost.push(impact);
            ghost.extend_from_slice(&arc[split..]);
            painter.add(Shape::line(
                ghost,
                Stroke::new(1.5, colours.danger.gamma_multiply(0.65)),
            ));
        }
    } else {
        painter.add(Shape::line(arc.clone(), Stroke::new(2.0, colours.vector)));
    }

    if let (Some(&from), Some(&to), Some(&floor)) = (arc.first(), arc.last(), ground.last()) {
        painter.add(Shape::convex_polygon(
            diamond(from, 4.5),
            colours.friendly,
            Stroke::NONE,
        ));
        painter.line_segment([floor, to], Stroke::new(2.0, colours.muted));
        painter.add(Shape::convex_polygon(
            diamond(to, 4.5),
            colours.danger,
            Stroke::NONE,
        ));
    }
    if let Some(obs) = obstacle {
        let base_z = profile.first().map_or(0.0, |p| p.ground_z);
        let wall_base = scale.at(obs.distance_m, base_z);
        let wall_top = scale.at(obs.distance_m, base_z + obs.obstacle_height_m);
        let colour = if obs.clears {
            colours.text
        } else {
            colours.danger
        };
        painter.line_segment([wall_base, wall_top], Stroke::new(2.5, colour));
        label(
            painter,
            wall_top + Vec2::new(4.0, -2.0),
            Align2::LEFT_BOTTOM,
            format!("OBS {:.0}M", obs.obstacle_height_m),
            colour,
        );
    }
    if let Some(hit) = solution.collision {
        let centre = scale.at(hit.distance_m, collision_plot_z(hit));
        let stroke = Stroke::new(2.5, colours.danger);
        for arm in [Vec2::new(6.0, 6.0), Vec2::new(6.0, -6.0)] {
            painter.line_segment([centre - arm, centre + arm], stroke);
        }
        let (tag_pos, anchor) = if centre.x > plot_rect.right() - 64.0 {
            (centre + Vec2::new(-8.0, -6.0), Align2::RIGHT_BOTTOM)
        } else {
            (centre + Vec2::new(8.0, -6.0), Align2::LEFT_BOTTOM)
        };
        painter.text(
            tag_pos,
            anchor,
            format!("HIT {:.0}M", hit.distance_m),
            FontId::monospace(10.0),
            colours.danger,
        );
    }

    let shooter_z = profile.first().map_or(0.0, |p| p.arc_z);
    let peak = profile.iter().map(|p| p.arc_z).fold(shooter_z, f64::max);
    let left_label = if guided {
        "DIRECT LOS".to_owned()
    } else {
        format!("PEAK +{:.0} M", peak - shooter_z)
    };
    label(painter, rect.left_top(), Align2::LEFT_TOP, left_label, colours.muted);
    if let Some((status, colour)) = header_status(category, solution.collision, los, colours) {
        label(
            painter,
            rect.center_top(),
            Align2::CENTER_TOP,
            status.to_owned(),
            colour,
        );
    }
    label(
        painter,
        rect.right_top(),
        Align2::RIGHT_TOP,
        format!(
            "{:.0} M  |  {:+.0} M",
            solution.distance, solution.height_delta
        ),
        colours.muted,
    );

    // Interactive hover crosshair & clamped readout pill.
    if let Some(pointer) = view.hover_pos.filter(|p| plot_rect.contains(*p)) {
        let frac = ((pointer.x - plot_rect.left()) / plot_rect.width()).clamp(0.0, 1.0);
        let dist_m = scale.distance * f64::from(frac);
        if let Some(sample) = sample_at_distance(profile, dist_m) {
            let x = scale.at(sample.distance_m, sample.ground_z).x;
            painter.line_segment(
                [pos2(x, plot_rect.top()), pos2(x, plot_rect.bottom())],
                Stroke::new(1.0, colours.text.gamma_multiply(0.35)),
            );
            let g_pos = scale.at(sample.distance_m, sample.ground_z);
            let a_pos = scale.at(sample.distance_m, sample.arc_z);
            let g_col = terrain_color(sample.ground_z, view.elev_bounds).unwrap_or(colours.muted);
            painter.circle_filled(g_pos, 3.0, g_col);
            if sample.building_agl > 0.0 {
                let r_pos = scale.at(sample.distance_m, sample.ground_z + sample.building_agl);
                painter.circle_filled(r_pos, 3.0, bldg_roof);
            }
            painter.circle_filled(a_pos, 3.0, colours.vector);

            let mut readout = format!(
                "{} · GND {} · ARC {}",
                fmt_meters(sample.distance_m),
                fmt_meters(sample.ground_z),
                fmt_meters(sample.arc_z),
            );
            if sample.building_agl > 0.0 {
                readout += &format!(" · BLDG +{:.1} M", sample.building_agl);
            }
            let galley = painter.layout_no_wrap(readout, FontId::monospace(10.5), colours.text);
            let pad = Vec2::new(6.0, 3.0);
            let pill_size = galley.size() + pad * 2.0;
            let mut pill_x = x + 8.0;
            if pill_x + pill_size.x > plot_rect.right() {
                pill_x = x - 8.0 - pill_size.x;
            }
            pill_x = pill_x.clamp(plot_rect.left(), (plot_rect.right() - pill_size.x).max(plot_rect.left()));
            let pill_y = (plot_rect.top() + 2.0)
                .clamp(plot_rect.top(), (plot_rect.bottom() - pill_size.y).max(plot_rect.top()));
            let pill_rect = Rect::from_min_size(pos2(pill_x, pill_y), pill_size);
            painter.rect(
                pill_rect,
                CornerRadius::ZERO,
                colours.popup_bg,
                Stroke::new(1.0, colours.popup_border),
                StrokeKind::Inside,
            );
            painter.galley(pill_rect.min + pad, galley, colours.text);
        }
    }
}

impl CalcApp {
    pub(crate) fn side_view(&self, ui: &mut Ui, shots: &[Shot]) {
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let painter = ui.painter_at(rect);
        let colours = theme::palette(self.settings.dark);
        painter.rect_filled(rect, 0.0, colours.inset);
        painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(1.0, colours.hairline),
            StrokeKind::Inside,
        );
        let active_shot = shots.get(self.mission.active);
        let solution = active_shot.and_then(|shot| shot.solution.as_ref().ok());
        match solution {
            Some(solution) if solution.profile.len() >= 2 => {
                let elev_bounds = self.map.as_ref().map_or((0.0, 0.0), |m| m.elev_bounds);
                let water_level = self.map.as_ref().and_then(|m| m.ground.water_level);
                let view = ProfileView {
                    solution,
                    obstacle: active_shot.and_then(|s| s.obstacle),
                    los: active_shot.map(|s| s.los),
                    category: self.weapon().category,
                    elev_bounds,
                    water_level,
                    hover_pos: response.hover_pos(),
                    dark: self.settings.dark,
                    scale: self.settings.profile_scale,
                    colours,
                };
                draw(&painter, rect.shrink(8.0), &view);
            }
            _ => {
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    "ELEVATION PROFILE",
                    FontId::monospace(12.0),
                    colours.muted,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_at_distance_interpolates_and_clamps_safely() {
        assert_eq!(sample_at_distance(&[], 10.0), None);
        let single = [TrajectoryPoint {
            distance_m: 5.0,
            ground_z: 12.0,
            arc_z: 20.0,
            building_agl: 0.0,
        }];
        assert_eq!(sample_at_distance(&single, 0.0), Some(single[0]));
        assert_eq!(sample_at_distance(&single, 100.0), Some(single[0]));

        let pts = [
            TrajectoryPoint {
                distance_m: 0.0,
                ground_z: 10.0,
                arc_z: 10.0,
                building_agl: 0.0,
            },
            TrajectoryPoint {
                distance_m: 100.0,
                ground_z: 50.0,
                arc_z: 90.0,
                building_agl: 0.0,
            },
        ];
        assert_eq!(sample_at_distance(&pts, -5.0), Some(pts[0]));
        assert_eq!(sample_at_distance(&pts, 200.0), Some(pts[1]));
        let mid = sample_at_distance(&pts, 50.0).expect("mid");
        assert!((mid.distance_m - 50.0).abs() < 1e-6);
        assert!((mid.ground_z - 30.0).abs() < 1e-6);
        assert!((mid.arc_z - 50.0).abs() < 1e-6);
    }

    #[test]
    fn fmt_meters_normalizes_negative_zero() {
        assert_eq!(fmt_meters(-0.4), "0m");
        assert_eq!(fmt_meters(-0.0), "0m");
        assert_eq!(fmt_meters(-0.6), "-1m");
        assert_eq!(fmt_meters(12.4), "12m");
    }

    #[test]
    fn scale_uses_monotonic_shifted_log_height_mapping() {
        let profile = [TrajectoryPoint {
            distance_m: 100.0,
            ground_z: -10.0,
            arc_z: 90.0,
            building_agl: 0.0,
        }];
        let scale = Scale::around(
            Rect::from_min_size(Pos2::ZERO, Vec2::splat(100.0)),
            &profile,
            None,
            ProfileScale::ShiftedLog,
        );
        assert!((scale.normalized_height(scale.low) - 0.0).abs() < 1e-12);
        assert!((scale.normalized_height(scale.high) - 1.0).abs() < 1e-12);
        assert!(scale.normalized_height(-5.0) < scale.normalized_height(0.0));
        assert!(scale.normalized_height(0.0) < scale.normalized_height(50.0));
    }

    #[test]
    fn scale_height_inverse_round_trips_negative_zero_and_positive_values() {
        let profile = [TrajectoryPoint {
            distance_m: 100.0,
            ground_z: -10.0,
            arc_z: 90.0,
            building_agl: 0.0,
        }];
        let scale = Scale::around(
            Rect::from_min_size(Pos2::ZERO, Vec2::splat(100.0)),
            &profile,
            None,
            ProfileScale::ShiftedLog,
        );
        for height in [-10.0, 0.0, 42.5, 90.0] {
            let restored = scale.height_at_fraction(scale.normalized_height(height));
            assert!((restored - height).abs() < 1e-9, "{height} -> {restored}");
        }
    }

    #[test]
    fn linear_scale_uses_equal_elevation_intervals() {
        let profile = [TrajectoryPoint {
            distance_m: 100.0,
            ground_z: 0.0,
            arc_z: 100.0,
            building_agl: 0.0,
        }];
        let scale = Scale::around(
            Rect::from_min_size(Pos2::ZERO, Vec2::splat(100.0)),
            &profile,
            None,
            ProfileScale::Linear,
        );

        let quarter = scale.low + 0.25 * (scale.high - scale.low);
        let midpoint = scale.low + 0.5 * (scale.high - scale.low);
        let three_quarters = scale.low + 0.75 * (scale.high - scale.low);
        assert!((scale.normalized_height(quarter) - 0.25).abs() < 1e-12);
        assert!((scale.normalized_height(midpoint) - 0.5).abs() < 1e-12);
        assert!((scale.height_at_fraction(0.75) - three_quarters).abs() < 1e-12);
    }

    #[test]
    fn scale_falls_back_to_finite_bounds_without_valid_heights() {
        let profile = [TrajectoryPoint {
            distance_m: 100.0,
            ground_z: f64::NAN,
            arc_z: f64::INFINITY,
            building_agl: 0.0,
        }];
        let scale = Scale::around(
            Rect::from_min_size(Pos2::ZERO, Vec2::splat(100.0)),
            &profile,
            None,
            ProfileScale::ShiftedLog,
        );
        assert!(scale.low.is_finite());
        assert!(scale.high.is_finite());
        assert!(scale.log_span.is_finite());
        assert!(scale.at(0.0, 0.0).x.is_finite());
        assert!(scale.at(0.0, 0.0).y.is_finite());
    }

    #[test]
    fn scale_collision_plot_z_and_headers_handle_buildings() {
        let profile = [
            TrajectoryPoint {
                distance_m: 0.0,
                ground_z: 10.0,
                arc_z: 15.0,
                building_agl: 0.0,
            },
            TrajectoryPoint {
                distance_m: 100.0,
                ground_z: 10.0,
                arc_z: 20.0,
                building_agl: 45.0,
            },
        ];
        let scale = Scale::around(
            Rect::from_min_size(Pos2::ZERO, Vec2::splat(100.0)),
            &profile,
            None,
            ProfileScale::ShiftedLog,
        );
        assert!(scale.high >= 58.0, "high={}", scale.high);

        // Nearest-bin building_agl prevents linear height smearing in hover readout.
        assert_eq!(sample_at_distance(&profile, 20.0).unwrap().building_agl, 0.0);
        assert_eq!(sample_at_distance(&profile, 80.0).unwrap().building_agl, 45.0);

        // Side-wall strike plots at hit.z clamped to [ground_z, surface_z]; terrain plots at ground_z.
        let wall_hit = TerrainCollision {
            distance_m: 50.0,
            x: 50.0,
            y: 0.0,
            z: 22.0,
            ground_z: 10.0,
            surface_z: 40.0,
            kind: CollisionKind::Building,
        };
        assert_eq!(collision_plot_z(wall_hit), 22.0);
        let below_ground_wall = TerrainCollision { z: 5.0, ..wall_hit };
        assert_eq!(collision_plot_z(below_ground_wall), 10.0);
        let terrain_hit = TerrainCollision {
            kind: CollisionKind::Terrain,
            surface_z: 10.0,
            ..wall_hit
        };
        assert_eq!(collision_plot_z(terrain_hit), 10.0);

        // All weapon categories surface BUILDING BLOCKED / LOS BLOCKED · BLDG.
        let colours = theme::palette(true);
        for cat in [
            WeaponCategory::Mortar,
            WeaponCategory::Grenadier,
            WeaponCategory::Vehicle,
            WeaponCategory::Rocket,
            WeaponCategory::Emplacement,
        ] {
            let (text, _) = header_status(cat, Some(wall_hit), None, colours).expect("status");
            assert_eq!(text, "BUILDING BLOCKED");
        }
        let (guided_text, _) =
            header_status(WeaponCategory::Atgm, Some(wall_hit), None, colours).expect("guided");
        assert_eq!(guided_text, "LOS BLOCKED · BLDG");
    }
}
