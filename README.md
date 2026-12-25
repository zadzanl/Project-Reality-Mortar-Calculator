# PR Mortar Calculator

Ultra-lightweight, offline-first native indirect-fire calculator for **Project Reality: BF2** written in **Rust** (`egui` / `eframe` on `glow`). Ships from a single codebase for **Windows**, **Linux**, **macOS**, **Android (`arm64-v8a`)**, and **Local Web / iOS (Offline WASM PWA)**.

## Highlights

- **70 PR:BF2 v1.9.0.1 `.tweak`-verified weapons:** Deployable Mortars (`M252`, `2B14-1 Podnos`, `PP-87`, Insurgent), Man-Handled Grenadiers (`M203`, `AG36`, `GP-25`, `HK79`, `QLG-10`, `M79`, etc.), Vehicle AGL/GMGs (`Mk 19`, `L134A1`, `BMP-2M AG-30`, Fennek, RIB), `UB-32-57` Rocket Technical, SACLOS ATGMs (`TOW`, `Kornet`, `MILAN`, `HJ-8`, `Konkurs`, `Shturm`, `Malyutka`, `HJ-73C`), and 28 Static Emplacement profiles (14 dual-ammo pairs + 14 single-ammo: `ZiS-3`, `PaK 40`, `ZPU-4`, `ZU-23-2`, `8.8 cm FlaK 18`, `SPG-9`, `M167 VADS`, `Rh 202`, bunker MGs).
- **Exact PR ballistics:** Closed-form linear drag (`k = drag / (32 * mass)`), calibrated range-sight advice, terrain obstruction & direct-LOS raycasts, vehicle chassis slope compensation, reverse-solved **Fire-From Ring (`PARK RING`)** parking contours, dispersion ellipse + splash ring, and 16-bit bilinear heightmap sampling (both legacy `14.86` default and PR game-table `14.73` mortar gravity).
- **82 maps / 727 layers (`64.6 KiB` bundled):** Per-layer Dome of Death (DOD) polygons (`D`), layer weapon availability warnings, and **1,293** map-spawned static emplacement pins (`E`) with 1-click snapping, `HE/AP` (`FRAG/HEAT`) ammo switcher, and horizontal traverse cone warnings.
- **4 Procedural In-Game Sights (`dial.rs`):** Mortar `BARREL ELEVATION` 6400-mil/degree drum + `DEFLECTION` tape, `+100m` ladder zeroing sight, FOV-scaled optic reticle hold-over, and UB-32 timed `Hold S → Hold W` + roll warning.
- **84 PR 1.9 maps packed into 92.75 MiB** (down from 351 MB): custom `.prmap` archive format (WebP minimap + lossless 2D-predictor deflate `u16` heightmap) with runtime contours and single-active-map memory management.
- **Battlefield V–inspired Deploy-Map HUD & PRSPY Sync:** Cold smoked glass (`#080B0E`), `0px` corners, bundled SIL-OFL `Jost` + `Barlow Semi Condensed` typography, multi-target fire missions (`T1..T12`) with tactical tags + barrage / auto-sheaf, `28 px/m` max zoom + center-reticle placement (`R`), Spotter Correction pad, near-obstacle check, live multi-salvo `FIRED` countdown timer, 1-tap **PRSPY `LIVE`** server sync, desktop `--compact` overlay, and `< 720 pt` mobile bottom-sheet + touch Grid/Keypad picker.

## Verified `v2.0.0` Release Footprint

| Target | Artifact Size | Notes |
| --- | --- | --- |
| **Windows (`x86_64`)** | **2.90 MB** ZIP (`5.98 MB` `.exe`) | Single native binary; auto-discovers `packed_maps/` |
| **Linux (`x86_64`)** | **3.58 MB** `.tar.gz` | Built on `ubuntu-22.04` (glibc 2.35+) |
| **macOS (`arm64` / `x86_64`)** | **5.18 MB** / **5.45 MB** `.zip` | Native `.app` bundles |
| **Web / iOS Offline PWA** | **1.48 MB** gzipped (`3.53 MB` raw) | Two-tier Service Worker caches each `.prmap` on demand |
| **Android Lite APK (`arm64-v8a`)** | **5.33 MB** | Signed, 16 KB page aligned (`minSdk 24`, `targetSdk 35`) |
| **Android Full Offline APK** | **98.09 MB** | All 84 `.prmap` files bundled uncompressed (down from 359 MB) |
| **Release Map Pack (`pr-maps-pack.zip`)** | **92.77 MB** | Hosted separately under release tag `maps-v1.9.0.1` |

## Workspace Layout

```text
├── crates/
│   ├── pr-core/        # Pure Rust ballistics, PR grid, 16-bit heightmap, terrain raycast
│   ├── pr-assets/      # .prmap codec, manifest.json, MapProvider (Desktop / Memory / WASM fetch)
│   ├── pr-app/         # Shared egui/eframe BF5 HUD (Desktop + Mobile + WASM)
│   └── pr-android/     # Android NativeActivity cdylib (libpr_mortar.so) + AssetManager
├── tools/
│   ├── pack-maps/      # Workspace CLI: extracted maps -> packed_maps/*.prmap + manifest.json, and --extract-dod
│   └── extract-game-data/ # Maintainer script extracting weapons.toml & maps.toml from PR:BF2
├── data/               # Calibrated PR:BF2 v1.9.0.1 weapons.toml, maps.toml & dod_layers.bin
├── web/                # Trunk PWA shell, manifest.webmanifest, two-tier sw.js
├── android/            # Minimal Gradle 8.14.2 / AGP 8.9.1 wrapper (lite & full flavors, 16 KB aligned)
└── docs/               # GAME_DATA.md, EMPLACEMENTS_AUDIT.md, VEHICLE_SIGHTS_AUDIT.md, PR_WEAPONS_VERIFIED.md, PRD.md, PLAN.md, AUDIT.md, golden_tests.json
```

## Map Packs (Release-Hosted)

To keep Git clones tiny (a few megabytes), `packed_maps/` is kept out of Git and distributed as `pr-maps-pack.zip` on the `maps-v1.9.0.1` GitHub Release.

- **Users:** Download `pr-maps-pack.zip` from Releases and extract `packed_maps/` (or `maps/`) next to the binary, in the current working directory, inside macOS `Contents/Resources/`, or into your OS app-data directory:
  - Windows: `%APPDATA%\pr-mortar\packed_maps\` (fallback: `%LOCALAPPDATA%\pr-mortar\packed_maps\`)
  - Linux: `$XDG_DATA_HOME/pr-mortar/packed_maps/` or `~/.local/share/pr-mortar/packed_maps/`
  - macOS: `~/Library/Application Support/pr-mortar/packed_maps/`
  - Android Lite APK: `Android/data/com.projectreality.mortarcalculator/files/packed_maps/` (fallback: internal app data `packed_maps/`)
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
Pass `--maps <DIR>` to override automatic `packed_maps/` discovery. Other flags: `--map <NAME>`, `--layer <ID>`, `--weapon <ID>`, `--launcher <GRID>`, `--target <GRID>` (repeatable), `--size <WIDTHxHEIGHT>`, `--compact`, `--park-ring`, and `--snap <INDEX>` (snaps to the N-th static emplacement in the active layer). Compiling with `--features shots` also enables `--screenshot <PATH>`.

### Local Web / iOS Offline PWA (WASM)
Requires `rustup target add wasm32-unknown-unknown` and `trunk`:
```sh
cd web
trunk build --release --public-url ./
```
Place `packed_maps/` inside `web/dist/packed_maps/` and serve `web/dist/` via any static HTTP server (e.g. `python3 -m http.server`). On iOS Safari, choose **Share → Add to Home Screen** for fullscreen offline play. `web/Trunk.toml` already defaults `public_url = "./"`; for GitHub Pages, `.github/workflows/build-native.yml` passes `--public-url "/${GITHUB_REPOSITORY#*/}/"`.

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
cargo test --workspace --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo clippy -p pr-app -p pr-assets -p pr-core --target wasm32-unknown-unknown --locked -- -D warnings
cargo ndk -t arm64-v8a -P 24 clippy --locked -p pr-android -- -D warnings
```

## Credits & Origin
- Created by **Zaki Sutrisno** ([zadzanl/Project-Reality-Mortar-Calculator](https://github.com/zadzanl/Project-Reality-Mortar-Calculator)) and contributors (copyright 2025 Zaki Sutrisno, 2026 Cihaimasuiro); the v2.0 native Rust rewrite preserves all 27 v1.x mortar/grid/map parity vectors in `docs/golden_tests.json`.
- Bundled `Jost` and `Barlow Semi Condensed` fonts are licensed under the SIL Open Font License 1.1.
- Released under the [MIT License](LICENSE).
