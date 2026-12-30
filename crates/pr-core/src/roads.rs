//! Sparse tiled road-class grid for PR:BF2 ground-movement speed/routing queries.
//!
//! Coordinates follow `pr-core`'s canonical map frame: origin `(0, 0)` at top-left
//! (north-west), `+X` east, `+Y` south, road class stored as a validated `u8`
//! matching [`RoadClass`] (`0` = off-road / no road).

use std::fmt;

/// Edge length of one sparse road tile in grid cells.
pub const ROAD_TILE_DIM: usize = 32;

/// Number of cells per sparse road tile (`32 * 32`).
pub const ROAD_TILE_CELLS: usize = ROAD_TILE_DIM * ROAD_TILE_DIM;

/// Largest supported road-grid edge length in cells (`4096` covers an 8 km map at 2 m).
pub const MAX_ROAD_GRID: u16 = 4096;

/// Maximum non-empty tiles in a [`MAX_ROAD_GRID`] road grid (`128 * 128`).
pub const MAX_ROAD_TILES: usize =
    (MAX_ROAD_GRID as usize / ROAD_TILE_DIM) * (MAX_ROAD_GRID as usize / ROAD_TILE_DIM);

/// Surface/road class stored per cell in a [`RoadGrid`].
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum RoadClass {
    None = 0,
    Dirt = 1,
    Paved = 2,
    Bridge = 3,
}

impl RoadClass {
    /// Convert a raw byte into a [`RoadClass`], returning `None` for values outside `0..=3`.
    pub const fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::None),
            1 => Some(Self::Dirt),
            2 => Some(Self::Paved),
            3 => Some(Self::Bridge),
            _ => None,
        }
    }
}

/// Validation error returned when constructing a [`RoadGrid`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoadError {
    InvalidGridSize(u16),
    InvalidCellSize,
    TooManyTiles(usize),
    TileOutOfBounds {
        tx: u16,
        ty: u16,
        tiles_per_edge: u16,
    },
    UnsortedOrDuplicateTile {
        tx: u16,
        ty: u16,
    },
    InvalidRoadClass {
        tx: u16,
        ty: u16,
        lx: usize,
        ly: usize,
        value: u8,
    },
}

impl fmt::Display for RoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidGridSize(size) => {
                write!(f, "road grid size {size} out of range 1..={MAX_ROAD_GRID}")
            }
            Self::InvalidCellSize => write!(f, "road cell size must be finite and positive"),
            Self::TooManyTiles(count) => {
                write!(f, "road tile count {count} exceeds grid capacity")
            }
            Self::TileOutOfBounds {
                tx,
                ty,
                tiles_per_edge,
            } => write!(
                f,
                "road tile ({tx}, {ty}) out of bounds for {tiles_per_edge}x{tiles_per_edge} tiles"
            ),
            Self::UnsortedOrDuplicateTile { tx, ty } => {
                write!(f, "road tile ({tx}, {ty}) is unsorted or duplicated")
            }
            Self::InvalidRoadClass {
                tx,
                ty,
                lx,
                ly,
                value,
            } => write!(
                f,
                "road tile ({tx}, {ty}) cell ({lx}, {ly}) has invalid road class {value} (expected 0..=3)"
            ),
        }
    }
}

impl std::error::Error for RoadError {}

/// One non-empty `32x32` tile of [`RoadClass`] bytes (`ly * 32 + lx`, row 0 north).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoadTile {
    pub tx: u16,
    pub ty: u16,
    pub classes: Box<[u8; ROAD_TILE_CELLS]>,
}

/// Sparse `32x32`-tiled road-class grid in canonical NW-origin metres.
#[derive(Debug, Clone, PartialEq)]
pub struct RoadGrid {
    grid_size: u16,
    cell_size_m: f64,
    tiles_per_edge: u16,
    /// Dense `tiles_per_edge^2` lookup table: `0` = empty, `k > 0` -> tile `k - 1`.
    tile_index: Vec<u16>,
    /// Canonical `(ty, tx)` ascending coordinates for each stored tile.
    tile_coords: Vec<(u16, u16)>,
    /// Flat contiguous `tile_count * ROAD_TILE_CELLS` bytes (`ly * 32 + lx`).
    tile_data: Vec<u8>,
}

impl RoadGrid {
    /// Construct a validated [`RoadGrid`] from tiles sorted strictly ascending by `(ty, tx)`.
    pub fn new(
        grid_size: u16,
        cell_size_m: f64,
        tiles: Vec<RoadTile>,
    ) -> Result<Self, RoadError> {
        if grid_size == 0 || grid_size > MAX_ROAD_GRID {
            return Err(RoadError::InvalidGridSize(grid_size));
        }
        if !cell_size_m.is_finite() || cell_size_m <= 0.0 {
            return Err(RoadError::InvalidCellSize);
        }
        let tiles_per_edge = grid_size.div_ceil(ROAD_TILE_DIM as u16);
        let max_tiles = usize::from(tiles_per_edge)
            .checked_mul(usize::from(tiles_per_edge))
            .ok_or(RoadError::TooManyTiles(tiles.len()))?;
        if tiles.len() > max_tiles || tiles.len() >= usize::from(u16::MAX) {
            return Err(RoadError::TooManyTiles(tiles.len()));
        }
        let data_len = tiles
            .len()
            .checked_mul(ROAD_TILE_CELLS)
            .ok_or(RoadError::TooManyTiles(tiles.len()))?;

        let mut tile_index = vec![0u16; max_tiles];
        let mut tile_coords = Vec::with_capacity(tiles.len());
        let mut tile_data = Vec::with_capacity(data_len);
        let mut prev_key: Option<(u16, u16)> = None;

        for (i, tile) in tiles.into_iter().enumerate() {
            if tile.tx >= tiles_per_edge || tile.ty >= tiles_per_edge {
                return Err(RoadError::TileOutOfBounds {
                    tx: tile.tx,
                    ty: tile.ty,
                    tiles_per_edge,
                });
            }
            let key = (tile.ty, tile.tx);
            if prev_key.is_some_and(|prev| key <= prev) {
                return Err(RoadError::UnsortedOrDuplicateTile {
                    tx: tile.tx,
                    ty: tile.ty,
                });
            }
            prev_key = Some(key);

            for (cell_idx, &value) in tile.classes.iter().enumerate() {
                if RoadClass::from_u8(value).is_none() {
                    return Err(RoadError::InvalidRoadClass {
                        tx: tile.tx,
                        ty: tile.ty,
                        lx: cell_idx % ROAD_TILE_DIM,
                        ly: cell_idx / ROAD_TILE_DIM,
                        value,
                    });
                }
            }

            let table_slot =
                usize::from(tile.ty) * usize::from(tiles_per_edge) + usize::from(tile.tx);
            tile_index[table_slot] = (i + 1) as u16;
            tile_coords.push(key);
            tile_data.extend_from_slice(tile.classes.as_slice());
        }

        Ok(Self {
            grid_size,
            cell_size_m,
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

    /// Validated `32x32` road-class bytes for tile `idx` (`ly * 32 + lx`).
    pub fn tile_classes(&self, idx: usize) -> Option<&[u8]> {
        let start = idx.checked_mul(ROAD_TILE_CELLS)?;
        let end = start.checked_add(ROAD_TILE_CELLS)?;
        self.tile_data.get(start..end)
    }

    /// Raw road-class byte at grid cell `(ix, iy)` (`0` when empty or out of bounds).
    #[inline]
    pub fn raw_at_cell(&self, ix: usize, iy: usize) -> u8 {
        let gs = usize::from(self.grid_size);
        if ix >= gs || iy >= gs {
            return 0;
        }
        let tx = ix / ROAD_TILE_DIM;
        let ty = iy / ROAD_TILE_DIM;
        let slot = self.tile_index[ty * usize::from(self.tiles_per_edge) + tx];
        if slot == 0 {
            return 0;
        }
        let lx = ix % ROAD_TILE_DIM;
        let ly = iy % ROAD_TILE_DIM;
        self.tile_data[usize::from(slot - 1) * ROAD_TILE_CELLS + ly * ROAD_TILE_DIM + lx]
    }

    /// Road class at world position `(x, y)` in canonical NW-origin metres.
    ///
    /// Returns [`RoadClass::None`] for non-finite coordinates, positions outside
    /// `[0, map_extent_m]`, or empty cells. The inclusive south-east border is
    /// clamped to cell `grid_size - 1`.
    pub fn class_at(&self, x: f64, y: f64) -> RoadClass {
        if !x.is_finite() || !y.is_finite() {
            return RoadClass::None;
        }
        let extent = self.map_extent_m();
        if x < 0.0 || y < 0.0 || x > extent || y > extent {
            return RoadClass::None;
        }
        let gs = usize::from(self.grid_size);
        let ix = ((x / self.cell_size_m).floor() as usize).min(gs - 1);
        let iy = ((y / self.cell_size_m).floor() as usize).min(gs - 1);
        RoadClass::from_u8(self.raw_at_cell(ix, iy)).unwrap_or(RoadClass::None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tile_with_cells(tx: u16, ty: u16, cells: &[(usize, usize, u8)]) -> RoadTile {
        let mut classes = Box::new([0u8; ROAD_TILE_CELLS]);
        for &(lx, ly, val) in cells {
            classes[ly * ROAD_TILE_DIM + lx] = val;
        }
        RoadTile { tx, ty, classes }
    }

    #[test]
    fn road_class_from_u8_validates_range() {
        assert_eq!(RoadClass::from_u8(0), Some(RoadClass::None));
        assert_eq!(RoadClass::from_u8(1), Some(RoadClass::Dirt));
        assert_eq!(RoadClass::from_u8(2), Some(RoadClass::Paved));
        assert_eq!(RoadClass::from_u8(3), Some(RoadClass::Bridge));
        assert_eq!(RoadClass::from_u8(4), None);
        assert_eq!(RoadClass::from_u8(255), None);
        assert!(RoadClass::None < RoadClass::Dirt);
        assert!(RoadClass::Dirt < RoadClass::Paved);
        assert!(RoadClass::Paved < RoadClass::Bridge);
    }

    #[test]
    fn validates_constructor_invariants() {
        assert_eq!(
            RoadGrid::new(0, 2.0, vec![]),
            Err(RoadError::InvalidGridSize(0))
        );
        assert_eq!(
            RoadGrid::new(4097, 2.0, vec![]),
            Err(RoadError::InvalidGridSize(4097))
        );
        assert_eq!(
            RoadGrid::new(64, 0.0, vec![]),
            Err(RoadError::InvalidCellSize)
        );
        assert_eq!(
            RoadGrid::new(64, -1.0, vec![]),
            Err(RoadError::InvalidCellSize)
        );
        assert_eq!(
            RoadGrid::new(64, f64::NAN, vec![]),
            Err(RoadError::InvalidCellSize)
        );
        assert_eq!(
            RoadGrid::new(64, f64::INFINITY, vec![]),
            Err(RoadError::InvalidCellSize)
        );
        assert_eq!(
            RoadGrid::new(64, f64::NEG_INFINITY, vec![]),
            Err(RoadError::InvalidCellSize)
        );
        assert_eq!(
            RoadGrid::new(
                32,
                2.0,
                vec![
                    tile_with_cells(0, 0, &[(0, 0, 1)]),
                    tile_with_cells(0, 0, &[(1, 1, 2)]),
                ]
            ),
            Err(RoadError::TooManyTiles(2))
        );
        assert_eq!(
            RoadGrid::new(64, 2.0, vec![tile_with_cells(2, 0, &[(0, 0, 1)])]),
            Err(RoadError::TileOutOfBounds {
                tx: 2,
                ty: 0,
                tiles_per_edge: 2
            })
        );
        // Unsorted (ty, tx) order rejected.
        assert_eq!(
            RoadGrid::new(
                64,
                2.0,
                vec![
                    tile_with_cells(0, 1, &[(0, 0, 1)]),
                    tile_with_cells(1, 0, &[(0, 0, 2)]),
                ]
            ),
            Err(RoadError::UnsortedOrDuplicateTile { tx: 1, ty: 0 })
        );
        // Duplicate tile rejected.
        assert_eq!(
            RoadGrid::new(
                64,
                2.0,
                vec![
                    tile_with_cells(0, 0, &[(0, 0, 1)]),
                    tile_with_cells(0, 0, &[(1, 1, 2)]),
                ]
            ),
            Err(RoadError::UnsortedOrDuplicateTile { tx: 0, ty: 0 })
        );
        // Invalid class byte 4 reports exact tile and local cell coordinates.
        assert_eq!(
            RoadGrid::new(64, 2.0, vec![tile_with_cells(1, 0, &[(7, 3, 4)])]),
            Err(RoadError::InvalidRoadClass {
                tx: 1,
                ty: 0,
                lx: 7,
                ly: 3,
                value: 4
            })
        );
        // Invalid class byte 255 reports exact tile and local cell coordinates.
        assert_eq!(
            RoadGrid::new(64, 2.0, vec![tile_with_cells(0, 1, &[(31, 31, 255)])]),
            Err(RoadError::InvalidRoadClass {
                tx: 0,
                ty: 1,
                lx: 31,
                ly: 31,
                value: 255
            })
        );
    }

    #[test]
    fn empty_grid_is_valid_and_returns_none() {
        let grid = RoadGrid::new(33, 2.0, vec![]).expect("empty grid should succeed");
        assert_eq!(grid.grid_size(), 33);
        assert_eq!(grid.cell_size_m(), 2.0);
        assert_eq!(grid.map_extent_m(), 66.0);
        assert_eq!(grid.tiles_per_edge(), 2);
        assert_eq!(grid.tile_count(), 0);
        assert!(grid.tile_coords().is_empty());
        assert_eq!(grid.tile_classes(0), None);
        assert_eq!(grid.tile_classes(usize::MAX), None);
        assert_eq!(grid.raw_at_cell(0, 0), 0);
        assert_eq!(grid.class_at(10.0, 10.0), RoadClass::None);
    }

    #[test]
    fn nw_origin_lookup_scaling_border_clamping_and_tile_access() {
        let grid = RoadGrid::new(
            64,
            2.0,
            vec![
                tile_with_cells(0, 0, &[(1, 2, RoadClass::Dirt as u8)]), // x=[2,4), y=[4,6)
                tile_with_cells(
                    1,
                    1,
                    &[
                        (30, 31, RoadClass::Paved as u8),  // cell (62, 63)
                        (31, 31, RoadClass::Bridge as u8), // cell (63, 63)
                    ],
                ),
            ],
        )
        .expect("valid grid");

        assert_eq!(grid.map_extent_m(), 128.0);
        assert_eq!(grid.tile_count(), 2);
        assert_eq!(grid.tile_coords(), &[(0, 0), (1, 1)]);

        // NW-origin asymmetry with 2.0 m cells.
        assert_eq!(grid.class_at(3.0, 5.0), RoadClass::Dirt);
        assert_eq!(grid.class_at(5.0, 3.0), RoadClass::None);
        assert_eq!(grid.raw_at_cell(1, 2), RoadClass::Dirt as u8);
        assert_eq!(grid.raw_at_cell(2, 1), 0);

        // Inclusive SE border clamps to cell (63, 63).
        assert_eq!(grid.class_at(125.0, 127.0), RoadClass::Paved);
        assert_eq!(grid.class_at(128.0, 128.0), RoadClass::Bridge);
        assert_eq!(grid.raw_at_cell(64, 63), 0);
        assert_eq!(grid.raw_at_cell(63, 64), 0);

        // Out-of-bounds and non-finite coordinates return RoadClass::None.
        assert_eq!(grid.class_at(-0.01, 5.0), RoadClass::None);
        assert_eq!(grid.class_at(3.0, -0.01), RoadClass::None);
        assert_eq!(grid.class_at(128.01, 127.0), RoadClass::None);
        assert_eq!(grid.class_at(127.0, 128.01), RoadClass::None);
        assert_eq!(grid.class_at(f64::NAN, 5.0), RoadClass::None);
        assert_eq!(grid.class_at(3.0, f64::INFINITY), RoadClass::None);
        assert_eq!(grid.class_at(f64::NEG_INFINITY, 5.0), RoadClass::None);

        // Tile slice lookup and overflow safety.
        let t0 = grid.tile_classes(0).expect("tile 0 exists");
        assert_eq!(t0.len(), ROAD_TILE_CELLS);
        assert_eq!(t0[2 * ROAD_TILE_DIM + 1], RoadClass::Dirt as u8);
        assert_eq!(t0[ROAD_TILE_DIM + 2], 0);
        assert_eq!(grid.tile_classes(2), None);
        assert_eq!(grid.tile_classes(usize::MAX), None);
    }

    #[test]
    fn road_error_display_is_descriptive() {
        assert!(RoadError::InvalidGridSize(0).to_string().contains("0"));
        assert!(RoadError::InvalidCellSize.to_string().contains("cell size"));
        assert!(RoadError::TooManyTiles(9).to_string().contains("9"));
        assert!(RoadError::TileOutOfBounds {
            tx: 2,
            ty: 1,
            tiles_per_edge: 2
        }
        .to_string()
        .contains("(2, 1)"));
        assert!(RoadError::UnsortedOrDuplicateTile { tx: 1, ty: 0 }
            .to_string()
            .contains("(1, 0)"));
        assert!(RoadError::InvalidRoadClass {
            tx: 1,
            ty: 2,
            lx: 3,
            ly: 4,
            value: 9
        }
        .to_string()
        .contains("9"));
    }
}
