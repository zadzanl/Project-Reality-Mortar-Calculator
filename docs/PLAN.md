# Implementation Plan: PR Indirect Fire Calculator (Rust Rewrite)

> Pragmatic, incrementally verifiable roadmap. Keeps legacy source untouched on `main` and builds the Rust workspace in isolated crates so every phase has a hard verification gate.

---

## Workspace Layout

```text
Project-Reality-Mortar-Calculator/   (new branch: rewrite-rust)
├── docs/
│   ├── AUDIT.md                     # Completed codebase & asset audit
│   ├── golden_tests.json            # 27 verified test vectors from legacy JS
│   ├── PRD.md                       # Requirements & footprint budgets
│   └── PLAN.md                      # This roadmap
├── data/
│   └── weapons.toml                 # Editable Mortar, Grenadier & Rocket Techie profiles
├── Cargo.toml                       # Rust workspace + size-optimized [profile.release]
├── crates/
│   ├── pr-core/                     # Zero-UI ballistics, RK4, grid parser, heightmap, raycast
│   ├── pr-assets/                   # .prmap codec (WebP + delta/Zstd u16) + single-map loader
│   └── pr-app/                      # egui/eframe tactical UI (Desktop + Android + WASM)
└── tools/
    └── pack-maps/                   # CLI: processed_maps/ -> compact .prmap files + size report
```

*Legacy files (`calculator/`, `processed_maps/`, `android/`, `processor/`) remain intact on `main` (and untouched in `processed_maps/` as input for `pack-maps`) until release verification passes.*

---

## Phase 0: Audit, Branch Setup & Parity Lock
- [x] Inspect entire repository and produce `docs/AUDIT.md`.
- [x] Execute legacy JS engine to produce 27 verified cases in `docs/golden_tests.json`.
- [x] Populate `docs/PRD.md` and `docs/PLAN.md` from verified audit facts.
- [x] Confirm the 3 open decisions in `docs/PRD.md` §5 (verified from local PR:BF2 v1.9 archives: `data/map_overrides.toml`, `data/weapons.toml`, `docs/PR_WEAPONS_VERIFIED.md`, and exact `150/2048` minimap grid measurement).
- [x] Create isolated branch `git checkout -b rewrite-rust` before writing Rust code.

---

## Phase 1: Pure Core Engine (`crates/pr-core`) — COMPLETED
*Minimal dependencies: `serde`, `toml` only (zero UI/image/IO deps so it compiles cleanly everywhere including `wasm32`).*

- [x] **Workspace & Data Types:** `Cargo.toml`, `crates/pr-core`, `data/weapons.toml`, `data/map_overrides.toml`, `SolutionError` enum.
- [x] **Coordinate & Heightmap Core:** PR exact `150/2048` grid with centered sub-keypads + isolated `legacy_grid` adapter; Y-flipped `Heightmap` + `slope_along_azimuth_deg`.
- [x] **Analytic Mortar Solver + Golden Parity Gate:** All 27 golden cases pass within `1e-4`.
- [x] **RK4 Solver, Terrain Raycast & Dispersion:** Drag, rocket burn, TTL, chassis slope compensation, ridge obstruction raycast, dispersion ellipse, `< 1 ms` latency, zero clippy warnings.

---

## Phase 2: Compact Asset Pipeline (`crates/pr-assets` & `tools/pack-maps`) — COMPLETED
- [x] **`.prmap` Format (`crates/pr-assets`):** 20-byte header (`PRMAP\x01\0\0`, resolution, minimap len, heights len) + lossy WebP (q75) minimap + lossless 2D-predictor + zigzag-folded byte-split + deflate `u16` heightmap. All 4 roundtrip & corruption tests pass.
- [x] **Dynamic Contours (`crates/pr-app/src/contours.rs`):** Rendered on map load directly from the `u16` heightmap (5 m / 10 m intervals, heavy every 3rd line, light/dark ink selected by minimap brightness), eliminating all 60.61 MB of static `contourmap.png` files.
- [x] **Batch Packer (`tools/pack-maps`):** Multi-threaded packer refreshing `operation_thunder` from local PR:BF2 v1.9; all **84 PR 1.9 maps packed to 92.75 MB** (`<= 100 MB` budget, **73.6% smaller** than 351.42 MB).

---

## Phase 3: Tactical GUI & Interactive Map (`crates/pr-app`) — COMPLETED
- [x] **App Shell & Tactical Theme:** Low-glare dark/light themes, monospace tabular readouts, persisted preferences (isolated from screenshot runs), wide side-panel + narrow/mobile bottom-sheet layout, `--compact` always-on-top HUD (`400×210`).
- [x] **GPU Map Canvas:** Smooth pan/zoom-to-cursor (mouse wheel + hoverless touch pinch-zoom), pixel-exact PR `150/2048` + 1-keypad-offset grid overlay & sub-keypads, explicit `Target` / `New target` / `Shooter` tap-mode toolbar + desktop `Shift+Click` / `Ctrl+Click` / drag pins, multi-target list (`T1..T12`) + barrage line / creeping sheaf builder, range rings, white dispersion ellipse + splash circle, red `X` terrain-collision marker.
- [x] **Multi-Weapon Controls & Side View:** All 34 PR:BF2 v1.9 weapons (`Mortar` | `Grenadier` | `Vehicle` | `Rocket`) filtered by map faction/vehicle spawn with "All factions" toggle, exact linear-drag range-sight advice (`Sight for N m`), per-category standing/turret muzzle height, vehicle terrain-slope pitch compensation + manual tilt slider + tilt error hint, prominent `BLOCKED` warning + High-arc hint, split-arc 2D elevation cross-section, and `Copy call` (`Ctrl+C`).
- [x] **Verification:** 53/53 workspace tests pass (`pr-core` 17 [27 golden + 14 physics], `pr-assets` 4, `pr-app` 32), `cargo clippy --workspace --all-targets --all-features -- -D warnings` clean, visual screenshots inspected across all weapon classes & compact HUD.

---

## Phase 4: Stable Multi-Platform Release (Windows, Linux, macOS, Android & iOS PWA)
*Renderer: `eframe 0.38.1` with `glow` (OpenGL / OpenGL ES / WebGL2) across Desktop, Android, and WASM.*

### Phase 4A: Storage Abstraction & Desktop Release Polish — COMPLETED
- [x] **Map Auto-Discovery (`crates/pr-assets/src/provider.rs`):** Auto-discovers `packed_maps/` or `maps/` next to the executable, inside macOS `PR Mortar.app/Contents/Resources/`, current working directory, and OS app-data folders (`%APPDATA%\pr-mortar`, `%LOCALAPPDATA%\pr-mortar`, `~/Library/Application Support/pr-mortar`, `$XDG_DATA_HOME/pr-mortar` / `~/.local/share/pr-mortar`), keeping `--maps` as an explicit override.
- [x] **Platform-Agnostic `MapProvider` Trait (`crates/pr-assets`):** Callback-based `MapProvider` (`list_maps`, `load_pack`, `describe`) + `MemoryMapProvider` + `DirMapProvider`. `pr-app`'s `Loader` and `CalcApp::with_provider` have zero direct filesystem or thread coupling, ready for Android `AssetManager` and WASM `fetch()`.
- [x] **Weapon Data Gate:** Confirmed all 34 weapons in `data/weapons.toml` are PR:BF2 v1.9.0.1 `.tweak`-verified with calibrated linear drag `k = drag / (32 * mass)` and zero provisional entries remaining.
- [x] **Tag-Ready Desktop CI Release Workflow (`.github/workflows/build-native.yml`):** Tests + clippy on `ubuntu-22.04`, Windows `x86_64` `.zip`, Linux `x86_64` `.tar.gz` (`ubuntu-22.04` glibc 2.35+), macOS `arm64` & `x86_64` `.app` bundles, separate `pr-maps-pack.zip` (84 `.prmap` files), SHA-256 checksums, and GitHub Release publishing with macOS Gatekeeper notes.

### Phase 4B: Mobile-Responsive UI + Offline WASM PWA (Local Web + iOS) — COMPLETED
- [x] **Mobile-First Responsive Layout (`< 720 pt` width):** Permanent top live firing-solution bar (Azimuth, Elevation mils/deg, Distance, `BLOCKED`, `Copy`), collapsible bottom sheet with `>= 40 pt` touch targets and `SafeInsets` support, one-thumb Tap Mode bar (`Pan` | `Set Launcher` | `Set Target` | `Fit`, starting in safe `Pan` mode), and built-in 3-step touch Grid/Keypad picker (`A–M`, `1–13`, numpad `KP 1–9` + optional sub-KP) in `crates/pr-app/src/keypad.rs`.
- [x] **Async WASM Map Loading & Offline PWA (`web/` + `crates/pr-assets`):** `packed_maps/manifest.json` catalog emitted by `pack-maps` (`--manifest-only` supported), `FetchMapProvider` using `wasm_bindgen_futures::spawn_local` + `fetch()`, `web/Trunk.toml` + `web/index.html` (`viewport-fit=cover`, `touch-action: none`, CSS `env(safe-area-inset-*)` bridge, `data-wasm-opt="z"`), `web/manifest.webmanifest` (`display: standalone`), and two-tier `web/sw.js` (shell precache + on-demand `.prmap` cache-first). Verified release bundle: **3.66 MB raw / 1.54 MB gzipped** (`< 2 MB` budget) + CI WASM/GitHub Pages jobs in `.github/workflows/build-native.yml`.

### Phase 4C: Native Android APK (`aarch64-linux-android`)
- [ ] **Android Gradle + `cargo-ndk` Wrapper:** Minimal `android/` wrapper targeting `arm64-v8a`, `minSdk 24`, 16 KB page-size alignment (`-Wl,-z,max-page-size=16384`), wired to `eframe` (`android-game-activity` / `android-native-activity`) and a native `AndroidMapProvider` (`AssetManager` + app-private storage).
- [ ] **Lite (~10 MB) & Full Offline (~100 MB) APK Variants + CI Job:** Add Gradle flavors/flags and Android APK build job to `.github/workflows/build-native.yml`.

## Phase 5 (Optional): Native iOS `.ipa`
- [ ] Evaluate Xcode + `aarch64-apple-ios` (`eframe` + `wgpu`/Metal) wrapper only if distributing via Apple Developer Program / TestFlight / App Store.
