# F1 - Flow artifact regeneration (muttrah_city_2, road_to_damascus)

Appended: 2026-10-20. Branch `feat/opening-flow-simulator`, HEAD `a9e3fae`.
No prior content existed in this file when this run started.

## Scope

- Regenerated flow artifacts for exactly two maps: `muttrah_city_2`, `road_to_damascus`.
- Writes confined to `processed_maps/<map>/flow/`.
- No changes to `processor/`, `calculator/`, `raw_map_data/`, `raw_game_data/`, or `openspec/` source.
- No `git add`, `git commit`, `git checkout`, `git stash`, or `git reset`.

## Trap avoided

- Did NOT use `--race-times-only`. That path calls `regenerate_map_race_times` ->
  `write_race_times` -> `race_times_document`, which emits `format_version "1.0"` and a
  dict layer `{"mode","size"}` (`processor/build_flow_fields.py` lines 579, 607-624).
- Used full per-map generation only: `python processor/build_flow_fields.py <map>`.

## Commands run (serial, foreground)

1. `python processor/build_flow_fields.py muttrah_city_2`
   Result: `Summary: 1/1 maps processed.` Exit 0. No retry needed.
2. `python processor/build_flow_fields.py road_to_damascus`
   Result: `Summary: 1/1 maps processed.` Exit 0. No retry needed.
   The terminal moved to background after extended silence; waited on PID 18884 with
   `Wait-Process`. No `KeyboardInterrupt`, no staging rename `PermissionError`.

## Baseline (before)

```
fields_of_kassel    layers=9   broken=0
korbach_offensive   layers=10  broken=0
muttrah_city_2      layers=6   broken=6
road_to_damascus    layers=11  broken=11
TOTAL_BROKEN=17
```

All 17 failures were `layer not str (dict)`.

## Verification method

For every layer directory under `processed_maps/<map>/flow/` containing `class_manifest.json`:

1. read `class_manifest.json` -> `generation`
2. read `<generation>/manifest.json` and `<generation>/race_times.json`
3. assert:
   - `race_times["layer"]` is a string equal to the layer directory name
   - `race_times["build_id"]` == `manifest["build_id"]`
   - `race_times["map"]` == map name
   - `race_times["format_version"]` == `"2.0"`

Checker script: `%TEMP%\f1_verify.py` (outside the repository).
The checker was first run against the two known-good maps as controls
(`fields_of_kassel`, `korbach_offensive`) and reported 0 broken, so it is not
trivially passing.

## After

```
fields_of_kassel    layers=9   broken=0
korbach_offensive   layers=10  broken=0
muttrah_city_2      layers=6   broken=0
road_to_damascus    layers=11  broken=0
TOTAL_BROKEN=0
```

## Freshness evidence (regeneration happened, not stale data)

- `muttrah_city_2`: all 6 layers have new build ids and generation mtimes 19:34:25-19:35:03.
  Example: `gpm_coop_128` build_id `v2-muttrah_city_2-gpm_coop_128-0f662afff8b7`
  (previous build id was `...-06b4e7e303f6`).
- `road_to_damascus`: all 11 layers have new build ids and generation mtimes 19:36:26-19:45:48.
  Example: `gpm_cnc_64` build_id `v2-road_to_damascus-gpm_cnc_64-3e8840b16c3b`.
- No leftover `.v2-*` staging directories under either `flow/` tree.

## Sample artifact shape (post-fix)

```
race_times keys: artifact, build_id, control_points, format_version, layer, map,
                 provenance, race_times, scenario, statuses
race_times.layer = "gpm_coop_128" (string)
race_times.map = "muttrah_city_2"
race_times.build_id == manifest.build_id (both present and non-null)
race_times.format_version = "2.0"
```

## Notes for the next worker

- The layer-root `processed_maps/<map>/flow/<layer>/race_times.json` is still the legacy
  v1.0 dict-layer file, including on the known-good maps. It is not part of the v2
  contract; the v2 artifact lives under `<generation>/race_times.json`. Do not "fix" the
  root file as part of F1.
- `git status` shows one pre-existing modification not caused by this run:
  `openspec/changes/add-opening-flow-simulator/artifacts/bridge-flow-audit-001.md`
  (mtime 19:17:47, before this run started).
- Other maps (`adak`, `albasrah_2`, `ascheberg`, `shijiavalley`) were not touched or
  measured in this phase.
- `openspec/changes/**/artifacts/` is gitignored (`.gitignore:66`). This file exists on
  disk but is untracked, so it does not appear in `git status`.

## Status

PASS: both target maps regenerated and verified with 0 broken layers.
