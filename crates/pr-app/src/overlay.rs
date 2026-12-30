//! Everything painted on the map canvas: minimap, grid, ranges, sharp BF5
//! 45-degree diamond markers, crimson dispersion ellipse, and pointer telemetry.

use std::f64::consts::TAU;

use eframe::egui::{
    pos2, Align2, Color32, FontId, Mesh, Painter, Pos2, Rect, Shape, Stroke, StrokeKind,
    TextureHandle, Ui, Vec2 as Offset,
};
use pr_core::{
    bf2_to_map, calculate_azimuth, calculate_distance, pr_grid_offset, pr_grid_scale,
    range_envelope, xy_to_grid, DodLayer, DodTeam, FireFromRing, FiringSolution, ParkStatus,
    RouteLegKind, Vec2, WeaponsConfig, GRID_COLUMNS,
};

use crate::app::{ActiveMap, CachedDodLayer, CachedEnvelope, CalcApp};
use crate::fire::Shot;
use crate::theme::{self, semibold_family, Palette, DARK};
use crate::view::MapView;

/// Keypad digits as laid out on the map: 7 8 9 on top.
const KEYPAD: [[&str; 3]; 3] = [["7", "8", "9"], ["4", "5", "6"], ["1", "2", "3"]];

/// Cold smoked-glass map tag backing (`rgba(8, 11, 14, 224)`).
const TAG_BG: Color32 = Color32::from_rgba_premultiplied(8, 11, 14, 224);

/// Bright cyan for Opening Flow `RouteLegKind::Sea` polylines and `BEACH` markers.
const FLOW_SEA_CYAN: Color32 = Color32::from_rgb(56, 210, 235);

/// Bright amber for Opening Flow `RouteLegKind::Air` polylines and `LZ` markers.
const FLOW_AIR_AMBER: Color32 = Color32::from_rgb(255, 196, 61);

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
    /// Theme-aware palette for viewport borders, off-map range rings, and AA danger tags.
    /// Minimap pins/tags over satellite imagery intentionally stay on `DARK`/`TAG_BG`.
    colours: &'a Palette,
    dark: bool,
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

pub(crate) fn short_emplacement_tag(weapon_id: &str) -> &'static str {
    match weapon_id {
        "static_zis3_he" | "static_zis3_ap" => "ZIS-3",
        "static_pak40_he" | "static_pak40_ap" => "PAK 40",
        "static_pak36_he" | "static_pak36_ap" => "PAK 36",
        "static_m1937_he" | "static_m1937_ap" => "M1937",
        "static_us_m1_he" | "static_us_m1_ap" => "M5 AT",
        "static_flak18_he" | "static_flak18_ap" => "FLAK 18",
        "static_spg9_frag" | "static_spg9_heat" => "SPG-9",
        "static_zpu4" => "ZPU-4",
        "static_zu232" | "static_zu232_mounted" => "ZU-23",
        "static_flakvierling38" => "FLAK 4X",
        "static_flak38" => "FLAK 38",
        "static_m1939_37mm" => "37MM",
        "static_m167_vads" => "VADS",
        "static_rh202" => "RH 202",
        "static_m51_quad50" => "QUAD .50",
        "static_seasparrow" => "SAM/CIWS",
        "static_phalanx_ciws" => "CIWS",
        "static_sa3_goa" => "SA-3",
        "static_igla_djigit" => "IGLA",
        "static_stinger" => "STINGER",
        "static_dshk" => "DSHK",
        "static_type85_hmg" => "HMG",
        "static_mg42_bunker" => "MG 42",
        "static_m1919_bunker" => "M1919",
        "static_gpmg_bunker" => "MG",
        "atgm_tow" => "TOW",
        "atgm_milan" => "MILAN",
        "atgm_hj8" => "HJ-8",
        "atgm_spike" => "SPIKE",
        "mortar_m252" => "M252",
        _ => "GUN",
    }
}

struct SectorStyle {
    radius_px: f32,
    color: Color32,
    fill_alpha: u8,
    edge_alpha: u8,
    edge_width: f32,
}

fn draw_traverse_sector(
    painter: &Painter,
    origin: Pos2,
    facing_deg: f64,
    yaw_min_deg: f64,
    yaw_max_deg: f64,
    style: SectorStyle,
) {
    let span = (yaw_max_deg - yaw_min_deg).clamp(1.0, 359.0);
    let steps = ((span / 5.0).ceil() as usize).clamp(8, 72);
    let mut arc_pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let az = (facing_deg + yaw_min_deg + span * (i as f64 / steps as f64)).to_radians();
        let (s, c) = az.sin_cos();
        arc_pts.push(origin + Offset::new((s * f64::from(style.radius_px)) as f32, (-c * f64::from(style.radius_px)) as f32));
    }
    let fill = faded(style.color, style.fill_alpha);
    let mut mesh = Mesh::default();
    mesh.colored_vertex(origin, fill);
    for &p in &arc_pts {
        mesh.colored_vertex(p, fill);
    }
    for i in 0..steps {
        mesh.add_triangle(0, (i + 1) as u32, (i + 2) as u32);
    }
    painter.add(Shape::mesh(mesh));
    let edge = Stroke::new(style.edge_width, faded(style.color, style.edge_alpha));
    painter.line_segment([origin, arc_pts[0]], edge);
    painter.line_segment([origin, *arc_pts.last().unwrap()], edge);
    painter.add(Shape::line(arc_pts, Stroke::new(1.0, faded(style.color, style.edge_alpha))));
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

    fn base(
        &self,
        contours: bool,
        opacity: f32,
        buildings: bool,
        flow_tex: Option<&TextureHandle>,
    ) {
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
        if buildings {
            if let Some(tex) = &self.map.buildings {
                self.painter.image(tex.id(), whole, uv, Color32::WHITE);
            }
        }
        if let Some(tex) = flow_tex {
            self.painter.image(tex.id(), whole, uv, Color32::WHITE);
        }
    }

    /// BF5 translucent Dome of Death (DOD) polygons using cached ear-clipping triangles
    /// so concave BF2 polygons render cleanly with zero per-frame triangulation work.
    fn dod_zones(&self, cached: &CachedDodLayer) {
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
        for zone in &cached.zones {
            if zone.map_pts.len() < 3 {
                continue;
            }
            let base = match zone.team {
                DodTeam::Team2 => DARK.friendly,
                DodTeam::Team1 => DARK.danger,
            };
            let fill = faded(base, 31); // ~12% translucent BF5 wash
            let border = Stroke::new(1.5, faded(base, 195));
            let screen_pts: Vec<Pos2> = zone.map_pts.iter().map(|&p| self.at(p)).collect();
            if !zone.triangles.is_empty() {
                let mut mesh = Mesh::default();
                mesh.vertices.reserve(screen_pts.len());
                for &pos in &screen_pts {
                    mesh.colored_vertex(pos, fill);
                }
                mesh.indices.reserve(zone.triangles.len() * 3);
                for &[a, b, c] in &zone.triangles {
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
        let step = cell / 3.0;
        if step <= 0.0 {
            return;
        }
        // Cull to the visible viewport grid indices instead of looping over all 1,521 cells.
        let top_left = self.view.to_world(self.rect, self.rect.min);
        let bottom_right = self.view.to_world(self.rect, self.rect.max);
        let x0 = ((top_left.x - start) / step).floor().clamp(0.0, 38.0) as u32;
        let x1 = ((bottom_right.x - start) / step).ceil().clamp(0.0, 38.0) as u32;
        let y0 = ((top_left.y - start) / step).floor().clamp(0.0, 38.0) as u32;
        let y1 = ((bottom_right.y - start) / step).ceil().clamp(0.0, 38.0) as u32;
        for y in y0..=y1 {
            let wy = start + (f64::from(y) + 0.5) * step;
            for x in x0..=x1 {
                let wx = start + (f64::from(x) + 0.5) * step;
                let at = self.at(Vec2::new(wx, wy));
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
    }

    /// Minimal smoked-glass grid index ticks pinned cleanly to the visible
    /// minimap edges (never floating inside empty viewport gutters).
    fn grid_edge_ticks(&self, start: f64, cell: f64) {
        let size = self.map.info.size;
        let whole = Rect::from_min_max(
            self.at(Vec2::new(0.0, 0.0)),
            self.at(Vec2::new(size, size)),
        );
        let bounds = whole.intersect(self.rect);
        if !bounds.is_positive() {
            return;
        }
        let font = FontId::monospace(11.0);
        let style = TagStyle::glass(DARK.text, DARK.hairline);
        for (index, column) in GRID_COLUMNS.iter().enumerate() {
            let middle = start + (index as f64 + 0.5) * cell;
            let x = self.at(Vec2::new(middle, 0.0)).x;
            let y = self.at(Vec2::new(0.0, middle)).y;
            if bounds.x_range().contains(x) {
                self.tag(
                    pos2(x, bounds.top() + 1.0),
                    Align2::CENTER_TOP,
                    column.to_string(),
                    style,
                    font.clone(),
                );
            }
            if bounds.y_range().contains(y) {
                self.tag(
                    pos2(bounds.left() + 1.0, y),
                    Align2::LEFT_CENTER,
                    (index + 1).to_string(),
                    style,
                    font.clone(),
                );
            }
        }
    }

    /// Live terrain-adjusted outer reach contour (contrast-safe in both Dark
    /// and Light themes, including off-map gutters), faint flat-ground
    /// reference when terrain relief shifts reach, and inner dead zone.
    fn rings(&self, shooter: Vec2, env: &CachedEnvelope) {
        let centre = self.at(shooter);
        let (flat_color, reach_halo, reach_stroke) = if self.dark {
            (
                Color32::from_white_alpha(44),
                None,
                Stroke::new(1.25, Color32::from_white_alpha(165)),
            )
        } else {
            (
                Color32::from_black_alpha(75),
                Some(Stroke::new(3.0, Color32::from_white_alpha(150))),
                Stroke::new(1.5, faded(self.colours.inverted_bg, 210)),
            )
        };
        if env.terrain_ring.len() >= 3 {
            if env.terrain_varies {
                let flat_ref = Stroke::new(1.0, flat_color);
                self.painter
                    .circle_stroke(centre, self.view.length(env.far_flat), flat_ref);
            }
            let screen_ring: Vec<Pos2> = env.terrain_ring.iter().map(|&p| self.at(p)).collect();
            if let Some(halo) = reach_halo {
                self.painter
                    .add(Shape::closed_line(screen_ring.clone(), halo));
            }
            self.painter.add(Shape::closed_line(screen_ring, reach_stroke));
        } else {
            let radius = self.view.length(env.far_flat);
            if let Some(halo) = reach_halo {
                self.painter.circle_stroke(centre, radius, halo);
            }
            self.painter.circle_stroke(centre, radius, reach_stroke);
        }
        if env.near_flat > 5.0 {
            let dead = Stroke::new(1.0, faded(self.colours.danger, 165));
            self.painter
                .circle_stroke(centre, self.view.length(env.near_flat), dead);
        }
    }

    /// Reverse-solved Fire-From Ring around `T1`:
    /// - solid BF5 cyan for clear flat parking spots
    /// - amber dashed for sloped terrain (pitch/roll warning)
    /// - broken / faint crimson hairline across ridges & DODs
    fn park_ring(&self, ring: &FireFromRing, shooter: Option<Vec2>) {
        const AMBER: Color32 = Color32::from_rgb(0xF5, 0xA6, 0x23);
        const MAX_JUMP_M: f64 = 180.0;

        let n = ring.samples.len();
        if n < 3 {
            return;
        }
        let mut dashed_shapes = Vec::new();
        for i in 0..n {
            let a = &ring.samples[i];
            let b = &ring.samples[(i + 1) % n];
            let (Some(pa), Some(pb)) = (a.point, b.point) else {
                continue;
            };
            if calculate_distance(pa.x, pa.y, pb.x, pb.y) > MAX_JUMP_M {
                continue;
            }
            let (sa, sb) = (self.at(pa), self.at(pb));
            let worst = match (a.status, b.status) {
                (ParkStatus::BlockedOrDod, _) | (_, ParkStatus::BlockedOrDod) => {
                    ParkStatus::BlockedOrDod
                }
                (ParkStatus::Sloped, _) | (_, ParkStatus::Sloped) => ParkStatus::Sloped,
                (ParkStatus::Clear, ParkStatus::Clear) => ParkStatus::Clear,
            };
            match worst {
                ParkStatus::Clear => {
                    self.painter
                        .line_segment([sa, sb], Stroke::new(4.2, TAG_BG));
                    self.painter
                        .line_segment([sa, sb], Stroke::new(2.25, DARK.friendly));
                }
                ParkStatus::Sloped => {
                    self.painter
                        .line_segment([sa, sb], Stroke::new(3.5, faded(TAG_BG, 160)));
                    Shape::dashed_line_many(
                        &[sa, sb],
                        Stroke::new(2.0, AMBER),
                        6.0,
                        4.0,
                        &mut dashed_shapes,
                    );
                }
                ParkStatus::BlockedOrDod => {
                    self.painter
                        .line_segment([sa, sb], Stroke::new(1.0, faded(DARK.danger, 85)));
                }
            }
        }
        if !dashed_shapes.is_empty() {
            self.painter.extend(dashed_shapes);
        }

        // Subtle nearest-clear parking tick when `YOU` is placed.
        if let Some(you) = shooter {
            let nearest = ring
                .samples
                .iter()
                .filter_map(|s| s.point.map(|p| (s.status, p, calculate_distance(you.x, you.y, p.x, p.y))))
                .filter(|(st, _, _)| *st == ParkStatus::Clear)
                .min_by(|a, b| a.2.total_cmp(&b.2))
                .or_else(|| {
                    ring.samples
                        .iter()
                        .filter_map(|s| {
                            s.point.map(|p| (s.status, p, calculate_distance(you.x, you.y, p.x, p.y)))
                        })
                        .filter(|(st, _, _)| *st == ParkStatus::Sloped)
                        .min_by(|a, b| a.2.total_cmp(&b.2))
                });
            if let Some((_, spot, dist)) = nearest {
                let p_screen = self.at(spot);
                self.painter.add(Shape::convex_polygon(
                    diamond(p_screen, 5.0),
                    DARK.text,
                    Stroke::new(1.5, DARK.inverted_fg),
                ));
                if dist > 15.0 {
                    let you_screen = self.at(you);
                    let guide = Shape::dashed_line(
                        &[you_screen, p_screen],
                        Stroke::new(1.0, Color32::from_white_alpha(105)),
                        4.0,
                        4.0,
                    );
                    self.painter.extend(guide);
                    // Offset vertically away from `YOU` pin so the right-anchored `YOU` tag never collides.
                    let (tag_pos, anchor) = if (p_screen - you_screen).y >= 0.0 {
                        (p_screen + Offset::new(0.0, 14.0), Align2::CENTER_TOP)
                    } else {
                        (p_screen + Offset::new(0.0, -14.0), Align2::CENTER_BOTTOM)
                    };
                    self.tag(
                        tag_pos,
                        anchor,
                        format!("{dist:.0} M"),
                        TagStyle::glass(DARK.friendly, faded(DARK.friendly, 150)),
                        FontId::monospace(10.0),
                    );
                }
            }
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
            FontId::new(11.0, semibold_family()),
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
                fg: self.colours.on_danger,
                bg: self.colours.danger_bg,
                border: self.colours.danger_bg,
            }
        } else {
            TagStyle::glass(DARK.danger, faded(DARK.danger, 140))
        };
        self.tag(
            centre + Offset::new(0.0, -radius - 11.0),
            Align2::CENTER_CENTER,
            code,
            style,
            FontId::new(11.0, semibold_family()),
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
            let mut text = format!("{grid}  {height:.1} M");
            if let Some(roof) = crate::buildings::roof_hint_at(self.map.dsm.as_ref(), spot) {
                text += &format!("  |  ROOF +{roof:.1} M");
            }
            self.tag(
                c + Offset::new(0.0, outer + 8.0),
                Align2::CENTER_TOP,
                text,
                TagStyle::glass(DARK.text, DARK.hairline),
                FontId::monospace(11.0),
            );
        }
    }

    /// Map-spawned static emplacements with team-colored square BF5 markers,
    /// directional barrel facing ticks, subtle limited-traverse wedges, and
    /// full range + horizontal traverse sector on the snapped gun.
    fn emplacements(
        &self,
        layer: &DodLayer,
        weapons: &WeaponsConfig,
        snapped_idx: Option<usize>,
        snapped_range_m: Option<f64>,
    ) {
        if layer.emplacements.is_empty() {
            return;
        }
        let size = self.map.info.size;
        let whole = Rect::from_min_max(
            self.at(Vec2::new(0.0, 0.0)),
            self.at(Vec2::new(size, size)),
        );
        let map_clip = whole.intersect(self.rect);
        let sector_painter = if map_clip.is_positive() {
            self.painter.with_clip_rect(map_clip)
        } else {
            self.painter.clone()
        };
        let show_tags = self.view.zoom >= 0.35;
        for (idx, emp) in layer.emplacements.iter().enumerate() {
            let is_snapped = snapped_idx == Some(idx);
            let origin = self.at(emp.map_xy(size));
            if !is_snapped && !self.rect.expand(36.0).contains(origin) {
                continue;
            }
            let colour = match emp.team {
                2 => DARK.friendly,
                1 => DARK.danger,
                _ => DARK.text,
            };
            let weapon = weapons.by_id(&emp.weapon_id);
            let facing = f64::from(emp.yaw_deg);

            if let Some(w) = weapon {
                if let (Some(ymin), Some(ymax)) = (w.yaw_min_deg, w.yaw_max_deg) {
                    if w.has_limited_traverse() {
                        if is_snapped {
                            let r_m = snapped_range_m.unwrap_or(1500.0);
                            let r_px = self.view.length(r_m).max(40.0);
                            draw_traverse_sector(
                                &sector_painter,
                                origin,
                                facing,
                                ymin,
                                ymax,
                                SectorStyle {
                                    radius_px: r_px,
                                    color: colour,
                                    fill_alpha: 22,
                                    edge_alpha: 200,
                                    edge_width: 1.5,
                                },
                            );
                        } else {
                            draw_traverse_sector(
                                &sector_painter,
                                origin,
                                facing,
                                ymin,
                                ymax,
                                SectorStyle {
                                    radius_px: 22.0,
                                    color: colour,
                                    fill_alpha: 18,
                                    edge_alpha: 115,
                                    edge_width: 1.0,
                                },
                            );
                        }
                    }
                }
            }

            // Directional barrel facing tick.
            let (s, c) = facing.to_radians().sin_cos();
            let barrel_len = if is_snapped { 15.0 } else { 11.0 };
            let tip = origin + Offset::new((s * barrel_len) as f32, (-c * barrel_len) as f32);
            self.painter
                .line_segment([origin, tip], Stroke::new(3.5, DARK.inverted_fg));
            self.painter
                .line_segment([origin, tip], Stroke::new(1.5, colour));

            // Razor-sharp square BF5 turret base pin.
            let half = if is_snapped { 4.5 } else { 3.5 };
            let box_rect = Rect::from_center_size(origin, Offset::splat(half * 2.0));
            self.painter.rect_filled(box_rect, 0.0, colour);
            self.painter.rect_stroke(
                box_rect,
                0.0,
                Stroke::new(1.25, DARK.inverted_fg),
                StrokeKind::Outside,
            );
            if is_snapped {
                let outer = box_rect.expand(4.0);
                self.painter.rect_stroke(
                    outer,
                    0.0,
                    Stroke::new(1.25, DARK.text),
                    StrokeKind::Outside,
                );
            }

            if show_tags || is_snapped {
                let tag = short_emplacement_tag(&emp.weapon_id).to_owned();
                let anchor_pos = origin + Offset::new(0.0, half + 8.0);
                let style = if is_snapped {
                    TagStyle {
                        fg: DARK.inverted_fg,
                        bg: DARK.text,
                        border: DARK.text,
                    }
                } else {
                    TagStyle::glass(colour, faded(colour, 130))
                };
                self.tag(
                    anchor_pos,
                    Align2::CENTER_TOP,
                    tag,
                    style,
                    FontId::new(9.5, semibold_family()),
                );
            }
        }
    }

    /// Grid, height and, once placed, distance and bearing.
    fn under_pointer(&self, pointer: Pos2, shooter: Option<Vec2>, hover_note: Option<&str>) {
        let spot = self.view.to_world(self.rect, pointer);
        let size = self.map.info.size;
        if !(0.0..=size).contains(&spot.x) || !(0.0..=size).contains(&spot.y) {
            return;
        }
        let grid = xy_to_grid(spot.x, spot.y, size)
            .map_or_else(|_| "OFF GRID".to_owned(), |g| g.to_string());
        let height = self.map.ground.elevation_at(spot.x, spot.y);
        let mut text = format!("{grid}  {height:.1} M");
        if let Some(roof) = crate::buildings::roof_hint_at(self.map.dsm.as_ref(), spot) {
            text += &format!("  |  ROOF +{roof:.1} M");
        }
        if let Some(from) = shooter {
            let distance = calculate_distance(from.x, from.y, spot.x, spot.y);
            let azimuth = calculate_azimuth(from.x, from.y, spot.x, spot.y);
            text += &format!("  |  {distance:.0} M  {azimuth:.0}°");
        }
        if let Some(note) = hover_note {
            text += &format!("  |  {note}");
        }
        let corner = self.rect.left_bottom() + Offset::new(8.0, -8.0);
        self.tag(
            corner,
            Align2::LEFT_BOTTOM,
            text,
            TagStyle::glass(DARK.text, DARK.hairline),
            FontId::monospace(12.0),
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
        let colours = theme::palette(self.settings.dark);
        let sheet = Sheet {
            painter: ui.painter_at(rect),
            rect,
            view,
            map,
            colours,
            dark: self.settings.dark,
        };
        sheet.base(
            self.settings.contours,
            self.settings.contour_opacity,
            self.settings.buildings,
            if self.settings.flow_enabled {
                self.flow.texture()
            } else {
                None
            },
        );
        if self.settings.dod {
            if let Some(cached) = &self.dod_cache {
                sheet.dod_zones(cached);
            }
        }
        if self.settings.grid {
            sheet.grid(self.settings.grid_labels);
        }
        if self.settings.emplacements {
            if let Some(layer) = self.active_dod_layer() {
                let snapped_range = self.envelope_cache.as_ref().map(|e| e.far_flat).or_else(|| {
                    self.snapped_emplacement().and_then(|_| {
                        range_envelope(self.weapon(), self.setup().base_gravity()).map(|(_, far)| far)
                    })
                });
                sheet.emplacements(layer, &self.weapons, self.snapped_index(), snapped_range);
            }
        }
        self.paint_flow(&sheet);
        self.paint_fire(&sheet, shots);
        if self.canvas.crosshair {
            sheet.center_reticle();
        }
        if let Some(pointer) = pointer {
            let hover_note = self.hovered_emplacement_note(rect, view, pointer);
            sheet.under_pointer(pointer, self.mission.launcher, hover_note.as_deref());
        }
        sheet.scale_bar();
        sheet.painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(1.0, colours.hairline),
            StrokeKind::Inside,
        );
    }

    fn paint_flow(&self, sheet: &Sheet<'_>) {
        if !self.settings.flow_enabled {
            return;
        }
        let size = sheet.map.info.size;
        let layer = self.active_dod_layer();
        if let Some(layer) = layer {
            for cp in &layer.control_points {
                if cp.fixed || !cp.bf2_x.is_finite() || !cp.bf2_z.is_finite() {
                    continue;
                }
                let map_pos = bf2_to_map(f64::from(cp.bf2_x), f64::from(cp.bf2_z), size);
                if !(0.0..=size).contains(&map_pos.x) || !(0.0..=size).contains(&map_pos.y) {
                    continue;
                }
                let screen_pos = sheet.at(map_pos);
                if !sheet.rect.expand(48.0).contains(screen_pos) {
                    continue;
                }
                let selected = self
                    .flow
                    .selected_objectives
                    .get(&cp.id)
                    .copied()
                    .unwrap_or(true);
                let (flag_fill, flag_stroke, tag_style) = if selected {
                    let accent = Color32::from_rgb(0xF5, 0xC4, 0x51);
                    (
                        accent,
                        DARK.inverted_fg,
                        TagStyle::glass(DARK.text, faded(accent, 175)),
                    )
                } else {
                    let dim = faded(DARK.muted, 115);
                    (
                        dim,
                        faded(DARK.inverted_fg, 160),
                        TagStyle {
                            fg: faded(DARK.muted, 160),
                            bg: faded(TAG_BG, 165),
                            border: faded(DARK.hairline, 140),
                        },
                    )
                };
                let pole_bottom = screen_pos + Offset::new(0.0, 5.0);
                let pole_top = screen_pos + Offset::new(0.0, -7.0);
                let flag_tip = screen_pos + Offset::new(8.0, -3.5);
                let flag_mid = screen_pos + Offset::new(0.0, 0.0);
                sheet
                    .painter
                    .line_segment([pole_bottom, pole_top], Stroke::new(3.0, TAG_BG));
                sheet.painter.add(Shape::convex_polygon(
                    vec![pole_top, flag_tip, flag_mid],
                    flag_fill,
                    Stroke::new(1.0, flag_stroke),
                ));
                sheet
                    .painter
                    .line_segment([pole_bottom, pole_top], Stroke::new(1.5, flag_fill));
                if !cp.name.trim().is_empty() {
                    sheet.tag(
                        screen_pos + Offset::new(0.0, 8.0),
                        Align2::CENTER_TOP,
                        cp.name.clone(),
                        tag_style,
                        FontId::new(9.5, semibold_family()),
                    );
                }
            }
        }

        if let Some(target) = self.mission.active_target() {
            let target_screen = sheet.at(target.at);
            let whole = Rect::from_min_max(
                sheet.at(Vec2::new(0.0, 0.0)),
                sheet.at(Vec2::new(size, size)),
            );
            let clip = whole.intersect(sheet.rect);
            let line_painter = clip.is_positive().then(|| sheet.painter.with_clip_rect(clip));
            let mut eta_row = 0usize;
            let mut beach_positions: Vec<Pos2> = Vec::new();
            let mut lz_positions: Vec<Pos2> = Vec::new();
            for (team, color) in [(DodTeam::Team1, DARK.danger), (DodTeam::Team2, DARK.friendly)] {
                if !crate::flow::team_enabled(self.settings.flow_teams, team) {
                    continue;
                }
                let Ok((mover, route)) = self.flow.route_eta(
                    team,
                    self.settings.flow_mover,
                    target.at,
                    &self.movers,
                    sheet.map.dsm.as_ref(),
                ) else {
                    continue;
                };
                if route.legs.is_empty() && route.polyline.is_empty() {
                    continue;
                }

                if let Some(ref painter) = line_painter {
                    if route.legs.is_empty() {
                        draw_clipped_polyline(painter, sheet, &route.polyline, color, size);
                    } else {
                        for leg in &route.legs {
                            if leg.points.is_empty() {
                                continue;
                            }
                            let leg_color = match leg.kind {
                                RouteLegKind::Ground => color,
                                RouteLegKind::Sea => FLOW_SEA_CYAN,
                                RouteLegKind::Air => FLOW_AIR_AMBER,
                            };
                            draw_clipped_polyline(painter, sheet, &leg.points, leg_color, size);
                            if leg.kind == RouteLegKind::Air {
                                let lz_world = leg.points.last().copied().unwrap_or(target.at);
                                let lz_screen = sheet.at(lz_world);
                                if sheet.rect.expand(48.0).contains(lz_screen)
                                    && !lz_positions.iter().any(|p| p.distance(lz_screen) <= 4.0)
                                {
                                    lz_positions.push(lz_screen);
                                    sheet.painter.add(Shape::convex_polygon(
                                        diamond(lz_screen, 5.5),
                                        FLOW_AIR_AMBER,
                                        Stroke::new(1.5, DARK.inverted_fg),
                                    ));
                                    sheet.tag(
                                        lz_screen + Offset::new(0.0, -10.0),
                                        Align2::CENTER_BOTTOM,
                                        "LZ".to_owned(),
                                        TagStyle::glass(FLOW_AIR_AMBER, faded(FLOW_AIR_AMBER, 175)),
                                        FontId::new(9.5, semibold_family()),
                                    );
                                }
                            }
                        }
                    }
                }

                if let Some(beach) = route.transition {
                    let beach_screen = sheet.at(beach);
                    if sheet.rect.expand(48.0).contains(beach_screen)
                        && !beach_positions
                            .iter()
                            .any(|p| p.distance(beach_screen) <= 4.0)
                    {
                        beach_positions.push(beach_screen);
                        sheet.painter.add(Shape::convex_polygon(
                            diamond(beach_screen, 5.5),
                            FLOW_SEA_CYAN,
                            Stroke::new(1.5, DARK.inverted_fg),
                        ));
                        sheet.tag(
                            beach_screen + Offset::new(0.0, -10.0),
                            Align2::CENTER_BOTTOM,
                            "BEACH".to_owned(),
                            TagStyle::glass(FLOW_SEA_CYAN, faded(FLOW_SEA_CYAN, 175)),
                            FontId::new(9.5, semibold_family()),
                        );
                    }
                }

                let label = crate::flow::team_label(team, layer);
                let mover_label = crate::readout::flow_route_label(&self.movers, mover, &route);
                let total_secs = route.eta_s.max(0.0).round() as u64;
                let mins = total_secs / 60;
                let secs = total_secs % 60;
                let text = format!("{label} {mover_label} {mins:02}:{secs:02}");
                let tag_pos = target_screen + Offset::new(0.0, 18.0 + (eta_row as f32) * 20.0);
                sheet.tag(
                    tag_pos,
                    Align2::CENTER_TOP,
                    text,
                    TagStyle::glass(color, faded(color, 160)),
                    FontId::monospace(10.5),
                );
                eta_row += 1;
            }
        }
    }

    fn paint_fire(&self, sheet: &Sheet<'_>, shots: &[Shot]) {
        let mission = &self.mission;
        if let (true, Some(shooter), Some(env)) =
            (self.settings.rings, mission.launcher, &self.envelope_cache)
        {
            sheet.rings(shooter, env);
        }
        if let (true, Some(cached)) = (self.settings.park_ring, &self.park_ring_cache) {
            sheet.park_ring(&cached.ring, mission.launcher);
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

/// Clip a world-space polyline to `[0, size]^2` and paint contiguous visible runs.
fn draw_clipped_polyline(
    painter: &Painter,
    sheet: &Sheet<'_>,
    points: &[Vec2],
    color: Color32,
    size: f64,
) {
    if !size.is_finite() || size <= 0.0 || points.len() < 2 {
        return;
    }
    let mut runs: Vec<Vec<Pos2>> = Vec::new();
    let mut current: Vec<Pos2> = Vec::new();
    let mut last_world: Option<Vec2> = None;

    for seg in points.windows(2) {
        let Some((c0, c1)) = clip_segment_to_map(seg[0], seg[1], size) else {
            if current.len() >= 2 {
                runs.push(std::mem::take(&mut current));
            } else {
                current.clear();
            }
            last_world = None;
            continue;
        };
        if (c1.x - c0.x).hypot(c1.y - c0.y) <= 1e-6 {
            continue;
        }
        let continuous =
            last_world.is_some_and(|prev| (prev.x - c0.x).hypot(prev.y - c0.y) <= 1e-4);
        if !continuous {
            if current.len() >= 2 {
                runs.push(std::mem::take(&mut current));
            } else {
                current.clear();
            }
            current.push(sheet.at(c0));
        }
        current.push(sheet.at(c1));
        last_world = Some(c1);
    }
    if current.len() >= 2 {
        runs.push(current);
    }

    for run in runs {
        painter.add(Shape::line(run.clone(), Stroke::new(4.0, TAG_BG)));
        painter.add(Shape::line(run, Stroke::new(2.0, color)));
    }
}

/// Liang-Barsky clip of `[a, b]` against `[0, size]^2` in world coordinates.
fn clip_segment_to_map(a: Vec2, b: Vec2, size: f64) -> Option<(Vec2, Vec2)> {
    if !a.x.is_finite() || !a.y.is_finite() || !b.x.is_finite() || !b.y.is_finite() {
        return None;
    }
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;
    for (p, q) in [
        (-dx, a.x),
        (dx, size - a.x),
        (-dy, a.y),
        (dy, size - a.y),
    ] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else {
            let r = q / p;
            if p < 0.0 {
                if r > t1 {
                    return None;
                }
                if r > t0 {
                    t0 = r;
                }
            } else {
                if r < t0 {
                    return None;
                }
                if r < t1 {
                    t1 = r;
                }
            }
        }
    }
    (t0 <= t1).then(|| {
        (
            Vec2::new(a.x + t0 * dx, a.y + t0 * dy),
            Vec2::new(a.x + t1 * dx, a.y + t1 * dy),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::clip_segment_to_map;
    use pr_core::Vec2;

    #[test]
    fn clip_segment_to_map_clips_oob_and_rejects_outside() {
        let clipped = clip_segment_to_map(Vec2::new(-500.0, 1024.0), Vec2::new(500.0, 1024.0), 2048.0)
            .expect("crossing segment");
        assert!((clipped.0.x - 0.0).abs() < 1e-6);
        assert!((clipped.0.y - 1024.0).abs() < 1e-6);
        assert!((clipped.1.x - 500.0).abs() < 1e-6);

        let inside = clip_segment_to_map(Vec2::new(100.0, 200.0), Vec2::new(300.0, 400.0), 2048.0)
            .expect("inside segment");
        assert_eq!(inside.0, Vec2::new(100.0, 200.0));
        assert_eq!(inside.1, Vec2::new(300.0, 400.0));

        assert!(
            clip_segment_to_map(Vec2::new(-500.0, 100.0), Vec2::new(-10.0, 200.0), 2048.0)
                .is_none()
        );
        assert!(
            clip_segment_to_map(Vec2::new(f64::NAN, 100.0), Vec2::new(500.0, 100.0), 2048.0)
                .is_none()
        );
    }
}
