# Plan: Elevation-Aware Movement and Bridge Decks

Date: 2026-10-20
Status: draft for review. No implementation started.
Origin: user asked whether travel time accounts for large elevation change
(bridges can span ravines, not only water). Audit evidence:
`artifacts/bridge-flow-audit-001.md` (F3, F5).

---

## What the user chose

1. Elevation model: add a step penalty **and** uphill/downhill asymmetry.
2. Bridge scope: water **and** ravine, using decoded deck geometry.

---

## Efficiency check

The request is justified, but one part is smaller than it looks and one part
is larger.

- **Smaller:** the bridge producer does not need new mesh decoding. Bridge
  decks are already decoded as roads by `extract_obstructions.py`; the mesh
  reference is available in `parse_roads` and simply is not stored. Tagging
  it is a few lines, and `rasterize_roads` already exists.
- **Larger:** the step penalty overlaps the existing slope penalty. At 4 m
  cells, `edge_rise_m_max` and `slope_deg_mean` are strongly correlated.
  Measured: on kunar_province 97.8% of cells have rise > 0.5 m. A naive
  multiplicative step penalty would double-charge almost every mountainous
  cell. The plan therefore combines them with `max()`, not `*`.
- **Hard limit:** adak, the map used in the audit, has **zero** compiled
  bridge meshes. Its 36 bridges are static objects. Tier 1 cannot cover it.
  This must be stated up front rather than discovered after regeneration.

---

## Phase 1 - Step penalty (cost grid)

### Design

Add a step multiplier to `compute_cost` in
`processor/build_terrain_cost.py`, derived from `edge_rise_m_max`, and combine
it with the slope multiplier using `max()` so a cell is penalised by whichever
is worse, never both.

```python
step_mult = 1.0 + np.clip(
    (agg["edge_rise_m_max"] - step_penalty_m) / step_penalty_m, 0.0, 1.0
) * (step_max_mult - 1.0)
terrain_mult = np.maximum(slope_mult, step_mult)
cost = terrain_mult * roughness_mult * water_mult_grid * static_mult * vegetation_mult_grid
```

### Why `max()` and not `*`

Measured population of cells with `rise > 2 m` **and** `mean slope < 10 deg`
(the genuine ledge population the slope term smooths away):

| Map | share of cells |
|---|---|
| adak | 0.2% |
| fields_of_kassel | 0.1% |
| muttrah_city_2 | 0.3% |
| kunar_province | 1.4% |

That is the population the step term should target. Multiplying would instead
hit 8.7% (adak) to 86% (kunar) of cells that slope already prices.

### Config additions (`processor/terrain_params.json`)

| Key | Proposed value | Provenance |
|---|---|---|
| `profiles.infantry.step_penalty_m` | 1.0 | uncalibrated default |
| `profiles.wheeled_vehicle.step_penalty_m` | 0.75 | uncalibrated default |
| `multipliers.step_max` | 2.0 | uncalibrated default |

`step_max_m` (0.5 / 0.4) stays as the diagnostic class threshold and is **not**
reused as the penalty threshold; it is far too low (0.5 m at 4 m spacing is
7 deg, which slope already covers).

---

## Phase 2 - Uphill/downhill asymmetry (solver)

### Design

`processor/build_flow_fields.py::solve_field` gains optional elevation and
climb parameters. Defaults preserve today's behaviour exactly.

```python
def solve_field(costs, sources, speed_ms, cell_size_m,
                elevation=None, ascent_rate_ms=None, descent_factor=1.0):
```

Per edge, after the existing blocked and corner-cutting checks:

```python
dz = float(elevation[next_row, next_col]) - float(elevation[row, col])
climb = max(0.0, dz) / ascent_rate_ms if ascent_rate_ms else 0.0
horizontal = weight * (cost_a + cost_b)
if dz < 0.0:
    horizontal *= descent_factor
candidate = time_a + horizontal + climb
```

This mirrors `solve_helicopter_field`, which already computes
`climb = max(0.0, dz) / climb_rate_ms`. Reusing that shape keeps the two
solvers readable together.

### Correctness notes

- Dijkstra remains valid: edge weights stay non-negative, and asymmetry is
  fine on a directed graph. The algorithm never assumes `w(a,b) == w(b,a)`.
- The diagonal corner-cutting guard (`side_a` / `side_b` blocked check) must
  stay exactly as is.
- The float64 arrival list must stay float64. The existing docstring records
  that float32 storage silently cuts off propagation.

### Call sites to update

| Line | Context |
|---|---|
| 441 | `solve_water_field` (boats) - pass no elevation, unchanged |
| 867 | legacy infantry |
| 887 | legacy vehicles |
| 951 | v2 infantry |
| 1019 | v2 land classes |

Each call site must pass the terrain elevation grid it already loads.

### Config additions

| Key | Proposed value | Provenance |
|---|---|---|
| `profiles.infantry.ascent_rate_ms` | 1.5 | uncalibrated default |
| `profiles.wheeled_vehicle.ascent_rate_ms` | 2.0 | uncalibrated default |
| `multipliers.descent_factor` | 1.0 | neutral by default; <1 means downhill is faster |

`descent_factor = 1.0` means "no downhill discount" until calibrated. The
asymmetry comes from the uphill climb term, which is the physically defensible
half.

---

## Phase 3 - Bridge deck producer (Tier 1, compiled meshes)

### 3a. Tag bridge roads at extraction

`processor/extract_obstructions.py::parse_roads` already holds `reference` and
`archive_name` per segment. Add one field to each road dict:

```python
"bridge": bool(BRIDGE_RE.search(archive_name)),
```

with `BRIDGE_RE = re.compile(r"bridge", re.IGNORECASE)` applied to the mesh
path, not the surface template. Road `name` is the surface (`road_dirt`,
`paved1lane`), so it cannot be used - verified on five maps, zero bridge-named
roads.

Bump the obstructions artifact `format_version` from `1.0` to `1.1`. The field
is additive; readers that ignore it keep working.

### 3b. Rasterize the mask

In `processor/build_terrain_cost.py`, before `write_artifacts`:

```python
bridge_roads = [r for r in roads if r.get("bridge")]
bridge_mask = None
if bridge_roads:
    mask, _, _ = rasterize_roads(bridge_roads, rows, cols, cell_m)
    bridge_mask = np.where(mask, 2, 0).astype(np.uint8)   # 2 = candidate
```

Pass it to `write_artifacts(..., bridge_mask=bridge_mask, ...)`.

No other change is needed. The existing override already does the work:

```python
cost[bridge_mask > 0] = 1.0
classes[bridge_mask > 0] = BRIDGE_DECK_CLASS
```

Because that override runs **after** the slope hard-block, a deck crossing a
ravine escapes the block. That is exactly the ravine case the user raised.

### 3c. Coverage, stated honestly

| Bucket | Maps | Bridge mask after Tier 1 |
|---|---|---|
| Compiled bridge meshes | 14 | yes |
| Bridge-named statics only | 52 (incl. adak) | no |
| Neither | 19 | no |

The 14: black_gold, carentan, donbas, fields_of_kassel, korbach_offensive,
krivaja_valley, kunar_province, musa_qala, operation_falcon, outpost,
ras_el_masri_2, shijiavalley, tad_sae, vadso_city.

---

## Phase 4 - Static bridges (Tier 2, deferred)

52 maps including adak have bridge-named statics and no compiled bridge mesh.
Covering them needs a decoder for collision meshes inside
`raw_game_data/objects_statics_server.zip` (present, 118 MB).

AGENTS.md forbids promoting static geometry without an independently verified
format fixture. This is a separate change with its own risk. **Recommendation:
defer, and record the ceiling.** Do not let the UI claim bridge routing on
maps with no mask.

---

## Target files

| Path | Change |
|---|---|
| `processor/terrain_params.json` | new step and ascent keys with provenance |
| `processor/build_terrain_cost.py` | `step_mult` in `compute_cost`; bridge mask rasterization |
| `processor/build_flow_fields.py` | `solve_field` signature; 5 call sites |
| `processor/extract_obstructions.py` | `bridge` flag in `parse_roads`; format 1.1 |
| `processor/tests/test_terrain_cost.py` | step penalty and `max()` combination |
| `processor/tests/test_flow_field.py` | asymmetry, `elevation=None` back-compat |
| `processor/tests/test_obstruction_extraction.py` | bridge flag, format bump |
| `AGENTS.md` | document step/ascent model and bridge coverage limit |

---

## Edge cases

| Case | Required behaviour |
|---|---|
| `elevation=None` | identical output to today; existing tests must pass unchanged |
| `ascent_rate_ms=None` | no climb term |
| `dz == 0` | no climb term, no descent factor |
| Diagonal move | corner-cutting guard unchanged |
| Blocked neighbour | unchanged |
| Bridge mesh decode fails | log, skip, no mask entry; never guess |
| No bridge roads on a map | no `bridge_mask.bin` written; current behaviour |
| Deck over blocked ravine | mask overrides block (intended) |
| Deck over water | mask overrides water cost (intended) |
| Boat solver | must not receive elevation; boats stay water-only |
| Helicopter solver | unchanged; already has its own climb term |

---

## Verification

1. Focused tests first:
   `python -m pytest processor/tests/test_terrain_cost.py processor/tests/test_flow_field.py processor/tests/test_obstruction_extraction.py -q`
2. Safe suite:
   `python -m pytest processor/tests/ --ignore=processor/tests/test_update_manifest.py -q`
3. Frontend:
   `node calculator/tests/run-tests.js`
4. Bridge mask presence on a Tier-1 map:
   decode `processed_maps/kunar_province/terrain/bridge_mask.bin`, expect
   nonzero candidate cells where the two `bridge*_compiled.mesh` decks sit.
5. Ravine crossing check: on kunar_province, confirm deck cells are passable
   while adjacent ravine wall cells remain blocked.
6. Baseline: `python processor/baseline.py compare --baseline <path>`.
   **Expect exceedances.** Phases 1 and 2 deliberately change arrival times,
   so the pre-change baseline is a behaviour reference, not a pass/fail gate.
   Recapture a new baseline after review and record why.
7. Browser smoke on `http://localhost:8080/` with a Tier-1 map: flow loads,
   race times are non-null, slider changes the painted frontier.

---

## Acceptance criteria

- AC-1: With `elevation=None`, `solve_field` output is byte-identical to the
  current implementation on a fixed fixture.
- AC-2: A cell with `edge_rise_m_max` above `step_penalty_m` and low mean
  slope costs more than the same cell with a small step.
- AC-3: A cell with high slope and a small step is not penalised twice
  (`max()`, not `*`).
- AC-4: Uphill traversal costs more than downhill over the same edge.
- AC-5: `kunar_province` produces a `bridge_mask.bin` with nonzero candidate
  cells, and those cells are passable while adjacent ravine walls stay blocked.
- AC-6: Maps with no compiled bridge mesh still write no `bridge_mask.bin`.
- AC-7: Boats and helicopters produce unchanged fields.

---

## Non-goals

- No change to frozen ballistics constants (gravity 14.86, speed 148.64,
  range 1500) or the `pixel_value / 65535.0` height formula.
- No static collision mesh decoder (Phase 4 deferred).
- No change to heightmap precision or resolution.
- No new dependencies.
- No fix for F1 (stale `race_times.json`) or F2 (shijiavalley `map_size`) in
  this plan; those are separate, smaller fixes and should land first.

---

## Risks

| Risk | Mitigation |
|---|---|
| Step penalty double-counts slope | `max()` combination; measured ledge population is 0.1-1.4% |
| Asymmetry shifts every arrival time | Treat baseline as a behaviour reference; recapture after review |
| Uncalibrated constants look authoritative | Every new key carries a provenance string; none claim v1.9 verification |
| Bridge mask changes routing on 14 maps | Verify deck cells escape the block and walls do not |
| Adak cannot be covered | Stated explicitly; Tier 2 is a separate change |
| Regeneration cost across 85 maps | Run per-map; verify on kunar_province and shijiavalley first |

---

## Recommended order

1. Land F1 (regenerate 5 stale maps) and F2 (shijiavalley `map_size`) first.
   They are small and independent, and they make the browser testable.
2. Phase 1 + Phase 2 together, since both change arrival times and should be
   verified against one recaptured baseline.
3. Phase 3 on kunar_province and shijiavalley only, verify, then roll out.
4. Record Phase 4 as a known ceiling in AGENTS.md.
