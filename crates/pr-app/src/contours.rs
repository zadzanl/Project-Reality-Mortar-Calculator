//! Contour lines drawn from the heightmap, so no contour images are shipped.

use eframe::egui::{Color32, ColorImage};
use pr_core::Heightmap;

const LIGHT_ALPHA: u8 = 110;
const HEAVY_ALPHA: u8 = 200;
/// Every this many lines is a heavy one.
const HEAVY_EVERY: i32 = 3;

/// Metres between lines. The 4 km maps would turn solid black at 5 m.
pub fn interval_for(map_size: f64) -> f64 {
    if map_size > 3000.0 {
        10.0
    } else {
        5.0
    }
}

/// A transparent `pixels` x `pixels` overlay covering the whole map, with
/// white lines for dark terrain pictures and black ones for bright.
pub fn contour_image(ground: &Heightmap, pixels: usize, on_dark: bool) -> ColorImage {
    let shade = if on_dark { u8::MAX } else { 0 };
    let ink = |alpha| Color32::from_rgba_unmultiplied(shade, shade, shade, alpha);
    let (light, heavy_line) = (ink(LIGHT_ALPHA), ink(HEAVY_ALPHA));
    let interval = interval_for(ground.map_size);
    let step = ground.map_size / pixels as f64;
    let band_row = |y: usize| -> Vec<i32> {
        (0..pixels)
            .map(|x| {
                let height =
                    ground.elevation_at((x as f64 + 0.5) * step, (y as f64 + 0.5) * step);
                (height / interval).floor() as i32
            })
            .collect()
    };

    let mut image = vec![Color32::TRANSPARENT; pixels * pixels];
    let mut above = band_row(0);
    for y in 0..pixels {
        let row = band_row(y);
        for x in 0..pixels {
            let here = row[x];
            let left = row[x.saturating_sub(1)];
            let other = if here != left { left } else { above[x] };
            if here != other {
                // The boundary crossed is the floor of the higher band.
                let heavy = here.max(other).rem_euclid(HEAVY_EVERY) == 0;
                image[y * pixels + x] = if heavy { heavy_line } else { light };
            }
        }
        above = row;
    }
    ColorImage::new([pixels, pixels], image)
}
