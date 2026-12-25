# PR:BF2 v1.9.0.1 Sight & HUD Audit

> Audited directly from local PR:BF2 v1.9.0.1 archives (`objects_vehicles_server.zip`, `objects_weapons_server.zip`, `menu_server.zip`, `menu_client.zip`, `common_server.zip`). Zero values guessed from external wikis.
>
> **Updated for current `data/weapons.toml`:** `stryker_icv_mk_19`, `bmp_2m_ag_30`, and `aavp_7a1_mk_19` reflect the tuned `ads_fov_deg` and zeroing ranges in `data/weapons.toml`, and `static_spg9_frag`/`static_spg9_heat` plus the other static emplacements are now included (details in [EMPLACEMENTS_AUDIT.md](EMPLACEMENTS_AUDIT.md)).

## 1. Deployable Mortars (`mortar_drum`)

All four mortar tubes in PR:BF2 v1.9.0.1 share the exact same HUD indices and textures (`32400` targeting panel, `32401` sight):

| Weapon ID | Root Template | `guiIndex` | HUD Script (`menu_server.zip`) | Textures (`menu_client.zip`) | Scale & Direction |
|---|---|---|---|---|---|
| `mortar_m252` | `deployable_mortar_m252` | `32400` / `32401` | `hudelementsmortartargeting.con` | `m252_elv_cir.dds`, `m252_dfl_cir.dds` | 6400 mil (left) + deg (right), increasing downward; deflection dial increasing leftward |
| `mortar_2b14` | `deployable_mortar_2b141_podnos` | `32400` / `32401` | `hudelementsmortartargeting.con` | `m252_elv_cir.dds`, `m252_dfl_cir.dds` | Identical to M252 (6400 mil) |
| `mortar_pp87` | `deployable_mortar_pp87` | `32400` / `32401` | `hudelementsmortartargeting.con` | `m252_elv_cir.dds`, `m252_dfl_cir.dds` | Identical to M252 (6400 mil) |
| `mortar_insurgent` | `deployable_mortar_m252_ins` | `32400` / `32401` | `hudelementsmortartargeting.con` | `m252_elv_cir.dds`, `m252_dfl_cir.dds` | Identical to M252 (6400 mil) |

## 2. Indirect-Fire Vehicles & Rocket Artillery

| Weapon ID | Vehicle / Gun Template | `wGui` / `aGui` / `vGui` | HUD Script & Reticle (`menu_*.zip`) | Gunner Camera `worldFOV` (rad → vFOV°) | Pitch Limits & Speed | Zeroing / FCS (`tr_fcs.con`) | Assigned `sight_mode` |
|---|---|---|---|---|---|---|---|
| `rib_boat_mk_19` | `boat_rib_agl_mk19` / `us_agl_mk19_gun` | `3820` / `3821` / — | 3D iron ladder sight (`hasIronFcs 1`, no 2D optic) | `1.1 rad` (`~38°` vFOV) | `-21°..+29°` | `ManualRangefinderType 1` (`+100m / RESET / -100m`, `100–1500 m`, def `300 m`) | `ladder_zero` |
| `hmmwv_mk_19` | `us_jep_hmmwv_mk19` / `us_agl_mk19_gun` | `3820` / `3821` / — | 3D iron ladder sight (`hasIronFcs 1`) | `1.1 rad` (`~38°` vFOV) | `-15°..+30°` | `ManualRangefinderType 1` (`100–1500 m`, step `100 m`, def `300 m`) | `ladder_zero` |
| `hmmwv_up_armoured_mk_19` | `*_jep_hmmwv_uparmored_mk19` / `us_agl_mk19_gun` | `3820` / `3821` / — | 3D iron ladder sight (`hasIronFcs 1`) | `1.1 rad` (`~38°` vFOV) | `-15°..+45°` | `ManualRangefinderType 1` (`100–1500 m`, step `100 m`, def `300 m`) | `ladder_zero` |
| `land_rover_gmg_l134a1` | `gb_jep_landrover_gmg` / `gbgmg_l134a1_gun` | `3820` / `3821` / — | 3D iron ladder sight (`hasIronFcs 1`) | `1.1 rad` (`~38°` vFOV) | `-15°..+40°` | `ManualRangefinderType 1` (`100–1500 m`, step `100 m`, def `300 m`) | `ladder_zero` |
| `stryker_icv_mk_19` | `us_apc_stryker_mk19` / `apc_stryker_mk19_crows` | `40702` / — / `35021` | `hudelementsstrykergunner.con` (`Stryker_Frame.dds`, `FcsDistanceString`) | `ads_fov_deg = 16.0°` in `data/weapons.toml` (base cam `1.1 rad`) | `-20°..+60°` (`20°/s`) | Laser RF + `zero_min/max/step/default = 100–1500 / 50 / 300 m` | `optic_reticle` |
| `bmp_2m_ag_30` | `*_ifv_bmp2m` / `ifv_bmp2m_gl_barrel` | `41533` / — / `35045` | `hudelementsbmp2mgunner.con` (`BMP2M.dds`) | `ads_fov_deg = 16.0°` in `data/weapons.toml` (base cam `1.1 rad`) | `-4°..+30°` (`35°/s`) | Laser RF + `zero_min/max/step/default = 100–1300 / 50 / 300 m` | `optic_reticle` |
| `fennek_40_mm_gmg` | `ger_jep_fennek_agl` / `ger_jep_fennek_agl_gun` | `40812` / — / `83` | `hudelementsfennekvwrnngunner.con` (`fennek_rws_cross_agl.dds`, `TargetDistanceString`) | `0.403 rad` (`~13.2°` vFOV) | `-5.6°..+19.4°` (`20°/s`) | Laser RF display only — no `_fcs` barrel elevation bundle (fixed reticle hold-over) | `optic_reticle` |
| `aavp_7a1_mk_19` | `us_apc_aavp7a1` / `apc_aavp7a1_primarygun` | `40200` / — / `35021` | `hudelementsaavp7a1gunner.con` (`AAVP7A1_crosshair.dds`) | `ads_fov_deg = 10.1°` in `data/weapons.toml` (`1.1` / `0.176 rad` cams) | `-10°..+41°` (`60°/s`) | No rangefinder (`hasRangeFinder 0`), no `_fcs` (fixed reticle hold-over) | `optic_reticle` |
| `rocket_technical_ub_32_57_mm` | `civ_atm_technical_rocket` / `technical_ub-32-57_rocket_pod` | `3820` / — / — | No optic HUD, no iron FCS, no elevation gauge | `1.1 rad` (`~38°` vFOV) | `+3°..+30°`, traverse `±2°`, **`5.0°/s`** (`acc 50°/s²`) | None — timed `Hold S` to top stop (`30°`) → `Hold W` down | `pod_timed` |

## 3. Handheld Grenadiers, SACLOS ATGMs & Static Emplacements

- **Handheld Grenadiers (`21` profiles):** All use iron/leaf ADS `zoom.addZoomFactor = 0 / 1.099` (`~38°` vertical FOV on 16:9). The `17` launchers with `.tweak`/`.baf`-verified `sight_marks` use `ladder_zero` with their exact mark list (e.g. `50–400 m` step `50 m`, or M79 `50–375 m` step `25 m`); the `4` fixed-sight launchers (`gl_beryl_gpbo_40`, `gl_famas_ap`, `gl_kar98k_rifle_grenade`, `gl_m16a1`) use `ladder_zero` with fixed zero (`0 m` / hold-over).
- **SACLOS ATGMs (`8` profiles):** Straight-line optical tracking (`optic_reticle`, `~14°` zoomed sight FOV), displaying exact `LOS PITCH` relative to horizon and `LOS CLEAR` / `LOS BLOCKED` crest geometry.
- **Static Emplacements (`28` profiles):** `23` field/AT/AA guns and `static_spg9_frag`/`static_spg9_heat` (`ads_fov_deg = 9.9°`, `1` pin on `1` map) use `optic_reticle` (`9.9°–38.0°` vertical FOV); `5` static HMGs/bunker MGs use `ladder_zero`. Full weapon specs and pin counts live in [EMPLACEMENTS_AUDIT.md](EMPLACEMENTS_AUDIT.md).
