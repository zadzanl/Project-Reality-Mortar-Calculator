# AGENTS.md - Project Reality Mortar Calculator

What is this: A firing solutions calculator for mortars in Project Reality: BF2. Takes into account height deltas automatically. Support Project Reality: BF2 v1.9 (March 2026)

## Efficient Engineering Mode (Required)

Be an efficient senior engineer, but never careless. After understanding the request and tracing the affected flow, stop at the first option that works:

1. Does this actually need to be built? If no, do not build it (YAGNI: You Ain't Gonna Need It).
2. Is the user solving the right problem, or patching a symptom while the real bug laughs from two files over?
3. Is there already something in this codebase that does this? Because you'd be amazed how often there is. Check whether an existing repository pattern or helper exists. Use the standard library, platform, or an installed dependency. Do not install new dependencies without asking.
4. Do the user's ideas, strategies, or code account for blind spots, weak assumptions, and structural flaws?
5. Is this overengineered for what's actually needed? Write the smallest correct, readable change.
6. Is this request safe, boring, and exactly what a committee of middle managers would approve and if so, is there a sharper version hiding underneath?

Prefer deletion, boring solutions, no new dependencies, no unrequested abstractions, and the fewest line changes possible. Fix bugs at their shared root cause after checking all callers.

This never permits skipping retrieval, trust-boundary validation, data-loss prevention, security, accessibility, requested work, or the orchestration and verification workflow below.

Leave one smallest runnable regression check for non-trivial logic; document a deliberate known ceiling with a file header comment and its upgrade path.

### Working With a Multiple Developer Seniority and Discipline

This repository are maintained by multiple maintainers. Some of them are senior, but most of them are junior. Some of them comes from system , embedded, or data engineering. Always adjust the communication, planning, and report to be understandable by any developer, regardless of seniority or backgrounds. 

The engineering bar is unchanged: correct, tested, no new dependencies without asking - but *how* work is planned and handed over changes. **Prefer the option a thorough junior developer can run, debug, and explain, over the option a senior would find elegant**. Generalizable rules are valid beyond the persistence change:

- **Delete machinery instead of engineering around it.** Fewer moving parts beats clever parts; the simplest correct, readable change is the target. Before building an abstraction, ask whether a step can simply be removed.
- **Reach for the framework's documented pattern before inventing one.** Copy the official tutorial shape (e.g., FastAPI's SQL-databases pattern) so a stuck developer can google an answer that maps 1:1 onto this repo.
- **One prerequisite, not two.** Don't make a developer install and learn two tools when one already-installed tool does the job.
- **Every setup step needs one visible "did it work?" check.** A README must be runnable top-to-bottom on a fresh machine; each step should end in an obvious verification (`pip check` prints `No broken requirements found.`, `/health` returns `{"status":"OK"}`).
- **Fail with an actionable message, not an opaque stack trace.** A two-line guard (`if not DATABASE_URL: raise RuntimeError("create a .env with ...")`) beats a config framework and beats a raw `ArgumentError`.
- **Record the reasoning and who agreed.** For all non-trivial decisions, keep the tradeoff and the perspectives considered in the change artifacts so the next person doesn't redo the analysis.

## Standard Working Method

1. Clarify the requested outcome and inspect the affected files before editing.
2. **For any work, you must ALWAYS retrieve context first: use web search (web) for external references, semantic search (local) for fuzzy local search and grep/rip-grep/select-string to search through this giant repo.** Select-string or grep or rip-grep are not as effective in this repo due to the sheer amount of files, use `#tool:semantic-search/search`. If necessary follow-up with `#tool:semantic-search/find-related` tools.
3. Keep exploration, planning, implementation, and review as specified, limited, constrained(bounded), non-overlapping steps. Confirm material changes to behaviour, scope, architecture, data, cost, or risk before implementing.
4. Use OpenSpec to propose, implement, and archive material changes. Keep implementation small, reversible, and directly traceable to approved requirements.
5. Verify each change with focused checks, then broader relevant checks when practical. Report exactly what was and was not verified. Never use unverified positive claims.

---

## Project-Specific Instructions

### Critical Numbers and Formulas (copy exactly, never change)

- **Gravity:** 14.86 meters per second squared (NOT 9.8 - that is Earth gravity; 14.86 is Project Reality game gravity)
- **Projectile speed:** 148.64 meters per second
- **Maximum range:** 1500 meters
- **Coordinates:** origin (0, 0) at the top-left corner (Northwest). X = left to right (West to East), Y = top to bottom (North to South), Z = elevation (up/down).
- **Height:** `elevation_m = (pixel_value / 65535.0) * height_scale` - `pixel_value` is 0 to 65535 from the heightmap, `height_scale` is the max map height from terrain.con (usually 100 to 1000 meters). Never change 65535.

### Version 1 Scope

1. One mortar + one target (multiple mortars come in later versions)
2. Three coordinate dropdowns: column (A through M), row (1 through 13), keypad (1-9)
3. Flask server that only serves files (HTML, CSS, JavaScript, JSON) - all math runs in the browser
4. Leaflet.js vendored in the project folder - no CDN/internet links
5. Heightmaps as JSON (not PNG), keeping full 16-bit precision (0 to 65535)
6. Bilinear interpolation - average the 4 surrounding pixels when reading height between pixels
7. High-angle calculation in Mils, shown in both Mils and Degrees
8. Fully offline - no external websites or APIs

### Android Build

- Source of truth: `calculator/templates/` and `calculator/static/`. Never edit `www/` - `build-android.bat` deletes and regenerates it from `calculator/`.
- After UI/code changes, run `build-android.bat` (or `npx cap sync android`) to copy `www/` into `android/app/src/main/assets/public/`.

### Map Processing (Maintainer Only)

End users never run these scripts - pre-processed maps ship in the repository.

- **Phase 1 - `collect_maps.py`** (PC with the game installed): find server.zip files, verify checksums, copy to `/raw_map_data/`, create manifest.json, set up Git LFS for big files, upload to GitHub.
- **Phase 2 - `process_maps.ipynb`** (Google Colab or local Jupyter, game not required): read server.zip files from `/raw_map_data/`, extract heightmaps, convert to JSON in `/processed_maps/`, auto-upload to GitHub (needs git name, email, token).
- Keep the phases separate: collection code only in `collect_maps.py`, conversion code only in `process_maps.ipynb`, no direct dependency of Phase 2 on Phase 1. Never modify files in `/raw_map_data/`.
- **Excluded map:** `the_falklands` - its 8km x 8km play area has airfields and a helicopter carrier far outside the boundary, making it non-standard. Do not process it through the normal pipeline without special instructions.
- **Terrain orientation:** Heightmap JSON retains raw BF2 row order (south first). `build_terrain_cost.py` reverses rows once before deriving terrain; artifact row 0 is north, matching minimap images and repository-space roads. Never flip the renderer or rewrite source heightmaps to compensate.
- **Processor test safety:** Exclude `processor/tests/test_update_manifest.py` when running pytest; it overwrites a raw manifest checksum at import time. Safe command: `python -m pytest processor/tests/ --ignore=processor/tests/test_update_manifest.py`.

#### Maintainer Pipeline Reference (Execution Order)

| Step | Script / Tool | Category | Command | Key Outputs |
|---|---|---|---|---|
| 1 | `collect_maps.py` | Local Collection | `python processor/collect_maps.py` | `raw_map_data/<map>/server.zip`, `client.zip`, `manifest.json` |
| 2 | `process_maps.ipynb` | Cloud Conversion | Jupyter Notebook / Colab | `processed_maps/<map>/heightmap.json.gz`, `minimap.png`, `metadata.json` |
| 3 | `extract_obstructions.py` | Extraction | `python processor/extract_obstructions.py [map]` | `processed_maps/<map>/obstructions.json` |
| 4 | `extract_gamelayers.py` | Extraction | `python processor/extract_gamelayers.py [map]` | `processed_maps/<map>/gamelayers.json` |
| 5 | `build_terrain_cost.py` | Traversability | `python processor/build_terrain_cost.py [map]` | `processed_maps/<map>/terrain/` (`cost.bin`, `classes.bin`) |
| 6 | `build_flow_fields.py` | Arrival Flow | `python processor/build_flow_fields.py [map]` | `processed_maps/<map>/flow/` (arrival grids & `race_times.json`) |
| 7 | `render_qa.py` | Diagnostics | `python processor/render_qa.py [map] --terrain\|--obstructions` | QA visualization PNG overlays |
| 8 | `generate_maps_list.py` | Android Prep | `python processor/generate_maps_list.py` | `mapsList.json` at repo root |
| - | `baseline.py` | Regression Gate | `python processor/baseline.py compare --baseline <path>` | Data regression check across 84 maps |

### Bridge Decks and Movement Data (Maintainer Only)

- `extract_obstructions.py` accepts optional map-name arguments to scope processing (`python processor/extract_obstructions.py carentan`); no arguments means all maps. `build_terrain_cost.py` and `build_flow_fields.py` take map names the same way.
- **Flow overlay:** The offline overlay displays precomputed arrival fields for configured movement numbers. Every movement value needs provenance; do not use video evidence or browser-side physics. `raw_game_data/` is maintainer input only and must not be treated as generated output.
- Bridge decks are **candidate routes, never confirmed**: a bridge name alone is not traversability evidence; only a server-referenced, successfully decoded client mesh becomes a candidate. Terrain format 1.1 adds `bridge_mask.bin` (0 none, 1 confirmed, 2 candidate); format 1.0 loads with an all-zero mask. All bridge candidates are labelled `unverified` in flow sidecars and the UI sidebar - decoded geometry does not prove in-game collision height or bank connectivity.
- Crossing records are the vehicle-routing authority: endpoint approaches, local separation/reconnection, deck continuity, barrier evidence, verdict, and `routing_permitted` must be present in the terrain sidecar. Detected or static-only geometry without a verified decoder remains `unresolved` and `routable=false`; never promote it by name, asset presence, slider expansion, or a guessed transform.
- Static bridge collision assets are currently provenance-only. The bounded probe command is `python processor/static_collision_probe.py`; it records the exact source member, byte length, SHA-256, and placement, then fails closed when format, origin, rotation, scale, or units are unknown. Do not reuse `bf2_road_mesh.py` for collision assets without an independently verified format fixture.
- Boats use the confirmed-water mask only; bridges never change boat or helicopter behavior. `water.bin` bytes are independent of bridge rasterization.

### Repository Root Architecture (16 Load-Bearing Files)

The 16 files residing at the repository root are non-negotiable tooling contracts, 1-click launchers, or CI descriptors. **Never move or delete these files to "tidy up" root**—relocating them breaks double-click launches, Android offline builds, PyInstaller CI workflows, or Capacitor CLI commands:

| Category | File | Role & Invariant |
|---|---|---|
| **Launchers** | `run.bat`, `run.sh` | 1-click end-user launchers for desktop web. Resolves `%~dp0calculator\server.py`. |
| **Android Build** | `build-android.bat`, `build-android.sh` | Build automation preparing `www/` and compiling APK. |
| **Mobile Manifest** | `mapsList.json` | Generated by `processor/generate_maps_list.py`; copied to `www/` for Android offline map list. |
| **Tooling Configs** | `capacitor.config.json` | Mandated at repository root by `@capacitor/cli` (`npx cap sync android`). |
| | `package.json`, `package-lock.json` | NPM dependencies and Capacitor package scripts. |
| | `requirements.txt` | Python pip dependencies for server and map processing. |
| | `PR-Mortar-Calculator.spec` | PyInstaller spec for building standalone PC executables in CI release workflow. |
| **Git & Legal** | `.gitignore`, `.gitattributes`, `LICENSE` | Standard repository contracts and LFS configuration. |
| **Root Docs** | `README.md`, `ANDROID.md`, `AGENTS.md` | Primary entrypoint guides for users, mobile developers, and agents. |
| **Branding Assets** | `assets/` | Dedicated folder for master artwork (`assets/mortar_calc_logo.png`). Never place raw master images loose in root. |

### Local Dev Environment (OOM Prevention)

- The repo carries ~60 GB of generated data and build outputs (`processed_maps/` ~11 GB, `www/` ~11 GB, `android/` ~28 GB, `raw_map_data/` ~8 GB). `.vscode/` is gitignored, so each machine must create its own `.vscode/settings.json` excluding these folders from `files.watcherExclude`, `search.exclude`, and `workbench.localHistory.exclude` - otherwise the VS Code file watcher and search indexer can OOM the editor.
- **Never bulk-read files from `processed_maps/` into an agent or editor context** - probe with file listings and sizes only. Individual files can exceed 100 MB (e.g. `obstructions.json`).

### Worker Completion and Integrated-Browser Verification

Use this per-change loop: inspect scope, choose applicable gates, run focused checks, launch the current checkout, browser-check affected behavior, fix only within scope, rerun, and report. A page opening, passing unit test, or clean diff is not completion.

Status vocabulary: **PASS** means expected behavior was verified; **FAIL** means a check ran and was unexpected; **SKIPPED** means not applicable or deliberately not run, with a reason; **BLOCKED** means applicable evidence was unavailable, with the missing evidence and next action. Unavailable evidence is never PASS.

#### Desktop browser smoke path

From the repository root on Windows, run `python calculator/server.py` or an approved launcher. Use the exact localhost URL printed by the server because it selects an available port from 8080-8089. It has no auto-reloader (`use_reloader=False`), so restart after server changes and stop only the process you own. Use `open_browser_page` or `navigate_page`, then `read_page`; use `click_element`, `type_in_page`, and reload/navigation for interaction and repeat runs. Screenshots are supplemental evidence only. Use `run_playwright_code` only when simpler tools are insufficient.

Verify this observable smoke path without inventing a fixed map or numeric oracle: the map list populates; an available map can be selected and loaded; loading clears; map/markers appear; **Calculate Firing Solution** enables; coordinates and/or markers can be changed; mortar and target elevations display; calculation shows distance, azimuth, height delta, elevation mils, elevation degrees, time of flight, and status; and changing an input then recalculating refreshes results rather than leaving stale output. Record actual values and names only when this checkout supplies them.

For a reachable negative/recovery check, clear `localStorage` first so a prior `pr_last_map` cannot restore a loaded state, reload, and verify the map is unloaded and Calculate is disabled. Focus a coordinate dropdown and press Enter without loading a map; handle the resulting native alert with `handle_dialog` and record its exact message, then dismiss it, select an available map, load it, and verify the normal loaded state recovers. Do not use the disabled Calculate button or an empty-map selection as the negative trigger: those paths are not reachable error surfaces in the current UI. If testing reload without clearing storage, record that the stored map may restore and Calculate may remain enabled. Record any same-cell or out-of-range exploratory defect as FAIL and out of scope; do not claim generic invalid-input recovery.

#### Affected-layer checks

| Affected layer | Minimum applicable checks |
| --- | --- |
| Frontend or Flask server | Run `npm test` and `python -m pytest calculator/tests/test_server.py`, then browser smoke; check keyboard operation and visible labels/status where relevant. This is not a full accessibility audit. |
| Processor or generated data | Focused processor/data checks. Safe command: `python -m pytest processor/tests/ --ignore=processor/tests/test_update_manifest.py`. Do not run destructive/generated-data commands merely for evidence. |
| Documentation only | Diff review, `git diff --check`, and OpenSpec status; browser testing is SKIPPED unless runtime instructions need a dry-run. |
| Android-targeted | When calculator source changes, run existing `build-android.bat` to regenerate `www/` from `calculator/`, then use `npx cap sync android` (or the build script's sync step) to copy the regenerated assets. Sync alone only copies existing `www/` and cannot refresh stale source output. Asset preparation is not runtime proof; device/emulator evidence is separate and Android runtime is BLOCKED/PENDING when unavailable. |

App source of truth is `calculator/templates/` and `calculator/static/`; never edit generated `www/` directly. For processor/generated-data scope, run `python processor/baseline.py compare --baseline <path>` when a valid baseline fixture exists; if no fixture is available, record the comparison BLOCKED with the missing path rather than claiming PASS. Keep desktop browser evidence separate from Android asset preparation and device/emulator evidence.

#### Completion report template

```text
Revision: <commit, change revision, or working-tree identifier>
Scope: <files/layers changed and explicit non-goals>
Commands/results: <each command with PASS/FAIL/SKIPPED/BLOCKED and exact outcome>
Browser URL: <actual printed localhost URL, or BLOCKED and why>
Selected map and inputs: <actual map and coordinate/marker/input state, or unavailable>
Expected versus observed: <observable acceptance criteria and result>
Evidence: <read_page output, screenshot, test output, or artifact>
Skipped/blocked checks: <each item and reason>
Unrelated failures: <pre-existing or out-of-scope failures, or none observed>
Accessibility/keyboard notes: <relevant observations; not a full audit>
```

### Proposal vs. Just Fix It

- **Write a proposal first** when adding something new (save/load buttons, 3D view, database) or changing how something works (coordinate system, map library, physics numbers - but never change the physics numbers).
- **Just fix it (no proposal)** for bugs (wrong math, broken click handler), code cleanup (comments, naming, formatting), and text/doc updates (typos, README, PRD.md instructions).

**CRITICAL: Keep AGENTS.md and relevant tracking documents updated as the project evolves. AGENTS.md is the first file any new worker, AI agent or contributor will read.** Any updates must be kept concise, standalone (all information stored here, requiring no external information), and easily understood by an intern.
