<p align="center">
  <img src="assets/logo.png" alt="PR Mortar Calculator logo" width="84">
</p>

<h1 align="center">PR Mortar Calculator</h1>

<p align="center">
  Offline indirect-fire calculator for <strong>Project Reality: BF2</strong> (v1.9.0.1).<br>
  Written in Rust with <code>egui</code>/<code>eframe</code> for Windows, Linux, macOS, Android (<code>arm64-v8a</code>), and Web/iOS (WASM PWA).
</p>

| Setup & Firing Solution | Opening Flow (MEC Trucks & US Heli) | Mobile |
| :---: | :---: | :---: |
| <img src="assets/demo-setup.gif" alt="Screen recording: pick Muttrah City 2, enable buildings, place a shooter and a target, read the firing solution" width="350"> | <img src="assets/demo-flow.gif" alt="Screen recording: Opening Flow on Muttrah City 2 playing MEC truck routes, then US helicopter routes to the target" width="350"> | <img src="assets/screenshot-mobile.png" alt="Mobile interface on Muttrah City 2 showing the compact HUD and tabbed bottom sheet" width="105"> |

## Features

- **76 PR:BF2 v1.9.0.1 weapons** across 6 categories: deployable mortars (`M252`, `2B14-1`, `PP-87`, Insurgent), grenadiers (`M203`, `AG36`, `GP-25`, `HK79`, `QLG-10`, `M79`), vehicle AGL/GMGs (`Mk 19`, `L134A1`, `AG-30`), `UB-32-57` rocket technical, SACLOS ATGMs (`TOW`, `Milan`, `HJ-8`, `Spike LR`, vehicle launchers), and 33 static/naval emplacement profiles (field guns, AA autocannons, carrier `RIM-7 Sea Sparrow` / `Phalanx CIWS`, and static `SA-3` / `Igla` / `Stinger` SAMs).
- **Exact PR ballistics:** closed-form linear drag (`k = drag / (32 * mass)`), Refractor 2 30 Hz powered-missile integration (`acceleration`, `maxSpeed`, `ForceObject` perpendicular gravity), 16-bit bilinear heightmap sampling with a mortar gravity toggle (`14.86` legacy default or `14.73` game table), terrain obstruction and LOS raycasts, vehicle slope compensation, and a reverse-solved **Fire From** parking ring.
- **Map data bundled in-binary:** 82 maps / 727 layers of Dome of Death polygons, layer weapon checks, and 1,596 static & nested ship/ATC emplacement pins with 1-click snapping, ammo/mount switching (`HE`/`AP`, `FRAG`/`HEAT`, `SAM`/`CIWS`), and traverse-cone warnings, plus 16,768 opening-flow transport spawns, 7,183 CPs, and 3,348 spawn clusters.
- **Opening Flow simulator:** progressive land, sea, amphibious, and helicopter reachability overlay with `Horizon (s)` (`0..=450`), `DOMAINS` toggles (`LAND | SEA | AIR`), 2-stage `Boat→Foot` beaching (`BEACH` marker), 1-stage `Heli` LZ arrival (`LZ` marker / `No clear LZ` notice), and route/ETA inspection to active targets.
- **Mission tools:** multi-target missions (`T1..T12`) with barrage/sheaf patterns, spotter corrections, dispersion ellipse + splash ring, a colored 2D elevation profile, a live `FIRED` countdown timer, and 4 procedural in-game sights (`dial.rs`).
- **Offline-first:** all 84 PR 1.9 maps pack into `92.75 MiB` of `.prmap` archives (WebP minimap + lossless `u16` heightmap), with optional `1 m` `.prdsm` building-height sidecars (`~+3.75 MiB` across 84 maps) powering stepped 2D profile silhouettes, the `BLDG` (`B`) map overlay, `ROOF +X.X M` / `SET ROOF` hints, and `BUILDING BLOCKED` flight-arc/LOS checks, plus optional `2 m` `.prroad` road-class sidecars (`pack-maps --extract-roads`). The only network call is the optional **PRSPY `LIVE`** server browser.
- **Desktop & mobile layouts:** full desktop view plus `--compact` overlay, and a `< 720 pt` mobile layout with `CONTROLS`, `KEYPAD`, `OFFSET`, and `DISPLAY` tabs (Opening Flow lives inside `DISPLAY` with no 5th tab).

## Downloads

Prebuilt native installers (with all 84 PR:BF2 maps bundled offline) and lightweight portable archives are published on the [Releases](https://github.com/zadzanl/Project-Reality-Mortar-Calculator/releases) page. Portable desktop archives and the portable web shell pair with `pr-maps-pack.zip` (`maps-v1.9.0.1`).

| Target | Native Installer *(Offline, 84 Maps Bundled)* | Portable / Lite | Notes |
| --- | --- | --- | --- |
| **Windows (`x86_64`)** | `pr-mortar-<ver>-windows-x86_64-setup.exe` / `.msi` | `pr-mortar-windows-x86_64-portable.zip` (`~2.9 MB`) | `.exe` wizard installs per-user by default (no UAC prompt) with Start Menu & optional Desktop shortcuts; user maps in `%APPDATA%\pr-mortar\packed_maps\` override bundled maps |
| **macOS (`arm64` / `x86_64`)** | `pr-mortar-<ver>-macos-arm64.dmg` / `x86_64.dmg` | `pr-mortar-macos-*-portable.zip` (`~5.2–5.5 MB`) | Drag **PR Mortar Calculator.app** into **Applications**; user maps in `~/Library/Application Support/pr-mortar/packed_maps/` override bundled maps |
| **Linux (`x86_64`)** | `.AppImage`, `.deb`, `.rpm`, `.pkg.tar.zst` | `pr-mortar-linux-x86_64-portable.tar.gz` (`~3.6 MB`) | glibc 2.35+; bundles maps under `/usr/share/pr-mortar/packed_maps/` with `.desktop` launcher & icon; user maps in `~/.local/share/pr-mortar/packed_maps/` override bundled maps |
| **Android (`arm64-v8a`)** | `pr-mortar-android-arm64.apk` (`~98.2 MB`) | — | Single offline APK (16 KB aligned, signed); custom maps in `Android/data/com.projectreality.mortarcalculator/files/packed_maps/` override bundled ones |
| **Web / iOS PWA** | — | `pr-mortar-web-pwa.zip` (`~2.0 MB`) | Unzip with `pr-maps-pack.zip` and serve statically, or add the hosted GitHub Pages URL to your iOS Home Screen |
| **Map Pack** | — | `pr-maps-pack.zip` (`92.77 MB`) | Hosted under `maps-v1.9.0.1` (only needed for portable archives) |

> **Unsigned desktop builds:** On Windows SmartScreen, click **More info** -> **Run anyway**. On macOS Gatekeeper, right-click **PR Mortar Calculator.app** -> **Open**, or run `xattr -cr "/Applications/PR Mortar Calculator.app"`.

## Building from Source

```sh
# Desktop (pass --maps <DIR> to override packed_maps/ discovery)
cargo build --release --locked -p pr-app --bin pr-mortar

# Web / iOS Offline PWA (copy packed_maps/ into web/dist/packed_maps/ and serve statically)
cd web && trunk build --release --public-url ./

# Android arm64-v8a (requires packed_maps/ at repo root, NDK, JDK 17+, cargo-ndk)
RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384" \
  cargo ndk -t arm64-v8a -P 24 -o android/app/src/main/jniLibs build --release --locked -p pr-android
cd android && ./gradlew --no-daemon assembleRelease
```

Optional CLI flags for `pr-mortar`: `--map <NAME>`, `--layer <ID>`, `--weapon <ID>`, `--launcher <GRID>`, `--target <GRID>` (repeatable), `--size <WxH>`, `--compact`, `--park-ring`, `--buildings`, `--flow-minutes <MIN>` (`1..=7.5`), `--flow-seconds <SEC>` (`0..=450`, last of `--flow-minutes`/`--flow-seconds` wins), `--flow-team <1|2|both>`, `--flow-air`, and `--snap <INDEX>`. Building with `--features shots` adds `--screenshot <PATH>`.

To sign Android releases, set `ANDROID_KEYSTORE_PATH`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`, and `ANDROID_KEY_PASSWORD` (or `ANDROID_KEYSTORE_BASE64` plus the three password/alias secrets in GitHub Actions).

### Checks

```sh
cargo test --workspace --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo clippy -p pr-app -p pr-assets -p pr-core --target wasm32-unknown-unknown --locked -- -D warnings
cargo ndk -t arm64-v8a -P 24 clippy --locked -p pr-android -- -D warnings
```

## Layout

```text
crates/pr-core/        # Pure Rust ballistics, PR grid, 16-bit heightmap, 1 m DSM, 2 m road grid, DDA raycasts, & Opening Flow routing
crates/pr-assets/      # .prmap, .prdsm, & .prroad codecs, manifest.json, MapProvider impls
crates/pr-app/         # Shared egui/eframe UI (Desktop, Mobile, WASM)
crates/pr-android/     # Android NativeActivity cdylib + AssetManager provider
tools/pack-maps/       # Packs extracted maps into *.prmap, extracts *.prdsm DSMs, *.prroad road grids & dod_layers.bin
tools/extract-game-data/ # Extracts data/weapons.toml & data/maps.toml from PR:BF2
data/                  # weapons.toml, maps.toml, movers.toml, dod_layers.bin
packaging/             # Windows (.iss/.wxs) and Linux (.desktop/nfpm/AppRun) installer configs
web/                   # Trunk PWA shell, manifest.webmanifest, two-tier sw.js
android/               # Gradle 8.14.2 / AGP 8.9.1 wrapper (single offline APK)
```

## Credits & Origin

- Created by Zaki Sutrisno and Anindyar Bintang Rahma Esa (copyright 2025 Zaki Sutrisno, 2026 Cihaimasuiro).
- Preserves the 27 v1.x mortar, grid, and map parity vectors in `docs/golden_tests.json`.
- Bundled `Jost` and `Barlow Semi Condensed` fonts are licensed under the SIL Open Font License 1.1.
- Released under the [MIT License](LICENSE).
