# What the game files say

Read from a local **Project Reality: BF2 1.9.0.1** install (`mods/pr`). This
file is the reference for `data/weapons.toml`, `data/maps.toml` and the physics
in `crates/pr-core`. Where it disagrees with `docs/PR_WEAPONS_VERIFIED.md` or
`docs/PRD.md`, this file is the newer reading.

Regenerate the data after a game update (maintainers only):

```powershell
python -P tools/extract-game-data/extract.py --game "C:/Program Files (x86)/Project Reality/Project Reality BF2" --check-heightmaps
```

```powershell
cargo run --release -p pack-maps -- --game "C:/Program Files (x86)/Project Reality/Project Reality BF2"
```

## Physics

### Gravity: 14.73 m/s², times the projectile's `gravityModifier`

The game ships a precomputed M252 table (`common_server.zip`,
`tr_scripts/m252/*.con`): ranges 80 to 1920 m, height differences -490 to
+490 m in 10 m steps. Against a vacuum trajectory with the mortar's muzzle
velocity (148.643923 m/s):

| Gravity | Fit over all 13,948 entries |
|---|---|
| 14.73 | every entry 0.39 to 1.39 mil above the model (sd 0.287 mil) |
| 14.86 | errors up to 70 mil; 131 entries cannot be reached at all |

The muzzle velocity points the same way: 148.643923² / 14.73 = **1500.0 m**, a
round maximum range. With 14.86 it comes out at 1486.9 m.

The original web calculator uses 14.86 (kept only as a legacy toggle and in
golden parity tests). Mortars now default to **14.73** (`MortarGravity::Game`),
matching every other weapon and empirical live-server trajectories.

### Empirical `.PRdemo` verification (M252, zero-drag orthogonal fit)

Fitted across **190 clean M252 arcs** (`10,959` samples: 97 HE, 93 PRX) from
2021 (`kashan_desert`) and 2026 (`zakho`, `operation_soul_rebel`) replays
using an orthogonal latent-time parabola fit (removing `±0.038 s` tick-timing
jitter, RMSE `0.357 m` vs `0.289 m` `1 m` integer quantization floor):

| Model | Fit across 190 arcs (`10,959` samples) |
|---|---|
| Free `g`, `k = 0` | `14.7262 m/s²` (`95%` cluster-bootstrap CI `[14.7205, 14.7323]`, RMSE `0.3572 m`) |
| Fixed `14.73`, `k = 0` | RMSE `0.3575 m` (`Δ = +0.0003 m`; ascending `14.7285` vs descending `14.7273`) |
| Fixed `14.86`, `k = 0` | RMSE `0.6429 m` (`+80%` worse; lands `+13.1 m` long near `1486.9 m` max range) |

Linear-drag sweep at fixed `14.73` confirms `k = 0.0` is optimal (`SSE = 1303.26`
at `k = 0` vs `1355.41` at `k = +0.0005 s⁻¹` and `2382.05` at `k = -0.0010 s⁻¹`).
Tight steady-aim M252 salvos match `minDev = 0.5°` (2D uniform disk `sd = 0.25°`).
(`PP-87`, `2B14`, and `insurgent` share identical `.tweak` velocity/gravity/drag
but lack local `.PRdemo` coverage; a separate `+0.334%` vertical launch-speed
excess observed in raw tracks is left unpatched pending multi-mortar verification.)

### Drag is linear

`dv/dt = -k v`, with `k = drag / (32 * mass)` from the projectile template.
Fitted against:

- the M79 range sight (50 to 350 m): 0.025° rms, 0.083° at worst (50 m);
- the RPG-7 PG-7V (drag 3.75, mass 1, 255 m/s, `gravityModifier` 0.6667).

### Muzzle velocities and limits

- Mortars: 148.643923 m/s, high arc only, barrel 44.99° to 88.4°.
- Most 40 mm launchers: the range sights are drawn for 82 m/s.
- The Dutch C7NLD AG36 fires at **77 m/s** but carries an 82 m/s sight, so its
  marks read long; the app's "Sight for N m" uses the sight as drawn.
- Rocket technical: pod pitch +3° to +30°.

## Weapons present in the game

`data/weapons.toml` holds **76** PR:BF2 v1.9.0.1 entries across **6** categories:

- **4 mortars:** M252, PP-87, 2B14-1 Podnos, insurgent.
- **21 grenade launchers and rifle grenades** across factions (17 with `.tweak`/`.baf` sight marks, 4 fixed-sight).
- **8 vehicle AGL/GMG mounts:** AAVP-7A1 Mk 19, BMP-2M AG-30, Fennek 40 mm GMG, HMMWV Mk 19 (open and up-armoured), Land Rover GMG, RIB boat Mk 19, and Stryker ICV Mk 19.
- **1 rocket technical:** UB-32-57 mm.
- **8 SACLOS ATGMs:** TOW, Kornet, MILAN, HJ-8, Konkurs, Shturm, Malyutka, HJ-73C.
- **28 static emplacement profiles** (14 dual-ammo pairs + 14 single-ammo guns/HMGs; see [EMPLACEMENTS_AUDIT.md](EMPLACEMENTS_AUDIT.md)).

Not found in this version: M320, wz. 74 Pallad, BM-21 Grad.

A faction or vehicle is counted only if a map's game-mode layer spawns it
(each level's `init.con` is evaluated per layer). Kit variants such as `_sp`,
`_night` or `_para` count as their base army; `test_*` levels do not count.

## Maps

- **Grid:** the lettered grid starts one keypad in from the top-left corner.
  On a 2048 px minimap the first line is at pixel 50, a major square is 150 px
  and a keypad square 50 px, leaving 48 px unused on the right and bottom.
  Keypads are laid out 7-8-9 on top.
- **Height:** `raw / 65535 * height_scale`; row 0 of the raw file is the south
  edge. Water raises anything below it to the water surface.
- **Excluded:** `the_falklands` (its play area runs far past the map square).
- **Layer data (`data/dod_layers.bin`, `384,941` B / `375.9 KB`):** covers **82** of the 84 maps in `data/maps.toml` (**727** layers, **1,330** DOD zones, **1,596** static emplacement pins, **7,183** control points, **3,348** grouped human spawn clusters, **16,768** `t = 0`-owned transport spawns across ground/amphibious/boat/transport-heli classes, **118** supply carriers, and per-team unmodelled attack-helicopter counts; coordinates rounded to `0.1 m` and yaw to `1°` inside `PRDOD\x01\0\0`, `3,610,548` B raw JSON). GunGame-only `deagle5` and `shipment` have no non-GunGame/Tutorial layers.
- **Calibrated movement profiles (`data/movers.toml`, `9` profiles):** hand-authored `PR-derived estimate` speeds, grades, physical clearances, and boarding/disembark delays with per-field provenance tags (`.tweak` files do not contain a single authoritative ground top-speed m/s field):
  - **7 ground classes:** `foot`, `bike`, `jeep`, `truck`, `apc_wheeled`, `apc_tracked`, `tank` — with `jeep`, `apc_wheeled`, `apc_tracked`, and `tank` adding amphibious water transit (`water_mps = 3.2`, `min_depth_m = 0.5`, `min_bridge_clearance_m = 5.0`).
  - **`boat`:** `water_mps = 15.0`, `10.0 s` boarding, `5.0 s` disembark, `3.5 m` width, `0.5 m` min depth, `5.0 m` bridge clearance.
  - **`heli`:** fallback profile in `data/movers.toml` (`air_mps = 50.0`, `boarding_delay_s = 35.0`, `disembark_s = 15.0`, `lz_radius_m = 10.0`, `lz_max_grade_deg = 12.0`). `disembark_s`, `lz_radius_m`, and `lz_max_grade_deg` remain global across all airframes so one shared `lz_mask` applies; `HELI_PILOT_ENTRY_S = 10.0` s (`crates/pr-core/src/movers.rs`) is added to per-airframe `spool_s` (`departure_s = delay_s + HELI_PILOT_ENTRY_S + spool_s`).
- **Transport helicopter profiles (`data/helicopters.toml`, `63` entries):** generated by `python -P tools/extract-game-data/extract.py --game "<PR_BF2_DIR>" --helis-only` (and full no-flag runs; do not edit by hand) via `tools/extract-game-data/heli_sim.py`, which runs a 30 Hz Refractor 2 longitudinal 3-DOF simulation (`dt = 1/30 s`, `g = -14.73 m/s^2`, `0.99` per-tick damping, `rho = 1.0` sea-level baseline, LOD-1 `.collisionmesh` AABB drag) across all `63` `kind = "heli"` templates:
  - **Group A (`49` templates, `architecture = "pure_heli"`, `source = "sim:pr-1.9.0.1"`):** pure `c_ETHelicopter` lift rotor.
  - **Group B (`13` templates, `architecture = "hybrid_rocket"`, `source = "sim:pr-1.9.0.1"`):** `c_ETHelicopter` main rotor plus steady idle `c_ETRocket` (`startAutoRotateOnEnter = 1`).
  - **Group D (`1` template: `us_the_mv22`, `architecture = "tiltrotor"`, `source = "fallback:tiltrotor_transition"`):** tiltrotor nacelle transition cannot be solved faithfully by the pure-heli loop and uses an explicit fallback entry.
  - Schema (`version = 1`): `[helicopters.<lowercase_template>]` with `label`, `cruise_mps`, `accel_mps2`, `decel_mps2`, `climb_mps`, `spool_s`, `architecture`, `source`, and optional `[helicopters.<lowercase_template>.reference]` (`mass_kg`, `drag`, `hover_throttle`, `colmesh_bbox_m`).
  - Runtime ETA (`crates/pr-core/src/routing.rs`): `flight_time_1d` computes exact triangular (`dist_m < d_accel + d_decel`) or trapezoidal horizontal flight time, `air_flight_time_s` adds `max(0, target_elev_m - start_elev_m) / climb_mps` (with OOB spawn elevation clamped to the nearest `NavGrid` cell), and `solve_air_field_per_source` solves Pass 1 + horizontal-`dist_m` Pass 2 per kept `(cell, profile)` source before merging cellwise-minimum ETAs (`start_s + air_flight_time_s + disembark_s`).
  - Extractor verification: `python -P -m unittest discover -s tools/extract-game-data -p "test_*.py" -v`.
- **Transport catalog (`data/transports.toml`, `903` entries):** generated by `python -P tools/extract-game-data/extract.py --game "<PR_BF2_DIR>" --transports-only` (do not edit by hand), mapping PR:BF2 v1.9.0.1 spawner templates (`0` phantom non-`none` entries with `seats == 0`, `_bf2` variants preserved) to `MoverKind` / `unmodelled_heli` / `none`, recursive `PlayerControlObject` seat count, and `amphibious` flag: `59` valid `_the_` + `4` unarmed-passenger `_ahe_` (`ch_ahe_z9wa`, `ch_ahe_z9wa_23mm_guns`, `ch_ahe_z9wa_23mm_guns_sp`, `us_ahe_oh6`) -> `"heli"`, `56` 2-seat + `7` gunner-only `_ahe_` -> `"unmodelled_heli"` (attack helis), `24` boats -> `"boat"`, and `103` amphibious ground vehicles -> `amphibious = true`.
- **Legacy `processed_maps/`:** not tracked or used by the v2.0 build. Where local copies exist, `processed_maps/operation_thunder` differs from the installed game (`pack-maps --game` takes the game's heightmap) and `processed_maps/andromeda` is no longer in the game and is not packed.
