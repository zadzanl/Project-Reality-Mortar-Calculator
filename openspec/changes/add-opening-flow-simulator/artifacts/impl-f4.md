# F4 Implementation Report - Honest Bridge Provenance in Flow Sidecars

## Revision

Branch `feat/opening-flow-simulator`, uncommitted working tree.
Changed files (only these two):

- `processor/build_flow_fields.py`
- `processor/tests/test_flow_field.py`

No commit, add, checkout, stash, or reset was run.

## Scope

Goal: the flow sidecar advertises bridge routing if and only if the terrain
artifact actually carries a bridge mask.

Implemented:

1. Added `bridge_provenance(terrain)` helper. Returns the candidate block only
   when `terrain["bridge_mask"]` exists and has at least one cell greater than
   zero. Returns `None` otherwise.
2. In `process_map_v2`, computed `bridge = bridge_provenance(terrain["land"])`
   once after the terrain artifact loads.
3. Added `prov["bridge"] = bridge` for every vehicle class written in the v2
   class loop (car, truck_wheeled, tracked, boat, helicopter).
4. Added an optional `extra` argument to `_write_v2_field` and passed
   `{"bridge": bridge}` for infantry. Infantry is written outside the vehicle
   loop, and the sidebar reads the sidecar for the selected class, so infantry
   needs the same block for the label to appear regardless of selected class.
5. No key is written when the mask is absent or all zeros. No
   `"unverified": false` is written. No confirmed-deck claim is made.

Non-goals honored: no map flow regeneration, no changes to `processed_maps/`,
`raw_map_data/`, `raw_game_data/`, `calculator/`, or other processor files.

## Commands and Results

| Command | Result | Outcome |
| --- | --- | --- |
| `python -m pytest processor/tests/test_flow_field.py -q -p no:cacheprovider` | PASS | `31 passed in 1.88s` |
| `python -m pytest processor/tests/ --ignore=processor/tests/test_update_manifest.py -q -p no:cacheprovider` | FAIL | `1 failed, 237 passed in 14.36s` |
| `node calculator/tests/run-tests.js` | PASS | `All tests passed!` |
| `git diff --check -- processor/build_flow_fields.py processor/tests/test_flow_field.py` | PASS | no whitespace errors |

## Tests Added

`processor/tests/test_flow_field.py`:

- `test_bridge_provenance_reports_candidate_deck_cells` - mask cell value 2
  returns the block with `unverified: True`.
- `test_bridge_provenance_absent_for_all_zero_mask` - all-zero mask returns
  `None`.
- `test_bridge_provenance_absent_without_mask_key` - missing key and `None`
  terrain return `None`.
- `test_v2_sidecars_advertise_bridge_only_when_mask_has_cells` - integration
  check. A fixture map with `bridge_mask.bin` (format 1.1) produces `bridge`
  in both `team1/infantry.json` and `team1/car.json`. A fixture map without a
  mask produces no `bridge` key in `team1/infantry.json`.

## Expected Versus Observed

Expected: sidecars carry the bridge block only when the terrain artifact has a
non-zero bridge mask, for every generated class.

Observed: focused tests pass, including the integration test that inspects the
published generation sidecars. The absence case writes no key.

## Browser URL

Not applicable. This is a processor-only change. Per AGENTS.md, the
processor/generated-data layer requires focused processor checks, not browser
smoke. Browser verification: SKIPPED (no runtime UI behavior changed).

## Skipped or Blocked Checks

- Map flow regeneration: SKIPPED by instruction. The final regeneration pass
  happens later.
- Browser smoke: SKIPPED, processor-only change.
- Android build/sync: SKIPPED, no calculator source changed.

## Unrelated Failures

`processor/tests/test_multi_version_stress.py::test_actual_scoped_baseline_maps`
fails with:

```text
AssertionError: missing bridge_mask.bin on shijiavalley
```

This reads `processed_maps/shijiavalley/terrain/bridge_mask.bin` from disk. My
diff does not touch terrain generation, `processed_maps/`, or that test. The
working tree already had modified `processor/build_terrain_cost.py` and
`processed_maps/shijiavalley/metadata.json` before this phase started. Recorded
as pre-existing and out of scope for F4.

## Accessibility and Keyboard Notes

Not applicable. No UI files changed.
