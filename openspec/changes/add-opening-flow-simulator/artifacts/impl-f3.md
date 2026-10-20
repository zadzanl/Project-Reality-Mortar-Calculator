# F3 - Bridge deck producer (implementation report)

Date: 2026-10-20
Branch: feat/opening-flow-simulator
HEAD: a9e3fae
Scope: F3 only. No flow regeneration.

## Files changed

- processor/extract_obstructions.py
  - Added `BRIDGE_RE = re.compile(r"bridge", re.IGNORECASE)` and
    `OBSTRUCTION_FORMAT_VERSION = "1.1"`.
  - `parse_roads` now tags each road with
    `"bridge": bool(BRIDGE_RE.search(archive_name))`.
    `archive_name` is the normalized client mesh key (lowercase), for example
    `roads/bridge1_compiled.mesh`. The surface template name is not used.
  - Obstruction artifact `format_version` bumped from "1.0" to "1.1".
    The field is additive; readers that ignore it keep working.
- processor/build_terrain_cost.py
  - Added `build_bridge_mask(roads, rows, cols, cell_m)`. It rasterizes only
    roads with `bridge=true`, writes value 2 (candidate), never 1 (confirmed),
    and returns a sidecar `bridges` block.
  - `process_map` builds the mask from tagged roads first. Only when no road is
    tagged does it fall back to reusing a pre-existing `bridge_mask.bin` and
    sidecar `bridges` block. Existing behaviour is preserved.
  - `write_artifacts` gained a `bridges=None` parameter and writes the new
    block. A pre-existing block is still reused when no new block is produced.
  - Profile `bridge_policy` now prefers the newly produced block.
  - Boat and helicopter solvers were not touched. They live in
    `build_flow_fields.py`, which was not run or modified. `water.bin` is
    written from the unchanged water mask.
- processor/tests/test_obstruction_extraction.py
  - Added `test_bridge_flag_comes_from_mesh_path_and_format_is_1_1`.
- processor/tests/test_terrain_cost.py
  - Added `test_tagged_bridge_road_produces_candidate_mask_value_2`.
  - Added `test_process_map_writes_candidate_bridge_mask_and_sidecar`.

## kunar_province regeneration

Commands run:

1. `python processor/extract_obstructions.py kunar_province`
   - Result: 33 roads, 2 bridge-tagged, format_version 1.1, errors=0.
2. `python processor/build_terrain_cost.py kunar_province`
   - Result: `grid=1024x1024 cell=4.0m roads=33(filtered=0) water=7427/792
     statics={'building': 39, 'wall': 1128, 'container': 71, 'fence': 28}
     dense_veg=175493 blocked={'infantry': 64276, 'wheeled_vehicle': 727685}`

Mask decode:

- File: `processed_maps/kunar_province/terrain/bridge_mask.bin`
- Size: 1048576 bytes (1024 x 1024 uint8)
- Cells with value 2 (candidate): 18
- Cells with value 1 (confirmed): 0
- Cells with value 0: 1048558

Sidecar crossings:

- `bridge_1`: status `candidate`, cells 15, permitted true, verdict `unknown`
- `bridge_2`: status `candidate`, cells 7, permitted true, verdict `unknown`
- The union mask is 18 cells because the two decks overlap by 4 cells.
  Per-crossing counts are per-road and are intentionally not de-duplicated.

Class check after load:

- infantry `classes == 7`: 18
- wheeled_vehicle `classes == 7`: 18

## water.bin byte identity

Before: bytes=1048576 sha256=16FF9371E32DF8EFFCBE8ED7F563A4186A1F25574956CF854CAA34303E74EAEB
After:  bytes=1048576 sha256=16FF9371E32DF8EFFCBE8ED7F563A4186A1F25574956CF854CAA34303E74EAEB
Result: identical.

## Test results

1. `python -m pytest processor/tests/test_obstruction_extraction.py processor/tests/test_terrain_cost.py -q`
   - PASS: 33 passed in 2.33s

2. `python -m pytest processor/tests/ --ignore=processor/tests/test_update_manifest.py -q`
   - FAIL: 233 passed, 1 failed in 23.84s
   - Failure: `processor/tests/test_multi_version_stress.py::test_actual_scoped_baseline_maps`
   - Assertion: `missing bridge_mask.bin on shijiavalley`
   - The failing assertion reads `processed_maps/shijiavalley/terrain`, which
     this phase did not modify. The file is absent in this working tree.
     F3 scope forbids regenerating shijiavalley, so it was not restored.
     The failure is outside the changed code paths.

## Not done

- No flow regeneration for kunar_province.
- No other map regenerated.
- No writes under raw_map_data/ or raw_game_data/.
- No git add, commit, checkout, stash, or reset.
- No subagents dispatched.
