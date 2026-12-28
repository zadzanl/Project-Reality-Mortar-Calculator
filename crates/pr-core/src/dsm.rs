//! Sparse 2.5D Digital Surface Model (DSM) grid for man-made PR:BF2 structures.
//!
//! Coordinates follow `pr-core`'s canonical map frame: origin `(0, 0)` at top-left
//! (north-west), `+X` east, `+Y` south, heights stored as quantized metres AGL
//! above bare terrain (`0` = no structure).

use std::fmt;

use crate::Vec2;

/// Edge length of one sparse DSM tile in grid cells.
pub const DSM_TILE_DIM: usize = 32;

/// Number of cells per sparse DSM tile (`32 * 32`).
pub const DSM_TILE_CELLS: usize = DSM_TILE_DIM * DSM_TILE_DIM;

/// Largest supported DSM edge length in cells (`4096` covers a 4 km map at 1 m).
pub const MAX_DSM_GRID: u16 = 4096;

/// Maximum non-empty tiles in a [`MAX_DSM_GRID`] DSM (`128 * 128`).
pub const MAX_DSM_TILES: usize =
    (MAX_DSM_GRID as usize / DSM_TILE_DIM) * (MAX_DSM_GRID as usize / DSM_TILE_DIM);

/// Validation error returned when constructing a [`DsmGrid`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DsmError {
    InvalidGridSize(u16),
    InvalidCellSize,
    InvalidHeightStep,
    TooManyTiles(usize),
    TileOutOfBounds { tx: u16, ty: u16, tiles_per_edge: u16 },
    UnsortedOrDuplicateTile { tx: u16, ty: u16 },
}

impl fmt::Display for DsmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidGridSize(size) => {
                write!(f, "DSM grid size {size} out of range 1..={MAX_DSM_GRID}")
            }
            Self::InvalidCellSize => write!(f, "DSM cell size must be finite and positive"),
            Self::InvalidHeightStep => write!(f, "DSM height step must be finite and positive"),
            Self::TooManyTiles(count) => write!(f, "DSM tile count {count} exceeds grid capacity"),
            Self::TileOutOfBounds {
                tx,
                ty,
                tiles_per_edge,
            } => write!(
                f,
                "DSM tile ({tx}, {ty}) out of bounds for {tiles_per_edge}x{tiles_per_edge} tiles"
            ),
            Self::UnsortedOrDuplicateTile { tx, ty } => {
                write!(f, "DSM tile ({tx}, {ty}) is unsorted or duplicated")
            }
        }
    }
}

impl std::error::Error for DsmError {}

/// One non-empty `32x32` tile of quantized AGL heights (`ly * 32 + lx`, row 0 north).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DsmTile {
    pub tx: u16,
    pub ty: u16,
    pub heights: Box<[u8; DSM_TILE_CELLS]>,
}

/// One occupied DSM cell crossed by a 2D ray segment during DDA traversal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DsmCellSpan {
    /// World position of the cell center in `pr-core` NW-origin metres.
    pub cell_center: Vec2,
    /// Distance from segment start where the ray enters this cell (m).
    pub entry_dist_m: f64,
    /// Distance from segment start where the ray exits this cell (m).
    pub exit_dist_m: f64,
    /// Structure height above bare terrain in this cell (m AGL, always `> 0.0`).
    pub agl_m: f64,
}

/// Sparse `32x32`-tiled building/structure height grid in canonical NW-origin metres.
#[derive(Debug, Clone, PartialEq)]
pub struct DsmGrid {
    grid_size: u16,
    cell_size_m: f64,
    height_step_m: f64,
    tiles_per_edge: u16,
    /// Dense `tiles_per_edge^2` lookup table: `0` = empty, `k > 0` -> tile `k - 1`.
    tile_index: Vec<u16>,
    /// Canonical `(ty, tx)` ascending coordinates for each stored tile.
    tile_coords: Vec<(u16, u16)>,
    /// Flat contiguous `tile_count * DSM_TILE_CELLS` bytes (`ly * 32 + lx`).
    tile_data: Vec<u8>,
}

impl DsmGrid {
    /// Construct a validated [`DsmGrid`] from tiles sorted strictly ascending by `(ty, tx)`.
    pub fn new(
        grid_size: u16,
        cell_size_m: f64,
        height_step_m: f64,
        tiles: Vec<DsmTile>,
    ) -> Result<Self, DsmError> {
        if grid_size == 0 || grid_size > MAX_DSM_GRID {
            return Err(DsmError::InvalidGridSize(grid_size));
        }
        if !cell_size_m.is_finite() || cell_size_m <= 0.0 {
            return Err(DsmError::InvalidCellSize);
        }
        if !height_step_m.is_finite() || height_step_m <= 0.0 {
            return Err(DsmError::InvalidHeightStep);
        }
        let tiles_per_edge = grid_size.div_ceil(DSM_TILE_DIM as u16);
        let max_tiles = usize::from(tiles_per_edge) * usize::from(tiles_per_edge);
        if tiles.len() > max_tiles || tiles.len() >= usize::from(u16::MAX) {
            return Err(DsmError::TooManyTiles(tiles.len()));
        }

        let mut tile_index = vec![0u16; max_tiles];
        let mut tile_coords = Vec::with_capacity(tiles.len());
        let mut tile_data = Vec::with_capacity(tiles.len() * DSM_TILE_CELLS);
        let mut prev_key: Option<(u16, u16)> = None;

        for (i, tile) in tiles.into_iter().enumerate() {
            if tile.tx >= tiles_per_edge || tile.ty >= tiles_per_edge {
                return Err(DsmError::TileOutOfBounds {
                    tx: tile.tx,
                    ty: tile.ty,
                    tiles_per_edge,
                });
            }
            let key = (tile.ty, tile.tx);
            if prev_key.is_some_and(|prev| key <= prev) {
                return Err(DsmError::UnsortedOrDuplicateTile {
                    tx: tile.tx,
                    ty: tile.ty,
                });
            }
            prev_key = Some(key);

            let table_slot = usize::from(tile.ty) * usize::from(tiles_per_edge) + usize::from(tile.tx);
            tile_index[table_slot] = (i + 1) as u16;
            tile_coords.push(key);
            tile_data.extend_from_slice(tile.heights.as_slice());
        }

        Ok(Self {
            grid_size,
            cell_size_m,
            height_step_m,
            tiles_per_edge,
            tile_index,
            tile_coords,
            tile_data,
        })
    }

    pub const fn grid_size(&self) -> u16 {
        self.grid_size
    }

    pub const fn cell_size_m(&self) -> f64 {
        self.cell_size_m
    }

    pub const fn height_step_m(&self) -> f64 {
        self.height_step_m
    }

    pub fn map_extent_m(&self) -> f64 {
        f64::from(self.grid_size) * self.cell_size_m
    }

    pub const fn tiles_per_edge(&self) -> u16 {
        self.tiles_per_edge
    }

    pub fn tile_count(&self) -> usize {
        self.tile_coords.len()
    }

    /// Canonical `(ty, tx)` ascending coordinates of all stored non-empty tiles.
    pub fn tile_coords(&self) -> &[(u16, u16)] {
        &self.tile_coords
    }

    /// Quantized `32x32` cell heights for tile `idx` (`ly * 32 + lx`).
    pub fn tile_heights(&self, idx: usize) -> Option<&[u8]> {
        let start = idx.checked_mul(DSM_TILE_CELLS)?;
        let end = start.checked_add(DSM_TILE_CELLS)?;
        self.tile_data.get(start..end)
    }

    /// Raw quantized height byte at grid cell `(ix, iy)` (`0` when empty or out of bounds).
    #[inline]
    pub fn raw_at_cell(&self, ix: usize, iy: usize) -> u8 {
        let gs = usize::from(self.grid_size);
        if ix >= gs || iy >= gs {
            return 0;
        }
        let tx = ix / DSM_TILE_DIM;
        let ty = iy / DSM_TILE_DIM;
        let slot = self.tile_index[ty * usize::from(self.tiles_per_edge) + tx];
        if slot == 0 {
            return 0;
        }
        let lx = ix % DSM_TILE_DIM;
        let ly = iy % DSM_TILE_DIM;
        self.tile_data[usize::from(slot - 1) * DSM_TILE_CELLS + ly * DSM_TILE_DIM + lx]
    }

    /// Structure height above bare terrain at world position `(x, y)` in metres AGL.
    ///
    /// Returns `0.0` for non-finite coordinates, positions outside `[0, map_extent_m]`,
    /// or empty cells.
    pub fn height_agl_at(&self, x: f64, y: f64) -> f64 {
        if !x.is_finite() || !y.is_finite() {
            return 0.0;
        }
        let extent = self.map_extent_m();
        if x < 0.0 || y < 0.0 || x > extent || y > extent {
            return 0.0;
        }
        let gs = usize::from(self.grid_size);
        let ix = ((x / self.cell_size_m).floor() as usize).min(gs - 1);
        let iy = ((y / self.cell_size_m).floor() as usize).min(gs - 1);
        f64::from(self.raw_at_cell(ix, iy)) * self.height_step_m
    }

    /// Outdoor structure collision query at `(x, y)` for future pathfinding.
    pub fn is_blocked_at(&self, x: f64, y: f64, min_height_m: f64) -> bool {
        let h = self.height_agl_at(x, y);
        if !min_height_m.is_finite() || min_height_m <= 0.0 {
            h > 0.0
        } else {
            h >= min_height_m
        }
    }

    /// Traverse every occupied cell intersected by the 2D segment `from -> to`
    /// using slab-clipped Amanatides-Woo DDA in monotonically increasing distance order.
    ///
    /// Adapted from Amanatides & Woo (1987), *"A Fast Voxel Traversal Algorithm for Ray Tracing"*,
    /// with 2D slab AABB clipping against `[0, map_extent_m]^2` and a hard step ceiling.
    pub fn visit_segment_cells(&self, from: Vec2, to: Vec2, mut f: impl FnMut(DsmCellSpan)) {
        if !from.x.is_finite()
            || !from.y.is_finite()
            || !to.x.is_finite()
            || !to.y.is_finite()
        {
            return;
        }
        let dx = to.x - from.x;
        let dy = to.y - from.y;
        let dist = dx.hypot(dy);
        if !dist.is_finite() || dist <= 0.0 {
            return;
        }

        let extent = self.map_extent_m();
        let Some((t_enter, t_exit)) = clip_segment_aabb(from.x, from.y, dx, dy, extent) else {
            return;
        };
        let s_start = t_enter * dist;
        let s_end = t_exit * dist;
        if s_end <= s_start {
            return;
        }

        let gs = usize::from(self.grid_size);
        let gs_i = gs as isize;
        let cell_m = self.cell_size_m;

        let start_x = (from.x + dx * t_enter).clamp(0.0, extent);
        let start_y = (from.y + dy * t_enter).clamp(0.0, extent);
        let gx = start_x / cell_m;
        let gy = start_y / cell_m;

        let mut ix = initial_cell_index(gx, dx, gs_i);
        let mut iy = initial_cell_index(gy, dy, gs_i);

        let dir_x = dx / dist;
        let dir_y = dy / dist;

        let (step_x, mut t_max_x, t_delta_x) = dda_axis(start_x, dir_x, ix, cell_m, s_start);
        let (step_y, mut t_max_y, t_delta_y) = dda_axis(start_y, dir_y, iy, cell_m, s_start);

        let max_steps = 2 * gs + 4;
        let mut s_curr = s_start;

        for _ in 0..max_steps {
            if ix < 0 || iy < 0 || ix >= gs_i || iy >= gs_i {
                break;
            }
            let next_s = t_max_x.min(t_max_y);
            let s_out = next_s.min(s_end).max(s_curr);

            let raw = self.raw_at_cell(ix as usize, iy as usize);
            if raw > 0 {
                f(DsmCellSpan {
                    cell_center: Vec2::new((ix as f64 + 0.5) * cell_m, (iy as f64 + 0.5) * cell_m),
                    entry_dist_m: s_curr,
                    exit_dist_m: s_out,
                    agl_m: f64::from(raw) * self.height_step_m,
                });
            }

            if next_s >= s_end {
                break;
            }
            s_curr = next_s;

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
    }
}

fn clip_segment_aabb(ox: f64, oy: f64, dx: f64, dy: f64, extent: f64) -> Option<(f64, f64)> {
    let mut t_enter = 0.0_f64;
    let mut t_exit = 1.0_f64;

    for (o, d) in [(ox, dx), (oy, dy)] {
        if d == 0.0 {
            if o < 0.0 || o > extent {
                return None;
            }
        } else {
            let t0 = -o / d;
            let t1 = (extent - o) / d;
            let (t_lo, t_hi) = if t0 <= t1 { (t0, t1) } else { (t1, t0) };
            t_enter = t_enter.max(t_lo);
            t_exit = t_exit.min(t_hi);
            if t_enter > t_exit {
                return None;
            }
        }
    }

    Some((t_enter, t_exit))
}

/// Choose the initial cell along one axis, stepping inward when starting
/// directly on a gridline while moving in the negative direction.
fn initial_cell_index(grid_pos: f64, delta: f64, gs: isize) -> isize {
    let floored = grid_pos.floor();
    let idx = if delta < 0.0 && grid_pos == floored && floored > 0.0 {
        (floored as isize) - 1
    } else {
        floored as isize
    };
    idx.clamp(0, gs - 1)
}

fn dda_axis(start: f64, dir: f64, idx: isize, cell_m: f64, s_start: f64) -> (isize, f64, f64) {
    if dir > 0.0 {
        let next_boundary = (idx + 1) as f64 * cell_m;
        let t_max = s_start + ((next_boundary - start) / dir).max(0.0);
        (1, t_max, cell_m / dir)
    } else if dir < 0.0 {
        let next_boundary = idx as f64 * cell_m;
        let t_max = s_start + ((next_boundary - start) / dir).max(0.0);
        (-1, t_max, -cell_m / dir)
    } else {
        (0, f64::INFINITY, f64::INFINITY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile_with_cells(tx: u16, ty: u16, cells: &[(usize, usize, u8)]) -> DsmTile {
        let mut heights = Box::new([0u8; DSM_TILE_CELLS]);
        for &(lx, ly, val) in cells {
            heights[ly * DSM_TILE_DIM + lx] = val;
        }
        DsmTile { tx, ty, heights }
    }

    #[test]
    fn validates_constructor_invariants() {
        assert_eq!(
            DsmGrid::new(0, 1.0, 0.5, vec![]),
            Err(DsmError::InvalidGridSize(0))
        );
        assert_eq!(
            DsmGrid::new(4097, 1.0, 0.5, vec![]),
            Err(DsmError::InvalidGridSize(4097))
        );
        assert_eq!(
            DsmGrid::new(64, 0.0, 0.5, vec![]),
            Err(DsmError::InvalidCellSize)
        );
        assert_eq!(
            DsmGrid::new(64, f64::NAN, 0.5, vec![]),
            Err(DsmError::InvalidCellSize)
        );
        assert_eq!(
            DsmGrid::new(64, 1.0, -0.5, vec![]),
            Err(DsmError::InvalidHeightStep)
        );
        assert_eq!(
            DsmGrid::new(64, 1.0, 0.5, vec![tile_with_cells(2, 0, &[(0, 0, 10)])]),
            Err(DsmError::TileOutOfBounds {
                tx: 2,
                ty: 0,
                tiles_per_edge: 2
            })
        );
        // Unsorted (ty, tx) order rejected.
        assert_eq!(
            DsmGrid::new(
                64,
                1.0,
                0.5,
                vec![
                    tile_with_cells(0, 1, &[(0, 0, 10)]),
                    tile_with_cells(1, 0, &[(0, 0, 10)]),
                ]
            ),
            Err(DsmError::UnsortedOrDuplicateTile { tx: 1, ty: 0 })
        );
        // Duplicate tile rejected.
        assert_eq!(
            DsmGrid::new(
                64,
                1.0,
                0.5,
                vec![
                    tile_with_cells(0, 0, &[(0, 0, 10)]),
                    tile_with_cells(0, 0, &[(1, 1, 10)]),
                ]
            ),
            Err(DsmError::UnsortedOrDuplicateTile { tx: 0, ty: 0 })
        );
    }

    #[test]
    fn nw_origin_lookup_and_border_clamping() {
        // Place an L-shaped marker at NW cell (1, 2) and SE corner cell (63, 63).
        let grid = DsmGrid::new(
            64,
            1.0,
            0.5,
            vec![
                tile_with_cells(0, 0, &[(1, 2, 20)]),   // 10.0 m AGL at x=[1,2), y=[2,3)
                tile_with_cells(1, 1, &[(31, 31, 12)]), // 6.0 m AGL at x=[63,64], y=[63,64]
            ],
        )
        .expect("valid grid");

        assert_eq!(grid.height_agl_at(1.5, 2.5), 10.0);
        assert_eq!(grid.height_agl_at(2.5, 1.5), 0.0); // asymmetric check
        assert_eq!(grid.height_agl_at(64.0, 64.0), 6.0); // inclusive SE border
        assert_eq!(grid.height_agl_at(-0.01, 2.5), 0.0);
        assert_eq!(grid.height_agl_at(64.01, 63.5), 0.0);
        assert_eq!(grid.height_agl_at(f64::NAN, 2.5), 0.0);
        assert!(grid.is_blocked_at(1.5, 2.5, 1.5));
        assert!(!grid.is_blocked_at(1.5, 2.5, 12.0));
        assert!(!grid.is_blocked_at(10.0, 10.0, 1.5));
    }

    #[test]
    fn dda_visits_thin_wall_and_handles_degenerate_border_and_oob_rays() {
        let grid = DsmGrid::new(
            64,
            1.0,
            0.5,
            vec![tile_with_cells(0, 0, &[(10, 5, 24), (10, 6, 24)])], // 12.0 m wall at x=10
        )
        .expect("valid grid");

        // Axis-aligned ray east through x=10, y=5.5
        let mut spans = Vec::new();
        grid.visit_segment_cells(Vec2::new(0.0, 5.5), Vec2::new(20.0, 5.5), |s| spans.push(s));
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].cell_center, Vec2::new(10.5, 5.5));
        assert!((spans[0].entry_dist_m - 10.0).abs() < 1e-9);
        assert!((spans[0].exit_dist_m - 11.0).abs() < 1e-9);
        assert_eq!(spans[0].agl_m, 12.0);

        // Ray starting on east border x=64 heading west through wall
        let mut west = Vec::new();
        grid.visit_segment_cells(Vec2::new(64.0, 5.5), Vec2::new(0.0, 5.5), |s| west.push(s));
        assert_eq!(west.len(), 1);
        assert_eq!(west[0].cell_center, Vec2::new(10.5, 5.5));
        assert!((west[0].entry_dist_m - 53.0).abs() < 1e-9);
        assert!((west[0].exit_dist_m - 54.0).abs() < 1e-9);

        // Far out-of-bounds ray clipping cleanly into the grid
        let mut oob = Vec::new();
        grid.visit_segment_cells(Vec2::new(-1e9, 5.5), Vec2::new(1e9, 5.5), |s| oob.push(s));
        assert_eq!(oob.len(), 1);
        assert_eq!(oob[0].cell_center, Vec2::new(10.5, 5.5));

        // Degenerate / non-finite / missing rays terminate immediately with 0 spans
        let mut empty = Vec::new();
        grid.visit_segment_cells(Vec2::new(10.5, 5.5), Vec2::new(10.5, 5.5), |s| empty.push(s));
        grid.visit_segment_cells(Vec2::new(f64::NAN, 5.5), Vec2::new(20.0, 5.5), |s| empty.push(s));
        grid.visit_segment_cells(Vec2::new(-50.0, -50.0), Vec2::new(-10.0, -10.0), |s| empty.push(s));
        assert!(empty.is_empty());
    }
}
