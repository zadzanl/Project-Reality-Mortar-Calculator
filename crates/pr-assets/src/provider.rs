//! Platform-agnostic `.prmap` storage abstraction.
//!
//! Desktop targets read from filesystem directories ([`DirMapProvider`]),
//! tests and embedded bundles can use [`MemoryMapProvider`], and Android / WASM
//! targets implement [`MapProvider`] over `AssetManager` or browser `fetch()`.

use std::collections::BTreeMap;
#[cfg(not(target_arch = "wasm32"))]
use std::collections::BTreeSet;
#[cfg(not(target_arch = "wasm32"))]
use std::fs;
#[cfg(not(target_arch = "wasm32"))]
use std::io::Read;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};
#[cfg(not(target_arch = "wasm32"))]
use std::thread;

/// Read a file up to `max_bytes`, rejecting oversized metadata or growing files
/// before unbounded memory allocation.
#[cfg(not(target_arch = "wasm32"))]
pub fn read_file_capped(path: &Path, max_bytes: usize) -> Result<Vec<u8>, String> {
    let meta = fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if !meta.is_file() {
        return Err(format!("{}: not a regular file", path.display()));
    }
    if meta.len() > max_bytes as u64 {
        return Err(format!(
            "{}: file too large ({} bytes, max {max_bytes})",
            path.display(),
            meta.len()
        ));
    }
    let file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut bytes = Vec::with_capacity((meta.len() as usize).min(max_bytes));
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() > max_bytes {
        return Err(format!(
            "{}: file exceeded {max_bytes}-byte limit",
            path.display()
        ));
    }
    Ok(bytes)
}

/// Callback receiving raw `.prmap` bytes (or a human-readable error).
pub type PackCallback = Box<dyn FnOnce(Result<Vec<u8>, String>) + Send>;

/// Callback receiving optional raw `.prdsm` bytes (`Ok(None)` when absent).
pub type DsmCallback = Box<dyn FnOnce(Result<Option<Vec<u8>>, String>) + Send>;

/// Callback receiving optional raw `.prroad` bytes (`Ok(None)` when absent).
pub type RoadsCallback = Box<dyn FnOnce(Result<Option<Vec<u8>>, String>) + Send>;

type SidecarCallback = Box<dyn FnOnce(Result<Option<Vec<u8>>, String>) + Send>;

/// Source of `.prmap` map packs for any platform (desktop, Android, WASM).
pub trait MapProvider: Send + Sync {
    /// Available map IDs (matching `data/maps.toml` keys), sorted.
    fn list_maps(&self) -> Vec<String>;

    /// Load the raw `.prmap` bytes for `name` and deliver them to `on_done`.
    ///
    /// Implementations should perform blocking I/O off the UI thread (e.g. a
    /// background thread on native, or `spawn_local(fetch)` on `wasm32`).
    fn load_pack(&self, name: &str, on_done: PackCallback);

    /// Load optional raw `.prdsm` building-height sidecar bytes for `name`.
    ///
    /// Returns `Ok(None)` when the map has no `.prdsm` sidecar, or `Err` on
    /// invalid map IDs or I/O / size-limit errors.
    fn load_dsm(&self, name: &str, on_done: DsmCallback) {
        if !crate::is_valid_map_id(name) {
            on_done(Err(format!("invalid map id '{name}'")));
            return;
        }
        on_done(Ok(None));
    }

    /// Load optional raw `.prroad` road-class sidecar bytes for `name`.
    ///
    /// Returns `Ok(None)` when the map has no `.prroad` sidecar, or `Err` on
    /// invalid map IDs or I/O / size-limit errors.
    fn load_roads(&self, name: &str, on_done: RoadsCallback) {
        if !crate::is_valid_map_id(name) {
            on_done(Err(format!("invalid map id '{name}'")));
            return;
        }
        on_done(Ok(None));
    }

    /// Short description of where maps come from (shown in diagnostics).
    fn describe(&self) -> String;
}

/// In-memory provider backed by preloaded `.prmap` and optional `.prdsm` / `.prroad` byte slices.
/// Works identically on native, Android, and `wasm32` (and in headless tests).
#[derive(Debug, Default, Clone)]
pub struct MemoryMapProvider {
    packs: BTreeMap<String, Vec<u8>>,
    dsms: BTreeMap<String, Vec<u8>>,
    roads: BTreeMap<String, Vec<u8>>,
}

impl MemoryMapProvider {
    pub fn new(packs: BTreeMap<String, Vec<u8>>) -> Self {
        Self {
            packs,
            dsms: BTreeMap::new(),
            roads: BTreeMap::new(),
        }
    }

    pub fn insert(&mut self, name: impl Into<String>, bytes: Vec<u8>) {
        self.packs.insert(name.into(), bytes);
    }

    pub fn insert_dsm(&mut self, name: impl Into<String>, bytes: Vec<u8>) {
        self.dsms.insert(name.into(), bytes);
    }

    pub fn insert_roads(&mut self, name: impl Into<String>, bytes: Vec<u8>) {
        self.roads.insert(name.into(), bytes);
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

    fn load_dsm(&self, name: &str, on_done: DsmCallback) {
        if !crate::is_valid_map_id(name) {
            on_done(Err(format!("invalid map id '{name}'")));
            return;
        }
        on_done(Ok(self.dsms.get(name).cloned()));
    }

    fn load_roads(&self, name: &str, on_done: RoadsCallback) {
        if !crate::is_valid_map_id(name) {
            on_done(Err(format!("invalid map id '{name}'")));
            return;
        }
        let result = match self.roads.get(name) {
            Some(bytes) if bytes.len() > crate::MAX_ROAD_PACK_BYTES => Err(format!(
                "road pack '{name}' exceeds {}-byte limit",
                crate::MAX_ROAD_PACK_BYTES
            )),
            Some(bytes) => Ok(Some(bytes.clone())),
            None => Ok(None),
        };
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

/// Per-user OS application data roots for `pr-mortar` (stdlib only, no extra crates).
#[cfg(not(target_arch = "wasm32"))]
pub fn app_data_roots() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    #[cfg(target_os = "windows")]
    {
        if let Some(dir) = std::env::var_os("APPDATA") {
            roots.push(PathBuf::from(dir).join("pr-mortar"));
        }
        if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
            roots.push(PathBuf::from(dir).join("pr-mortar"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            roots.push(
                PathBuf::from(home)
                    .join("Library")
                    .join("Application Support")
                    .join("pr-mortar"),
            );
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            roots.push(PathBuf::from(xdg).join("pr-mortar"));
        }
        if let Some(home) = std::env::var_os("HOME") {
            roots.push(
                PathBuf::from(home)
                    .join(".local")
                    .join("share")
                    .join("pr-mortar"),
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
/// 2. Per-user OS app-data directories (`packed_maps/`, `maps/`) — user overrides take priority
/// 3. Current working directory (`packed_maps/`, `maps/`)
/// 4. Bundled install directories relative to the executable:
///    - `<exe_dir>` (Windows installer / portable archive)
///    - `<exe_dir>/../Resources` (macOS `.app` bundle)
///    - `<exe_dir>/../share/pr-mortar`, `$APPDIR/usr/share/pr-mortar`, `/usr/share/pr-mortar`
///      (Linux `.deb` / `.rpm` / `.pkg.tar.zst` / `.AppImage`)
#[cfg(not(target_arch = "wasm32"))]
pub fn candidate_map_dirs(explicit: Option<&Path>) -> Vec<PathBuf> {
    if let Some(folder) = explicit {
        return vec![folder.to_path_buf()];
    }
    let mut roots = Vec::new();
    roots.extend(app_data_roots());
    roots.push(PathBuf::from("."));
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            roots.push(exe_dir.to_path_buf());
            // Inside a macOS `PR Mortar Calculator.app/Contents/MacOS/pr-mortar` bundle,
            // bundled map packs live in `Contents/Resources/`.
            if exe_dir.file_name().is_some_and(|n| n == "MacOS") {
                if let Some(contents) = exe_dir.parent() {
                    roots.push(contents.join("Resources"));
                }
            }
            // Inside a Linux FHS prefix (`/usr/bin/pr-mortar`) or AppImage
            // (`<AppDir>/usr/bin/pr-mortar`), bundled maps live in `../share/pr-mortar/`.
            #[cfg(all(unix, not(target_os = "macos")))]
            if exe_dir.file_name().is_some_and(|n| n == "bin") {
                if let Some(prefix) = exe_dir.parent() {
                    roots.push(prefix.join("share").join("pr-mortar"));
                }
            }
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Some(appdir) = std::env::var_os("APPDIR").filter(|v| !v.is_empty()) {
            roots.push(PathBuf::from(appdir).join("usr").join("share").join("pr-mortar"));
        }
        roots.push(PathBuf::from("/usr/share/pr-mortar"));
    }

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

/// Desktop filesystem `.prmap` provider reading from one or more ordered
/// directories (earlier entries override later ones per map ID, so user maps in
/// OS app-data seamlessly override bundled installer maps without hiding the rest).
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
pub struct DirMapProvider {
    dirs: Vec<PathBuf>,
}

#[cfg(not(target_arch = "wasm32"))]
impl DirMapProvider {
    pub fn new(dir: PathBuf) -> Self {
        Self { dirs: vec![dir] }
    }

    /// Build a layered provider where earlier directories take priority per map ID.
    pub fn from_dirs(dirs: Vec<PathBuf>) -> Option<Self> {
        (!dirs.is_empty()).then_some(Self { dirs })
    }

    pub fn discover(explicit: Option<&Path>) -> Option<Self> {
        if let Some(folder) = explicit {
            return Some(Self::new(folder.to_path_buf()));
        }
        let found: Vec<PathBuf> = candidate_map_dirs(None)
            .into_iter()
            .filter(|dir| has_prmap_files(dir))
            .collect();
        Self::from_dirs(found)
    }

    pub fn dir(&self) -> &Path {
        &self.dirs[0]
    }

    fn resolve_pack(&self, name: &str) -> Result<PathBuf, String> {
        if !crate::is_valid_map_id(name) {
            return Err(format!("invalid map id '{name}'"));
        }
        let filename = format!("{name}.prmap");
        if let Some(path) = self
            .dirs
            .iter()
            .map(|dir| dir.join(&filename))
            .find(|p| p.is_file())
        {
            return Ok(path);
        }
        Ok(self.dirs[0].join(filename))
    }

    fn resolve_sidecar(&self, name: &str, ext: &str) -> Result<Option<PathBuf>, String> {
        if !crate::is_valid_map_id(name) {
            return Err(format!("invalid map id '{name}'"));
        }
        let filename = format!("{name}.{ext}");
        Ok(self
            .dirs
            .iter()
            .map(|dir| dir.join(&filename))
            .find(|p| p.is_file()))
    }

    fn read_sidecar_sync(
        &self,
        name: &str,
        ext: &str,
        max_bytes: usize,
    ) -> Result<Option<Vec<u8>>, String> {
        let Some(path) = self.resolve_sidecar(name, ext)? else {
            return Ok(None);
        };
        read_optional_file_capped(&path, max_bytes)
    }

    fn load_sidecar(
        &self,
        name: &str,
        ext: &str,
        max_bytes: usize,
        on_done: SidecarCallback,
    ) {
        let path = match self.resolve_sidecar(name, ext) {
            Ok(Some(path)) => path,
            Ok(None) => {
                on_done(Ok(None));
                return;
            }
            Err(err) => {
                on_done(Err(err));
                return;
            }
        };
        thread::spawn(move || {
            let result = read_optional_file_capped(&path, max_bytes);
            on_done(result);
        });
    }

    /// Synchronous read helper for CLI tools and tests.
    pub fn read_pack_sync(&self, name: &str) -> Result<Vec<u8>, String> {
        let path = self.resolve_pack(name)?;
        read_file_capped(&path, crate::MAX_PACK_BYTES)
    }

    /// Synchronous read helper for optional `.prdsm` sidecars (`Ok(None)` when absent).
    pub fn read_dsm_sync(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        self.read_sidecar_sync(name, "prdsm", crate::MAX_DSM_PACK_BYTES)
    }

    /// Synchronous read helper for optional `.prroad` sidecars (`Ok(None)` when absent).
    pub fn read_roads_sync(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        self.read_sidecar_sync(name, "prroad", crate::MAX_ROAD_PACK_BYTES)
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn read_optional_file_capped(path: &Path, max_bytes: usize) -> Result<Option<Vec<u8>>, String> {
    match fs::metadata(path) {
        Ok(_) => match read_file_capped(path, max_bytes) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(err) => {
                // Guard against concurrent deletion between `metadata` and `open`.
                if fs::metadata(path)
                    .err()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
                {
                    Ok(None)
                } else {
                    Err(err)
                }
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl MapProvider for DirMapProvider {
    fn list_maps(&self) -> Vec<String> {
        let mut names = BTreeSet::new();
        for dir in &self.dirs {
            let Ok(entries) = fs::read_dir(dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_file() && path.extension().is_some_and(|ext| ext == "prmap") {
                    if let Some(stem) = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .filter(|stem| crate::is_valid_map_id(stem))
                    {
                        names.insert(stem.to_owned());
                    }
                }
            }
        }
        names.into_iter().collect()
    }

    fn load_pack(&self, name: &str, on_done: PackCallback) {
        let path = match self.resolve_pack(name) {
            Ok(path) => path,
            Err(err) => {
                on_done(Err(err));
                return;
            }
        };
        thread::spawn(move || {
            let result = read_file_capped(&path, crate::MAX_PACK_BYTES);
            on_done(result);
        });
    }

    fn load_dsm(&self, name: &str, on_done: DsmCallback) {
        self.load_sidecar(name, "prdsm", crate::MAX_DSM_PACK_BYTES, on_done);
    }

    fn load_roads(&self, name: &str, on_done: RoadsCallback) {
        self.load_sidecar(name, "prroad", crate::MAX_ROAD_PACK_BYTES, on_done);
    }

    fn describe(&self) -> String {
        self.dirs
            .iter()
            .map(|dir| dir.display().to_string())
            .collect::<Vec<_>>()
            .join(" + ")
    }
}

/// Maximum `.prmap` / manifest download size accepted by the WASM fetch helper (64 MiB).
#[cfg(target_arch = "wasm32")]
const MAX_FETCH_BYTES: usize = 64 * 1024 * 1024;
#[cfg(target_arch = "wasm32")]
const FETCH_TIMEOUT_MS: i32 = 15_000;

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
    expected_bytes: BTreeMap<String, u64>,
    expected_dsm_bytes: BTreeMap<String, u64>,
    expected_roads_bytes: BTreeMap<String, u64>,
}

#[cfg(target_arch = "wasm32")]
impl FetchMapProvider {
    pub fn new(base_url: impl Into<String>, maps: Vec<String>) -> Self {
        Self {
            base_url: base_url.into(),
            maps,
            expected_bytes: BTreeMap::new(),
            expected_dsm_bytes: BTreeMap::new(),
            expected_roads_bytes: BTreeMap::new(),
        }
    }

    /// Fetch `<base_url>/manifest.json` and build a provider from its map IDs.
    pub async fn from_manifest_url(base_url: impl Into<String>) -> Result<Self, String> {
        let base_url = base_url.into();
        let url = format!("{}/manifest.json", base_url.trim_end_matches('/'));
        let bytes = wasm_fetch_bytes(&url, 4 * 1024 * 1024, FETCH_TIMEOUT_MS, true).await?;
        let text = String::from_utf8(bytes)
            .map_err(|e| format!("{url}: invalid UTF-8 ({e})"))?;
        let manifest = crate::MapManifest::from_json(&text)?;
        let expected_bytes = manifest
            .maps
            .iter()
            .filter(|e| e.bytes > 0)
            .map(|e| (e.id.clone(), e.bytes))
            .collect();
        let expected_dsm_bytes = manifest
            .maps
            .iter()
            .filter_map(|e| {
                e.dsm_bytes
                    .filter(|&b| b > 0 && b <= crate::MAX_DSM_PACK_BYTES as u64)
                    .map(|b| (e.id.clone(), b))
            })
            .collect();
        let expected_roads_bytes = manifest
            .maps
            .iter()
            .filter_map(|e| {
                e.roads_bytes
                    .filter(|&b| b > 0 && b <= crate::MAX_ROAD_PACK_BYTES as u64)
                    .map(|b| (e.id.clone(), b))
            })
            .collect();
        Ok(Self {
            base_url,
            maps: manifest.map_ids(),
            expected_bytes,
            expected_dsm_bytes,
            expected_roads_bytes,
        })
    }
    fn load_sidecar(
        &self,
        name: &str,
        ext: &str,
        expected: Option<u64>,
        max_bytes: usize,
        on_done: SidecarCallback,
    ) {
        if !crate::is_valid_map_id(name) {
            on_done(Err(format!("invalid map id '{name}'")));
            return;
        }
        let Some(want) = expected else {
            on_done(Ok(None));
            return;
        };
        let url = format!(
            "{}/{name}.{ext}?v={want}",
            self.base_url.trim_end_matches('/')
        );
        wasm_bindgen_futures::spawn_local(async move {
            let result = wasm_fetch_bytes_inner(&url, max_bytes, FETCH_TIMEOUT_MS, true)
                .await
                .and_then(|(bytes, offline_legacy)| {
                    if !offline_legacy && bytes.len() as u64 != want {
                        return Err(format!(
                            "fetch {url}: size mismatch (got {} bytes, expected {want})",
                            bytes.len()
                        ));
                    }
                    Ok(Some(bytes))
                });
            on_done(result);
        });
    }
}

#[cfg(target_arch = "wasm32")]
impl MapProvider for FetchMapProvider {
    fn list_maps(&self) -> Vec<String> {
        self.maps.clone()
    }

    fn load_pack(&self, name: &str, on_done: PackCallback) {
        if !crate::is_valid_map_id(name) {
            on_done(Err(format!("invalid map id '{name}'")));
            return;
        }
        let expected = self.expected_bytes.get(name).copied();
        let base = format!("{}/{name}.prmap", self.base_url.trim_end_matches('/'));
        // Key by manifest byte count so in-place `.prmap` updates miss cache-first SW entries.
        let url = match expected {
            Some(want) => format!("{base}?v={want}"),
            None => base,
        };
        wasm_bindgen_futures::spawn_local(async move {
            let result = wasm_fetch_bytes_inner(&url, MAX_FETCH_BYTES, FETCH_TIMEOUT_MS, true)
                .await
                .and_then(|(bytes, offline_legacy)| {
                    if !offline_legacy {
                        if let Some(want) = expected {
                            if bytes.len() as u64 != want {
                                return Err(format!(
                                    "fetch {url}: size mismatch (got {} bytes, expected {want})",
                                    bytes.len()
                                ));
                            }
                        }
                    }
                    Ok(bytes)
                });
            on_done(result);
        });
    }

    fn load_dsm(&self, name: &str, on_done: DsmCallback) {
        self.load_sidecar(
            name,
            "prdsm",
            self.expected_dsm_bytes.get(name).copied(),
            crate::MAX_DSM_PACK_BYTES,
            on_done,
        );
    }

    fn load_roads(&self, name: &str, on_done: RoadsCallback) {
        self.load_sidecar(
            name,
            "prroad",
            self.expected_roads_bytes.get(name).copied(),
            crate::MAX_ROAD_PACK_BYTES,
            on_done,
        );
    }

    fn describe(&self) -> String {
        format!("web ({}, {} maps)", self.base_url, self.maps.len())
    }
}

#[cfg(target_arch = "wasm32")]
struct TimeoutGuard {
    window: web_sys::Window,
    timer_id: Option<i32>,
    _callback: wasm_bindgen::closure::Closure<dyn FnMut()>,
}

#[cfg(target_arch = "wasm32")]
impl Drop for TimeoutGuard {
    fn drop(&mut self) {
        if let Some(id) = self.timer_id.take() {
            self.window.clear_timeout_with_handle(id);
        }
    }
}

/// Shared browser `fetch()` helper with an RAII drop-safe timeout and size cap.
#[cfg(target_arch = "wasm32")]
pub async fn wasm_fetch_bytes(
    url: &str,
    max_bytes: usize,
    timeout_ms: i32,
    same_origin: bool,
) -> Result<Vec<u8>, String> {
    wasm_fetch_bytes_inner(url, max_bytes, timeout_ms, same_origin)
        .await
        .map(|(bytes, _)| bytes)
}

#[cfg(target_arch = "wasm32")]
async fn wasm_fetch_bytes_inner(
    url: &str,
    max_bytes: usize,
    timeout_ms: i32,
    same_origin: bool,
) -> Result<(Vec<u8>, bool), String> {
    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::JsCast;
    use wasm_bindgen_futures::JsFuture;

    let window = web_sys::window().ok_or_else(|| "browser window unavailable".to_owned())?;
    let controller = web_sys::AbortController::new()
        .map_err(|e| format!("fetch {url}: AbortController error ({e:?})"))?;
    let signal = controller.signal();
    let abort_ctrl = controller.clone();
    let abort_cb = Closure::once(move || abort_ctrl.abort());
    let timer_id = window
        .set_timeout_with_callback_and_timeout_and_arguments_0(
            abort_cb.as_ref().unchecked_ref(),
            timeout_ms,
        )
        .ok();
    let _timer_guard = TimeoutGuard {
        window: window.clone(),
        timer_id,
        _callback: abort_cb,
    };

    let init = web_sys::RequestInit::new();
    init.set_method("GET");
    if same_origin {
        init.set_mode(web_sys::RequestMode::SameOrigin);
    }
    init.set_signal(Some(&signal));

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
    let offline_legacy = response
        .headers()
        .get("x-pr-offline-legacy")
        .ok()
        .flatten()
        .is_some_and(|v| v == "1");
    if let Ok(Some(len_hdr)) = response.headers().get("content-length") {
        if let Ok(len) = len_hdr.parse::<u64>() {
            if len > max_bytes as u64 {
                return Err(format!("fetch {url}: response too large ({len} bytes)"));
            }
        }
    }
    // Stream chunks to enforce `max_bytes` even when Content-Length is missing,
    // hidden by CORS, or smaller than the decoded gzip/br payload.
    if let Some(body) = response.body() {
        let reader: web_sys::ReadableStreamDefaultReader = body
            .get_reader()
            .dyn_into()
            .map_err(|_| format!("fetch {url}: unexpected stream reader"))?;
        let mut out = Vec::new();
        loop {
            let step = JsFuture::from(reader.read())
                .await
                .map_err(|e| format!("fetch {url}: stream read error ({e:?})"))?;
            let done = js_sys::Reflect::get(&step, &"done".into())
                .ok()
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            if done {
                return Ok((out, offline_legacy));
            }
            let chunk_val = js_sys::Reflect::get(&step, &"value".into())
                .map_err(|e| format!("fetch {url}: missing chunk value ({e:?})"))?;
            let chunk = js_sys::Uint8Array::new(&chunk_val);
            let chunk_len = chunk.byte_length() as usize;
            if out.len().saturating_add(chunk_len) > max_bytes {
                controller.abort();
                let _ = reader.cancel();
                return Err(format!(
                    "fetch {url}: response exceeded {max_bytes}-byte limit"
                ));
            }
            let start = out.len();
            out.resize(start + chunk_len, 0);
            chunk.copy_to(&mut out[start..]);
        }
    }
    let promise = response
        .array_buffer()
        .map_err(|e| format!("fetch {url}: arrayBuffer error ({e:?})"))?;
    let buffer = JsFuture::from(promise)
        .await
        .map_err(|e| format!("fetch {url}: body read error ({e:?})"))?;
    let bytes = js_sys::Uint8Array::new(&buffer);
    if (bytes.byte_length() as usize) > max_bytes {
        return Err(format!(
            "fetch {url}: response exceeded {max_bytes}-byte limit"
        ));
    }
    Ok((bytes.to_vec(), offline_legacy))
}
