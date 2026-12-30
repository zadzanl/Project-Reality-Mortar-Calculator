# Agent Instructions

This repository is **PR Mortar Calculator v2.0**, a Rust (`egui` / `eframe` on `glow`) indirect-fire calculator for **Project Reality: BF2**. It builds Windows, Linux, macOS, Android (`arm64-v8a`), and offline Web/iOS (WASM PWA) targets from one workspace.

The old v1.x Python/Flask, Leaflet, `calculator/`, `www/`, `build-android.bat`, `collect_maps.py`, `process_maps.ipynb`, and `openspec/` setup is retired. 

## Read First

1. **`docs/GAME_DATA.md`** — Current source of truth for PR:BF2 v1.9.0.1 physics, `data/weapons.toml`, and `data/maps.toml`.
2. **`README.md`** — Workspace overview, release footprint, CLI flags, map discovery, and build commands.
3. **`docs/EMPLACEMENTS_AUDIT.md`** and **`docs/STATIC_SAMS_AUDIT.md`** — Map-spawned static/naval emplacements, powered SAM physics, and `data/dod_layers.bin` details.
4. **`docs/PRD.md`** and **`docs/PLAN.md`** — Historical Phase 0–4C context only (check their top errata banners before trusting body sections).

When documents disagree, verify against the code and `data/*.toml` first, then `docs/GAME_DATA.md`.

## Physics, Grid, and Heightmap Invariants

Do not change these unless the user asks for a verified game-version update:

- **Gravity (`crates/pr-core/src/lib.rs`, `crates/pr-app/src/fire.rs`):**
  - `PR_GAME_GRAVITY = 14.73` m/s² — PR:BF2 engine gravity stored in `data/weapons.toml`. Every non-mortar weapon uses `14.73 * gravity_modifier`.
  - `PROJECT_GRAVITY = 14.86` m/s² — Legacy v1.x parity value. Mortars default to `14.86` (`MortarGravity::Project`) and expose a UI toggle to `14.73` (`MortarGravity::Game`).
- **Muzzle velocity and range:**
  - Mortars use `.tweak`-extracted `148.643923` m/s (`44.99°..88.4°`, `ttl_s = 60.0`). Legacy `148.64` / `89.0°` appears only in golden tests.
  - There is no hardcoded `1500` m cap in `solve_firing_solution`; range limits come from `velocity`, `gravity`, `drag`, `ttl_s`, elevation limits, and guided missile limits.
- **Drag (`crates/pr-core/src/trajectory.rs`):**
  - Closed-form linear drag: `dv/dt = -k * v`, where `k = drag / (32 * mass)`.
- **Angular units:** `MILS_PER_CIRCLE = 6400.0`, `DEGREES_PER_CIRCLE = 360.0`.
- **Coordinate system (`crates/pr-core/src/grid.rs`):**
  - Origin `(0, 0)` is top-left (NW). `+X` is East, `+Y` is South, `+Z` is Up. Azimuth `0°` is North (`-Y`), `90°` is East (`+X`).
  - Production PR grid uses `150/2048` major square scale and `50/2048` offset/keypad scale across `A..M` × `1..13`, phone keypad `1..9` (`7 8 9` top), and optional sub-keypad (`D6-7-3`). Legacy `map_size / 13` lives only in `grid::legacy_grid` for parity tests.
- **Heightmap (`crates/pr-core/src/heightmap.rs`):**
  - Formula: `(bilinear(px, sample_y) / 65535.0) * height_scale`, floored at `water_level` when present.
  - Row `0` in PR raw files and `.prmap` archives is the **South** edge, so `elevation_at` Y-flips via `sample_y = (resolution - 1) - py`.

## Architecture Rules

- **Client-side only:** No backend server. All math runs in-process (native or WASM).
- **Offline-first with one optional fetch:** Everything works offline except the optional **PRSPY `LIVE`** server browser (`crates/pr-app/src/prspy.rs`), which queries `https://servers.realitymod.com/api/ServerInfo`.
- **Single active map in memory:** Switching maps drops the previous minimap texture and `u16` heightmap.
- **Platform abstraction:** Keep `pr-core` pure (no UI, filesystem, or I/O). Load maps through `pr-assets::MapProvider` (`DirMapProvider`, `MemoryMapProvider`, WASM `FetchMapProvider`, or Android `AssetManager`).
- **Source of truth for data:** `data/weapons.toml` (`76` weapons across `6` categories), `data/maps.toml` (`84` maps), `data/movers.toml` (`9` calibrated mover profiles: `7` ground with amphibious `jeep`/`apc_wheeled`/`apc_tracked`/`tank`, plus `boat` and `heli`), `data/dod_layers.bin` (`384,941` B; `82` maps, `727` layers, `1,596` static/nested emplacement pins, `16,768` transports), and `data/transports.toml` (`903` entries).
- **Excluded maps:** `the_falklands` (play area extends well beyond the 8 km square) and `andromeda` (no longer in PR:BF2 v1.9.0.1) are excluded from the pipeline. Do not pack them without explicit instructions.
- **Untracked/legacy files:** `processed_maps/` is not part of the build or release pack; keep `packed_maps/` out of Git.

## Workspace Layout

```text
crates/
  pr-core/      # Pure Rust ballistics, PR grid, 16-bit heightmap, 1 m DSM grid, 2 m road grid, terrain+DSM raycast, DOD math
  pr-assets/    # .prmap, .prdsm, & .prroad codecs, PRDOD loader, manifest.json, MapProvider impls
  pr-app/       # Shared egui/eframe UI (Desktop + Mobile + WASM), bin: pr-mortar
  pr-android/   # Android NativeActivity cdylib (libpr_mortar.so) + AssetManager
tools/
  pack-maps/         # Workspace CLI: maps -> packed_maps/*.prmap + manifest.json, --extract-dod, --extract-dsm, --extract-roads
  extract-game-data/ # Python stdlib extractor: PR:BF2 install -> data/weapons.toml & data/maps.toml
data/           # weapons.toml, maps.toml, movers.toml, dod_layers.bin
web/            # Trunk PWA shell, manifest.webmanifest, two-tier sw.js
android/        # Gradle 8.14.2 / AGP 8.9.1 wrapper (single offline APK, 16 KB aligned)
docs/           # GAME_DATA.md, EMPLACEMENTS_AUDIT.md, VEHICLE_SIGHTS_AUDIT.md, historical audits, golden_tests.json
```

`default-members` excludes `crates/pr-android` so workspace commands run cleanly on non-Android hosts.

## Verification & Build Commands

Run these checks to match `.github/workflows/build-native.yml`:

```sh
# Tests & lint
cargo test --workspace --locked
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
cargo clippy -p pr-app -p pr-assets -p pr-core --target wasm32-unknown-unknown --locked -- -D warnings

# Desktop release binary
cargo build --release --locked -p pr-app --bin pr-mortar

# WASM PWA (run inside web/; Trunk.toml defaults public_url = "./")
cd web && trunk build --release --public-url ./

# Android (arm64-v8a, 16 KB page aligned)
cargo ndk -t arm64-v8a -P 24 clippy --locked -p pr-android -- -D warnings
RUSTFLAGS="-C link-arg=-Wl,-z,max-page-size=16384" \
  cargo ndk -t arm64-v8a -P 24 -o android/app/src/main/jniLibs build --release --locked -p pr-android
cd android && ./gradlew --no-daemon assembleRelease
```

Desktop UI screenshots require compiling `pr-app` with `--features shots` and passing `--screenshot <PATH>`.

## Map & Game Data Pipeline (Maintainers Only)

End users do not run these scripts; they download `pr-maps-pack.zip` from the `maps-v1.9.0.1` GitHub Release.

```sh
# 1. Regenerate data/weapons.toml and data/maps.toml from a local PR:BF2 install
python -P tools/extract-game-data/extract.py --game "<PR_BF2_DIR>" --check-heightmaps

# 2. Pack maps into packed_maps/*.prmap + manifest.json (use --game to refresh heightmaps)
cargo run --release -p pack-maps -- --input <extracted_maps_dir> --out packed_maps --game "<PR_BF2_DIR>"

# 3. Extract data/dod_layers.bin (DOD zones + static emplacement pins)
cargo run --release -p pack-maps -- --extract-dod --game "<PR_BF2_DIR>" --out data/dod_layers.bin

# 4. Extract optional 1 m building-height sidecars (packed_maps/*.prdsm) and refresh manifest.json `dsm_bytes`
cargo run --release -p pack-maps -- --extract-dsm --game "<PR_BF2_DIR>" --out packed_maps

# 5. Extract optional 2 m road-class sidecars (packed_maps/*.prroad) and refresh manifest.json `roads_bytes`
cargo run --release -p pack-maps -- --extract-roads --game "<PR_BF2_DIR>" --out packed_maps
```

`.prdsm` sidecars (`PRDSM\x01\0\0`, 20 B LE header + raw-deflated sparse `32x32` `u8 @ 0.5 m` tiles for `>= 1.5 m` AGL man-made `col2`/`col0` structures) and `.prroad` sidecars (`PRROAD\x01\0`, 20 B LE header + raw-deflated sparse `32x32` `u8` road-class `0..=3` tiles at `2.0 m`, max `16 MiB`) are optional per-map companions that keep `.prmap` v1 and `MANIFEST_VERSION = 1` backwards-compatible. Bare `Heightmap` (`ActiveMap.ground`) is never mutated with DSM heights.

Keep extraction (`tools/extract-game-data/`) and packing (`tools/pack-maps/`) separate.
