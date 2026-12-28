//! Tactical building-height overlay rasterization and rooftop hint helpers.
//!
//! Downsamples the full 1 m CPU [`DsmGrid`] via conservative max-pooling into a
//! capped `<= 1024x1024` RGBA [`ColorImage`] so GPU texture memory stays small
//! even on 4 km maps while CPU profile, hover, and DDA queries keep full 1 m detail.

use eframe::egui::{Color32, ColorImage};
use pr_core::{DsmGrid, Vec2};

/// Maximum building overlay texture dimension on a side (matches `MAX_CONTOUR_PIXELS`).
pub const MAX_BUILDING_TEX_PIXELS: usize = 1024;

/// Map a quantized structure height (m AGL) to a crisp tactical amber/ochre tier
/// that contrasts cleanly against minimaps without clashing with Friendly Blue or Enemy Red.
fn building_color(agl_m: f64) -> Color32 {
    if agl_m <= 0.0 {
        Color32::TRANSPARENT
    } else if agl_m < 6.0 {
        Color32::from_rgba_unmultiplied(235, 195, 95, 145)
    } else if agl_m < 15.0 {
        Color32::from_rgba_unmultiplied(245, 145, 55, 175)
    } else if agl_m < 30.0 {
        Color32::from_rgba_unmultiplied(255, 98, 42, 200)
    } else {
        Color32::from_rgba_unmultiplied(255, 228, 120, 225)
    }
}

/// Build a capped `<= 1024x1024` max-pooled RGBA overlay image from a [`DsmGrid`].
pub fn buildings_image(dsm: &DsmGrid) -> ColorImage {
    let grid = usize::from(dsm.grid_size());
    if grid == 0 {
        return ColorImage::new([0, 0], Vec::new());
    }
    let dim = grid.min(MAX_BUILDING_TEX_PIXELS);
    let step_m = dsm.height_step_m();
    let mut pixels = vec![Color32::TRANSPARENT; dim * dim];

    for py in 0..dim {
        let y0 = py * grid / dim;
        let y1 = ((py + 1) * grid / dim).max(y0 + 1).min(grid);
        let row_base = py * dim;
        for px in 0..dim {
            let x0 = px * grid / dim;
            let x1 = ((px + 1) * grid / dim).max(x0 + 1).min(grid);
            let mut max_raw = 0u8;
            for iy in y0..y1 {
                for ix in x0..x1 {
                    max_raw = max_raw.max(dsm.raw_at_cell(ix, iy));
                }
            }
            if max_raw > 0 {
                pixels[row_base + px] = building_color(f64::from(max_raw) * step_m);
            }
        }
    }

    ColorImage::new([dim, dim], pixels)
}

/// Rooftop height above bare terrain at `xy` (m AGL), or `None` when on bare ground.
pub fn roof_hint_at(dsm: Option<&DsmGrid>, xy: Vec2) -> Option<f64> {
    let agl = dsm?.height_agl_at(xy.x, xy.y);
    (agl > 0.0).then_some(agl)
}
