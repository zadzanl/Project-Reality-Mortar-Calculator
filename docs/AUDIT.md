# Codebase Audit: Project Reality Mortar Calculator

> **Historical baseline snapshot (v1.x, archived).** Documents the pre-rewrite Python/Flask + Capacitor/WebView + Leaflet codebase on `main` prior to the v2.0 Rust rewrite. None of the legacy runtime stack or bug findings below apply to the current workspace (see [README.md](../README.md) and [AGENTS.md](../AGENTS.md)).
>
> Generated without modifying any existing source files. All numbers, formulas, and file sizes below were measured directly from the repository (`main` branch).

---

## 1. Current Tech Stack, Entry Points & Dependencies

### Runtime Architecture (NOT Electron)
Contrary to external guesses, the current releases (~359–370 MB) do **not** use Electron:

| Target | Packaging / Runtime | Entry Point | Why Release Is ~360 MB |
| :--- | :--- | :--- | :--- |
| **Desktop (Windows / Linux)** | **PyInstaller 6+** bundling Python 3.11 + **Flask 3.1.3** + Werkzeug 3.1.6 + Jinja2 + Pillow -> spawns localhost HTTP server (`127.0.0.1:8080-8089`) and opens the user's default browser | `calculator/server.py` (`run.bat` / `run.sh` / `PR-Mortar-Calculator.spec`) | ~15–25 MB Python/Flask runtime + **351.42 MB** bundled `processed_maps/` |
| **Android APK** | **Capacitor 7.0** WebView wrapper (Java 21, Gradle 8.11, minSdk 23, targetSdk 35) | `build-android.bat` / `build-android.sh` -> copies `calculator/` + `processed_maps/` into `www/` -> `npx cap sync android` | ~4–8 MB Capacitor/Android wrapper + **351.42 MB** bundled `processed_maps/` (`.gz` renamed to `.gzip` so Android `aapt` does not inflate them) |
| **Browser Frontend** | Vanilla ES6 JS + HTML5 + CSS3 (BEM) + **Leaflet.js 1.9.4** (148 KB) + **pako.min.js** (47 KB gzip fallback) | `calculator/templates/index.html`, `calculator/static/js/app.js` | All math runs client-side in JS; Flask only serves static files |
| **Map Pipeline (Maintainer Only)** | Python stdlib (`processor/collect_maps.py`) + Jupyter Notebooks (`processor/process_maps.ipynb`, `processor/generate_contours.ipynb`) + `pngquant` (`processed_maps/reduce_size.bat`) | `processor/` | Extracts `heightmapprimary.raw` + minimap DDS from BF2/PR `server.zip` / `client.zip` |

### Dependencies
- **Python (`requirements.txt`):** `Flask==3.1.3`, `Werkzeug==3.1.6`, `Pillow>=10.0.0`, `pyinstaller>=6.0.0`, `jaraco.text>=3.8.0`
- **Node (`package.json`):** `@capacitor/android ^7.0.0`, `@capacitor/cli ^7.0.0`, `@capacitor/core ^7.0.0`
- **Bundled JS (`calculator/static/lib/`):** `leaflet.js` (147.6 KB), `leaflet.css` (14.8 KB), `pako.min.js` (46.9 KB), Leaflet marker PNGs (4.5 KB)
- **Local Toolchains Already Present on This Machine:** `rustc 1.99.0`, `cargo 1.99.0`, `rustup` targets `x86_64-pc-windows-gnu`, `x86_64-unknown-linux-gnu`, `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-gnu`, `aarch64-unknown-linux-musl`, `aarch64-linux-android`, `node`, `npm`, `python 3.14`, `gcc`. Missing for WASM target: `wasm32-unknown-unknown` + `trunk`.

---

## 2. Disk Footprint & Asset Inventory

### Repository Breakdown
| Directory / File | Files | Size (MB) | Notes |
| :--- | ---: | ---: | :--- |
| `.git/` | 30 | 910.80 | Historical large files in git objects (README warns shallow clone only) |
| `processed_maps/` | 340 | **351.42** | **97%+ of every release artifact** (85 maps; README mistakenly says 84) |
| `mortar_calc_logo.png` | 1 | 5.93 | Uncompressed root logo PNG |
| `android/` | 53 | 3.96 | Capacitor Android project |
| `calculator/` | 32 | 2.19 | Includes `preview.png` (1.58 MB) + `favicon.ico` & `icon.ico` (148 KB each) |
| `openspec/`, `processor/`, `.github/`, `raw_map_data/`, `scripts/` | 64 | 0.63 | Docs, notebooks, CI workflows (`raw_map_data/` only has `manifest.json` + README) |

### `processed_maps/` Detailed Breakdown (85 Maps)
| Asset File | Count | Total Size (MB) | Avg Size | Format & Dimensions |
| :--- | ---: | ---: | ---: | :--- |
| `minimap.png` | 85 / 85 | **170.80** | 2.01 MB | 77× `2048×2048` 8-bit Palette, 3× `2048×2048` 4-bit Palette, 2× `2048×2048` RGB, 3× `1024×1024` 8-bit Palette |
| `heightmap.json.gz` | 85 / 85 | **119.98** | 1.41 MB | Gzip level-9 compressed **ASCII JSON** `{resolution, width, height, format: "uint16", data: [u16...], compression: "none"}` |
| `contourmap.png` | 83 / 85 | **60.61** | 748 KB | Matplotlib-rendered heatmap + 5m thin / 15m thick contours (`2048×2048` mostly 8-bit Palette). Missing on `andromeda` and `shipment`. |
| `metadata.json` | 85 / 85 | 0.03 | 0.4 KB | Map config JSON (`map_name`, `map_size`, `height_scale`, `grid_scale`, `heightmap_resolution`, optional `contourmap` object) |

### Asset Compression Headroom (Measured)
1. **Eliminate `contourmap.png` (-60.61 MB / -100%):** Contours are pure derivatives of the heightmap (5m thin, 15m thick, terrain colormap). Generating them dynamically on map load from the in-memory `u16` heightmap eliminates 60.61 MB outright.
2. **Binary Delta + Byte-Split + Zstd Heightmaps (estimated -60% to -70% vs `heightmap.json.gz`):** Raw binary `u16` across all 85 maps is only **153.06 MB** uncompressed (vs 360+ MB as JSON text). Even plain row-delta + byte-plane split + `zlib` already cuts `korengal` 2144 KB -> 1022 KB (-52.3%), `muttrah_city_2` 1185 KB -> 589 KB (-50.3%), `icebreaker` 2199 KB -> 953 KB (-56.7%), lossless 16-bit. Adding 2D Paeth/average prediction + Zstd level 19 shrinks further while decoding ~10× faster than JSON parse.
3. **WebP Minimaps (estimated -70% to -80% vs `minimap.png`):** Re-encoding 2048×2048 PNG minimaps to WebP (q80–85) reduces ~170.8 MB to ~25–45 MB visually indistinguishable at map zoom levels.
4. **External / On-Demand `.prmap` Packs:** Keeping map packs out of the base executable/APK brings core releases down to **< 8 MB (Desktop)** / **< 12 MB (Android)**, with an optional single offline pack (~60–85 MB for all 85 maps, ~75–80% smaller than 351 MB).

---

## 3. Complete Feature Inventory

### Implemented Features (v1 Web + Android)
- **Map Management (`app.js`, `server.py`):**
  - Dropdown of 85 maps (`/maps/list` on Flask; static `mapsList.json` on Android), auto-loads on change, persists last map in `localStorage` (`pr_last_map`).
  - Manual **Map Size Override** dropdown: `Auto (Can be mistaken)`, `1km (1024m)`, `2km (2048m)`, `4km (4096m)`. Resets to `auto` on map change.
  - Fallback canvas placeholder if `minimap.png` fails to load.
- **Map Interaction (`app.js` + Leaflet `L.CRS.Simple`):**
  - Pan & zoom (`minZoom: -2`, `maxZoom: 2`), pinch-zoom on mobile.
  - **Left Click:** place/move Target marker (red).
  - **Shift + Left Click:** place/move Mortar marker (blue).
  - **Drag Markers:** real-time path line & range circle updates during drag; updates dropdowns, elevation, and recalculates on `dragend`; shows tooltip (`D6-5 123.4m`) while moving.
  - Stores **precise floating-point XY** (`mortarPreciseXY`, `targetPreciseXY`) when placed via map click/drag (not snapped to keypad), while snapping to keypad coordinates when edited via dropdowns.
  - Visual overlays: cyan dashed firing line, cyan 1485m flat-ground range circle, grayscale out-of-range target marker class.
- **Coordinate Inputs (`index.html`, `app.js`):**
  - Single Mortar position + single Target position (3 dropdowns each: Column `A–M`, Row `1–13`, Keypad `1–9`; default `D6-5` and `E7-5`).
  - `Enter` key in any dropdown or height-offset field triggers calculation.
  - **Target Height Offset (m):** numeric input (`0` to `100`, step `0.5`, hint: `1 floor ≈ 2.5m`), added to target ground elevation only.
- **Layer & Display Toggles:**
  - `Show Grid` checkbox (default OFF) — toggles 41×41 keypad overlay + column/row labels.
  - `Terrain Map` checkbox (default ON) — toggles `minimap.png`.
  - `Contour Map` checkbox (default OFF, auto-disabled if unavailable) — overlays `contourmap.png` at opacity `0.5` over terrain or `1.0` standalone.
  - `Dark Mode` checkbox (default ON, persisted in `localStorage` as `pr_theme_mode`).
- **Results Display:** Distance (m), Azimuth (°), Height Δ (±m), Elevation (mils primary, degrees secondary), Time of Flight (s), status banner (`OK`, `EXTREME_ELEVATION`, `TOO_CLOSE`, `UNREACHABLE`).
- **Responsive Mobile Layout (`styles.css`, `app.js`):**
  - Portrait (`<=900px`): stacked layout with collapsible Inputs/Results accordion (only one open at a time, both start collapsed).
  - Landscape (`max-height: 600px`): 2-column grid (map left, 280px sidebar right).
  - Desktop scales entire `.calculator` to `transform: scale(0.8)` over `125vw × 125vh`.

### Missing / Not Implemented in Original
- No keyboard text input for grid references (parser `parseGridReference` exists in `coordinates.js` but is unused in the UI).
- No copy-to-clipboard button, no always-on-top HUD mode, no multi-target / fire mission list, no elevation cross-section / terrain obstruction check, no weapons other than standard mortar (no grenadier, no rocket technical/artillery).
- On Android, `Shift + Tap` is documented in `ANDROID.md` for placing the mortar — virtually unusable on touchscreens without a dedicated mode toggle!

---

## 4. Exact Ballistic Math, Coordinate & Heightmap Formulas (Verbatim)

### 4.1 Physics Constants (`calculator/static/js/ballistics.js:22-40`)
```javascript
export const PR_PHYSICS = Object.freeze({
  GRAVITY: 14.86,                       // m/s² (PR engine gravity, NOT 9.8)
  PROJECTILE_VELOCITY: 148.64,          // m/s
  MAX_ELEVATION_ANGLE: 89 * Math.PI / 180, // 1.5533430342749535 rad (~1582.22 mils)
  MILS_PER_CIRCLE: 6400,                // NATO mils
  DEGREES_PER_CIRCLE: 360,
  RADIANS_PER_CIRCLE: 2 * Math.PI
});
```
> Note: `MAX_RANGE = 1500` appears in docs (`openspec/project.md`, `BALLISTICS_GUIDE.md`) but is **NOT** in `PR_PHYSICS` and is **NOT** enforced in code. Maximum flat-ground range is `v²/g = 148.64² / 14.86 = 1486.79997 m`. Minimum flat-ground range at `89°` is `(v²/g) * sin(178°) ≈ 51.889 m`. Downhill shots (`ΔZ < 0`) can exceed 1500m.

### 4.2 Distance, Azimuth, Elevation & Time of Flight (`ballistics.js`)
Coordinate system: origin `(0, 0)` at **top-left (Northwest)**, `+X` = East, `+Y` = South, `+Z` = Up.
```javascript
// Horizontal distance (meters)
dx = x2 - x1;
dy = y2 - y1;
D = Math.sqrt(dx * dx + dy * dy);

// Compass azimuth (degrees, 0°=N, 90°=E, 180°=S, 270°=W)
azimuth = Math.atan2(dx, -dy) * (180 / Math.PI);
if (azimuth < 0) azimuth += 360;

// Height difference (meters)
dZ = target.z - mortar.z; // target.z = targetBaseZ + targetHeightOffset

// High-angle elevation (radians)
// Valid only if D >= 1, discriminant >= 0, and 0 <= phi <= MAX_ELEVATION_ANGLE (89°)
discriminant = v^4 - g * (g * D^2 + 2 * v^2 * dZ);
phi = Math.atan((v^2 + Math.sqrt(discriminant)) / (g * D));

// Angular conversions
mils    = phi * (6400 / (2 * Math.PI));
degrees = phi * (360  / (2 * Math.PI));

// Time of flight (seconds)
horizontalTime = (Math.abs(Math.cos(phi)) > 1e-12) ? D / (v * Math.cos(phi)) : Infinity;
verticalTime   = Math.max((v * Math.sin(phi) - Math.sqrt(v^2 * Math.sin(phi)^2 - 2 * g * dZ)) / g,
                          (v * Math.sin(phi) + Math.sqrt(v^2 * Math.sin(phi)^2 - 2 * g * dZ)) / g);
// If finite and |horizontalTime - verticalTime| <= 1e-6 -> average; else horizontalTime (or verticalTime if non-finite)
```
**Validation Statuses (`validateFiringSolution`):**
- `D < 1` -> `TOO_CLOSE` (`valid: false`)
- `discriminant < 0` -> `UNREACHABLE` (`valid: false`)
- `elevationAngle === null` (including `phi > 89°`!) -> `UNREACHABLE` (`valid: false`)
- `|dZ| > 200` -> `EXTREME_ELEVATION` (`valid: true`, warning)
- Otherwise -> `OK` (`valid: true`)

### 4.3 Grid Coordinate System (`coordinates.js`)
- **Columns:** `A`..`M` (`0..12`), also accepts NATO words (`Alpha`..`Mike`).
- **Rows:** `1`..`13` (`rowIndex = row - 1`).
- **Grid Scale:** `gridScale = mapSize / 13` (exact float: `78.7692m` for 1024m, `157.5385m` for 2048m, `315.0769m` for 4096m).
- **Keypad Offsets (`KEYPAD_OFFSETS`):**
  ```text
  7: (0.0, 0.0)   8: (0.5, 0.0)   9: (1.0, 0.0)
  4: (0.0, 0.5)   5: (0.5, 0.5)   6: (1.0, 0.5)
  1: (0.0, 1.0)   2: (0.5, 1.0)   3: (1.0, 1.0)
  ```
- **Forward (`gridToXY`):** `x = colIdx * gridScale + offset.x * gridScale`, `y = (row - 1) * gridScale + offset.y * gridScale`.
- **Reverse (`xyToGrid`):** `colIdx = floor(x / gridScale)`, `rowIdx = floor(y / gridScale)`; within-square fraction `(x % gridScale) / gridScale` bucketed `< 0.33` / `< 0.67` / `>= 0.67`.
- **Regex (`parseGridReference`):**
  `/^((?:alpha|bravo|charlie|delta|echo|foxtrot|golf|hotel|india|juliet|kilo|lima|mike|[A-Ma-m]))\s*(\d{1,2})[-\s]*(?:kpad\s*)?(\d)$/i`

### 4.4 Heightmap Sampling (`heightmap.js`)
```javascript
// Clamp x, y to [0, mapSize]
pixelsPerMeter = (resolution - 1) / mapSize;
pixelX = x * pixelsPerMeter;
pixelY = y * pixelsPerMeter;

// Y-axis flip (heightmap row 0 = South, world Y=0 = North)
flippedPixelY = (resolution - 1) - pixelY;

// Bilinear interpolation (x0 = floor, x1 = min(x0+1, res-1), same for y)
top    = tl + fx * (tr - tl);
bottom = bl + fx * (br - bl);
rawVal = top + fy * (bottom - top);

// Elevation in meters
elevation = (rawVal / 65535.0) * heightScale;
```

---

## 5. Known Bugs, Bottlenecks & Bloat (Flagged for Review)

These issues exist in the current repository and **require explicit decisions before Phase 1 locks behavior**:

1. **[CRITICAL DATA BUG] All 85 maps have hardcoded fallback `height_scale: 300` and broken `map_size` inference:**
   - `process_maps.ipynb` searched for `heightmapCluster.create` in `init.con` and `HeightmapCluster.setHeightScale` in `terrain.con`, which did not match PR/BF2's actual `Heightdata.con` format.
   - Result: **Every single map (85/85)** fell back to `height_scale = 300`, **all 74 maps with `1025×1025` resolution** fell back to `map_size = 2048` (even actual 4km maps like `kashan_desert`, `khamisiyah`, `black_gold`, `saaremaa`, `yamalia`), and **all 11 maps with `513×513` or `257×257` resolution** (`andromeda`, `asad_khal`, `assault_on_mestia`, `deagle5`, `fallujah_west`, `gaza_2`, `hill_488`, `merville`, `shipment`, `tad_sae`, `test_bootcamp`) fell back to **`map_size = 4096`**!
   - **Question 1:** For v1 parity, preserve existing `metadata.json` values + keep Map Size override (and add optional Height Scale override), OR also fix true map sizes / height scales from PR game files?
2. **[BUG] Live `heightmap.js` vs Test Suite Y-Flip Discrepancy:**
   - Live `heightmap.js:getElevation()` flips Y (`flippedPixelY = (resolution - 1) - pixelY`).
   - `test_integration.js`, `test_map_specific.js`, and `test_in_game.js` define local copies of `getElevation` that **do NOT flip Y**!
   - `docs/golden_tests.json` records the **live app (Y-flipped)** results as primary and stores `legacyNoFlipReference` alongside each map case.
   - **Question 2:** Confirm Y-flip matches in-game PR minimap orientation (consistent with `generate_contours.ipynb`'s `FLIP_TOP_BOTTOM` fix).
3. **[BUG] Grid Geometry Mismatch (`coordinates.js` vs `app.js`):**
   - `app.js:addGridOverlay()` draws a **41×41 keypad grid** (1 padding keypad on all 4 sides + 13×3 major squares), matching BF2/PR's minimap border padding.
   - `coordinates.js` divides `mapSize / 13` with **zero padding** AND places keypads `7/9/1/3` on square **corners** (`0.0 / 0.5 / 1.0`) instead of sub-cell centers (`1/6, 1/2, 5/6`), causing `A1-9 == B1-7` and causing `xyToGrid` to throw on `M13-3` (`x = mapSize`).
   - Additionally, `addGridOverlay()` places column labels at Leaflet `y = 0.5 * keypadSize` (bottom edge instead of top edge).
   - **Question 3:** Should `pr-core` keep a `legacy_grid_parity` mode for golden tests and use proper 41-keypad or centered sub-cell coordinates in the new UI?
4. **[BUG] Uncaught `TypeError` on Unreachable Shots (`app.js:969`):**
   - `displayResults()` calls `solution.timeOfFlight.toFixed(1)` without null-checking; when `valid === false`, `timeOfFlight` is `null`, throwing a `TypeError` that `autoCalculateFiringSolution` catches and silently resets the UI to `"Place markers and calculate"`.
5. **[BUG] Dead Code `ANGLE_TOO_HIGH` (`ballistics.js:365`):**
   - `calculateElevationAngle()` already returns `null` when `angle > 89°`, so `validateFiringSolution()` always returns `'UNREACHABLE'` before reaching line 365 (`'ANGLE_TOO_HIGH'`). Also comment on line 30 says `1.48353 rad = 1511 mils` (85°) while code uses `89°` (`1.55334 rad = 1582.22 mils`).
6. **[MEMORY LEAK] Unbounded Heightmap Cache (`heightmap.js:23`):**
   - `heightmapCache` and `metadataCache` grow forever across map switches; `clearCache()` is never called by `app.js`.
7. **[UX BUG] Android Mortar Placement:**
   - `handleMapClick` relies on `e.originalEvent.shiftKey` to place the mortar — Android touchscreens have no Shift key.
8. **[MISSING DATA] Grenadier & Rocket Technical Ballistic Parameters:**
   - The repo contains **zero** weapon parameters for Man-Handled Grenadiers (M203, GP-25, M320, etc.) or Rocket Technicals/Artillery (UB-32, BM-21 Grad). These must live in an editable `data/weapons.toml` with documented provisional values marked for PR `.tweak` / local test-range verification.
