//! Lightweight JSON index (`packed_maps/manifest.json`) for static web hosts
//! and offline PWA caching.

use serde::{Deserialize, Serialize};

pub const MANIFEST_VERSION: u32 = 1;

/// Returns `true` for safe catalog map IDs (`[a-z0-9_-]+`), blocking path/URL traversal.
pub fn is_valid_map_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapManifestEntry {
    /// Catalog map ID (matches `data/maps.toml` and `<id>.prmap`).
    pub id: String,
    /// Display title (e.g. `"Muttrah City 2"`).
    pub name: String,
    /// Map edge length in meters (e.g. `2048`).
    pub size: u32,
    /// Packed `.prmap` file size in bytes.
    pub bytes: u64,
    /// Optional packed `.prdsm` building-height sidecar size in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dsm_bytes: Option<u64>,
    /// Optional packed `.prroad` road-class sidecar size in bytes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roads_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapManifest {
    pub version: u32,
    pub maps: Vec<MapManifestEntry>,
}

impl MapManifest {
    pub fn new(mut maps: Vec<MapManifestEntry>) -> Self {
        maps.sort_by(|a, b| a.id.cmp(&b.id));
        Self {
            version: MANIFEST_VERSION,
            maps,
        }
    }

    pub fn from_json(text: &str) -> Result<Self, String> {
        let mut manifest: Self =
            serde_json::from_str(text).map_err(|e| format!("invalid map manifest: {e}"))?;
        if manifest.version != MANIFEST_VERSION {
            return Err(format!(
                "unsupported map manifest version {}",
                manifest.version
            ));
        }
        if let Some(bad) = manifest.maps.iter().find(|e| !is_valid_map_id(&e.id)) {
            return Err(format!("invalid map id in manifest: {:?}", bad.id));
        }
        manifest.maps.sort_by(|a, b| a.id.cmp(&b.id));
        if let Some(dup) = manifest.maps.windows(2).find(|w| w[0].id == w[1].id) {
            return Err(format!("duplicate map id in manifest: {:?}", dup[0].id));
        }
        Ok(manifest)
    }

    pub fn to_json_pretty(&self) -> Result<String, String> {
        serde_json::to_string_pretty(self).map_err(|e| format!("manifest serialize: {e}"))
    }

    pub fn map_ids(&self) -> Vec<String> {
        self.maps.iter().map(|entry| entry.id.clone()).collect()
    }
}

/// Format `fallujah_west` as `Fallujah West`.
pub fn pretty_map_name(id: &str) -> String {
    id.split('_')
        .map(|word| {
            let mut letters = word.chars();
            letters.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(letters).collect()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}
