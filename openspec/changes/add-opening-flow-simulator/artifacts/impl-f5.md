# Implementation Report: F5 (Step Penalty and Ascent Asymmetry)

Date: 2026-10-20
Branch: feat/opening-flow-simulator (working tree; no git write commands run)
Scope: Phase 1 and Phase 2 of artifacts/elevation-and-bridge-plan-001.md.
No map was regenerated. No subagents were dispatched.

## Files changed

| File | Change |
|---|---|
| `processor/build_terrain_cost.py` | `compute_cost` adds `step_mult` from `edge_rise_m_max`, combined with `slope_mult` via `np.maximum`. New threshold keys recorded in profile info. |
| `processor/build_flow_fields.py` | `solve_field` gains `elevation`, `ascent_rate_ms`, `descent_factor`. Config helpers and all four land call sites updated. Pipeline version bumped. |
| `processor/terrain_params.json` | Six new keys with non-verifying provenance. |
| `processor/tests/test_terrain_cost.py` | AC-2 and AC-3 tests; inline configs gain the new keys. |
| `processor/tests/test_flow_field.py` | AC-1 golden test, AC-4 asymmetry test, no-ascent back-compat test. |

## Step penalty (Task 1)

`compute_cost` now computes:

```python
step_mult = 1.0 + np.clip(
    (agg["edge_rise_m_max"] - step_penalty_m) / step_penalty_m, 0.0, 1.0
) * (step_max_mult - 1.0)
terrain_mult = np.maximum(slope_mult, step_mult)
```

`terrain_mult` replaces `slope_mult` in the existing cost product. `max()` is
deliberate: edge rise and mean slope are strongly correlated, so multiplying
would double-charge most mountainous cells. The hard-block logic, road
override, and water/static/vegetation multipliers are unchanged. Profile info
now records `step_penalty_m` and `step_max_mult` in the sidecar thresholds.

## Ascent asymmetry (Task 2)

Signature:

```python
def solve_field(costs, sources, speed_ms, cell_size_m,
                elevation=None, ascent_rate_ms=None, descent_factor=1.0):
```

`elevation` is flattened to a Python list once (same pattern as `costs`) so the
heap hot loop does not pay numpy scalar indexing cost. Per edge, after the
blocked and diagonal corner-cutting checks:

```python
horizontal = weight * (cost_a + cost_b)
if elevation is not None:
    dz = elevation[idx + delta] - elevation[idx]
    if ascent_rate_ms:
        horizontal += max(0.0, dz) / ascent_rate_ms
    if dz < 0.0:
        horizontal *= descent_factor
candidate = time_a + horizontal
```

With `elevation=None` the arithmetic is `time_a + weight * (cost_a + cost_b)`,
identical to the old code. The arrival list stays float64. The diagonal
corner-cutting guard is untouched. A shape mismatch raises `ValueError` rather
than silently reading wrong cells.

Call sites updated, each passing the elevation grid it already loads:

| Call site | Elevation source | Ascent source |
|---|---|---|
| legacy infantry | `terrain["infantry"]["diagnostics"]["elevation_mean"]` | `profiles.infantry.ascent_rate_ms` |
| legacy vehicles | `terrain["vehicles"]["diagnostics"]["elevation_mean"]` | `profiles.wheeled_vehicle.ascent_rate_ms` |
| v2 infantry | `terrain["infantry"]["diagnostics"]["elevation_mean"]` | `profiles.infantry.ascent_rate_ms` |
| v2 car/truck/tracked | `terrain["land"]["diagnostics"]["elevation_mean"]` | `profiles.wheeled_vehicle.ascent_rate_ms` |

`solve_water_field` (boats) and `solve_helicopter_field` are unchanged. The
water solver's internal `solve_field` call passes no elevation.

`V2_PIPELINE_VERSION` was bumped from `v2-4` to `v2-5` because solver output
changes. Without the bump, a regenerated map would reuse the old build id and
`publish_v2_generation` would reject the changed bytes as a content conflict.
This is a version marker only; no map was rebuilt.

## Config (Task 3)

| Key | Value | Provenance text |
|---|---|---|
| `profiles.infantry.step_penalty_m` | 1.0 | uncalibrated default; edge rise above this adds a step cost, distinct from the diagnostic step_max_m threshold |
| `profiles.wheeled_vehicle.step_penalty_m` | 0.75 | uncalibrated default; edge rise above this adds a step cost, distinct from the diagnostic step_max_m threshold |
| `multipliers.step_max` | 2.0 | uncalibrated default; step cost ramps to this multiplier, combined with slope via max() so terrain is not double-charged |
| `profiles.infantry.ascent_rate_ms` | 1.5 | uncalibrated default; uphill climb term in build_flow_fields.solve_field, no verified v1.9 value |
| `profiles.wheeled_vehicle.ascent_rate_ms` | 2.0 | uncalibrated default; uphill climb term in build_flow_fields.solve_field, no verified v1.9 value |
| `multipliers.descent_factor` | 1.0 | neutral default; below 1 means downhill is faster |

`step_max_m` (0.5 / 0.4) is not reused as the penalty threshold. It remains the
diagnostic `slow` class threshold only. JSON was parsed successfully after the
edit.

## AC-1 evidence (captured before editing source)

Before any source edit, this snippet was run against the unmodified
`processor/build_flow_fields.py`:

```python
import sys
from pathlib import Path
sys.path.insert(0, str(Path("processor").resolve()))
import numpy as np
import build_flow_fields as bff

costs = np.array([
    [1, 1, 1, 1, 1, 1],
    [1, 2, 1, -1, 1, 1],
    [1, 1, 1, 1, 1, 1],
    [1, 1, -1, -1, 1, 1],
    [1, 1, 1, 1, 2, 1],
    [1, 1, 1, 1, 1, 1],
], dtype=np.float32)
field = bff.solve_field(costs, [(0, 0), (5, 5)], 4.0, 4.0)
print(repr(field.tolist()))
```

Captured output:

```text
[[0.0, 1.0, 2.0, 3.0, 4.0, 5.0],
 [1.0, 2.1213202476501465, 2.4142136573791504, -1.0, 4.41421365737915, 4.0],
 [2.0, 2.4142136573791504, 3.4142136573791504, 4.41421365737915, 3.4142136573791504, 3.0],
 [3.0, 3.4142136573791504, -1.0, -1.0, 2.4142136573791504, 2.0],
 [4.0, 4.41421365737915, 3.4142136573791504, 2.4142136573791504, 2.1213202476501465, 1.0],
 [5.0, 4.0, 3.0, 2.0, 1.0, 0.0]]
```

Float32 byte hash of that output:
`93c6e6bea00ae172e699a226966098a4576025ee43afab480652a1f06a78e930`.

`test_solver_without_elevation_matches_pre_change_golden_output` asserts exact
array equality against this capture and asserts the returned dtype is float32.
It passed after the change.

## Acceptance criteria

| AC | Result | Evidence |
|---|---|---|
| AC-1: `elevation=None` reproduces current output | PASS | Golden capture above; exact array equality test passes. |
| AC-2: ledge with low mean slope costs more | PASS | `test_step_above_threshold_costs_more_than_small_step`: 0.5 m rise = 1.0x, 3.0 m rise = 2.0x. |
| AC-3: high slope plus small step is not double-charged | PASS | `test_high_slope_and_small_step_is_not_double_charged`: expected 2.5x (max), not 3.75x (product). |
| AC-4: uphill costs more than downhill | PASS | `test_uphill_traversal_costs_more_than_downhill`: uphill 6.0 s, downhill 1.0 s, descent_factor 0.5 gives 0.5 s. |

## Verification (actual commands and results)

1. Focused suites

```text
python -m pytest processor/tests/test_terrain_cost.py processor/tests/test_flow_field.py -q -p no:cacheprovider
62 passed in 3.34s
```

PASS.

2. Full safe processor suite

```text
python -m pytest processor/tests/ --ignore=processor/tests/test_update_manifest.py -q -p no:cacheprovider
1 failed, 242 passed in 15.59s
```

FAIL only at
`processor/tests/test_multi_version_stress.py::test_actual_scoped_baseline_maps`
with `AssertionError: missing bridge_mask.bin on shijiavalley`. This is the
known pre-existing failure named in the task brief. It was not fixed here.

3. Frontend suite

```text
node calculator/tests/run-tests.js
```

PASS. Output: Ballistics, Coordinates, Heightmap, Integration, Flow overlay,
and Flow availability DOM tests all passed. Final line: `All tests passed!`

4. Syntax/type diagnostics

`get_errors` reported no errors in the four modified Python files.

## Constraints honored

- Modified only the five allowed files.
- `processed_maps/`, `raw_map_data/`, `raw_game_data/`, `calculator/`, and other
  processor files were not edited.
- No map was regenerated. Existing generated cost grids and flow fields still
  carry pre-F5 values until the later regeneration pass.
- No `git add`, `commit`, `checkout`, `stash`, or `reset` was run.
- No subagents were dispatched.

## Known limits

- All six new constants are uncalibrated defaults, recorded as such.
- Elevation comes from the existing `elevation_mean` diagnostic (block mean at
  simulation-cell resolution). No new artifact field was added.
- The descent discount is neutral (1.0) until calibrated; the asymmetry in this
  change comes from the uphill climb term.
- `V2_PIPELINE_VERSION` moved to `v2-5`, so the next regeneration will produce
  new build ids rather than conflicting with shipped generations.