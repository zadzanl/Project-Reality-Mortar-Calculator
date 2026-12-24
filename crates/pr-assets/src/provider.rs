//! Platform-agnostic `.prmap` storage abstraction.
//!
//! Desktop targets read from filesystem directories ([`DirMapProvider`]),
//! tests and embedded bundles can use [`MemoryMapProvider`], and Android / WASM
//! targets implement [`MapProvider`] over `AssetManager` or browser `fetch()`.

use std::collections::BTreeMap;
#[cfg(not(target_arch = "wasm32"))]
use std::fs;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::thread;

/// Callback receiving raw `.prmap` bytes (or a human-readable error).
pub type PackCallback = Box<dyn FnOnce(Result<Vec<u8>, String>) + Send>;

/// Source of `.prmap` map packs for any platform (desktop, Android, WASM).
pub trait MapProvider: Send + Sync {
    /// Available map IDs (matching `data/maps.toml` keys), sorted.
    fn list_maps(&self) -> Vec<String>;

    /// Load the raw `.prmap` bytes for `name` and deliver them to `on_done`.
    ///
    /// Implementations should perform blocking I/O off the UI thread (e.g. a
    /// background thread on native, or `spawn_local(fetch)` on `wasm32`).
    fn load_pack(&self, name: &str, on_done: PackCallback);

    /// Short description of where maps come from (shown in diagnostics).
    fn describe(&self) -> String;
}

/// In-memory provider backed by preloaded `.prmap` byte slices.
/// Works identically on native, Android, and `wasm32` (and in headless tests).
#[derive(Debug, Default, Clone)]
pub struct MemoryMapProvider {
    packs: BTreeMap<String, Vec<u8>>,
}

impl MemoryMapProvider {
    pub fn new(packs: BTreeMap<String, Vec<u8>>) -> Self {
        Self { packs }
    }

    pub fn insert(&mut self, name: impl Into<String>, bytes: Vec<u8>) {
        self.packs.insert(name.into(), bytes);
    }
}

impl MapProvider for MemoryMapProvider {
    fn list_maps(&self) -> Vec<String> {
        self.packs.keys().cloned().collect()
    }

    fn load_pack(&self, name: &str, on_done: PackCallback) {
        let result = self
            .packs
            .get(name)
            .cloned()
            .ok_or_else(|| format!("map pack '{name}' not found in memory provider"));
        on_done(result);
    }

    fn describe(&self) -> String {
        format!("in-memory ({} maps)", self.packs.len())
    }
}

#[cfg(not(target_arch = "wasm32"))]
const MAP_SUBDIRS: [&str; 2] = ["packed_maps", "maps"];

#[cfg(not(target_arch = "wasm32"))]
fn has_prmap_files(folder: &Path) -> bool {
    fs::read_dir(folder).is_ok_and(|entries| {
        entries
            .flatten()
            .any(|entry| entry.path().extension().is_some_and(|e| e == "prmap"))
    })
}

/// Per-user OS application data roots for `pr-fire-support` (stdlib only, no extra crates).
#[cfg(not(target_arch = "wasm32"))]
pub fn app_data_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    #[cfg(target_os = "windows")]
    {
        if let Some(dir) = std::env::var_os("APPDATA") {
            roots.push(PathBuf::from(dir).join("pr-fire-support"));
        }
        if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
            roots.push(PathBuf::from(dir).join("pr-fire-support"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            roots.push(
                PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("pr-fire-support"),
            );
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            roots.push(PathBuf::from(xdg).join("pr-fire-support"));
        }
        if let Some(home) = std::env::var_os("HOME") {
            roots.push(
                PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join("pr-fire-support"),
            );
        }
    }
    roots
}

/// Canonical per-user directory where users can drop `.prmap` files.
#[cfg(not(target_arch = "wasm32"))]
pub fn user_maps_dir() -> Option<PathBuf> {
    app_data_roots()
        .into_iter()
        .next()
        .map(|root| root.join("packed_maps"))
}

/// Ordered candidate map directories for desktop auto-discovery:
/// 1. Explicit `--maps` override (sole entry if given)
/// 2. Executable directory (`packed_maps/`, `maps/`)
/// 3. macOS `.app` bundle `Contents/Resources/` (`packed_maps/`, `maps/`)
/// 4. Current working directory (`packed_maps/`, `maps/`)
/// 5. OS app-data directory (`packed_maps/`, `maps/`)
#[cfg(not(target_arch = "wasm32"))]
pub fn candidate_map_dirs(explicit: Option<&Path>) -> Vec<PathBuf> {
    if let Some(folder) = explicit {
        return vec![folder.to_path_buf()];
    }
    let mut roots = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            roots.push(exe_dir.to_path_buf());
            // Inside a macOS `PR Fire Support.app/Contents/MacOS/pr-fire-support` bundle,
            // bundled map packs live in `Contents/Resources/`.
            if exe_dir.file_name().is_some_and(|n| n == "MacOS") {
                if let Some(contents) = exe_dir.parent() {
                    roots.push(contents.join("Resources"));
                }
            }
        }
    }
    roots.push(PathBuf::from("."));
    roots.extend(app_data_roots());

    let mut dirs = Vec::with_capacity(roots.len() * MAP_SUBDIRS.len());
    for root in roots {
        for sub in MAP_SUBDIRS {
            let candidate = root.join(sub);
            if !dirs.contains(&candidate) {
                dirs.push(candidate);
            }
        }
    }
    dirs
}

/// Find the first directory containing at least one `.prmap` archive.
/// If `explicit` is supplied, returns it directly so missing-dir errors stay clear.
#[cfg(not(target_arch = "wasm32"))]
pub fn discover_maps_dir(explicit: Option<&Path>) -> Option<PathBuf> {
    if let Some(folder) = explicit {
        return Some(folder.to_path_buf());
    }
    candidate_map_dirs(None)
        .into_iter()
        .find(|dir| has_prmap_files(dir))
}

/// Desktop filesystem `.prmap` provider reading from a directory on disk.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
pub struct DirMapProvider {
    dir: PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl DirMapProvider {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn discover(explicit: Option<&Path>) -> Option<Self> {
        discover_maps_dir(explicit).map(Self::new)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Synchronous read helper for CLI tools and tests.
    pub fn read_pack_sync(&self, name: &str) -> Result<Vec<u8>, String> {
        let path = self.dir.join(format!("{name}.prmap"));
        fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl MapProvider for DirMapProvider {
    fn list_maps(&self) -> Vec<String> {
        let Ok(entries) = fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter_map(|entry| {
                let path = entry.path();
                if path.is_file() && path.extension().is_some_and(|ext| ext == "prmap") {
                    path.file_stem()
                        .and_then(|s| s.to_str())
                        .map(str::to_owned)
                } else {
                    None
                }
            })
            .collect();
        names.sort();
        names
    }

    fn load_pack(&self, name: &str, on_done: PackCallback) {
        let path = self.dir.join(format!("{name}.prmap"));
        thread::spawn(move || {
            let result = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()));
            on_done(result);
        });
    }

    fn describe(&self) -> String {
        self.dir.display().to_string()
    }
}

/// Async browser `fetch()` provider for `wasm32` targets.
///
/// Reads `manifest.json` once at startup to learn available map IDs, then
/// fetches individual `<id>.prmap` files on demand via `spawn_local` (cached
/// offline by the PWA Service Worker).
#[cfg(target_arch = "wasm32")]
#[derive(Debug, Clone)]
pub struct FetchMapProvider {
    base_url: String,
    maps: Vec<String>,
}

#[cfg(target_arch = "wasm32")]
impl FetchMapProvider {
    pub fn new(base_url: impl Into<String>, maps: Vec<String>) -> Self {
        Self {
            base_url: base_url.into(),
            maps,
        }
    }

    /// Fetch `<base_url>/manifest.json` and build a provider from its map IDs.
    pub async fn from_manifest_url(base_url: impl Into<String>) -> Result<Self, String> {
        let base_url = base_url.into();
        let url = format!("{}/manifest.json", base_url.trim_end_matches('/'));
        let bytes = fetch_bytes(&url).await?;
        let text = String::from_utf8(bytes)
            .map_err(|e| format!("{url}: invalid UTF-8 ({e})"))?;
        let manifest = crate::MapManifest::from_json(&text)?;
        Ok(Self::new(base_url, manifest.map_ids()))
    }
}

#[cfg(target_arch = "wasm32")]
impl MapProvider for FetchMapProvider {
    fn list_maps(&self) -> Vec<String> {
        self.maps.clone()
    }

    fn load_pack(&self, name: &str, on_done: PackCallback) {
        let url = format!("{}/{name}.prmap", self.base_url.trim_end_matches('/'));
        wasm_bindgen_futures::spawn_local(async move {
            let result = fetch_bytes(&url).await;
            on_done(result);
        });
    }

    fn describe(&self) -> String {
        format!("web ({}, {} maps)", self.base_url, self.maps.len())
    }
}

#[cfg(target_arch = "wasm32")]
async fn fetch_bytes(url: &str) -> Result<Vec<u8>, String> {
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;

    let window = web_sys::window().ok_or_else(|| "browser window unavailable".to_owned())?;
    let init = web_sys::RequestInit::new();
    init.set_method("GET");
    init.set_mode(web_sys::RequestMode::SameOrigin);
    let value = JsFuture::from(window.fetch_with_str_and_init(url, &init))
        .await
        .map_err(|e| format!("fetch {url} failed: {e:?}"))?;
    let response: web_sys::Response = value
        .dyn_into()
        .map_err(|_| format!("fetch {url}: unexpected response object"))?;
    if !response.ok() {
        return Err(format!(
            "fetch {url}: HTTP {} {}",
            response.status(),
            response.status_text()
        ));
    }
    let promise = response
        .array_buffer()
        .map_err(|e| format!("fetch {url}: arrayBuffer error ({e:?})"))?;
    let buffer = JsFuture::from(promise)
        .await
        .map_err(|e| format!("fetch {url}: body read error ({e:?})"))?;
    Ok(js_sys::Uint8Array::new(&buffer).to_vec())
}
