# PR Mortar Calculator

Ultra-lightweight, offline-first native indirect-fire calculator for **Project Reality: BF2** written in **Rust** (`egui` / `eframe` on `glow`). Ships from a single codebase for **Windows**, **Linux**, **macOS**, **Android (`arm64-v8a`)**, and **Local Web / iOS (Offline WASM PWA)**.

## Highlights

- **34 PR:BF2 v1.9.0.1 `.tweak`-verified weapons:** Deployable Mortars (`M252`, `2B14-1 Podnos`, `PP-87`), Man-Handled Grenadiers (`M203`, `AG36`, `GP-25`, `HK79`, `QLG-10`, `M79`, etc.), Vehicle AGL/GMGs (`Mk 19`, `L134A1`, `BMP-2M AG-17`, Fennek, RIB), and the `UB-32-57` Rocket Technical.
- **Exact PR ballistics:** Closed-form linear drag (`k = drag / (32 * mass)`), calibrated range-sight advice, terrain obstruction raycast, vehicle chassis slope compensation, dispersion ellipse + splash ring, and 16-bit bilinear heightmap sampling (supporting both legacy `14.86` and PR game-table `14.73` mortar gravity).
- **80 maps / 663 PR:BF2 Dome of Death (DOD) layers (45 KB bundled):** Per-layer selector (`AAS 128`, `AAS 64`, `INS`, `SKIRMISH`, `COOP`), ear-clipped concave BF5 overlays (Blue Team 2 / Red Team 1), `D` toggle hotkey, and active `IN DOD` / `TARGET IN DOD` point-in-polygon warnings.
- **84 PR 1.9 maps packed into 92.75 MB** (down from 351 MB): custom `.prmap` archive format (lossy WebP minimap + lossless 2D-predictor deflate `u16` heightmap) with runtime contours and single-active-map memory management.
- **Battlefield V–inspired Deploy-Map HUD:** Cold smoked glass (`#080B0E`), `0px` corners, `1px` crisp hairlines, bundled SIL-OFL `Jost` + `Barlow Semi Condensed` typography, stark white-on-black active inversions, multi-target fire missions (`T1..T12`) with tactical tags (`FOB`, `HAB`, `TOW`, `ROOF`, `INF`) + barrage / splash-spaced auto-sheaf, `28×` zoom + center-reticle placement (`R` / `LOCK`), relative Spotter Correction pad (`ADD/DROP`, `LEFT/RIGHT`), near-obstacle clearance check, live multi-salvo `FIRED` countdown timer, 2D elevation profile, desktop `--compact` overlay, and `< 720 pt` mobile bottom-sheet + built-in touch Grid/Keypad picker.

## Verified Release Footprint

| Target | Artifact Size | Notes |
| --- | --- | --- |
| **Windows / Linux / macOS** | **~4.6 MB** stripped | Single native binary; auto-discovers `packed_maps/` |
| **Web / iOS Offline PWA** | **1.40 MB** gzipped (`3.36 MB` raw) | Two-tier Service Worker caches each `.prmap` on demand |
| **Android Lite APK (`arm64-v8a`)** | **~3.7 MB** (`3.72 MB` `.so`) | 16 KB page aligned (`minSdk 24`, `targetSdk 35`) |
| **Android Full Offline APK** | **96.51 MB** | All 84 `.prmap` files bundled uncompressed; 70.1 MB PSS RAM on Android 15 |
| **Release Map Pack (`pr-maps-pack.zip`)** | **92.77 MB** | Hosted separately under release tag `maps-v1.9.0.1` |

## Workspace Layout

```text
├── crates/
│   ├── pr-core/        # Pure Rust ballistics, PR grid, 16-bit heightmap, terrain raycast
│   ├── pr-assets/      # .prmap codec, manifest.json, MapProvider (Desktop / Memory / WASM fetch)
│   ├── pr-app/         # Shared egui/eframe BF5 HUD (Desktop + Mobile + WASM)
│   └── pr-android/     # Android NativeActivity cdylib (libpr_mortar.so) + AssetManager
├── tools/
│   ├── pack-maps/      # Maintainer CLI: extracted maps -> packed_maps/*.prmap + manifest.json
│   └── extract-game-data/ # Maintainer script extracting weapons.toml & maps.toml from PR:BF2
├── data/               # Calibrated PR:BF2 v1.9.0.1 weapons.toml, maps.toml & dod_layers.bin
├── web/                # Trunk PWA shell, manifest.webmanifest, two-tier sw.js
├── android/            # Minimal Gradle 8.14 / AGP 8.9 wrapper (lite & full flavors, 16 KB aligned)
└── docs/               # AUDIT.md, PRD.md, PLAN.md, GAME_DATA.md, golden_tests.json
```

## Map Packs (Release-Hosted)

To keep Git clones tiny (a few megabytes), `packed_maps/` is kept out of Git and distributed as `pr-maps-pack.zip` on the `maps-v1.9.0.1` GitHub Release.

- **Users:** Download `pr-maps-pack.zip` from Releases and extract `packed_maps/` next to the binary or into your OS app-data directory:
  - Windows: `%APPDATA%\pr-mortar\packed_maps\`
  - Linux: `~/.local/share/pr-mortar/packed_maps/`
  - macOS: `~/Library/Application Support/pr-mortar/packed_maps/`
  - Android Lite APK: `Android/data/com.cihaimasuiro.prmortar/files/packed_maps/`
- **Maintainers (re-packing future PR map updates):**
  ```sh
  cargo run --release -p pack-maps -- --input <extracted_maps_dir> --out packed_maps
  ```

## Building from Source

### Desktop (Windows / Linux / macOS)
```sh
cargo build --release -p pr-app --bin pr-mortar
./target/release/pr-mortar
```
Pass `--maps <DIR>` to override automatic `packed_maps/` discovery.

### Local Web / iOS Offline PWA (WASM)
Requires `rustup target add wasm32-unknown-unknown` and `trunk`:
```sh
cd web
trunk build --release --public-url ./
```
Place `packed_maps/` inside `web/dist/packed_maps/` and serve `web/dist/` via any static HTTP server (e.g. `python3 -m http.server`). On iOS Safari, choose **Share → Add to Home Screen** for fullscreen offline play. For GitHub Pages on this repository, pass `--public-url /Project-Reality-Mortar-Calculator/` (configured automatically in `.github/workflows/build-native.yml`).

### Android (`arm64-v8a`, 16 KB Aligned)
Requires Android SDK (`platforms;android-35`, `build-tools;35.0.1`), NDK, JDK 17+, `rustup target add aarch64-linux-android`, and `cargo-ndk`:
```sh
RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384" \
  cargo ndk -t arm64-v8a -P 24 -o android/app/src/main/jniLibs build --release -p pr-android

cd android
./gradlew --no-daemon assembleLiteRelease assembleFullRelease
```
To sign release APKs locally or in CI, export `ANDROID_KEYSTORE_PATH`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, and `ANDROID_KEY_PASSWORD` (or set `ANDROID_KEYSTORE_BASE64` + the three password/alias secrets in GitHub Actions).

## Testing & Verification
```sh
cargo test --workspace
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo clippy -p pr-app -p pr-assets -p pr-core --target wasm32-unknown-unknown -- -D warnings
```

## Credits & Origin
- Originally inspired by and mathematically verified against [zadzanl/Project-Reality-Mortar-Calculator](https://github.com/zadzanl/Project-Reality-Mortar-Calculator) by **Zaki Sutrisno** (all 27 parity vectors preserved in `docs/golden_tests.json`).
- Bundled `Jost` and `Barlow Semi Condensed` fonts are licensed under the SIL Open Font License 1.1.
- Released under the [MIT License](LICENSE).
