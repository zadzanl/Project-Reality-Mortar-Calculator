//! Pan and zoom: where a spot on the map lands on screen, and back.

use eframe::egui::{Pos2, Rect, Vec2 as Offset};
use pr_core::Vec2;

/// Most screen points per metre; supports deep zoom (`28 px/m`) onto individual
/// building rooftops and compound walls.
pub const MAX_ZOOM: f64 = 28.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MapView {
    /// Map position (m) shown in the middle of the canvas.
    pub centre: Vec2,
    /// Screen points per metre.
    pub zoom: f64,
}

fn fit_zoom(map_size: f64, canvas: Rect) -> f64 {
    f64::from(canvas.width().min(canvas.height()).max(64.0)) / map_size
}

impl MapView {
    /// The whole map, as large as the canvas allows.
    pub fn fit(map_size: f64, canvas: Rect) -> Self {
        Self {
            centre: Vec2::new(map_size / 2.0, map_size / 2.0),
            zoom: fit_zoom(map_size, canvas),
        }
    }

    pub fn to_screen(self, canvas: Rect, world: Vec2) -> Pos2 {
        canvas.center()
            + Offset::new(
                self.length(world.x - self.centre.x),
                self.length(world.y - self.centre.y),
            )
    }

    pub fn to_world(self, canvas: Rect, screen: Pos2) -> Vec2 {
        let from_middle = screen - canvas.center();
        Vec2::new(
            self.centre.x + f64::from(from_middle.x) / self.zoom,
            self.centre.y + f64::from(from_middle.y) / self.zoom,
        )
    }

    /// Screen points covering `metres`.
    pub fn length(self, metres: f64) -> f32 {
        (metres * self.zoom) as f32
    }

    /// Zoom by `factor`, keeping what is under `anchor` where it is.
    pub fn zoomed(self, canvas: Rect, anchor: Pos2, factor: f64, map_size: f64) -> Self {
        let held = self.to_world(canvas, anchor);
        let lowest = (fit_zoom(map_size, canvas) * 0.5).min(MAX_ZOOM);
        let zoom = (self.zoom * factor).clamp(lowest, MAX_ZOOM);
        let from_middle = anchor - canvas.center();
        let centre = Vec2::new(
            held.x - f64::from(from_middle.x) / zoom,
            held.y - f64::from(from_middle.y) / zoom,
        );
        Self { centre, zoom }.kept_on_map(map_size)
    }

    /// Follow a drag of `by` screen points.
    pub fn panned(self, by: Offset, map_size: f64) -> Self {
        let centre = Vec2::new(
            self.centre.x - f64::from(by.x) / self.zoom,
            self.centre.y - f64::from(by.y) / self.zoom,
        );
        Self { centre, ..self }.kept_on_map(map_size)
    }

    /// Never scroll the map entirely out of sight.
    fn kept_on_map(self, map_size: f64) -> Self {
        let centre = Vec2::new(
            self.centre.x.clamp(0.0, map_size),
            self.centre.y.clamp(0.0, map_size),
        );
        Self { centre, ..self }
    }

    /// Interpolate between two views with linear centre and log-space zoom.
    pub fn lerp(self, other: Self, t: f64) -> Self {
        let t = t.clamp(0.0, 1.0);
        let centre = Vec2::new(
            self.centre.x + (other.centre.x - self.centre.x) * t,
            self.centre.y + (other.centre.y - self.centre.y) * t,
        );
        let zoom = if self.zoom > 0.0 && other.zoom > 0.0 {
            (self.zoom.ln() + (other.zoom.ln() - self.zoom.ln()) * t).exp()
        } else {
            other.zoom
        };
        Self { centre, zoom }
    }
}
