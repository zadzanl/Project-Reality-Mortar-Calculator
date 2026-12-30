//! Android `NativeActivity` entry point (`libpr_mortar.so`), APK `AssetManager`
//! + app-storage `MapProvider`, `WindowInsets` bridge, and OpenGL ES resume guard.
//!
//! Only compiles active code on `target_os = "android"`; non-Android workspace
//! checks stay instant and zero-overhead.

#[cfg(target_os = "android")]
mod android_impl {
    use std::collections::BTreeSet;
    use std::ffi::{c_void, CString};
    use std::fs;
    use std::io::Read;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
    use std::sync::Arc;
    use std::thread;

    use android_activity::AndroidApp;
    use eframe::egui::Ui;
    use pr_app::app::{CalcApp, SafeInsets, StartError};
    use pr_app::cli::Args;
    use pr_assets::{
        DsmCallback, MapManifest, MapProvider, PackCallback, RoadsCallback, MAX_ROAD_PACK_BYTES,
    };

    /// Physical-pixel safe-area insets pushed from `MainActivity.java`.
    static INSET_TOP_PX: AtomicI32 = AtomicI32::new(0);
    static INSET_RIGHT_PX: AtomicI32 = AtomicI32::new(0);
    static INSET_BOTTOM_PX: AtomicI32 = AtomicI32::new(0);
    static INSET_LEFT_PX: AtomicI32 = AtomicI32::new(0);
    /// Set by `MainActivity.onResume()` after the first pause so active GL
    /// textures are re-uploaded cleanly and app-storage override folders are rescanned.
    static RESUME_PENDING: AtomicBool = AtomicBool::new(false);
    static HAS_PAUSED: AtomicBool = AtomicBool::new(false);

    #[unsafe(no_mangle)]
    pub extern "C" fn Java_com_projectreality_mortarcalculator_MainActivity_nativeSetSafeInsets(
        _env: *mut c_void,
        _class: *mut c_void,
        top: i32,
        right: i32,
        bottom: i32,
        left: i32,
    ) {
        INSET_TOP_PX.store(top.max(0), Ordering::Relaxed);
        INSET_RIGHT_PX.store(right.max(0), Ordering::Relaxed);
        INSET_BOTTOM_PX.store(bottom.max(0), Ordering::Relaxed);
        INSET_LEFT_PX.store(left.max(0), Ordering::Relaxed);
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn Java_com_projectreality_mortarcalculator_MainActivity_nativeOnPause(
        _env: *mut c_void,
        _class: *mut c_void,
    ) {
        HAS_PAUSED.store(true, Ordering::Release);
    }

    #[unsafe(no_mangle)]
    pub extern "C" fn Java_com_projectreality_mortarcalculator_MainActivity_nativeOnResume(
        _env: *mut c_void,
        _class: *mut c_void,
    ) {
        if HAS_PAUSED.load(Ordering::Acquire) {
            RESUME_PENDING.store(true, Ordering::Release);
        }
    }

    fn current_insets_px() -> [i32; 4] {
        [
            INSET_TOP_PX.load(Ordering::Relaxed),
            INSET_RIGHT_PX.load(Ordering::Relaxed),
            INSET_BOTTOM_PX.load(Ordering::Relaxed),
            INSET_LEFT_PX.load(Ordering::Relaxed),
        ]
    }

    /// Reads `.prmap` packs from app-specific external/internal storage (user
    /// overrides) and from uncompressed APK `assets/packed_maps/`.
    struct AndroidMapProvider {
        app: AndroidApp,
        storage_dirs: Vec<PathBuf>,
        bundled_maps: Vec<String>,
        display_dir: String,
    }

    impl AndroidMapProvider {
        fn new(app: AndroidApp) -> Self {
            let mut storage_dirs = Vec::new();
            let mut display_dir =
                "Android/data/com.projectreality.mortarcalculator/files/packed_maps".to_owned();

            if let Some(ext) = app.external_data_path() {
                let dir = ext.join("packed_maps");
                let _ = fs::create_dir_all(&dir);
                display_dir = dir.display().to_string();
                storage_dirs.push(dir);
            }
            if let Some(internal) = app.internal_data_path() {
                let dir = internal.join("packed_maps");
                if !storage_dirs.contains(&dir) {
                    storage_dirs.push(dir);
                }
            }

            let bundled_maps = read_bundled_asset(&app, "manifest.json")
                .ok()
                .and_then(|bytes| String::from_utf8(bytes).ok())
                .and_then(|json| MapManifest::from_json(&json).ok())
                .map(|manifest| manifest.map_ids())
                .unwrap_or_default();

            Self {
                app,
                storage_dirs,
                bundled_maps,
                display_dir,
            }
        }

        fn load_sidecar(
            &self,
            name: &str,
            ext: &str,
            max_bytes: usize,
            // DsmCallback and RoadsCallback are the same optional-sidecar shape.
            on_done: DsmCallback,
        ) {
            if !pr_assets::is_valid_map_id(name) {
                on_done(Err(format!("invalid map id '{name}'")));
                return;
            }
            let app = self.app.clone();
            let dirs = self.storage_dirs.clone();
            let filename = format!("{name}.{ext}");
            thread::spawn(move || {
                for dir in &dirs {
                    let candidate = dir.join(&filename);
                    if candidate.is_file() {
                        let result = pr_assets::read_file_capped(&candidate, max_bytes).map(Some);
                        on_done(result);
                        return;
                    }
                }
                let result = read_bundled_asset_capped(&app, &filename, max_bytes);
                on_done(result);
            });
        }
    }

    fn read_asset_bytes_capped(
        app: &AndroidApp,
        rel_path: &str,
        max_bytes: usize,
    ) -> Result<Option<Vec<u8>>, String> {
        let c_path = CString::new(rel_path).map_err(|e| format!("invalid asset path: {e}"))?;
        let manager = app.asset_manager();
        let Some(asset) = manager.open(&c_path) else {
            return Ok(None);
        };
        let mut bytes = Vec::new();
        asset
            .take((max_bytes as u64).saturating_add(1))
            .read_to_end(&mut bytes)
            .map_err(|e| format!("read APK asset {rel_path}: {e}"))?;
        if bytes.len() > max_bytes {
            return Err(format!(
                "APK asset {rel_path} exceeded {max_bytes}-byte limit"
            ));
        }
        Ok(Some(bytes))
    }

    /// Reads an optional asset from `assets/packed_maps/<file>` or `assets/<file>`.
    fn read_bundled_asset_capped(
        app: &AndroidApp,
        filename: &str,
        max_bytes: usize,
    ) -> Result<Option<Vec<u8>>, String> {
        let nested = format!("packed_maps/{filename}");
        if let Some(bytes) = read_asset_bytes_capped(app, &nested, max_bytes)? {
            return Ok(Some(bytes));
        }
        read_asset_bytes_capped(app, filename, max_bytes)
    }

    /// Reads a required asset from `assets/packed_maps/<file>` or `assets/<file>`.
    fn read_bundled_asset(app: &AndroidApp, filename: &str) -> Result<Vec<u8>, String> {
        read_bundled_asset_capped(app, filename, pr_assets::MAX_PACK_BYTES)?
            .ok_or_else(|| format!("APK asset not found: {filename}"))
    }

    fn list_prmap_stems(dir: &Path, out: &mut BTreeSet<String>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file() && path.extension().is_some_and(|ext| ext == "prmap") {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    if pr_assets::is_valid_map_id(stem) {
                        out.insert(stem.to_owned());
                    }
                }
            }
        }
    }

    impl MapProvider for AndroidMapProvider {
        fn list_maps(&self) -> Vec<String> {
            let mut names = BTreeSet::new();
            for dir in &self.storage_dirs {
                list_prmap_stems(dir, &mut names);
            }
            for id in &self.bundled_maps {
                names.insert(id.clone());
            }
            names.into_iter().collect()
        }

        fn load_pack(&self, name: &str, on_done: PackCallback) {
            if !pr_assets::is_valid_map_id(name) {
                on_done(Err(format!("invalid map id '{name}'")));
                return;
            }
            let app = self.app.clone();
            let dirs = self.storage_dirs.clone();
            let filename = format!("{name}.prmap");
            thread::spawn(move || {
                for dir in &dirs {
                    let candidate = dir.join(&filename);
                    if candidate.is_file() {
                        let result = pr_assets::read_file_capped(
                            &candidate,
                            pr_assets::MAX_PACK_BYTES,
                        );
                        on_done(result);
                        return;
                    }
                }
                let result = read_bundled_asset(&app, &filename);
                on_done(result);
            });
        }

        fn load_dsm(&self, name: &str, on_done: DsmCallback) {
            self.load_sidecar(name, "prdsm", pr_assets::MAX_DSM_PACK_BYTES, on_done);
        }

        fn load_roads(&self, name: &str, on_done: RoadsCallback) {
            self.load_sidecar(name, "prroad", MAX_ROAD_PACK_BYTES, on_done);
        }

        fn describe(&self) -> String {
            self.display_dir.clone()
        }
    }

    struct AndroidCalcApp {
        inner: CalcApp,
        last_insets_px: [i32; 4],
        last_ppp: f32,
    }

    impl AndroidCalcApp {
        fn new(
            cc: &eframe::CreationContext<'_>,
            provider: Arc<dyn MapProvider>,
        ) -> Result<Self, StartError> {
            let inner = CalcApp::with_provider(cc, Args::default(), Some(provider))?;
            Ok(Self {
                inner,
                last_insets_px: [-1; 4],
                last_ppp: 0.0,
            })
        }
    }

    impl eframe::App for AndroidCalcApp {
        fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
            let ctx = ui.ctx().clone();
            let ppp = ctx.pixels_per_point().max(1.0);
            let raw = current_insets_px();
            if raw != self.last_insets_px || (ppp - self.last_ppp).abs() > 1e-3 {
                self.inner.set_safe_insets(SafeInsets {
                    top: raw[0] as f32 / ppp,
                    right: raw[1] as f32 / ppp,
                    bottom: raw[2] as f32 / ppp,
                    left: raw[3] as f32 / ppp,
                });
                self.last_insets_px = raw;
                self.last_ppp = ppp;
            }
            if !self.inner.is_loading_map() && RESUME_PENDING.swap(false, Ordering::AcqRel) {
                self.inner.refresh_maps(&ctx);
                self.inner.reload_active_map(&ctx);
            }
            self.inner.ui(ui, frame);
        }

        fn save(&mut self, storage: &mut dyn eframe::Storage) {
            self.inner.save(storage);
        }

        fn persist_egui_memory(&self) -> bool {
            self.inner.persist_egui_memory()
        }
    }

    #[unsafe(no_mangle)]
    pub fn android_main(app: AndroidApp) {
        HAS_PAUSED.store(false, Ordering::Release);
        RESUME_PENDING.store(false, Ordering::Release);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let persistence_path = app.internal_data_path().map(|p| p.join("state.ron"));
            let provider: Arc<dyn MapProvider> = Arc::new(AndroidMapProvider::new(app.clone()));
            let options = eframe::NativeOptions {
                android_app: Some(app),
                persistence_path,
                ..Default::default()
            };
            let _ = eframe::run_native(
                "pr-mortar",
                options,
                Box::new(move |cc| Ok(Box::new(AndroidCalcApp::new(cc, provider)?))),
            );
        }));
        if result.is_err() {
            // Unwinding across the C NativeActivity boundary is UB under dev panic=unwind.
            std::process::abort();
        }
    }
}
