# PR:BF2 v1.9.0.1 Map-Spawned Static Emplacements Audit

Audited directly from local PR:BF2 v1.9.0.1 archives (`objects_weapons_server.zip`, `objects_vehicles_server.zip`, `objects_common_server.zip`, `objects_statics_server.zip`, `menu_server.zip`, and all **84 playable maps** in `mods/pr/levels/*/server.zip`, excluding `the_falklands`; bundled `data/dod_layers.bin` covers **82 maps / 727 layers / 1,293 emplacements**).

---

## 1. Key Physics & Geometry Findings (Before Coding)

1. **Non-default `gravityModifier`, high linear `drag`, and strict `timeToLive` caps:**
   - Every static field gun, autocannon, and AA gun uses PR:BF2's exact linear drag law (`k = drag / (32 * mass)`), which our closed-form `pr_core::Trajectory` already solves analytically (`dv/dt = g_eff - k * v`, `g_eff = 14.73 * gravityModifier`).
   - **AA & Quad Guns (`ZPU-4`, `ZU-23-2`, `2cm Flakvierling 38`, `M167 VADS`, `Rh 202`, `M51 Quad .50`, `37mm M1939`)** all have **`timeToLive = 4.0 s`** and heavy air drag (`k = 0.133–0.375 /s`). Because `4.0 s` expires long before high-angle shells return to earth, AA/quad guns are **strictly direct-fire / shallow-arc snipers & area suppressors** (`max_range ≈ 1,800–2,665 m` at `1.4°–1.9°` elevation), NOT high-arc mortar lobs over tall ridges.
   - **Field / AT Guns with `ttl = 10.0 s` (`ZiS-3`, `PaK 40`, `M5 76mm`, `8.8cm FlaK 18`) and `SPG-9` (`ttl = 7.5 s`, `g = 1.55`, `k = 0`)** CAN fire **both long-range direct snipes and shallow/medium indirect saturation arcs** (`24–26 m` HE splash up to `2,279–3,788 m`!).
   - Separate **HE / FRAG** (wide `10–26 m` area saturation) and **AP / HEAT** (higher velocity / flatter drop sniping) cannons exist on `ZiS-3`, `PaK 40`, `PaK 36`, `M1937 45mm`, `M5 76mm`, `8.8cm FlaK 18`, and `SPG-9`.

2. **BF2 Spawner `Object.rotation` → Compass Yaw Sign Convention (Verified Across 5 Maps):**
   - Verified directly against `omaha_beach` (German WN71/WN73 beach bunkers at `rot = +5.5°..+43.6°` facing NNE onto the beach), `op_barracuda` (Chinese beach HMGs facing N/NE/NW out to sea), `kafar_halab` (`zu232_mounted`: OPFOR East `op_aa` at `rot = -93.5°` = `266.5°` West; BLUFOR South `bl_aa` at `rot = +0.4°` North), `albasrah_2` (Insurgent East `zpu4` at `-88.7°` = `271.3°` West), and `fields_of_kassel` (German North `pak40` at `+164.9°` SSE).
   - **Exact conversion:** `compass_yaw_deg = rot[0].rem_euclid(360.0)` (`0° = North`, `+90° = East`, `180° = South`, `270° = West`). No `±180°` offset or sign inversion is needed.

3. **Horizontal Traverse Limits (`minRotation` / `maxRotation`):**
   - **Full 360° traverse:** `ZiS-3`, `PaK 40`, `PaK 36`, `45mm M1937`, `M5 76mm`, `8.8cm FlaK 18`, `ZPU-4`, `ZU-23-2`, `2cm Flakvierling 38`, `2cm FlaK 38`, `37mm M1939`, `M167 VADS`, `Rh 202`, `M51 Quad .50`, `DShK tripod`, `SPG-9` (`PIYaw` turns tripod 360°; `±15°` fine mouse traverse), and `stationary_m252` / static ATGMs (`TOW`, `MILAN`, `HJ-8`).
   - **Constrained horizontal firing arcs:**
     - `zu232_mounted` (`Kafar Halab`): **`±140°`** (`-140° .. +140°`)
     - `fixed_50cal_tripod_ch` (`Op Barracuda`), `deployable_mg42_sp`, `deployable_m1919a6_sp`, and all static bunker `*_bipod` HMGs/LMGs (`Omaha Beach`, `Battle of Kerch`, etc.): **`±50°`** (`-50° .. +50°`).

4. **Mount `.tweak` Quirks Caught & Corrected:**
   - `aa_m167`: `aa_m167_turret` sets a dummy `min/max = 0/180/0` without `setInputToPitch`; true pitch sits on `aa_m167_carrige` (`-17° .. +40°`).
   - `2cm_flakvierling_38`: `gunbase` has inverted positive pitch acceleration (`0/100/0`, `min = -10, max = +63`), corresponding to `-10° .. +63°` elevation.
   - `fixed_mortar` / `fixed_mortar_ins`: confirmed COOP AI bot-only mortars (`m252_mortar_he_shell_bot`, `Camera pos=0/150/200`) — excluded from player pins (player static M252 uses `stationary_m252` and `deployable_mortar_m252_sp`).
   - Excluded non-emplacement PCOs: UAV ACVs (`*_acv_*`, `deployable_commandpost_*`), off-map commander artillery (`artillery_team*`, `mortar_team*`), shipboard CIWS/SeaSparrow (`wasp_defence_*`, `gb_carrier_illustrious`), and heat-seeking SAMs (`igla_djigit`, `usaas_stinger`).

---

## 2. Verified Playable Static Emplacements (82 Maps / 727 Layers / 1,293 Pins)

*Counts below match the bundled `data/dod_layers.bin` after `tools/pack-maps/src/dod.rs` strips commented (`beginrem..endrem` / `rem\t`) spawners and skips `gpm_gungame` / `gpm_tutorial`. Dual-ammo gun pairs share the same spawner pins.*

### Field Guns, Anti-Tank Guns & Recoilless Rifles (HE/FRAG + AP/HEAT)

| Weapon ID | Display Name | Templates | Spawns (Maps) | `v` (m/s) | `g_mod` | `k` (`/s`) | `TTL` (s) | Splash (m) | Elev (°) | Traverse | Max Flat Range | Sight / Vert FOV |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | --- | --- | ---: | --- |
| `static_zis3_he` | ZiS-3 76 mm (HE) | `zis3`, `zis3_sp` | 252 (21) | 680 | 0.675 | 0.179688 | 10.0 | 24.0 | -10..37 | 360° | 3,138 m @ 5.4° | Optic (`10.6°`, `gui 32001`) |
| `static_zis3_ap` | ZiS-3 76 mm (AP) | `zis3`, `zis3_sp` | 252 (21) | 662 | 0.675 | 0.179688 | 10.0 | 6.0 | -10..37 | 360° | 3,053 m @ 5.5° | Optic (`10.6°`, `gui 32000`) |
| `static_pak40_he` | 7.5 cm PaK 40 (HE) | `pak40` | 32 (8) | 550 | 0.675 | 0.125000 | 10.0 | 24.0 | -2.5..24.5 | 360° | 3,117 m @ 6.2° | Optic (`13.1°`, `gui 100103`) |
| `static_pak40_ap` | 7.5 cm PaK 40 (AP) | `pak40` | 32 (8) | 792 | 0.675 | 0.125000 | 10.0 | 6.0 | -2.5..24.5 | 360° | 4,507 m @ 4.3° | Optic (`13.1°`, `gui 100102`) |
| `static_pak36_he` | 3.7 cm PaK 36 (HE) | `pak36` | 24 (9) | 450 | 0.675 | 0.132812 | 4.0 | 10.0 | -5..25 | 360° | 1,386 m @ 2.7° | Optic (`19.2°`, `gui 100101`) |
| `static_pak36_ap` | 3.7 cm PaK 36 (AP) | `pak36` | 24 (9) | 745 | 0.675 | 0.132812 | 4.0 | 1.0 | -5..25 | 360° | 2,288 m @ 1.6° | Optic (`19.2°`, `gui 100100`) |
| `static_m1937_he` | 45 mm M1937 (HE) | `45mm_m1937` | 13 (5) | 335 | 0.675 | 0.132812 | 4.0 | 24.0 | -5..10 | 360° | 1,036 m @ 3.7° | Optic (`15.5°`, `gui 32010`) |
| `static_m1937_ap` | 45 mm M1937 (AP) | `45mm_m1937` | 13 (5) | 760 | 0.675 | 0.132812 | 4.0 | 6.0 | -5..10 | 360° | 2,355 m @ 1.6° | Optic (`15.5°`, `gui 32010`) |
| `static_us_m1_he` | 76 mm M5 AT (HE) | `us_m1` | 14 (3) | 820 | 0.675 | 0.179688 | 10.0 | 26.0 | -10..37 | 360° | 3,788 m @ 4.4° | Optic (`13.0°`, `gui 32004`) |
| `static_us_m1_ap` | 76 mm M5 AT (AP) | `us_m1` | 14 (3) | 790 | 0.675 | 0.179688 | 10.0 | 6.0 | -10..37 | 360° | 3,652 m @ 4.6° | Optic (`13.0°`, `gui 32003`) |
| `static_flak18_he` | 8.8 cm FlaK 18 (HE) | `88mm_flak_18_s`, `_u` | 13 (7) | 820 | 0.675 | 0.179688 | 10.0 | 13.2 | -3..85 | 360° | 3,779 m @ 4.4° | Optic (`24.5°`, `gui 100105`) |
| `static_flak18_ap` | 8.8 cm FlaK 18 (AP) | `88mm_flak_18_s`, `_u` | 13 (7) | 790 | 0.675 | 0.179688 | 10.0 | 15.0 | -3..85 | 360° | 3,651 m @ 4.6° | Optic (`24.5°`, `gui 100104`) |
| `static_spg9_frag` | SPG-9 73 mm (FRAG) | `deployable_spg9_sp` | 1 (1) | 316 | 1.550 | 0.000000 | 7.5 | 24.0 | -3..25 | 360° | 2,279 m @ 15.7° | Optic (`9.9°`, `gui 32101`) |
| `static_spg9_heat` | SPG-9 73 mm (HEAT) | `deployable_spg9_sp` | 1 (1) | 435 | 1.550 | 0.000000 | 7.5 | 16.0 | -3..25 | 360° | 3,196 m @ 11.3° | Optic (`9.9°`, `gui 32100`) |

### Anti-Aircraft & Quad Autocannons

| Weapon ID | Display Name | Templates | Spawns (Maps) | `v` (m/s) | `g_mod` | `k` (`/s`) | `TTL` (s) | Splash (m) | Elev (°) | Traverse | Max Flat Range | Sight / Vert FOV |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | ---: | --- | --- | ---: | --- |
| `static_zpu4` | ZPU-4 Quad 14.5 mm | `zpu4`, `zpu4_atc` | 228 (35) | 1000 | 0.950 | 0.312500 | 4.0 | 4.0 | -12..88 | 360° | 2,276 m @ 1.9° | Optic (`24.5°`, `gui 3820`) |
| `static_zu232` | ZU-23-2 Twin 23 mm | `zu232` | 63 (11) | 970 | 0.775 | 0.375000 | 4.0 | 7.0 | -3..50 | 360° | 2,008 m @ 1.7° | Optic (`24.5°`, `gui 3820`) |
| `static_zu232_mounted` | ZU-23-2 Mounted (±140°) | `zu232_mounted` | 2 (1) | 970 | 0.775 | 0.375000 | 4.0 | 7.0 | -10..50 | **±140°** | 2,008 m @ 1.7° | Optic (`24.5°`, `gui 3820`) |
| `static_flakvierling38` | 2 cm Flakvierling 38 Quad | `2cm_flakvierling_38` | 55 (8) | 900 | 0.775 | 0.375000 | 4.0 | 6.0 | -10..63 | 360° | 1,855 m @ 1.8° | Optic (`38.0°`, `gui 3820`) |
| `static_flak38` | 2 cm FlaK 38 | `2cm_flak38` | 5 (2) | 900 | 0.775 | 0.375000 | 4.0 | 6.0 | -5..85 | 360° | 1,855 m @ 1.8° | Optic (`38.0°`, `gui 3820`) |
| `static_m1939_37mm` | 37 mm M1939 (61-K) | `37mm_m1939` | 7 (2) | 880 | 0.675 | 0.132812 | 4.0 | 3.0 | -5..75 | 360° | 2,665 m @ 1.4° | Optic (`38.0°`, `gui 100300`) |
| `static_m167_vads` | M167 VADS 20 mm | `aa_m167` | 27 (6) | 1050 | 0.775 | 0.375000 | 4.0 | 6.0 | -17..40 | 360° | 2,149 m @ 1.5° | Optic (`38.0°`, `gui 3820`) |
| `static_rh202` | Rh 202 20 mm AA | `aaa_rh202`, `_atc` | 4 (1) | 1050 | 0.775 | 0.375000 | 4.0 | 6.0 | -5..83.5 | 360° | 2,156 m @ 1.5° | Optic (`25.5°`, `gui 3820`) |
| `static_m51_quad50` | M51 Quad .50 cal | `us_m51` | 12 (3) | 800 | 0.66667 | 0.312500 | 4.0 | 3.0 | -20..75 | 360° | 1,802 m @ 1.6° | Optic (`38.0°`, `gui 3820`) |

### Static HMGs, Bunker MGs & Mapped Existing Static ATGMs / Mortars

| Weapon ID | Display Name | Templates | Spawns (Maps) | `v` (m/s) | `g_mod` | `k` (`/s`) | `TTL` (s) | Elev (°) | Traverse | Max Flat Range |
| --- | --- | --- | --- | ---: | ---: | ---: | ---: | --- | --- | ---: |
| `static_dshk` | DShK 12.7 mm Tripod | `deployable_dshk_sp` | 1 (1) | 860 | 0.66667 | 0.312500 | 4.0 | -34.5..70.5 | 360° | 1,948 m |
| `static_type85_hmg` | Type 85 12.7 mm (±50°) | `fixed_50cal_tripod_ch` | 6 (1) | 840 | 0.66667 | 0.312500 | 4.0 | -10..10 | **±50°** | 1,913 m |
| `static_mg42_bunker` | MG 42 Bunker (±50°) | `deployable_mg42_sp`, `ww2ger_bipod`, `mg34_bipod` | 41 (6) | 755 | 1.000 | 0.447813 | 6.0 | -20..20 | **±50°** | 1,565 m |
| `static_m1919_bunker` | M1919A6 Bunker (±50°) | `deployable_m1919a6_sp`, `ww2usa_bipod` | 33 (2) | 850 | 1.000 | 0.447813 | 6.0 | -20..20 | **±50°** | 1,763 m |
| `static_gpmg_bunker` | Static GPMG/HMG (±50°) | `*_bipod` (`us`, `gb`, `ru`, `ger`, `mec`, `insrg`, `ch`, `pl`, `bipod_gpmg_pkm`) | 234 (19) | 825 | 1.000 | 0.447813 | 6.0 | -20..20 | **±50°** | 1,685 m |
| `atgm_tow` *(existing)* | BGM-71 TOW Static | `ats_tow`, `ats_tow_ndl` | 36 (8) | 75→296 | 0 | 0 | 10.0 | -20..30 | 360° | 2,716 m |
| `atgm_milan` *(existing)* | MILAN Static | `mec_ats_milan`, `_ndl` | 132 (16) | 75→150 | 0 | 0 | 20.0 | -23..23 | 360° | 2,972 m |
| `atgm_hj8` *(existing)* | HJ-8 Static | `ats_hj8`, `ats_hj8_ndl` | 51 (10) | 75→220 | 0 | 0 | 10.0 | -12.5..13 | 360° | 2,095 m |
| `mortar_m252` *(existing)* | Static M252 Mortar | `stationary_m252`, `deployable_mortar_m252_sp` | 7 (2) | 148.64 | 1.0 | 0 | 60.0 | 45..88.4 | 360° | 1,500 m |
