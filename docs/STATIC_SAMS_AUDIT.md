# PR:BF2 v1.9.0.1 Static SAM, Naval & Nested ATC Emplacements Audit

Exhaustive recursive audit of local PR:BF2 v1.9.0.1 archives (`objects_weapons_server.zip`, `objects_vehicles_server.zip`, `objects_common_server.zip`, `objects_statics_server.zip`, `common_server.zip`, `menu_server.zip`, all **84 playable maps** in `mods/pr/levels/*/server.zip`, all per-map `Levels/*/objects_server.zip`, and `PRBF2_w32ded.exe` server physics), plus `the_falklands` documented separately (not packed per `AGENTS.md`).

---

## 1. Key Findings: Why Carrier Turrets & Island SAMs Were Missed Earlier

1. **Nested parent-child ATC templates (not top-level `ObjectSpawner`s):**
   - **British Carrier (`gb_carrier_illustrious` on `operation_soul_rebel`, 4 layers):** Spawns the carrier command post `PlayerControlObject`, which attaches **2× dual-weapon defence turrets** via `ObjectTemplate.addTemplate`:
     - `wasp_defence_front_atc` at local `(-32.294, +3.044, +11.343)`, rot `0/0/0`
     - `wasp_defence_back_atc` at local `(+129.200, -5.882, -2.436)`, rot `180/0/0`
     - *Naming note:* There is **no** template named `"Sea Dart"` or `"GWS-30"` anywhere in PR:BF2 v1.9.0.1. Although HMS Illustrious carried GWS-30 Sea Dart in real life, PR:BF2's `gb_carrier_illustrious` (and `gb_carrier_invincible` on `the_falklands`) mounts BF2's `wasp_defence_*_atc` turrets, each armed with **Phalanx CIWS 20 mm** (`aas_phalanx`, unlimited ammo) and **RIM-7 Sea Sparrow** (`aas_seasparrow`, firing `igla_9k38`, unlimited ammo, 8-round launcher). Standalone `wasp_defence_front` / `wasp_defence_back` also spawn on `test_airfield` (4 layers).
   - **Russian Cuba Island ATC (`ru_atc_cuba` on `operation_soul_rebel`, 4 layers):** Defined inside the **per-map archive** `Levels/operation_soul_rebel/objects_server.zip` (mounted by `serverarchives.con`), NOT in `mods/pr/content/`. It attaches **7 playable weapons** across the northern island:
     - **3× `sam_sa3_atc`** + **1× `sam_sa3_atc_alt1`** ("SA-3 Goa", all firing `sa3_missile` with **unlimited ammo** `nrOfMags = -1`, `60 m` blast radius, `1,000` explosion damage)
     - **3× `zpu4_atc`** (ZPU-4 Quad 14.5 mm — already in `weapons.toml`, previously invisible on `operation_soul_rebel` because it was a child of `ru_atc_cuba`)
2. **Previously excluded ground-capable statics across the 84 playable maps:**
   - **`deployable_spike_sp` ("Spike LR" SACLOS ATGM):** Spawned on `road_to_damascus` (5 layers, 5 pins) and buildable by `pl` / `nl` (`TOW_TEMPLATES`). Previously omitted from `ATGMS` in `extract.py` and `dod.rs`.
   - **`igla_djigit` ("Igla Djigit"):** Spawned on **15 playable maps** (56 layers, 176 pins). Fires `igla_9k38` (`TSHeatSeeking` + `missile_gravity_force`), 5 mags × 2 missiles.
   - **`usaas_stinger` ("Stinger"):** Spawned on **8 playable maps** (43 layers, 78 pins). Fires `stinger_missile` (`TSHeatSeeking` + `missile_gravity_force`), 5 mags × 2 missiles.

---

## 2. Verified Refractor 2 Powered-Missile & `ForceObject` Physics (`PRBF2_w32ded.exe`)

Direct disassembly of the local PR:BF2 dedicated server binary (`PRBF2_w32ded.exe`, SHA-256 `b210f668...`) establishes the exact tick-by-tick ODE for powered missiles carrying `ForceObject` (`missile_gravity_force`):

1. **Velocity-aligned nose (`GenericProjectile::update` @ `0x5b278f–0x5b28cc`):**
   - When `|v|² > 0.025` (`|v| > 0.158 m/s`), the projectile's local forward vector $\hat{f}$ aligns with $\mathbf{v} / |\mathbf{v}|$ each tick (`dt = 1/30 s`). While `|v| <= 0.158 m/s` (e.g. `v0 = 0` at launch), $\hat{f}$ remains at the barrel launch elevation $\theta_0$.
2. **Motor thrust (`GenericProjectile::update` @ `0x5b28d2–0x5b29a6` & `startDelay` @ `0x5b217f–0x5b21b5`):**
   - After `t >= startDelay` (`0.0 s` on `sa3_missile`, `0.15 s` on `igla_9k38`, `0.225 s` on `stinger_missile`), while $\mathbf{v} \cdot \hat{f} < v_{\max}$, the projectile sets `PointPhysicsNode` acceleration (`[+0x2c..+0x34]` via `vtable[+0x74]`) to $\mathbf{a}_{\text{thrust}} = a_{\text{fwd}} \hat{f}$.
3. **`missile_gravity_force` (`ForceObject::update` @ `0x60c2c0–0x60c561` & `PointPhysicsNode::addForce` @ `0x69f500`):**
   - All three dumb-fireable SAM projectiles (`sa3_missile`, `igla_9k38`, `stinger_missile`) set `gravityModifier = 0` and attach `ForceObject missile_gravity_force` (`constantForce = 20`, `startDelay = 0.3`, `setRotation = 0/90/0`).
   - Crucially, `PointPhysicsNode` stores **acceleration** (not force) in `[+0x2c..+0x34]`, and `PointPhysicsNode::integrate` (`0x6a7e10`) integrates $\mathbf{v}_{n+1} = \mathbf{v}_n + \mathbf{a}\,dt$ **without dividing by `mass`**.
   - Therefore `constantForce = 20` applies a **$20.0\text{ m/s}^2$ acceleration** regardless of projectile mass (`mass = 953` on `sa3_missile` vs `mass = 10` on `igla_9k38`/`stinger_missile`), along `ForceObject`'s local `+Z` rotated `0/+90/0` (missile local `-Y`, i.e., **perpendicular downward from the flight path**: $\hat{n}_\perp = (\sin\gamma,\; -\cos\gamma)$).
4. **Air drag & trapezoidal integration (`PointPhysicsNode::addDrag` @ `0x6a7d30`, `integrate` @ `0x6a7e10`):**
   - Drag adds $-\frac{\pi \cdot 0.01 \cdot \text{drag}}{\text{mass}} \mathbf{v} \approx -\frac{\text{drag}}{32 \cdot \text{mass}} \mathbf{v}$ (matching our codebase's `k = drag / (32 * mass)` within 0.5%).
   - Position integrates trapezoidally at 30 Hz: $\mathbf{x}_{n+1} = \mathbf{x}_n + \frac{1}{2}(\mathbf{v}_n + \mathbf{v}_{n+1})\,dt$.
5. **Why dumb-fired SAMs act like long-range indirect artillery:**
   - `TSHeatSeeking` on `MultiFireArmTargetComp` does **not** prevent firing without a heat lock; when dumb-fired, `SeekClosestTargetComp` applies no steering, so thrust pushes the missile along its curving velocity vector while `missile_gravity_force` continuously pitches the flight path downward at $\dot\gamma = -20 / |\mathbf{v}|$.
   - Resulting flat-ground envelopes (verified by exact 30 Hz integration):
     - **SA-3 Goa (`sa3_missile`, `0°..45°`):** `10° → 1,359 m` (TOF `3.5 s`, apex `22 m`), `12° → 2,958 m` (TOF `5.2 s`, apex `49 m`), `15° → 7,773 m` (TOF `9.6 s`, apex `156 m`), max `~10,477 m` right at the `12 s` TTL cliff (`~16.3°`). Reaches every capture point on `operation_soul_rebel` (`1,442–3,602 m`).
     - **RIM-7 Sea Sparrow (`aas_seasparrow` / `igla_9k38`, `v0 = 0`, `-10°..70°`):** `10° → 299 m`, `15° → 1,894 m` (TOF `4.7 s`, apex `35 m`), `20° → 4,841 m` (TOF `9.6 s`, apex `171 m`), max `~5,084 m` right at the `10 s` TTL cliff (`~20.3°`). Reaches the entire `operation_soul_rebel` island from HMS Illustrious (`1,500–3,952 m`).
     - **Igla Djigit (`igla_9k38`, `v0 = 35`, `-15°..65°`):** `10° → 1,281 m`, `15° → 4,085 m` (TOF `8.2 s`, apex `125 m`).
     - **Stinger (`stinger_missile`, `v0 = 35`, `-15°..65°`):** `10° → 813 m`, `15° → 3,889 m` (TOF `7.2 s`, apex `90 m`).

---

## 3. Verified `MaterialManager` Ground-Damage Matrix (`common_server.zip`)

| Attack Material | Weapons | Raw Splash Dmg / Radius | `24` Infantry | `134` Car / Truck | `26` Light Armor | `27` APC/IFV | `116` FOB Radio | `151` FOB Bunker | `197` Supply Crate |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| **`53` `Missile_antiair_light`** | `sa3_missile` | `1000` / `60 m` | `0.125` (**125 dmg**) | `0.55` (**550**) | `0.50` (**500**) | `0.20` (200) | `0.50` (**500**) | `0.20` (200) | `0.725` (**725**) |
| **`53` `Missile_antiair_light`** | `igla_9k38` | `660` / `35 m` | `0.125` (**82.5**) | `0.55` (363) | `0.50` (330) | `0.20` (132) | `0.50` (330) | `0.20` (132) | `0.725` (479) |
| **`53` `Missile_antiair_light`** | `stinger_missile` | `675` / `35 m` | `0.125` (**84.4**) | `0.55` (371) | `0.50` (338) | `0.20` (135) | `0.50` (338) | `0.20` (135) | `0.725` (489) |
| **`3708` `PR_SHELL_20mmAA`** | `aas_phalanx` (`aaa_20x102_r`) | `40` splash (`85` dir) / `6 m` | `0.80` (**32/68**) | `0.90` | `0.70` | `0.25` | `1.79` | `0.50` | `0.725` |
| **`70` `Explosion_blastwave`** | `ger_at_spike` | `1000` / `12 m` | `0.40` (**400**) | `0.60` (600) | `0.60` (600) | `0.40` (400) | `0.00` (0) | `1.00` (**1000**) | `0.725` (725) |

All five projectiles inflict substantial, game-verified ground damage.

---

## 4. Verified Parent-Child World Coordinate & Yaw Composition

In BF2's left-handed world frame (`+X` East, `+Y` Up, `+Z` North; yaw `0°` = North, `+90°` = East), rotating a child local offset `(lx, ly, lz)` and local yaw `child_yaw` by parent world position `(px, py, pz)` and parent yaw `ψ = parent_yaw` (radians) yields:

```text
wx = px + lx * cos(ψ) + lz * sin(ψ)
wy = py + ly
wz = pz - lx * sin(ψ) + lz * cos(ψ)
world_yaw = (parent_yaw + child_yaw) mod 360
```

**Ground-truth verification:**
- `gb_carrier_illustrious` (`operation_soul_rebel` AAS 64, parent `(1488.090, 29.230, -1696.425)`, `yaw = -26.0°`):
  - Hull check (`lx = ±88.1`): matches `StaticObjects.con` `gb_carrier_invincible_back` `(1567.263, -1657.791)` and `_front` `(1408.923, -1735.054)` to **0.01 m**.
  - `wasp_defence_back_atc` -> `(1605.3, 23.3, -1642.0)`, yaw `154.0°`
  - `wasp_defence_front_atc` -> `(1454.1, 32.3, -1700.4)`, yaw `334.0°`
- `ru_atc_cuba` (`operation_soul_rebel` AAS 64, parent `(76.000, 8.000, 1912.010)`, `yaw = 0.0°`):
  - Matches all 7 mapper reference positions in `ru_atc_cuba.tweak`'s `beginrem` block (`SA-3 #1 (-40, 8.1, 1958.0)`, `SA-3 #2 (-440, 8.1, 1972.0)`, `SA-3 #3 (522, 8.1, 1996.0)`, `SA-3 alt1 (-84, 14.5, 1555.0)`, `ZPU-4 #1 (-322, 11.2, 1530.0)`, `ZPU-4 #2 (68, 21.8, 1911.0)`, `ZPU-4 #3 (1029, 44.8, 1729.0)`).

---

## 5. Classified Inventory of Newly Audited Static / Naval / SAM Systems

### A. Included — Powered Ballistic Indirect ("Mortar-Style" Dumb-Fire SAMs)

| Weapon ID | Display Name | Templates | Spawns (84 Maps) | Guidance | `v0` / `a` / `vmax` (m/s) | `k` (`/s`) | `ForceObject` | `TTL` | Ammo | Splash | Elev (°) | Traverse | Sight / vFOV |
| --- | --- | --- | --- | --- | --- | ---: | --- | ---: | --- | ---: | --- | --- | --- |
| `static_sa3_goa` | SA-3 Goa SAM (Dumb-fire) | `sam_sa3_atc`, `sam_sa3_atc_alt1`, `sam_sa3`, `sam_sa3_alt1` | **16 pins** (4 layers, `operation_soul_rebel`) | `TSHeatSeeking` (dumb-fireable) | `0` / `220` / `1100` (`d=0s`) | `0.000098` | `20 m/s²` (`0.3s`) | `12 s` | **∞** (`4/mag`) | **60 m** | `0..45` | 360° | Optic (`8.9°`, `gui 43400`) |
| `static_seasparrow` | RIM-7 Sea Sparrow (Dumb-fire) | `wasp_defence_front_atc`, `wasp_defence_back_atc`, `wasp_defence_front`, `wasp_defence_back` | **16 pins** (8 layers: `operation_soul_rebel`, `test_airfield`) | `TSHeatSeeking` (dumb-fireable) | `0` / `220` / `600` (`d=0.15s`) | `0.003125` | `20 m/s²` (`0.3s`) | `10 s` | **∞** (`8/mag`) | **35 m** | `-10..70` | 360° | Optic (`8.9°`, `gui 43101`) |
| `static_igla_djigit` | Igla Djigit SAM (Dumb-fire) | `igla_djigit`, `igla_djigit_atc` | **176 pins** (56 layers, 15 maps) | `TSHeatSeeking` (dumb-fireable) | `35` / `220` / `600` (`d=0.15s`) | `0.003125` | `20 m/s²` (`0.3s`) | `10 s` | `5×2` | **35 m** | `-15..65` | 360° | Optic (`38.0°`, `gui 31301`) |
| `static_stinger` | FIM-92 Stinger AA (Dumb-fire) | `usaas_stinger` | **78 pins** (43 layers, 8 maps) | `TSHeatSeeking` (dumb-fireable) | `35` / `220` / `700` (`d=0.225s`) | `0.003125` | `20 m/s²` (`0.3s`) | `10 s` | `5×2` | **35 m** | `-15..65` | 360° | Optic (`38.0°`, `gui 31101`) |

### B. Included — Naval Ballistic Autocannon & Static SACLOS ATGM

| Weapon ID | Display Name | Templates | Spawns (84 Maps) | Mode | Physics | `TTL` | Ammo | Splash | Elev (°) | Traverse | Max Flat Range | Sight / vFOV |
| --- | --- | --- | --- | --- | --- | ---: | --- | ---: | --- | --- | ---: | --- |
| `static_phalanx_ciws` | Phalanx CIWS 20 mm | `wasp_defence_front_atc`, `wasp_defence_back_atc`, `wasp_defence_front`, `wasp_defence_back` | **16 pins** (paired with `static_seasparrow` on `operation_soul_rebel` & `test_airfield`) | Ballistic Direct / Shallow-Arc | `v=1100`, `g_mod=0.775`, `k=0.375` | `4.0 s` | **∞** (`775/mag`, 1800 RPM) | `6 m` | `-10..70` | 360° | `2,250 m` @ `1.5°` | Optic (`8.9°`, `gui 43101`, RF) |
| `atgm_spike` | Spike LR (SACLOS) | `deployable_spike_sp`, `deployable_spike` (`pl`/`nl`) | **5 pins** (5 layers, `road_to_damascus`) | CLOS / SACLOS Direct-LOS | `v0=10`, `a=50`, `vmax=180` (`d=0.3s`) | `15.0 s` | `2×1` | `12 m` | `-7..13` | 360° | `2,411 m` (slant) | Optic (`14.0°`, `gui 32500/32501`) |
| `static_zpu4` *(existing, newly nested)* | ZPU-4 Quad 14.5 mm | `zpu4_atc` (child of `ru_atc_cuba`) | **+12 pins** (4 layers, `operation_soul_rebel`) | Ballistic Direct / Shallow-Arc | `v=1000`, `g_mod=0.95`, `k=0.3125` | `4.0 s` | `12×600` | `4 m` | `-12..88` | 360° | `2,276 m` @ `1.9°` | Optic (`24.5°`, `gui 3820`) |

### C. Audited & Excluded (Non-Playable, Unspawned, or Excluded Map)

| Template(s) | Maps / Location | Reason for Exclusion |
| --- | --- | --- |
| `ru_ship_andreev_lpd_atc` (`ru_ak630_turret`, `ru_ak630m_2_duet_turret`) | `beirut`, `saaremaa`, `vadso_city` | Decorative `Bundle` meshes only — no `EntryPoint`, no `GenericFireArm` (ATC is UAV/camera only). |
| `ch_ship_type75_lpd_atc` (`ch_aa_fl_3000n`) | `ras_el_masri_2` | Decorative `Bundle` mesh only — no `EntryPoint`, no `GenericFireArm`. |
| `us_carrier_wasp*` (`us_carrier_wasp_atc`, `us_carrier_wasp_protection`) | 29 maps (`StaticObjects.con`) | Static hull / collision `SimpleObject`/`Bundle` meshes only — no playable turrets attached. |
| `cpname_*_frigate*` | `goose_green` (`gpm_cq/32`), `test_bootcamp` (`gpm_cnc/32`) | Empty `ObjectSpawner` templates with **no** `setObjectTemplate` line (spawn nothing). |
| `ger_105cm_lefh_18_howitzer` | `brecourt_assault`, `fields_of_kassel` | Destroyable `SimpleObject` objective prop — no `EntryPoint`, no `GenericFireArm`. |
| `ars_d30`, `lefh105`, `usart_lw155`, `usaa_m45quad`, `fraas_mistral` | `objects_weapons_server.zip` | **0 spawns** across all 84 playable maps. |
| `obj_staticvehicle_nanjing*`, `obj_staticvehicle_type98*` | `objects_statics_server.zip` | Destroyable objective props (50 cal cupola); not standard emplacements. |
| **`the_falklands` (excluded map):** `gb_carrier_invincible`, `arg_atc_argentina` (`sam_tigercat_atc`, `aaa_rh202_atc`, `igla_djigit_atc`), `sam_tigercat` | `the_falklands` only | Map is excluded from `maps.toml` / `packed_maps/` per `AGENTS.md` (play area > 8 km). `sam_tigercat` is `TSWireGuided` (CLOS, `seacat_missile`, `v0=0`, `a=200`, `vmax=300`, `TTL=12 s`, `50 m` splash, `800` dmg, `0°..65°`, max slant `~3,375 m`); if `the_falklands` is ever unpacked, `sam_tigercat` maps cleanly as `atgm`/CLOS and `gb_carrier_invincible` reuses identical `wasp_defence_*_atc` transforms. |
