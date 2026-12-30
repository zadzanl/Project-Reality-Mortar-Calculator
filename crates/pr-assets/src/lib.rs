//! The `.prmap` file: one map's minimap and 16-bit heightmap.
//!
//! Layout, little endian: magic (8 bytes), `u32` resolution, `u32` image
//! length, `u32` heights length, the WebP image, then the heights. Each height is
//! stored as its miss from the plane through its west, north and north-west
//! neighbours, folded so small misses of either sign are small numbers, split
//! into low-byte and high-byte planes, then deflated.

use std::fmt;

use miniz_oxide::deflate::compress_to_vec;
use miniz_oxide::inflate::decompress_to_vec_with_limit;

pub mod dod;
pub mod dsm;
pub mod manifest;
pub mod provider;
pub mod roads;

pub use dod::{
    decode_dod_catalog, encode_dod_catalog, load_default_dod_catalog, MAX_DOD_PACK_BYTES,
};
pub use dsm::{decode_dsm, encode_dsm, DSM_MAGIC, MAX_DSM_PACK_BYTES};
pub use manifest::{is_valid_map_id, pretty_map_name, MapManifest, MapManifestEntry, MANIFEST_VERSION};
pub use provider::{DsmCallback, MapProvider, MemoryMapProvider, PackCallback, RoadsCallback};
pub use roads::{decode_roads, encode_roads, MAX_ROAD_PACK_BYTES, ROAD_MAGIC};
#[cfg(not(target_arch = "wasm32"))]
pub use provider::{
    app_data_roots, candidate_map_dirs, discover_maps_dir, read_file_capped, user_maps_dir,
    DirMapProvider,
};
#[cfg(target_arch = "wasm32")]
pub use provider::{wasm_fetch_bytes, FetchMapProvider};

const MAGIC: &[u8; 8] = b"PRMAP\x01\0\0";
const HEADER_LEN: usize = 20;
/// Larger than any PR heightmap (1025); guards allocations against bad files.
const MAX_RESOLUTION: usize = 4097;
/// Maximum raw `.prmap` archive size read from disk or network (64 MiB).
pub const MAX_PACK_BYTES: usize = 64 * 1024 * 1024;
/// Maximum embedded minimap payload inside a `.prmap` archive (32 MiB).
const MAX_IMAGE_LEN: usize = 32 * 1024 * 1024;
const COMPRESSION_LEVEL: u8 = 9;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapPack {
    /// Heightmap edge length in samples.
    pub resolution: usize,
    /// `resolution * resolution` values, row 0 at the south edge (game order).
    pub heights: Vec<u16>,
    /// The encoded minimap image; `pack-maps` writes WebP.
    pub minimap: Vec<u8>,
}

#[derive(Debug)]
pub enum PackError {
    /// The file does not start with the `.prmap` magic.
    NotAPack,
    /// The file is shorter than its header says.
    Truncated,
    Corrupt(&'static str),
}

impl fmt::Display for PackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAPack => write!(f, "not a .prmap file"),
            Self::Truncated => write!(f, "file is cut off"),
            Self::Corrupt(what) => write!(f, "damaged file: {what}"),
        }
    }
}

impl std::error::Error for PackError {}

impl MapPack {
    pub fn encode(&self) -> Result<Vec<u8>, PackError> {
        if !(2..=MAX_RESOLUTION).contains(&self.resolution) {
            return Err(PackError::Corrupt("heightmap size out of range"));
        }
        let expected = self
            .resolution
            .checked_mul(self.resolution)
            .ok_or(PackError::Corrupt("heightmap size overflows"))?;
        if self.heights.len() != expected {
            return Err(PackError::Corrupt("heightmap length does not match resolution"));
        }
        let heights = pack_heights(self.resolution, &self.heights);
        let res_u32 = u32::try_from(self.resolution)
            .map_err(|_| PackError::Corrupt("resolution exceeds u32"))?;
        let img_u32 = u32::try_from(self.minimap.len())
            .map_err(|_| PackError::Corrupt("minimap length exceeds u32"))?;
        let heights_u32 = u32::try_from(heights.len())
            .map_err(|_| PackError::Corrupt("heights length exceeds u32"))?;
        let mut bytes = Vec::with_capacity(HEADER_LEN + self.minimap.len() + heights.len());
        bytes.extend_from_slice(MAGIC);
        for value in [res_u32, img_u32, heights_u32] {
            bytes.extend_from_slice(&value.to_le_bytes());
        }
        bytes.extend_from_slice(&self.minimap);
        bytes.extend_from_slice(&heights);
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, PackError> {
        if !bytes.starts_with(MAGIC) {
            return Err(PackError::NotAPack);
        }
        let field = |at: usize| -> Result<usize, PackError> {
            let raw = bytes.get(at..at + 4).ok_or(PackError::Truncated)?;
            Ok(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]) as usize)
        };
        let (resolution, image_len, heights_len) = (field(8)?, field(12)?, field(16)?);
        if !(2..=MAX_RESOLUTION).contains(&resolution) {
            return Err(PackError::Corrupt("heightmap size out of range"));
        }
        if image_len > MAX_IMAGE_LEN {
            return Err(PackError::Corrupt("minimap image exceeds size limit"));
        }
        let body = &bytes[HEADER_LEN..];
        let image = body.get(..image_len).ok_or(PackError::Truncated)?;
        let rest = &body[image_len..];
        let heights = rest.get(..heights_len).ok_or(PackError::Truncated)?;
        if rest.len() != heights_len {
            return Err(PackError::Corrupt("unexpected trailing bytes"));
        }
        Ok(Self {
            resolution,
            heights: unpack_heights(resolution, heights)?,
            minimap: image.to_vec(),
        })
    }
}

/// What sample `index` would be if the terrain carried straight on. Only reads
/// samples before `index`, so packing and unpacking agree.
fn predict(heights: &[u16], resolution: usize, index: usize) -> u16 {
    let (x, y) = (index % resolution, index / resolution);
    match (x, y) {
        (0, 0) => 0,
        (_, 0) => heights[index - 1],
        (0, _) => heights[index - resolution],
        _ => heights[index - 1]
            .wrapping_add(heights[index - resolution])
            .wrapping_sub(heights[index - resolution - 1]),
    }
}

/// Folds misses either side of zero into small codes (0, -1, 1, -2 ... become
/// 0, 1, 2, 3 ...), so the high-byte plane stays almost all zeros.
fn fold(miss: u16) -> u16 {
    let signed = miss as i16;
    ((signed << 1) ^ (signed >> 15)) as u16
}

fn unfold(code: u16) -> u16 {
    (code >> 1) ^ 0u16.wrapping_sub(code & 1)
}

fn pack_heights(resolution: usize, heights: &[u16]) -> Vec<u8> {
    let codes = heights
        .iter()
        .enumerate()
        .map(|(index, value)| fold(value.wrapping_sub(predict(heights, resolution, index))));
    let (mut low, high): (Vec<u8>, Vec<u8>) = codes
        .map(u16::to_le_bytes)
        .map(|[low, high]| (low, high))
        .unzip();
    low.extend(high);
    compress_to_vec(&low, COMPRESSION_LEVEL)
}

fn unpack_heights(resolution: usize, packed: &[u8]) -> Result<Vec<u16>, PackError> {
    let count = resolution * resolution;
    let planes = decompress_to_vec_with_limit(packed, count * 2)
        .map_err(|_| PackError::Corrupt("heightmap does not decompress"))?;
    if planes.len() != count * 2 {
        return Err(PackError::Corrupt("heightmap size does not match header"));
    }
    let (low, high) = planes.split_at(count);
    let mut heights = Vec::with_capacity(count);
    for (index, (&low, &high)) in low.iter().zip(high).enumerate() {
        let miss = unfold(u16::from_le_bytes([low, high]));
        let predicted = predict(&heights, resolution, index);
        heights.push(miss.wrapping_add(predicted));
    }
    Ok(heights)
}
