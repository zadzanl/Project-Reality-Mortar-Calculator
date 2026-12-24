# PR Indirect Fire Calculator

Ultra-lightweight, offline-first native ballistic calculator for **Project Reality: BF2** written in **Rust** (`egui` / `eframe` on `glow`). Runs from a single codebase on **Windows**, **Linux**, **macOS**, **Android (`arm64-v8a`)**, and **Local Web / iOS (Offline WASM PWA)**.

> Fork and native Rust rewrite of [Project-Reality-Mortar-Calculator](https://github.com/zadzanl/Project-Reality-Mortar-Calculator). The legacy Python/Flask/Capacitor implementation remains preserved on `main`.

## Highlights

- **34 PR:BF2 v1.9.0.1 `.tweak`-verified weapons:** Deployable Mortars (`M252`, `2B14-1 Podnos`, `PP-87`), Man-Handled Grenadiers (`M203`, `AG36`, `GP-25`, `HK79`, `QLG-10`, `M79`, etc.), Vehicle AGL/GMGs (`Mk 19`, `L134A1`, `BMP-2M AG-17`, Fennek, RIB), and the `UB-32-57` Rocket Technical.
- **Exact PR ballistics:** Closed-form linear drag (`k = drag / (32 * mass)`), calibrated sight advice, terrain obstruction raycast, vehicle chassis slope compensation, dispersion ellipse + splash radius, and 16-bit bilinear heightmap sampling (matching both legacy `14.86` and PR game-table `14.73` mortar gravity).
- **84 PR 1.9 maps packed into 92.75 MB** (down from 351 MB): custom `.prmap` format (lossy WebP minimap + lossless 2D-predictor deflate `u16` heightmap) with dynamic runtime contours and single-active-map memory management.
- **Tactical Swiss-military UI:** Cold smoked-glass HUD (`#080B0E`), `0px` corners, custom SIL-OFL `Jost` + `Barlow Semi Condensed` typography, multi-target fire missions (`T1..T12`) + barrage lines, 2D elevation profile, desktop `--compact` always-on-top overlay, and `< 720 pt` mobile bottom-sheet + built-in touch Grid/Keypad picker.

## Verified Release Footprint

| Target | Artifact Size | Notes |
| --- | --- | --- |
| **Windows / Linux / macOS** | **~4.5 MB** stripped | Single native binary; auto-discovers `packed_maps/` |
| **Web / iOS Offline PWA** | **1.34 MB** gzipped (`3.28 MB` raw) | Two-tier Service Worker caches each `.prmap` on demand |
| **Android Lite APK (`arm64-v8a`)** | **3.66 MB** | 16 KB page aligned (`minSdk 24`, `targetSdk 35`) |
| **Android Full Offline APK** | **96.42 MB** | All 84 `.prmap` files bundled uncompressed (3.7× smaller than legacy 359 MB) |
| **Packed Maps Archive** | **92.75 MB** | `packed_maps/` (84 `.prmap` files + `manifest.json`) |

## Workspace Layout

```text
├── crates/
│   ├── pr-core/        # Pure Rust ballistics, PR grid, 16-bit heightmap, terrain raycast
│   ├── pr-assets/      # .prmap codec, manifest.json, MapProvider (Desktop / Memory / WASM fetch)
│   ├── pr-app/         # Shared egui/eframe tactical UI (Desktop + Mobile + WASM)
│   └── pr-android/     # Android NativeActivity cdylib (libpr_mortar.so) + AssetManager provider
├── tools/
│   ├── pack-maps/      # Packs processed_maps/ -> packed_maps/*.prmap + manifest.json
│   └── extract-game-data/ # Maintainer script extracting weapons.toml & maps.toml from PR:BF2
├── data/               # Calibrated PR:BF2 v1.9.0.1 weapons.toml & maps.toml
├── web/                # Trunk PWA shell, manifest.webmanifest, two-tier sw.js
├── android/            # Minimal Gradle 8.14 / AGP 8.9 wrapper (lite & full flavors, 16 KB aligned)
└── docs/               # AUDIT.md, PRD.md, PLAN.md, GAME_DATA.md, golden_tests.json
```

## Building from Source

### 1. Pack the 84 Maps (Once)
```sh
cargo run --release -p pack-maps -- --maps processed_maps --out packed_maps
```
*(Or generate only `packed_maps/manifest.json` from existing `.prmap` files with `--manifest-only`.)*

### 2. Desktop (Windows / Linux / macOS)
```sh
cargo build --release -p pr-app
./target/release/pr-mortar
```
The binary automatically discovers `packed_maps/` (or `maps/`) next to the executable, inside macOS `PR Mortar.app/Contents/Resources/`, in the current working directory, or in your OS app-data folder (`%APPDATA%\pr-mortar\packed_maps`, `~/.local/share/pr-mortar/packed_maps`, `~/Library/Application Support/pr-mortar/packed_maps`). Pass `--maps <DIR>` to override.

### 3. Local Web / iOS Offline PWA (WASM)
Requires `rustup target add wasm32-unknown-unknown` and `trunk`:
```sh
cd web
trunk build --release
```
Copy or symlink `packed_maps/` into `web/dist/packed_maps/` and serve `web/dist/` over any static HTTP server (e.g. `python3 -m http.server`). On iOS Safari, use **Share → Add to Home Screen** for fullscreen offline play.

### 4. Android (`arm64-v8a`, 16 KB Aligned)
Requires Android SDK (`platforms;android-35`, `build-tools;35.0.1`), NDK, JDK 17+, `rustup target add aarch64-linux-android`, and `cargo-ndk`:
```sh
RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384" \
  cargo ndk -t arm64-v8a -P 24 -o android/app/src/main/jniLibs build --release -p pr-android

cd android
./gradlew --no-daemon assembleLiteRelease assembleFullRelease
```
- **Lite APK:** `android/app/build/outputs/apk/lite/release/` (copy `.prmap` files into `Android/data/com.projectreality.prmortar/files/packed_maps/` and tap **RELOAD MAPS**).
- **Full Offline APK:** `android/app/build/outputs/apk/full/release/` (bundles `packed_maps/` uncompressed).

## Testing & Verification
```sh
cargo test --workspace
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo clippy -p pr-app -p pr-assets -p pr-core --target wasm32-unknown-unknown -- -D warnings
```

## License
MIT — see [LICENSE](LICENSE). Bundled `Jost` and `Barlow Semi Condensed` fonts are licensed under SIL OFL 1.1.
