# Bridge / Flow Audit 001 - Core 8 Maps

Date: 2026-10-20
Scope: read-only audit of shipped flow artifacts plus browser smoke test.
Maps: adak, albasrah_2, ascheberg, fields_of_kassel, korbach_offensive,
muttrah_city_2, road_to_damascus, shijiavalley.
Layer audited: gpm_cq_64.

No files under `processed_maps/` or `raw_map_data/` were modified. No
regeneration was run. This document records evidence only.

---

## Summary

The flow overlay is NOT correctly wired for the core 8 maps.

| Result | Count | Maps |
|---|---|---|
| Flow overlay loads | 4 | adak, albasrah_2, ascheberg, shijiavalley |
| Flow overlay throws on load | 4 | fields_of_kassel, korbach_offensive, muttrah_city_2, road_to_damascus |
| Bridge mask present | 2 | albasrah_2 (0 cells), shijiavalley (92 candidate cells) |
| Bridge mask absent | 6 | adak, ascheberg, fields_of_kassel, korbach_offensive, muttrah_city_2, road_to_damascus |
| Bridges correctly flow-calculated | 0 | none |
| Elevation step priced in cost | No | all maps (F5) |
| Uphill/downhill asymmetry | No | all maps (F5) |

Direct answer to "are the bridges properly flow-calculated": **no**. The
artifact that would carry bridge geometry is produced by nothing in the
current pipeline, and the one map that has bridge cells has them on a road
with no water underneath and unreachable by every land class.

---

## Resolution status

### F1 - RESOLVED 2026-10-20

Regenerated flow for the 4 stale maps with full per-map generation
(`--race-times-only` was deliberately avoided; it writes the old dict-layer
form and would reproduce the bug).

| Map | Broken before | Broken after |
|---|---|---|
| fields_of_kassel | 7 | 0 |
| korbach_offensive | 10 | 0 |
| muttrah_city_2 | 6 | 0 |
| road_to_damascus | 11 | 0 |

All 8 core maps now report 0 broken layers (0 of 74). No source files changed;
this was data regeneration only.

Browser acceptance: Fields Of Kassel now loads the Opening Flow panel with
populated race times (for example `germain: T1 2:15, T2 20:08`,
`usmain: T1 20:42, T2 1:28`). The previous `Flow race manifest identity
mismatch` error is gone.

### F2 - IN PROGRESS 2026-10-20 (shijiavalley RESOLVED; 17 maps pending)

Root cause expanded from 1 map to 18 (see the F2 UPDATE section). Shijiavalley
is fully repaired and verified:

| Check | Before | After |
|---|---|---|
| `metadata.map_size` | 2048 | 4096 |
| `metadata.height_scale` | 300 | 163.8375 |
| terrain grid | 512x512 | 1024x1024 |
| infantry blocked cells | 84252 | 2284 |
| flow unreachable (land classes) | 100% | 0.2% |
| race samples (gpm_cq_64) | 75 | 330/396 |

`processor/repair_map_metadata.py` was restored from `ed67b7d^` with optional
map-name scoping, so the fix is reproducible rather than a hand edit. The
metadata now carries `heightmap_size_source: "heightdata.con setHeightmapSize
/ setScale"` provenance. Flow regeneration completed: all 15 layers rebuilt;
new build `v2-shijiavalley-gpm_cq_64-7a8e3f995917` verified on disk with
`layer` in the string form. The F2 worker never wrote `impl-f2.md`; the
numbers above are from orchestrator verification, not a worker report.

The 17 other affected maps are NOT repaired. User decision 2026-10-20:
**don't fix now**. Their shipped flow data remains built on wrong
`height_scale` (300 fallback) and, for 11 of them, wrong `map_size` - the
same bug class that made shijiavalley 100% unreachable. This is a deliberate,
documented ceiling; the repair path is proven (shijiavalley) and can be run
later with `processor/repair_map_metadata.py` plus terrain and flow
regeneration per map.

### F3 - RESOLVED 2026-10-20

Bridge mask producer added. `extract_obstructions.py::parse_roads` now tags
each decoded road segment with `"bridge": bool(BRIDGE_RE.search(archive_name))`
(the mesh reference was already decoded; only the tag was discarded) and
obstructions format_version moved to 1.1. `build_terrain_cost.py` gained
`build_bridge_mask`, which rasterizes bridge-tagged roads to candidate value
2 in `bridge_mask.bin` and writes a `bridges` block in the terrain sidecar.
The existing-mask fallback is preserved.

Proof map: kunar_province regenerated with 18 candidate cells across 2
crossings; `water.bin` sha256 unchanged (bridges do not touch boat masks).
33 focused tests pass. Candidates remain `unverified` per policy: decoded
geometry does not prove in-game collision height or bank connectivity.

Only kunar_province was regenerated as proof. The other 13 bridge-mesh maps
still ship all-zero or absent masks until a regeneration pass runs.

### F4 - RESOLVED 2026-10-20

Flow sidecars no longer advertise "candidate deck route" on maps with no
bridges. `build_flow_fields.py` gained `bridge_provenance(terrain)` (line
~572), which emits the bridge block only when the mask has nonzero cells, and
`_write_v2_field` gained an optional `extra` param to carry it. 31 focused
tests pass; node harness passes.

### F5 - RESOLVED (code) 2026-10-20; shipped artifacts NOT yet regenerated

Both gaps fixed in code, per the approved plan:

1. **Step penalty.** `compute_cost` now computes `step_mult` from
   `edge_rise_m_max` (ramp 1x to `multipliers.step_max` = 2.0 above
   `step_penalty_m`: 1.0 m infantry, 0.75 m vehicle) and combines it with
   `slope_mult` via `np.maximum`, not multiplication. `max()` is deliberate:
   the genuine ledge population (rise>2m with slope<10 deg) is only 0.1-1.4%
   of cells, while multiplying would double-charge up to 86% of kunar_province.
2. **Uphill/downhill asymmetry.** `solve_field` gained optional `elevation`,
   `ascent_rate_ms`, `descent_factor=1.0`. Ascending edges add
   `max(0, dz) / ascent_rate_ms` (1.5 m/s infantry, 2.0 m/s vehicle);
   descending edges multiply by `descent_factor` (kept neutral at 1.0 until
   calibrated). All four land call sites pass the elevation grid they already
   load; boats and helicopters are unchanged.

All six new constants are uncalibrated defaults with provenance strings in
`terrain_params.json`. `V2_PIPELINE_VERSION` bumped `v2-4` to `v2-5` because
solver output changes.

Verification: AC-1 golden test asserts exact array equality against output
captured from the unmodified solver (float32 hash 93c6e6be...), so default
behaviour is byte-identical. AC-2/AC-3/AC-4 tests cover the step ramp, the
no-double-charge max(), and uphill>downhill. 62 focused tests pass; full safe
processor suite 242 passed with only the known pre-existing
`test_actual_scoped_baseline_maps` failure (shijiavalley missing
bridge_mask.bin); node harness all passed. Report: `artifacts/impl-f5.md`.

**Ceiling:** no map has been regenerated with the new model, so all shipped
flow artifacts still carry pre-F5 arrival times. A regeneration pass plus
baseline recapture is required before the new model is visible in the UI.

---

## F1 - BLOCKER: flow overlay fails to load on 4 of 8 maps

**Symptom.** Selecting a flow layer on fields_of_kassel, korbach_offensive,
muttrah_city_2 or road_to_damascus raises
`Flow race manifest identity mismatch`. Shijiavalley loads without error but
renders empty; that is F2, not F1.

**Code path.** `calculator/static/js/flow/flow_core.js`, in
`loadV2LayerFields`, validates the race document:

```js
if (raceTimes.format_version !== '2.0' || raceTimes.map !== mapName
  || raceTimes.layer !== layerId || raceTimes.build_id !== buildId) {
  throw new Error('Flow race manifest identity mismatch');
}
```

`layerId` is the string `"gpm_cq_64"`. The shipped `race_times.json` on the
four failing maps stores `layer` as an object:

```json
"layer": {"mode": "gpm_cq", "size": 64}
```

The strict comparison therefore always fails.

**Scope measured.** 34 of 74 audited layers fail:

| Map | Layers | Broken |
|---|---|---|
| adak | 8 | 0 |
| albasrah_2 | 8 | 0 |
| ascheberg | 7 | 0 |
| fields_of_kassel | 9 | 7 |
| korbach_offensive | 10 | 10 |
| muttrah_city_2 | 6 | 6 |
| road_to_damascus | 11 | 11 |
| shijiavalley | 15 | 0 |

**Root cause: stale generated data, not a loader bug.**
`processor/build_flow_fields.py::class_keyed_race_document` currently emits
`"layer": "%s_%s" % (layer["mode"], layer["size"])`, i.e. the string form.
Commit `4b6b984` ("feat(processor): update terrain and flow pipeline")
introduced that string form. Artifact mtimes confirm the split:

| Map | race_times.json mtime | layer type |
|---|---|---|
| fields_of_kassel | 2026-10-02 13:25 | dict (stale) |
| korbach_offensive | 2026-10-02 13:56 | dict (stale) |
| muttrah_city_2 | 2026-10-02 14:04 | dict (stale) |
| road_to_damascus | 2026-10-02 14:43 | dict (stale) |
| adak | 2026-10-02 15:48 | str (current) |
| ascheberg | 2026-10-02 16:01 | str (current) |
| shijiavalley | 2026-10-03 17:14 | str (current) |

**Fix.** Regenerate flow for the five stale maps. The loader is correct and
should not be loosened to accept both shapes - accepting a dict would hide
future writer regressions.

---

## F2 - BLOCKER: shijiavalley map_size is wrong, flow is 100% unreachable

**Symptom.** Every land class is effectively unreachable on shijiavalley.

| Team | Class | Unreachable |
|---|---|---|
| 1 | infantry | 262139 / 262144 (100.0%) |
| 1 | car | 262141 / 262144 (100.0%) |
| 1 | truck_wheeled | 262141 / 262144 (100.0%) |
| 1 | tracked | 262141 / 262144 (100.0%) |
| 1 | helicopter | 0 / 262144 (0.0%) |
| 2 | infantry | 262002 / 262144 (99.9%) |
| 2 | car | 262133 / 262144 (100.0%) |
| 2 | truck_wheeled | 262114 / 262144 (100.0%) |
| 2 | tracked | 262114 / 262144 (100.0%) |
| 2 | helicopter | 0 / 262144 (0.0%) |

Helicopter is unaffected because `solve_helicopter_field` ignores the cost
grid, which isolates the fault to the land cost grid rather than the solver.

**Root cause: `metadata.json` map_size disagrees with the game file.**

| Map | raw `setHeightmapSize` | metadata `map_size` | agrees |
|---|---|---|---|
| adak | 4096 | 4096 | yes |
| muttrah_city_2 | 2048 | 2048 | yes |
| shijiavalley | 4096 | 2048 | **no** |

Consequences:

- Terrain grid is 512x512 at 4 m = 2048 m, but the map is 4096 m.
- Extracted gamelayer coordinates span x -2176..4432 and y -895..3193, which
  only fits a 4096 m map.
- 923 of 1054 extracted positions are negative in the 2048 m frame.
- Source spawners clamp to the grid edge. Team 1 infantry has exactly 5
  reachable cells at (r=1,c=0)..(r=4,c=0) - the top-left corner. Team 2 has
  142 cells at (r=316,c=509) - the right edge.

**Fix.** Correct `processed_maps/shijiavalley/metadata.json` `map_size` to
4096, then regenerate terrain and flow for that map.

### F2 UPDATE (2026-10-20): the bug is 18 maps, not 1

Re-measured with the authoritative parser `processor/bf2_mapinfo.py`
(`read_mapinfo`), not an ad-hoc regex. 84 maps checked, **18 mismatched**:

| Map | raw size | meta size | raw height_scale | meta height_scale |
|---|---|---|---|---|
| sahel | 2048 | 2048 | 49.999 | 300 |
| sbeneh_outskirts | 2048 | 2048 | 163.838 | 300 |
| shahadah | 2048 | 2048 | 163.838 | 300 |
| shijiavalley | 4096 | **2048** | 163.838 | 300 |
| shipment | 512 | **4096** | 163.838 | 300 |
| silent_eagle | 4096 | **2048** | 163.838 | 300 |
| stalingrad | 2048 | 2048 | 163.838 | 300 |
| stalingrad_summer | 2048 | 2048 | 163.838 | 300 |
| tad_sae | 1024 | **4096** | 163.838 | 300 |
| test_airfield | 4096 | **2048** | 376.994 | 300 |
| test_bootcamp | 1024 | **4096** | 163.838 | 300 |
| ulyanovsk | 2048 | 2048 | 163.838 | 300 |
| vadso_city | 4096 | **2048** | 163.838 | 300 |
| vung_ro | 4096 | **2048** | 249.996 | 300 |
| wanda_shan | 4096 | **2048** | 99.999 | 300 |
| xiangshan | 4096 | **2048** | 119.998 | 300 |
| yamalia | 4096 | **2048** | 163.838 | 300 |
| zakho | 2048 | 2048 | 163.838 | 300 |

All 18 carry `height_scale: 300`, a round fallback value. 11 also carry a
wrong `map_size`.

**Root cause.** `processor/process_maps.ipynb` parses `terrain.con` for
`HeightmapCluster.setHeightScale` and `init.con` for `heightmapCluster.create`,
then falls back to `height_scale = 300` and `map_size = 2048/4096`.

Verified: **no map** has `setHeightScale` in terrain.con, so the fallback fired
for every map. A later repair script, `processor/repair_map_metadata.py`,
re-derived the values from `heightdata.con` and fixed 66 maps. That script was
deleted in `ed67b7d chore(processor): delete legacy maintainer scripts`,
leaving the other 18 unrepaired.

The authoritative parser still exists: `processor/bf2_mapinfo.py`
(`read_mapinfo`), which reads `heightmapcluster.setHeightmapsize` and
`heightmap.setScale` from the `rem --- primary ---` section of
`heightdata.con`.

**Impact.** `height_scale` scales every elevation, so a wrong value scales
slope by the same factor. Shijiavalley's 300 vs 163.838 inflates terrain
steepness by 1.83x, which is why it has 84252 blocked cells (32%). All 18 maps
have shipped flow data (1 to 17 layers each).

**Correct fix.** Restore the repair logic as a maintained script, correct all
18 metadata files, then regenerate terrain and flow for those maps. Correcting
metadata without regenerating terrain would leave metadata and artifacts
disagreeing, so the two must land together.

---

## F3 - BLOCKER: nothing in the pipeline produces a bridge mask

This is the direct answer to the bridge question.

**Evidence.**

- `processor/extract_obstructions.py` contains zero references to "bridge"
  (case-insensitive) in both the working tree and HEAD.
- `git grep -l -i bridge HEAD -- processor` returns only `processor/baseline.py`
  and `processor/terrain_params.json`.
- `git log --all -S 'bridge_candidate'` returns no commits.
- `processor/build_terrain_cost.py` only *reuses* a pre-existing mask:

```python
bridge_mask_path = terrain_dir / "bridge_mask.bin"
bridge_mask = None
existing_bridges = None
if bridge_mask_path.is_file() and sidecar_path.is_file():
    ...
    bridge_mask = np.fromfile(bridge_mask_path, dtype=np.uint8)
```

There is no branch that originates bridge geometry. `write_terrain_artifact`
writes `bridge_mask.bin` only when a mask was handed to it.

**Observed artifact state.**

| Map | format | bridge_mask.bin | nonzero cells |
|---|---|---|---|
| adak | 1.2 | absent | - |
| albasrah_2 | 1.2 | present | 0 |
| ascheberg | 1.2 | absent | - |
| fields_of_kassel | 1.2 | absent | - |
| korbach_offensive | 1.2 | absent | - |
| muttrah_city_2 | 1.2 | absent | - |
| road_to_damascus | 1.2 | absent | - |
| shijiavalley | 1.2 | present | 92 (all candidate, 0 confirmed) |

**The 92 shijiavalley cells are not bridges.** Clustering the mask gives two
components, both a narrow strip on a road:

- component 0: 24 cells, center (1328, 12), 15 of 24 on road
- component 1: 68 cells, center (1332, 374), 47 of 68 on road
- water underneath: 0 confirmed, 0 candidate, 92 none
- world extent: x 1320..1336, y 0..404

A bridge deck with no water beneath it and a road mask on top is a road
artifact, not a crossing.

**Annotated bridge sites are not represented.** Cross-referencing the 19
accepted hand annotations in `handoff/bridges_consolidated.json` against the
terrain grid:

| Map | Accepted annotations | Mask at annotated cell |
|---|---|---|
| adak | 3 | no mask file |
| albasrah_2 | 9 | 0 |
| ascheberg | 0 | - |
| fields_of_kassel | 3 | no mask file |
| korbach_offensive | 0 | - |
| muttrah_city_2 | 0 | - |
| road_to_damascus | 0 | - |
| shijiavalley | 4 | 0 |

Every annotated bridge cell reads mask value 0 or has no mask at all.

---

## F4 - Flow sidecars advertise bridge routing that does not exist

`processed_maps/shijiavalley/flow/gpm_cq_64/.../team1/car.json` carries:

```json
"bridge": {
  "candidate_policy": "candidate_permitted",
  "status": "candidates",
  "source": "terrain artifact bridge_mask",
  "unverified": true
}
```

The terrain sidecar likewise reports
`"coverage": "candidates"` with four crossings, each carrying
`"reason": "no_transverse_confirmed_water_band"`.

This is honest about being unverified, but it is misleading in a different
way: it implies a bridge-aware cost grid exists. Given F3, the mask it refers
to is a road strip. The UI would show a bridge-routing note on a map whose
bridges were never extracted.

---

## Browser evidence

Server: `http://localhost:8080/` (already running, port printed by the
launcher). Browser: integrated VS Code browser.

### Shijiavalley, gpm_cq_64, Car, t=10s - loads but is empty

The layer loads without error, which matches the artifact audit (its
`race_times.json` uses the string layer form). The panel shows:

- `Sources: 3. Candidate deck route; unverified. v2 catalog estimate; uncalibrated`
- Every flag race time reads `T1 -, T2 -` (null), except
  `pla_operations_base: T1 0:00, T2 -` and `uranium_mine: T1 0:00, T2 -`.

This is the visible face of F2. The map renders a flow layer that reaches
almost nothing, and the two non-null entries are 0:00 because the source
spawners clamp onto the grid corner.

It is also the visible face of F4: the sidebar advertises a candidate deck
route on a map whose bridge mask is a road strip.

### Fields Of Kassel, gpm_cq_64 - fails to load

Selecting the map and switching to Opening Flow produces:

- Panel status: `Flow data failed to load for this layer.`
- Console: `Flow layer load failed: Error: Flow race manifest identity
  mismatch at loadV2LayerFields (http://localhost:8080/static/js/flow/flow_core.js:304:13)`
  called from `reload (flow_overlay.js:348:18)`.

This is F1 reproduced end to end. The failure is caught and surfaced as a
status message rather than an unhandled crash, which is the correct
degradation behaviour; the defect is that the shipped data never satisfies
the loader contract.

---

## Bridge zoom test - Adak

Adak is the best case available: it loads correctly, has real race times, and
carries three accepted bridge annotations plus a control point literally named
`cpname_adak_aas64_bridge` at (1000.265, 2658.072). That CP sits within 40 m
of accepted annotation 1 at (1040, 2688), so the annotation and the game data
agree on where the bridge is.

### The bridge cell is classified as water, not deck

Sampling the terrain grid at the bridge:

```
bridge cell (r=672, c=260): water=1 (confirmed)  road=0  infantry_t1=990s
```

There is no `bridge_mask.bin` on Adak at all (F3), so the deck cannot be
represented. The cell is confirmed water and not road.

### Flow crosses water freely, so the bridge is not a chokepoint

Water coverage reachable by each class on Adak:

| Class | Water cells | Reachable | Share |
|---|---|---|---|
| infantry | 470953 | 469727 | 99.7% |
| car | 470953 | 462091 | 98.1% |

Water is a cost multiplier, never a wall (design D7), so this is expected by
design. The consequence is that a bridge can only matter if crossing it is
materially faster than crossing the water beside it. It is not:

Transect east from the bridge, 40 m steps, team 1 infantry:

```
x=1040 water=1 t=990s     x=1240 water=1 t=1320s
x=1080 water=0 t=1140s    x=1280 water=1 t=1410s
x=1120 water=0 t=1125s    x=1320 water=1 t=1455s
x=1160 water=0 t=1155s    x=1360 water=1 t=1485s
x=1200 water=0 t=1170s    x=1400 water=1 t=1530s
```

Transect south from the bridge, 40 m steps, team 1 infantry:

```
y=2688 water=1 t=990s     y=2888 water=2 t=690s
y=2728 water=1 t=930s     y=2928 water=2 t=675s
y=2768 water=1 t=825s     y=2968 water=2 t=660s
y=2808 water=0 t=720s     y=3008 water=0 t=645s
y=2848 water=0 t=705s     y=3048 water=1 t=660s
```

Two things stand out:

1. Arrival time falls from 990 s at the bridge to 645 s 320 m south. The far
   bank is reached faster by a different route, so the bridge is not on the
   critical path.
2. Confirmed water cells are traversed at ordinary cost. The water beside the
   bridge is not meaningfully slower than the bridge itself.

### Browser confirmation

At t=200 s (past the bridge race times of T1 2:56 and T2 2:06) the flow
canvas is 66.6% painted and the bridge sites sample as opaque:

| Point | Canvas cell | Alpha |
|---|---|---|
| annotated bridge 1 (1040, 2688) | (260, 672) | 255 |
| annotated bridge 2 (1624, 2608) | (406, 652) | 255 |
| annotated bridge 3 (1792, 2368) | (448, 592) | 51 |

So the overlay does paint the bridge area. That is the trap: it looks correct
in the browser. The paint comes from ordinary terrain traversal, not from a
bridge deck, and the same paint would appear if the bridge did not exist.

**Verdict for Adak: bridges are not flow-calculated. The overlay is
indistinguishable from a map with no bridges, because the flow crosses the
water regardless.**

### Unit-label correction

The terrain sidecar records `water` as `{0: none, 1: confirmed, 2: candidate}`.
An earlier version of this document labelled `2` as confirmed and `1` as
candidate. The counts in F3 were printed with that swap. Both values were zero
at the Shijiavalley bridge cells, so the conclusion (no water under those
cells) is unaffected; the labels are corrected here.

---

## F5 - Elevation change is only partially modelled

Raised by the user: a bridge need not cross water. It can span a ravine or any
large elevation change, and that change should slow movement. This section
records what the model actually does.

### The solver has no elevation term

`processor/build_flow_fields.py::solve_field` documents and implements:

```
Edge traversal time = distance * mean(cost_a, cost_b) / speed
```

There is no elevation input. All terrain influence is baked into the static
per-cell cost grid at build time by `build_terrain_cost.py`.

### What the cost grid does with elevation

`compute_cost` builds the multiplier as:

```python
slope_mult = 1.0 + np.clip(agg["slope_deg_mean"] / full_penalty_deg, 0.0, 1.0) * (slope_max_mult - 1.0)
cost = slope_mult * roughness_mult * water_mult_grid * static_mult * vegetation_mult_grid
blocked = (agg["slope_deg_max"] > max_slope_deg) | (agg["edge_grade_max"] > edge_limit)
```

So elevation enters in exactly two ways:

1. **Slope magnitude** ramps cost from 1x to 4x (`multipliers.slope_max`) as
   mean slope goes 0 to `slope_full_penalty_deg` (30 deg infantry, 15 deg
   vehicles).
2. **Extreme slope or edge grade** hard-blocks the cell above `max_slope_deg`
   (50 deg infantry, 30 deg vehicles).

### Three gaps

**Gap 1: the elevation step is recorded but never priced.**
`edge_rise_m_max` is computed and stored, but `compute_cost` never reads it.
It appears only in `classify`, where it labels a cell `slow` (class 3) for
diagnostics. It does not change cost and does not block.

Measured with slope held under 2 deg and water, road, statics and vegetation
excluded, so only the step varies:

| Map | rise < 0.2 m | rise > 2 m |
|---|---|---|
| adak | n=79307, mean cost 1.0238 | n=155, mean cost 1.0677 |
| muttrah_city_2 | n=30717, mean cost 1.0024 | n=42, mean cost 1.0283 |
| fields_of_kassel | n=335633, mean cost 1.0886 | n=47, mean cost 1.0931 |

A 2 m step costs the same as flat ground. The residual difference is slope
variation inside the <2 deg band, not the step.

**Gap 2: slope is unsigned, so uphill and downhill cost the same.**
`processor/terrain_features.py::slope_features` computes
`magnitude = np.hypot(d_row, d_col)`, an unsigned gradient magnitude. There is
no ascent/descent distinction anywhere in the pipeline. Climbing a 25 deg hill
and descending it are priced identically.

**Gap 3: there is no bridge deck to cross a ravine.**
This is F3 again, but the consequence differs by terrain type. See below.

### Why this matters more for ravines than for water

| Crossing | Model behaviour | Does a bridge help |
|---|---|---|
| Water | `multipliers.water = 8.0`, heavy cost, never a wall (design D7). 99.7% of Adak water is reachable by infantry. | Barely. Flow crosses at 8x cost anyway. |
| Ravine | Steep slope is the only hard block. kunar_province has 64276 blocked cells in 7338 components; 90 components are >=100 cells, largest 2798 cells. | Yes, decisively. The deck would be the only way across. |

So the user's point is stronger than the water case: **a bridge over a ravine
is the case where the feature would actually change an answer**, and it is
exactly the case the pipeline cannot produce.

A bridge deck, if one existed, would be written as cost 1.0 and class 7
(`BRIDGE_DECK_CLASS`) while the ravine walls stay blocked. That is the correct
behaviour. The mechanism is sound; only the producer is missing.

### Consequence for the honest ceiling

- Travel time on descending routes is systematically overestimated, because
  descent gets no discount.
- Travel time on broken ground is underestimated, because a sharp ledge costs
  the same as a smooth ramp.
- Neither error is currently measured or bounded.

---

## Method

Read-only probes, Python stdlib plus NumPy:

1. Compared `class_manifest.json` pointer, `manifest.json` and
   `race_times.json` identity fields per layer.
2. Decoded `terrain/*.bin` grids using the sidecar `quantization` block.
3. Decoded flow `teamN/<class>.bin` as uint8 with `quantization.unreachable`
   as the sentinel.
4. Mapped annotated bridge centers to grid cells via
   `row = y // cell_size_m`, `col = x // cell_size_m`.
5. Cross-checked `metadata.json` map_size against raw
   `heightdata.con setHeightmapSize`.

---

## Not verified

- Browser rendering was exercised for Shijiavalley, Fields Of Kassel and Adak
  only. Korbach Offensive, Muttrah City 2 and Road To Damascus were confirmed
  broken from their artifacts (same dict-layer defect, same mtimes) but were
  not opened in the browser.
- Albasrah 2 and Ascheberg were not opened in the browser. Albasrah 2 uses the
  legacy (non-v2) flow path, which this audit did not exercise.
- No regeneration was attempted, so the proposed fixes are unproven.
- Bridge truth in-game (collision height, bank connectivity) remains outside
  the evidence ceiling, as already recorded in the bridge worklog.
- The bridge zoom test covers Adak only. It is the strongest available case
  because it has both a named bridge control point and accepted annotations;
  the other maps either lack annotations or fail to load.

---

## Recommended order of work

1. Fix `shijiavalley` metadata map_size (F2) - one field, blocks all flow on
   that map.
2. Regenerate flow for the five stale maps (F1) - no code change.
3. Decide the bridge producer question (F3). The bridge consumer, mask
   format, sidecar schema and UI note all exist; only the producer is missing.
   Either restore it or remove the bridge claims from the sidecars so the UI
   stops advertising a capability that is not there.
4. Re-run this audit after regeneration.
