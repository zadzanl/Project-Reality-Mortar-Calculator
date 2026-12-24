//! Compact deflate-compressed Dome of Death (DOD) layer bundle (`data/dod_layers.bin`).

use miniz_oxide::deflate::compress_to_vec;
use miniz_oxide::inflate::decompress_to_vec_with_limit;
use pr_core::DodCatalog;

use crate::PackError;

const DOD_MAGIC: &[u8; 8] = b"PRDOD\x01\0\0";
const MAX_JSON_BYTES: usize = 4 * 1024 * 1024;
const BUNDLED_DOD_LAYERS: &[u8] = include_bytes!("../../../data/dod_layers.bin");

/// Compress a [`DodCatalog`] into a versioned `PRDOD` binary blob.
pub fn encode_dod_catalog(catalog: &DodCatalog) -> Result<Vec<u8>, PackError> {
    let json = serde_json::to_vec(catalog).map_err(|_| PackError::Corrupt("dod json encode"))?;
    let deflated = compress_to_vec(&json, 9);
    let mut out = Vec::with_capacity(DOD_MAGIC.len() + deflated.len());
    out.extend_from_slice(DOD_MAGIC);
    out.extend_from_slice(&deflated);
    Ok(out)
}

/// Decompress and parse a `PRDOD` binary blob.
pub fn decode_dod_catalog(bytes: &[u8]) -> Result<DodCatalog, PackError> {
    if !bytes.starts_with(DOD_MAGIC) {
        return Err(PackError::NotAPack);
    }
    let json = decompress_to_vec_with_limit(&bytes[DOD_MAGIC.len()..], MAX_JSON_BYTES)
        .map_err(|_| PackError::Corrupt("dod layers do not decompress"))?;
    serde_json::from_slice(&json).map_err(|_| PackError::Corrupt("dod json malformed"))
}

/// Load the bundled PR:BF2 Dome of Death catalog compiled into the app.
pub fn load_default_dod_catalog() -> Result<DodCatalog, PackError> {
    decode_dod_catalog(BUNDLED_DOD_LAYERS)
}
