# PRD: Project Reality Indirect Fire Calculator (Native Rust Rewrite)

> **Historical Phase 0 PRD.** Populated from `docs/AUDIT.md` and `docs/golden_tests.json` at the start of the Rust rewrite. Kept as a record of initial requirements and budgets; current v2.0 behavior is documented in [README.md](../README.md), [GAME_DATA.md](GAME_DATA.md), [EMPLACEMENTS_AUDIT.md](EMPLACEMENTS_AUDIT.md), and [VEHICLE_SIGHTS_AUDIT.md](VEHICLE_SIGHTS_AUDIT.md).
>
> **Changed during implementation:** PR engine gravity is 14.73 (mortars still default to 14.86 with a toggle to 14.73); drag is linear and calibrated with no RK4 solver; `.prmap` uses a 20-byte binary header, WebP q75, and deflate (not JSON/TOML, q82, and Zstd); `data/maps.toml` replaces `data/map_overrides.toml` with no UI map-size/height-scale overrides across 84 maps (`andromeda` and `the_falklands` excluded); the UI uses the BF5 smoked-glass `#080B0E` theme across 6 weapon categories / 70 weapons, plus DOD zones, 1,293 static emplacement pins, 4 procedural sights, `PARK RING`, PRSPY `LIVE` sync, Spotter Correction pad, near-obstacle check, and multi-salvo `FIRED` countdown timers.

---

## 1. Objective
Rewrite `Project-Reality-Mortar-Calculator` (currently ~359–370 MB PyInstaller/Flask + Capacitor/WebView packages bundling 351.42 MB of uncompressed/JSON map assets) into an ultra-lightweight native **Rust + `egui` (`eframe`)** application that:
1. Cuts core executable/APK size by **>95%** and full 85-map asset footprint by **>=70%**.
2. Preserves **100% mathematical parity** with existing mortar ballistics (`docs/golden_tests.json`).
3. Expands indirect-fire support to **Man-Handled Grenadiers** and **Rocket Technicals / Artillery**.
4. Delivers a high-density, low-glare tactical GUI across **Windows, Linux, Android, and offline Local Web (WASM)**, fixing all UX/data bugs cataloged in `docs/AUDIT.md`.

---

## 2. Performance & Footprint Budgets

| Metric | Legacy Baseline (`docs/AUDIT.md`) | Target Budget |
| :--- | :--- | :--- |
| **Core Binary (Linux / Windows)** | ~361–370 MB (PyInstaller + maps) | **< 8 MB** stripped single binary (maps external/optional) |
| **Core Android APK (`arm64-v8a`)** | ~359 MB (Capacitor + maps) | **< 12 MB** core APK (on-demand or side-loaded `.prmap` packs) |
| **Local Web Bundle (WASM + HTML)** | Requires Python Flask server | **< 2 MB** brotli/gzip static bundle (zero Node/Python backend) |
| **All 85 Maps Packed Footprint** | 351.42 MB (`170.8` minimap PNG + `120.0` JSON.gz + `60.6` contour PNG) | **<= 100 MB** total (`>= 70%` reduction: WebP minimaps + delta-Zstd binary `u16` heightmaps + **0 MB** dynamic contours) |
| **Idle RAM (No Map Loaded)** | ~150–300 MB (browser/WebView) | **< 35 MB** RSS |
| **Active RAM (1 Map Loaded)** | Unbounded cache leak across switches | **Flat single-map budget**: strictly drop previous texture + `u16` heightmap on switch |
| **Cold Startup Time (Desktop)** | ~1.5–3.0 s (Flask + browser launch) | **< 200 ms** to interactive window |
| **Solver Latency** | ~0.004 ms (analytic mortar) | **< 1 ms** per firing solution (including RK4 + heightmap raycast) |

---

## 3. Target Platforms
1. **Windows (`x86_64`)** — single portable `.exe`, zero runtime dependencies.
2. **Linux (`x86_64`)** — single stripped binary (X11/Wayland).
3. **Android (`arm64-v8a`)** — native touch-first APK (pinch-zoom, 1-finger pan, explicit Launcher/Target tap mode instead of broken `Shift+Click`, collapsible bottom sheet).
4. **Local Web (`wasm32-unknown-unknown`)** — static `index.html` + `.wasm` + JS glue runnable locally offline (or via any static file host) without Flask or Node.js.

---

## 4. Functional Requirements

### 4.1 Core Ballistics Engine (`crates/pr-core`, zero UI dependencies)

#### Mortar Parity (Locked to `docs/golden_tests.json`)
- Constants: `GRAVITY = 14.86 m/s²`, `PROJECTILE_VELOCITY = 148.64 m/s`, `MAX_ELEVATION_ANGLE = 89°`, `MILS_PER_CIRCLE = 6400`, `DEGREES_PER_CIRCLE = 360`.
- Coordinate origin `(0, 0)` at top-left (NW), `+X` East, `+Y` South, `+Z` Up; azimuth `0°=N, 90°=E, 180°=S, 270°=W`.
- Analytic high-angle (and optional low-angle) elevation, azimuth, horizontal distance, height delta (including Target Height Offset for buildings, default `0m`, floor step `2.5m`), and time of flight matching all 27 cases in `docs/golden_tests.json` within `1e-4`.
- Fix legacy bugs while maintaining explicit parity tests:
  - Distinguish `ANGLE_TOO_HIGH` (`> max_elev`) from `UNREACHABLE` (`discriminant < 0`), fixing the dead-code branch in `ballistics.js:365`.
  - Safe null/Option handling when no firing solution exists (fixing `app.js:969` `timeOfFlight.toFixed` crash).
  - Preserve legacy `mapSize / 13` grid conversion for parity tests AND provide accurate 41-keypad PR grid option (selectable or default after user sign-off on Audit Question 3).

#### Data-Driven Multi-Weapon Solver (`data/weapons.toml`, verified from PR:BF2 v1.9 `.tweak` archives)
Every weapon profile is loaded from an editable `weapons.toml` (bundled default + user override file next to binary; see `docs/PR_WEAPONS_VERIFIED.md` for full `.tweak` provenance):
- **Category 1 — Deployable Mortars:** `M252` (81 mm, plus legacy `148.64`/`89°` parity preset), `2B14-1 Podnos` (82 mm, Russia), `Norinco PP-87` (82 mm, PLA), and `Insurgent M889` (`minDev 0.85°`). Exact `.tweak`: `v = 148.643923 m/s`, `g = 14.86 m/s²`, `drag = 0`, barrel pitch `44.9909°..88.4049°`.
- **Category 2 — Rocket Technical:** `UB-32-57 Rocket Technical` (`technical_ub-32-57_rocket_pod` -> `technical_rocket_s5`, `v = 100 m/s`, `gravityModifier = 0.66`, `drag = 0`, `ttl = 30 s`, pod pitch `+3°..+30°`, `minDev = 2.0°`, `19 m` splash). *(No BM-21 Grad — not in PR:BF2.)*
- **Category 3 — Vehicle AGL / GMG:** `M1126 Stryker CROWS Mk 19` (`-20°..+60°`), `M1151 HMMWV Mk 19` (US/PL, `-15°..+45°`), `AAVP-7A1 Mk 19` (`-10°..+41°`), `Land Rover WMIK L134A1 GMG` (`-15°..+40°`), `PLA RIB Mk 19` (`-21°..+29°`), and **confirmed `BMP-2M AG-30`** (MEC/RU, `v = 185 m/s`, `-4°..+30°`, `10 m` splash).
- **Category 4 — Man-Handled Grenadiers & Rifle Grenades:** Standard 40 mm UGL (`M203`, `M203A1`, `AG36`, `HK79`, `GP-25`, `QLG-10`, `GPBO-40`, `v = 82 m/s`), standalone `M79` (`v = 82 m/s`), Dutch `C7NLD AG36` (`v = 77 m/s`), French `FAMAS AP/AT` (`v = 65 m/s`), WW2 `M1 Garand M7` (`v = 82 m/s`), WW2 `Kar98k AP` (`v = 50 m/s`, `drag = 0`). *(No M320 or wz. 74 Pallad — not found in PR:BF2 v1.9 archives.)*
- **RK4 Numerical Integrator + Root Finder:** Supports aerodynamic drag, motor burn phase (`t <= burn_time`), gravity modifier, and TTL cutoff, solving elevation via bracketed bisection/secant in `< 0.5 ms` with typed `SolutionError` (`OutOfRangeMin`, `OutOfRangeMax`, `AngleTooHigh`, `TerrainBlocked`, `InvalidCoordinate`).
- **Chassis Pitch / Slope Compensation:** Auto-estimates vehicle pitch along firing azimuth from heightmap gradient at launcher pin + manual pitch offset override (`°`), critical for Rocket Technical & Vehicle AGLs.
- **Impact Dispersion Ellipse:** Computes lengthwise (`ΔR`) and lateral (`D * tan(spread)`) salvo footprint at target range.

#### Terrain & Heightmap Analysis
- Bilinear elevation sampling matching `heightmap.js`: `(raw / 65535.0) * height_scale` with Y-axis flip (`flippedY = (res - 1) - pixelY`).
- **Terrain Obstruction Raycast:** Samples the computed trajectory arc against the heightmap from launcher to target; reports clear status or exact 3D collision point `(x, y, z, distance_from_launcher)` if a ridge/hill blocks the shot.
- **Map Scale & Height Scale Override:** Retains `Auto / 1km (1024m) / 2km (2048m) / 4km (4096m)` map size override AND adds optional Height Scale override (critical because `docs/AUDIT.md` revealed all 85 legacy `metadata.json` files defaulted to `height_scale: 300` and 11 maps defaulted to wrong `map_size: 4096`).

---

### 4.2 Tactical GUI Overhaul (`crates/pr-app`)
Designed per strict minimal/high-density UI principles (zero decorative clutter, crisp numeric hierarchy):
- **Theme:** Low-glare tactical dark default (matte charcoal `#141619` / `#1D2025`, high-contrast amber/cyan/red numeric readouts, monospace tabular numerals), plus optional light theme toggle.
- **GPU-Accelerated Map Canvas (`egui::Painter`):**
  - Smooth 60 FPS pan/zoom (mouse wheel zoom-to-cursor + drag on desktop; pinch-zoom + 1-finger pan on Android).
  - Explicit placement mode selector (`Place Target` / `Place Launcher`) for Android & desktop, plus desktop shortcuts (`Left Click` = Target, `Shift + Click` = Launcher, drag pins smoothly).
  - **Multiple Targets / Fire Missions:** Support `T1`, `T2`, `T3`... target pins with active selection, quick clear, and **Linear Barrage / Creeping Sheaf** generator (start -> end -> N rounds).
  - **Dynamic Contour Overlay:** Generated on map load directly from the `u16` heightmap (5m thin / 15m thick contour lines + optional hypsometric tint), eliminating 60.61 MB of static PNGs while supporting all 85 maps (including `andromeda` and `shipment` which lacked contours!).
  - **Toggleable Grid & Sub-Keypad Overlay:** Scale-aware crisp grid (`A–M`, `1–13`, keypads `1–9`) with column labels at the **top** and row labels at the **left/right** (fixing the legacy bottom-edge column label bug) + live cursor grid & elevation readout (`D5-KP7 | 142.3m`).
  - **Tactical Overlays:** Min/max effective range rings (accounting for current weapon), firing line, **impact dispersion ellipse**, and **red X terrain-collision marker** if obstructed.
- **Live Elevation Cross-Section Strip:**
  - Compact 2D ground profile graph between launcher and active target showing terrain silhouette, trajectory arc, apex height, building offset, and red obstruction marker if blocked.
- **Fast Input & Ergonomics:**
  - Keyboard text grid entry (`D6-7`, `Delta 6-7`, `D6-kpad7`) + compact dropdowns synced bidirectionally with map pins.
  - Weapon category tabs (`Mortar` | `Grenadier` | `Rocket`) + weapon preset selector + High/Low arc toggle + Building Height Offset (`+2.5m` floor stepper) + Chassis Slope slider (for vehicles).
  - One-click **Copy Firing Solution** formatted cleanly for squad comms (e.g., `T1 [H9-3] | AZ 128.7° | EL 1220 mil (68.6°) | D 1009m | TOF 18.6s`).
  - Desktop **Always-on-Top** & **Compact HUD Mode** toggle (collapses map to a tiny floating firing-solution strip for single-monitor play).
  - Responsive layout: sidebars on wide desktop screens, collapsible bottom-sheet drawer on narrow/Android screens.

---

### 4.3 Compact Asset Pipeline (`tools/pack-maps` & `crates/pr-assets`)
- **`.prmap` Archive Format (single file per map, simple binary/header layout):**
  - Magic + version + JSON/TOML metadata header (`map_name`, `map_size`, `height_scale`, `resolution`, `minimap_size`).
  - **Minimap:** Lossy WebP (q82, `2048×2048` max).
  - **Heightmap:** 2D predictor (delta-encoded) + byte-plane split (`hi` bytes then `lo` bytes) + **Zstd** compressed raw `u16` (100% lossless 16-bit precision).
  - **Contours:** **Not stored** — computed dynamically from heightmap on load.
- **Single-Map Memory Discipline:** `MapCache` holds strictly `Option<LoadedMap>`; loading a new map drops the old `ColorImage` / GPU texture handle and `Vec<u16>` heightmap before allocating the next.
- **Delivery Modes:**
  - Scans local `maps/` folder next to executable (supports both `.prmap` packs and legacy `processed_maps/` fallback during migration).
  - On Android / Web: supports loading individual `.prmap` files or a bundled/imported pack so base install stays `< 12 MB`.

---

## 5. Locked Phase 0 Decisions (Verified Against PR:BF2 v1.9)
1. **Map Metadata (`data/map_overrides.toml`):** Raw legacy `metadata.json` values remain strictly in golden-test fixtures. Runtime app overlays `data/map_overrides.toml` (84/85 maps verified directly from `Heightdata.con`; remaining unverified maps flagged `verified = false`) plus runtime UI Map Size & Height Scale overrides.
2. **Grid Convention:** Legacy `mapSize / 13` corner-offset math is isolated behind `legacy_grid` solely for the 27 golden tests. Primary `pr-core` grid math implements the **verified PR:BF2 minimap grid** measured directly on `fallujah_west` (1 km), `muttrah_city_2` (2 km), and `kashan_desert` (4 km): major square `= map_size * (150.0 / 2048.0)` (`37.5 / 75 / 150 / 300 m`), keypad `= major / 3.0` (`12.5 / 25 / 50 / 100 m`), origin `(0, 0)` top-left, centered non-overlapping sub-keypads `(1/6, 3/6, 5/6)`, with the `98 / 2048` overflow remainder on the East/South edges only and bounds-checked `Result` returns.
3. **Weapon Profiles (`data/weapons.toml`):** Strictly PR:BF2 v1.9 verified templates (no `M320`, `BM-21`, or unconfirmed Squad weapons). Dragged UGL/AGL presets carry `status = "verified_tweak_drag_uncalibrated"` until one in-game test-range drop check locks Refractor 2's drag scaling factor.

---

## 6. Acceptance Criteria
- `cargo test -p pr-core` passes 100% of the 27 golden test cases in `docs/golden_tests.json` within `1e-4` tolerance.
- Unit tests verify RK4 solver accuracy (matches analytic parabola when `drag=0, burn_time=0`), drag + rocket burn convergence, terrain collision hit/miss, chassis slope compensation, and dispersion ellipse calculation.
- `tools/pack-maps` converts all 85 maps and verifies `<= 100 MB` total size with bit-exact round-trip heightmap fidelity (`0` pixel error across all 85 maps).
- Verified release build footprints meet Section 2 budgets; switching 10 maps consecutively shows flat RSS memory with no leaks.
- Zero compiler warnings (`cargo clippy --workspace --all-targets`).
