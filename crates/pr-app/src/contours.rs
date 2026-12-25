//! Dynamic reproduction of the pre-PR #21 `contourmap.png` visual style
//! (`processor/generate_contours.ipynb`): normalized Blue -> Green -> Yellow ->
//! Red elevation heatmap with thin `#404040` (60% alpha) minor contours and
//! thick 2px `#000000` major index contours every 3rd line.
//!
//! Computed from the heightmap on load so `.prmap` v1 stays unchanged and no
//! static contour PNGs are shipped.

use eframe::egui::{Color32, ColorImage};
use pr_core::Heightmap;

/// Every this many lines is a heavy black index contour (15 m / 30 m).
const HEAVY_EVERY: i32 = 3;

const KIND_NONE: u8 = 0;
const KIND_LIGHT: u8 = 1;
const KIND_HEAVY: u8 = 2;

/// Metres between lines. The 4 km maps would turn solid black at 5 m.
pub fn interval_for(map_size: f64) -> f64 {
    if map_size > 3000.0 {
        10.0
    } else {
        5.0
    }
}

/// Exact linear RGB stops from pre-PR #21 `create_terrain_colormap()`:
/// `0.0 = #0000FF`, `0.33 = #00FF00`, `0.66 = #FFFF00`, `1.0 = #FF0000`.
fn terrain_rgb(t: f32) -> [u8; 3] {
    let t = t.clamp(0.0, 1.0);
    if t <= 0.33 {
        let u = t / 0.33;
        [0, (u * 255.0).round() as u8, ((1.0 - u) * 255.0).round() as u8]
    } else if t <= 0.66 {
        let u = (t - 0.33) / 0.33;
        [(u * 255.0).round() as u8, 255, 0]
    } else {
        let u = (t - 0.66) / 0.34;
        [255, ((1.0 - u) * 255.0).round() as u8, 0]
    }
}

/// Composite pre-PR #21 thin line ink (`#404040` at `alpha = 0.6`) over `bg`.
fn blend_thin_line(bg: [u8; 3]) -> Color32 {
    let mix = |c: u8| (0.4 * f32::from(c) + 0.6 * 64.0).round() as u8;
    Color32::from_rgb(mix(bg[0]), mix(bg[1]), mix(bg[2]))
}

/// An opaque `pixels` x `pixels` pre-PR #21 contour map covering the whole map
/// (or fully transparent on flat terrain so flat maps are not flooded blue).
/// Returning opaque pixels lets `Sheet::base`'s `contour_opacity` cleanly dial
/// from overlay (`0.5` default) to full standalone heatmap (`1.0`).
pub fn contour_image(ground: &Heightmap, pixels: usize, _on_dark: bool) -> ColorImage {
    if pixels == 0 {
        return ColorImage::new([0, 0], Vec::new());
    }
    let count = pixels * pixels;
    let step = ground.map_size / pixels as f64;

    // Pass 1: sample heightmap once to get elevation bounds for colormap scaling.
    let mut heights = Vec::with_capacity(count);
    let mut min_elev = f64::INFINITY;
    let mut max_elev = f64::NEG_INFINITY;
    for y in 0..pixels {
        let my = (y as f64 + 0.5) * step;
        for x in 0..pixels {
            let h = ground.elevation_at((x as f64 + 0.5) * step, my);
            min_elev = min_elev.min(h);
            max_elev = max_elev.max(h);
            heights.push(h);
        }
    }
    let span = max_elev - min_elev;
    if !span.is_finite() || span < 1e-3 {
        return ColorImage::new([pixels, pixels], vec![Color32::TRANSPARENT; count]);
    }

    // Pass 2: classify band crossings per axis so heavy index lines stay 2px
    // wide across the boundary (matching matplotlib `linewidth=1.5`).
    let interval = interval_for(ground.map_size);
    let band_at = |idx: usize| (heights[idx] / interval).floor() as i32;
    let mut kinds = vec![KIND_NONE; count];
    for y in 0..pixels {
        let row_base = y * pixels;
        for x in 0..pixels {
            let idx = row_base + x;
            let here = band_at(idx);
            if x > 0 {
                let left = band_at(idx - 1);
                if here != left {
                    if here.max(left).rem_euclid(HEAVY_EVERY) == 0 {
                        kinds[idx] = KIND_HEAVY;
                        kinds[idx - 1] = KIND_HEAVY;
                    } else {
                        kinds[idx] = kinds[idx].max(KIND_LIGHT);
                    }
                }
            }
            if y > 0 {
                let up = band_at(idx - pixels);
                if here != up {
                    if here.max(up).rem_euclid(HEAVY_EVERY) == 0 {
                        kinds[idx] = KIND_HEAVY;
                        kinds[idx - pixels] = KIND_HEAVY;
                    } else {
                        kinds[idx] = kinds[idx].max(KIND_LIGHT);
                    }
                }
            }
        }
    }

    // Pass 3: paint heatmap background with thin `#404040` and thick `#000000` lines.
    let mut image = Vec::with_capacity(count);
    for idx in 0..count {
        let pixel = match kinds[idx] {
            KIND_HEAVY => Color32::BLACK,
            KIND_LIGHT => blend_thin_line(terrain_rgb(((heights[idx] - min_elev) / span) as f32)),
            _ => {
                let [r, g, b] = terrain_rgb(((heights[idx] - min_elev) / span) as f32);
                Color32::from_rgb(r, g, b)
            }
        };
        image.push(pixel);
    }
    ColorImage::new([pixels, pixels], image)
}
