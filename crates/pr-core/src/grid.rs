//! Project Reality: BF2 grid coordinate parsing and world XY conversion.
//!
//! ## Verified PR:BF2 Minimap Grid Layout
//! Pixel-level measurement across 1 km (`fallujah_west`), 2 km (`muttrah_city_2`),
//! and 4 km (`kashan_desert`) minimaps proves that PR:BF2 maps use:
//! - World origin `(0, 0)` at top-left (NW). The labelled grid starts one keypad
//!   in from it, on both axes (first line at 50 px of a 2048 px minimap).
//! - 13 columns (`A..M`) × 13 rows (`1..13`), each divided into a 3×3 phone keypad
//!   (`7 8 9` top, `4 5 6` middle, `1 2 3` bottom).
//! - Exact major grid square size: `map_size * (150.0 / 2048.0)`
//!   (`37.5 m` on 512 m, `75.0 m` on 1024 m, `150.0 m` on 2048 m, `300.0 m` on 4096 m).
//! - Exact keypad sub-cell size: `major / 3.0` (`12.5 / 25 / 50 / 100 m`).
//! - The unlabelled margin is `50 / 2048` on the west and north edges and
//!   `48 / 2048` on the east and south ones.
//!
//! Sub-keypad conversions use **centered, non-overlapping** sub-cell coordinates
//! (`1/6`, `3/6`, `5/6` of a major grid square) and bounds-checked `Result` returns.
//!
//! The buggy legacy `mapSize / 13` corner-offset algorithm (`A1-9 == B1-7`, `M13-3` crash)
//! is strictly isolated inside [`legacy_grid`] for golden-test parity only.

use std::fmt;

use crate::{SolutionError, Vec2};

pub const GRID_COLUMNS: [char; 13] = [
    'A', 'B', 'C', 'D', 'E', 'F', 'G', 'H', 'I', 'J', 'K', 'L', 'M',
];

const NATO_WORDS: [(&str, char); 13] = [
    ("alpha", 'A'),
    ("bravo", 'B'),
    ("charlie", 'C'),
    ("delta", 'D'),
    ("echo", 'E'),
    ("foxtrot", 'F'),
    ("golf", 'G'),
    ("hotel", 'H'),
    ("india", 'I'),
    ("juliet", 'J'),
    ("kilo", 'K'),
    ("lima", 'L'),
    ("mike", 'M'),
];

/// Parsed Project Reality grid reference (e.g. `D6-7`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GridRef {
    /// Column letter `'A'..='M'`.
    pub column: char,
    /// 1-based row `1..=13`.
    pub row: u8,
    /// Phone-layout keypad `1..=9` (`7 8 9` top, `4 5 6` mid, `1 2 3` bottom).
    pub keypad: u8,
    /// Keypad within the keypad, for calls like `D6-7-3`.
    pub sub: Option<u8>,
}

impl GridRef {
    pub fn new(column: char, row: u8, keypad: u8) -> Result<Self, SolutionError> {
        let col_upper = column.to_ascii_uppercase();
        if !GRID_COLUMNS.contains(&col_upper) {
            return Err(SolutionError::InvalidCoordinate(format!(
                "invalid grid column '{column}'; expected A-M"
            )));
        }
        if !(1..=13).contains(&row) {
            return Err(SolutionError::InvalidCoordinate(format!(
                "invalid grid row {row}; expected 1-13"
            )));
        }
        if !(1..=9).contains(&keypad) {
            return Err(SolutionError::InvalidCoordinate(format!(
                "invalid keypad {keypad}; expected 1-9"
            )));
        }
        Ok(Self {
            column: col_upper,
            row,
            keypad,
            sub: None,
        })
    }

    pub fn with_sub(self, sub: u8) -> Result<Self, SolutionError> {
        keypad_center_fraction(sub)?;
        Ok(Self {
            sub: Some(sub),
            ..self
        })
    }

    pub fn column_index(&self) -> usize {
        (self.column as u8 - b'A') as usize
    }

    pub fn row_index(&self) -> usize {
        (self.row - 1) as usize
    }
}

impl fmt::Display for GridRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}-{}", self.column, self.row, self.keypad)?;
        match self.sub {
            Some(sub) => write!(f, "-{sub}"),
            None => Ok(()),
        }
    }
}

/// Exact PR:BF2 major grid square size in meters (`37.5 / 75 / 150 / 300 m`).
pub fn pr_grid_scale(map_size: f64) -> f64 {
    map_size * (150.0 / 2048.0)
}

/// Exact PR:BF2 keypad sub-cell size in meters (`12.5 / 25 / 50 / 100 m`).
pub fn pr_keypad_scale(map_size: f64) -> f64 {
    map_size * (50.0 / 2048.0)
}

/// Distance from the map's west and north edges to the first grid line.
pub fn pr_grid_offset(map_size: f64) -> f64 {
    pr_keypad_scale(map_size)
}

/// Strip a leading separator and optional `kpad` / `kp` / `k` marker.
fn after_separator(text: &str) -> &str {
    let text = text.trim_start_matches(|c: char| c == '-' || c.is_ascii_whitespace());
    let lower = text.to_ascii_lowercase();
    let marker = ["kpad", "kp", "k"]
        .iter()
        .find(|marker| lower.starts_with(*marker))
        .map_or(0, |marker| marker.len());
    text[marker..].trim_start()
}

/// Parse a PR grid reference string (`"D6-7"`, `"Delta 6-7"`, `"D6-kpad7"`, `"d6 7"`).
pub fn parse_grid_ref(input: &str) -> Result<GridRef, SolutionError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(SolutionError::InvalidCoordinate(
            "grid reference cannot be empty".into(),
        ));
    }

    let lower = trimmed.to_ascii_lowercase();

    // Match NATO word prefix first, then single A-M letter.
    let (column, rest) = if let Some((word, ch)) = NATO_WORDS
        .iter()
        .find(|(w, _)| lower.starts_with(w) && lower[w.len()..].chars().next().is_some_and(|c| c.is_ascii_whitespace() || c.is_ascii_digit()))
    {
        (*ch, trimmed[word.len()..].trim_start())
    } else {
        let mut chars = trimmed.chars();
        let first = chars.next().ok_or_else(|| {
            SolutionError::InvalidCoordinate(format!("invalid grid reference '{input}'"))
        })?;
        let ch = first.to_ascii_uppercase();
        if !GRID_COLUMNS.contains(&ch) {
            return Err(SolutionError::InvalidCoordinate(format!(
                "invalid grid column in '{input}'"
            )));
        }
        (ch, chars.as_str().trim_start())
    };

    // Parse 1-2 row digits.
    let row_len = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if row_len == 0 || row_len > 2 {
        return Err(SolutionError::InvalidCoordinate(format!(
            "missing or invalid row number in '{input}'"
        )));
    }
    let row: u8 = rest[..row_len].parse().map_err(|_| {
        SolutionError::InvalidCoordinate(format!("invalid row number in '{input}'"))
    })?;

    let invalid = || {
        SolutionError::InvalidCoordinate(format!(
            "invalid keypad in '{input}'; expected 'D6-7' or 'D6-7-3'"
        ))
    };
    let mut tail = after_separator(&rest[row_len..]).chars();
    let keypad = tail.next().and_then(|c| c.to_digit(10)).ok_or_else(invalid)?;
    let grid = GridRef::new(column, row, keypad as u8)?;

    // An optional second keypad must be set apart, so `D6-73` stays a typo.
    let remainder = tail.as_str();
    if remainder.is_empty() {
        return Ok(grid);
    }
    if !remainder.starts_with(|c: char| c == '-' || c.is_ascii_whitespace()) {
        return Err(invalid());
    }
    let sub = after_separator(remainder);
    match sub.parse::<u8>() {
        Ok(sub_keypad) if sub.len() == 1 => grid.with_sub(sub_keypad),
        _ => Err(invalid()),
    }
}

/// Centered sub-cell fractional offset `(x, y)` in `{1/6, 3/6, 5/6}` within a major square.
fn keypad_center_fraction(keypad: u8) -> Result<(f64, f64), SolutionError> {
    match keypad {
        7 => Ok((1.0 / 6.0, 1.0 / 6.0)),
        8 => Ok((3.0 / 6.0, 1.0 / 6.0)),
        9 => Ok((5.0 / 6.0, 1.0 / 6.0)),
        4 => Ok((1.0 / 6.0, 3.0 / 6.0)),
        5 => Ok((3.0 / 6.0, 3.0 / 6.0)),
        6 => Ok((5.0 / 6.0, 3.0 / 6.0)),
        1 => Ok((1.0 / 6.0, 5.0 / 6.0)),
        2 => Ok((3.0 / 6.0, 5.0 / 6.0)),
        3 => Ok((5.0 / 6.0, 5.0 / 6.0)),
        _ => Err(SolutionError::InvalidCoordinate(format!(
            "invalid keypad {keypad}; expected 1-9"
        ))),
    }
}

/// Convert a PR grid reference to world XY meters (center of the chosen keypad sub-cell)
/// using exact PR minimap grid scale (`map_size * 150 / 2048`).
pub fn grid_to_xy(grid: GridRef, map_size: f64) -> Result<Vec2, SolutionError> {
    if !(map_size.is_finite() && map_size > 0.0) {
        return Err(SolutionError::InvalidCoordinate(format!(
            "map_size must be positive and finite, got {map_size}"
        )));
    }
    let scale = pr_grid_scale(map_size);
    let offset = pr_grid_offset(map_size);
    let (mut fx, mut fy) = keypad_center_fraction(grid.keypad)?;
    if let Some(sub) = grid.sub {
        let (sx, sy) = keypad_center_fraction(sub)?;
        fx += (sx - 0.5) / 3.0;
        fy += (sy - 0.5) / 3.0;
    }
    Ok(Vec2::new(
        offset + (grid.column_index() as f64 + fx) * scale,
        offset + (grid.row_index() as f64 + fy) * scale,
    ))
}

/// Convert world XY meters to a PR grid reference using exact PR minimap scale.
///
/// Returns `Err(SolutionError::InvalidCoordinate)` if `(x, y)` lies in the
/// unlabelled margin around the 13×13 grid (e.g. `0..50 m` or `2000..2048 m`
/// on a 2 km map).
pub fn xy_to_grid(x: f64, y: f64, map_size: f64) -> Result<GridRef, SolutionError> {
    if !(x.is_finite() && y.is_finite() && map_size.is_finite() && map_size > 0.0) {
        return Err(SolutionError::InvalidCoordinate(
            "coordinates and map_size must be finite and positive".into(),
        ));
    }
    let scale = pr_grid_scale(map_size);
    let grid_extent = 13.0 * scale;
    let offset = pr_grid_offset(map_size);
    let (x, y) = (x - offset, y - offset);

    if x < 0.0 || y < 0.0 || x > grid_extent || y > grid_extent {
        return Err(SolutionError::InvalidCoordinate(format!(
            "({:.0}, {:.0}) is outside the labelled 13x13 grid",
            x + offset,
            y + offset
        )));
    }

    // Clamp exact upper boundary `x == grid_extent` into column M / row 13 instead of throwing.
    let col_idx = ((x / scale).floor() as usize).min(12);
    let row_idx = ((y / scale).floor() as usize).min(12);

    let in_x = ((x - col_idx as f64 * scale) / scale).clamp(0.0, 1.0);
    let in_y = ((y - row_idx as f64 * scale) / scale).clamp(0.0, 1.0);

    let kx = if in_x < 1.0 / 3.0 {
        0
    } else if in_x < 2.0 / 3.0 {
        1
    } else {
        2
    };
    let ky = if in_y < 1.0 / 3.0 {
        0
    } else if in_y < 2.0 / 3.0 {
        1
    } else {
        2
    };

    const KEYPAD_MAP: [[u8; 3]; 3] = [[7, 8, 9], [4, 5, 6], [1, 2, 3]];

    Ok(GridRef {
        column: GRID_COLUMNS[col_idx],
        row: (row_idx + 1) as u8,
        keypad: KEYPAD_MAP[ky][kx],
        sub: None,
    })
}

/// Legacy compatibility module matching `calculator/static/js/coordinates.js` verbatim
/// (`gridScale = mapSize / 13` with corner keypad offsets `0.0, 0.5, 1.0`).
///
/// Use ONLY in golden-test parity verification; new app code must use [`grid_to_xy`]
/// and [`xy_to_grid`] above.
pub mod legacy_grid {
    use super::{GridRef, GRID_COLUMNS};
    use crate::{SolutionError, Vec2};

    pub fn calculate_grid_scale(map_size: f64) -> f64 {
        map_size / 13.0
    }

    fn legacy_keypad_offset(keypad: u8) -> Result<(f64, f64), SolutionError> {
        match keypad {
            7 => Ok((0.0, 0.0)),
            8 => Ok((0.5, 0.0)),
            9 => Ok((1.0, 0.0)),
            4 => Ok((0.0, 0.5)),
            5 => Ok((0.5, 0.5)),
            6 => Ok((1.0, 0.5)),
            1 => Ok((0.0, 1.0)),
            2 => Ok((0.5, 1.0)),
            3 => Ok((1.0, 1.0)),
            _ => Err(SolutionError::InvalidCoordinate(format!(
                "invalid keypad {keypad}"
            ))),
        }
    }

    pub fn grid_to_xy(grid: GridRef, grid_scale: f64) -> Result<Vec2, SolutionError> {
        let (ox, oy) = legacy_keypad_offset(grid.keypad)?;
        Ok(Vec2::new(
            (grid.column_index() as f64 + ox) * grid_scale,
            (grid.row_index() as f64 + oy) * grid_scale,
        ))
    }

    pub fn xy_to_grid(x: f64, y: f64, grid_scale: f64) -> Result<GridRef, SolutionError> {
        let col_idx = (x / grid_scale).floor() as isize;
        let row_idx = (y / grid_scale).floor() as isize;
        if !(0..13).contains(&col_idx) {
            return Err(SolutionError::InvalidCoordinate(format!(
                "X coordinate {x} is out of map bounds (0-{}m)",
                13.0 * grid_scale
            )));
        }
        if !(0..13).contains(&row_idx) {
            return Err(SolutionError::InvalidCoordinate(format!(
                "Y coordinate {y} is out of map bounds (0-{}m)",
                13.0 * grid_scale
            )));
        }
        let in_x = (x % grid_scale) / grid_scale;
        let in_y = (y % grid_scale) / grid_scale;
        let kx = if in_x < 0.33 {
            0
        } else if in_x < 0.67 {
            1
        } else {
            2
        };
        let ky = if in_y < 0.33 {
            0
        } else if in_y < 0.67 {
            1
        } else {
            2
        };
        const KEYPAD_MAP: [[u8; 3]; 3] = [[7, 8, 9], [4, 5, 6], [1, 2, 3]];
        Ok(GridRef {
            column: GRID_COLUMNS[col_idx as usize],
            row: (row_idx + 1) as u8,
            keypad: KEYPAD_MAP[ky][kx],
            sub: None,
        })
    }
}
