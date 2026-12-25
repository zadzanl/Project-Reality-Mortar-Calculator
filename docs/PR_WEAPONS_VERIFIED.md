# Project Reality: BF2 (v1.9) Verified Indirect-Fire & GL Weapon Reference

> Extracted verbatim from local PR:BF2 mod archives at `C:\Program Files (x86)\Project Reality\Project Reality BF2\mods\pr\content\` (`objects_weapons_server.zip`, `objects_vehicles_server.zip`, `objects_common_server.zip`). Zero Squad or real-world values substituted.

> **Historical snapshot — superseded in part.** A later reading of the game files found that the base
> gravity is **14.73** (not 14.86) and that drag is **linear and calibrated**.
> Where this file and [GAME_DATA.md](GAME_DATA.md) disagree, GAME_DATA.md and
> `data/weapons.toml` are right. `data/weapons.toml` also includes `hmmwv_mk_19`,
> `fennek_40_mm_gmg`, 8 SACLOS ATGMs, and 28 static emplacements (see
> [EMPLACEMENTS_AUDIT.md](EMPLACEMENTS_AUDIT.md)). Two rifle grenades listed
> below (`frrgl_famas_at`, `gergl_k98_at`) are not present in `data/weapons.toml`.

---

## 1. Engine Physics Baseline
- **PR Base Gravity:** `14.86 m/s²` (`gravityModifier = 1.0` -> `14.86 m/s²`; `0.6667` -> `9.907 m/s²`; `0.66` -> `9.808 m/s²`).
- **BF2 Pitch Sign Convention:** Negative `setRotation`/`setMinRotation` Y-axis pitch angles elevate **UP**; positive `setMaxRotation` angles depress **DOWN**.
- **Drag Calibration Note:** Mortars (`m252_mortar_*`), Rocket Technical (`technical_rocket_s5`), and WW2 K98 AP (`gergl_mod30_projectile`) define **no drag** (`drag = 0`) and are **100% exact vacuum parabolas**. UGLs (`ugl_40mm_pointphysics.tweak`: `drag = 1, mass = 0.34`) and Vehicle AGLs (`projectiles_physics_agl.tweak`: `drag = 3, mass = 1`) set Refractor 2 `ObjectTemplate.drag`; verbatim values are preserved in `data/weapons.toml`, and their `drag_coeff` defaults to `0.0` (`status = "verified_tweak_drag_uncalibrated"`) until one in-game test-range drop check locks the Refractor 2 drag scaling constant.

---

## 2. Deployable Mortars (`objects_common_server.zip` + `objects_weapons_server.zip`)

All 4 deployable mortar templates share **identical barrel geometry and muzzle velocity**:
- **Velocity:** `148.643923 m/s` (legacy JS rounded to `148.64 m/s`)
- **Gravity Modifier:** `1.0` (`g = 14.86 m/s²`), **Drag:** `0`, **TTL:** `60 s`
- **Barrel Pitch Limits:** `setRotation 0/-54.8409/0`, `setMinRotation 0/-33.564/0`, `setMaxRotation 0/9.85/0` -> **`44.9909°` to `88.4049°`** (`800` to `1571.6` NATO mils)

| Weapon | Template | Shell Template | Explosion Radius | Explosion Damage | `deviation.minDev` | Source File |
| :--- | :--- | :--- | ---: | ---: | ---: | :--- |
| **M252 (81 mm)** — Conventional | `deployable_mortar_m252` | `m252_mortar_he_shell` (HE IM) / `m252_mortar_prx_shell` (PRX) / `m252_mortar_smoke_shell` | `30 m` (HE) / `45 m` (PRX) | `850` / `700` | `0.5°` (`m252`) | `C:common/deployable_mortar_m252/deployable_mortar_m252.tweak` |
| **2B14-1 Podnos (82 mm)** — Russia | `deployable_mortar_2b141_podnos` | `m252_mortar_frag_shell` (HE FRAG O-832 DU) / `m252_mortar_smoke_shell` | `40 m` | `800` | `0.5°` (`m252`) | `C:common/deployable_mortar_2b141_podnos/deployable_mortar_2b141_podnos.tweak` |
| **Norinco PP-87 (82 mm)** — PLA | `deployable_mortar_pp87` | `m252_mortar_frag_shell` (HE DPS/PP87-82) / `m252_mortar_smoke_shell` | `40 m` | `800` | `0.5°` (`m252`) | `C:common/deployable_mortar_pp87/deployable_mortar_pp87.tweak` |
| **Insurgent 81 mm Mortar** | `deployable_mortar_m252_ins` | `m252_mortar_he_shell` (M889 HE) | `30 m` | `850` | `0.85°` (`m252ins`) | `C:common/deployable_mortar_m252_ins/deployable_mortar_m252_ins.tweak` |

---

## 3. Rocket Artillery (`objects_vehicles_server.zip` + `objects_weapons_server.zip`)

| Vehicle / Weapon | Template | Velocity | `gravityModifier` | Drag / Accel | TTL | Pitch Limits (above chassis) | Mag / RPM | `minDev` | Splash Radius / Dmg | Source File |
| :--- | :--- | ---: | ---: | :--- | ---: | :--- | :--- | ---: | :--- | :--- |
| **Rocket Technical (UB-32-57)** | `civ_atm_technical_rocket` -> `technical_ub-32-57_rocket_pod` -> `technical_rocket_s5` | `100 m/s` | `0.66` (`9.8076 m/s²`) | `0` / `0` | `30 s` | `+3.0°` to `+30.0°` (`Gunner -10°`, pivot `-20°..+7°`) | `32` / `300` | `2.0°` | `19 m` / `150` | `V:vehicles/civilian/civ_jep_technical/civ_atm_technical_rocket.tweak`, `W:weapons/armament/missiles/rocket_s5/technical_rocket_s5.tweak` |

---

## 4. Vehicle-Mounted Automatic Grenade Launchers (AGL / GMG)

Shared physics file `weapons/common/projectiles/projectiles_physics_agl.tweak`: `gravityModifier = 0.66667`, `drag = 3`, `mass = 1`, `timeToLive = 20 s`. Shared deviation file `weapons/common/deviation/mounted/gmg.tweak`: `minDev = 0.15°`.

| Vehicle | Weapon Template (HUD) | Projectile | Velocity | Pitch Limits | Mag / RPM | Splash Radius / Dmg | Source File |
| :--- | :--- | :--- | ---: | :--- | :--- | :--- | :--- |
| **M1151 Up-Armoured HMMWV (US & PL)** | `us_agl_mk19_gun` ("Mk 19 GL") | `40mm_mk19mod3_projectile` | `240 m/s` | `-15°` to `+45°` | `32` / `300` | `12 m` / `110` | `V:vehicles/land/us_jep_hmmwv_uparmored/us_jep_hmmwv_uparmored_mk19.tweak`, `pl_jep_hmmwv_uparmored_mk19.tweak` |
| **M1126 Stryker ICV (Mk 19 CROWS)** | `apc_stryker_mk19_crows` ("Mk 19") | `40mm_mk19mod3_projectile` | `240 m/s` | `-20°` to `+60°` | `96` / `300` | `12 m` / `110` | `V:vehicles/land/us_apc_stryker/apc_stryker_turret/apc_stryker_mk19_turret.tweak` |
| **AAVP-7A1 (USMC)** | `apc_aavp7a1_PrimaryGun` ("MK-19 MOD3") | `40mm_mk19mod3_projectile` | `240 m/s` | `-10°` to `+41°` | `96` / `300` | `12 m` / `110` | `V:vehicles/land/us_apc_aavp7a1/apc_aavp7a1_turret/apc_aavp7a1_turret.tweak` |
| **Land Rover WMIK GMG (British)** | `gbgmg_l134a1_gun` ("L134A1 GMG") | `40mm_mk19mod3_projectile` | `240 m/s` | `-15°` to `+40°` | `32` / `300` | `12 m` / `110` | `V:vehicles/land/gb_jep_landrover/gb_jep_landrover_gmg.tweak`, `W:weapons/stationary/gbgmg_l134a1/gbgmg_l134a1.tweak` |
| **RIB Mk 19 (PLA Boat)** | `us_agl_mk19_gun` ("Mk 19 GL") | `40mm_mk19mod3_projectile` | `240 m/s` | `-21°` to `+29°` (`mount -39°`, `min 10°`, `max 60°`) | `32` / `300` | `12 m` / `110` | `V:vehicles/sea/boat_rib/boat_rib_agl_mk19.tweak` |
| **BMP-2M (MEC & Russia) — CONFIRMED!** | `ifv_bmp2m_GL_Barrel` (**"AG-30"**) | `30mm_ag30_projectile` | `185 m/s` | `-4°` to `+30°` | `30` / `300` | `10 m` / `100` | `V:vehicles/land/ru_ifv_bmp2m/ifv_bmp2m_turret/ifv_bmp2m_turret.tweak`, `mec_ifv_bmp2m.tweak` |

---

## 5. Man-Handled Grenade Launchers & Rifle Grenades

Shared physics file `weapons/common/projectiles/ugl_40mm_pointphysics.tweak`: `gravityModifier = 0.6667`, `drag = 1`, `mass = 0.34`. Shared deviation file `weapons/common/deviation/handheld/ugl.tweak`: `minDev = 1.25°` (`devModZoom = 0.3` -> `0.375°` aimed).

| Ballistic Group | Confirmed Factions & Templates | Projectile | Velocity | `gravityModifier` | `drag` / `mass` | TTL | Splash Radius / Dmg |
| :--- | :--- | :--- | ---: | ---: | :--- | ---: | :--- |
| **Standard 40 mm UGL** | USA/USMC M203 (`usrgl_m4ugl`, `usrgl_m16a4ugl`, `usrgl_m16a1ironugl`), IDF (`idfrgl_m4marsugl`, `idfrgl_menusarugl`), Canada M203A1 (`cfrgl_c7scopeugl`, `cfrgl_c8a3eotechugl`), UK L85A2 AG36 (`gbrgl_L85A2AG36`), Germany G36 AG36 (`gergl_g36ugl`), MEC G3 HK79 (`mecgl_g3ugl`, `mecgl_g3zpointugl`), Russia/Militia/Insurgents GP-25 (`rurgl_ak47gl`, `rurgl_ak74mgl`, `insrgl_akmgl`, `insrgl_ak74gl`), PLA QBZ-95 QLG-10 (`chrgl_qbz95ugl`, `chrgl_qbz95ironugl` — shares 40 mm projectile in PR v1.9!), Poland Beryl GPBO-40 (`plrgl_berylgbpo40eotech`, `plrgl_berylgbpo40eomgn`) | `40mm_hegrenade_projectile` | `82 m/s` | `0.6667` | `1` / `0.34` | `15 s` | `12 m` / `110` |
| **M79 Standalone 40 mm** | ARF / Nam / Insurgents (`insrg_m79`) | `40mm_hegrenade_projectile` | `82 m/s` | `0.6667` | `1` / `0.34` | `15 s` | `12 m` / `110` |
| **Dutch C7NLD AG36** | Netherlands (`nlrgl_c7nldag36`, `nlrgl_c7nldag36_aimpoint`) | `40mm_hegrenade_projectile` | **`77 m/s`** | `0.6667` | `1` / `0.34` | `15 s` | `12 m` / `110` |
| **French FAMAS Rifle Grenade (AP / AT)** | France (`frrgl_famas_ap`, `frrgl_famas_at`) | `riflegrenade_he_projectile` / `riflegrenade_at_projectile` | **`65 m/s`** | `0.6667` | `1` / `0.34` | `15 s` | `18 m` / `120` (AP), `11 m` / `100` (AT) |
| **WW2 US M1 Garand M7 Rifle Grenade** | USA WW2 (`usrgl_m1garand`) | `usrgl_m7_projectile` | `82 m/s` | `0.6667` | `1` / `0.34` | `15 s` | `8 m` / `105` |
| **WW2 German K98 Rifle Grenade (AP)** | Wehrmacht WW2 (`gergl_k98_ap`) | `gergl_mod30_projectile` | **`50 m/s`** | `0.6667` | **`0`** / — | `11 s` | `6 m` / `110` |
| **WW2 German K98 Rifle Grenade (AT)** | Wehrmacht WW2 (`gergl_k98_at`) | `gergl_mod40_projectile` | **`50 m/s`** | `0.6667` | `1` / — | `15 s` | `6 m` / `100` |

---

## 6. Explicitly Not Found / Excluded from `data/weapons.toml`
Verified absent from local PR:BF2 v1.9 server archives (do not invent):
- **BM-21 Grad** — not present.
- **M320** — not present.
- **wz. 74 Pallad** — not found as a separate `.tweak` in `objects_weapons_server.zip` (Poland uses `plrgl_berylgbpo40*`).
- **Standalone tripod AGS-17 / AGS-30** — not present.
- **GAZ Tigr-M AGL / BTR-90 AGL / BMP-3 AGL / MT-LB AGL** — no AGL fire component present.
- **BMP-2M AG-17** — BMP-2M actually mounts an **AG-30** (`ifv_bmp2m_GL_Barrel` -> `30mm_ag30_projectile`), included above instead of AG-17.
