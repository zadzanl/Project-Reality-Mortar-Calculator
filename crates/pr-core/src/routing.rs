//! Deterministic multi-class ground routing, clearance-aware road navigation,
//! and probabilistic opening-flow likelihood over PR:BF2 terrain.
//!
//! Pure `std` implementation with zero `HashMap`/`HashSet`, zero I/O, and zero
//! threading so results are bit-for-bit reproducible across desktop, Android,
//! and single-threaded WASM.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap, VecDeque};
use std::fmt;
use std::sync::Arc;

use crate::{
    AirFlightProfile, DsmGrid, Heightmap, MoverKind, MoverProfile, RoadClass, RoadGrid, Vec2,
    AIR_SEA_OOB_HALF_MAP_MULT, DSM_TILE_DIM,
};

/// Minimum structure height above bare terrain (m AGL) treated as a ground obstacle.
const DSM_OBSTACLE_MIN_AGL_M: f64 = 1.5;

/// Minimum structure height above bare terrain in decimetres (`1.5 m = 15 dm`).
const DSM_OBSTACLE_MIN_AGL_DM: u16 = 15;

/// Maximum Euclidean escape radius (m) for leaving an overhead-DSM carrier well-dock.
const WELL_DOCK_ESCAPE_RADIUS_M: f64 = 150.0;

/// Maximum cumulative shallow-water wade distance (m) during `Boat -> Foot` landing.
const SHORELINE_WADE_MAX_M: f64 = 32.0;

/// Maximum width in `NavGrid` cells for an `Amphibious` under-bridge swim tunnel.
const BRIDGE_UNDERPASS_MAX_CELLS: isize = 4;

/// Maximum clearance radius tracked by the `0.5 m` Euclidean distance transform (m).
///
/// Matches `MoversConfig`'s `min_width_m <= 8.0` validation ceiling (`2 * 4.0 m = 80 dm`).
const EDT_MAX_DIST_M: f64 = 4.0;
const EDT_MAX_DIST_F32: f32 = 4.0;
const EDT_MAX_DIAM_DM: u8 = 80;

/// Halo width around each active `32x32` 1 m DSM tile (m / 1 m cells).
const EDT_HALO_M: usize = 4;

/// Edge length of one temporary `0.5 m` lattice distance tile (`64x64` vertices = `32x32 m`).
const LATTICE_TILE_DIM: usize = DSM_TILE_DIM * 2;
const LATTICE_TILE_CELLS: usize = LATTICE_TILE_DIM * LATTICE_TILE_DIM;

/// 1 m window span for one active tile plus its 4 m halo on every side (`40x40`).
const WINDOW_1M_DIM: usize = DSM_TILE_DIM + 2 * EDT_HALO_M;

/// `0.5 m` closed vertex lattice span for one `40x40` 1 m window (`81x81`).
const WINDOW_LATTICE_DIM: usize = WINDOW_1M_DIM * 2 + 1;

/// Elevation slack above `water_level` still classified as impassable water (m).
const WATER_TOL_M: f64 = 0.05;

/// Upper bound on `NavGrid` cells per edge (`1024x1024`).
const MAX_NAV_DIM: f64 = 1024.0;

/// Upper bound on source dispersion/escape radius (m).
const MAX_SOURCE_RADIUS_M: f64 = 100.0;

/// Clamping bounds for `flow_likelihood` softmax steepness exponent.
const MIN_EXPONENT: f64 = 0.5;
const MAX_EXPONENT: f64 = 16.0;

/// Max allowed ratio when string-pulling a chord relative to the grid subpath time.
const STRING_PULL_TIME_TOL: f64 = 1.001;

/// Stored half-edge clearance value for edges well outside any obstacle halo.
///
/// Any value `>= 80` passes all valid mover widths (`min_width_m <= 8.0`).
const EDGE_CLEAR_DM: u8 = 255;

/// Fixed canonical outgoing half-edge directions: `[E, S, SE, SW]`.
const CANON_DIRS: [(isize, isize); 4] = [(1, 0), (0, 1), (1, 1), (-1, 1)];

/// Fixed 8-neighbor traversal order for deterministic heap/BFS/flow behavior.
const NEIGHBORS_8: [(isize, isize); 8] = [
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
    (-1, -1),
    (0, -1),
    (1, -1),
];

/// Errors returned while constructing or querying routing fields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoutingError {
    InvalidCellSize,
    DimensionMismatch,
    InvalidHorizon,
    InvalidExponent,
}

impl fmt::Display for RoutingError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCellSize => write!(f, "routing cell size must be finite, positive, and match 1.0 m DSM grid"),
            Self::DimensionMismatch => write!(f, "routing layer extents or dimensions do not match"),
            Self::InvalidHorizon => write!(f, "search horizon must be positive (finite for forward search)"),
            Self::InvalidExponent => write!(f, "flow likelihood exponent must be finite"),
        }
    }
}

impl std::error::Error for RoutingError {}

/// Seed point for forward reachability, reverse objective fields, or flow injection.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Source {
    pub at: Vec2,
    pub radius_m: f64,
    pub start_s: f64,
    pub weight: f64,
}

/// Incremental search progress returned by [`FieldSearch::step`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchStatus {
    InProgress { pops: usize },
    Done,
}

/// Traversal domain mode for [`FieldSearch`] and [`CostField`] route reconstruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DomainMode {
    Ground,
    Sea,
    Amphibious,
}

/// Traversal kind for one leg of a multi-stage [`Route`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RouteLegKind {
    Ground,
    Sea,
    Air,
}

/// One contiguous leg of a [`Route`] (e.g. sea approach vs inland foot leg).
#[derive(Debug, Clone, PartialEq)]
pub struct RouteLeg {
    pub kind: RouteLegKind,
    pub points: Vec<Vec2>,
    pub duration_s: f64,
    pub distance_m: f64,
}

/// Smoothed route produced by [`CostField::route_to`], [`route_boat_to_land`], or [`AirField::route_to`].
#[derive(Debug, Clone, PartialEq)]
pub struct Route {
    pub polyline: Vec<Vec2>,
    pub distance_m: f64,
    pub eta_s: f64,
    /// Pre-departure delay before movement starts (spawn delay + boarding/warmup).
    pub startup_s: f64,
    /// Touchdown / beach disembarkation overhead at the destination.
    pub disembark_s: f64,
    pub source_index: Option<usize>,
    pub legs: Vec<RouteLeg>,
    pub transition: Option<Vec2>,
    pub amphibious: bool,
    pub airframe_label: Option<String>,
}

impl Route {
    /// Active movement / flight duration excluding pre-departure startup and disembarkation.
    pub fn transit_s(&self) -> f64 {
        (self.eta_s - self.startup_s - self.disembark_s).max(0.0)
    }
}

/// Failure reason returned by [`CostField::route_to`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteFailure {
    OutOfBounds,
    StartBlocked,
    GoalBlocked,
    NoPath,
    BeyondHorizon,
}

/// Per-cell terrain, road, water, and 8-connected structure clearance graph.
#[derive(Debug, Clone)]
pub struct NavGrid {
    dim: usize,
    cell_m: f64,
    map_size: f64,
    elev: Vec<f32>,
    road: Vec<u8>,
    water: Vec<bool>,
    /// Canonical outgoing half-edges `[E, S, SE, SW]` in decimetres of bottleneck diameter.
    edge_w_dm: Vec<[u8; 4]>,
    /// Sanitized map water surface elevation (m); non-finite inputs become `None`.
    pub water_level: Option<f64>,
    /// Water depth below `water_level` (m) from unclamped `raw_elevation_at`; `0.0` on dry land.
    pub water_depth_m: Vec<f32>,
    /// Max `.prdsm` height AGL in decimetres within each `NavGrid` cell (`0` when empty).
    pub dsm_max_agl_dm: Vec<u16>,
    /// True when a non-empty `DsmGrid` (`tile_count() > 0`) was supplied at build time.
    pub has_dsm: bool,
}

impl NavGrid {
    /// Default cell edge length (m) targeting a ~512-cell grid with a 4 m floor.
    pub fn default_cell_m(map_size: f64) -> f64 {
        (map_size / 512.0).max(4.0)
    }

    /// Build a routing graph from bare terrain, optional 1 m DSM obstacles, and optional roads.
    pub fn build(
        ground: &Heightmap,
        dsm: Option<&DsmGrid>,
        roads: Option<&RoadGrid>,
        cell_m: f64,
    ) -> Result<Self, RoutingError> {
        if !cell_m.is_finite() || cell_m <= 0.0 || !ground.map_size.is_finite() || ground.map_size <= 0.0 {
            return Err(RoutingError::InvalidCellSize);
        }
        if let Some(d) = dsm {
            if (d.cell_size_m() - 1.0).abs() > 1e-6 {
                return Err(RoutingError::InvalidCellSize);
            }
            if (d.map_extent_m() - ground.map_size).abs() > 1e-3 {
                return Err(RoutingError::DimensionMismatch);
            }
            if usize::from(d.grid_size()).saturating_mul(2) > usize::from(u16::MAX) {
                return Err(RoutingError::DimensionMismatch);
            }
        }
        if let Some(r) = roads {
            if (r.map_extent_m() - ground.map_size).abs() > 1e-3 {
                return Err(RoutingError::DimensionMismatch);
            }
        }

        let dim = (ground.map_size / cell_m).ceil().clamp(1.0, MAX_NAV_DIM) as usize;
        let exact_cell_m = ground.map_size / dim as f64;
        let n = dim * dim;
        let water_level = ground.water_level.filter(|w| w.is_finite());

        let mut elev = Vec::with_capacity(n);
        let mut road = vec![0u8; n];
        let mut water = Vec::with_capacity(n);
        let mut water_depth_m = Vec::with_capacity(n);

        let has_roads = roads.is_some_and(|r| r.tile_count() > 0);
        for iy in 0..dim {
            let cy = (iy as f64 + 0.5) * exact_cell_m;
            let y0 = iy as f64 * exact_cell_m;
            let y1 = (iy + 1) as f64 * exact_cell_m;
            for ix in 0..dim {
                let idx = iy * dim + ix;
                let cx = (ix as f64 + 0.5) * exact_cell_m;
                let x0 = ix as f64 * exact_cell_m;
                let x1 = (ix + 1) as f64 * exact_cell_m;

                let raw_f64 = ground.raw_elevation_at(cx, cy);
                let e_f64 = match water_level {
                    Some(wl) => raw_f64.max(wl),
                    None => raw_f64,
                };
                elev.push(e_f64 as f32);

                let depth = match water_level {
                    Some(wl) => (wl - raw_f64).max(0.0) as f32,
                    None => 0.0,
                };
                water_depth_m.push(depth);

                let max_road = if has_roads {
                    roads.map_or(0, |r| max_road_in_rect(r, x0, y0, x1, y1))
                } else {
                    0
                };
                road[idx] = max_road;

                let is_water = max_road != RoadClass::Bridge as u8
                    && water_level.is_some_and(|w| e_f64 <= w + WATER_TOL_M);
                water.push(is_water);
            }
        }

        let mut edge_w_dm = vec![[0u8; 4]; n];
        for iy in 0..dim {
            for ix in 0..dim {
                let u = iy * dim + ix;
                for (slot, &(dx, dy)) in CANON_DIRS.iter().enumerate() {
                    let nx = ix as isize + dx;
                    let ny = iy as isize + dy;
                    if nx >= 0 && ny >= 0 && (nx as usize) < dim && (ny as usize) < dim {
                        edge_w_dm[u][slot] = EDGE_CLEAR_DM;
                    }
                }
            }
        }

        let has_dsm = dsm.is_some_and(|d| d.tile_count() > 0);
        let mut dsm_max_agl_dm = vec![0u16; n];
        if let Some(d) = dsm {
            if has_dsm {
                compute_dsm_half_edges(d, roads, dim, exact_cell_m, &mut edge_w_dm);
                populate_dsm_max_agl_dm(d, dim, exact_cell_m, &mut dsm_max_agl_dm);
            }
        }

        Ok(Self {
            dim,
            cell_m: exact_cell_m,
            map_size: ground.map_size,
            elev,
            road,
            water,
            edge_w_dm,
            water_level,
            water_depth_m,
            dsm_max_agl_dm,
            has_dsm,
        })
    }

    pub const fn dim(&self) -> usize {
        self.dim
    }

    pub const fn cell_m(&self) -> f64 {
        self.cell_m
    }

    pub const fn map_size(&self) -> f64 {
        self.map_size
    }

    /// World position of the center of cell `idx` (`iy * dim + ix`).
    pub fn cell_center(&self, idx: usize) -> Vec2 {
        let ix = idx % self.dim;
        let iy = idx / self.dim;
        Vec2::new(
            (ix as f64 + 0.5) * self.cell_m,
            (iy as f64 + 0.5) * self.cell_m,
        )
    }

    /// Map world position `p` to `(ix, iy)`, clamping the inclusive SE border.
    pub fn world_to_cell(&self, p: Vec2) -> Option<(usize, usize)> {
        world_to_cell_raw(p, self.dim, self.cell_m, self.map_size)
    }

    /// Evaluate a predicate at each cell center to produce a forbidden-cell mask.
    pub fn forbid_from(&self, f: impl Fn(Vec2) -> bool) -> Vec<bool> {
        let n = self.dim * self.dim;
        let mut out = Vec::with_capacity(n);
        for idx in 0..n {
            out.push(f(self.cell_center(idx)));
        }
        out
    }

    /// Bottleneck corridor diameter (dm) between 8-adjacent cells `u` and `v`.
    ///
    /// Returns `0` for non-adjacent or out-of-bounds indices.
    pub fn edge_w_dm(&self, u: usize, v: usize) -> u8 {
        let n = self.dim * self.dim;
        if u >= n || v >= n {
            return 0;
        }
        let ux = (u % self.dim) as isize;
        let uy = (u / self.dim) as isize;
        let vx = (v % self.dim) as isize;
        let vy = (v / self.dim) as isize;
        match (vx - ux, vy - uy) {
            (1, 0) => self.edge_w_dm[u][0],
            (0, 1) => self.edge_w_dm[u][1],
            (1, 1) => self.edge_w_dm[u][2],
            (-1, 1) => self.edge_w_dm[u][3],
            (-1, 0) => self.edge_w_dm[v][0],
            (0, -1) => self.edge_w_dm[v][1],
            (-1, -1) => self.edge_w_dm[v][2],
            (1, -1) => self.edge_w_dm[v][3],
            _ => 0,
        }
    }

    pub fn road_class_cell(&self, idx: usize) -> RoadClass {
        self.road
            .get(idx)
            .copied()
            .and_then(RoadClass::from_u8)
            .unwrap_or(RoadClass::None)
    }

    pub fn is_water_cell(&self, idx: usize) -> bool {
        self.water.get(idx).copied().unwrap_or(true)
    }

    pub fn elev_at_cell(&self, idx: usize) -> f32 {
        self.elev.get(idx).copied().unwrap_or(0.0)
    }

    /// Elevation (m ASL, floored at `water_level`) at `p`, clamping out-of-bounds
    /// coordinates to the nearest boundary cell of `self.elev`.
    pub fn elev_at_clamped(&self, p: Vec2) -> f64 {
        if self.dim == 0
            || self.elev.len() != self.dim * self.dim
            || !self.cell_m.is_finite()
            || self.cell_m <= 0.0
            || !p.x.is_finite()
            || !p.y.is_finite()
        {
            return self.water_level.unwrap_or(0.0);
        }
        let max_idx = (self.dim - 1) as f64;
        let ix = (p.x / self.cell_m).floor().clamp(0.0, max_idx) as usize;
        let iy = (p.y / self.cell_m).floor().clamp(0.0, max_idx) as usize;
        let e = f64::from(self.elev[iy * self.dim + ix]);
        match self.water_level {
            Some(wl) => e.max(wl),
            None => e,
        }
    }

    /// True if cell `idx` is navigable deep water for a hull requiring `min_depth_m`
    /// and `min_bridge_clearance_m` under `RoadClass::Bridge` spans.
    pub fn is_navigable_water(
        &self,
        idx: usize,
        min_depth_m: f64,
        min_bridge_clearance_m: f64,
    ) -> bool {
        let n = self.dim * self.dim;
        if idx >= n
            || !min_depth_m.is_finite()
            || min_depth_m < 0.0
            || !min_bridge_clearance_m.is_finite()
            || min_bridge_clearance_m < 0.0
        {
            return false;
        }
        let depth = self.water_depth_m[idx];
        if depth <= 0.0 || f64::from(depth) < min_depth_m {
            return false;
        }
        if self.road[idx] == RoadClass::Bridge as u8 {
            !self.has_dsm || f64::from(self.dsm_max_agl_dm[idx]) * 0.1 >= min_bridge_clearance_m
        } else {
            !(self.has_dsm && self.dsm_max_agl_dm[idx] >= DSM_OBSTACLE_MIN_AGL_DM)
        }
    }

    /// True if cell `idx` is a passable shallow coastal shelf (`0.0 < depth < min_depth_m`)
    /// with no bridge deck or `>= 1.5 m` overhead structure.
    pub fn is_shallow_water(&self, idx: usize, min_depth_m: f64) -> bool {
        let n = self.dim * self.dim;
        if idx >= n || !min_depth_m.is_finite() || min_depth_m < 0.0 {
            return false;
        }
        let depth = self.water_depth_m[idx];
        depth > 0.0
            && f64::from(depth) < min_depth_m
            && self.road[idx] != RoadClass::Bridge as u8
            && !(self.has_dsm && self.dsm_max_agl_dm[idx] >= DSM_OBSTACLE_MIN_AGL_DM)
    }

    /// True if cell `idx` is deep water covered by a `>= 1.5 m` `.prdsm` deck/roof
    /// (e.g. a carrier well-dock or covered pier).
    pub fn is_water_with_dsm_roof(&self, idx: usize, min_depth_m: f64) -> bool {
        let n = self.dim * self.dim;
        if idx >= n || !min_depth_m.is_finite() || min_depth_m < 0.0 {
            return false;
        }
        let depth = self.water_depth_m[idx];
        depth > 0.0
            && f64::from(depth) >= min_depth_m
            && self.has_dsm
            && self.dsm_max_agl_dm[idx] >= DSM_OBSTACLE_MIN_AGL_DM
    }

    /// Compute a per-cell helicopter landing-zone clearance mask at `NavGrid` `dim x dim`
    /// resolution using `.prdsm` heights, water depth, and clamped 8-neighbor slope.
    pub fn compute_lz_mask(
        &self,
        _dsm: Option<&DsmGrid>,
        lz_radius_m: f64,
        lz_max_grade_deg: f64,
    ) -> Vec<bool> {
        let dim = self.dim;
        let n = dim * dim;
        if !lz_radius_m.is_finite()
            || lz_radius_m <= 0.0
            || !lz_max_grade_deg.is_finite()
            || lz_max_grade_deg <= 0.0
            || lz_max_grade_deg >= 90.0
        {
            return vec![false; n];
        }

        let mut lattice = vec![f64::INFINITY; n];
        for idx in 0..n {
            let is_obs = self.water_depth_m[idx] > 0.0
                || self.water[idx]
                || (self.has_dsm && self.dsm_max_agl_dm[idx] >= DSM_OBSTACLE_MIN_AGL_DM);
            if is_obs {
                lattice[idx] = 0.0;
            }
        }

        let mut tmp = vec![f64::INFINITY; n];
        let mut f_buf = vec![0.0_f64; dim];
        let mut o_buf = vec![0.0_f64; dim];
        let mut v_buf = vec![0usize; dim];
        let mut z_buf = vec![0.0_f64; dim + 1];
        edt_2d_sq_in_place(
            &mut lattice,
            &mut tmp,
            dim,
            dim,
            &mut f_buf,
            &mut o_buf,
            &mut v_buf,
            &mut z_buf,
        );

        let max_tan = lz_max_grade_deg.to_radians().tan();
        let mut out = vec![false; n];
        for iy in 0..dim {
            for ix in 0..dim {
                let idx = iy * dim + ix;
                if self.water_depth_m[idx] > 0.0
                    || self.water[idx]
                    || (self.has_dsm && self.dsm_max_agl_dm[idx] >= DSM_OBSTACLE_MIN_AGL_DM)
                {
                    continue;
                }
                let sq = lattice[idx];
                let edt_dist_m = if sq.is_finite() {
                    sq.sqrt() * self.cell_m
                } else {
                    f64::INFINITY
                };
                if edt_dist_m < lz_radius_m {
                    continue;
                }

                let z0 = f64::from(self.elev[idx]);
                let mut slope_ok = true;
                for &(dx, dy) in &NEIGHBORS_8 {
                    let nx = ix as isize + dx;
                    let ny = iy as isize + dy;
                    if nx < 0 || ny < 0 || nx as usize >= dim || ny as usize >= dim {
                        continue;
                    }
                    let n_idx = ny as usize * dim + nx as usize;
                    let dist = if dx != 0 && dy != 0 {
                        self.cell_m * std::f64::consts::SQRT_2
                    } else {
                        self.cell_m
                    };
                    let slope = (f64::from(self.elev[n_idx]) - z0).abs() / dist;
                    if !slope.is_finite() || slope > max_tan {
                        slope_ok = false;
                        break;
                    }
                }
                out[idx] = slope_ok;
            }
        }
        out
    }

    #[inline]
    fn is_amphib_water(&self, idx: usize, profile: &MoverProfile) -> bool {
        let n = self.dim * self.dim;
        if idx >= n || self.road[idx] == RoadClass::Bridge as u8 {
            return false;
        }
        self.is_navigable_water(idx, profile.min_depth_m, profile.min_bridge_clearance_m)
            || self.is_shallow_water(idx, profile.min_depth_m)
            || (self.water[idx]
                && self.water_depth_m[idx] <= 0.0
                && !(self.has_dsm && self.dsm_max_agl_dm[idx] >= DSM_OBSTACLE_MIN_AGL_DM))
    }

    #[inline]
    fn is_amphib_ground(&self, idx: usize) -> bool {
        let n = self.dim * self.dim;
        if idx >= n {
            return false;
        }
        (self.water_depth_m[idx] <= 0.0 && !self.water[idx])
            || self.road[idx] == RoadClass::Bridge as u8
    }

    fn road_class_at_world(&self, p: Vec2) -> RoadClass {
        self.world_to_cell(p)
            .map_or(RoadClass::None, |(ix, iy)| self.road_class_cell(iy * self.dim + ix))
    }

    /// Bilinearly sample cell-center elevations so sub-cell chord slope checks
    /// never see artificial cliffs across `NavGrid` cell boundaries.
    fn sample_elev_bilinear(&self, p: Vec2) -> f64 {
        let max_i = (self.dim - 1) as f64;
        let gx = (p.x / self.cell_m - 0.5).clamp(0.0, max_i);
        let gy = (p.y / self.cell_m - 0.5).clamp(0.0, max_i);
        let x0 = gx.floor() as usize;
        let y0 = gy.floor() as usize;
        let x1 = (x0 + 1).min(self.dim - 1);
        let y1 = (y0 + 1).min(self.dim - 1);
        let fx = gx - x0 as f64;
        let fy = gy - y0 as f64;
        let tl = f64::from(self.elev[y0 * self.dim + x0]);
        let tr = f64::from(self.elev[y0 * self.dim + x1]);
        let bl = f64::from(self.elev[y1 * self.dim + x0]);
        let br = f64::from(self.elev[y1 * self.dim + x1]);
        let top = tl + fx * (tr - tl);
        let bot = bl + fx * (br - bl);
        top + fy * (bot - top)
    }
}

/// Compute exact Euclidean distance (m, clamped to `4.0 m`) on the `0.5 m` closed
/// vertex lattice (`(2*w + 1) x (2*h + 1)`) for a `w x h` grid of blocked 1 m squares.
///
/// Exposed hidden for direct oracle verification in integration tests.
#[doc(hidden)]
pub fn edt_05m_window(blocked: &[bool], w: usize, h: usize) -> Vec<f32> {
    assert_eq!(blocked.len(), w * h);
    let lw = w * 2 + 1;
    let lh = h * 2 + 1;
    let mut lattice = vec![f64::INFINITY; lw * lh];
    let mut tmp = vec![f64::INFINITY; lw * lh];
    let max_dim = lw.max(lh);
    let mut f_buf = vec![0.0_f64; max_dim];
    let mut o_buf = vec![0.0_f64; max_dim];
    let mut v_buf = vec![0usize; max_dim];
    let mut z_buf = vec![0.0_f64; max_dim + 1];

    stamp_blocked_squares(blocked, w, h, &mut lattice);
    edt_2d_sq_in_place(&mut lattice, &mut tmp, lw, lh, &mut f_buf, &mut o_buf, &mut v_buf, &mut z_buf);

    lattice
        .into_iter()
        .map(sq_lattice_to_dist_m)
        .collect()
}

/// 1D squared Euclidean distance transform in `O(n)` via lower envelope of parabolas.
///
/// Adapted from Felzenszwalb & Huttenlocher (2012), *"Distance Transforms of Sampled
/// Functions"*, Theory of Computing 8:415-428, Algorithm 1
/// (<https://cs.brown.edu/people/pfelzens/papers/dt-final.pdf>).
///
/// Infinite samples are skipped explicitly instead of substituting a finite sentinel
/// so parabola intersections never produce `inf - inf = NaN`.
fn dt_1d_sq(f: &[f64], out: &mut [f64], v: &mut [usize], z: &mut [f64]) {
    let n = f.len();
    debug_assert_eq!(out.len(), n);
    debug_assert!(v.len() >= n);
    debug_assert!(z.len() > n);

    let Some(first) = f.iter().position(|val| val.is_finite()) else {
        out.fill(f64::INFINITY);
        return;
    };

    let mut k = 0usize;
    v[0] = first;
    z[0] = f64::NEG_INFINITY;
    z[1] = f64::INFINITY;

    for (q, &fq) in f.iter().enumerate().skip(first + 1) {
        if !fq.is_finite() {
            continue;
        }
        let qf = q as f64;
        let q_term = fq + qf * qf;
        let s = loop {
            let vk = v[k];
            let vkf = vk as f64;
            let intersection = (q_term - (f[vk] + vkf * vkf)) / (2.0 * (qf - vkf));
            if intersection <= z[k] {
                k -= 1;
            } else {
                break intersection;
            }
        };
        k += 1;
        v[k] = q;
        z[k] = s;
        z[k + 1] = f64::INFINITY;
    }

    k = 0;
    for (q, slot) in out.iter_mut().enumerate() {
        let qf = q as f64;
        while z[k + 1] < qf {
            k += 1;
        }
        let vk = v[k];
        let d = qf - vk as f64;
        *slot = d * d + f[vk];
    }
}

fn stamp_blocked_squares(blocked: &[bool], w: usize, h: usize, lattice: &mut [f64]) {
    let lw = w * 2 + 1;
    for oy in 0..h {
        let row_off = oy * w;
        for ox in 0..w {
            if blocked[row_off + ox] {
                // Mark all 9 half-cell vertices of the closed unit square [ox, ox+1] x [oy, oy+1].
                // Standard FH EDT on these points equals exact continuous Euclidean distance.
                for dy in 0..=2 {
                    let ly = oy * 2 + dy;
                    let base = ly * lw + ox * 2;
                    lattice[base] = 0.0;
                    lattice[base + 1] = 0.0;
                    lattice[base + 2] = 0.0;
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn edt_2d_sq_in_place(
    lattice: &mut [f64],
    tmp: &mut [f64],
    lw: usize,
    lh: usize,
    f_buf: &mut [f64],
    o_buf: &mut [f64],
    v_buf: &mut [usize],
    z_buf: &mut [f64],
) {
    // Pass 1: transform columns into `tmp`.
    for x in 0..lw {
        for y in 0..lh {
            f_buf[y] = lattice[y * lw + x];
        }
        dt_1d_sq(&f_buf[..lh], &mut o_buf[..lh], &mut v_buf[..lh], &mut z_buf[..=lh]);
        for y in 0..lh {
            tmp[y * lw + x] = o_buf[y];
        }
    }
    // Pass 2: transform rows of `tmp` back into `lattice`.
    for y in 0..lh {
        let start = y * lw;
        dt_1d_sq(
            &tmp[start..start + lw],
            &mut lattice[start..start + lw],
            &mut v_buf[..lw],
            &mut z_buf[..=lw],
        );
    }
}

#[inline]
fn sq_lattice_to_dist_m(d2: f64) -> f32 {
    if d2.is_finite() {
        (0.5 * d2.sqrt()).min(EDT_MAX_DIST_M) as f32
    } else {
        EDT_MAX_DIST_F32
    }
}

/// Flat sparse `tile_index`-backed buffer for `0.5 m` vertex clearance distances.
///
/// Covers only active obstacle tiles and their 1-ring halo-touched neighbors so
/// WASM never allocates a dense `8193x8193` lattice. Dropped at the end of `NavGrid::build`.
struct TileLattice {
    gs_h: usize,
    tiles_per_edge: usize,
    /// `0` = unallocated (all vertices equal `EDT_MAX_DIST_F32`); `k > 0` = slot `k - 1`.
    tile_index: Vec<u32>,
    tile_data: Vec<f32>,
}

impl TileLattice {
    fn new(gs: usize) -> Self {
        let gs_h = gs * 2;
        let tiles_per_edge = (gs_h + 1).div_ceil(LATTICE_TILE_DIM);
        Self {
            gs_h,
            tiles_per_edge,
            tile_index: vec![0u32; tiles_per_edge * tiles_per_edge],
            tile_data: Vec::new(),
        }
    }

    fn allocate_bbox(&mut self, hx0: usize, hy0: usize, hx1: usize, hy1: usize) {
        let tx0 = hx0 / LATTICE_TILE_DIM;
        let tx1 = hx1 / LATTICE_TILE_DIM;
        let ty0 = hy0 / LATTICE_TILE_DIM;
        let ty1 = hy1 / LATTICE_TILE_DIM;
        for ty in ty0..=ty1 {
            for tx in tx0..=tx1 {
                let slot = ty * self.tiles_per_edge + tx;
                if self.tile_index[slot] == 0 {
                    let next_id = (self.tile_data.len() / LATTICE_TILE_CELLS) as u32 + 1;
                    self.tile_index[slot] = next_id;
                    self.tile_data.resize(
                        self.tile_data.len() + LATTICE_TILE_CELLS,
                        EDT_MAX_DIST_F32,
                    );
                }
            }
        }
    }

    #[inline]
    fn min_set(&mut self, hx: usize, hy: usize, val: f32) {
        let tx = hx / LATTICE_TILE_DIM;
        let ty = hy / LATTICE_TILE_DIM;
        let id = self.tile_index[ty * self.tiles_per_edge + tx];
        if id == 0 {
            return;
        }
        let lx = hx % LATTICE_TILE_DIM;
        let ly = hy % LATTICE_TILE_DIM;
        let idx = (id - 1) as usize * LATTICE_TILE_CELLS + ly * LATTICE_TILE_DIM + lx;
        // Overlapping tile+halo windows MUST combine with element-wise min so an
        // adjacent window cannot erase obstacles just outside its own bounds.
        if val < self.tile_data[idx] {
            self.tile_data[idx] = val;
        }
    }

    #[inline]
    fn get(&self, hx: usize, hy: usize) -> f32 {
        if hx > self.gs_h || hy > self.gs_h {
            return EDT_MAX_DIST_F32;
        }
        let tx = hx / LATTICE_TILE_DIM;
        let ty = hy / LATTICE_TILE_DIM;
        let id = self.tile_index[ty * self.tiles_per_edge + tx];
        if id == 0 {
            return EDT_MAX_DIST_F32;
        }
        let lx = hx % LATTICE_TILE_DIM;
        let ly = hy % LATTICE_TILE_DIM;
        self.tile_data[(id - 1) as usize * LATTICE_TILE_CELLS + ly * LATTICE_TILE_DIM + lx]
    }

    fn any_allocated_in_bbox(&self, hx0: usize, hy0: usize, hx1: usize, hy1: usize) -> bool {
        let tx0 = (hx0 / LATTICE_TILE_DIM).min(self.tiles_per_edge - 1);
        let tx1 = (hx1 / LATTICE_TILE_DIM).min(self.tiles_per_edge - 1);
        let ty0 = (hy0 / LATTICE_TILE_DIM).min(self.tiles_per_edge - 1);
        let ty1 = (hy1 / LATTICE_TILE_DIM).min(self.tiles_per_edge - 1);
        for ty in ty0..=ty1 {
            let row = ty * self.tiles_per_edge;
            for tx in tx0..=tx1 {
                if self.tile_index[row + tx] != 0 {
                    return true;
                }
            }
        }
        false
    }

    fn any_below_max_in_bbox(&self, hx0: usize, hy0: usize, hx1: usize, hy1: usize) -> bool {
        if !self.any_allocated_in_bbox(hx0, hy0, hx1, hy1) {
            return false;
        }
        for hy in hy0..=hy1 {
            for hx in hx0..=hx1 {
                if self.get(hx, hy) < EDT_MAX_DIST_F32 {
                    return true;
                }
            }
        }
        false
    }
}

struct WidestScratch {
    best_dm: Vec<u8>,
    buckets: Vec<Vec<u32>>,
}

impl WidestScratch {
    fn new() -> Self {
        Self {
            best_dm: Vec::new(),
            buckets: vec![Vec::new(); usize::from(EDT_MAX_DIAM_DM) + 1],
        }
    }
}

#[derive(Clone, Copy)]
struct AnchorCand {
    d_m: f32,
    dist2: f64,
    hy: usize,
    hx: usize,
}

fn compute_dsm_half_edges(
    dsm: &DsmGrid,
    roads: Option<&RoadGrid>,
    dim: usize,
    cell_m: f64,
    edge_w_dm: &mut [[u8; 4]],
) {
    let gs = usize::from(dsm.grid_size());
    let active_tiles = collect_active_dsm_tiles(dsm, roads);
    if active_tiles.is_empty() {
        return;
    }

    let lattice = build_tile_lattice(dsm, roads, gs, &active_tiles);

    // Precompute closed lattice bounds once per NavGrid cell and flag cells touching allocated tiles.
    let n = dim * dim;
    let mut cell_active = vec![false; n];
    for iy in 0..dim {
        let (hy0, hy1) = closed_cell_lattice_span(iy, cell_m, gs);
        for ix in 0..dim {
            let (hx0, hx1) = closed_cell_lattice_span(ix, cell_m, gs);
            cell_active[iy * dim + ix] = lattice.any_allocated_in_bbox(hx0, hy0, hx1, hy1);
        }
    }

    let mut anchors: Vec<[u16; 2]> = vec![[u16::MAX, u16::MAX]; n];
    let mut scratch = WidestScratch::new();

    for uy in 0..dim {
        let (uhy0, uhy1) = closed_cell_lattice_span(uy, cell_m, gs);
        for ux in 0..dim {
            let (uhx0, uhx1) = closed_cell_lattice_span(ux, cell_m, gs);
            let u = uy * dim + ux;
            for (slot, &(dx, dy)) in CANON_DIRS.iter().enumerate() {
                let vx_i = ux as isize + dx;
                let vy_i = uy as isize + dy;
                if vx_i < 0 || vy_i < 0 || vx_i as usize >= dim || vy_i as usize >= dim {
                    continue;
                }
                let vx = vx_i as usize;
                let vy = vy_i as usize;
                let v = vy * dim + vx;
                if !cell_active[u] && !cell_active[v] {
                    continue;
                }
                let (vhx0, vhx1) = closed_cell_lattice_span(vx, cell_m, gs);
                let (vhy0, vhy1) = closed_cell_lattice_span(vy, cell_m, gs);
                let bx0 = uhx0.min(vhx0);
                let bx1 = uhx1.max(vhx1);
                let by0 = uhy0.min(vhy0);
                let by1 = uhy1.max(vhy1);
                if !lattice.any_below_max_in_bbox(bx0, by0, bx1, by1) {
                    continue;
                }
                let a_u = ensure_anchor(&mut anchors, u, ux, uy, cell_m, gs, &lattice, roads);
                let a_v = ensure_anchor(&mut anchors, v, vx, vy, cell_m, gs, &lattice, roads);
                edge_w_dm[u][slot] = widest_path_dm(&lattice, &mut scratch, (bx0, by0, bx1, by1), a_u, a_v);
            }
        }
    }
}

fn collect_active_dsm_tiles(dsm: &DsmGrid, roads: Option<&RoadGrid>) -> Vec<(u16, u16)> {
    let gs = usize::from(dsm.grid_size());
    let step = dsm.height_step_m();
    let mut active = Vec::new();
    for &(ty, tx) in dsm.tile_coords() {
        let base_x = usize::from(tx) * DSM_TILE_DIM;
        let base_y = usize::from(ty) * DSM_TILE_DIM;
        let mut has_obstacle = false;
        'scan: for ly in 0..DSM_TILE_DIM {
            let my = base_y + ly;
            if my >= gs {
                break;
            }
            for lx in 0..DSM_TILE_DIM {
                let mx = base_x + lx;
                if mx >= gs {
                    break;
                }
                if is_blocked_1m(dsm, roads, mx, my, step) {
                    has_obstacle = true;
                    break 'scan;
                }
            }
        }
        if has_obstacle {
            active.push((ty, tx));
        }
    }
    active
}

fn build_tile_lattice(
    dsm: &DsmGrid,
    roads: Option<&RoadGrid>,
    gs: usize,
    active_tiles: &[(u16, u16)],
) -> TileLattice {
    let gs_h = gs * 2;
    let step = dsm.height_step_m();
    let mut lattice = TileLattice::new(gs);

    // Pre-allocate all tiles overlapped by active 40x40 1 m windows (including 1-ring halos).
    for &(ty, tx) in active_tiles {
        let x_base = tx as isize * DSM_TILE_DIM as isize - EDT_HALO_M as isize;
        let y_base = ty as isize * DSM_TILE_DIM as isize - EDT_HALO_M as isize;
        let hx0 = (x_base * 2).clamp(0, gs_h as isize) as usize;
        let hy0 = (y_base * 2).clamp(0, gs_h as isize) as usize;
        let hx1 = ((x_base + WINDOW_1M_DIM as isize) * 2).clamp(0, gs_h as isize) as usize;
        let hy1 = ((y_base + WINDOW_1M_DIM as isize) * 2).clamp(0, gs_h as isize) as usize;
        lattice.allocate_bbox(hx0, hy0, hx1, hy1);
    }

    // Heap-backed reusable scratch keeps stack usage tiny on Windows and WASM.
    let mut blocked = vec![false; WINDOW_1M_DIM * WINDOW_1M_DIM];
    let mut win_lat = vec![f64::INFINITY; WINDOW_LATTICE_DIM * WINDOW_LATTICE_DIM];
    let mut win_tmp = vec![f64::INFINITY; WINDOW_LATTICE_DIM * WINDOW_LATTICE_DIM];
    let mut f_buf = vec![0.0_f64; WINDOW_LATTICE_DIM];
    let mut o_buf = vec![0.0_f64; WINDOW_LATTICE_DIM];
    let mut v_buf = vec![0usize; WINDOW_LATTICE_DIM];
    let mut z_buf = vec![0.0_f64; WINDOW_LATTICE_DIM + 1];

    for &(ty, tx) in active_tiles {
        let x_base = tx as isize * DSM_TILE_DIM as isize - EDT_HALO_M as isize;
        let y_base = ty as isize * DSM_TILE_DIM as isize - EDT_HALO_M as isize;

        for oy in 0..WINDOW_1M_DIM {
            let my = y_base + oy as isize;
            let row = oy * WINDOW_1M_DIM;
            for ox in 0..WINDOW_1M_DIM {
                let mx = x_base + ox as isize;
                blocked[row + ox] = mx >= 0
                    && my >= 0
                    && (mx as usize) < gs
                    && (my as usize) < gs
                    && is_blocked_1m(dsm, roads, mx as usize, my as usize, step);
            }
        }

        win_lat.fill(f64::INFINITY);
        stamp_blocked_squares(&blocked, WINDOW_1M_DIM, WINDOW_1M_DIM, &mut win_lat);
        edt_2d_sq_in_place(
            &mut win_lat,
            &mut win_tmp,
            WINDOW_LATTICE_DIM,
            WINDOW_LATTICE_DIM,
            &mut f_buf,
            &mut o_buf,
            &mut v_buf,
            &mut z_buf,
        );

        let gx_base = x_base * 2;
        let gy_base = y_base * 2;
        for ly in 0..WINDOW_LATTICE_DIM {
            let gy_h = gy_base + ly as isize;
            if gy_h < 0 || gy_h as usize > gs_h {
                continue;
            }
            let row = ly * WINDOW_LATTICE_DIM;
            for lx in 0..WINDOW_LATTICE_DIM {
                let gx_h = gx_base + lx as isize;
                if gx_h < 0 || gx_h as usize > gs_h {
                    continue;
                }
                let d_m = sq_lattice_to_dist_m(win_lat[row + lx]);
                lattice.min_set(gx_h as usize, gy_h as usize, d_m);
            }
        }
    }

    lattice
}

#[inline]
fn is_blocked_1m(dsm: &DsmGrid, roads: Option<&RoadGrid>, mx: usize, my: usize, step: f64) -> bool {
    let raw = dsm.raw_at_cell(mx, my);
    if raw == 0 || f64::from(raw) * step < DSM_OBSTACLE_MIN_AGL_M {
        return false;
    }
    !is_bridge_1m(roads, mx, my)
}

#[inline]
fn is_bridge_1m(roads: Option<&RoadGrid>, mx: usize, my: usize) -> bool {
    roads.is_some_and(|r| r.class_at(mx as f64 + 0.5, my as f64 + 0.5) == RoadClass::Bridge)
}

fn is_open_road_lattice_point(hx: usize, hy: usize, gs: usize, roads: Option<&RoadGrid>) -> bool {
    let Some(r) = roads else {
        return false;
    };
    let xs: [Option<usize>; 2] = if hx.is_multiple_of(2) {
        let hi = hx / 2;
        [
            hi.checked_sub(1),
            (hi < gs).then_some(hi),
        ]
    } else {
        let c = hx / 2;
        [(c < gs).then_some(c), None]
    };
    let ys: [Option<usize>; 2] = if hy.is_multiple_of(2) {
        let hi = hy / 2;
        [
            hi.checked_sub(1),
            (hi < gs).then_some(hi),
        ]
    } else {
        let c = hy / 2;
        [(c < gs).then_some(c), None]
    };
    for mx in xs.into_iter().flatten() {
        for my in ys.into_iter().flatten() {
            if r.class_at(mx as f64 + 0.5, my as f64 + 0.5) != RoadClass::None {
                return true;
            }
        }
    }
    false
}

#[inline]
fn closed_cell_lattice_span(idx: usize, cell_m: f64, gs: usize) -> (usize, usize) {
    let max_h = gs * 2;
    let lo_w = idx as f64 * cell_m;
    let hi_w = (idx + 1) as f64 * cell_m;
    let h0 = (((lo_w - 1e-9) * 2.0).ceil().max(0.0) as usize).min(max_h);
    let h1 = (((hi_w + 1e-9) * 2.0).floor().max(0.0) as usize).min(max_h);
    (h0, h1.max(h0))
}

#[allow(clippy::too_many_arguments)]
fn ensure_anchor(
    anchors: &mut [[u16; 2]],
    idx: usize,
    ix: usize,
    iy: usize,
    cell_m: f64,
    gs: usize,
    lattice: &TileLattice,
    roads: Option<&RoadGrid>,
) -> [u16; 2] {
    let cached = anchors[idx];
    if cached[0] != u16::MAX {
        return cached;
    }
    let (hx0, hx1) = closed_cell_lattice_span(ix, cell_m, gs);
    let (hy0, hy1) = closed_cell_lattice_span(iy, cell_m, gs);
    let cx = (ix as f64 + 0.5) * cell_m;
    let cy = (iy as f64 + 0.5) * cell_m;

    let mut best_road: Option<AnchorCand> = None;
    let mut best_any: Option<AnchorCand> = None;

    for hy in hy0..=hy1 {
        let dy = hy as f64 * 0.5 - cy;
        for hx in hx0..=hx1 {
            let d_m = lattice.get(hx, hy);
            let dx = hx as f64 * 0.5 - cx;
            let cand = AnchorCand {
                d_m,
                dist2: dx * dx + dy * dy,
                hy,
                hx,
            };
            if is_better_anchor(cand, best_any) {
                best_any = Some(cand);
            }
            if d_m > 0.0
                && is_open_road_lattice_point(hx, hy, gs, roads)
                && is_better_anchor(cand, best_road)
            {
                best_road = Some(cand);
            }
        }
    }

    let chosen = best_road.or(best_any).unwrap_or(AnchorCand {
        d_m: 0.0,
        dist2: 0.0,
        hy: hy0,
        hx: hx0,
    });
    let out = [chosen.hx as u16, chosen.hy as u16];
    anchors[idx] = out;
    out
}

#[inline]
fn is_better_anchor(cand: AnchorCand, current: Option<AnchorCand>) -> bool {
    let Some(best) = current else {
        return true;
    };
    match cand.d_m.total_cmp(&best.d_m) {
        Ordering::Greater => true,
        Ordering::Less => false,
        Ordering::Equal => match cand.dist2.total_cmp(&best.dist2) {
            Ordering::Less => true,
            Ordering::Greater => false,
            Ordering::Equal => (cand.hy, cand.hx) < (best.hy, best.hx),
        },
    }
}

#[inline]
fn vertex_diam_dm(d_m: f32) -> u8 {
    if d_m <= 0.0 || !d_m.is_finite() {
        0
    } else {
        (2.0 * f64::from(d_m) * 10.0)
            .round()
            .clamp(0.0, f64::from(EDT_MAX_DIAM_DM)) as u8
    }
}

/// 8-connected widest-path (maximum bottleneck clearance diameter in dm) strictly
/// inside `bbox` on the `0.5 m` lattice using a reused Dial/bucket queue.
fn widest_path_dm(
    lattice: &TileLattice,
    scratch: &mut WidestScratch,
    bbox: (usize, usize, usize, usize),
    start: [u16; 2],
    goal: [u16; 2],
) -> u8 {
    let (bx0, by0, bx1, by1) = bbox;
    let start_d = vertex_diam_dm(lattice.get(usize::from(start[0]), usize::from(start[1])));
    let goal_d = vertex_diam_dm(lattice.get(usize::from(goal[0]), usize::from(goal[1])));
    if start_d == 0 || goal_d == 0 {
        return 0;
    }
    if start == goal {
        return start_d;
    }

    let bw = bx1 - bx0 + 1;
    let bh = by1 - by0 + 1;
    let n = bw * bh;
    scratch.best_dm.clear();
    scratch.best_dm.resize(n, 0);

    let sx = usize::from(start[0]) - bx0;
    let sy = usize::from(start[1]) - by0;
    let gx = usize::from(goal[0]) - bx0;
    let gy = usize::from(goal[1]) - by0;
    let s_idx = sy * bw + sx;
    let g_idx = gy * bw + gx;

    scratch.best_dm[s_idx] = start_d;
    scratch.buckets[usize::from(start_d)].push(s_idx as u32);
    let mut cur_w = usize::from(start_d);
    let mut result = 0u8;

    loop {
        while cur_w > 0 && scratch.buckets[cur_w].is_empty() {
            cur_w -= 1;
        }
        let Some(u_local) = scratch.buckets[cur_w].pop() else {
            break;
        };
        let u_w = cur_w as u8;
        let u_usize = u_local as usize;
        if u_usize == g_idx {
            result = u_w;
            break;
        }
        if scratch.best_dm[u_usize] != u_w {
            continue;
        }

        let ux = u_usize % bw;
        let uy = u_usize / bw;
        for &(dx, dy) in &NEIGHBORS_8 {
            let nx_i = ux as isize + dx;
            let ny_i = uy as isize + dy;
            if nx_i < 0 || ny_i < 0 || nx_i as usize >= bw || ny_i as usize >= bh {
                continue;
            }
            let nx = nx_i as usize;
            let ny = ny_i as usize;

            // Extra safeguard against crossing two sealed cardinal corners diagonally.
            if dx != 0 && dy != 0 {
                let c1 = vertex_diam_dm(lattice.get(bx0 + nx, by0 + uy));
                let c2 = vertex_diam_dm(lattice.get(bx0 + ux, by0 + ny));
                if c1 == 0 || c2 == 0 {
                    continue;
                }
            }

            let nd = vertex_diam_dm(lattice.get(bx0 + nx, by0 + ny));
            let n_w = u_w.min(nd);
            let n_idx = ny * bw + nx;
            if n_w > scratch.best_dm[n_idx] {
                scratch.best_dm[n_idx] = n_w;
                scratch.buckets[usize::from(n_w)].push(n_idx as u32);
            }
        }
    }

    for bucket in scratch.buckets.iter_mut().take(usize::from(start_d) + 1) {
        bucket.clear();
    }
    result
}

fn populate_dsm_max_agl_dm(
    dsm: &DsmGrid,
    dim: usize,
    cell_m: f64,
    out_dm: &mut [u16],
) {
    let gs = usize::from(dsm.grid_size());
    let cs = dsm.cell_size_m();
    let step_m = dsm.height_step_m();
    for (tile_idx, &(ty, tx)) in dsm.tile_coords().iter().enumerate() {
        let Some(heights) = dsm.tile_heights(tile_idx) else {
            continue;
        };
        let base_x = usize::from(tx) * DSM_TILE_DIM;
        let base_y = usize::from(ty) * DSM_TILE_DIM;
        for ly in 0..DSM_TILE_DIM {
            let my = base_y + ly;
            if my >= gs {
                break;
            }
            let iy0 = ((my as f64 * cs / cell_m).floor().max(0.0) as usize).min(dim - 1);
            let iy1 = ((((my + 1) as f64 * cs - 1e-12) / cell_m)
                .floor()
                .max(0.0) as usize)
                .clamp(iy0, dim - 1);
            let row_off = ly * DSM_TILE_DIM;
            for lx in 0..DSM_TILE_DIM {
                let mx = base_x + lx;
                if mx >= gs {
                    break;
                }
                let raw = heights[row_off + lx];
                if raw == 0 {
                    continue;
                }
                let agl_dm = (f64::from(raw) * step_m * 10.0)
                    .round()
                    .clamp(0.0, f64::from(u16::MAX)) as u16;
                if agl_dm == 0 {
                    continue;
                }
                let ix0 = ((mx as f64 * cs / cell_m).floor().max(0.0) as usize).min(dim - 1);
                let ix1 = ((((mx + 1) as f64 * cs - 1e-12) / cell_m)
                    .floor()
                    .max(0.0) as usize)
                    .clamp(ix0, dim - 1);
                for iy in iy0..=iy1 {
                    let row = iy * dim;
                    for ix in ix0..=ix1 {
                        let slot = &mut out_dm[row + ix];
                        if agl_dm > *slot {
                            *slot = agl_dm;
                        }
                    }
                }
            }
        }
    }
}

fn max_road_in_rect(roads: &RoadGrid, x0: f64, y0: f64, x1: f64, y1: f64) -> u8 {
    let gs = usize::from(roads.grid_size());
    let cs = roads.cell_size_m();
    let rx0 = ((x0 / cs).floor().max(0.0) as usize).min(gs - 1);
    let ry0 = ((y0 / cs).floor().max(0.0) as usize).min(gs - 1);
    // Subtract tiny epsilon so exact cell borders do not bleed the next cell's road inward.
    let rx1 = if x1 <= x0 {
        rx0
    } else {
        (((x1 - 1e-12) / cs).floor().max(0.0) as usize).clamp(rx0, gs - 1)
    };
    let ry1 = if y1 <= y0 {
        ry0
    } else {
        (((y1 - 1e-12) / cs).floor().max(0.0) as usize).clamp(ry0, gs - 1)
    };

    let mut best = 0u8;
    for ry in ry0..=ry1 {
        for rx in rx0..=rx1 {
            best = best.max(roads.raw_at_cell(rx, ry));
            if best == RoadClass::Bridge as u8 {
                return best;
            }
        }
    }
    best
}

#[inline]
fn world_to_cell_raw(p: Vec2, dim: usize, cell_m: f64, map_size: f64) -> Option<(usize, usize)> {
    if !p.x.is_finite() || !p.y.is_finite() || p.x < 0.0 || p.y < 0.0 || p.x > map_size || p.y > map_size {
        return None;
    }
    let ix = ((p.x / cell_m).floor() as usize).min(dim - 1);
    let iy = ((p.y / cell_m).floor() as usize).min(dim - 1);
    Some((ix, iy))
}

#[inline]
fn req_width_dm(profile: &MoverProfile) -> u8 {
    (profile.min_width_m * 10.0).round().clamp(1.0, 255.0) as u8
}

#[inline]
fn base_speed_mps(profile: &MoverProfile, road_class: u8) -> f64 {
    match RoadClass::from_u8(road_class).unwrap_or(RoadClass::None) {
        RoadClass::Paved | RoadClass::Bridge => profile.road_paved_mps,
        RoadClass::Dirt => profile.road_dirt_mps,
        RoadClass::None => profile.offroad_mps,
    }
}

/// Shared passability + half-cell travel time helper used identically by
/// `FieldSearch`, `CostField::route_to` (BFS + ETA), and `flow_likelihood`.
///
/// When `reverse` is `false`, evaluates forward edge `u -> v`.
/// When `reverse` is `true`, evaluates transposed edge `v -> u` so reverse
/// fields store minimum travel time *to* the objective.
#[inline]
fn edge_time_s(
    grid: &NavGrid,
    profile: &MoverProfile,
    forbidden: &[bool],
    req_w_dm: u8,
    u: usize,
    v: usize,
    reverse: bool,
) -> Option<f64> {
    let (from, to) = if reverse { (v, u) } else { (u, v) };
    if forbidden[from] || forbidden[to] || grid.water[from] || grid.water[to] {
        return None;
    }
    if grid.edge_w_dm(from, to) < req_w_dm {
        return None;
    }
    let dim = grid.dim;
    let dx = (to % dim) as isize - (from % dim) as isize;
    let dy = (to / dim) as isize - (from / dim) as isize;
    if dx.abs() > 1 || dy.abs() > 1 || (dx == 0 && dy == 0) {
        return None;
    }
    let dist = if dx != 0 && dy != 0 {
        grid.cell_m * std::f64::consts::SQRT_2
    } else {
        grid.cell_m
    };
    let on_bridge =
        grid.road[from] == RoadClass::Bridge as u8 || grid.road[to] == RoadClass::Bridge as u8;
    let slope = if on_bridge {
        0.0
    } else {
        (f64::from(grid.elev[to]) - f64::from(grid.elev[from])) / dist
    };
    let gf = profile.grade_factor(slope);
    if !gf.is_finite() || gf <= 0.0 {
        return None;
    }
    let v_from = base_speed_mps(profile, grid.road[from]) * gf;
    let v_to = base_speed_mps(profile, grid.road[to]) * gf;
    if !v_from.is_finite() || !v_to.is_finite() || v_from <= 0.0 || v_to <= 0.0 {
        return None;
    }
    let dt = 0.5 * dist * (1.0 / v_from + 1.0 / v_to);
    (dt.is_finite() && dt > 0.0).then_some(dt)
}

#[inline]
fn sea_params_valid(profile: &MoverProfile) -> bool {
    profile.water_mps.is_finite()
        && profile.water_mps > 0.0
        && profile.min_depth_m.is_finite()
        && profile.min_depth_m >= 0.0
        && profile.min_bridge_clearance_m.is_finite()
        && profile.min_bridge_clearance_m >= 0.0
}

#[inline]
fn edge_time_sea(
    grid: &NavGrid,
    profile: &MoverProfile,
    forbidden: &[bool],
    u: usize,
    v: usize,
    reverse: bool,
) -> Option<f64> {
    if !sea_params_valid(profile) {
        return None;
    }
    let dim = grid.dim;
    let n = dim * dim;
    let (from, to) = if reverse { (v, u) } else { (u, v) };
    if from >= n || to >= n || forbidden.len() != n {
        return None;
    }
    if forbidden[from]
        || forbidden[to]
        || !grid.is_navigable_water(from, profile.min_depth_m, profile.min_bridge_clearance_m)
        || !grid.is_navigable_water(to, profile.min_depth_m, profile.min_bridge_clearance_m)
    {
        return None;
    }
    let fx = (from % dim) as isize;
    let fy = (from / dim) as isize;
    let tx = (to % dim) as isize;
    let ty = (to / dim) as isize;
    let dx = tx - fx;
    let dy = ty - fy;
    if dx.abs() > 1 || dy.abs() > 1 || (dx == 0 && dy == 0) {
        return None;
    }
    if dx != 0 && dy != 0 {
        let c1 = fy as usize * dim + tx as usize;
        let c2 = ty as usize * dim + fx as usize;
        let c1_ok = !forbidden[c1]
            && grid.is_navigable_water(c1, profile.min_depth_m, profile.min_bridge_clearance_m);
        let c2_ok = !forbidden[c2]
            && grid.is_navigable_water(c2, profile.min_depth_m, profile.min_bridge_clearance_m);
        if !c1_ok && !c2_ok {
            return None;
        }
    }
    let dist = if dx != 0 && dy != 0 {
        grid.cell_m * std::f64::consts::SQRT_2
    } else {
        grid.cell_m
    };
    let dt = dist / profile.water_mps;
    (dt.is_finite() && dt > 0.0).then_some(dt)
}

#[inline]
fn edge_time_amphibious(
    grid: &NavGrid,
    profile: &MoverProfile,
    forbidden: &[bool],
    req_w_dm: u8,
    u: usize,
    v: usize,
    reverse: bool,
) -> Option<f64> {
    let dim = grid.dim;
    let n = dim * dim;
    let (from, to) = if reverse { (v, u) } else { (u, v) };
    if from >= n || to >= n || forbidden.len() != n {
        return None;
    }
    if forbidden[from] || forbidden[to] {
        return None;
    }
    let fx = (from % dim) as isize;
    let fy = (from / dim) as isize;
    let tx = (to % dim) as isize;
    let ty = (to / dim) as isize;
    let dx = tx - fx;
    let dy = ty - fy;
    if dx.abs() > 1 || dy.abs() > 1 || (dx == 0 && dy == 0) {
        return None;
    }
    let dist = if dx != 0 && dy != 0 {
        grid.cell_m * std::f64::consts::SQRT_2
    } else {
        grid.cell_m
    };

    let from_ground = grid.is_amphib_ground(from);
    let to_ground = grid.is_amphib_ground(to);
    let water_ok = sea_params_valid(profile);
    let from_water = water_ok && grid.is_amphib_water(from, profile);
    let to_water = water_ok && grid.is_amphib_water(to, profile);

    if from_ground && to_ground {
        if grid.edge_w_dm(from, to) < req_w_dm {
            return None;
        }
        let on_bridge =
            grid.road[from] == RoadClass::Bridge as u8 || grid.road[to] == RoadClass::Bridge as u8;
        let slope = if on_bridge {
            0.0
        } else {
            (f64::from(grid.elev[to]) - f64::from(grid.elev[from])) / dist
        };
        let gf = profile.grade_factor(slope);
        if !gf.is_finite() || gf <= 0.0 {
            return None;
        }
        let v_from = base_speed_mps(profile, grid.road[from]) * gf;
        let v_to = base_speed_mps(profile, grid.road[to]) * gf;
        if !v_from.is_finite() || !v_to.is_finite() || v_from <= 0.0 || v_to <= 0.0 {
            return None;
        }
        let dt = 0.5 * dist * (1.0 / v_from + 1.0 / v_to);
        return (dt.is_finite() && dt > 0.0).then_some(dt);
    }

    if from_water && to_water {
        if dx != 0 && dy != 0 {
            let c1 = fy as usize * dim + tx as usize;
            let c2 = ty as usize * dim + fx as usize;
            let c1_ok = !forbidden[c1] && grid.is_amphib_water(c1, profile);
            let c2_ok = !forbidden[c2] && grid.is_amphib_water(c2, profile);
            if !c1_ok && !c2_ok {
                return None;
            }
        }
        let dt = dist / profile.water_mps;
        return (dt.is_finite() && dt > 0.0).then_some(dt);
    }

    if (from_water && to_ground) || (from_ground && to_water) {
        // Prevent vertical teleports between water and elevated bridge decks.
        if grid.road[from] == RoadClass::Bridge as u8 || grid.road[to] == RoadClass::Bridge as u8 {
            return None;
        }
        if grid.edge_w_dm(from, to) < req_w_dm {
            return None;
        }
        let slope = (f64::from(grid.elev[to]) - f64::from(grid.elev[from])) / dist;
        let gf = profile.grade_factor(slope);
        if !gf.is_finite() || gf <= 0.0 {
            return None;
        }
        let v_from = if from_water {
            profile.water_mps
        } else {
            base_speed_mps(profile, grid.road[from]) * gf
        };
        let v_to = if to_water {
            profile.water_mps
        } else {
            base_speed_mps(profile, grid.road[to]) * gf
        };
        if !v_from.is_finite() || !v_to.is_finite() || v_from <= 0.0 || v_to <= 0.0 {
            return None;
        }
        let dt = 0.5 * dist * (1.0 / v_from + 1.0 / v_to);
        return (dt.is_finite() && dt > 0.0).then_some(dt);
    }

    None
}

/// Emit `1..=4`-cell `RoadClass::Bridge` underpass tunnel edges starting from a
/// non-bridge `is_navigable_water` cell `u`.
fn for_each_underpass_edge(
    grid: &NavGrid,
    profile: &MoverProfile,
    forbidden: &[bool],
    u: usize,
    mut emit: impl FnMut(usize, f64),
) {
    let dim = grid.dim;
    let n = dim * dim;
    if u >= n
        || forbidden.len() != n
        || !sea_params_valid(profile)
        || forbidden[u]
        || grid.road[u] == RoadClass::Bridge as u8
        || !grid.is_navigable_water(u, profile.min_depth_m, profile.min_bridge_clearance_m)
    {
        return;
    }
    let ux = (u % dim) as isize;
    let uy = (u / dim) as isize;
    for &(dx, dy) in &NEIGHBORS_8 {
        let nx1 = ux + dx;
        let ny1 = uy + dy;
        if nx1 < 0 || ny1 < 0 || nx1 as usize >= dim || ny1 as usize >= dim {
            continue;
        }
        let n1 = ny1 as usize * dim + nx1 as usize;
        if forbidden[n1]
            || grid.road[n1] != RoadClass::Bridge as u8
            || !grid.is_navigable_water(n1, profile.min_depth_m, profile.min_bridge_clearance_m)
        {
            continue;
        }
        for step in 2..=(BRIDGE_UNDERPASS_MAX_CELLS + 1) {
            let tx = ux + dx * step;
            let ty = uy + dy * step;
            if tx < 0 || ty < 0 || tx as usize >= dim || ty as usize >= dim {
                break;
            }
            let t_idx = ty as usize * dim + tx as usize;
            if forbidden[t_idx]
                || !grid.is_navigable_water(
                    t_idx,
                    profile.min_depth_m,
                    profile.min_bridge_clearance_m,
                )
            {
                break;
            }
            if grid.road[t_idx] != RoadClass::Bridge as u8 {
                let step_m = if dx != 0 && dy != 0 {
                    grid.cell_m * std::f64::consts::SQRT_2
                } else {
                    grid.cell_m
                };
                let dt = (step as f64 * step_m) / profile.water_mps;
                if dt.is_finite() && dt > 0.0 {
                    emit(t_idx, dt);
                }
                break;
            }
        }
    }
}

#[inline]
#[allow(clippy::too_many_arguments)]
fn edge_time_with_mode(
    grid: &NavGrid,
    profile: &MoverProfile,
    forbidden: &[bool],
    req_w_dm: u8,
    u: usize,
    v: usize,
    reverse: bool,
    mode: DomainMode,
) -> Option<f64> {
    match mode {
        DomainMode::Ground => edge_time_s(grid, profile, forbidden, req_w_dm, u, v, reverse),
        DomainMode::Sea => edge_time_sea(grid, profile, forbidden, u, v, reverse),
        DomainMode::Amphibious => {
            edge_time_amphibious(grid, profile, forbidden, req_w_dm, u, v, reverse)
        }
    }
}

fn amphib_pair_time_s(
    grid: &NavGrid,
    profile: &MoverProfile,
    forbidden: &[bool],
    req_w_dm: u8,
    u: usize,
    v: usize,
) -> Option<f64> {
    if let Some(dt) = edge_time_amphibious(grid, profile, forbidden, req_w_dm, u, v, false) {
        return Some(dt);
    }
    let mut found = None;
    for_each_underpass_edge(grid, profile, forbidden, u, |dst, dt| {
        if dst == v {
            found = Some(dt);
        }
    });
    found
}

fn has_any_incident_edge_with_mode(
    grid: &NavGrid,
    profile: &MoverProfile,
    forbidden: &[bool],
    req_w_dm: u8,
    idx: usize,
    reverse: bool,
    mode: DomainMode,
) -> bool {
    let dim = grid.dim;
    let cx = (idx % dim) as isize;
    let cy = (idx / dim) as isize;
    for &(dx, dy) in &NEIGHBORS_8 {
        let nx = cx + dx;
        let ny = cy + dy;
        if nx < 0 || ny < 0 || nx as usize >= dim || ny as usize >= dim {
            continue;
        }
        let n_idx = ny as usize * dim + nx as usize;
        if edge_time_with_mode(grid, profile, forbidden, req_w_dm, idx, n_idx, reverse, mode)
            .is_some()
        {
            return true;
        }
    }
    if mode == DomainMode::Amphibious {
        let mut any = false;
        for_each_underpass_edge(grid, profile, forbidden, idx, |_, _| {
            any = true;
        });
        return any;
    }
    false
}

fn is_valid_source(src: &Source) -> bool {
    src.at.x.is_finite()
        && src.at.y.is_finite()
        && src.start_s.is_finite()
        && src.weight.is_finite()
        && src.radius_m.is_finite()
        && src.start_s >= 0.0
        && src.weight > 0.0
}

#[allow(clippy::too_many_arguments)]
fn find_nearest_passable_cell(
    grid: &NavGrid,
    profile: &MoverProfile,
    forbidden: &[bool],
    origin: Vec2,
    search_rad_m: f64,
    reverse: bool,
    mode: DomainMode,
    extra_filter: impl Fn(usize) -> bool,
) -> Option<usize> {
    let req_w_dm = req_width_dm(profile);
    let dim = grid.dim;
    let (ox, oy) = grid.world_to_cell(origin)?;
    let r_cells = (search_rad_m / grid.cell_m).ceil() as isize;
    let x0 = (ox as isize - r_cells).max(0) as usize;
    let x1 = (ox as isize + r_cells).min(dim as isize - 1) as usize;
    let y0 = (oy as isize - r_cells).max(0) as usize;
    let y1 = (oy as isize + r_cells).min(dim as isize - 1) as usize;
    let rad2 = search_rad_m * search_rad_m;

    let mut best: Option<(f64, usize)> = None;
    for iy in y0..=y1 {
        for ix in x0..=x1 {
            let idx = iy * dim + ix;
            if forbidden[idx] || !extra_filter(idx) {
                continue;
            }
            let cell_ok = match mode {
                DomainMode::Ground => !grid.water[idx],
                DomainMode::Sea => grid.is_navigable_water(
                    idx,
                    profile.min_depth_m,
                    profile.min_bridge_clearance_m,
                ),
                DomainMode::Amphibious => {
                    grid.is_amphib_ground(idx)
                        || (sea_params_valid(profile) && grid.is_amphib_water(idx, profile))
                }
            };
            if !cell_ok {
                continue;
            }
            let c = grid.cell_center(idx);
            let dx = c.x - origin.x;
            let dy = c.y - origin.y;
            let d2 = dx * dx + dy * dy;
            if d2 > rad2 {
                continue;
            }
            if !has_any_incident_edge_with_mode(grid, profile, forbidden, req_w_dm, idx, reverse, mode)
            {
                continue;
            }
            let is_better = match best {
                None => true,
                Some((best_d2, best_idx)) => match d2.total_cmp(&best_d2) {
                    Ordering::Less => true,
                    Ordering::Greater => false,
                    Ordering::Equal => idx < best_idx,
                },
            };
            if is_better {
                best = Some((d2, idx));
            }
        }
    }
    best.map(|(_, idx)| idx)
}

fn find_nearest_sea_entry_cell(
    grid: &NavGrid,
    profile: &MoverProfile,
    forbidden: &[bool],
    clamped_origin: Vec2,
    reverse: bool,
) -> Option<usize> {
    if !sea_params_valid(profile) {
        return None;
    }
    if let Some(near) = find_nearest_passable_cell(
        grid,
        profile,
        forbidden,
        clamped_origin,
        MAX_SOURCE_RADIUS_M.max(2.0 * grid.cell_m),
        reverse,
        DomainMode::Sea,
        |_| true,
    ) {
        return Some(near);
    }
    let dim = grid.dim;
    let n = dim * dim;
    let mut best: Option<(f64, usize)> = None;
    for idx in 0..n {
        if forbidden[idx]
            || !grid.is_navigable_water(idx, profile.min_depth_m, profile.min_bridge_clearance_m)
            || !has_any_incident_edge_with_mode(
                grid,
                profile,
                forbidden,
                0,
                idx,
                reverse,
                DomainMode::Sea,
            )
        {
            continue;
        }
        let c = grid.cell_center(idx);
        let d2 = (c.x - clamped_origin.x).powi(2) + (c.y - clamped_origin.y).powi(2);
        let is_better = match best {
            None => true,
            Some((best_d2, best_idx)) => match d2.total_cmp(&best_d2) {
                Ordering::Less => true,
                Ordering::Greater => false,
                Ordering::Equal => idx < best_idx,
            },
        };
        if is_better {
            best = Some((d2, idx));
        }
    }
    best.map(|(_, idx)| idx)
}

#[derive(Clone, Copy, Debug)]
struct HeapEntry {
    time_s: f32,
    node: u32,
}

impl PartialEq for HeapEntry {
    fn eq(&self, other: &Self) -> bool {
        self.time_s.total_cmp(&other.time_s) == Ordering::Equal && self.node == other.node
    }
}

impl Eq for HeapEntry {}

impl Ord for HeapEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .time_s
            .total_cmp(&self.time_s)
            .then_with(|| other.node.cmp(&self.node))
    }
}

impl PartialOrd for HeapEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Resumable single-class Dijkstra search producing a [`CostField`].
pub struct FieldSearch {
    grid: Arc<NavGrid>,
    profile: MoverProfile,
    forbidden: Arc<Vec<bool>>,
    mode: DomainMode,
    req_w_dm: u8,
    horizon_s: f64,
    reverse: bool,
    time_s: Vec<f32>,
    parent: Vec<u32>,
    source_index: Vec<u32>,
    heap: BinaryHeap<HeapEntry>,
    seeded_sources: usize,
    snapped_sources: usize,
    unseeded_sources: usize,
    frontier_truncated: bool,
}

#[allow(clippy::too_many_arguments)]
fn seed_well_dock_escape(
    grid: &NavGrid,
    profile: &MoverProfile,
    forbidden: &[bool],
    req_w_dm: u8,
    mode: DomainMode,
    reverse: bool,
    horizon_s: f64,
    start_idx: usize,
    src_start_s: f64,
    src_idx: u32,
    time_s: &mut [f32],
    parent: &mut [u32],
    source_index: &mut [u32],
    heap: &mut BinaryHeap<HeapEntry>,
) -> bool {
    if !sea_params_valid(profile) {
        return false;
    }
    let dim = grid.dim;
    let cx = start_idx % dim;
    let cy = start_idx / dim;
    let r_cells = (WELL_DOCK_ESCAPE_RADIUS_M / grid.cell_m).ceil() as isize;
    let x0 = (cx as isize - r_cells).max(0) as usize;
    let x1 = (cx as isize + r_cells).min(dim as isize - 1) as usize;
    let y0 = (cy as isize - r_cells).max(0) as usize;
    let y1 = (cy as isize + r_cells).min(dim as isize - 1) as usize;
    let bw = x1 - x0 + 1;
    let bh = y1 - y0 + 1;
    let bn = bw * bh;

    let mut best_dist = vec![f64::INFINITY; bn];
    let mut bfs_heap = BinaryHeap::new();
    let s_local = (cy - y0) * bw + (cx - x0);
    best_dist[s_local] = 0.0;
    bfs_heap.push(HeapEntry {
        time_s: 0.0,
        node: s_local as u32,
    });

    let mut seeded_any = false;
    while let Some(HeapEntry {
        time_s: d_f32,
        node: u_local_u32,
    }) = bfs_heap.pop()
    {
        let u_local = u_local_u32 as usize;
        let d = f64::from(d_f32);
        if d > best_dist[u_local] || d > WELL_DOCK_ESCAPE_RADIUS_M {
            continue;
        }
        let ux = x0 + (u_local % bw);
        let uy = y0 + (u_local / bw);
        let u = uy * dim + ux;

        if grid.is_navigable_water(u, profile.min_depth_m, profile.min_bridge_clearance_m) {
            if has_any_incident_edge_with_mode(
                grid, profile, forbidden, req_w_dm, u, reverse, mode,
            ) {
                let cand = if reverse {
                    0.0_f32
                } else {
                    (src_start_s + d / profile.water_mps) as f32
                };
                if cand.is_finite() && (reverse || f64::from(cand) < horizon_s) {
                    seeded_any = true;
                    if cand < time_s[u] {
                        time_s[u] = cand;
                        parent[u] = u32::MAX;
                        source_index[u] = src_idx;
                        heap.push(HeapEntry {
                            time_s: cand,
                            node: u as u32,
                        });
                    }
                }
            }
            // Stop at the first open navigable water exit cell(s).
            continue;
        }

        for &(dx, dy) in &NEIGHBORS_8 {
            let nx_i = ux as isize + dx;
            let ny_i = uy as isize + dy;
            if nx_i < x0 as isize
                || ny_i < y0 as isize
                || nx_i > x1 as isize
                || ny_i > y1 as isize
            {
                continue;
            }
            let nx = nx_i as usize;
            let ny = ny_i as usize;
            let v = ny * dim + nx;
            let can_visit = |cell: usize| {
                !forbidden[cell]
                    && (grid.is_water_with_dsm_roof(cell, profile.min_depth_m)
                        || grid.is_navigable_water(
                            cell,
                            profile.min_depth_m,
                            profile.min_bridge_clearance_m,
                        ))
            };
            if !can_visit(v) {
                continue;
            }
            if dx != 0 && dy != 0 {
                let c1 = uy * dim + nx;
                let c2 = ny * dim + ux;
                if !can_visit(c1) && !can_visit(c2) {
                    continue;
                }
            }
            let step_m = if dx != 0 && dy != 0 {
                grid.cell_m * std::f64::consts::SQRT_2
            } else {
                grid.cell_m
            };
            let nd = d + step_m;
            if nd > WELL_DOCK_ESCAPE_RADIUS_M {
                continue;
            }
            let v_local = (ny - y0) * bw + (nx - x0);
            if nd < best_dist[v_local] {
                best_dist[v_local] = nd;
                bfs_heap.push(HeapEntry {
                    time_s: nd as f32,
                    node: v_local as u32,
                });
            }
        }
    }

    seeded_any
}

impl FieldSearch {
    /// Prepare a deterministic forward or reverse ground Dijkstra search.
    ///
    /// Reverse searches (`reverse == true`) accept finite positive or `+INFINITY`
    /// horizons and always seed objective cells at `0.0` (never applying `boarding_delay_s`).
    pub fn new(
        grid: Arc<NavGrid>,
        profile: MoverProfile,
        forbidden: Arc<Vec<bool>>,
        sources: &[Source],
        horizon_s: f64,
        reverse: bool,
    ) -> Result<Self, RoutingError> {
        Self::new_with_mode(
            grid,
            profile,
            forbidden,
            sources,
            horizon_s,
            reverse,
            DomainMode::Ground,
        )
    }

    /// Prepare a deterministic forward or reverse Dijkstra search under `mode`.
    ///
    /// `Source::start_s` is used directly as departure time (callers such as
    /// `DodLayer::opening_sources` already include `boarding_delay_s` in `start_s`).
    pub fn new_with_mode(
        grid: Arc<NavGrid>,
        profile: MoverProfile,
        forbidden: Arc<Vec<bool>>,
        sources: &[Source],
        horizon_s: f64,
        reverse: bool,
        mode: DomainMode,
    ) -> Result<Self, RoutingError> {
        let dim = grid.dim;
        let n = dim * dim;
        if forbidden.len() != n {
            return Err(RoutingError::DimensionMismatch);
        }
        let valid_horizon = if reverse {
            !horizon_s.is_nan() && horizon_s > 0.0
        } else {
            horizon_s.is_finite() && horizon_s > 0.0
        };
        if !valid_horizon {
            return Err(RoutingError::InvalidHorizon);
        }

        let req_w_dm = req_width_dm(&profile);
        let mut time_s = vec![f32::INFINITY; n];
        let mut parent = vec![u32::MAX; n];
        let mut source_index = vec![u32::MAX; n];
        let mut heap = BinaryHeap::new();
        let mut seeded_sources = 0usize;
        let mut snapped_sources = 0usize;
        let mut unseeded_sources = 0usize;

        let half_map = grid.map_size * 0.5;
        let max_oob = AIR_SEA_OOB_HALF_MAP_MULT * half_map;

        for (src_i, src) in sources.iter().enumerate() {
            if !is_valid_source(src) {
                continue;
            }
            if !reverse && src.start_s >= horizon_s {
                continue;
            }

            let Some((cx, cy)) = grid.world_to_cell(src.at) else {
                if mode == DomainMode::Sea
                    && (src.at.x - half_map).abs() <= max_oob
                    && (src.at.y - half_map).abs() <= max_oob
                {
                    let clamped = Vec2::new(
                        src.at.x.clamp(0.0, grid.map_size),
                        src.at.y.clamp(0.0, grid.map_size),
                    );
                    if let Some(entry_idx) =
                        find_nearest_sea_entry_cell(&grid, &profile, &forbidden, clamped, reverse)
                    {
                        let center = grid.cell_center(entry_idx);
                        let dist = (center.x - src.at.x).hypot(center.y - src.at.y);
                        let seed_t = if reverse {
                            0.0_f32
                        } else {
                            (src.start_s + dist / profile.water_mps) as f32
                        };
                        if seed_t.is_finite() && (reverse || f64::from(seed_t) < horizon_s) {
                            seeded_sources += 1;
                            snapped_sources += 1;
                            if seed_t < time_s[entry_idx] {
                                time_s[entry_idx] = seed_t;
                                parent[entry_idx] = u32::MAX;
                                source_index[entry_idx] = src_i as u32;
                                heap.push(HeapEntry {
                                    time_s: seed_t,
                                    node: entry_idx as u32,
                                });
                            }
                        }
                    } else {
                        unseeded_sources += 1;
                    }
                }
                continue;
            };

            let idx = cy * dim + cx;
            if forbidden[idx] {
                continue;
            }

            match mode {
                DomainMode::Ground => {
                    if grid.water[idx] {
                        continue;
                    }
                    let target_idx = if has_any_incident_edge_with_mode(
                        &grid,
                        &profile,
                        &forbidden,
                        req_w_dm,
                        idx,
                        reverse,
                        DomainMode::Ground,
                    ) {
                        idx
                    } else {
                        let rad = src
                            .radius_m
                            .clamp(0.0, MAX_SOURCE_RADIUS_M)
                            .max(2.0 * grid.cell_m);
                        match find_nearest_passable_cell(
                            &grid,
                            &profile,
                            &forbidden,
                            src.at,
                            rad,
                            reverse,
                            DomainMode::Ground,
                            |_| true,
                        ) {
                            Some(snapped) => {
                                snapped_sources += 1;
                                snapped
                            }
                            None => {
                                unseeded_sources += 1;
                                continue;
                            }
                        }
                    };
                    let seed_t = if reverse { 0.0_f32 } else { src.start_s as f32 };
                    seeded_sources += 1;
                    if seed_t < time_s[target_idx] {
                        time_s[target_idx] = seed_t;
                        parent[target_idx] = u32::MAX;
                        source_index[target_idx] = src_i as u32;
                        heap.push(HeapEntry {
                            time_s: seed_t,
                            node: target_idx as u32,
                        });
                    }
                }
                DomainMode::Sea => {
                    if !sea_params_valid(&profile) {
                        unseeded_sources += 1;
                        continue;
                    }
                    if grid.is_navigable_water(
                        idx,
                        profile.min_depth_m,
                        profile.min_bridge_clearance_m,
                    ) && has_any_incident_edge_with_mode(
                        &grid,
                        &profile,
                        &forbidden,
                        req_w_dm,
                        idx,
                        reverse,
                        DomainMode::Sea,
                    ) {
                        let seed_t = if reverse { 0.0_f32 } else { src.start_s as f32 };
                        seeded_sources += 1;
                        if seed_t < time_s[idx] {
                            time_s[idx] = seed_t;
                            parent[idx] = u32::MAX;
                            source_index[idx] = src_i as u32;
                            heap.push(HeapEntry {
                                time_s: seed_t,
                                node: idx as u32,
                            });
                        }
                    } else if grid.is_water_with_dsm_roof(idx, profile.min_depth_m) {
                        if seed_well_dock_escape(
                            &grid,
                            &profile,
                            &forbidden,
                            req_w_dm,
                            DomainMode::Sea,
                            reverse,
                            horizon_s,
                            idx,
                            src.start_s,
                            src_i as u32,
                            &mut time_s,
                            &mut parent,
                            &mut source_index,
                            &mut heap,
                        ) {
                            seeded_sources += 1;
                        } else {
                            unseeded_sources += 1;
                        }
                    } else {
                        let rad = src
                            .radius_m
                            .clamp(0.0, MAX_SOURCE_RADIUS_M)
                            .max(2.0 * grid.cell_m);
                        match find_nearest_passable_cell(
                            &grid,
                            &profile,
                            &forbidden,
                            src.at,
                            rad,
                            reverse,
                            DomainMode::Sea,
                            |_| true,
                        ) {
                            Some(snapped) => {
                                let center = grid.cell_center(snapped);
                                let dist = (center.x - src.at.x).hypot(center.y - src.at.y);
                                let seed_t = if reverse {
                                    0.0_f32
                                } else {
                                    (src.start_s + dist / profile.water_mps) as f32
                                };
                                if seed_t.is_finite() && (reverse || f64::from(seed_t) < horizon_s)
                                {
                                    seeded_sources += 1;
                                    snapped_sources += 1;
                                    if seed_t < time_s[snapped] {
                                        time_s[snapped] = seed_t;
                                        parent[snapped] = u32::MAX;
                                        source_index[snapped] = src_i as u32;
                                        heap.push(HeapEntry {
                                            time_s: seed_t,
                                            node: snapped as u32,
                                        });
                                    }
                                }
                            }
                            None => {
                                unseeded_sources += 1;
                            }
                        }
                    }
                }
                DomainMode::Amphibious => {
                    if grid.road[idx] != RoadClass::Bridge as u8
                        && !grid.is_navigable_water(
                            idx,
                            profile.min_depth_m,
                            profile.min_bridge_clearance_m,
                        )
                        && grid.is_water_with_dsm_roof(idx, profile.min_depth_m)
                    {
                        if seed_well_dock_escape(
                            &grid,
                            &profile,
                            &forbidden,
                            req_w_dm,
                            DomainMode::Amphibious,
                            reverse,
                            horizon_s,
                            idx,
                            src.start_s,
                            src_i as u32,
                            &mut time_s,
                            &mut parent,
                            &mut source_index,
                            &mut heap,
                        ) {
                            seeded_sources += 1;
                        } else {
                            unseeded_sources += 1;
                        }
                    } else {
                        let direct_ok = (grid.is_amphib_ground(idx)
                            || (sea_params_valid(&profile)
                                && grid.is_amphib_water(idx, &profile)))
                            && has_any_incident_edge_with_mode(
                                &grid,
                                &profile,
                                &forbidden,
                                req_w_dm,
                                idx,
                                reverse,
                                DomainMode::Amphibious,
                            );
                        let target_idx = if direct_ok {
                            idx
                        } else {
                            let rad = src
                                .radius_m
                                .clamp(0.0, MAX_SOURCE_RADIUS_M)
                                .max(2.0 * grid.cell_m);
                            match find_nearest_passable_cell(
                                &grid,
                                &profile,
                                &forbidden,
                                src.at,
                                rad,
                                reverse,
                                DomainMode::Amphibious,
                                |_| true,
                            ) {
                                Some(snapped) => {
                                    snapped_sources += 1;
                                    snapped
                                }
                                None => {
                                    unseeded_sources += 1;
                                    continue;
                                }
                            }
                        };
                        let seed_t = if reverse { 0.0_f32 } else { src.start_s as f32 };
                        seeded_sources += 1;
                        if seed_t < time_s[target_idx] {
                            time_s[target_idx] = seed_t;
                            parent[target_idx] = u32::MAX;
                            source_index[target_idx] = src_i as u32;
                            heap.push(HeapEntry {
                                time_s: seed_t,
                                node: target_idx as u32,
                            });
                        }
                    }
                }
            }
        }

        Ok(Self {
            grid,
            profile,
            forbidden,
            mode,
            req_w_dm,
            horizon_s,
            reverse,
            time_s,
            parent,
            source_index,
            heap,
            seeded_sources,
            snapped_sources,
            unseeded_sources,
            frontier_truncated: false,
        })
    }

    /// Advance the search by up to `max_pops` settled cells.
    pub fn step(&mut self, max_pops: usize) -> SearchStatus {
        let dim = self.grid.dim;
        let mut pops = 0usize;

        while pops < max_pops {
            let Some(entry) = self.heap.pop() else {
                break;
            };
            let u = entry.node as usize;
            if entry.time_s.total_cmp(&self.time_s[u]) != Ordering::Equal {
                continue;
            }
            pops += 1;

            let ux = (u % dim) as isize;
            let uy = (u / dim) as isize;
            for &(dx, dy) in &NEIGHBORS_8 {
                let nx_i = ux + dx;
                let ny_i = uy + dy;
                if nx_i < 0 || ny_i < 0 || nx_i as usize >= dim || ny_i as usize >= dim {
                    continue;
                }
                let v = ny_i as usize * dim + nx_i as usize;
                let Some(dt) = edge_time_with_mode(
                    &self.grid,
                    &self.profile,
                    &self.forbidden,
                    self.req_w_dm,
                    u,
                    v,
                    self.reverse,
                    self.mode,
                ) else {
                    continue;
                };
                let cand_t = f64::from(entry.time_s) + dt;
                if self.horizon_s.is_finite() && cand_t > self.horizon_s {
                    self.frontier_truncated = true;
                    continue;
                }
                let cand_f32 = cand_t as f32;
                if !cand_f32.is_finite() {
                    continue;
                }
                if self.horizon_s.is_finite() && f64::from(cand_f32) > self.horizon_s {
                    self.frontier_truncated = true;
                    continue;
                }
                if cand_f32 < self.time_s[v] {
                    self.time_s[v] = cand_f32;
                    self.parent[v] = entry.node;
                    self.source_index[v] = self.source_index[u];
                    self.heap.push(HeapEntry {
                        time_s: cand_f32,
                        node: v as u32,
                    });
                }
            }

            if self.mode == DomainMode::Amphibious {
                for_each_underpass_edge(
                    &self.grid,
                    &self.profile,
                    &self.forbidden,
                    u,
                    |v, dt| {
                        let cand_t = f64::from(entry.time_s) + dt;
                        if self.horizon_s.is_finite() && cand_t > self.horizon_s {
                            self.frontier_truncated = true;
                            return;
                        }
                        let cand_f32 = cand_t as f32;
                        if !cand_f32.is_finite() {
                            return;
                        }
                        if self.horizon_s.is_finite() && f64::from(cand_f32) > self.horizon_s {
                            self.frontier_truncated = true;
                            return;
                        }
                        if cand_f32 < self.time_s[v] {
                            self.time_s[v] = cand_f32;
                            self.parent[v] = entry.node;
                            self.source_index[v] = self.source_index[u];
                            self.heap.push(HeapEntry {
                                time_s: cand_f32,
                                node: v as u32,
                            });
                        }
                    },
                );
            }
        }

        if self.heap.is_empty() {
            SearchStatus::Done
        } else {
            SearchStatus::InProgress { pops }
        }
    }

    /// Consume the search and return the resulting [`CostField`].
    pub fn finish(self) -> CostField {
        CostField {
            dim: self.grid.dim,
            cell_m: self.grid.cell_m,
            mode: self.mode,
            max_horizon_s: self.horizon_s,
            time_s: self.time_s,
            parent: self.parent,
            source_index: self.source_index,
            seeded_sources: self.seeded_sources,
            snapped_sources: self.snapped_sources,
            unseeded_sources: self.unseeded_sources,
            frontier_truncated: self.frontier_truncated,
        }
    }
}

/// Completed arrival-time and parent-tree field for one mover class.
#[derive(Debug, Clone)]
pub struct CostField {
    pub dim: usize,
    pub cell_m: f64,
    pub mode: DomainMode,
    pub max_horizon_s: f64,
    pub time_s: Vec<f32>,
    pub parent: Vec<u32>,
    pub source_index: Vec<u32>,
    pub seeded_sources: usize,
    pub snapped_sources: usize,
    pub unseeded_sources: usize,
    pub frontier_truncated: bool,
}

/// Max number of cells spanned by a local pocket-escape bypass rollback.
const MAX_RECOVERY_CELLS: usize = 32;

/// Max `0.5 m` lattice vertex count allowed in a local pocket-escape window (~128x128 m).
const MAX_RECOVERY_LATTICE_CELLS: usize = 65_536;

/// Max recovery retries in `CostField::route_to` before failing closed with `NoPath`.
const MAX_RECOVERY_ATTEMPTS: usize = 128;

#[derive(Clone, Copy)]
struct StepCheckpoint {
    chain_idx: usize,
    poly_len: usize,
    distance_m: f64,
    eta_s: f64,
    from_pull: bool,
}

impl CostField {
    /// Arrival time (s) at world position `p`, or `None` if OOB, non-finite, or unreached.
    pub fn time_at(&self, p: Vec2) -> Option<f64> {
        let map_size = self.dim as f64 * self.cell_m;
        let (ix, iy) = world_to_cell_raw(p, self.dim, self.cell_m, map_size)?;
        let t = self.time_s.get(iy * self.dim + ix).copied()?;
        t.is_finite().then_some(f64::from(t))
    }

    /// Trace and string-pull a clearance-validated route from the winning source to `target`
    /// using this field's solved [`DomainMode`].
    pub fn route_to(
        &self,
        target: Vec2,
        grid: &NavGrid,
        profile: &MoverProfile,
        forbidden: &[bool],
        dsm: Option<&DsmGrid>,
    ) -> Result<Route, RouteFailure> {
        self.route_to_with_mode(target, grid, profile, forbidden, dsm, self.mode)
    }

    /// Trace and string-pull a clearance-validated route from the winning source to `target`
    /// under an explicit [`DomainMode`].
    pub fn route_to_with_mode(
        &self,
        target: Vec2,
        grid: &NavGrid,
        profile: &MoverProfile,
        forbidden: &[bool],
        dsm: Option<&DsmGrid>,
        mode: DomainMode,
    ) -> Result<Route, RouteFailure> {
        let n = self.dim * self.dim;
        let Some((gx, gy)) = grid.world_to_cell(target) else {
            return Err(RouteFailure::OutOfBounds);
        };
        if let Some(d) = dsm {
            if (d.cell_size_m() - 1.0).abs() > 1e-6
                || (d.map_extent_m() - grid.map_size).abs() > 1e-3
            {
                return Err(RouteFailure::NoPath);
            }
        }
        if self.dim != grid.dim
            || self.time_s.len() != n
            || self.parent.len() != n
            || forbidden.len() != n
        {
            return Err(RouteFailure::GoalBlocked);
        }
        if self.seeded_sources == 0 {
            return Err(RouteFailure::StartBlocked);
        }

        let goal = gy * self.dim + gx;
        let goal_allowed = match mode {
            DomainMode::Ground => !grid.water[goal] && !forbidden[goal],
            DomainMode::Sea => {
                !forbidden[goal]
                    && grid.is_navigable_water(
                        goal,
                        profile.min_depth_m,
                        profile.min_bridge_clearance_m,
                    )
            }
            DomainMode::Amphibious => {
                !forbidden[goal]
                    && (grid.is_amphib_ground(goal)
                        || (sea_params_valid(profile) && grid.is_amphib_water(goal, profile)))
            }
        };
        if !goal_allowed {
            return Err(RouteFailure::GoalBlocked);
        }

        let req_w_dm = req_width_dm(profile);
        if !self.time_s[goal].is_finite() {
            if !has_any_incident_edge_with_mode(
                grid, profile, forbidden, req_w_dm, goal, true, mode,
            ) {
                return Err(RouteFailure::GoalBlocked);
            }
            if !self.frontier_truncated {
                return Err(RouteFailure::NoPath);
            }
            return if bfs_reaches_finite_time_with_mode(
                self, grid, profile, forbidden, req_w_dm, goal, mode,
            ) {
                Err(RouteFailure::BeyondHorizon)
            } else {
                Err(RouteFailure::NoPath)
            };
        }

        let cell_chain = reconstruct_cell_chain(&self.parent, goal, n);
        let root_cell = cell_chain[0];
        let src_index = self
            .source_index
            .get(root_cell)
            .copied()
            .filter(|&idx| idx != u32::MAX)
            .map(|idx| idx as usize);
        let leg_kind = match mode {
            DomainMode::Sea => RouteLegKind::Sea,
            DomainMode::Ground | DomainMode::Amphibious => RouteLegKind::Ground,
        };
        let is_amphib = mode == DomainMode::Amphibious;

        let root_startup_s = f64::from(self.time_s[root_cell]).max(0.0);

        if cell_chain.len() == 1 {
            let p = grid.cell_center(root_cell);
            let eta_s = f64::from(self.time_s[root_cell]);
            let pts = vec![p];
            return Ok(Route {
                polyline: pts.clone(),
                distance_m: 0.0,
                eta_s,
                startup_s: root_startup_s,
                disembark_s: 0.0,
                source_index: src_index,
                legs: vec![RouteLeg {
                    kind: leg_kind,
                    points: pts,
                    duration_s: eta_s,
                    distance_m: 0.0,
                }],
                transition: None,
                amphibious: is_amphib,
                airframe_label: None,
            });
        }

        let mut cum_t = Vec::with_capacity(cell_chain.len());
        cum_t.push(0.0_f64);
        for pair in cell_chain.windows(2) {
            let u = pair[0];
            let v = pair[1];
            let dt = match mode {
                DomainMode::Ground => {
                    edge_time_s(grid, profile, forbidden, req_w_dm, u, v, false)
                }
                DomainMode::Sea => edge_time_sea(grid, profile, forbidden, u, v, false),
                DomainMode::Amphibious => {
                    amphib_pair_time_s(grid, profile, forbidden, req_w_dm, u, v)
                }
            }
            .unwrap_or_else(|| (f64::from(self.time_s[v]) - f64::from(self.time_s[u])).max(0.0));
            cum_t.push(cum_t.last().copied().unwrap_or(0.0) + dt);
        }

        let mut polyline = vec![grid.cell_center(root_cell)];
        let mut eta_s = f64::from(self.time_s[root_cell]);
        let mut distance_m = 0.0_f64;
        let mut i = 0usize;
        let mut banned_pull = vec![false; cell_chain.len()];
        let mut checkpoints = vec![StepCheckpoint {
            chain_idx: 0,
            poly_len: 1,
            distance_m: 0.0,
            eta_s,
            from_pull: false,
        }];
        let mut recovery_attempts = 0usize;

        while i + 1 < cell_chain.len() {
            let a = *polyline.last().expect("polyline seeded with root");
            let mut chosen = i + 1;
            let mut chosen_t = cum_t[i + 1] - cum_t[i];

            for j in (i + 2..cell_chain.len()).rev() {
                if banned_pull[j] {
                    continue;
                }
                let b = grid.cell_center(cell_chain[j]);
                let orig_t = cum_t[j] - cum_t[i];
                let chord_opt = match mode {
                    DomainMode::Ground => {
                        validate_chord(a, b, orig_t, grid, profile, forbidden, dsm)
                    }
                    DomainMode::Sea => {
                        validate_chord_sea(a, b, orig_t, grid, profile, forbidden)
                    }
                    DomainMode::Amphibious => {
                        validate_chord_amphib(a, b, orig_t, grid, profile, forbidden, dsm)
                    }
                };
                if let Some(chord_t) = chord_opt {
                    chosen = j;
                    chosen_t = chord_t;
                    break;
                }
            }

            if chosen > i + 1 {
                let b = grid.cell_center(cell_chain[chosen]);
                if (b.x - a.x).hypot(b.y - a.y) > 1e-9 {
                    distance_m += (b.x - a.x).hypot(b.y - a.y);
                    polyline.push(b);
                }
                eta_s += chosen_t;
                i = chosen;
                checkpoints.push(StepCheckpoint {
                    chain_idx: i,
                    poly_len: polyline.len(),
                    distance_m,
                    eta_s,
                    from_pull: true,
                });
                continue;
            }

            let u = cell_chain[i];
            let v = cell_chain[chosen];
            let b = grid.cell_center(v);
            let skip_ground_dsm = match mode {
                DomainMode::Sea => true,
                DomainMode::Amphibious => {
                    sea_params_valid(profile)
                        && grid.is_amphib_water(u, profile)
                        && grid.is_amphib_water(v, profile)
                }
                DomainMode::Ground => false,
            };
            if skip_ground_dsm {
                if (b.x - a.x).hypot(b.y - a.y) > 1e-9 {
                    distance_m += (b.x - a.x).hypot(b.y - a.y);
                    polyline.push(b);
                }
                eta_s += chosen_t;
                i = chosen;
                checkpoints.push(StepCheckpoint {
                    chain_idx: i,
                    poly_len: polyline.len(),
                    distance_m,
                    eta_s,
                    from_pull: false,
                });
                continue;
            }

            let Some(d) = dsm else {
                if (b.x - a.x).hypot(b.y - a.y) > 1e-9 {
                    distance_m += (b.x - a.x).hypot(b.y - a.y);
                    polyline.push(b);
                }
                eta_s += chosen_t;
                i = chosen;
                checkpoints.push(StepCheckpoint {
                    chain_idx: i,
                    poly_len: polyline.len(),
                    distance_m,
                    eta_s,
                    from_pull: false,
                });
                continue;
            };

            if chord_dsm_clear(a, b, grid, profile, d) && point_dsm_clear(b, grid, profile, d) {
                if (b.x - a.x).hypot(b.y - a.y) > 1e-9 {
                    distance_m += (b.x - a.x).hypot(b.y - a.y);
                    polyline.push(b);
                }
                eta_s += chosen_t;
                i = chosen;
                checkpoints.push(StepCheckpoint {
                    chain_idx: i,
                    poly_len: polyline.len(),
                    distance_m,
                    eta_s,
                    from_pull: false,
                });
                continue;
            }

            if let Some(applied) = try_bypass_span(a, b, &cell_chain[i..=chosen], i == 0, grid, profile, d) {
                apply_bypass_to_route(&mut polyline, &mut distance_m, applied);
                eta_s += chosen_t;
                i = chosen;
                checkpoints.push(StepCheckpoint {
                    chain_idx: i,
                    poly_len: polyline.len(),
                    distance_m,
                    eta_s,
                    from_pull: false,
                });
                continue;
            }

            // Local pocket-escape recovery: an earlier string-pull or split-cell bypass
            // landed in a sub-cell pocket disconnected from `cell_chain[i + 1]`. Roll back
            // across recent checkpoints within a bounded local lattice window, or reject an
            // earlier long string-pull chord that landed inside a dead-end pocket.
            recovery_attempts += 1;
            if recovery_attempts > MAX_RECOVERY_ATTEMPTS {
                return Err(RouteFailure::NoPath);
            }
            let target_i = i + 1;
            let mut recovered = false;
            let mut cp_idx = checkpoints.len().saturating_sub(1);
            while cp_idx > 0 {
                cp_idx -= 1;
                let cp = checkpoints[cp_idx];
                let back_i = cp.chain_idx;
                let span_cells = &cell_chain[back_i..=target_i];
                if !bypass_window_fits_budget(span_cells, grid, d) {
                    if checkpoints[cp_idx + 1].from_pull {
                        banned_pull[checkpoints[cp_idx + 1].chain_idx] = true;
                        polyline.truncate(cp.poly_len);
                        distance_m = cp.distance_m;
                        eta_s = cp.eta_s;
                        i = back_i;
                        checkpoints.truncate(cp_idx + 1);
                        recovered = true;
                    }
                    break;
                }
                let start_p = if back_i == 0 {
                    grid.cell_center(cell_chain[0])
                } else {
                    polyline[cp.poly_len - 1]
                };
                if let Some(applied) =
                    try_bypass_span(start_p, b, span_cells, back_i == 0, grid, profile, d)
                {
                    polyline.truncate(cp.poly_len);
                    if back_i == 0 {
                        polyline[0] = start_p;
                    }
                    distance_m = cp.distance_m;
                    eta_s = cp.eta_s + (cum_t[target_i] - cum_t[back_i]);
                    apply_bypass_to_route(&mut polyline, &mut distance_m, applied);
                    i = target_i;
                    checkpoints.truncate(cp_idx + 1);
                    checkpoints.push(StepCheckpoint {
                        chain_idx: i,
                        poly_len: polyline.len(),
                        distance_m,
                        eta_s,
                        from_pull: false,
                    });
                    recovered = true;
                    break;
                }
            }
            if !recovered {
                return Err(RouteFailure::NoPath);
            }
        }

        let legs = vec![RouteLeg {
            kind: leg_kind,
            points: polyline.clone(),
            duration_s: eta_s,
            distance_m,
        }];
        Ok(Route {
            polyline,
            distance_m,
            eta_s,
            startup_s: root_startup_s,
            disembark_s: 0.0,
            source_index: src_index,
            legs,
            transition: None,
            amphibious: is_amphib,
            airframe_label: None,
        })
    }
}

fn reconstruct_cell_chain(parent: &[u32], goal: usize, max_steps: usize) -> Vec<usize> {
    let mut chain = Vec::new();
    let mut cur = goal;
    for _ in 0..=max_steps {
        chain.push(cur);
        let p = parent[cur];
        if p == u32::MAX {
            break;
        }
        cur = p as usize;
        if cur >= parent.len() {
            break;
        }
    }
    chain.reverse();
    chain
}

/// Iterative horizon-free backward BFS distinguishing `BeyondHorizon` from `NoPath`.
fn bfs_reaches_finite_time_with_mode(
    field: &CostField,
    grid: &NavGrid,
    profile: &MoverProfile,
    forbidden: &[bool],
    req_w_dm: u8,
    goal: usize,
    mode: DomainMode,
) -> bool {
    let dim = grid.dim;
    let mut visited = vec![false; dim * dim];
    let mut queue = VecDeque::new();
    visited[goal] = true;
    queue.push_back(goal);

    while let Some(cur) = queue.pop_front() {
        let cx = (cur % dim) as isize;
        let cy = (cur / dim) as isize;
        for &(dx, dy) in &NEIGHBORS_8 {
            let nx = cx + dx;
            let ny = cy + dy;
            if nx < 0 || ny < 0 || nx as usize >= dim || ny as usize >= dim {
                continue;
            }
            let prev = ny as usize * dim + nx as usize;
            if visited[prev] {
                continue;
            }
            if edge_time_with_mode(grid, profile, forbidden, req_w_dm, cur, prev, true, mode)
                .is_none()
            {
                continue;
            }
            if field.time_s[prev].is_finite() {
                return true;
            }
            visited[prev] = true;
            queue.push_back(prev);
        }
        if mode == DomainMode::Amphibious {
            let mut hit_finite = false;
            for_each_underpass_edge(grid, profile, forbidden, cur, |prev, _| {
                if hit_finite || visited[prev] {
                    return;
                }
                if field.time_s[prev].is_finite() {
                    hit_finite = true;
                } else {
                    visited[prev] = true;
                    queue.push_back(prev);
                }
            });
            if hit_finite {
                return true;
            }
        }
    }
    false
}

fn point_dsm_clear(p: Vec2, grid: &NavGrid, profile: &MoverProfile, dsm: &DsmGrid) -> bool {
    if !profile.min_width_m.is_finite() || profile.min_width_m <= 0.0 {
        return false;
    }
    let half_w = profile.min_width_m.min(8.0) * 0.5;
    let req = (half_w - DSM_RAY_SKIN_M).max(0.0);
    let req2 = req * req;
    let gs = usize::from(dsm.grid_size());
    let step_m = dsm.height_step_m();
    let x0 = (p.x - half_w).floor().max(0.0) as usize;
    let y0 = (p.y - half_w).floor().max(0.0) as usize;
    let x1 = ((p.x + half_w).ceil().max(0.0) as usize).min(gs);
    let y1 = ((p.y + half_w).ceil().max(0.0) as usize).min(gs);
    for my in y0..y1 {
        for mx in x0..x1 {
            let agl = f64::from(dsm.raw_at_cell(mx, my)) * step_m;
            if agl >= DSM_OBSTACLE_MIN_AGL_M
                && grid.road_class_at_world(Vec2::new(mx as f64 + 0.5, my as f64 + 0.5))
                    != RoadClass::Bridge
            {
                let cx = p.x.clamp(mx as f64, (mx + 1) as f64);
                let cy = p.y.clamp(my as f64, (my + 1) as f64);
                let d2 = (p.x - cx) * (p.x - cx) + (p.y - cy) * (p.y - cy);
                if d2 < req2 {
                    return false;
                }
            }
        }
    }
    true
}

/// Tiny inward inset so rays grazing the exact boundary face of a corridor
/// (e.g., a 4.0 m tank centered in a 4.0 m road) do not falsely trigger hits.
const DSM_RAY_SKIN_M: f64 = 1e-4;

fn chord_dsm_clear(
    a: Vec2,
    b: Vec2,
    grid: &NavGrid,
    profile: &MoverProfile,
    dsm: &DsmGrid,
) -> bool {
    if !profile.min_width_m.is_finite() || profile.min_width_m <= 0.0 {
        return false;
    }
    let width_m = profile.min_width_m.min(8.0);
    let span_m = (width_m - 2.0 * DSM_RAY_SKIN_M).max(0.0);
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len = dx.hypot(dy);
    if !len.is_finite() || len <= 0.0 {
        return true;
    }
    // Fencepost-safe ray count guarantees lateral spacing <= 1.000 m for every mover width.
    let k = (width_m.ceil() as usize).saturating_add(1);
    let px = -dy / len;
    let py = dx / len;
    for r in 0..k {
        let frac = r as f64 / (k - 1) as f64;
        let off = (frac - 0.5) * span_m;
        let from_r = Vec2::new(a.x + px * off, a.y + py * off);
        let to_r = Vec2::new(b.x + px * off, b.y + py * off);
        let mut blocked = false;
        dsm.visit_segment_cells(from_r, to_r, |span| {
            if span.agl_m >= DSM_OBSTACLE_MIN_AGL_M
                && grid.road_class_at_world(span.cell_center) != RoadClass::Bridge
            {
                blocked = true;
            }
        });
        if blocked {
            return false;
        }
    }
    true
}

struct BypassPath {
    start_clipped: bool,
    replace_start: bool,
    waypoints: Vec<Vec2>,
}

struct AppliedBypass {
    replace_start_with: Option<Vec2>,
    waypoints: Vec<Vec2>,
    end_point: Option<Vec2>,
    added_dist: f64,
}

fn cell_span_1m_bbox(cells: &[usize], dim: usize, cm: f64, gs: usize) -> Option<(usize, usize, usize, usize)> {
    if cells.len() < 2 || gs == 0 {
        return None;
    }
    let mut min_cx = usize::MAX;
    let mut max_cx = 0usize;
    let mut min_cy = usize::MAX;
    let mut max_cy = 0usize;
    for &c in cells {
        let cx = c % dim;
        let cy = c / dim;
        min_cx = min_cx.min(cx);
        max_cx = max_cx.max(cx);
        min_cy = min_cy.min(cy);
        max_cy = max_cy.max(cy);
    }
    let inner_x0 = ((min_cx as f64 * cm).floor().max(0.0) as usize).min(gs - 1);
    let inner_y0 = ((min_cy as f64 * cm).floor().max(0.0) as usize).min(gs - 1);
    let inner_x1 = (((max_cx + 1) as f64 * cm).ceil().max(1.0) as usize).min(gs);
    let inner_y1 = (((max_cy + 1) as f64 * cm).ceil().max(1.0) as usize).min(gs);
    Some((inner_x0, inner_y0, inner_x1, inner_y1))
}

fn bypass_window_fits_budget(cells: &[usize], grid: &NavGrid, dsm: &DsmGrid) -> bool {
    if cells.len() > MAX_RECOVERY_CELLS {
        return false;
    }
    let gs = usize::from(dsm.grid_size());
    let Some((x0, y0, x1, y1)) = cell_span_1m_bbox(cells, grid.dim, grid.cell_m, gs) else {
        return false;
    };
    let bw = (x1.saturating_sub(x0)) * 2 + 1;
    let bh = (y1.saturating_sub(y0)) * 2 + 1;
    bw.saturating_mul(bh) <= MAX_RECOVERY_LATTICE_CELLS
}

fn try_bypass_span(
    a: Vec2,
    b: Vec2,
    cells: &[usize],
    allow_start_relocate: bool,
    grid: &NavGrid,
    profile: &MoverProfile,
    dsm: &DsmGrid,
) -> Option<AppliedBypass> {
    let bypass = bypass_cell_span_waypoints(a, b, cells, grid, profile, dsm, allow_start_relocate)?;
    let (replace_start_with, rest) = if bypass.start_clipped {
        if allow_start_relocate && bypass.replace_start {
            let first = *bypass.waypoints.first()?;
            (Some(first), &bypass.waypoints[1..])
        } else {
            return None;
        }
    } else {
        (None, bypass.waypoints.as_slice())
    };

    let mut prev = replace_start_with.unwrap_or(a);
    let mut added_dist = 0.0_f64;
    let mut waypoints = Vec::with_capacity(rest.len());
    for &wp in rest {
        added_dist += (wp.x - prev.x).hypot(wp.y - prev.y);
        waypoints.push(wp);
        prev = wp;
    }

    let v = *cells.last()?;
    let end_point = if !chord_dsm_clear(prev, b, grid, profile, dsm)
        || !point_dsm_clear(b, grid, profile, dsm)
    {
        // Only keep `prev` as the step endpoint when it actually reached cell `v`
        // (never silently drop `v` while advancing `i` and charging `chosen_t`).
        let (vx, vy) = (v % grid.dim, v / grid.dim);
        let eps = 1e-6;
        let x0 = vx as f64 * grid.cell_m - eps;
        let x1 = (vx + 1) as f64 * grid.cell_m + eps;
        let y0 = vy as f64 * grid.cell_m - eps;
        let y1 = (vy + 1) as f64 * grid.cell_m + eps;
        if prev.x >= x0 && prev.x <= x1 && prev.y >= y0 && prev.y <= y1 {
            None
        } else {
            return None;
        }
    } else if (b.x - prev.x).hypot(b.y - prev.y) > 1e-9 {
        added_dist += (b.x - prev.x).hypot(b.y - prev.y);
        Some(b)
    } else {
        None
    };

    Some(AppliedBypass {
        replace_start_with,
        waypoints,
        end_point,
        added_dist,
    })
}

fn apply_bypass_to_route(polyline: &mut Vec<Vec2>, distance_m: &mut f64, applied: AppliedBypass) {
    if let Some(first) = applied.replace_start_with {
        polyline[0] = first;
    }
    polyline.extend(applied.waypoints);
    if let Some(end_p) = applied.end_point {
        polyline.push(end_p);
    }
    *distance_m += applied.added_dist;
}

/// Computes minimal `0.5 m` sub-cell bypass waypoints across `cells[0] ..= cells[last]`
/// inside their local bounding window when a straight cell-center chord clips a DSM obstacle.
///
/// Returns `None` if no obstacle-clearing path connects `cells[0]` to `cells[last]` inside the window.
fn bypass_cell_span_waypoints(
    a: Vec2,
    b: Vec2,
    cells: &[usize],
    grid: &NavGrid,
    profile: &MoverProfile,
    dsm: &DsmGrid,
    allow_start_relocate: bool,
) -> Option<BypassPath> {
    if (dsm.cell_size_m() - 1.0).abs() > 1e-6 || (dsm.map_extent_m() - grid.map_size).abs() > 1e-3 {
        return None;
    }
    let gs = usize::from(dsm.grid_size());
    let dim = grid.dim;
    let cm = grid.cell_m;

    let u = *cells.first()?;
    let v = *cells.last()?;
    let (ux, uy) = (u % dim, u / dim);
    let (vx, vy) = (v % dim, v / dim);

    // Inner bounding box covering all cells in the span in 1 m cells.
    let (inner_x0, inner_y0, inner_x1, inner_y1) = cell_span_1m_bbox(cells, dim, cm, gs)?;

    // Pad with EDT_HALO_M so border obstacles are reflected accurately in the local EDT.
    let win_x0 = inner_x0.saturating_sub(EDT_HALO_M);
    let win_y0 = inner_y0.saturating_sub(EDT_HALO_M);
    let win_x1 = (inner_x1 + EDT_HALO_M).min(gs);
    let win_y1 = (inner_y1 + EDT_HALO_M).min(gs);
    let win_w = win_x1.saturating_sub(win_x0);
    let win_h = win_y1.saturating_sub(win_y0);
    if win_w == 0 || win_h == 0 {
        return None;
    }

    let mut blocked = vec![false; win_w * win_h];
    let step_m = dsm.height_step_m();
    for oy in 0..win_h {
        let my = win_y0 + oy;
        for ox in 0..win_w {
            let mx = win_x0 + ox;
            let agl = f64::from(dsm.raw_at_cell(mx, my)) * step_m;
            if agl >= DSM_OBSTACLE_MIN_AGL_M
                && grid.road_class_at_world(Vec2::new(mx as f64 + 0.5, my as f64 + 0.5))
                    != RoadClass::Bridge
            {
                blocked[oy * win_w + ox] = true;
            }
        }
    }

    let d_lat = edt_05m_window(&blocked, win_w, win_h);
    let lw = win_w * 2 + 1;
    let lh = win_h * 2 + 1;
    let req_w_dm = req_width_dm(profile);

    let diam_at = |lx: usize, ly: usize| -> u8 { vertex_diam_dm(d_lat[ly * lw + lx]) };

    let cell_lat_bounds = |cell_x: usize, cell_y: usize| -> (usize, usize, usize, usize) {
        let (hx0, hx1) = closed_cell_lattice_span(cell_x, cm, gs);
        let (hy0, hy1) = closed_cell_lattice_span(cell_y, cm, gs);
        let cx0 = hx0.saturating_sub(win_x0 * 2).min(lw - 1);
        let cx1 = hx1.saturating_sub(win_x0 * 2).min(lw - 1);
        let cy0 = hy0.saturating_sub(win_y0 * 2).min(lh - 1);
        let cy1 = hy1.saturating_sub(win_y0 * 2).min(lh - 1);
        (cx0, cx1.max(cx0), cy0, cy1.max(cy0))
    };

    let pick_nearest = |target: Vec2, cell_x: usize, cell_y: usize| -> Option<(usize, usize)> {
        let (cx0, cx1, cy0, cy1) = cell_lat_bounds(cell_x, cell_y);
        let mut best: Option<(bool, f64, u8, usize, usize)> = None;
        for ly in cy0..=cy1 {
            for lx in cx0..=cx1 {
                let dm = diam_at(lx, ly);
                let ok = dm >= req_w_dm;
                let wx = win_x0 as f64 + lx as f64 * 0.5;
                let wy = win_y0 as f64 + ly as f64 * 0.5;
                let d2 = (wx - target.x) * (wx - target.x) + (wy - target.y) * (wy - target.y);
                let replace = match best {
                    None => true,
                    Some((b_ok, b_d2, b_dm, b_ly, b_lx)) => {
                        if ok != b_ok {
                            ok
                        } else if ok {
                            match d2.total_cmp(&b_d2) {
                                Ordering::Less => true,
                                Ordering::Greater => false,
                                Ordering::Equal => (ly, lx) < (b_ly, b_lx),
                            }
                        } else {
                            dm > b_dm
                                || (dm == b_dm
                                    && match d2.total_cmp(&b_d2) {
                                        Ordering::Less => true,
                                        Ordering::Greater => false,
                                        Ordering::Equal => (ly, lx) < (b_ly, b_lx),
                                    })
                        }
                    }
                };
                if replace {
                    best = Some((ok, d2, dm, ly, lx));
                }
            }
        }
        best.map(|(_, _, _, ly, lx)| (lx, ly))
    };

    // Restrict local Dijkstra to the span bounding box in half-cell coordinates.
    let bx0 = ((inner_x0 - win_x0) * 2).min(lw - 1);
    let by0 = ((inner_y0 - win_y0) * 2).min(lh - 1);
    let bx1 = ((inner_x1 - win_x0) * 2).min(lw - 1);
    let by1 = ((inner_y1 - win_y0) * 2).min(lh - 1);
    let bw = bx1 - bx0 + 1;
    let bh = by1 - by0 + 1;
    let bn = bw * bh;

    let lattice_to_world = |lx: usize, ly: usize| {
        Vec2::new(
            win_x0 as f64 + lx as f64 * 0.5,
            win_y0 as f64 + ly as f64 * 0.5,
        )
    };

    let run_local = |starts: &[(usize, usize)],
                     is_goal: &dyn Fn(usize, usize) -> bool|
     -> Option<Vec<Vec2>> {
        let mut dist = vec![f32::INFINITY; bn];
        let mut prev = vec![u32::MAX; bn];
        let mut heap = BinaryHeap::new();
        for &(sx, sy) in starts {
            if sx < bx0 || sx > bx1 || sy < by0 || sy > by1 || diam_at(sx, sy) < req_w_dm {
                continue;
            }
            let s_local = (sy - by0) * bw + (sx - bx0);
            if dist[s_local] == f32::INFINITY {
                dist[s_local] = 0.0;
                heap.push(HeapEntry {
                    time_s: 0.0,
                    node: s_local as u32,
                });
            }
        }

        let mut hit_goal: Option<usize> = None;
        while let Some(HeapEntry { time_s: cur_d, node }) = heap.pop() {
            let idx = node as usize;
            if cur_d > dist[idx] {
                continue;
            }
            let cx = idx % bw;
            let cy = idx / bw;
            let lx = bx0 + cx;
            let ly = by0 + cy;
            if is_goal(lx, ly) {
                hit_goal = Some(idx);
                break;
            }
            let p_cur = lattice_to_world(lx, ly);
            for &(dx, dy) in &NEIGHBORS_8 {
                let nx = cx as isize + dx;
                let ny = cy as isize + dy;
                if nx < 0 || ny < 0 || nx as usize >= bw || ny as usize >= bh {
                    continue;
                }
                let nlx = bx0 + nx as usize;
                let nly = by0 + ny as usize;
                if diam_at(nlx, nly) < req_w_dm {
                    continue;
                }
                if dx != 0 && dy != 0 {
                    let c1 = (lx as isize + dx) as usize;
                    let c2 = (ly as isize + dy) as usize;
                    if diam_at(c1, ly) == 0 || diam_at(lx, c2) == 0 {
                        continue;
                    }
                    // Reject diagonal half-cell steps whose lateral rays clip a corner (e.g., Foot).
                    if !chord_dsm_clear(p_cur, lattice_to_world(nlx, nly), grid, profile, dsm) {
                        continue;
                    }
                }
                let step = if dx != 0 && dy != 0 {
                    0.5 * std::f64::consts::SQRT_2
                } else {
                    0.5
                } as f32;
                let cand = cur_d + step;
                let n_idx = ny as usize * bw + nx as usize;
                if cand < dist[n_idx] {
                    dist[n_idx] = cand;
                    prev[n_idx] = idx as u32;
                    heap.push(HeapEntry {
                        time_s: cand,
                        node: n_idx as u32,
                    });
                }
            }
        }

        let g_local = hit_goal?;
        let mut raw_pts = Vec::new();
        let mut cur = g_local;
        for _ in 0..=bn {
            let lx = bx0 + (cur % bw);
            let ly = by0 + (cur / bw);
            raw_pts.push(lattice_to_world(lx, ly));
            let p = prev[cur];
            if p == u32::MAX {
                break;
            }
            cur = p as usize;
        }
        raw_pts.reverse();
        Some(raw_pts)
    };

    let (vx0, vx1, vy0, vy1) = cell_lat_bounds(vx, vy);
    let in_v = |lx: usize, ly: usize| lx >= vx0 && lx <= vx1 && ly >= vy0 && ly <= vy1;

    let raw_pts = match pick_nearest(a, ux, uy).zip(pick_nearest(b, vx, vy)) {
        Some((s, g)) => {
            if let Some(pts) = run_local(&[s], &|lx, ly| (lx, ly) == g) {
                pts
            } else if let Some(pts) = run_local(&[s], &in_v) {
                // Keep connected start `s` inside `u` when `pick_nearest(b)` landed in a
                // disconnected pocket of `v`, rather than jumping to a seam vertex via multi-source.
                pts
            } else if allow_start_relocate {
                // Multi-pocket fallback: find ANY cleared path connecting cell `u` to cell `v`
                // when relocating `polyline[0]` (`i == 0`).
                let (ux0, ux1, uy0, uy1) = cell_lat_bounds(ux, uy);
                let mut u_starts = Vec::new();
                for ly in uy0..=uy1 {
                    for lx in ux0..=ux1 {
                        if diam_at(lx, ly) >= req_w_dm {
                            u_starts.push((lx, ly));
                        }
                    }
                }
                run_local(&u_starts, &in_v)?
            } else {
                return None;
            }
        }
        None => return None,
    };

    let start_differs = (raw_pts[0].x - a.x).hypot(raw_pts[0].y - a.y) > 1e-6;
    let start_clipped = start_differs && !chord_dsm_clear(a, raw_pts[0], grid, profile, dsm);
    // Replace a clipped start uniformly when the caller can safely relocate `polyline[0]`
    // (decoupled from whether the multi-source fallback was needed).
    let replace_start = start_clipped;

    if raw_pts.len() == 1 {
        return Some(BypassPath {
            start_clipped,
            replace_start,
            waypoints: raw_pts,
        });
    }

    // Greedily simplify the 0.5 m bypass chain while verifying EVERY emitted segment
    // passes `chord_dsm_clear` (never emitting an unchecked `a -> raw_pts[1]` or diagonal clip).
    let mut out = Vec::new();
    let mut anchor = if replace_start || start_clipped {
        out.push(raw_pts[0]);
        raw_pts[0]
    } else {
        a
    };
    let mut anchored_at_raw0 = replace_start || start_clipped;
    let mut idx = 0usize;

    while idx + 1 < raw_pts.len() {
        let mut best_j = None;
        for j in (idx + 1..raw_pts.len()).rev() {
            if chord_dsm_clear(anchor, raw_pts[j], grid, profile, dsm) {
                best_j = Some(j);
                break;
            }
        }
        let next_j = match best_j {
            Some(j) => j,
            None if idx == 0 && start_differs && !anchored_at_raw0 => {
                // `a -> raw_pts[0]` was clear, so anchor at `raw_pts[0]` before continuing.
                out.push(raw_pts[0]);
                anchor = raw_pts[0];
                anchored_at_raw0 = true;
                continue;
            }
            None => return None,
        };
        let pt = raw_pts[next_j];
        if (pt.x - anchor.x).hypot(pt.y - anchor.y) > 1e-6 {
            out.push(pt);
            anchor = pt;
        }
        idx = next_j;
    }
    Some(BypassPath {
        start_clipped,
        replace_start,
        waypoints: out,
    })
}

fn validate_chord(
    a: Vec2,
    b: Vec2,
    orig_subpath_t: f64,
    grid: &NavGrid,
    profile: &MoverProfile,
    forbidden: &[bool],
    dsm: Option<&DsmGrid>,
) -> Option<f64> {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len = dx.hypot(dy);
    if !len.is_finite() || len <= 0.0 {
        return None;
    }

    if let Some(d) = dsm {
        if !chord_dsm_clear(a, b, grid, profile, d) || !point_dsm_clear(b, grid, profile, d) {
            return None;
        }
    }

    let dim = grid.dim;
    let max_step = (0.5 * grid.cell_m).min(1.0);
    let steps = (len / max_step).ceil().max(1.0) as usize;
    let ds = len / steps as f64;

    let (sx, sy) = grid.world_to_cell(a)?;
    let mut prev_idx = sy * dim + sx;
    if forbidden[prev_idx] || grid.water[prev_idx] {
        return None;
    }
    let mut prev_z = grid.sample_elev_bilinear(a);
    let mut chord_t = 0.0_f64;

    for step_i in 1..=steps {
        let t = step_i as f64 / steps as f64;
        let p = Vec2::new(a.x + dx * t, a.y + dy * t);
        let (cx, cy) = grid.world_to_cell(p)?;
        let cur_idx = cy * dim + cx;
        if forbidden[cur_idx] || grid.water[cur_idx] {
            return None;
        }
        let cur_z = grid.sample_elev_bilinear(p);
        let on_bridge = grid.road[prev_idx] == RoadClass::Bridge as u8
            || grid.road[cur_idx] == RoadClass::Bridge as u8;
        let slope = if on_bridge {
            0.0
        } else {
            (cur_z - prev_z) / ds
        };
        let gf = profile.grade_factor(slope);
        if !gf.is_finite() || gf <= 0.0 {
            return None;
        }
        let v_prev = base_speed_mps(profile, grid.road[prev_idx]) * gf;
        let v_cur = base_speed_mps(profile, grid.road[cur_idx]) * gf;
        if !v_prev.is_finite() || !v_cur.is_finite() || v_prev <= 0.0 || v_cur <= 0.0 {
            return None;
        }
        chord_t += 0.5 * ds * (1.0 / v_prev + 1.0 / v_cur);
        prev_idx = cur_idx;
        prev_z = cur_z;
    }

    if chord_t.is_finite() && chord_t <= STRING_PULL_TIME_TOL * orig_subpath_t {
        Some(chord_t)
    } else {
        None
    }
}

fn validate_chord_sea(
    a: Vec2,
    b: Vec2,
    orig_subpath_t: f64,
    grid: &NavGrid,
    profile: &MoverProfile,
    forbidden: &[bool],
) -> Option<f64> {
    if !sea_params_valid(profile) {
        return None;
    }
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len = dx.hypot(dy);
    if !len.is_finite() || len <= 0.0 {
        return None;
    }
    let dim = grid.dim;
    let max_step = (0.5 * grid.cell_m).min(1.0);
    let steps = (len / max_step).ceil().max(1.0) as usize;
    for step_i in 0..=steps {
        let t = step_i as f64 / steps as f64;
        let p = Vec2::new(a.x + dx * t, a.y + dy * t);
        let (cx, cy) = grid.world_to_cell(p)?;
        let idx = cy * dim + cx;
        if forbidden[idx]
            || !grid.is_navigable_water(idx, profile.min_depth_m, profile.min_bridge_clearance_m)
        {
            return None;
        }
    }
    let chord_t = len / profile.water_mps;
    if chord_t.is_finite() && chord_t <= STRING_PULL_TIME_TOL * orig_subpath_t {
        Some(chord_t)
    } else {
        None
    }
}

fn validate_chord_amphib(
    a: Vec2,
    b: Vec2,
    orig_subpath_t: f64,
    grid: &NavGrid,
    profile: &MoverProfile,
    forbidden: &[bool],
    dsm: Option<&DsmGrid>,
) -> Option<f64> {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let len = dx.hypot(dy);
    if !len.is_finite() || len <= 0.0 {
        return None;
    }

    let dim = grid.dim;
    let max_step = (0.5 * grid.cell_m).min(1.0);
    let steps = (len / max_step).ceil().max(1.0) as usize;
    let ds = len / steps as f64;
    let water_ok = sea_params_valid(profile);

    let (sx, sy) = grid.world_to_cell(a)?;
    let mut prev_idx = sy * dim + sx;
    if forbidden[prev_idx] {
        return None;
    }
    let mut in_water = if water_ok && grid.is_amphib_water(prev_idx, profile) {
        true
    } else if grid.is_amphib_ground(prev_idx) {
        false
    } else {
        return None;
    };
    let mut any_non_bridge_ground = !in_water && grid.road[prev_idx] != RoadClass::Bridge as u8;
    let mut prev_z = grid.sample_elev_bilinear(a);
    let mut chord_t = 0.0_f64;

    for step_i in 1..=steps {
        let t = step_i as f64 / steps as f64;
        let p = Vec2::new(a.x + dx * t, a.y + dy * t);
        let (cx, cy) = grid.world_to_cell(p)?;
        let cur_idx = cy * dim + cx;
        if forbidden[cur_idx] {
            return None;
        }
        let cur_z = grid.sample_elev_bilinear(p);

        let cur_is_bridge = grid.road[cur_idx] == RoadClass::Bridge as u8;
        let cur_is_water = water_ok && grid.is_amphib_water(cur_idx, profile);
        let cur_is_ground = grid.is_amphib_ground(cur_idx);

        let (next_in_water, v_prev, v_cur) = if cur_is_water {
            if !in_water {
                if grid.road[prev_idx] == RoadClass::Bridge as u8 {
                    return None;
                }
                let slope = (cur_z - prev_z) / ds;
                let gf = profile.grade_factor(slope);
                if !gf.is_finite() || gf <= 0.0 {
                    return None;
                }
                (true, base_speed_mps(profile, grid.road[prev_idx]) * gf, profile.water_mps)
            } else {
                (true, profile.water_mps, profile.water_mps)
            }
        } else if cur_is_bridge {
            if in_water {
                if !water_ok
                    || !grid.is_navigable_water(
                        cur_idx,
                        profile.min_depth_m,
                        profile.min_bridge_clearance_m,
                    )
                {
                    return None;
                }
                (true, profile.water_mps, profile.water_mps)
            } else {
                (
                    false,
                    base_speed_mps(profile, grid.road[prev_idx]),
                    base_speed_mps(profile, grid.road[cur_idx]),
                )
            }
        } else if cur_is_ground {
            any_non_bridge_ground = true;
            if in_water && grid.road[prev_idx] == RoadClass::Bridge as u8 {
                return None;
            }
            let slope = (cur_z - prev_z) / ds;
            let gf = profile.grade_factor(slope);
            if !gf.is_finite() || gf <= 0.0 {
                return None;
            }
            let vp = if in_water {
                profile.water_mps
            } else {
                base_speed_mps(profile, grid.road[prev_idx]) * gf
            };
            let vc = base_speed_mps(profile, grid.road[cur_idx]) * gf;
            (false, vp, vc)
        } else {
            return None;
        };

        if !v_prev.is_finite() || !v_cur.is_finite() || v_prev <= 0.0 || v_cur <= 0.0 {
            return None;
        }
        chord_t += 0.5 * ds * (1.0 / v_prev + 1.0 / v_cur);
        in_water = next_in_water;
        prev_idx = cur_idx;
        prev_z = cur_z;
    }

    if !chord_t.is_finite() || chord_t > STRING_PULL_TIME_TOL * orig_subpath_t {
        return None;
    }
    if any_non_bridge_ground {
        if let Some(d) = dsm {
            if !chord_dsm_clear(a, b, grid, profile, d) || !point_dsm_clear(b, grid, profile, d) {
                return None;
            }
        }
    }
    Some(chord_t)
}

/// Shoreline landing seeds produced by [`extract_shoreline_dismount_sources`] for
/// two-stage `Boat -> Foot` routing.
#[derive(Debug, Clone, Default)]
pub struct ShorelineSeeds {
    pub sources: Vec<Source>,
    pub boat_water_cells: Vec<usize>,
    pub wade_chains: Vec<Vec<usize>>,
}

/// Extract minimum-arrival-time dry-land beachhead dismount [`Source`]s from a completed
/// `DomainMode::Sea` [`CostField`], wading across up to `32.0 m` of shallow shelf water.
pub fn extract_shoreline_dismount_sources(
    grid: &NavGrid,
    boat_field: &CostField,
    foot_profile: &MoverProfile,
    boat_profile: &MoverProfile,
    forbidden: &[bool],
) -> ShorelineSeeds {
    let dim = grid.dim;
    let n = dim * dim;
    if boat_field.dim != dim
        || boat_field.time_s.len() != n
        || forbidden.len() != n
        || !boat_field.max_horizon_s.is_finite()
        || boat_field.max_horizon_s <= 0.0
        || !sea_params_valid(boat_profile)
        || !boat_profile.disembark_s.is_finite()
        || boat_profile.disembark_s < 0.0
        || !foot_profile.offroad_mps.is_finite()
        || foot_profile.offroad_mps <= 0.0
        || !foot_profile.max_grade_deg.is_finite()
        || foot_profile.max_grade_deg <= 0.0
        || foot_profile.max_grade_deg >= 90.0
        || !foot_profile.min_width_m.is_finite()
        || foot_profile.min_width_m <= 0.0
    {
        return ShorelineSeeds::default();
    }

    let foot_req_w_dm = req_width_dm(foot_profile);
    let mut best_time = vec![f64::INFINITY; n];
    let mut best_boat_cell = vec![usize::MAX; n];
    let mut wade_dist_m = vec![0.0_f64; n];
    let mut wade_parent = vec![usize::MAX; n];
    let mut heap = BinaryHeap::new();

    for w in 0..n {
        let bt_f32 = boat_field.time_s[w];
        if !bt_f32.is_finite() {
            continue;
        }
        let bt = f64::from(bt_f32);
        if bt > boat_field.max_horizon_s
            || forbidden[w]
            || grid.road[w] == RoadClass::Bridge as u8
            || !grid.is_navigable_water(
                w,
                boat_profile.min_depth_m,
                boat_profile.min_bridge_clearance_m,
            )
        {
            continue;
        }
        best_time[w] = bt;
        best_boat_cell[w] = w;
        heap.push(HeapEntry {
            time_s: bt_f32,
            node: w as u32,
        });
    }

    if heap.is_empty() {
        return ShorelineSeeds::default();
    }

    let mut beach_time = vec![f64::INFINITY; n];
    let mut beach_boat_cell = vec![usize::MAX; n];
    let mut beach_last_wade = vec![usize::MAX; n];

    let is_wadeable = |cell: usize| -> bool {
        !forbidden[cell]
            && grid.road[cell] != RoadClass::Bridge as u8
            && (grid.is_shallow_water(cell, boat_profile.min_depth_m)
                || (grid.water[cell]
                    && grid.water_depth_m[cell] <= 0.0
                    && !(grid.has_dsm && grid.dsm_max_agl_dm[cell] >= DSM_OBSTACLE_MIN_AGL_DM)))
    };

    while let Some(HeapEntry {
        time_s: u_f32,
        node: u_u32,
    }) = heap.pop()
    {
        let u = u_u32 as usize;
        let u_t = best_time[u];
        if u_f32.total_cmp(&(u_t as f32)) != Ordering::Equal {
            continue;
        }

        let ux = (u % dim) as isize;
        let uy = (u / dim) as isize;
        for &(dx, dy) in &NEIGHBORS_8 {
            let nx_i = ux + dx;
            let ny_i = uy + dy;
            if nx_i < 0 || ny_i < 0 || nx_i as usize >= dim || ny_i as usize >= dim {
                continue;
            }
            let v = ny_i as usize * dim + nx_i as usize;
            if forbidden[v] || grid.road[v] == RoadClass::Bridge as u8 {
                continue;
            }
            let step_m = if dx != 0 && dy != 0 {
                grid.cell_m * std::f64::consts::SQRT_2
            } else {
                grid.cell_m
            };
            let new_wade = wade_dist_m[u] + step_m;
            if new_wade > SHORELINE_WADE_MAX_M {
                continue;
            }

            if is_wadeable(v) {
                if dx != 0 && dy != 0 {
                    let c1 = uy as usize * dim + nx_i as usize;
                    let c2 = ny_i as usize * dim + ux as usize;
                    let ok1 = is_wadeable(c1)
                        || (!forbidden[c1]
                            && grid.road[c1] != RoadClass::Bridge as u8
                            && grid.is_navigable_water(
                                c1,
                                boat_profile.min_depth_m,
                                boat_profile.min_bridge_clearance_m,
                            ));
                    let ok2 = is_wadeable(c2)
                        || (!forbidden[c2]
                            && grid.road[c2] != RoadClass::Bridge as u8
                            && grid.is_navigable_water(
                                c2,
                                boat_profile.min_depth_m,
                                boat_profile.min_bridge_clearance_m,
                            ));
                    if !ok1 && !ok2 {
                        continue;
                    }
                }
                let cand_t = u_t + step_m / foot_profile.offroad_mps;
                if cand_t <= boat_field.max_horizon_s && cand_t < best_time[v] {
                    best_time[v] = cand_t;
                    best_boat_cell[v] = best_boat_cell[u];
                    wade_dist_m[v] = new_wade;
                    wade_parent[v] = u;
                    heap.push(HeapEntry {
                        time_s: cand_t as f32,
                        node: v as u32,
                    });
                }
            } else if grid.water_depth_m[v] <= 0.0 && !grid.water[v] {
                if grid.edge_w_dm(u, v) < foot_req_w_dm {
                    continue;
                }
                let slope = (f64::from(grid.elev[v]) - f64::from(grid.elev[u])) / step_m;
                let gf = foot_profile.grade_factor(slope);
                if !gf.is_finite() || gf <= 0.0 {
                    continue;
                }
                if !has_any_incident_edge_with_mode(
                    grid,
                    foot_profile,
                    forbidden,
                    foot_req_w_dm,
                    v,
                    false,
                    DomainMode::Ground,
                ) {
                    continue;
                }
                let cand_t = u_t + step_m / foot_profile.offroad_mps + boat_profile.disembark_s;
                if cand_t < boat_field.max_horizon_s && cand_t < beach_time[v] {
                    beach_time[v] = cand_t;
                    beach_boat_cell[v] = best_boat_cell[u];
                    beach_last_wade[v] = u;
                }
            }
        }
    }

    let mut out = ShorelineSeeds::default();
    for v in 0..n {
        let bt = beach_time[v];
        if !bt.is_finite() {
            continue;
        }
        let boat_cell = beach_boat_cell[v];
        if boat_cell >= n {
            continue;
        }
        let mut chain = Vec::new();
        let mut cur = beach_last_wade[v];
        let mut steps = 0usize;
        while cur < n && cur != boat_cell && steps <= n {
            chain.push(cur);
            cur = wade_parent[cur];
            steps += 1;
        }
        chain.reverse();

        out.sources.push(Source {
            at: grid.cell_center(v),
            radius_m: 0.0,
            start_s: bt,
            weight: 1.0,
        });
        out.boat_water_cells.push(boat_cell);
        out.wade_chains.push(chain);
    }
    out
}

fn polyline_distance_m(pts: &[Vec2]) -> f64 {
    pts.windows(2)
        .map(|seg| (seg[1].x - seg[0].x).hypot(seg[1].y - seg[0].y))
        .sum()
}

/// Reconstruct a two-stage `Boat -> Foot` route from Stage-1 [`CostField`] (`Sea`),
/// Stage-2 [`CostField`] (`Ground` `Foot`), and [`ShorelineSeeds`].
#[allow(clippy::too_many_arguments)]
pub fn route_boat_to_land(
    grid: &NavGrid,
    boat_field: &CostField,
    foot_field: &CostField,
    shoreline: &ShorelineSeeds,
    boat_profile: &MoverProfile,
    foot_profile: &MoverProfile,
    dsm: Option<&DsmGrid>,
    forbidden: &[bool],
    target: Vec2,
) -> Result<Route, RouteFailure> {
    let n = grid.dim * grid.dim;
    if boat_field.dim != grid.dim || foot_field.dim != grid.dim || forbidden.len() != n {
        return Err(RouteFailure::NoPath);
    }

    let foot_route = foot_field.route_to_with_mode(
        target,
        grid,
        foot_profile,
        forbidden,
        dsm,
        DomainMode::Ground,
    )?;

    let Some(src_idx) = foot_route.source_index else {
        return Err(RouteFailure::NoPath);
    };
    if src_idx >= shoreline.sources.len()
        || src_idx >= shoreline.boat_water_cells.len()
        || src_idx >= shoreline.wade_chains.len()
    {
        return Err(RouteFailure::NoPath);
    }
    let boat_water_cell = shoreline.boat_water_cells[src_idx];
    let wade_chain = &shoreline.wade_chains[src_idx];
    if boat_water_cell >= n || wade_chain.iter().any(|&c| c >= n) {
        return Err(RouteFailure::NoPath);
    }

    let boat_target = grid.cell_center(boat_water_cell);
    let boat_route = boat_field.route_to_with_mode(
        boat_target,
        grid,
        boat_profile,
        forbidden,
        dsm,
        DomainMode::Sea,
    )?;

    let beach_xy = foot_route
        .polyline
        .first()
        .copied()
        .unwrap_or(shoreline.sources[src_idx].at);

    let mut sea_points = boat_route.polyline;
    for &wc in wade_chain {
        let p = grid.cell_center(wc);
        if sea_points
            .last()
            .is_none_or(|last| (p.x - last.x).hypot(p.y - last.y) > 1e-9)
        {
            sea_points.push(p);
        }
    }
    if sea_points
        .last()
        .is_none_or(|last| (beach_xy.x - last.x).hypot(beach_xy.y - last.y) > 1e-9)
    {
        sea_points.push(beach_xy);
    }

    let sea_dist_m = polyline_distance_m(&sea_points);
    let sea_duration_s = shoreline.sources[src_idx].start_s;
    let foot_duration_s = (foot_route.eta_s - sea_duration_s).max(0.0);

    let sea_leg = RouteLeg {
        kind: RouteLegKind::Sea,
        points: sea_points.clone(),
        duration_s: sea_duration_s,
        distance_m: sea_dist_m,
    };
    let foot_leg = RouteLeg {
        kind: RouteLegKind::Ground,
        points: foot_route.polyline.clone(),
        duration_s: foot_duration_s,
        distance_m: foot_route.distance_m,
    };

    let mut polyline = sea_points;
    for &p in &foot_route.polyline {
        if polyline
            .last()
            .is_none_or(|last| (p.x - last.x).hypot(p.y - last.y) > 1e-9)
        {
            polyline.push(p);
        }
    }

    Ok(Route {
        polyline,
        distance_m: sea_dist_m + foot_route.distance_m,
        eta_s: foot_route.eta_s,
        startup_s: boat_route.startup_s,
        disembark_s: boat_profile.disembark_s.max(0.0),
        source_index: Some(src_idx),
        legs: vec![sea_leg, foot_leg],
        transition: Some(beach_xy),
        amphibious: false,
        airframe_label: None,
    })
}

/// Compact winning solver slot stored per cell in [`MergedField::winner_slot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WinnerSlot {
    Ground(MoverKind),
    Sea,
    Air,
    Amphib(MoverKind),
    BoatFoot,
    None,
}

impl WinnerSlot {
    pub const fn to_u8(self) -> u8 {
        match self {
            Self::Ground(kind) => {
                let idx = kind.index();
                if idx < 7 {
                    idx as u8
                } else if idx == 7 {
                    7
                } else if idx == 8 {
                    8
                } else {
                    u8::MAX
                }
            }
            Self::Sea => 7,
            Self::Air => 8,
            Self::Amphib(kind) => {
                let idx = kind.index();
                if idx < 7 {
                    9 + idx as u8
                } else {
                    u8::MAX
                }
            }
            Self::BoatFoot => 16,
            Self::None => u8::MAX,
        }
    }

    pub const fn from_u8(byte: u8) -> Self {
        match byte {
            0..=6 => Self::Ground(MoverKind::GROUND[byte as usize]),
            7 => Self::Sea,
            8 => Self::Air,
            9..=15 => Self::Amphib(MoverKind::GROUND[(byte - 9) as usize]),
            16 => Self::BoatFoot,
            _ => Self::None,
        }
    }
}

/// Multi-class minimum arrival-time overlay.
///
/// Intentionally exposes no `route_to`; callers must trace routes on the winning
/// class/slot's unmerged [`CostField`] or [`AirField`].
#[derive(Debug, Clone)]
pub struct MergedField {
    pub dim: usize,
    pub cell_m: f64,
    pub time_s: Vec<f32>,
    pub winner_class: Vec<u8>,
    pub winner_slot: Vec<u8>,
}

impl MergedField {
    pub fn empty(dim: usize, cell_m: f64) -> Self {
        let n = dim * dim;
        Self {
            dim,
            cell_m,
            time_s: vec![f32::INFINITY; n],
            winner_class: vec![u8::MAX; n],
            winner_slot: vec![u8::MAX; n],
        }
    }

    /// Merge a single-class field, keeping the existing winner on exact ties.
    pub fn merge_class(&mut self, field: &CostField, class: MoverKind) {
        let slot = match class {
            MoverKind::Boat => WinnerSlot::Sea,
            MoverKind::Heli => WinnerSlot::Air,
            _ => match field.mode {
                DomainMode::Amphibious => WinnerSlot::Amphib(class),
                DomainMode::Sea => WinnerSlot::Sea,
                DomainMode::Ground => WinnerSlot::Ground(class),
            },
        };
        if field.dim != self.dim || field.time_s.len() != self.time_s.len() {
            return;
        }
        let class_byte = class.index() as u8;
        let slot_byte = slot.to_u8();
        for (i, &t) in field.time_s.iter().enumerate() {
            if t.is_finite() && t < self.time_s[i] {
                self.time_s[i] = t;
                self.winner_class[i] = class_byte;
                self.winner_slot[i] = slot_byte;
            }
        }
    }

    /// Merge a field under an explicit [`WinnerSlot`], keeping the existing winner on ties.
    pub fn merge_slot(&mut self, field: &CostField, slot: WinnerSlot) {
        if field.dim != self.dim || field.time_s.len() != self.time_s.len() {
            return;
        }
        let class_byte = match slot {
            WinnerSlot::Ground(kind) | WinnerSlot::Amphib(kind) => kind.index() as u8,
            WinnerSlot::Sea | WinnerSlot::BoatFoot => MoverKind::Boat.index() as u8,
            WinnerSlot::Air => MoverKind::Heli.index() as u8,
            WinnerSlot::None => return,
        };
        let slot_byte = slot.to_u8();
        for (i, &t) in field.time_s.iter().enumerate() {
            if t.is_finite() && t < self.time_s[i] {
                self.time_s[i] = t;
                self.winner_class[i] = class_byte;
                self.winner_slot[i] = slot_byte;
            }
        }
    }

    /// Merge an [`AirField`] strictly on `air.lz_clear` cells so unlandable cells
    /// never shadow Ground/Sea winners.
    pub fn merge_air(&mut self, air: &AirField) {
        let n = self.time_s.len();
        if air.dim != self.dim || air.time_s.len() != n || air.lz_clear.len() != n {
            return;
        }
        let class_byte = MoverKind::Heli.index() as u8;
        let slot_byte = WinnerSlot::Air.to_u8();
        for i in 0..n {
            if air.lz_clear[i] && air.time_s[i].is_finite() && air.time_s[i] < self.time_s[i] {
                self.time_s[i] = air.time_s[i];
                self.winner_class[i] = class_byte;
                self.winner_slot[i] = slot_byte;
            }
        }
    }

    pub fn time_at(&self, p: Vec2) -> Option<f64> {
        let map_size = self.dim as f64 * self.cell_m;
        let (ix, iy) = world_to_cell_raw(p, self.dim, self.cell_m, map_size)?;
        let t = self.time_s.get(iy * self.dim + ix).copied()?;
        t.is_finite().then_some(f64::from(t))
    }

    pub fn winner_at(&self, p: Vec2) -> Option<MoverKind> {
        let map_size = self.dim as f64 * self.cell_m;
        let (ix, iy) = world_to_cell_raw(p, self.dim, self.cell_m, map_size)?;
        let idx = iy * self.dim + ix;
        if !self.time_s.get(idx)?.is_finite() {
            return None;
        }
        MoverKind::from_index(self.winner_class[idx])
    }

    pub fn winner_slot_at(&self, p: Vec2) -> WinnerSlot {
        let map_size = self.dim as f64 * self.cell_m;
        let Some((ix, iy)) = world_to_cell_raw(p, self.dim, self.cell_m, map_size) else {
            return WinnerSlot::None;
        };
        self.winner_slot_cell(iy * self.dim + ix)
    }

    pub fn winner_slot_cell(&self, idx: usize) -> WinnerSlot {
        let Some(t) = self.time_s.get(idx) else {
            return WinnerSlot::None;
        };
        if !t.is_finite() {
            return WinnerSlot::None;
        }
        WinnerSlot::from_u8(self.winner_slot[idx])
    }
}

/// Air routing seed pairing a [`Source`] (already shifted to rotor-ready departure time)
/// with its resolved airframe [`AirFlightProfile`].
#[derive(Debug, Clone, PartialEq)]
pub struct AirSource {
    pub source: Source,
    pub profile: AirFlightProfile,
}

/// Exact 1D horizontal flight time (s) for a rest-to-rest cruise profile with
/// finite acceleration, cruise cap, and deceleration.
///
/// When `accel_mps2` or `decel_mps2` is non-finite (legacy constant-speed mode),
/// returns `dist_m / cruise_mps` cleanly without `INFINITY / INFINITY = NaN`.
pub fn flight_time_1d(dist_m: f64, cruise_mps: f64, accel_mps2: f64, decel_mps2: f64) -> f64 {
    if dist_m <= 0.0 {
        return 0.0;
    }
    if !dist_m.is_finite() || !cruise_mps.is_finite() || cruise_mps <= 0.0 {
        return f64::INFINITY;
    }
    if !accel_mps2.is_finite() || !decel_mps2.is_finite() {
        return dist_m / cruise_mps;
    }
    if accel_mps2 <= 0.0 || decel_mps2 <= 0.0 {
        return f64::INFINITY;
    }
    let v = cruise_mps;
    let d_accel = 0.5 * v * v / accel_mps2;
    let d_decel = 0.5 * v * v / decel_mps2;
    if dist_m < d_accel + d_decel {
        let v_peak = (2.0 * dist_m * accel_mps2 * decel_mps2 / (accel_mps2 + decel_mps2)).sqrt();
        v_peak / accel_mps2 + v_peak / decel_mps2
    } else {
        v / accel_mps2 + (dist_m - d_accel - d_decel) / v + v / decel_mps2
    }
}

fn climb_s(start_elev_m: f64, target_elev_m: f64, climb_mps: f64) -> f64 {
    if !climb_mps.is_finite() {
        return 0.0;
    }
    if climb_mps <= 0.0 || !start_elev_m.is_finite() || !target_elev_m.is_finite() {
        return f64::INFINITY;
    }
    (target_elev_m - start_elev_m).max(0.0) / climb_mps
}

/// Air transit time (s) excluding departure delay and disembarkation overhead:
/// `flight_time_1d(...) + max(0, target_elev_m - start_elev_m) / climb_mps`.
pub fn air_flight_time_s(
    dist_m: f64,
    start_elev_m: f64,
    target_elev_m: f64,
    profile: &AirFlightProfile,
) -> f64 {
    flight_time_1d(
        dist_m,
        profile.cruise_mps,
        profile.accel_mps2,
        profile.decel_mps2,
    ) + climb_s(start_elev_m, target_elev_m, profile.climb_mps)
}

/// Completed analytic + DOD-detour 1-stage air arrival field (`MoverKind::Heli`).
#[derive(Debug, Clone)]
pub struct AirField {
    pub dim: usize,
    pub cell_m: f64,
    pub map_size: f64,
    pub max_horizon_s: f64,
    pub time_s: Vec<f32>,
    pub lz_clear: Vec<bool>,
    pub source_index: Vec<u16>,
    pub sources: Vec<Source>,
    pub blocked_shadow: Vec<bool>,
    pub parent: Vec<u32>,
    pub all_starts_blocked: bool,
    pub source_labels: Vec<Option<String>>,
    pub source_disembark_s: Vec<f64>,
    pub shadow_parents: Vec<BTreeMap<u32, u32>>,
}

impl AirField {
    /// Reconstruct a 1-stage heli LZ route to `target` (`RouteLegKind::Air`).
    pub fn route_to(&self, target: Vec2) -> Result<Route, RouteFailure> {
        let n = self.dim * self.dim;
        if self.dim == 0
            || self.time_s.len() != n
            || self.lz_clear.len() != n
            || self.source_index.len() != n
            || self.parent.len() != n
        {
            return Err(RouteFailure::NoPath);
        }
        let Some((gx, gy)) = world_to_cell_raw(target, self.dim, self.cell_m, self.map_size)
        else {
            return Err(RouteFailure::OutOfBounds);
        };
        if self.all_starts_blocked {
            return Err(RouteFailure::StartBlocked);
        }
        if self.sources.is_empty() {
            return Err(RouteFailure::NoPath);
        }
        let idx = gy * self.dim + gx;
        if !self.lz_clear[idx] {
            return Err(RouteFailure::GoalBlocked);
        }
        let eta = self.time_s[idx];
        if !eta.is_finite() || f64::from(eta) > self.max_horizon_s {
            return Err(RouteFailure::NoPath);
        }
        let src_idx = usize::from(self.source_index[idx]);
        let Some(src) = self.sources.get(src_idx) else {
            return Err(RouteFailure::NoPath);
        };

        let cell_center = |c: usize| -> Vec2 {
            Vec2::new(
                ((c % self.dim) as f64 + 0.5) * self.cell_m,
                ((c / self.dim) as f64 + 0.5) * self.cell_m,
            )
        };
        let get_parent = |c: usize| -> u32 {
            if !self.shadow_parents.is_empty() {
                self.shadow_parents
                    .get(src_idx)
                    .and_then(|m| m.get(&(c as u32)))
                    .copied()
                    .unwrap_or(u32::MAX)
            } else {
                self.parent[c]
            }
        };

        let polyline = if get_parent(idx) == u32::MAX {
            vec![src.at, cell_center(idx)]
        } else {
            let mut chain = Vec::new();
            let mut cur = idx;
            let mut closed = false;
            for _ in 0..=n {
                chain.push(cur);
                let p = get_parent(cur);
                if p == u32::MAX {
                    closed = true;
                    break;
                }
                let next = p as usize;
                if next >= n {
                    return Err(RouteFailure::NoPath);
                }
                cur = next;
            }
            if !closed {
                return Err(RouteFailure::NoPath);
            }
            chain.reverse();
            let mut pts = Vec::with_capacity(chain.len() + 1);
            pts.push(src.at);
            for c in chain {
                let p = cell_center(c);
                if pts
                    .last()
                    .is_none_or(|last| (p.x - last.x).hypot(p.y - last.y) > 1e-9)
                {
                    pts.push(p);
                }
            }
            pts
        };

        let distance_m = polyline_distance_m(&polyline);
        let eta_s = f64::from(eta);
        let leg = RouteLeg {
            kind: RouteLegKind::Air,
            points: polyline.clone(),
            duration_s: eta_s,
            distance_m,
        };
        let airframe_label = self
            .source_labels
            .get(src_idx)
            .and_then(|opt| opt.clone());
        let startup_s = src.start_s.max(0.0);
        let disembark_s = self
            .source_disembark_s
            .get(src_idx)
            .copied()
            .unwrap_or(0.0)
            .max(0.0);
        Ok(Route {
            polyline,
            distance_m,
            eta_s,
            startup_s,
            disembark_s,
            source_index: Some(src_idx),
            legs: vec![leg],
            transition: None,
            amphibious: false,
            airframe_label,
        })
    }
}

/// Check if line-of-sight from `from` to `to` stays clear of `forbidden` cells on a
/// `dim x dim` grid using slab-clipped Amanatides-Woo DDA.
///
/// Adapted from `DsmGrid::visit_segment_cells` (`crates/pr-core/src/dsm.rs`).
fn los_clear_grid(
    from: Vec2,
    to: Vec2,
    dim: usize,
    cell_m: f64,
    map_size: f64,
    forbidden: &[bool],
) -> bool {
    let dx = to.x - from.x;
    let dy = to.y - from.y;
    let dist = dx.hypot(dy);
    if !dist.is_finite() || dist <= 0.0 {
        return true;
    }

    let mut t_enter = 0.0_f64;
    let mut t_exit = 1.0_f64;
    for (o, d) in [(from.x, dx), (from.y, dy)] {
        if d == 0.0 {
            if o < 0.0 || o > map_size {
                return true;
            }
        } else {
            let t0 = -o / d;
            let t1 = (map_size - o) / d;
            let (t_lo, t_hi) = if t0 <= t1 { (t0, t1) } else { (t1, t0) };
            t_enter = t_enter.max(t_lo);
            t_exit = t_exit.min(t_hi);
            if t_enter > t_exit {
                return true;
            }
        }
    }

    let s_start = t_enter * dist;
    let s_end = t_exit * dist;
    if s_end <= s_start {
        return true;
    }

    let dim_i = dim as isize;
    let start_x = (from.x + dx * t_enter).clamp(0.0, map_size);
    let start_y = (from.y + dy * t_enter).clamp(0.0, map_size);
    let init_idx = |grid_pos: f64, delta: f64| -> isize {
        let floored = grid_pos.floor();
        let idx = if delta < 0.0 && grid_pos == floored && floored > 0.0 {
            (floored as isize) - 1
        } else {
            floored as isize
        };
        idx.clamp(0, dim_i - 1)
    };
    let mut ix = init_idx(start_x / cell_m, dx);
    let mut iy = init_idx(start_y / cell_m, dy);

    let dir_x = dx / dist;
    let dir_y = dy / dist;
    let dda_axis = |start: f64, dir: f64, idx: isize| -> (isize, f64, f64) {
        if dir > 0.0 {
            let next_boundary = (idx + 1) as f64 * cell_m;
            (1, s_start + ((next_boundary - start) / dir).max(0.0), cell_m / dir)
        } else if dir < 0.0 {
            let next_boundary = idx as f64 * cell_m;
            (-1, s_start + ((next_boundary - start) / dir).max(0.0), -cell_m / dir)
        } else {
            (0, f64::INFINITY, f64::INFINITY)
        }
    };
    let (step_x, mut t_max_x, t_delta_x) = dda_axis(start_x, dir_x, ix);
    let (step_y, mut t_max_y, t_delta_y) = dda_axis(start_y, dir_y, iy);

    let max_steps = 2 * dim + 4;
    for _ in 0..max_steps {
        if ix < 0 || iy < 0 || ix >= dim_i || iy >= dim_i {
            break;
        }
        if forbidden[iy as usize * dim + ix as usize] {
            return false;
        }
        let next_s = t_max_x.min(t_max_y);
        if next_s >= s_end {
            break;
        }
        if t_max_x < t_max_y {
            ix += step_x;
            t_max_x += t_delta_x;
        } else if t_max_y < t_max_x {
            iy += step_y;
            t_max_y += t_delta_y;
        } else {
            ix += step_x;
            t_max_x += t_delta_x;
            iy += step_y;
            t_max_y += t_delta_y;
        }
    }
    true
}

#[inline]
fn segment_intersects_aabb(a: Vec2, b: Vec2, min_x: f64, min_y: f64, max_x: f64, max_y: f64) -> bool {
    let dx = b.x - a.x;
    let dy = b.y - a.y;
    let mut t0 = 0.0_f64;
    let mut t1 = 1.0_f64;
    for (o, d, lo, hi) in [(a.x, dx, min_x, max_x), (a.y, dy, min_y, max_y)] {
        if d == 0.0 {
            if o < lo || o > hi {
                return false;
            }
        } else {
            let inv = 1.0 / d;
            let mut a0 = (lo - o) * inv;
            let mut a1 = (hi - o) * inv;
            if a0 > a1 {
                core::mem::swap(&mut a0, &mut a1);
            }
            t0 = t0.max(a0);
            t1 = t1.min(a1);
            if t0 > t1 {
                return false;
            }
        }
    }
    true
}

/// Solve analytic Euclidean air arrival + bounded `forbidden`/enemy-DOD shadow detour.
///
/// `Source::start_s` is used directly as departure time (already including
/// `boarding_delay_s` when derived via `DodLayer::opening_sources`), while
/// `profile.disembark_s` is added to every cell's touchdown ETA.
pub fn solve_air_field(
    grid: &NavGrid,
    profile: &MoverProfile,
    sources: &[Source],
    forbidden: &[bool],
    lz_mask: &[bool],
    max_horizon_s: f64,
) -> AirField {
    let dim = grid.dim;
    let cell_m = grid.cell_m;
    let map_size = grid.map_size;
    let n = dim * dim;

    let empty_fail = |lz_clear: Vec<bool>| AirField {
        dim,
        cell_m,
        map_size,
        max_horizon_s,
        time_s: vec![f32::INFINITY; n],
        lz_clear,
        source_index: vec![u16::MAX; n],
        sources: Vec::new(),
        blocked_shadow: vec![false; n],
        parent: vec![u32::MAX; n],
        all_starts_blocked: false,
        source_labels: Vec::new(),
        source_disembark_s: Vec::new(),
        shadow_parents: Vec::new(),
    };

    if forbidden.len() != n
        || lz_mask.len() != n
        || !profile.air_mps.is_finite()
        || profile.air_mps <= 0.0
        || !profile.boarding_delay_s.is_finite()
        || profile.boarding_delay_s < 0.0
        || !profile.disembark_s.is_finite()
        || profile.disembark_s < 0.0
        || !max_horizon_s.is_finite()
        || max_horizon_s < 0.0
    {
        return empty_fail(vec![false; n]);
    }

    let half_map = map_size * 0.5;
    let max_oob = AIR_SEA_OOB_HALF_MAP_MULT * half_map;
    let mut saw_candidate = false;
    let mut dedup: Vec<((i64, i64), f64, usize, Source)> = Vec::new();

    for (orig_idx, src) in sources.iter().enumerate() {
        if !is_valid_source(src) {
            continue;
        }
        if (src.at.x - half_map).abs() > max_oob || (src.at.y - half_map).abs() > max_oob {
            continue;
        }
        if src.start_s + profile.disembark_s > max_horizon_s {
            continue;
        }
        saw_candidate = true;
        if let Some((sx, sy)) = grid.world_to_cell(src.at) {
            if forbidden[sy * dim + sx] {
                continue;
            }
        }
        let key = (
            (src.at.x / cell_m).floor() as i64,
            (src.at.y / cell_m).floor() as i64,
        );
        dedup.push((key, src.start_s, orig_idx, *src));
    }

    dedup.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.total_cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    dedup.dedup_by(|b, a| a.0 == b.0);
    dedup.sort_by_key(|item| item.2);
    if dedup.len() > usize::from(u16::MAX) {
        dedup.truncate(usize::from(u16::MAX));
    }

    let kept_sources: Vec<Source> = dedup.into_iter().map(|(_, _, _, s)| s).collect();
    let lz_clear = lz_mask.to_vec();
    if kept_sources.is_empty() {
        let mut out = empty_fail(lz_clear);
        out.all_starts_blocked = saw_candidate;
        return out;
    }

    let mut f_min_x = usize::MAX;
    let mut f_min_y = usize::MAX;
    let mut f_max_x = 0usize;
    let mut f_max_y = 0usize;
    let mut any_forbidden = false;
    for iy in 0..dim {
        let row = iy * dim;
        for ix in 0..dim {
            if forbidden[row + ix] {
                any_forbidden = true;
                f_min_x = f_min_x.min(ix);
                f_max_x = f_max_x.max(ix);
                f_min_y = f_min_y.min(iy);
                f_max_y = f_max_y.max(iy);
            }
        }
    }
    let forb_bbox = any_forbidden.then(|| {
        (
            f_min_x as f64 * cell_m,
            f_min_y as f64 * cell_m,
            (f_max_x + 1) as f64 * cell_m,
            (f_max_y + 1) as f64 * cell_m,
        )
    });

    let mut time_s = vec![f32::INFINITY; n];
    let mut source_index = vec![u16::MAX; n];
    let mut parent = vec![u32::MAX; n];

    for (src_i, src) in kept_sources.iter().enumerate() {
        let rem_s = max_horizon_s - src.start_s - profile.disembark_s;
        if rem_s < 0.0 {
            continue;
        }
        let max_dist_m = rem_s * profile.air_mps;
        let max_dist2 = max_dist_m * max_dist_m;
        let x_lo = ((src.at.x - max_dist_m) / cell_m).floor().max(0.0) as isize;
        let x_hi = ((src.at.x + max_dist_m) / cell_m).ceil().min(dim as f64 - 1.0) as isize;
        let y_lo = ((src.at.y - max_dist_m) / cell_m).floor().max(0.0) as isize;
        let y_hi = ((src.at.y + max_dist_m) / cell_m).ceil().min(dim as f64 - 1.0) as isize;
        if x_hi < 0 || y_hi < 0 || x_lo >= dim as isize || y_lo >= dim as isize {
            continue;
        }
        let x0 = x_lo.max(0) as usize;
        let x1 = (x_hi as usize).min(dim - 1);
        let y0 = y_lo.max(0) as usize;
        let y1 = (y_hi as usize).min(dim - 1);
        let src_u16 = src_i as u16;

        for iy in y0..=y1 {
            let cy = (iy as f64 + 0.5) * cell_m;
            let row = iy * dim;
            for ix in x0..=x1 {
                let idx = row + ix;
                if forbidden[idx] {
                    continue;
                }
                let cx = (ix as f64 + 0.5) * cell_m;
                let dx = cx - src.at.x;
                let dy = cy - src.at.y;
                let d2 = dx * dx + dy * dy;
                if d2 > max_dist2 {
                    continue;
                }
                let cand_t = (src.start_s + d2.sqrt() / profile.air_mps + profile.disembark_s) as f32;
                if !cand_t.is_finite() || f64::from(cand_t) > max_horizon_s || cand_t >= time_s[idx]
                {
                    continue;
                }
                let clear = match forb_bbox {
                    None => true,
                    Some((bx0, by0, bx1, by1)) => {
                        let target = Vec2::new(cx, cy);
                        !segment_intersects_aabb(src.at, target, bx0, by0, bx1, by1)
                            || los_clear_grid(src.at, target, dim, cell_m, map_size, forbidden)
                    }
                };
                if clear {
                    time_s[idx] = cand_t;
                    source_index[idx] = src_u16;
                }
            }
        }
    }

    let mut blocked_shadow = vec![false; n];
    if any_forbidden {
        let mut heap = BinaryHeap::new();
        for iy in 0..dim {
            let row = iy * dim;
            for ix in 0..dim {
                let idx = row + ix;
                if forbidden[idx] {
                    continue;
                }
                if !time_s[idx].is_finite() {
                    blocked_shadow[idx] = true;
                    continue;
                }
                let mut is_boundary = false;
                for &(dx, dy) in &NEIGHBORS_8 {
                    let nx_i = ix as isize + dx;
                    let ny_i = iy as isize + dy;
                    if nx_i < 0 || ny_i < 0 || nx_i as usize >= dim || ny_i as usize >= dim {
                        continue;
                    }
                    let n_idx = ny_i as usize * dim + nx_i as usize;
                    if forbidden[n_idx] {
                        continue;
                    }
                    let step_m = if dx != 0 && dy != 0 {
                        cell_m * std::f64::consts::SQRT_2
                    } else {
                        cell_m
                    };
                    let cand = (f64::from(time_s[idx]) + step_m / profile.air_mps) as f32;
                    if cand < time_s[n_idx] && f64::from(cand) <= max_horizon_s {
                        is_boundary = true;
                        break;
                    }
                }
                if is_boundary {
                    heap.push(HeapEntry {
                        time_s: time_s[idx],
                        node: idx as u32,
                    });
                }
            }
        }

        let mut pops = 0usize;
        while pops < n {
            let Some(entry) = heap.pop() else {
                break;
            };
            let u = entry.node as usize;
            if entry.time_s.total_cmp(&time_s[u]) != Ordering::Equal {
                continue;
            }
            pops += 1;

            let ux = (u % dim) as isize;
            let uy = (u / dim) as isize;
            for &(dx, dy) in &NEIGHBORS_8 {
                let nx_i = ux + dx;
                let ny_i = uy + dy;
                if nx_i < 0 || ny_i < 0 || nx_i as usize >= dim || ny_i as usize >= dim {
                    continue;
                }
                let nx = nx_i as usize;
                let ny = ny_i as usize;
                let v = ny * dim + nx;
                if forbidden[v] {
                    continue;
                }
                if dx != 0 && dy != 0 {
                    let c1 = uy as usize * dim + nx;
                    let c2 = ny * dim + ux as usize;
                    if forbidden[c1] && forbidden[c2] {
                        continue;
                    }
                }
                let step_m = if dx != 0 && dy != 0 {
                    cell_m * std::f64::consts::SQRT_2
                } else {
                    cell_m
                };
                let cand_t = f64::from(entry.time_s) + step_m / profile.air_mps;
                if cand_t > max_horizon_s {
                    continue;
                }
                let cand_f32 = cand_t as f32;
                if !cand_f32.is_finite() || f64::from(cand_f32) > max_horizon_s {
                    continue;
                }
                if cand_f32 < time_s[v] {
                    time_s[v] = cand_f32;
                    source_index[v] = source_index[u];
                    parent[v] = entry.node;
                    heap.push(HeapEntry {
                        time_s: cand_f32,
                        node: v as u32,
                    });
                }
            }
        }
    }

    let source_labels = vec![None; kept_sources.len()];
    let source_disembark_s = vec![profile.disembark_s; kept_sources.len()];
    AirField {
        dim,
        cell_m,
        map_size,
        max_horizon_s,
        time_s,
        lz_clear,
        source_index,
        sources: kept_sources,
        blocked_shadow,
        parent,
        all_starts_blocked: false,
        source_labels,
        source_disembark_s,
        shadow_parents: Vec::new(),
    }
}

#[derive(Debug, Clone, Copy)]
struct DistHeapEntry {
    dist_m: f64,
    node: u32,
}

impl PartialEq for DistHeapEntry {
    fn eq(&self, other: &Self) -> bool {
        self.dist_m.total_cmp(&other.dist_m) == Ordering::Equal && self.node == other.node
    }
}

impl Eq for DistHeapEntry {}

impl Ord for DistHeapEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .dist_m
            .total_cmp(&self.dist_m)
            .then_with(|| other.node.cmp(&self.node))
    }
}

impl PartialOrd for DistHeapEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

#[inline]
fn canon_bits(v: f64) -> u64 {
    if v == 0.0 {
        0.0_f64.to_bits()
    } else {
        v.to_bits()
    }
}

fn is_valid_air_profile(profile: &AirFlightProfile) -> bool {
    profile.cruise_mps.is_finite()
        && profile.cruise_mps > 0.0
        && !profile.accel_mps2.is_nan()
        && profile.accel_mps2 > 0.0
        && !profile.decel_mps2.is_nan()
        && profile.decel_mps2 > 0.0
        && !profile.climb_mps.is_nan()
        && profile.climb_mps > 0.0
        && profile.spool_s.is_finite()
        && profile.spool_s >= 0.0
        && profile.disembark_s.is_finite()
        && profile.disembark_s >= 0.0
}

fn forbidden_bbox(forbidden: &[bool], dim: usize, cell_m: f64) -> Option<(f64, f64, f64, f64)> {
    let mut f_min_x = usize::MAX;
    let mut f_min_y = usize::MAX;
    let mut f_max_x = 0usize;
    let mut f_max_y = 0usize;
    let mut any_forbidden = false;
    for iy in 0..dim {
        let row = iy * dim;
        for ix in 0..dim {
            if forbidden[row + ix] {
                any_forbidden = true;
                f_min_x = f_min_x.min(ix);
                f_max_x = f_max_x.max(ix);
                f_min_y = f_min_y.min(iy);
                f_max_y = f_max_y.max(iy);
            }
        }
    }
    any_forbidden.then(|| {
        (
            f_min_x as f64 * cell_m,
            f_min_y as f64 * cell_m,
            (f_max_x + 1) as f64 * cell_m,
            (f_max_y + 1) as f64 * cell_m,
        )
    })
}

/// Solve per-airframe analytic Euclidean air arrival + per-source horizontal-distance
/// DOD shadow detour, merging cellwise-minimum ETAs into one [`AirField`].
pub fn solve_air_field_per_source(
    grid: &NavGrid,
    sources: &[AirSource],
    forbidden: &[bool],
    lz_mask: &[bool],
    max_horizon_s: f64,
) -> AirField {
    let dim = grid.dim;
    let cell_m = grid.cell_m;
    let map_size = grid.map_size;
    let n = dim * dim;

    let empty_fail = |lz_clear: Vec<bool>| AirField {
        dim,
        cell_m,
        map_size,
        max_horizon_s,
        time_s: vec![f32::INFINITY; n],
        lz_clear,
        source_index: vec![u16::MAX; n],
        sources: Vec::new(),
        blocked_shadow: vec![false; n],
        parent: vec![u32::MAX; n],
        all_starts_blocked: false,
        source_labels: Vec::new(),
        source_disembark_s: Vec::new(),
        shadow_parents: Vec::new(),
    };

    if dim == 0
        || grid.elev.len() != n
        || forbidden.len() != n
        || lz_mask.len() != n
        || !cell_m.is_finite()
        || cell_m <= 0.0
        || !map_size.is_finite()
        || map_size <= 0.0
        || !max_horizon_s.is_finite()
        || max_horizon_s < 0.0
    {
        return empty_fail(vec![false; n]);
    }

    let half_map = map_size * 0.5;
    let max_oob = AIR_SEA_OOB_HALF_MAP_MULT * half_map;
    let mut saw_candidate = false;

    type DedupKey<'a> = (
        (i64, i64),
        (Option<&'a str>, u64, u64, u64, u64, u64, u64),
    );
    let mut dedup: Vec<(DedupKey<'_>, f64, usize, &AirSource)> = Vec::new();

    for (orig_idx, air_src) in sources.iter().enumerate() {
        let src = &air_src.source;
        let profile = &air_src.profile;
        if !is_valid_source(src) || !is_valid_air_profile(profile) {
            continue;
        }
        if (src.at.x - half_map).abs() > max_oob || (src.at.y - half_map).abs() > max_oob {
            continue;
        }
        if src.start_s + profile.disembark_s > max_horizon_s {
            continue;
        }
        saw_candidate = true;
        if let Some((sx, sy)) = grid.world_to_cell(src.at) {
            if forbidden[sy * dim + sx] {
                continue;
            }
        }
        let cell_key = (
            (src.at.x / cell_m).floor() as i64,
            (src.at.y / cell_m).floor() as i64,
        );
        let profile_key = (
            profile.template.as_deref(),
            canon_bits(profile.cruise_mps),
            canon_bits(profile.accel_mps2),
            canon_bits(profile.decel_mps2),
            canon_bits(profile.climb_mps),
            canon_bits(profile.spool_s),
            canon_bits(profile.disembark_s),
        );
        dedup.push(((cell_key, profile_key), src.start_s, orig_idx, air_src));
    }

    dedup.sort_by(|a, b| {
        a.0.cmp(&b.0)
            .then_with(|| a.1.total_cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
    });
    dedup.dedup_by(|b, a| a.0 == b.0);
    dedup.sort_by_key(|item| item.2);
    if dedup.len() > usize::from(u16::MAX) {
        dedup.truncate(usize::from(u16::MAX));
    }

    let kept_air: Vec<&AirSource> = dedup.into_iter().map(|(_, _, _, s)| s).collect();
    let lz_clear = lz_mask.to_vec();
    if kept_air.is_empty() {
        let mut out = empty_fail(lz_clear);
        out.all_starts_blocked = saw_candidate;
        return out;
    }

    let kept_sources: Vec<Source> = kept_air.iter().map(|s| s.source).collect();
    let source_labels: Vec<Option<String>> =
        kept_air.iter().map(|s| s.profile.label.clone()).collect();
    let source_disembark_s: Vec<f64> = kept_air.iter().map(|s| s.profile.disembark_s).collect();

    let forb_bbox = forbidden_bbox(forbidden, dim, cell_m);
    let any_forbidden = forb_bbox.is_some();

    let mut best_time_s = vec![f32::INFINITY; n];
    let mut best_source_index = vec![u16::MAX; n];
    let mut any_pass1_reached = vec![false; n];
    let parent = vec![u32::MAX; n];
    let mut shadow_parents: Vec<BTreeMap<u32, u32>> = vec![BTreeMap::new(); kept_air.len()];

    let mut dist_m = vec![f64::INFINITY; n];
    let mut local_parent = vec![u32::MAX; n];
    let mut heap = BinaryHeap::new();

    for (src_i, air_src) in kept_air.iter().enumerate() {
        let src = &air_src.source;
        let profile = &air_src.profile;
        let rem_s = max_horizon_s - src.start_s - profile.disembark_s;
        if rem_s < 0.0 {
            continue;
        }
        let max_dist_m = rem_s * profile.cruise_mps;
        let max_dist2 = max_dist_m * max_dist_m;
        let x_lo = ((src.at.x - max_dist_m) / cell_m).floor().max(0.0) as isize;
        let x_hi = ((src.at.x + max_dist_m) / cell_m)
            .ceil()
            .min(dim as f64 - 1.0) as isize;
        let y_lo = ((src.at.y - max_dist_m) / cell_m).floor().max(0.0) as isize;
        let y_hi = ((src.at.y + max_dist_m) / cell_m)
            .ceil()
            .min(dim as f64 - 1.0) as isize;
        if x_hi < 0 || y_hi < 0 || x_lo >= dim as isize || y_lo >= dim as isize {
            continue;
        }
        let x0 = x_lo.max(0) as usize;
        let x1 = (x_hi as usize).min(dim - 1);
        let y0 = y_lo.max(0) as usize;
        let y1 = (y_hi as usize).min(dim - 1);

        dist_m.fill(f64::INFINITY);
        let start_elev_m = grid.elev_at_clamped(src.at);

        for iy in y0..=y1 {
            let cy = (iy as f64 + 0.5) * cell_m;
            let row = iy * dim;
            for ix in x0..=x1 {
                let idx = row + ix;
                if forbidden[idx] {
                    continue;
                }
                let cx = (ix as f64 + 0.5) * cell_m;
                let dx = cx - src.at.x;
                let dy = cy - src.at.y;
                let d2 = dx * dx + dy * dy;
                if d2 > max_dist2 {
                    continue;
                }
                let clear = match forb_bbox {
                    None => true,
                    Some((bx0, by0, bx1, by1)) => {
                        let target = Vec2::new(cx, cy);
                        !segment_intersects_aabb(src.at, target, bx0, by0, bx1, by1)
                            || los_clear_grid(src.at, target, dim, cell_m, map_size, forbidden)
                    }
                };
                if clear {
                    dist_m[idx] = d2.sqrt();
                    any_pass1_reached[idx] = true;
                }
            }
        }

        if any_forbidden {
            local_parent.fill(u32::MAX);
            heap.clear();
            for iy in y0..=y1 {
                let row = iy * dim;
                for ix in x0..=x1 {
                    let idx = row + ix;
                    if forbidden[idx] || !dist_m[idx].is_finite() {
                        continue;
                    }
                    let mut is_boundary = false;
                    for &(dx, dy) in &NEIGHBORS_8 {
                        let nx_i = ix as isize + dx;
                        let ny_i = iy as isize + dy;
                        if nx_i < 0 || ny_i < 0 || nx_i as usize >= dim || ny_i as usize >= dim {
                            continue;
                        }
                        let nx = nx_i as usize;
                        let ny = ny_i as usize;
                        let n_idx = ny * dim + nx;
                        if forbidden[n_idx] {
                            continue;
                        }
                        if dx != 0 && dy != 0 {
                            let c1 = iy * dim + nx;
                            let c2 = ny * dim + ix;
                            if forbidden[c1] && forbidden[c2] {
                                continue;
                            }
                        }
                        let step_m = if dx != 0 && dy != 0 {
                            cell_m * std::f64::consts::SQRT_2
                        } else {
                            cell_m
                        };
                        let cand = dist_m[idx] + step_m;
                        if cand <= max_dist_m && cand < dist_m[n_idx] {
                            is_boundary = true;
                            break;
                        }
                    }
                    if is_boundary {
                        heap.push(DistHeapEntry {
                            dist_m: dist_m[idx],
                            node: idx as u32,
                        });
                    }
                }
            }

            let mut pops = 0usize;
            while pops < n {
                let Some(entry) = heap.pop() else {
                    break;
                };
                let u = entry.node as usize;
                if entry.dist_m.total_cmp(&dist_m[u]) != Ordering::Equal {
                    continue;
                }
                pops += 1;

                let ux = (u % dim) as isize;
                let uy = (u / dim) as isize;
                for &(dx, dy) in &NEIGHBORS_8 {
                    let nx_i = ux + dx;
                    let ny_i = uy + dy;
                    if nx_i < 0 || ny_i < 0 || nx_i as usize >= dim || ny_i as usize >= dim {
                        continue;
                    }
                    let nx = nx_i as usize;
                    let ny = ny_i as usize;
                    let v = ny * dim + nx;
                    if forbidden[v] {
                        continue;
                    }
                    if dx != 0 && dy != 0 {
                        let c1 = uy as usize * dim + nx;
                        let c2 = ny * dim + ux as usize;
                        if forbidden[c1] && forbidden[c2] {
                            continue;
                        }
                    }
                    let step_m = if dx != 0 && dy != 0 {
                        cell_m * std::f64::consts::SQRT_2
                    } else {
                        cell_m
                    };
                    let cand_dist = entry.dist_m + step_m;
                    if cand_dist > max_dist_m || !cand_dist.is_finite() {
                        continue;
                    }
                    if cand_dist < dist_m[v] {
                        dist_m[v] = cand_dist;
                        local_parent[v] = entry.node;
                        heap.push(DistHeapEntry {
                            dist_m: cand_dist,
                            node: v as u32,
                        });
                    }
                }
            }

            shadow_parents[src_i] = local_parent
                .iter()
                .enumerate()
                .filter_map(|(v, &p)| (p != u32::MAX).then_some((v as u32, p)))
                .collect();
        }

        let src_u16 = src_i as u16;
        let eval_cell = |idx: usize, best_t: &mut [f32], best_src: &mut [u16]| {
            if forbidden[idx] || !dist_m[idx].is_finite() {
                return;
            }
            let target_elev_m = f64::from(grid.elev[idx]);
            let cand_eta =
                src.start_s + air_flight_time_s(dist_m[idx], start_elev_m, target_elev_m, profile)
                    + profile.disembark_s;
            if !cand_eta.is_finite() || cand_eta > max_horizon_s {
                return;
            }
            let cand_f32 = cand_eta as f32;
            if cand_f32.is_finite()
                && f64::from(cand_f32) <= max_horizon_s
                && cand_f32 < best_t[idx]
            {
                best_t[idx] = cand_f32;
                best_src[idx] = src_u16;
            }
        };

        if any_forbidden {
            for idx in 0..n {
                eval_cell(idx, &mut best_time_s, &mut best_source_index);
            }
        } else {
            for iy in y0..=y1 {
                let row = iy * dim;
                for ix in x0..=x1 {
                    eval_cell(row + ix, &mut best_time_s, &mut best_source_index);
                }
            }
        }
    }

    let blocked_shadow: Vec<bool> = (0..n)
        .map(|idx| any_forbidden && !forbidden[idx] && !any_pass1_reached[idx])
        .collect();

    AirField {
        dim,
        cell_m,
        map_size,
        max_horizon_s,
        time_s: best_time_s,
        lz_clear,
        source_index: best_source_index,
        sources: kept_sources,
        blocked_shadow,
        parent,
        all_starts_blocked: false,
        source_labels,
        source_disembark_s,
        shadow_parents,
    }
}

/// Flow-mass distribution output from [`flow_likelihood`].
#[derive(Debug, Clone)]
pub struct LikelihoodField {
    pub dim: usize,
    pub mass: Vec<f32>,
    pub max_mass: f32,
    pub total_injected: f64,
    pub total_absorbed: f64,
}

/// Propagate weighted opening-flow probability mass downhill along a reverse
/// time-to-objective [`CostField`].
pub fn flow_likelihood(
    to_objective: &CostField,
    grid: &NavGrid,
    profile: &MoverProfile,
    forbidden: &[bool],
    sources: &[Source],
    exponent: f64,
) -> Result<LikelihoodField, RoutingError> {
    let dim = grid.dim;
    let n = dim * dim;
    if to_objective.dim != dim || to_objective.time_s.len() != n || forbidden.len() != n {
        return Err(RoutingError::DimensionMismatch);
    }
    if !exponent.is_finite() {
        return Err(RoutingError::InvalidExponent);
    }
    let exp = exponent.clamp(MIN_EXPONENT, MAX_EXPONENT);

    let mut order: Vec<usize> = (0..n)
        .filter(|&i| to_objective.time_s[i].is_finite() && !forbidden[i] && !grid.water[i])
        .collect();
    if order.is_empty() {
        return Ok(LikelihoodField {
            dim,
            mass: vec![0.0; n],
            max_mass: 0.0,
            total_injected: 0.0,
            total_absorbed: 0.0,
        });
    }

    order.sort_by(|&a, &b| {
        to_objective.time_s[b]
            .total_cmp(&to_objective.time_s[a])
            .then_with(|| b.cmp(&a))
    });

    let req_w_dm = req_width_dm(profile);
    let mut mass_f64 = vec![0.0_f64; n];
    let mut total_injected = 0.0_f64;
    let mut targets = Vec::new();

    for src in sources {
        if !is_valid_source(src) {
            continue;
        }
        let Some((sx, sy)) = grid.world_to_cell(src.at) else {
            continue;
        };
        let rad = src.radius_m.clamp(0.0, MAX_SOURCE_RADIUS_M);
        targets.clear();

        if rad > 0.0 {
            let r_cells = (rad / grid.cell_m).ceil() as isize;
            let x0 = (sx as isize - r_cells).max(0) as usize;
            let x1 = (sx as isize + r_cells).min(dim as isize - 1) as usize;
            let y0 = (sy as isize - r_cells).max(0) as usize;
            let y1 = (sy as isize + r_cells).min(dim as isize - 1) as usize;
            let rad2 = rad * rad;
            for iy in y0..=y1 {
                for ix in x0..=x1 {
                    let idx = iy * dim + ix;
                    if !to_objective.time_s[idx].is_finite() || forbidden[idx] || grid.water[idx] {
                        continue;
                    }
                    let c = grid.cell_center(idx);
                    let dx = c.x - src.at.x;
                    let dy = c.y - src.at.y;
                    if dx * dx + dy * dy <= rad2 {
                        targets.push(idx);
                    }
                }
            }
        }

        if targets.is_empty() {
            let idx = sy * dim + sx;
            if to_objective.time_s[idx].is_finite() && !forbidden[idx] && !grid.water[idx] {
                targets.push(idx);
            } else if let Some(snapped) = find_nearest_passable_cell(
                grid,
                profile,
                forbidden,
                src.at,
                rad.max(2.0 * grid.cell_m),
                false,
                DomainMode::Ground,
                |i| to_objective.time_s[i].is_finite(),
            ) {
                targets.push(snapped);
            }
        }

        if targets.is_empty() {
            continue;
        }
        let share = src.weight / targets.len() as f64;
        for &idx in &targets {
            mass_f64[idx] += share;
        }
        total_injected += src.weight;
    }

    let mut total_absorbed = 0.0_f64;
    let mut neighbors = [(0usize, 0.0_f64); 8];

    for &c in &order {
        let m = mass_f64[c];
        if m <= 0.0 {
            continue;
        }
        let tc = f64::from(to_objective.time_s[c]);
        let cx = (c % dim) as isize;
        let cy = (c / dim) as isize;
        let mut count = 0usize;
        let mut w_sum = 0.0_f64;

        for &(dx, dy) in &NEIGHBORS_8 {
            let nx_i = cx + dx;
            let ny_i = cy + dy;
            if nx_i < 0 || ny_i < 0 || nx_i as usize >= dim || ny_i as usize >= dim {
                continue;
            }
            let ni = ny_i as usize * dim + nx_i as usize;
            let tn = f64::from(to_objective.time_s[ni]);
            if !tn.is_finite() || tn >= tc {
                continue;
            }
            let Some(dt) = edge_time_s(grid, profile, forbidden, req_w_dm, c, ni, false) else {
                continue;
            };
            let g = ((tc - tn) / dt).clamp(0.0, 1.0);
            let w = g.powf(exp);
            if w.is_finite() && w > 0.0 {
                neighbors[count] = (ni, w);
                count += 1;
                w_sum += w;
            }
        }

        if count > 0 && w_sum > 0.0 && w_sum.is_finite() {
            for &(ni, w) in &neighbors[..count] {
                mass_f64[ni] += m * (w / w_sum);
            }
        } else {
            total_absorbed += m;
        }
    }

    let mut mass = Vec::with_capacity(n);
    let mut max_mass = 0.0_f32;
    for &m in &mass_f64 {
        let mf = m as f32;
        if mf > max_mass {
            max_mass = mf;
        }
        mass.push(mf);
    }

    Ok(LikelihoodField {
        dim,
        mass,
        max_mass,
        total_injected,
        total_absorbed,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::movers::MoverSources;
    use crate::{DsmTile, DSM_TILE_CELLS};

    fn test_profile(id: MoverKind, min_width_m: f64, boarding_delay_s: f64) -> MoverProfile {
        MoverProfile {
            id,
            label: id.as_str().into(),
            road_paved_mps: 20.0,
            road_dirt_mps: 12.0,
            offroad_mps: 8.0,
            max_grade_deg: 30.0,
            grade_k: 4.0,
            min_width_m,
            boarding_delay_s,
            water_mps: 0.0,
            air_mps: 0.0,
            disembark_s: 0.0,
            lz_radius_m: 0.0,
            lz_max_grade_deg: 0.0,
            min_depth_m: 0.0,
            min_bridge_clearance_m: 0.0,
            sources: MoverSources::default(),
            reference: None,
        }
    }

    fn flat_ground(map_size: f64, water_level: Option<f64>) -> Heightmap {
        Heightmap::new(2, map_size, 0.0, vec![0u16; 4])
            .expect("valid heightmap")
            .with_water_level(water_level)
    }

    fn dsm_tile(tx: u16, ty: u16, cells: &[(usize, usize, u8)]) -> DsmTile {
        let mut heights = Box::new([0u8; DSM_TILE_CELLS]);
        for &(lx, ly, val) in cells {
            heights[ly * DSM_TILE_DIM + lx] = val;
        }
        DsmTile { tx, ty, heights }
    }

    fn brute_dist_to_squares(px: f64, py: f64, blocked: &[bool], w: usize, h: usize) -> f64 {
        let mut best_d2 = f64::INFINITY;
        for oy in 0..h {
            for ox in 0..w {
                if !blocked[oy * w + ox] {
                    continue;
                }
                let cx = px.clamp(ox as f64, (ox + 1) as f64);
                let cy = py.clamp(oy as f64, (oy + 1) as f64);
                let dx = px - cx;
                let dy = py - cy;
                best_d2 = best_d2.min(dx * dx + dy * dy);
            }
        }
        best_d2.sqrt().min(EDT_MAX_DIST_M)
    }

    #[test]
    fn edt_matches_brute_force_continuous_unit_square_distance() {
        let w = 14usize;
        let h = 14usize;
        let mut blocked = vec![false; w * h];
        for &(x, y) in &[(0, 0), (5, 5), (6, 6), (10, 3), (10, 4), (11, 4)] {
            blocked[y * w + x] = true;
        }
        let got = edt_05m_window(&blocked, w, h);
        let lw = w * 2 + 1;
        let lh = h * 2 + 1;
        let mut max_err = 0.0_f64;
        for hy in 0..lh {
            for hx in 0..lw {
                let oracle = brute_dist_to_squares(hx as f64 * 0.5, hy as f64 * 0.5, &blocked, w, h);
                let err = (f64::from(got[hy * lw + hx]) - oracle).abs();
                if err > max_err {
                    max_err = err;
                }
            }
        }
        assert!(max_err < 1e-6, "max EDT error {max_err}");
    }

    #[test]
    fn tile_seam_overlap_merges_with_min_and_populates_empty_neighbor_halo() {
        // Obstacle at x=27 (tile 0,0) AND x=32 (tile 1,0): tile (1,0)'s halo reaches
        // back to x=28.0 and must NOT overwrite tile (0,0)'s wall distance at (28.0, 10.5).
        let dsm = DsmGrid::new(
            64,
            1.0,
            0.5,
            vec![
                dsm_tile(0, 0, &[(27, 10, 20)]),
                dsm_tile(1, 0, &[(0, 10, 20)]),
            ],
        )
        .expect("valid dsm");
        let active = collect_active_dsm_tiles(&dsm, None);
        let lat = build_tile_lattice(&dsm, None, 64, &active);
        assert_eq!(lat.get(56, 21), 0.0); // (28.0, 10.5) on east face of x=27 square
        assert_eq!(lat.get(64, 21), 0.0); // (32.0, 10.5) on west face of x=32 square

        // Empty tile (0,0) must receive halo clearance from obstacle at x=32 in tile (1,0).
        let dsm_empty_left = DsmGrid::new(64, 1.0, 0.5, vec![dsm_tile(1, 0, &[(0, 10, 20)])])
            .expect("valid dsm");
        let active_left = collect_active_dsm_tiles(&dsm_empty_left, None);
        let lat_left = build_tile_lattice(&dsm_empty_left, None, 64, &active_left);
        assert!((f64::from(lat_left.get(63, 21)) - 0.5).abs() < 1e-6); // (31.5, 10.5)
    }

    #[test]
    fn rejects_non_unit_dsm_cell_size_and_invalid_params() {
        let ground = flat_ground(64.0, None);
        let bad_dsm = DsmGrid::new(32, 2.0, 0.5, vec![]).expect("valid 2m dsm");
        assert_eq!(
            NavGrid::build(&ground, Some(&bad_dsm), None, 4.0).unwrap_err(),
            RoutingError::InvalidCellSize
        );
        assert_eq!(
            NavGrid::build(&ground, None, None, 0.0).unwrap_err(),
            RoutingError::InvalidCellSize
        );
        let grid = Arc::new(NavGrid::build(&ground, None, None, 4.0).expect("valid grid"));
        let forb = Arc::new(vec![false; grid.dim() * grid.dim()]);
        let prof = test_profile(MoverKind::Jeep, 2.5, 10.0);
        assert!(matches!(
            FieldSearch::new(Arc::clone(&grid), prof.clone(), Arc::clone(&forb), &[], f64::INFINITY, false),
            Err(RoutingError::InvalidHorizon)
        ));
        assert!(FieldSearch::new(Arc::clone(&grid), prof.clone(), Arc::clone(&forb), &[], f64::INFINITY, true).is_ok());
        let rev = FieldSearch::new(
            Arc::clone(&grid),
            prof.clone(),
            Arc::clone(&forb),
            &[Source { at: Vec2::new(62.0, 62.0), radius_m: 0.0, start_s: 5.0, weight: 1.0 }],
            f64::INFINITY,
            true,
        )
        .expect("rev search");
        assert!(matches!(flow_likelihood(&rev.finish(), &grid, &prof, &forb, &[], f64::NAN), Err(RoutingError::InvalidExponent)));
    }

    #[test]
    fn reverse_zero_objective_and_flow_likelihood_mass_conservation() {
        let ground = flat_ground(64.0, None);
        let grid = Arc::new(NavGrid::build(&ground, None, None, 8.0).expect("valid grid"));
        let forb = Arc::new(vec![false; grid.dim() * grid.dim()]);
        let prof = test_profile(MoverKind::Truck, 3.5, 15.0);
        let obj = Source {
            at: Vec2::new(60.0, 60.0),
            radius_m: 0.0,
            start_s: 12.0, // ignored for reverse objectives
            weight: 1.0,
        };
        let mut search = FieldSearch::new(
            Arc::clone(&grid),
            prof.clone(),
            Arc::clone(&forb),
            &[obj],
            f64::INFINITY,
            true,
        )
        .expect("reverse search");
        assert_eq!(search.step(usize::MAX), SearchStatus::Done);
        let field = search.finish();
        assert_eq!(field.time_at(obj.at), Some(0.0));

        let srcs = [
            Source { at: Vec2::new(4.0, 4.0), radius_m: 12.0, start_s: 0.0, weight: 2.5 },
            Source { at: Vec2::new(4.0, 60.0), radius_m: 0.0, start_s: 0.0, weight: 1.5 },
        ];
        let like = flow_likelihood(&field, &grid, &prof, &forb, &srcs, 4.0).expect("flow likelihood");
        assert!((like.total_injected - 4.0).abs() < 1e-12);
        assert!((like.total_absorbed - like.total_injected).abs() < 1e-9);
        assert!(like.max_mass.is_finite() && like.max_mass > 0.0);
    }

    #[test]
    fn navgrid_water_depth_dsm_agl_and_lz_mask_validation() {
        let nan_hm = flat_ground(64.0, Some(f64::NAN));
        let nan_grid = NavGrid::build(&nan_hm, None, None, 4.0).expect("sanitized grid");
        assert_eq!(nan_grid.water_level, None);
        assert!(nan_grid.water_depth_m.iter().all(|&d| d == 0.0));
        assert!(!nan_grid.is_navigable_water(0, 0.0, 0.0));

        // Sloped bathymetry: west half underwater (raw=0..5 m < wl=10 m), east dry (>=10 m).
        let hm = Heightmap::new(2, 64.0, 20.0, vec![0, 65535, 0, 65535])
            .expect("valid heightmap")
            .with_water_level(Some(10.0));
        let dsm = DsmGrid::new(64, 1.0, 0.5, vec![dsm_tile(1, 1, &[(20, 20, 10)])]).expect("dsm");
        let grid = NavGrid::build(&hm, Some(&dsm), None, 4.0).expect("grid");
        assert!(grid.has_dsm);
        assert!(grid.water_depth_m[0] > 5.0);
        assert!(grid.elev_at_cell(0) >= 10.0);
        assert!(grid.is_navigable_water(0, 0.5, 5.0));
        let bldg_idx = (52 / 4) * grid.dim() + (52 / 4);
        assert_eq!(grid.dsm_max_agl_dm[bldg_idx], 50);

        // Invalid LZ params fail closed; valid params clear cells >= lz_radius_m from building/water.
        assert!(grid.compute_lz_mask(Some(&dsm), 0.0, 12.0).iter().all(|&v| !v));
        assert!(grid.compute_lz_mask(Some(&dsm), 10.0, f64::NAN).iter().all(|&v| !v));
        let lz = grid.compute_lz_mask(Some(&dsm), 10.0, 25.0);
        assert!(!lz[0]);
        assert!(!lz[bldg_idx]);
        let clear_idx = (10 / 4) * grid.dim() + (56 / 4);
        assert!(lz[clear_idx]);
    }

    #[test]
    fn sea_oob_projection_and_well_dock_escape() {
        let hm = flat_ground(128.0, Some(10.0));
        // Carrier well-dock roof (18.5 m -> raw=37 @ 0.5 m) at x=8..24, y=56..64
        // (inside tile (0, 1) covering y=32..64).
        let mut tiles = Vec::new();
        for x in 8..24 {
            for y in 56..64 {
                tiles.push((x, y - 32, 37));
            }
        }
        let dsm = DsmGrid::new(128, 1.0, 0.5, vec![dsm_tile(0, 1, &tiles)]).expect("dsm");
        let grid = Arc::new(NavGrid::build(&hm, Some(&dsm), None, 4.0).expect("grid"));
        let forb = Arc::new(vec![false; grid.dim() * grid.dim()]);
        let mut boat = test_profile(MoverKind::Boat, 3.5, 10.0);
        boat.water_mps = 15.0;
        boat.min_depth_m = 0.5;
        boat.min_bridge_clearance_m = 5.0;

        let dock_src = Source {
            at: Vec2::new(14.0, 60.0),
            radius_m: 0.0,
            start_s: 10.0,
            weight: 1.0,
        };
        let oob_src = Source {
            at: Vec2::new(-100.0, 10.0),
            radius_m: 0.0,
            start_s: 10.0,
            weight: 1.0,
        };
        let mut search = FieldSearch::new_with_mode(
            Arc::clone(&grid),
            boat.clone(),
            Arc::clone(&forb),
            &[dock_src, oob_src],
            300.0,
            false,
            DomainMode::Sea,
        )
        .expect("sea search");
        assert_eq!(search.step(usize::MAX), SearchStatus::Done);
        let field = search.finish();
        assert_eq!(field.seeded_sources, 2);
        let r = field
            .route_to_with_mode(Vec2::new(90.0, 62.0), &grid, &boat, &forb, Some(&dsm), DomainMode::Sea)
            .expect("sea route");
        assert_eq!(r.legs.len(), 1);
        assert_eq!(r.legs[0].kind, RouteLegKind::Sea);
        assert!(!r.amphibious);
    }

    #[test]
    fn amphibious_underpass_and_no_bridge_vertical_teleport() {
        let hm = flat_ground(128.0, Some(10.0));
        // RoadClass::Bridge strip across x=60..68, y=0..128 (2 NavGrid cells wide at cell_m=4.0).
        // RoadGrid is 2.0 m/cell -> x=60..64 is lx=30..32 in tx=0, x=64..68 is lx=0..2 in tx=1.
        let mut rtiles = Vec::new();
        for ty in 0..2u16 {
            let mut c0 = Box::new([0u8; crate::ROAD_TILE_CELLS]);
            let mut c1 = Box::new([0u8; crate::ROAD_TILE_CELLS]);
            for ly in 0..crate::ROAD_TILE_DIM {
                for lx in 30..32 {
                    c0[ly * crate::ROAD_TILE_DIM + lx] = RoadClass::Bridge as u8;
                }
                for lx in 0..2 {
                    c1[ly * crate::ROAD_TILE_DIM + lx] = RoadClass::Bridge as u8;
                }
            }
            rtiles.push(crate::RoadTile { tx: 0, ty, classes: c0 });
            rtiles.push(crate::RoadTile { tx: 1, ty, classes: c1 });
        }
        let roads = RoadGrid::new(64, 2.0, rtiles).expect("roads");
        // High bridge deck at 9.0 m AGL (raw=18 @ 0.5 m) across x=60..68 (tx=1 lx=28..32, tx=2 lx=0..4).
        let mut dtiles = Vec::new();
        for ty in 0..4u16 {
            let mut h1 = Box::new([0u8; DSM_TILE_CELLS]);
            let mut h2 = Box::new([0u8; DSM_TILE_CELLS]);
            for ly in 0..DSM_TILE_DIM {
                for lx in 28..32 {
                    h1[ly * DSM_TILE_DIM + lx] = 18;
                }
                for lx in 0..4 {
                    h2[ly * DSM_TILE_DIM + lx] = 18;
                }
            }
            dtiles.push(DsmTile { tx: 1, ty, heights: h1 });
            dtiles.push(DsmTile { tx: 2, ty, heights: h2 });
        }
        let dsm = DsmGrid::new(128, 1.0, 0.5, dtiles).expect("dsm");
        let grid = Arc::new(NavGrid::build(&hm, Some(&dsm), Some(&roads), 4.0).expect("grid"));
        let forb = Arc::new(vec![false; grid.dim() * grid.dim()]);
        let mut apc = test_profile(MoverKind::ApcTracked, 3.8, 0.0);
        apc.water_mps = 3.2;
        apc.min_depth_m = 0.5;
        apc.min_bridge_clearance_m = 5.0;

        let mut search = FieldSearch::new_with_mode(
            Arc::clone(&grid),
            apc.clone(),
            Arc::clone(&forb),
            &[Source { at: Vec2::new(42.0, 62.0), radius_m: 0.0, start_s: 0.0, weight: 1.0 }],
            600.0,
            false,
            DomainMode::Amphibious,
        )
        .expect("amphib search");
        assert_eq!(search.step(usize::MAX), SearchStatus::Done);
        let field = search.finish();

        // Can swim UNDER the high bridge to the east side:
        let under_route = field
            .route_to_with_mode(Vec2::new(82.0, 62.0), &grid, &apc, &forb, Some(&dsm), DomainMode::Amphibious)
            .expect("swim under high bridge");
        assert!(under_route.amphibious);
        assert_eq!(under_route.legs[0].kind, RouteLegKind::Ground);

        // Cannot climb vertically from water onto the bridge deck itself:
        assert_eq!(field.time_at(Vec2::new(62.0, 62.0)), None);
    }

    #[test]
    fn boat_to_land_two_stage_and_bounds_check() {
        // West half water (raw=0..5 < wl=10), east half dry land (>=10).
        let hm = Heightmap::new(2, 128.0, 20.0, vec![0, 65535, 0, 65535])
            .expect("hm")
            .with_water_level(Some(10.0));
        let grid = Arc::new(NavGrid::build(&hm, None, None, 4.0).expect("grid"));
        let forb = Arc::new(vec![false; grid.dim() * grid.dim()]);
        let mut boat = test_profile(MoverKind::Boat, 3.5, 10.0);
        boat.water_mps = 15.0;
        boat.disembark_s = 5.0;
        boat.min_depth_m = 0.5;
        boat.min_bridge_clearance_m = 5.0;
        let foot = test_profile(MoverKind::Foot, 1.0, 0.0);

        let mut boat_search = FieldSearch::new_with_mode(
            Arc::clone(&grid),
            boat.clone(),
            Arc::clone(&forb),
            &[Source { at: Vec2::new(10.0, 62.0), radius_m: 0.0, start_s: 10.0, weight: 1.0 }],
            600.0,
            false,
            DomainMode::Sea,
        )
        .expect("boat search");
        assert_eq!(boat_search.step(usize::MAX), SearchStatus::Done);
        let boat_field = boat_search.finish();

        let shoreline = extract_shoreline_dismount_sources(&grid, &boat_field, &foot, &boat, &forb);
        assert!(!shoreline.sources.is_empty());

        let mut foot_search = FieldSearch::new_with_mode(
            Arc::clone(&grid),
            foot.clone(),
            Arc::clone(&forb),
            &shoreline.sources,
            600.0,
            false,
            DomainMode::Ground,
        )
        .expect("foot search");
        assert_eq!(foot_search.step(usize::MAX), SearchStatus::Done);
        let foot_field = foot_search.finish();

        let r = route_boat_to_land(
            &grid,
            &boat_field,
            &foot_field,
            &shoreline,
            &boat,
            &foot,
            None,
            &forb,
            Vec2::new(110.0, 62.0),
        )
        .expect("2-stage boat->foot route");
        assert_eq!(r.legs.len(), 2);
        assert_eq!(r.legs[0].kind, RouteLegKind::Sea);
        assert_eq!(r.legs[1].kind, RouteLegKind::Ground);
        assert!(r.transition.is_some());
        assert!(!r.amphibious);

        // [S1:S3-01] Out-of-bounds wade_chain cell must fail closed with NoPath.
        let mut bad_shoreline = shoreline.clone();
        for chain in &mut bad_shoreline.wade_chains {
            chain.push(grid.dim() * grid.dim() + 5);
        }
        assert_eq!(
            route_boat_to_land(
                &grid,
                &boat_field,
                &foot_field,
                &bad_shoreline,
                &boat,
                &foot,
                None,
                &forb,
                Vec2::new(110.0, 62.0),
            ),
            Err(RouteFailure::NoPath)
        );
    }

    #[test]
    fn winner_slot_roundtrip_and_air_field_dod_detour() {
        for slot in [
            WinnerSlot::Ground(MoverKind::Foot),
            WinnerSlot::Ground(MoverKind::Tank),
            WinnerSlot::Sea,
            WinnerSlot::Air,
            WinnerSlot::Amphib(MoverKind::ApcTracked),
            WinnerSlot::BoatFoot,
            WinnerSlot::None,
        ] {
            assert_eq!(WinnerSlot::from_u8(slot.to_u8()), slot);
        }

        let hm = flat_ground(128.0, None);
        let grid = Arc::new(NavGrid::build(&hm, None, None, 8.0).expect("grid"));
        let dim = grid.dim();
        let mut forb = vec![false; dim * dim];
        // Enemy DOD bar across x=64..72, y=16..112.
        for iy in 2..14 {
            forforb_set(&mut forb, dim, 8, iy);
        }
        let mut heli = test_profile(MoverKind::Heli, 1.0, 20.0);
        heli.air_mps = 50.0;
        heli.disembark_s = 15.0;
        heli.lz_radius_m = 10.0;
        heli.lz_max_grade_deg = 12.0;

        let mut lz_mask = grid.compute_lz_mask(None, heli.lz_radius_m, heli.lz_max_grade_deg);
        let blocked_lz_goal = Vec2::new(100.0, 100.0);
        let (bx, by) = grid.world_to_cell(blocked_lz_goal).unwrap();
        lz_mask[by * dim + bx] = false;

        let air = solve_air_field(
            &grid,
            &heli,
            &[Source { at: Vec2::new(-50.0, 60.0), radius_m: 0.0, start_s: 20.0, weight: 1.0 }],
            &forb,
            &lz_mask,
            300.0,
        );
        assert!(!air.all_starts_blocked);
        let ok_route = air.route_to(Vec2::new(100.0, 60.0)).expect("detour air route");
        assert_eq!(ok_route.legs.len(), 1);
        assert_eq!(ok_route.legs[0].kind, RouteLegKind::Air);
        assert_eq!(air.route_to(blocked_lz_goal), Err(RouteFailure::GoalBlocked));

        let mut merged = MergedField::empty(dim, grid.cell_m());
        merged.merge_air(&air);
        assert_eq!(merged.winner_slot_at(Vec2::new(100.0, 60.0)), WinnerSlot::Air);
        assert_eq!(merged.winner_slot_at(blocked_lz_goal), WinnerSlot::None);
    }

    fn forforb_set(forb: &mut [bool], dim: usize, ix: usize, iy: usize) {
        forb[iy * dim + ix] = true;
    }
}
