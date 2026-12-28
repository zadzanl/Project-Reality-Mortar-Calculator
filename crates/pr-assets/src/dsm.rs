//! Binary `.prdsm` sparse-tile Digital Surface Model (DSM) sidecar codec.
//!
//! Layout, little endian:
//! - `[0..8]`   `DSM_MAGIC`: `b"PRDSM\x01\0\0"`
//! - `[8..10]`  `grid_size: u16` (`1..=4096`)
//! - `[10]`     `cell_size_dm: u8` (decimetres per cell, `> 0`; `10` = `1.0 m`)
//! - `[11]`     `height_step_cm: u8` (centimetres per height unit, `> 0`; `50` = `0.50 m`)
//! - `[12..14]` `tile_count: u16` (`<= tiles_per_edge^2` and `< u16::MAX`)
//! - `[14..16]` `flags: u16` (`0` in v1; non-zero rejected)
//! - `[16..20]` `payload_len: u32` (exact trailing body length in bytes)
//! - `[20..]`   Raw deflate body (`miniz_oxide`), omitted (`payload_len == 0`) when `tile_count == 0`.
//!
//! Uncompressed payload (`tile_count * 1028` bytes):
//! - `tile_count` entries of `[u16 LE ty, u16 LE tx]` in strictly ascending `(ty, tx)` order,
//! - followed by `tile_count * 1024` bytes of row-major `32x32` `u8` heights (`ly * 32 + lx`).

use miniz_oxide::deflate::compress_to_vec;
use miniz_oxide::inflate::decompress_to_vec_with_limit;
use pr_core::{DsmError, DsmGrid, DsmTile, DSM_TILE_CELLS, DSM_TILE_DIM, MAX_DSM_GRID};

use crate::PackError;

/// Version 1 `.prdsm` magic bytes.
pub const DSM_MAGIC: &[u8; 8] = b"PRDSM\x01\0\0";

/// Fixed little-endian header size in bytes.
const DSM_HEADER_LEN: usize = 20;

/// Maximum raw `.prdsm` sidecar size accepted from disk, APK, or network (16 MiB).
pub const MAX_DSM_PACK_BYTES: usize = 16 * 1024 * 1024;

/// Bytes per tile in the uncompressed payload: `u16 ty + u16 tx + 32*32 u8`.
const BYTES_PER_TILE: usize = 4 + DSM_TILE_CELLS;

const COMPRESSION_LEVEL: u8 = 9;

/// Encode a [`DsmGrid`] into a version-1 `.prdsm` binary sidecar.
pub fn encode_dsm(dsm: &DsmGrid) -> Result<Vec<u8>, PackError> {
    let grid_size = dsm.grid_size();
    if grid_size == 0 || grid_size > MAX_DSM_GRID {
        return Err(PackError::Corrupt("dsm grid size out of range"));
    }

    let cell_dm_f = (dsm.cell_size_m() * 10.0).round();
    if !cell_dm_f.is_finite() || !(1.0..=255.0).contains(&cell_dm_f) {
        return Err(PackError::Corrupt("dsm cell size out of range"));
    }
    let cell_size_dm = cell_dm_f as u8;
    if (f64::from(cell_size_dm) / 10.0 - dsm.cell_size_m()).abs() > 1e-6 {
        return Err(PackError::Corrupt(
            "dsm cell size is not representable in decimetres",
        ));
    }

    let step_cm_f = (dsm.height_step_m() * 100.0).round();
    if !step_cm_f.is_finite() || !(1.0..=255.0).contains(&step_cm_f) {
        return Err(PackError::Corrupt("dsm height step out of range"));
    }
    let height_step_cm = step_cm_f as u8;
    if (f64::from(height_step_cm) / 100.0 - dsm.height_step_m()).abs() > 1e-6 {
        return Err(PackError::Corrupt(
            "dsm height step is not representable in centimetres",
        ));
    }

    let tile_count = dsm.tile_count();
    let tiles_per_edge = usize::from(dsm.tiles_per_edge());
    let max_tiles = tiles_per_edge * tiles_per_edge;
    if tile_count > max_tiles || tile_count >= usize::from(u16::MAX) {
        return Err(PackError::Corrupt("dsm tile count out of range"));
    }
    let tile_count_u16 = tile_count as u16;

    let deflated = if tile_count == 0 {
        Vec::new()
    } else {
        let raw_len = tile_count
            .checked_mul(BYTES_PER_TILE)
            .ok_or(PackError::Corrupt("dsm payload size overflows"))?;
        let mut raw = Vec::with_capacity(raw_len);
        for &(ty, tx) in dsm.tile_coords() {
            raw.extend_from_slice(&ty.to_le_bytes());
            raw.extend_from_slice(&tx.to_le_bytes());
        }
        for idx in 0..tile_count {
            let heights = dsm
                .tile_heights(idx)
                .ok_or(PackError::Corrupt("dsm tile data missing"))?;
            raw.extend_from_slice(heights);
        }
        compress_to_vec(&raw, COMPRESSION_LEVEL)
    };

    let payload_len = u32::try_from(deflated.len())
        .map_err(|_| PackError::Corrupt("dsm payload exceeds u32"))?;
    let total_len = DSM_HEADER_LEN
        .checked_add(deflated.len())
        .ok_or(PackError::Corrupt("dsm total size overflows"))?;
    if total_len > MAX_DSM_PACK_BYTES {
        return Err(PackError::Corrupt("dsm exceeds size limit"));
    }

    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(DSM_MAGIC);
    out.extend_from_slice(&grid_size.to_le_bytes());
    out.push(cell_size_dm);
    out.push(height_step_cm);
    out.extend_from_slice(&tile_count_u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&payload_len.to_le_bytes());
    out.extend_from_slice(&deflated);
    Ok(out)
}

/// Decode and strictly validate a version-1 `.prdsm` binary sidecar.
pub fn decode_dsm(bytes: &[u8]) -> Result<DsmGrid, PackError> {
    if bytes.len() > MAX_DSM_PACK_BYTES {
        return Err(PackError::Corrupt("dsm exceeds size limit"));
    }
    if !bytes.starts_with(DSM_MAGIC) {
        return Err(PackError::NotAPack);
    }
    if bytes.len() < DSM_HEADER_LEN {
        return Err(PackError::Truncated);
    }

    let grid_size = u16::from_le_bytes([bytes[8], bytes[9]]);
    let cell_size_dm = bytes[10];
    let height_step_cm = bytes[11];
    let tile_count = u16::from_le_bytes([bytes[12], bytes[13]]);
    let flags = u16::from_le_bytes([bytes[14], bytes[15]]);
    let payload_len = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) as usize;

    if grid_size == 0 || grid_size > MAX_DSM_GRID {
        return Err(PackError::Corrupt("dsm grid size out of range"));
    }
    if cell_size_dm == 0 {
        return Err(PackError::Corrupt("dsm cell size is zero"));
    }
    if height_step_cm == 0 {
        return Err(PackError::Corrupt("dsm height step is zero"));
    }
    if flags != 0 {
        return Err(PackError::Corrupt("unsupported dsm flags"));
    }

    let tiles_per_edge = usize::from(grid_size.div_ceil(DSM_TILE_DIM as u16));
    let max_tiles = tiles_per_edge * tiles_per_edge;
    if tile_count == u16::MAX || usize::from(tile_count) > max_tiles {
        return Err(PackError::Corrupt("dsm tile count out of range"));
    }

    let body = &bytes[DSM_HEADER_LEN..];
    if body.len() < payload_len {
        return Err(PackError::Truncated);
    }
    if body.len() > payload_len {
        return Err(PackError::Corrupt("unexpected trailing bytes"));
    }

    let cell_size_m = f64::from(cell_size_dm) / 10.0;
    let height_step_m = f64::from(height_step_cm) / 100.0;

    if tile_count == 0 {
        if !body.is_empty() {
            let decompressed = decompress_to_vec_with_limit(body, 0)
                .map_err(|_| PackError::Corrupt("dsm payload does not decompress"))?;
            if !decompressed.is_empty() {
                return Err(PackError::Corrupt("dsm payload size does not match header"));
            }
        }
        return DsmGrid::new(grid_size, cell_size_m, height_step_m, Vec::new())
            .map_err(map_dsm_err);
    }

    let count = usize::from(tile_count);
    let expected = count
        .checked_mul(BYTES_PER_TILE)
        .ok_or(PackError::Corrupt("dsm payload size overflows"))?;
    let decompressed = decompress_to_vec_with_limit(body, expected)
        .map_err(|_| PackError::Corrupt("dsm payload does not decompress"))?;
    if decompressed.len() != expected {
        return Err(PackError::Corrupt("dsm payload size does not match header"));
    }

    let coords_len = count * 4;
    let (coords_bytes, heights_bytes) = decompressed.split_at(coords_len);
    let mut tiles = Vec::with_capacity(count);
    for idx in 0..count {
        let c = &coords_bytes[idx * 4..idx * 4 + 4];
        let ty = u16::from_le_bytes([c[0], c[1]]);
        let tx = u16::from_le_bytes([c[2], c[3]]);
        let mut heights = Box::new([0u8; DSM_TILE_CELLS]);
        heights.copy_from_slice(&heights_bytes[idx * DSM_TILE_CELLS..(idx + 1) * DSM_TILE_CELLS]);
        tiles.push(DsmTile { tx, ty, heights });
    }

    DsmGrid::new(grid_size, cell_size_m, height_step_m, tiles).map_err(map_dsm_err)
}

fn map_dsm_err(err: DsmError) -> PackError {
    match err {
        DsmError::InvalidGridSize(_) => PackError::Corrupt("dsm grid size out of range"),
        DsmError::InvalidCellSize => PackError::Corrupt("dsm cell size invalid"),
        DsmError::InvalidHeightStep => PackError::Corrupt("dsm height step invalid"),
        DsmError::TooManyTiles(_) => PackError::Corrupt("dsm tile count out of range"),
        DsmError::TileOutOfBounds { .. } => PackError::Corrupt("dsm tile out of bounds"),
        DsmError::UnsortedOrDuplicateTile { .. } => {
            PackError::Corrupt("dsm tile coordinates unsorted or duplicated")
        }
    }
}
