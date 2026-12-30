//! 16-bit terrain heightmap sampling with bilinear interpolation and directional slope.
//!
//! Default orientation matches live `calculator/static/js/heightmap.js`:
//! PR raw heightmaps store row 0 at the South edge, whereas world Y = 0 is the North edge,
//! so pixel Y is flipped via `flipped_y = (resolution - 1) - pixel_y`.

use crate::SolutionError;

/// In-memory 16-bit square terrain heightmap.
#[derive(Debug, Clone)]
pub struct Heightmap {
    pub resolution: usize,
    pub map_size: f64,
    pub height_scale: f64,
    pub data: Vec<u16>,
    /// Sea or river surface (m); nothing is lower than this.
    pub water_level: Option<f64>,
}

impl Heightmap {
    pub fn new(
        resolution: usize,
        map_size: f64,
        height_scale: f64,
        data: Vec<u16>,
    ) -> Result<Self, SolutionError> {
        if resolution < 2 {
            return Err(SolutionError::InvalidCoordinate(format!(
                "heightmap resolution must be >= 2, got {resolution}"
            )));
        }
        let expected = resolution.checked_mul(resolution).ok_or_else(|| {
            SolutionError::InvalidCoordinate(format!(
                "heightmap resolution {resolution} overflows usize"
            ))
        })?;
        if data.len() != expected {
            return Err(SolutionError::InvalidCoordinate(format!(
                "heightmap data length {} does not match {}x{} ({expected})",
                data.len(),
                resolution,
                resolution
            )));
        }
        if !(map_size.is_finite() && map_size > 0.0 && height_scale.is_finite() && height_scale >= 0.0) {
            return Err(SolutionError::InvalidCoordinate(
                "heightmap map_size and height_scale must be finite and non-negative".into(),
            ));
        }
        Ok(Self {
            resolution,
            map_size,
            height_scale,
            data,
            water_level: None,
        })
    }

    pub fn with_water_level(self, water_level: Option<f64>) -> Self {
        Self { water_level, ..self }
    }

    /// Sample elevation in meters at world `(x, y)` using live `heightmap.js` Y-flip.
    pub fn elevation_at(&self, x: f64, y: f64) -> f64 {
        self.elevation_at_inner(x, y, true)
    }

    /// Sample raw heightmap elevation in meters at world `(x, y)` **without**
    /// clamping up to `water_level` (returns `0.0` for non-finite coordinates).
    pub fn raw_elevation_at(&self, x: f64, y: f64) -> f64 {
        self.raw_elevation_at_inner(x, y, true)
    }

    /// Sample elevation **without** Y-flip (strictly for diagnosing legacy JS test divergence).
    pub fn elevation_at_unflipped(&self, x: f64, y: f64) -> f64 {
        self.elevation_at_inner(x, y, false)
    }

    fn raw_elevation_at_inner(&self, x: f64, y: f64, flip_y: bool) -> f64 {
        if !x.is_finite() || !y.is_finite() {
            return 0.0;
        }
        let cx = x.clamp(0.0, self.map_size);
        let cy = y.clamp(0.0, self.map_size);

        let max_idx = (self.resolution - 1) as f64;
        let ppm = max_idx / self.map_size;
        let px = cx * ppm;
        let py = cy * ppm;
        let sample_y = if flip_y { max_idx - py } else { py };

        (self.bilinear(px, sample_y) / 65535.0) * self.height_scale
    }

    fn elevation_at_inner(&self, x: f64, y: f64, flip_y: bool) -> f64 {
        if !x.is_finite() || !y.is_finite() {
            return self.water_level.unwrap_or(0.0);
        }
        let ground = self.raw_elevation_at_inner(x, y, flip_y);
        match self.water_level {
            Some(water) => ground.max(water),
            None => ground,
        }
    }

    fn bilinear(&self, pixel_x: f64, pixel_y: f64) -> f64 {
        let max_i = self.resolution - 1;
        let px = pixel_x.clamp(0.0, max_i as f64);
        let py = pixel_y.clamp(0.0, max_i as f64);

        let x0 = (px.floor() as usize).min(max_i);
        let y0 = (py.floor() as usize).min(max_i);
        let x1 = (x0 + 1).min(max_i);
        let y1 = (y0 + 1).min(max_i);

        let fx = px - x0 as f64;
        let fy = py - y0 as f64;

        let w = self.resolution;
        let tl = self.data[y0 * w + x0] as f64;
        let tr = self.data[y0 * w + x1] as f64;
        let bl = self.data[y1 * w + x0] as f64;
        let br = self.data[y1 * w + x1] as f64;

        let top = tl + fx * (tr - tl);
        let bottom = bl + fx * (br - bl);
        top + fy * (bottom - top)
    }

    /// Estimate vehicle chassis pitch slope (degrees) along `azimuth_deg` (0°=N, 90°=E)
    /// over a half-wheelbase span (`sample_span_m`, typically 2.5 m).
    ///
    /// Positive degrees = terrain slopes UP in the firing direction (vehicle nose-up,
    /// adding to world launch elevation).
    pub fn slope_along_azimuth_deg(&self, x: f64, y: f64, azimuth_deg: f64, sample_span_m: f64) -> f64 {
        let span = sample_span_m.max(0.5);
        let az = azimuth_deg.to_radians();
        // +X East = sin(az), +Y South = -cos(az)
        let dir_x = az.sin();
        let dir_y = -az.cos();

        let z_ahead = self.elevation_at(x + dir_x * span, y + dir_y * span);
        let z_behind = self.elevation_at(x - dir_x * span, y - dir_y * span);

        ((z_ahead - z_behind) / (2.0 * span)).atan().to_degrees()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_elevation_at_ignores_water_level_and_handles_non_finite() {
        // Row 0 = South edge, Row 1 = North edge.
        // Put low terrain (0) on North (y=0, row 1) and high terrain (65535) on South (y=100, row 0).
        let hm = Heightmap::new(2, 100.0, 100.0, vec![65535, 65535, 0, 0])
            .expect("valid heightmap")
            .with_water_level(Some(25.0));

        assert!((hm.raw_elevation_at(50.0, 0.0) - 0.0).abs() < 1e-9);
        assert!((hm.elevation_at(50.0, 0.0) - 25.0).abs() < 1e-9);
        assert!((hm.raw_elevation_at(50.0, 100.0) - 100.0).abs() < 1e-9);
        assert!((hm.elevation_at(50.0, 100.0) - 100.0).abs() < 1e-9);

        assert_eq!(hm.raw_elevation_at(f64::NAN, 50.0), 0.0);
        assert_eq!(hm.raw_elevation_at(50.0, f64::INFINITY), 0.0);
        assert_eq!(hm.elevation_at(f64::NAN, 50.0), 25.0);
    }
}
