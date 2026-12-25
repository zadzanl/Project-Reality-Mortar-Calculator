# Architecture & Navigation Map: Project Reality Mortar Calculator

Welcome to the **Project Reality Mortar Calculator** repository! This document serves as the comprehensive onboarding and navigation map for maintainers and developers.

---

## 1. Why the Root Looks Unusual

To a newcomer, placing several data directories, build scripts, configuration specs, and static assets directly at the repository root might look unconventional. However, this structure is **fully intentional**:

- **Flask, PyInstaller, & Capacitor Runtime Hardcoding:** Runtime scripts (`run.bat` / `run.sh`), PyInstaller bundling (`PR-Mortar-Calculator.spec`), and Capacitor mobile wrapping (`capacitor.config.json`) explicitly resolve paths relative to the repository root directory.
- **Data Bundling & Asset Resolution:** `processed_maps/` is read directly by the Flask server (`calculator/server.py`) and bundled by `PR-Mortar-Calculator.spec`, `mapsList.json` is copied into `www/` for offline Android builds, and `mortar_calc_logo.png` is consumed by `scripts/update_logos.py` to generate app icons.
- **Do Not Move Root Files:** Moving root files or data folders without updating `server.py`, `.spec`, and build scripts will break local execution, PyInstaller bundling, and Android compilation.

---

## 2. Directory & Root File Map

| Path / Name | Type | Tracked in Git? | Purpose / Description |
| :--- | :--- | :--- | :--- |
| [`calculator/`](calculator/) | Directory | Yes | Web application source code (HTML templates in `templates/`, client-side JS/CSS in `static/`, and Flask static file server in `server.py`). |
| [`processor/`](processor/) | Directory | Yes | Maintainer-only map data collection (`collect_maps.py`) and conversion pipelines (`process_maps.ipynb`, `process_one_map.py`). |
| [`scripts/`](scripts/) | Directory | Yes (`__pycache__/` gitignored) | Utility scripts (`scripts/update_logos.py`, `scripts/report_payload_size.py`, and `scripts/tests/`). |
| [`android/`](android/) | Directory | Partially tracked | Capacitor Android native project generated when building the Android APK (source/config tracked; build outputs gitignored). |
| [`openspec/`](openspec/) | Directory | Partially tracked | OpenSpec governance specs (`specs/` tracked; `changes/` holds tracked files plus untracked WIP change proposals). |
| [`processed_maps/`](processed_maps/) | Directory | Partially tracked (Regular Git; LFS disabled in `.gitattributes`) | Pre-processed 16-bit heightmap `.json.gz` files, metadata, and preview images (local experimental `flow/`, `terrain/`, `gamelayers.json`, `obstructions.json*` outputs are gitignored). |
| [`raw_map_data/`](raw_map_data/) | Directory | Partially tracked | Raw extracted map files collected from game archives (`README.md` and `manifest.json` tracked; per-map folders gitignored). |
| `raw_game_data/` | Directory | No (Gitignored / Local-only) | Local-only shared PR archives (`common_server.zip`, etc.) used as maintainer reference/input for experimental `openspec/changes/` work (not read by `processor/`). |
| [`.github/`](.github/) | Directory | Yes | GitHub Actions CI/CD workflows (`workflows/build-release.yml`), templates, and prompts. |
| `.vscode/` | Directory | No (Gitignored / Local-only) | Workspace editor settings (`settings.json`) excluding heavy data folders from search indexing. |
| [`run.bat`](run.bat) / [`run.sh`](run.sh) | File | Yes | Quickstart launcher scripts for running the local Flask development server. |
| [`build-android.bat`](build-android.bat) / [`build-android.sh`](build-android.sh) | File | Yes | Automation scripts that bundle `calculator/` and map assets into `www/` and sync with Capacitor Android. |
| [`PR-Mortar-Calculator.spec`](PR-Mortar-Calculator.spec) | File | Yes | PyInstaller packaging configuration for building standalone Windows/Linux desktop executables. |
| [`capacitor.config.json`](capacitor.config.json) | File | Yes | Capacitor mobile container configuration. |
| [`package.json`](package.json) | File | Yes | Node.js dependencies and build scripts for Capacitor. |
| [`requirements.txt`](requirements.txt) | File | Yes | Python package dependencies (Flask, Werkzeug, etc.). |
| [`mapsList.json`](mapsList.json) | File | Yes | Offline map index (`count` and `{name, path}` list) copied into `www/` for Android/Capacitor `/maps/list` replacement. |
| [`mortar_calc_logo.png`](mortar_calc_logo.png) | File | Yes | Source brand image converted by `scripts/update_logos.py` into UI favicons, desktop `.ico`, and Android icons/splash screens. |

---

## 3. What Connects to What (Data & Build Flows)

```mermaid
flowchart TD
    subgraph DataPipeline["Maintainer Map Pipeline"]
        A["PR:BF2 Install"] -->|processor/collect_maps.py| B["raw_map_data/"]
        B -->|processor/process_maps.ipynb / process_one_map.py| C["processed_maps/"]
        C -->|processor/generate_maps_list.py| D["mapsList.json"]
    end

    subgraph RuntimeApp["Runtime Web and Desktop App"]
        C --> E["calculator/server.py"]
        F["calculator/templates/ & calculator/static/"] -->|Served by Flask| E
        G["run.bat / run.sh"] --> E
        H["PR-Mortar-Calculator.spec"] -->|PyInstaller Bundle| E
    end

    subgraph AndroidBuild["Android APK Build"]
        F -->|build-android.bat / .sh| I["www/ directory (gitignored)"]
        C -->|Copied into www/| I
        D -->|Copied into www/| I
        I -->|npx cap sync android| J["android/ container"]
        J -->|Gradle build| K["Android APK"]
    end

    subgraph CIRelease["CI/CD Release"]
        L[".github/workflows/build-release.yml"] -->|workflow_dispatch PC build| H
        L -->|workflow_dispatch inline www/ staging| I
    end
```

- **Map Pipeline (Maintainer-only):** `PR:BF2 Install` (`mods/pr/levels/`) data is collected via [`processor/collect_maps.py`](processor/collect_maps.py) into [`raw_map_data/`](raw_map_data/), converted via [`processor/process_maps.ipynb`](processor/process_maps.ipynb) / [`processor/process_one_map.py`](processor/process_one_map.py) into [`processed_maps/`](processed_maps/), and indexed via [`processor/generate_maps_list.py`](processor/generate_maps_list.py) into [`mapsList.json`](mapsList.json).
- **Web / Desktop App:** [`calculator/server.py`](calculator/server.py) reads [`processed_maps/`](processed_maps/) directly and dynamically builds `/maps/list` (`list_maps()`). [`run.bat`](run.bat) / [`run.sh`](run.sh) launches the Flask server. For desktop distribution, [`PR-Mortar-Calculator.spec`](PR-Mortar-Calculator.spec) bundles `calculator/templates`, `calculator/static`, and `processed_maps`.
- **Android APK Build:** [`build-android.bat`](build-android.bat) / [`build-android.sh`](build-android.sh) generates the gitignored `www/` directory and selectively copies mortar-calculator map assets. [`mapsList.json`](mapsList.json) stores `{count, maps: [{name, path}]}` for offline Android/Capacitor `/maps/list` replacement, while per-map configs live in `processed_maps/<map>/metadata.json`. [`mortar_calc_logo.png`](mortar_calc_logo.png) is used by [`scripts/update_logos.py`](scripts/update_logos.py) to generate app icons and branding logos.
- **CI/CD:** [`.github/workflows/build-release.yml`](.github/workflows/build-release.yml) runs on `workflow_dispatch` (manual trigger only), building PC executables (`PR-Mortar-Calculator.spec`), Android APKs via inline `www/` staging (`cp -r processed_maps www/`, `sed` path rewrites, `npx cap sync android`, `./gradlew assembleDebug` rather than invoking `build-android.sh`), and creating GitHub Releases.

---

## 4. Documentation Index

All core project documentations are indexed below:

- **Root Guides:**
  - [`README.md`](README.md) - Main repository overview and quickstart instructions.
  - [`AGENTS.md`](AGENTS.md) - Core guidelines for AI agents and maintainers (*Note: References `PRD.md`, which is not currently present in the repository root*).
  - [`ANDROID.md`](ANDROID.md) - Detailed guide for building and deploying the Android APK via Capacitor.
- **Processor & Map Guides:**
  - [`processor/README.md`](processor/README.md) - Map collection and processing documentation.
  - [`processed_maps/README.md`](processed_maps/README.md) - Processed map data storage notes.
  - [`raw_map_data/README.md`](raw_map_data/README.md) - Raw map data collection notes.
- **Calculator & Ballistics Guides:**
  - [`calculator/README.md`](calculator/README.md) - Web application architecture and front-end usage.
  - [`calculator/BALLISTICS_GUIDE.md`](calculator/BALLISTICS_GUIDE.md) - Detailed breakdown of Project Reality mortar ballistics physics, gravity (14.86 $\text{m/s}^2$), projectile speed (148.64 $\text{m/s}$), and trajectory calculations.
  - [`calculator/tests/test_in_game.md`](calculator/tests/test_in_game.md) - In-game testing methodologies and verification notes.
- **Governance & OpenSpec:**
  - [`openspec/project.md`](openspec/project.md) - OpenSpec project specification and technical conventions.
  - [`openspec/changes/README.md`](openspec/changes/README.md) - OpenSpec change proposals index and guidelines.
  - `openspec/specs/` - Feature and system specifications.
  - `openspec/changes/` - Active and untracked WIP change proposals.

---

## 5. Editor Search & Current Local WIP

- **VS Code Optimization & Local Settings Note:** The `.vscode/` directory is gitignored (local-only, not shared automatically on fresh clones). For new contributors, the recommended `search.exclude` and `files.watcherExclude` settings are:
  ```json
  {
    "files.watcherExclude": {
      "**/node_modules/**": true,
      "**/processed_maps/**": true,
      "**/www/**": true,
      "**/android/**": true,
      "**/raw_map_data/**": true,
      "**/raw_game_data/**": true,
      "**/openspec/changes/**": true,
      "**/.pytest_cache/**": true,
      "**/__pycache__/**": true
    },
    "search.exclude": {
      "**/node_modules/**": true,
      "**/processed_maps/**": true,
      "**/www/**": true,
      "**/android/**": true,
      "**/raw_map_data/**": true,
      "**/raw_game_data/**": true,
      "**/openspec/changes/**": true,
      "**/.pytest_cache/**": true,
      "**/__pycache__/**": true
    }
  }
  ```
- **Active Local / Untracked WIP:** Remaining local/untracked items on disk include experimental proposals/archives in `openspec/changes/`, gitignored experimental outputs in `processed_maps/` (`flow/`, `terrain/`, `gamelayers.json`, `obstructions.json*`), and local reference archives in `raw_game_data/`.
