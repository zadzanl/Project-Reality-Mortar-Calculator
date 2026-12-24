//! Everything painted on the map canvas: minimap, grid, ranges, sharp BF5
//! 45-degree diamond markers, crimson dispersion ellipse, and pointer telemetry.

use std::f64::consts::TAU;

use eframe::egui::{
    pos2, Align2, Color32, FontId, Mesh, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Ui,
    Vec2 as Offset,
};
use pr_core::{
    calculate_azimuth, calculate_distance, pr_grid_offset, pr_grid_scale, triangulate_polygon,
    xy_to_grid, DodLayer, DodTeam, FiringSolution, Vec2, GRID_COLUMNS,
};

use crate::app::{ActiveMap, CachedEnvelope, CalcApp};
use crate::fire::Shot;
use crate::theme::{semibold_family, DARK};
use crate::view::MapView;

/// Keypad digits as laid out on the map: 7 8 9 on top.
const KEYPAD: [[&str; 3]; 3] = [["7", "8", "9"], ["4", "5", "6"], ["1", "2", "3"]];

/// Cold smoked-glass map tag backing (`rgba(8, 11, 14, 224)`).
const TAG_BG: Color32 = Color32::from_rgba_premultiplied(8, 11, 14, 224);

#[derive(Clone, Copy)]
struct TagStyle {
    fg: Color32,
    bg: Color32,
    border: Color32,
}

impl TagStyle {
    fn glass(fg: Color32, border: Color32) -> Self {
        Self {
            fg,
            bg: TAG_BG,
            border,
        }
    }
}

struct Sheet<'a> {
    painter: Painter,
    rect: Rect,
    view: MapView,
    map: &'a ActiveMap,
}

fn faded(colour: Color32, alpha: u8) -> Color32 {
    let [r, g, b, _] = colour.to_array();
    Color32::from_rgba_unmultiplied(r, g, b, alpha)
}

fn diamond(centre: Pos2, radius: f32) -> Vec<Pos2> {
    [
        (0.0, -radius),
        (radius, 0.0),
        (0.0, radius),
        (-radius, 0.0),
    ]
    .into_iter()
    .map(|(x, y)| centre + Offset::new(x, y))
    .collect()
}

impl Sheet<'_> {
    fn at(&self, spot: Vec2) -> Pos2 {
        self.view.to_screen(self.rect, spot)
    }

    fn segment(&self, from: Vec2, to: Vec2, stroke: Stroke) {
        self.painter
            .line_segment([self.at(from), self.at(to)], stroke);
    }

    /// Sharp 0px smoked-glass tactical tag with a 1px hairline stroke.
    fn tag(&self, at: Pos2, anchor: Align2, text: String, style: TagStyle, font: FontId) {
        let galley = self.painter.layout_no_wrap(text, font, style.fg);
        let rect = anchor
            .anchor_size(at, galley.size())
            .expand2(Offset::new(4.0, 2.0));
        self.painter.rect_filled(rect, 0.0, style.bg);
        self.painter
            .rect_stroke(rect, 0.0, Stroke::new(1.0, style.border), StrokeKind::Inside);
        self.painter
            .galley(rect.min + Offset::new(4.0, 2.0), galley, style.fg);
    }

    fn base(&self, contours: bool, opacity: f32) {
        let whole = Rect::from_min_max(
            self.at(Vec2::new(0.0, 0.0)),
            self.at(Vec2::new(self.map.info.size, self.map.info.size)),
        );
        let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        self.painter
            .image(self.map.minimap.id(), whole, uv, Color32::WHITE);
        if contours {
            let tint = Color32::WHITE.gamma_multiply(opacity);
            self.painter.image(self.map.contours.id(), whole, uv, tint);
        }
    }

    /// BF5 translucent Dome of Death (DOD) polygons triangulated via ear clipping
    /// so concave BF2 polygons render cleanly with zero fan-fill glitches.
    fn dod_zones(&self, layer: &DodLayer) {
        let size = self.map.info.size;
        let whole = Rect::from_min_max(
            self.at(Vec2::new(0.0, 0.0)),
            self.at(Vec2::new(size, size)),
        );
        let clip = whole.intersect(self.rect);
        if !clip.is_positive() {
            return;
        }
        let painter = self.painter.with_clip_rect(clip);
        for zone in &layer.zones {
            let map_pts = zone.map_points(size);
            if map_pts.len() < 3 {
                continue;
            }
            let base = match zone.team {
                DodTeam::Team2 => DARK.friendly,
                DodTeam::Team1 => DARK.danger,
            };
            let fill = faded(base, 31); // ~12% translucent BF5 wash
            let border = Stroke::new(1.5, faded(base, 195));
            let screen_pts: Vec<Pos2> = map_pts.iter().map(|&p| self.at(p)).collect();
            let triangles = triangulate_polygon(&map_pts);
            if !triangles.is_empty() {
                let mut mesh = Mesh::default();
                mesh.vertices.reserve(screen_pts.len());
                for &pos in &screen_pts {
                    mesh.colored_vertex(pos, fill);
                }
                mesh.indices.reserve(triangles.len() * 3);
                for [a, b, c] in triangles {
                    mesh.add_triangle(a as u32, b as u32, c as u32);
                }
                painter.add(Shape::mesh(mesh));
            }
            painter.add(Shape::closed_line(screen_pts, border));
        }
    }

    /// The 13 x 13 grid, with keypads once zoomed far enough to read them.
    fn grid(&self, show_labels: bool) {
        let size = self.map.info.size;
        let (start, cell) = (pr_grid_offset(size), pr_grid_scale(size));
        let end = start + 13.0 * cell;
        let cell_points = self.view.length(cell);
        let parts: u32 = match cell_points {
            p if p > 900.0 => 9,
            p if p > 110.0 => 3,
            _ => 1,
        };
        for step in 0..=13 * parts {
            let alpha = if step % parts == 0 {
                92
            } else if step % (parts / 3).max(1) == 0 {
                44
            } else {
                22
            };
            let stroke = Stroke::new(1.0, Color32::from_white_alpha(alpha));
            let at = start + f64::from(step) * cell / f64::from(parts);
            self.segment(Vec2::new(at, start), Vec2::new(at, end), stroke);
            self.segment(Vec2::new(start, at), Vec2::new(end, at), stroke);
        }
        if cell_points > 240.0 {
            self.keypad_digits(start, cell);
        }
        if show_labels {
            self.grid_edge_ticks(start, cell);
        }
    }

    fn keypad_digits(&self, start: f64, cell: f64) {
        let colour = Color32::from_white_alpha(115);
        for index in 0..39 * 39 {
            let (x, y) = (index % 39, index / 39);
            let third = |n: u32| start + (f64::from(n) + 0.5) * cell / 3.0;
            let at = self.at(Vec2::new(third(x), third(y)));
            if self.rect.contains(at) {
                let digit = KEYPAD[(y % 3) as usize][(x % 3) as usize];
                self.painter.text(
                    at,
                    Align2::CENTER_CENTER,
                    digit,
                    FontId::monospace(11.0),
                    colour,
                );
            }
        }
    }

    /// Minimal smoked-glass grid index ticks pinned cleanly to the viewport
    /// outer edges (never colliding with baked-in minimap grid headers).
    fn grid_edge_ticks(&self, start: f64, cell: f64) {
        let font = FontId::monospace(11.0);
        let style = TagStyle::glass(DARK.text, DARK.hairline);
        for (index, column) in GRID_COLUMNS.iter().enumerate() {
            let middle = start + (index as f64 + 0.5) * cell;
            let x = self.at(Vec2::new(middle, 0.0)).x;
            let y = self.at(Vec2::new(0.0, middle)).y;
            if self.rect.x_range().contains(x) {
                self.tag(
                    pos2(x, self.rect.top() + 1.0),
                    Align2::CENTER_TOP,
                    column.to_string(),
                    style,
                    font.clone(),
                );
            }
            if self.rect.y_range().contains(y) {
                self.tag(
                    pos2(self.rect.left() + 1.0, y),
                    Align2::LEFT_CENTER,
                    (index + 1).to_string(),
                    style,
                    font.clone(),
                );
            }
        }
    }

    /// Live terrain-adjusted outer reach contour (crisp monochrome white),
    /// faint flat-ground reference when terrain relief shifts reach, and
    /// inner dead zone (subtle crimson).
    fn rings(&self, shooter: Vec2, env: &CachedEnvelope) {
        let centre = self.at(shooter);
        if env.terrain_ring.len() >= 3 {
            if env.terrain_varies {
                let flat_ref = Stroke::new(1.0, Color32::from_white_alpha(44));
                self.painter
                    .circle_stroke(centre, self.view.length(env.far_flat), flat_ref);
            }
            let screen_ring: Vec<Pos2> = env.terrain_ring.iter().map(|&p| self.at(p)).collect();
            let reach = Stroke::new(1.25, Color32::from_white_alpha(155));
            self.painter.add(Shape::closed_line(screen_ring, reach));
        } else {
            let reach = Stroke::new(1.0, Color32::from_white_alpha(120));
            self.painter
                .circle_stroke(centre, self.view.length(env.far_flat), reach);
        }
        if env.near_flat > 5.0 {
            let dead = Stroke::new(1.0, faded(DARK.danger, 150));
            self.painter
                .circle_stroke(centre, self.view.length(env.near_flat), dead);
        }
    }

    /// Dispersion ellipse in BF5 crimson + crisp white single-round splash ring.
    fn spread(&self, target: Vec2, solution: &FiringSolution) {
        let spread = solution.dispersion;
        if spread.semi_major_m > 0.5 && spread.semi_minor_m > 0.5 {
            let (sin, cos) = solution.azimuth_deg.to_radians().sin_cos();
            let outline: Vec<Pos2> = (0..48)
                .map(|step| {
                    let turn = TAU * f64::from(step) / 48.0;
                    let along = spread.semi_major_m * turn.cos();
                    let across = spread.semi_minor_m * turn.sin();
                    self.at(Vec2::new(
                        target.x + sin * along + cos * across,
                        target.y - cos * along + sin * across,
                    ))
                })
                .collect();
            self.painter.add(Shape::convex_polygon(
                outline.clone(),
                faded(DARK.danger, 26),
                Stroke::NONE,
            ));
            let edge = Stroke::new(1.5, faded(DARK.danger, 225));
            self.painter.add(Shape::closed_line(outline, edge));
        }
        if spread.splash_radius_m > 0.0 {
            let radius = self.view.length(spread.splash_radius_m);
            let splash = Stroke::new(1.0, Color32::from_white_alpha(175));
            self.painter.circle_stroke(self.at(target), radius, splash);
        }
    }

    fn cross(&self, spot: Vec2) {
        let centre = self.at(spot);
        for (width, colour) in [(4.0, Color32::BLACK), (2.0, DARK.danger)] {
            let stroke = Stroke::new(width, colour);
            for arm in [Offset::new(7.0, 7.0), Offset::new(7.0, -7.0)] {
                self.painter
                    .line_segment([centre - arm, centre + arm], stroke);
            }
        }
    }

    /// Friendly Blue 45-degree diamond for Shooter (`YOU`).
    fn shooter_pin(&self, spot: Vec2) {
        let centre = self.at(spot);
        self.painter.add(Shape::convex_polygon(
            diamond(centre, 9.0),
            DARK.friendly,
            Stroke::new(1.5, DARK.inverted_fg),
        ));
        self.painter.add(Shape::closed_line(
            diamond(centre, 12.5),
            Stroke::new(1.0, faded(DARK.friendly, 150)),
        ));
        self.tag(
            centre + Offset::new(16.0, 0.0),
            Align2::LEFT_CENTER,
            "YOU".to_owned(),
            TagStyle::glass(DARK.friendly, faded(DARK.friendly, 140)),
            FontId::new(11.5, semibold_family()),
        );
    }

    /// BF5 Crimson 45-degree reticle diamond for Targets (`T1`, `T1 FOB`, ...).
    fn target_pin(&self, spot: Vec2, code: String, selected: bool) {
        let centre = self.at(spot);
        let radius = if selected { 10.0 } else { 7.0 };
        self.painter.add(Shape::closed_line(
            diamond(centre, radius),
            Stroke::new(3.5, DARK.inverted_fg),
        ));
        self.painter.add(Shape::closed_line(
            diamond(centre, radius),
            Stroke::new(1.5, DARK.danger),
        ));
        self.painter.circle_filled(centre, 2.0, DARK.danger);
        if selected {
            self.painter.add(Shape::closed_line(
                diamond(centre, radius + 4.0),
                Stroke::new(1.0, Color32::from_white_alpha(180)),
            ));
        }
        let style = if selected {
            TagStyle {
                fg: DARK.text,
                bg: DARK.danger,
                border: DARK.danger,
            }
        } else {
            TagStyle::glass(DARK.danger, faded(DARK.danger, 140))
        };
        self.tag(
            centre + Offset::new(0.0, -radius - 11.0),
            Align2::CENTER_CENTER,
            code,
            style,
            FontId::new(11.5, semibold_family()),
        );
    }

    /// Fixed center-screen reticle for precision building/rooftop placement.
    fn center_reticle(&self) {
        let c = self.rect.center();
        let gap = 6.0;
        let outer = 18.0;
        for (width, colour) in [(3.5, TAG_BG), (1.5, DARK.text)] {
            let stroke = Stroke::new(width, colour);
            for (a, b) in [
                (Offset::new(-outer, 0.0), Offset::new(-gap, 0.0)),
                (Offset::new(gap, 0.0), Offset::new(outer, 0.0)),
                (Offset::new(0.0, -outer), Offset::new(0.0, -gap)),
                (Offset::new(0.0, gap), Offset::new(0.0, outer)),
            ] {
                self.painter.line_segment([c + a, c + b], stroke);
            }
        }
        self.painter.circle_filled(c, 1.5, DARK.text);

        let spot = self.view.centre;
        let size = self.map.info.size;
        if (0.0..=size).contains(&spot.x) && (0.0..=size).contains(&spot.y) {
            let grid = xy_to_grid(spot.x, spot.y, size)
                .map_or_else(|_| "OFF GRID".to_owned(), |g| g.to_string());
            let height = self.map.ground.elevation_at(spot.x, spot.y);
            self.tag(
                c + Offset::new(0.0, outer + 8.0),
                Align2::CENTER_TOP,
                format!("{grid}  {height:.1} M"),
                TagStyle::glass(DARK.text, DARK.hairline),
                FontId::monospace(11.5),
            );
        }
    }

    /// Grid, height and, once placed, distance and bearing.
    fn under_pointer(&self, pointer: Pos2, shooter: Option<Vec2>) {
        let spot = self.view.to_world(self.rect, pointer);
        let size = self.map.info.size;
        if !(0.0..=size).contains(&spot.x) || !(0.0..=size).contains(&spot.y) {
            return;
        }
        let grid = xy_to_grid(spot.x, spot.y, size)
            .map_or_else(|_| "OFF GRID".to_owned(), |g| g.to_string());
        let height = self.map.ground.elevation_at(spot.x, spot.y);
        let mut text = format!("{grid}  {height:.1} M");
        if let Some(from) = shooter {
            let distance = calculate_distance(from.x, from.y, spot.x, spot.y);
            let azimuth = calculate_azimuth(from.x, from.y, spot.x, spot.y);
            text += &format!("  |  {distance:.0} M  {azimuth:.0}°");
        }
        let corner = self.rect.left_bottom() + Offset::new(8.0, -8.0);
        self.tag(
            corner,
            Align2::LEFT_BOTTOM,
            text,
            TagStyle::glass(DARK.text, DARK.hairline),
            FontId::monospace(12.5),
        );
    }

    fn scale_bar(&self) {
        let room = f64::from(self.rect.width() * 0.18) / self.view.zoom;
        let length = [2000.0, 1000.0, 500.0, 200.0, 100.0, 50.0, 20.0, 10.0]
            .into_iter()
            .find(|&metres| metres <= room)
            .unwrap_or(5.0);
        let end = self.rect.right_bottom() + Offset::new(-10.0, -10.0);
        let start = end - Offset::new(self.view.length(length), 0.0);
        for stroke in [Stroke::new(3.5, TAG_BG), Stroke::new(1.5, DARK.text)] {
            self.painter.line_segment([start, end], stroke);
            for tip in [start, end] {
                self.painter.line_segment(
                    [tip - Offset::new(0.0, 4.0), tip + Offset::new(0.0, 4.0)],
                    stroke,
                );
            }
        }
        let above = start + Offset::new(self.view.length(length) / 2.0, -14.0);
        self.tag(
            above,
            Align2::CENTER_CENTER,
            format!("{length:.0} M"),
            TagStyle::glass(DARK.text, DARK.hairline),
            FontId::monospace(11.5),
        );
    }
}

impl CalcApp {
    pub(crate) fn paint_map(
        &self,
        ui: &Ui,
        rect: Rect,
        view: MapView,
        shots: &[Shot],
        pointer: Option<Pos2>,
    ) {
        let Some(map) = &self.map else {
            return;
        };
        let sheet = Sheet {
            painter: ui.painter_at(rect),
            rect,
            view,
            map,
        };
        sheet.base(self.settings.contours, self.settings.contour_opacity);
        if self.settings.dod {
            if let Some(layer) = self.active_dod_layer() {
                sheet.dod_zones(layer);
            }
        }
        if self.settings.grid {
            sheet.grid(self.settings.grid_labels);
        }
        self.paint_fire(&sheet, shots);
        if self.canvas.crosshair {
            sheet.center_reticle();
        }
        if let Some(pointer) = pointer {
            sheet.under_pointer(pointer, self.mission.launcher);
        }
        sheet.scale_bar();
        sheet.painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(1.0, DARK.hairline),
            StrokeKind::Inside,
        );
    }

    fn paint_fire(&self, sheet: &Sheet<'_>, shots: &[Shot]) {
        let mission = &self.mission;
        if let (true, Some(shooter), Some(env)) =
            (self.settings.rings, mission.launcher, &self.envelope_cache)
        {
            sheet.rings(shooter, env);
        }
        if let Some(shooter) = mission.launcher {
            for (index, target) in mission.targets.iter().enumerate() {
                let blocked = shots
                    .get(index)
                    .and_then(|s| s.solution.as_ref().ok())
                    .is_some_and(|s| s.collision.is_some());
                let stroke = if index == mission.active {
                    let colour = if blocked { DARK.danger } else { DARK.vector };
                    Stroke::new(1.75, colour)
                } else {
                    Stroke::new(1.0, Color32::from_white_alpha(75))
                };
                sheet.segment(shooter, target.at, stroke);
            }
        }
        let selected = mission.active_target().zip(shots.get(mission.active));
        if let Some((target, Shot { solution: Ok(solution), .. })) = selected {
            if self.settings.dispersion {
                sheet.spread(target.at, solution);
            }
        }
        for shot in shots {
            if let Some(hit) = shot.solution.as_ref().ok().and_then(|s| s.collision) {
                sheet.cross(Vec2::new(hit.x, hit.y));
            }
        }
        if let Some(shooter) = mission.launcher {
            sheet.shooter_pin(shooter);
        }
        for (index, target) in mission.targets.iter().enumerate() {
            if index != mission.active {
                sheet.target_pin(target.at, target.code(index + 1), false);
            }
        }
        if let Some(target) = mission.active_target() {
            sheet.target_pin(target.at, target.code(mission.active + 1), true);
        }
    }
}
