//! BF5 smoked-glass elevation cross-section along the line of fire.

use eframe::egui::{
    pos2, Align2, Color32, FontId, Mesh, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind,
    Ui, Vec2,
};
use pr_core::{DirectLosCheck, FiringSolution, ObstacleCheck, TrajectoryPoint, WeaponCategory};

use crate::app::CalcApp;
use crate::fire::Shot;
use crate::theme::{self, Palette};

/// Maps distance along the shot and height to the strip.
struct Scale {
    rect: Rect,
    distance: f64,
    low: f64,
    high: f64,
}

impl Scale {
    fn around(rect: Rect, profile: &[TrajectoryPoint], los: Option<DirectLosCheck>) -> Self {
        let heights = profile
            .iter()
            .flat_map(|p| [p.ground_z, p.arc_z])
            .chain(los.into_iter().flat_map(|l| [l.launcher_eye_z, l.target_eye_z]));
        let (low, high) = heights.fold((f64::MAX, f64::MIN), |(low, high), z| {
            (low.min(z), high.max(z))
        });
        Self {
            rect,
            distance: profile.last().map_or(1.0, |p| p.distance_m).max(1.0),
            low: low - 3.0,
            high: (high + 3.0).max(low + 20.0),
        }
    }

    fn at(&self, distance: f64, height: f64) -> Pos2 {
        let x = distance / self.distance;
        let y = (height - self.low) / (self.high - self.low);
        pos2(
            self.rect.left() + self.rect.width() * x as f32,
            self.rect.bottom() - self.rect.height() * y as f32,
        )
    }
}

fn ground_fill(scale: &Scale, profile: &[TrajectoryPoint], colour: Color32) -> Mesh {
    let mut mesh = Mesh::default();
    let floor = scale.rect.bottom();
    for (index, point) in profile.iter().enumerate() {
        let top = scale.at(point.distance_m, point.ground_z);
        mesh.colored_vertex(top, colour);
        mesh.colored_vertex(pos2(top.x, floor), colour);
        if index > 0 {
            let last = index as u32 * 2 + 1;
            mesh.add_triangle(last - 3, last - 2, last - 1);
            mesh.add_triangle(last - 2, last, last - 1);
        }
    }
    mesh
}

fn diamond(centre: Pos2, r: f32) -> Vec<Pos2> {
    vec![
        centre + Vec2::new(0.0, -r),
        centre + Vec2::new(r, 0.0),
        centre + Vec2::new(0.0, r),
        centre + Vec2::new(-r, 0.0),
    ]
}

fn label(painter: &Painter, at: Pos2, anchor: Align2, text: String, colour: Color32) {
    painter.text(at, anchor, text, FontId::monospace(11.5), colour);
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

fn draw(
    painter: &Painter,
    rect: Rect,
    solution: &FiringSolution,
    obstacle: Option<ObstacleCheck>,
    los: Option<DirectLosCheck>,
    category: WeaponCategory,
    colours: &Palette,
) {
    let guided = category == WeaponCategory::Atgm;
    let emplacement = category == WeaponCategory::Emplacement;
    let profile = &solution.profile;
    let scale = Scale::around(rect, profile, (!guided).then_some(los).flatten());

    // Subtle horizontal altitude gridlines.
    let grid_stroke = Stroke::new(1.0, colours.hairline.gamma_multiply(0.55));
    for fraction in [0.25_f32, 0.5, 0.75] {
        let y = rect.bottom() - rect.height() * fraction;
        painter.line_segment([pos2(rect.left(), y), pos2(rect.right(), y)], grid_stroke);
    }

    // Muted translucent terrain silhouette (`rgba(255,255,255,0.10)` in dark mode).
    let soil = colours.text.gamma_multiply(0.10);
    painter.add(ground_fill(&scale, profile, soil));
    let line = |height: fn(&TrajectoryPoint) -> f64| -> Vec<Pos2> {
        profile
            .iter()
            .map(|p| scale.at(p.distance_m, height(p)))
            .collect()
    };
    let ground = line(|p| p.ground_z);
    let arc = line(|p| p.arc_z);
    painter.add(Shape::line(ground.clone(), Stroke::new(1.0, colours.muted)));

    // Subtle straight dashed direct-LOS sightline (reverse-slope defilade check
    // for ballistic weapons; guided ATGMs draw the LOS beam as the primary line).
    if !guided {
        if let Some(los) = los {
            let from_eye = scale.at(0.0, los.launcher_eye_z);
            let to_eye = scale.at(solution.distance, los.target_eye_z);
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
            dashed_line(
                painter,
                from_eye,
                to_eye,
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
        let impact = scale.at(hit.distance_m, hit.ground_z);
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
        let centre = scale.at(hit.distance_m, hit.ground_z);
        let stroke = Stroke::new(2.5, colours.danger);
        for arm in [Vec2::new(6.0, 6.0), Vec2::new(6.0, -6.0)] {
            painter.line_segment([centre - arm, centre + arm], stroke);
        }
    }

    let shooter_z = profile.first().map_or(0.0, |p| p.arc_z);
    let peak = profile.iter().map(|p| p.arc_z).fold(shooter_z, f64::max);
    let left_label = if guided {
        "DIRECT LOS".to_owned()
    } else {
        format!("PEAK +{:.0} M", peak - shooter_z)
    };
    label(painter, rect.left_top(), Align2::LEFT_TOP, left_label, colours.muted);
    if guided {
        let (status, colour) = if solution.collision.is_some() {
            ("LOS BLOCKED", colours.danger)
        } else {
            ("LOS CLEAR", colours.friendly)
        };
        label(
            painter,
            rect.center_top(),
            Align2::CENTER_TOP,
            status.to_owned(),
            colour,
        );
    } else if emplacement {
        let (status, colour) = if solution.collision.is_some() {
            ("TERRAIN BLOCKED", colours.danger)
        } else if los.is_some_and(|l| l.exposed) {
            ("LOS CLEAR · SNIPE", colours.friendly)
        } else {
            ("INDIRECT OVER CREST", colours.text)
        };
        label(
            painter,
            rect.center_top(),
            Align2::CENTER_TOP,
            status.to_owned(),
            colour,
        );
    } else if let Some(los) = los {
        if los.exposed {
            label(
                painter,
                rect.center_top(),
                Align2::CENTER_TOP,
                "EXPOSED LOS".to_owned(),
                colours.danger,
            );
        } else if solution.collision.is_none() {
            label(
                painter,
                rect.center_top(),
                Align2::CENTER_TOP,
                "DEFILADE".to_owned(),
                colours.friendly,
            );
        }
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
}

impl CalcApp {
    pub(crate) fn side_view(&self, ui: &mut Ui, shots: &[Shot]) {
        let (rect, _) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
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
                draw(
                    &painter,
                    rect.shrink(8.0),
                    solution,
                    active_shot.and_then(|s| s.obstacle),
                    active_shot.map(|s| s.los),
                    self.weapon().category,
                    colours,
                );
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
