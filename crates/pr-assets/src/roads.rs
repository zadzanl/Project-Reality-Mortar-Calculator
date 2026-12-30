//! Binary `.prroad` sparse-tile road-class sidecar codec.
//!
//! Layout, little endian:
//! - `[0..8]`   `ROAD_MAGIC`: `b"PRROAD\x01\0"`
//! - `[8..10]`  `grid_size: u16` (`1..=4096`)
//! - `[10]`     `cell_size_dm: u8` (decimetres per cell, `> 0`; `20` = `2.0 m`)
//! - `[11]`     `reserved: u8` (`0` in v1; non-zero rejected)
//! - `[12..14]` `tile_count: u16` (`<= tiles_per_edge^2` and `< u16::MAX`)
//! - `[14..16]` `flags: u16` (`0` in v1; non-zero rejected)
//! - `[16..20]` `payload_len: u32` (exact trailing body length in bytes)
//! - `[20..]`   Raw deflate body (`miniz_oxide`), omitted (`payload_len == 0`) when `tile_count == 0`.
//!
//! Uncompressed payload (`tile_count * 1028` bytes):
//! - `tile_count` entries of `[u16 LE ty, u16 LE tx]` in strictly ascending `(ty, tx)` order,
//! - followed by `tile_count * 1024` bytes of row-major `32x32` `u8` road classes `0..=3`
//!   (`ly * 32 + lx`).

use miniz_oxide::deflate::compress_to_vec;
use miniz_oxide::inflate::decompress_to_vec_with_limit;
use pr_core::{RoadError, RoadGrid, RoadTile, MAX_ROAD_GRID, ROAD_TILE_CELLS, ROAD_TILE_DIM};

use crate::PackError;

/// Version 1 `.prroad` magic bytes.
pub const ROAD_MAGIC: &[u8; 8] = b"PRROAD\x01\0";

/// Fixed little-endian header size in bytes.
const ROAD_HEADER_LEN: usize = 20;

/// Maximum raw `.prroad` sidecar size accepted from disk, APK, or network (16 MiB).
pub const MAX_ROAD_PACK_BYTES: usize = 16 * 1024 * 1024;

/// Bytes per tile in the uncompressed payload: `u16 ty + u16 tx + 32*32 u8`.
const BYTES_PER_TILE: usize = 4 + ROAD_TILE_CELLS;

const COMPRESSION_LEVEL: u8 = 9;

/// Encode a [`RoadGrid`] into a version-1 `.prroad` binary sidecar.
pub fn encode_roads(roads: &RoadGrid) -> Result<Vec<u8>, PackError> {
    let grid_size = roads.grid_size();
    if grid_size == 0 || grid_size > MAX_ROAD_GRID {
        return Err(PackError::Corrupt("road grid size out of range"));
    }

    let cell_dm_f = (roads.cell_size_m() * 10.0).round();
    if !cell_dm_f.is_finite() || !(1.0..=255.0).contains(&cell_dm_f) {
        return Err(PackError::Corrupt("road cell size out of range"));
    }
    let cell_size_dm = cell_dm_f as u8;
    if (f64::from(cell_size_dm) / 10.0 - roads.cell_size_m()).abs() > 1e-6 {
        return Err(PackError::Corrupt(
            "road cell size is not representable in decimetres",
        ));
    }

    let tile_count = roads.tile_count();
    let tiles_per_edge = usize::from(roads.tiles_per_edge());
    let max_tiles = tiles_per_edge * tiles_per_edge;
    if tile_count > max_tiles || tile_count >= usize::from(u16::MAX) {
        return Err(PackError::Corrupt("road tile count out of range"));
    }
    let tile_count_u16 = tile_count as u16;

    let deflated = if tile_count == 0 {
        Vec::new()
    } else {
        let raw_len = tile_count
            .checked_mul(BYTES_PER_TILE)
            .ok_or(PackError::Corrupt("road payload size overflows"))?;
        let mut raw = Vec::with_capacity(raw_len);
        for &(ty, tx) in roads.tile_coords() {
            raw.extend_from_slice(&ty.to_le_bytes());
            raw.extend_from_slice(&tx.to_le_bytes());
        }
        for idx in 0..tile_count {
            let classes = roads
                .tile_classes(idx)
                .ok_or(PackError::Corrupt("road tile data missing"))?;
            raw.extend_from_slice(classes);
        }
        compress_to_vec(&raw, COMPRESSION_LEVEL)
    };

    let payload_len = u32::try_from(deflated.len())
        .map_err(|_| PackError::Corrupt("road payload exceeds u32"))?;
    let total_len = ROAD_HEADER_LEN
        .checked_add(deflated.len())
        .ok_or(PackError::Corrupt("road total size overflows"))?;
    if total_len > MAX_ROAD_PACK_BYTES {
        return Err(PackError::Corrupt("road pack exceeds size limit"));
    }

    let mut out = Vec::with_capacity(total_len);
    out.extend_from_slice(ROAD_MAGIC);
    out.extend_from_slice(&grid_size.to_le_bytes());
    out.push(cell_size_dm);
    out.push(0u8); // reserved = 0 in v1
    out.extend_from_slice(&tile_count_u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // flags = 0 in v1
    out.extend_from_slice(&payload_len.to_le_bytes());
    out.extend_from_slice(&deflated);
    Ok(out)
}

/// Decode and strictly validate a version-1 `.prroad` binary sidecar.
pub fn decode_roads(bytes: &[u8]) -> Result<RoadGrid, PackError> {
    if bytes.len() > MAX_ROAD_PACK_BYTES {
        return Err(PackError::Corrupt("road pack exceeds size limit"));
    }
    if !bytes.starts_with(ROAD_MAGIC) {
        return Err(PackError::NotAPack);
    }
    if bytes.len() < ROAD_HEADER_LEN {
        return Err(PackError::Truncated);
    }

    let grid_size = u16::from_le_bytes([bytes[8], bytes[9]]);
    let cell_size_dm = bytes[10];
    let reserved = bytes[11];
    let tile_count = u16::from_le_bytes([bytes[12], bytes[13]]);
    let flags = u16::from_le_bytes([bytes[14], bytes[15]]);
    let payload_len = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) as usize;

    if grid_size == 0 || grid_size > MAX_ROAD_GRID {
        return Err(PackError::Corrupt("road grid size out of range"));
    }
    if cell_size_dm == 0 {
        return Err(PackError::Corrupt("road cell size is zero"));
    }
    if reserved != 0 {
        return Err(PackError::Corrupt("unsupported road reserved byte"));
    }
    if flags != 0 {
        return Err(PackError::Corrupt("unsupported road flags"));
    }

    let tiles_per_edge = usize::from(grid_size.div_ceil(ROAD_TILE_DIM as u16));
    let max_tiles = tiles_per_edge * tiles_per_edge;
    if tile_count == u16::MAX || usize::from(tile_count) > max_tiles {
        return Err(PackError::Corrupt("road tile count out of range"));
    }

    let body = &bytes[ROAD_HEADER_LEN..];
    if body.len() < payload_len {
        return Err(PackError::Truncated);
    }
    if body.len() > payload_len {
        return Err(PackError::Corrupt("unexpected trailing bytes"));
    }

    let cell_size_m = f64::from(cell_size_dm) / 10.0;

    if tile_count == 0 {
        if !body.is_empty() {
            let decompressed = decompress_to_vec_with_limit(body, 0)
                .map_err(|_| PackError::Corrupt("road payload does not decompress"))?;
            if !decompressed.is_empty() {
                return Err(PackError::Corrupt("road payload size does not match header"));
            }
        }
        return RoadGrid::new(grid_size, cell_size_m, Vec::new()).map_err(map_road_err);
    }

    let count = usize::from(tile_count);
    let expected = count
        .checked_mul(BYTES_PER_TILE)
        .ok_or(PackError::Corrupt("road payload size overflows"))?;
    let decompressed = decompress_to_vec_with_limit(body, expected)
        .map_err(|_| PackError::Corrupt("road payload does not decompress"))?;
    if decompressed.len() != expected {
        return Err(PackError::Corrupt("road payload size does not match header"));
    }

    let coords_len = count * 4;
    let (coords_bytes, classes_bytes) = decompressed.split_at(coords_len);
    let mut tiles = Vec::with_capacity(count);
    for idx in 0..count {
        let c = &coords_bytes[idx * 4..idx * 4 + 4];
        let ty = u16::from_le_bytes([c[0], c[1]]);
        let tx = u16::from_le_bytes([c[2], c[3]]);
        let mut classes = Box::new([0u8; ROAD_TILE_CELLS]);
        classes.copy_from_slice(&classes_bytes[idx * ROAD_TILE_CELLS..(idx + 1) * ROAD_TILE_CELLS]);
        tiles.push(RoadTile { tx, ty, classes });
    }

    RoadGrid::new(grid_size, cell_size_m, tiles).map_err(map_road_err)
}

fn map_road_err(err: RoadError) -> PackError {
    match err {
        RoadError::InvalidGridSize(_) => PackError::Corrupt("road grid size out of range"),
        RoadError::InvalidCellSize => PackError::Corrupt("road cell size invalid"),
        RoadError::TooManyTiles(_) => PackError::Corrupt("road tile count out of range"),
        RoadError::TileOutOfBounds { .. } => PackError::Corrupt("road tile out of bounds"),
        RoadError::UnsortedOrDuplicateTile { .. } => {
            PackError::Corrupt("road tile coordinates unsorted or duplicated")
        }
        RoadError::InvalidRoadClass { .. } => PackError::Corrupt("road class byte out of range"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pr_core::RoadClass;

    fn make_tile(tx: u16, ty: u16, cells: &[(usize, usize, u8)]) -> RoadTile {
        let mut classes = Box::new([0u8; ROAD_TILE_CELLS]);
        for &(lx, ly, val) in cells {
            classes[ly * ROAD_TILE_DIM + lx] = val;
        }
        RoadTile { tx, ty, classes }
    }

    fn build_header(
        grid_size: u16,
        cell_size_dm: u8,
        reserved: u8,
        tile_count: u16,
        flags: u16,
        payload_len: u32,
    ) -> Vec<u8> {
        let mut buf = Vec::with_capacity(ROAD_HEADER_LEN);
        buf.extend_from_slice(ROAD_MAGIC);
        buf.extend_from_slice(&grid_size.to_le_bytes());
        buf.push(cell_size_dm);
        buf.push(reserved);
        buf.extend_from_slice(&tile_count.to_le_bytes());
        buf.extend_from_slice(&flags.to_le_bytes());
        buf.extend_from_slice(&payload_len.to_le_bytes());
        buf
    }

    #[test]
    fn roundtrip_sparse_tiles() {
        let grid = RoadGrid::new(
            128,
            2.0,
            vec![
                make_tile(
                    0,
                    0,
                    &[
                        (1, 2, RoadClass::Dirt as u8),
                        (3, 4, RoadClass::Paved as u8),
                    ],
                ),
                make_tile(
                    2,
                    1,
                    &[
                        (0, 0, RoadClass::Bridge as u8),
                        (31, 31, RoadClass::Paved as u8),
                    ],
                ),
            ],
        )
        .unwrap();

        let encoded = encode_roads(&grid).unwrap();
        assert!(encoded.starts_with(ROAD_MAGIC));
        assert_eq!(encoded[10], 20); // 2.0 m = 20 dm
        assert_eq!(encoded[11], 0); // reserved = 0
        let decoded = decode_roads(&encoded).unwrap();
        assert_eq!(decoded, grid);
        assert_eq!(decoded.class_at(3.0, 5.0), RoadClass::Dirt);
        assert_eq!(decoded.class_at(7.0, 9.0), RoadClass::Paved);
        assert_eq!(decoded.class_at(129.0, 65.0), RoadClass::Bridge);
    }

    #[test]
    fn empty_grid_empty_body_and_deflated_empty_roundtrip() {
        let grid = RoadGrid::new(1024, 2.0, Vec::new()).unwrap();
        let encoded = encode_roads(&grid).unwrap();
        assert_eq!(encoded.len(), ROAD_HEADER_LEN);
        assert_eq!(u32::from_le_bytes(encoded[16..20].try_into().unwrap()), 0);
        assert_eq!(decode_roads(&encoded).unwrap(), grid);

        // Deflated empty payload when tile_count == 0 must also decode cleanly.
        let deflated_empty = compress_to_vec(&[], COMPRESSION_LEVEL);
        let mut with_deflated_empty =
            build_header(1024, 20, 0, 0, 0, deflated_empty.len() as u32);
        with_deflated_empty.extend_from_slice(&deflated_empty);
        assert_eq!(decode_roads(&with_deflated_empty).unwrap(), grid);

        // Non-empty deflated payload when tile_count == 0 must be rejected.
        let deflated_non_empty = compress_to_vec(&[1, 2, 3], COMPRESSION_LEVEL);
        let mut bad_empty = build_header(1024, 20, 0, 0, 0, deflated_non_empty.len() as u32);
        bad_empty.extend_from_slice(&deflated_non_empty);
        assert!(matches!(decode_roads(&bad_empty), Err(PackError::Corrupt(_))));
    }

    #[test]
    fn rejects_bad_magic_truncated_trailing_and_oversized() {
        assert!(matches!(
            decode_roads(b"PRDSM\x01\0\0rest"),
            Err(PackError::NotAPack)
        ));
        assert!(matches!(decode_roads(b"PRRO"), Err(PackError::NotAPack)));
        assert!(matches!(
            decode_roads(&ROAD_MAGIC[..]),
            Err(PackError::Truncated)
        ));

        let grid = RoadGrid::new(64, 2.0, vec![make_tile(0, 0, &[(0, 0, 1)])]).unwrap();
        let valid = encode_roads(&grid).unwrap();
        assert!(matches!(
            decode_roads(&valid[..valid.len() - 1]),
            Err(PackError::Truncated)
        ));

        let mut trailing = valid.clone();
        trailing.push(0xAA);
        assert!(matches!(
            decode_roads(&trailing),
            Err(PackError::Corrupt("unexpected trailing bytes"))
        ));

        let oversized = vec![0u8; MAX_ROAD_PACK_BYTES + 1];
        assert!(matches!(decode_roads(&oversized), Err(PackError::Corrupt(_))));
    }

    #[test]
    fn rejects_nonzero_reserved_flags_and_invalid_header_fields() {
        let grid = RoadGrid::new(64, 2.0, Vec::new()).unwrap();
        let valid = encode_roads(&grid).unwrap();

        let mut bad_reserved = valid.clone();
        bad_reserved[11] = 1;
        assert!(matches!(
            decode_roads(&bad_reserved),
            Err(PackError::Corrupt(_))
        ));

        let mut bad_flags = valid.clone();
        bad_flags[14] = 1;
        assert!(matches!(decode_roads(&bad_flags), Err(PackError::Corrupt(_))));

        let mut zero_grid = valid.clone();
        zero_grid[8..10].copy_from_slice(&0u16.to_le_bytes());
        assert!(matches!(decode_roads(&zero_grid), Err(PackError::Corrupt(_))));

        let mut over_grid = valid.clone();
        over_grid[8..10].copy_from_slice(&(MAX_ROAD_GRID + 1).to_le_bytes());
        assert!(matches!(decode_roads(&over_grid), Err(PackError::Corrupt(_))));

        let mut zero_cell = valid.clone();
        zero_cell[10] = 0;
        assert!(matches!(decode_roads(&zero_cell), Err(PackError::Corrupt(_))));

        // 64x64 has 2x2 = 4 max tiles; claiming 5 tiles must fail.
        let mut too_many_tiles = valid.clone();
        too_many_tiles[12..14].copy_from_slice(&5u16.to_le_bytes());
        assert!(matches!(
            decode_roads(&too_many_tiles),
            Err(PackError::Corrupt(_))
        ));
    }

    #[test]
    fn rejects_deflate_bomb_short_deflate_and_invalid_class_byte() {
        // Deflate bomb: header claims 1 tile (1028 B), stream expands to 4096 B.
        let bomb_body = compress_to_vec(&vec![0u8; BYTES_PER_TILE * 4], COMPRESSION_LEVEL);
        let mut bomb = build_header(64, 20, 0, 1, 0, bomb_body.len() as u32);
        bomb.extend_from_slice(&bomb_body);
        assert!(matches!(decode_roads(&bomb), Err(PackError::Corrupt(_))));

        // Short deflate: header claims 1 tile (1028 B), stream expands to only 100 B.
        let short_body = compress_to_vec(&[0u8; 100], COMPRESSION_LEVEL);
        let mut short_pack = build_header(64, 20, 0, 1, 0, short_body.len() as u32);
        short_pack.extend_from_slice(&short_body);
        assert!(matches!(decode_roads(&short_pack), Err(PackError::Corrupt(_))));

        // Invalid road class byte 4 inside decompressed tile payload.
        let mut bad_class_raw = Vec::with_capacity(BYTES_PER_TILE);
        bad_class_raw.extend_from_slice(&0u16.to_le_bytes()); // ty = 0
        bad_class_raw.extend_from_slice(&0u16.to_le_bytes()); // tx = 0
        let mut cells = vec![0u8; ROAD_TILE_CELLS];
        cells[5] = 4; // invalid: valid classes are 0..=3
        bad_class_raw.extend_from_slice(&cells);
        let bad_class_body = compress_to_vec(&bad_class_raw, COMPRESSION_LEVEL);
        let mut bad_class_pack = build_header(64, 20, 0, 1, 0, bad_class_body.len() as u32);
        bad_class_pack.extend_from_slice(&bad_class_body);
        assert!(matches!(
            decode_roads(&bad_class_pack),
            Err(PackError::Corrupt("road class byte out of range"))
        ));
    }

    #[test]
    fn encode_rejects_non_decimetre_cell_size() {
        let grid = RoadGrid::new(64, 2.05, Vec::new()).unwrap();
        assert!(matches!(encode_roads(&grid), Err(PackError::Corrupt(_))));
    }
}
