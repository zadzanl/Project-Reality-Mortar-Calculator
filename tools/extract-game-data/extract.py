"""Generate data/weapons.toml, data/maps.toml, data/transports.toml, and data/helicopters.toml from a local PR:BF2 install.

Maintainer tool; end users never run it. Standard library only.

    python extract.py --game "C:/.../Project Reality BF2"
    python extract.py --game "..." --check-heightmaps
    python extract.py --game "..." --transports-only
    python extract.py --game "..." --helis-only

Physics used by the app (verified against the game's own tables, see
docs/GAME_DATA.md): gravity = 14.73 * gravityModifier, and linear drag
dv/dt = -drag / (32 * mass) * v.
"""

from __future__ import annotations

import argparse
import array
import collections
import gzip
import json
import math
import re
import sys
import zipfile
from pathlib import Path

sys.path.append(str(Path(__file__).resolve().parent))
import bf2  # noqa: E402
import heli_sim  # noqa: E402

ENGINE_GRAVITY = 14.73
REPO = Path(__file__).resolve().parents[2]

GRENADE = re.compile(r"40mm_hegrenade|riflegrenade_he|usrgl_m7_projectile|gergl_mod30")
VEHICLE_LAUNCHER = re.compile(r"40mm_mk19|30mm_ag30|technical_rocket_s5")

VEHICLE_NAMES = {
    "us_apc_aavp7a1": "AAVP-7A1 (Mk 19)",
    "us_apc_stryker_mk19": "Stryker ICV (Mk 19)",
    "gb_jep_landrover_gmg": "Land Rover GMG (L134A1)",
    "ger_jep_fennek_agl": "Fennek (40 mm GMG)",
    "boat_rib_agl_mk19": "RIB boat (Mk 19)",
    "civ_atm_technical_rocket": "Rocket technical (UB-32 57 mm)",
    "us_jep_hmmwv_mk19": "HMMWV (Mk 19)",
    "us_jep_hmmwv_uparmored_mk19": "HMMWV up-armoured (Mk 19)",
    "pl_jep_hmmwv_uparmored_mk19": "HMMWV up-armoured (Mk 19)",
    "mec_ifv_bmp2m": "BMP-2M (AG-30)",
    "ru_ifv_bmp2m": "BMP-2M (AG-30)",
}

# "us_ziptie_iron", "ger_para_sp", ... are the same army with other kit options.
VARIANT_SUFFIX = re.compile(r"(_(sp|night|vehicles|ziptie|iron|para))+$")
ERAS = [(r"^ww2", "WW2"), (r"^vn", "Vietnam"), (r"82$", "1982"), (r"90$", "1990s")]
CONDITION = re.compile(r'(?i)(if|elseif)\s+(\w+)\s*(==|!=)\s*"?([\w.]+)"?')

# Launcher families whose range-sight marks have no files of their own.
SIGHT_DONORS = {
    "insrgl_akmgl": "rurgl_ak47gl",
    "insrgl_ak74gl": "rurgl_ak74mgl",
    "idfrgl_menusarugl": "usrgl_m4ugl",
    "idfrgl_m4marsugl": "usrgl_m4ugl",
}

# Weapons whose sight files are copies from another launcher and do not
# describe their own projectile (checked: they disagree with the physics).
NO_SIGHT = re.compile(r"famas|k98")

MORTARS = {
    "deployable_mortar_m252": ("mortar_m252", "M252 81 mm mortar"),
    "deployable_mortar_pp87": ("mortar_pp87", "PP-87 82 mm mortar"),
    "deployable_mortar_2b141_podnos": ("mortar_2b14", "2B14-1 Podnos 82 mm mortar"),
    "deployable_mortar_m252_ins": ("mortar_insurgent", "Insurgent 81 mm mortar"),
}

# Ground/deployable SACLOS ATGMs (straight-line sight guidance; boost + cruise to TTL).
# (id, display name, projectile template, deployable roots)
ATGMS = [
    ("atgm_tow", "BGM-71 TOW (SACLOS)", "tow2_missile", ("deployable_tow",)),
    ("atgm_kornet", "9M133 Kornet (SACLOS)", "ru_at_9m133fm", ("deployable_kornet",)),
    ("atgm_milan", "MILAN (SACLOS)", "milan_missile", ("deployable_milan", "deployable_milan_mira")),
    ("atgm_hj8", "HJ-8 (SACLOS)", "ch_at_hj8", ("deployable_hj8",)),
    ("atgm_spike", "Spike LR (SACLOS)", "ger_at_spike", ("deployable_spike", "deployable_spike_sp")),
    ("atgm_konkurs", "9M113 Konkurs (Spandrel/BMP-2)", "at5_spandrel", ()),
    ("atgm_shturm", "9M114 Shturm-S (SACLOS)", "ru_at_9m114", ()),
    ("atgm_malyutka", "9M14 Malyutka (BMP-1)", "ru_at_9m14", ()),
    ("atgm_hj73c", "HJ-73C (PLA IFV)", "hj73c", ()),
]

# Map-spawned static emplacements verified across all 84 PR:BF2 v1.9.0.1 maps
# (docs/EMPLACEMENTS_AUDIT.md). Ballistics, elevation limits, and traverse arcs
# are extracted directly from the root `.con`/`.tweak` trees in `game.db`.
# (id, display name, root template, projectile match, spawned template aliases, ads_fov_deg)
STATIC_EMPLACEMENTS = [
    # Field guns, anti-tank guns & recoilless rifles (HE/FRAG + AP/HEAT pairs)
    ("static_zis3_he", "ZiS-3 76 mm (HE)", "zis3", "tnk_76_he", ("zis3", "zis3_sp"), 10.6),
    ("static_zis3_ap", "ZiS-3 76 mm (AP)", "zis3", "tnk_76_ap", ("zis3", "zis3_sp"), 10.6),
    ("static_pak40_he", "7.5 cm PaK 40 (HE)", "pak40", "tnk_ww2_75_he", ("pak40",), 13.1),
    ("static_pak40_ap", "7.5 cm PaK 40 (AP)", "pak40", "tnk_ww2_75_ap", ("pak40",), 13.1),
    ("static_pak36_he", "3.7 cm PaK 36 (HE)", "pak36", "ifv_37x249_he", ("pak36",), 19.2),
    ("static_pak36_ap", "3.7 cm PaK 36 (AP)", "pak36", "ifv_37x249_ap", ("pak36",), 19.2),
    ("static_m1937_he", "45 mm M1937 (HE)", "45mm_m1937", "tnk_ww2_45_he", ("45mm_m1937",), 15.5),
    ("static_m1937_ap", "45 mm M1937 (AP)", "45mm_m1937", "tnk_ww2_45_ap", ("45mm_m1937",), 15.5),
    ("static_us_m1_he", "76 mm M5 AT (HE)", "us_m1", "tnk_ww2_76_he", ("us_m1",), 13.0),
    ("static_us_m1_ap", "76 mm M5 AT (AP)", "us_m1", "tnk_ww2_76_ap", ("us_m1",), 13.0),
    ("static_flak18_he", "8.8 cm FlaK 18 (HE)", "88mm_flak_18_s", "aaa_ww2_88x571_he_g", ("88mm_flak_18_s", "88mm_flak_18_u"), 24.5),
    ("static_flak18_ap", "8.8 cm FlaK 18 (AP)", "88mm_flak_18_s", "aaa_ww2_88x571_ap_g", ("88mm_flak_18_s", "88mm_flak_18_u"), 24.5),
    ("static_spg9_frag", "SPG-9 73 mm (FRAG)", "deployable_spg9_sp", "spg-9_og-9_hef", ("deployable_spg9_sp",), 9.9),
    ("static_spg9_heat", "SPG-9 73 mm (HEAT)", "deployable_spg9_sp", "spg-9_pg-9_heat", ("deployable_spg9_sp",), 9.9),
    # Anti-aircraft & quad autocannons
    ("static_zpu4", "ZPU-4 Quad 14.5 mm", "zpu4", "aaa_57cal_g", ("zpu4", "zpu4_atc"), 24.5),
    ("static_zu232", "ZU-23-2 Twin 23 mm", "zu232", "aaa_23x152_g", ("zu232",), 24.5),
    ("static_zu232_mounted", "ZU-23-2 Mounted (±140°)", "zu232_mounted", "aaa_23x152_g", ("zu232_mounted",), 24.5),
    ("static_flakvierling38", "2 cm Flakvierling 38 Quad", "2cm_flakvierling_38", "aaa_20x138", ("2cm_flakvierling_38",), 38.0),
    ("static_flak38", "2 cm FlaK 38", "2cm_flak38", "aaa_20x138", ("2cm_flak38",), 38.0),
    ("static_m1939_37mm", "37 mm M1939 (61-K)", "37mm_m1939", "aaa_ww2_37x252_he_g", ("37mm_m1939",), 38.0),
    ("static_m167_vads", "M167 VADS 20 mm", "aa_m167", "aaa_20x102_r", ("aa_m167",), 38.0),
    ("static_rh202", "Rh 202 20 mm AA", "aaa_rh202", "aaa_20x139_g", ("aaa_rh202", "aaa_rh202_atc"), 25.5),
    ("static_m51_quad50", "M51 Quad .50 cal", "us_m51", "50cal_r", ("us_m51",), 38.0),
    # Shipboard CIWS/SAM turrets & dumb-fireable static SAMs (docs/STATIC_SAMS_AUDIT.md)
    (
        "static_seasparrow",
        "RIM-7 Sea Sparrow (Dumb-fire)",
        "wasp_defence_back_atc",
        "igla_9k38",
        ("wasp_defence_front_atc", "wasp_defence_back_atc", "wasp_defence_front", "wasp_defence_back"),
        8.9,
    ),
    (
        "static_phalanx_ciws",
        "Phalanx CIWS 20 mm",
        "wasp_defence_back_atc",
        "aaa_20x102_r",
        ("wasp_defence_front_atc", "wasp_defence_back_atc", "wasp_defence_front", "wasp_defence_back"),
        8.9,
    ),
    (
        "static_sa3_goa",
        "SA-3 Goa SAM (Dumb-fire)",
        "sam_sa3_atc",
        "sa3_missile",
        ("sam_sa3_atc", "sam_sa3_atc_alt1", "sam_sa3", "sam_sa3_alt1"),
        8.9,
    ),
    (
        "static_igla_djigit",
        "Igla Djigit SAM (Dumb-fire)",
        "igla_djigit",
        "igla_9k38",
        ("igla_djigit", "igla_djigit_atc"),
        38.0,
    ),
    (
        "static_stinger",
        "FIM-92 Stinger AA (Dumb-fire)",
        "usaas_stinger",
        "stinger_missile",
        ("usaas_stinger",),
        38.0,
    ),
    # Static HMGs & bunker machine guns
    ("static_dshk", "DShK 12.7 mm Tripod", "deployable_dshk_sp", "50cal_g", ("deployable_dshk_sp",), 38.0),
    ("static_type85_hmg", "Type 85 12.7 mm (±50°)", "fixed_50cal_tripod_ch", "50cal_g", ("fixed_50cal_tripod_ch",), 38.0),
    ("static_mg42_bunker", "MG 42 Bunker (±50°)", "deployable_mg42_sp", "", ("deployable_mg42_sp", "ww2ger_bipod", "mg34_bipod"), 38.0),
    ("static_m1919_bunker", "M1919A6 Bunker (±50°)", "deployable_m1919a6_sp", "", ("deployable_m1919a6_sp", "ww2usa_bipod"), 38.0),
    (
        "static_gpmg_bunker",
        "Static GPMG/HMG (±50°)",
        "ru_bipod",
        "",
        ("us_bipod", "gb_bipod", "ru_bipod", "ger_bipod", "mec_bipod", "insrg_bipod", "ch_bipod", "pl_bipod", "bipod_gpmg_pkm"),
        38.0,
    ),
]


class Game:
    def __init__(self, root: Path):
        self.mod = root / "mods" / "pr"
        content = self.mod / "content"
        if not content.is_dir():
            raise SystemExit(f"not a PR install: {content} is missing")
        self.fs = bf2.VirtualFs(content)
        self.db = bf2.TemplateDb(self.fs)
        self.db.load_all()
        self.content = content
        self.version = self._version()

    def _version(self) -> str:
        text = (self.mod / "mod.desc").read_text(encoding="latin-1")
        match = re.search(r"<version>\s*([\d.]+)", text)
        return match.group(1) if match else "unknown"

    def python_config(self) -> str:
        return (self.mod / "python" / "game" / "realityconfig_local.py").read_text(encoding="latin-1")


def config_dict(source: str, key: str) -> str:
    start = source.index(f"C['{key}'] = {{")
    return source[start : source.index("\n}", start)]


def faction_names(source: str) -> dict[str, str]:
    block = config_dict(source, "TEAM_NAME")
    names = {k: v.removeprefix("The ").strip() for k, v in re.findall(r'"(\w+)":\s*"([^"]+)"', block)}
    shared = collections.Counter(names.values())
    for code, name in names.items():
        era = next((label for test, label in ERAS if re.search(test, code)), None)
        if era and shared[name] > 1:
            names[code] = f"{name} ({era})"
    return names


def mortar_factions(source: str) -> dict[str, set[str]]:
    result = collections.defaultdict(set)
    for faction, templates in re.findall(r"'(\w+)':\s*\[([^\]]*)\]", config_dict(source, "MORTAR_TEMPLATES")):
        for template in re.findall(r"'(\w+)'", templates):
            result[template].add(faction)
    return result


def tow_factions(source: str) -> dict[str, set[str]]:
    result = collections.defaultdict(set)
    for faction, templates in re.findall(r"'(\w+)':\s*\[([^\]]*)\]", config_dict(source, "TOW_TEMPLATES")):
        for template in re.findall(r"'(\w+)'", templates):
            result[template].add(faction)
    return result


def projectile_of(game: Game, gun: bf2.Template) -> bf2.Template | None:
    return game.db.get(gun.props.get("projectiletemplate", "") or "-")


def ballistics(game: Game, gun: bf2.Template, projectile: bf2.Template) -> dict:
    mass = projectile.number("mass", 1.0)
    zoom = gun.number("deviation.devmodzoom", 1.0)
    data = {
        "velocity": gun.number("velocity", 0.0),
        "gravity_modifier": projectile.number("gravitymodifier", 1.0),
        "drag": round(projectile.number("drag", 0.0) / (32.0 * mass), 6),
        "ttl_s": projectile.number("timetolive", 60.0),
        "splash_m": projectile.number("detonation.explosionradius", 0.0),
        "dispersion_deg": round(gun.number("deviation.mindev", 0.0) * zoom, 4),
    }
    accel = projectile.number("acceleration", 0.0)
    if accel > 0.0:
        data["acceleration"] = accel
        data["max_speed"] = projectile.number("maxspeed", data["velocity"])
        delay = projectile.number("startdelay", 0.0)
        if delay > 0.0:
            data["motor_delay_s"] = delay
    for child_name, inst in projectile.children:
        child = game.db.get(child_name)
        if child and child.kind.lower() == "forceobject":
            # Only extract perpendicular downward forces (rot pitch ~= +90 deg, e.g. missile_gravity_force).
            rot_parts = (inst.get("setrotation") or "0/0/0").split("/")
            pitch = float(rot_parts[1]) if len(rot_parts) > 1 else 0.0
            cf = child.number("constantforce", 0.0)
            if abs(pitch - 90.0) < 1.0 and cf > 0.0:
                data["perp_accel"] = cf
                pdelay = child.number("startdelay", 0.0)
                if pdelay > 0.0:
                    data["perp_delay_s"] = pdelay
                break
    return data


def pitch_limits(gun: bf2.Template, ancestors: tuple) -> tuple[float, float]:
    """Return (min, max) elevation in degrees from the mount hierarchy.

    Refractor pitch is negative-up; instance rotations offset the joint limits.
    """

    def pitch(value: str | None) -> float:
        parts = (value or "").split("/")
        try:
            return float(parts[1])
        except (IndexError, ValueError):
            return 0.0  # unresolved script variables such as v_fcsMin

    offset = sum(pitch(instance.get("setrotation")) for _, instance in ancestors)
    nodes = [template for template, _ in ancestors] + [gun]
    low = sum(pitch(n.props.get("setminrotation")) for n in nodes)
    high = sum(pitch(n.props.get("setmaxrotation")) for n in nodes)
    return round(-(offset + high), 2), round(-(offset + low), 2)


# ---------------------------------------------------------------- levels


def base_faction(name: str) -> str:
    return VARIANT_SUFFIX.sub("", name.lower())


def _bf2_active_lines(source: str):
    """Yield stripped BF2 script lines outside `beginrem`/`endrem` and `rem` comments."""
    in_rem = False
    for raw in source.splitlines():
        trimmed = raw.strip()
        if not trimmed:
            continue
        head = trimmed.split(None, 1)[0].lower()
        if in_rem:
            if head == "endrem":
                in_rem = False
            continue
        if head == "beginrem":
            in_rem = True
            continue
        if head == "rem":
            continue
        yield trimmed


def layer_factions(read, names, mode: str, layer: str) -> dict[str, str]:
    """Evaluate a map's init.con for one layer: which faction each team plays."""
    values = {"v_arg1": "host", "v_mode": mode, "v_layer": layer}
    teams: dict[str, str] = {}

    def run(script: str, depth: int) -> None:
        open_blocks: list[list[bool]] = []  # [active, some branch already matched]
        for line in _bf2_active_lines(read(script)):
            condition = CONDITION.match(line)
            if condition:
                keyword, variable, operator, value = condition.groups()
                truth = (values.get(variable.lower(), "").lower() == value.lower()) == (operator == "==")
                if keyword.lower() == "if":
                    open_blocks.append([truth, truth])
                elif open_blocks:
                    done = open_blocks[-1][1]
                    open_blocks[-1] = [truth and not done, truth or done]
            elif line.lower() == "else" and open_blocks:
                open_blocks[-1] = [not open_blocks[-1][1], True]
            elif line.lower() == "endif" and open_blocks:
                open_blocks.pop()
            elif all(active for active, _ in open_blocks):
                faction = re.match(r'(?i)(?:run|include)\s+\S*faction_init\.con\s+(\d)\s+"?(\w+)', line)
                if faction:
                    teams[faction[1]] = base_faction(faction[2])
                    continue
                child = re.match(r'(?i)(?:run|include)\s+"?(init\w*\.con)"?', line)
                if child and depth < 3 and child[1].lower() in names:
                    run(child[1].lower(), depth + 1)

    run("init.con", 0)
    return teams


def _read_con_expanded(text_fn, names: dict[str, str], path: str, depth: int = 0) -> str:
    content = text_fn(path)
    base_dir = path.rsplit("/", 1)[0] if "/" in path else ""
    out: list[str] = []
    for trimmed in _bf2_active_lines(content):
        out.append(trimmed)
        if depth >= 3:
            continue
        inc = re.match(r'(?i)(?:run|include)\s+"?([^"\s]+\.con)"?', trimmed)
        if inc:
            target = inc.group(1).lower().replace("\\", "/")
            rel = f"{base_dir}/{target}" if base_dir else target
            child = rel if rel in names else (target.lstrip("/") if target.lstrip("/") in names else None)
            if child and child != path:
                out.append(_read_con_expanded(text_fn, names, child, depth + 1))
    return "\n".join(out)


def read_levels(game: Game) -> dict[str, dict]:
    levels = {}
    for folder in sorted((game.mod / "levels").iterdir()):
        archive_path = folder / "server.zip"
        # the_falklands is excluded on purpose (non-standard play area, see AGENTS.md).
        if not archive_path.is_file() or folder.name.lower() == "the_falklands":
            continue
        with zipfile.ZipFile(archive_path) as archive:
            names = {n.lower(): n for n in archive.namelist()}
            text = lambda n: bf2.read_zip_entry_capped(archive, names[n]).decode("latin-1")  # noqa: E731
            factions: set[str] = set()
            spawns: set[tuple[str, str]] = set()  # (faction, vehicle template)
            for name in names:
                layer = re.match(r"gamemodes/(\w+)/(\d+)/gameplayobjects\.con$", name)
                if not layer or "gungame" in layer[1]:
                    continue
                teams = layer_factions(text, names, layer[1], layer[2])
                factions |= set(teams.values())
                expanded = _read_con_expanded(text, names, name)
                for team, template in re.findall(
                    r"(?im)^\s*ObjectTemplate\.setObjectTemplate\s+(\d)\s+(\S+)", expanded
                ):
                    if team in teams:
                        spawns.add((teams[team], template.lower()))
            heightdata = text("heightdata.con")
            primary_block = re.search(
                r"(?is)heightmapcluster\.addheightmap\s+heightmapprimary\b(.*?)(?=heightmapcluster\.addheightmap|\Z)",
                heightdata,
            )
            scale_src = primary_block.group(1) if primary_block else heightdata
            scale_match = re.search(r"(?i)setScale\s+([\d.]+)/([\d.]+)/", scale_src)
            if not scale_match:
                scale_match = re.search(r"(?i)setScale\s+([\d.]+)/([\d.]+)/", heightdata)
            scale_x, scale_y = map(float, scale_match.groups())
            raw_heights = bf2.read_zip_entry_capped(archive, names["heightmapprimary.raw"])
            if len(raw_heights) % 2 != 0:
                raise ValueError(f"{folder.name}: odd byte length in heightmapprimary.raw")
            samples = array.array("H")
            samples.frombytes(raw_heights)
            if sys.byteorder != "little":
                samples.byteswap()
            resolution = math.isqrt(len(samples))
            water = None
            if "water.con" in names or "terrain.con" in names:
                for candidate in ("water.con", "terrain.con", "init.con", "heightdata.con"):
                    if candidate not in names:
                        continue
                    found = re.search(r"(?i)waterlevel\s+(-?[\d.]+)", text(candidate))
                    if found:
                        water = float(found.group(1))
                        break
        levels[folder.name.lower()] = {
            "size": int(round((resolution - 1) * scale_x)),
            "height_scale": round(65535 * scale_y, 4),
            "resolution": resolution,
            "water_level": water,
            "factions": factions,
            "spawns": spawns,
            "samples": samples,
        }
    return levels


# ---------------------------------------------------------------- weapons


def pitch_speed(gun: bf2.Template, ancestors: tuple) -> float | None:
    """Return pitch maxSpeed (deg/s) from the gun's pitch RotationalBundle."""
    for template, _ in reversed(ancestors):
        val = template.props.get("setmaxspeed")
        if not val:
            continue
        parts = val.split("/")
        try:
            spd = abs(float(parts[1]))
        except (IndexError, ValueError):
            continue
        if spd > 1.0:
            return round(spd, 2)
    return None


def vehicle_sight_meta(game: Game, gun: bf2.Template, projectile: bf2.Template, ancestors: tuple) -> dict:
    """Derive sight_mode, ADS vertical FOV, discrete zeroing, and pitch speed from .tweak data."""
    if "rocket" in projectile.name:
        return {
            "sight_mode": "pod_timed",
            "ads_fov_deg": 38.0,
            "pitch_deg_per_sec": pitch_speed(gun, ancestors) or 5.0,
        }
    if gun.props.get("hasironfcs") == "1":
        return {
            "sight_mode": "ladder_zero",
            "ads_fov_deg": 38.0,
            "zero_min_m": 100,
            "zero_max_m": 1500,
            "zero_step_m": 100,
            "zero_default_m": 300,
        }
    # 2D vehicle optic HUD (Stryker, BMP-2M, Fennek, AAVP-7A1).
    has_fcs_bundle = any("_fcs" in tpl.name.lower() for tpl, _ in ancestors)
    has_rf = gun.props.get("weaponhud.hasrangefinder") == "1"
    # Vertical FOV on 16:9 from gunner camera worldFOV (fallback 16 deg for zoomed vehicle optics).
    root_name = ancestors[0][0].name.lower() if ancestors else ""
    if "fennek" in root_name:
        ads_fov = 13.2  # worldFOV 0.403 rad -> 23.1 deg hFOV -> 13.2 deg vFOV (16:9)
    elif "aavp7a1" in root_name:
        ads_fov = 10.1  # zoomed gunner camera worldFOV 0.176 rad
    else:
        ads_fov = 16.0  # Stryker CROWS / BMP-2M gunner optic
    meta: dict = {
        "sight_mode": "optic_reticle",
        "ads_fov_deg": ads_fov,
    }
    if has_fcs_bundle and has_rf:
        # ManualRangefinderType 0 (+/-10, +/-50, +/-250 m) with +/-15 deg fcs_bundle
        max_zero = 1300 if "30mm_ag30" in projectile.name else 1500
        meta.update(
            {
                "zero_min_m": 100,
                "zero_max_m": max_zero,
                "zero_step_m": 50,
                "zero_default_m": 300,
            }
        )
    return meta


def mortars(game: Game, source: str) -> list[dict]:
    factions = mortar_factions(source)
    result = []
    for root, (ident, name) in MORTARS.items():
        shells = [
            (gun, projectile_of(game, gun), ancestors)
            for gun, ancestors in game.db.walk(root)
            if gun.kind.lower() == "genericfirearm"
        ]
        shells = [s for s in shells if s[1] and re.search(r"mortar_(he|frag)_shell$", s[1].name)]
        for gun, projectile, ancestors in sorted(shells, key=lambda s: "frag" in s[1].name)[:1]:
            low, high = pitch_limits(gun, ancestors)
            stats = ballistics(game, gun, projectile)
            result.append(
                {
                    "id": ident,
                    "name": name,
                    "category": "mortar",
                    **stats,
                    "min_elev_deg": low,
                    "max_elev_deg": high,
                    "arcs": usable_arcs(stats, low, high),
                    "sight_mode": "mortar_drum",
                    "ads_fov_deg": 38.0,
                    "factions": sorted(factions.get(root, ())),
                }
            )
    return result


def usable_arcs(stats: dict, low_deg: float, high_deg: float) -> list[str]:
    """Return arcs with a real (>= 25 m) level-ground span within mount limits and TTL."""
    if stats.get("acceleration", 0.0) > 0.0 or stats.get("perp_accel", 0.0) > 0.0:
        return ["low"]
    v = stats["velocity"]
    g = ENGINE_GRAVITY * stats["gravity_modifier"]
    k = stats["drag"]
    ttl = stats["ttl_s"]

    def flight(deg: float) -> tuple[float, float]:
        angle = math.radians(deg)
        vx, vy = v * math.cos(angle), v * math.sin(angle)
        if vy <= 0.0:
            return 0.0, 0.0
        if k <= 0.0:
            t = 2.0 * vy / g
            return vx * t, t
        apex = math.log1p(k * vy / g) / k
        early, late = apex, apex + 1.0
        while (vy + g / k) * (-math.expm1(-k * late)) / k - g * late / k > 0.0:
            late *= 2.0
        for _ in range(40):
            mid = 0.5 * (early + late)
            h = (vy + g / k) * (-math.expm1(-k * mid)) / k - g * mid / k
            early, late = (mid, late) if h > 0.0 else (early, mid)
        return vx * (-math.expm1(-k * late)) / k, late

    samples = [(d / 2.0, *flight(d / 2.0)) for d in range(1, 180)]
    peak_deg = max(samples, key=lambda item: item[1])[0]
    low_ranges = [r for d, r, t in samples if low_deg <= d <= min(high_deg, peak_deg) and t <= ttl]
    high_ranges = [r for d, r, t in samples if max(low_deg, peak_deg) < d <= high_deg and t <= ttl]
    arcs = []
    if low_ranges and max(low_ranges) - min(low_ranges) >= 25.0:
        arcs.append("low")
    if high_ranges and max(high_ranges) - min(high_ranges) >= 25.0:
        arcs.append("high")
    return arcs or ["low"]


def vehicle_weapons(game: Game, levels: dict) -> list[dict]:
    cache: dict[str, list] = {}

    def launchers(vehicle: str) -> list:
        if vehicle not in cache:
            cache[vehicle] = [
                (gun, projectile_of(game, gun), pitch_limits(gun, ancestors), ancestors)
                for gun, ancestors in game.db.walk(vehicle)
                if gun.kind.lower() == "genericfirearm"
                and VEHICLE_LAUNCHER.search(gun.props.get("projectiletemplate", "").lower())
            ]
        return cache[vehicle]

    groups: dict[tuple, dict] = {}
    for map_name, level in levels.items():
        for faction, vehicle in level["spawns"]:
            for gun, projectile, (low, high), ancestors in launchers(vehicle):
                name = VEHICLE_NAMES.get(vehicle.removesuffix("_bf2"), vehicle)
                stats = ballistics(game, gun, projectile)
                key = (name, stats["velocity"], stats["drag"], stats["splash_m"], low, high)
                arcs = usable_arcs(stats, low, high)
                sight = vehicle_sight_meta(game, gun, projectile, ancestors)
                entry = groups.setdefault(
                    key,
                    {
                        "name": name,
                        "category": "rocket" if "rocket" in projectile.name else "vehicle",
                        **stats,
                        "min_elev_deg": low,
                        "max_elev_deg": high,
                        "arcs": arcs,
                        **sight,
                        "factions": set(),
                        "assets": set(),
                        "maps": set(),
                    },
                )
                if not map_name.startswith("test_"):  # practice levels mix armies freely
                    entry["factions"].add(faction)
                entry["assets"].add(vehicle)
                entry["maps"].add(map_name)
    result = []
    for (name, *_), entry in sorted(groups.items()):
        ident = re.sub(r"[^a-z0-9]+", "_", name.lower()).strip("_")
        if any(other["id"] == ident for other in result):
            ident += "_" + sorted(entry["assets"])[0].split("_")[0]
        result.append(
            {
                "id": ident,
                **entry,
                "factions": sorted(entry["factions"]),
                "assets": sorted(entry["assets"]),
            }
        )
    return result


def faction_kits(game: Game) -> dict[str, set[str]]:
    result = collections.defaultdict(set)
    with zipfile.ZipFile(game.content / "factions_server.zip") as archive:
        for name in archive.namelist():
            match = re.match(r"(?i)spawnkits/([^/]+)/.*\.tweak$", name)
            if not match:
                continue
            for line in bf2.read_zip_entry_capped(archive, name).decode("latin-1").splitlines():
                if '"initkit"' in line:
                    for kit in re.findall(r'"([^"]+)"', line)[2:4]:
                        result[base_faction(match.group(1))].add(kit.lower())
    return result


def sight_marks(game: Game) -> dict[str, list[int]]:
    """Range-sight settings offered by each launcher, from the training scripts."""
    marks = collections.defaultdict(set)
    with zipfile.ZipFile(game.content / "common_server.zip") as archive:
        for name in archive.namelist():
            match = re.match(r"(?i)tr_scripts/([^/]+)/tr_am_\w+?zero_?(\d+)\.con$", name)
            if match:
                folder = match.group(1).lower()
                folder = {"m79": "insrg_m79", "l85a2ag36ugl": "gbrgl_l85a2ag36"}.get(folder, folder)
                marks[folder].add(int(match.group(2)))
    return {weapon: sorted(values) for weapon, values in marks.items()}


def flat_angle(velocity: float, gravity: float, drag: float, distance: float) -> float | None:
    """Low-arc launch angle (radians) to hit level ground at ``distance``."""

    def height(theta: float) -> float:
        vx = velocity * math.cos(theta)
        if drag == 0:
            return distance * math.tan(theta) - gravity * distance**2 / (2 * vx**2)
        remaining = 1 - drag * distance / vx
        if remaining <= 0:
            return -math.inf
        return (
            distance * math.tan(theta)
            + gravity * distance / (drag * vx)
            + gravity / drag**2 * math.log(remaining)
        )

    low, high = 0.0, math.radians(42)
    if height(high) < 0:
        return None
    for _ in range(40):
        middle = (low + high) / 2
        low, high = (middle, high) if height(middle) < 0 else (low, middle)
    return low


def sight_errors(game: Game, weapon: str, velocity: float, gravity: float, drag: float) -> list[float]:
    """Sight-animation pitch minus model angle (degrees), per range mark."""
    errors = []
    pattern = re.compile(rf"objects/weapons/handheld/{weapon}/.*zoom_fire\w*?zero_?(\d+)\.baf$")
    for path in sorted(game.fs.files):
        match = pattern.match(path)
        if not match:
            continue
        parsed = bf2.parse_baf(game.fs.read(path))
        if not parsed or not parsed[0]:
            continue
        pose = parsed[0][-1]
        pitch = math.degrees(2 * math.atan2(-pose[0], pose[3]))
        angle = flat_angle(velocity, gravity, drag, int(match.group(1)))
        if angle is not None:
            errors.append(pitch - math.degrees(angle))
    return errors


def sight_velocity(game: Game, weapon: str, params: dict) -> float | None:
    """Velocity the range marks were calibrated for, if the files agree with one."""
    gravity = ENGINE_GRAVITY * params["gravity_modifier"]
    for velocity in (params["velocity"], 82.0):
        errors = sight_errors(game, SIGHT_DONORS.get(weapon, weapon), velocity, gravity, params["drag"])
        if len(errors) < 3:
            continue
        offset = sum(errors) / len(errors)  # constant tilt of the sight model
        if math.sqrt(sum((e - offset) ** 2 for e in errors) / len(errors)) < 0.1:
            return velocity
    return None


def family_name(hud_name: str) -> str:
    base = re.sub(r"(?i)\b(iron|scope|aimpoint|eotech|eomgn|smoke|wrap|z-point)\b", "", hud_name)
    base = re.sub(r"(?i)\bugl\b", "", base)
    return " ".join(base.split())


HUD_FALLBACK = {
    "usrgl_m1garand": "M1 Garand M7",
    "gergl_k98_ap": "Kar98k rifle grenade",
    "plrgl_berylgbpo40eomgn": "Beryl GPBO-40",
    "plrgl_berylgbpo40eotech": "Beryl GPBO-40",
    "usrgl_m4eotechugl": "M4A1 M203",
    "usrgl_m4ugl": "M4A1 M203",
}


def grenade_launchers(game: Game) -> list[dict]:
    kit_factions = collections.defaultdict(set)
    for faction, kits in faction_kits(game).items():
        for kit in kits:
            kit_factions[kit].add(faction)

    users: dict[str, set[str]] = collections.defaultdict(set)
    for kit in game.db.templates.values():
        if kit.kind.lower() != "kit" or kit.name not in kit_factions:
            continue
        for gun, _ in game.db.walk(kit.name):
            projectile = projectile_of(game, gun)
            is_smoke = "smoke" in gun.name or (projectile and "smoke" in projectile.name)
            if gun.kind.lower() == "genericfirearm" and projectile and GRENADE.search(projectile.name) and not is_smoke:
                users[gun.name] |= kit_factions[kit.name]

    marks = sight_marks(game)
    groups: dict[tuple, dict] = {}
    for weapon, factions in sorted(users.items()):
        gun = game.db.get(weapon)
        params = ballistics(game, gun, projectile_of(game, gun))
        hud = HUD_FALLBACK.get(weapon) or family_name(gun.props.get("weaponhud.hudname", weapon))
        key = (hud, params["velocity"], params["drag"], params["splash_m"])
        entry = groups.setdefault(
            key,
            {"name": hud, "category": "grenadier", **params, "factions": set(), "assets": set(),
             "sight_marks": set(), "sight_velocity": None},
        )
        entry["factions"] |= factions
        entry["assets"].add(weapon)
        if not NO_SIGHT.search(weapon):
            entry["sight_marks"] |= set(marks.get(weapon) or marks.get(SIGHT_DONORS.get(weapon, ""), []))
            entry["sight_velocity"] = entry["sight_velocity"] or sight_velocity(game, weapon, params)

    result = []
    for (hud, velocity, _, _), entry in sorted(groups.items()):
        ident = "gl_" + re.sub(r"[^a-z0-9]+", "_", hud.lower()).strip("_")
        if any(other["id"] == ident for other in result):
            ident += f"_{int(velocity)}"
        if entry["sight_velocity"] is None or not entry["sight_marks"]:
            entry["sight_marks"], entry["sight_velocity"] = set(), None
        result.append(
            {
                "id": ident,
                **entry,
                # Handheld: the soldier's view limit, not a value from a .tweak file.
                "min_elev_deg": -60.0,
                "max_elev_deg": 85.0,
                "arcs": usable_arcs(entry, -60.0, 85.0),
                "sight_mode": "ladder_zero",
                "ads_fov_deg": 38.0,
                "factions": sorted(entry["factions"]),
                "assets": sorted(entry["assets"]),
                "sight_marks": sorted(entry["sight_marks"]),
            }
        )
    return result


# ---------------------------------------------------------------- output


def toml_value(value) -> str:
    if isinstance(value, str):
        return json.dumps(value)
    if isinstance(value, bool):
        return "true" if value else "false"
    if isinstance(value, float):
        return repr(value)
    if isinstance(value, int):
        return str(value)
    return "[" + ", ".join(toml_value(v) for v in value) + "]"


def toml_key(key: str) -> str:
    if re.fullmatch(r"[A-Za-z0-9_-]+", key):
        return key
    return json.dumps(key)


def write_weapons(game: Game, weapons: list[dict], factions: dict[str, str], levels: dict) -> None:
    lines = [
        "# Generated by tools/extract-game-data/extract.py - do not edit by hand.",
        f"# Source: Project Reality {game.version}. Physics: docs/GAME_DATA.md.",
        "",
        f"game_version = {toml_value(game.version)}",
        f"gravity = {ENGINE_GRAVITY}",
        "",
        "[factions]",
    ]
    used = sorted(
        {f for w in weapons for f in w["factions"]}
        | {f for level in levels.values() for f in level["factions"]}
    )
    lines += [f"{f} = {toml_value(factions.get(f, f))}" for f in used]
    for weapon in weapons:
        lines += ["", "[[weapons]]"]
        for key, value in weapon.items():
            if key == "maps" or value is None or value == []:
                continue
            lines.append(f"{key} = {toml_value(value)}")
    (REPO / "data" / "weapons.toml").write_text("\n".join(lines) + "\n", encoding="utf-8")


def write_maps(game: Game, levels: dict, vehicle_entries: list[dict]) -> None:
    lines = [
        "# Generated by tools/extract-game-data/extract.py - do not edit by hand.",
        f"# Source: Project Reality {game.version} levels/*/server.zip.",
    ]
    for name, level in sorted(levels.items()):
        factions = sorted(level["factions"])
        launchers = sorted(w["id"] for w in vehicle_entries if name in w["maps"])
        lines += [
            "",
            f"[maps.{name}]",
            f"size = {level['size']}",
            f"height_scale = {level['height_scale']}",
            f"resolution = {level['resolution']}",
        ]
        if level["water_level"] is not None:
            lines.append(f"water_level = {level['water_level']}")
        lines.append(f"factions = {toml_value(factions)}")
        lines.append(f"vehicle_weapons = {toml_value(launchers)}")
    (REPO / "data" / "maps.toml").write_text("\n".join(lines) + "\n", encoding="utf-8")


def check_heightmaps(levels: dict) -> None:
    stale, missing = [], []
    for folder in sorted((REPO / "processed_maps").iterdir()):
        packed = folder / "heightmap.json.gz"
        if not packed.is_file():
            continue
        level = levels.get(folder.name.lower())
        if level is None:
            missing.append(folder.name)
            continue
        data = json.loads(gzip.decompress(packed.read_bytes()))["data"]
        if data and isinstance(data[0], list):
            data = [v for row in data for v in row]
        if array.array("H", data) != level["samples"]:
            stale.append(folder.name)
    unprocessed = sorted(set(levels) - {p.name.lower() for p in (REPO / "processed_maps").iterdir()})
    print(f"heightmaps: {len(stale)} differ from the game {stale}")
    print(f"processed but not installed: {missing}")
    print(f"installed but not processed: {unprocessed}")


def atgms(game: Game, source: str, levels: dict) -> list[dict]:
    deploy_owners = tow_factions(source)
    wanted_projs = {proj for _, _, proj, _ in ATGMS}
    # Scan spawned ground vehicles once to discover which factions & vehicles fire each ATGM.
    vehicle_cache: dict[str, list[tuple[str, bf2.Template, tuple[float, float]]]] = {}

    def vehicle_atgms(vehicle: str):
        if vehicle not in vehicle_cache:
            if any(x in vehicle for x in ("ahe_", "the_", "jet_", "uav")):
                vehicle_cache[vehicle] = []
            else:
                found = []
                for gun, ancestors in game.db.walk(vehicle):
                    if gun.kind.lower() != "genericfirearm":
                        continue
                    pname = (gun.props.get("projectiletemplate", "") or "").lower()
                    if pname in wanted_projs:
                        found.append((pname, gun, pitch_limits(gun, ancestors)))
                vehicle_cache[vehicle] = found
        return vehicle_cache[vehicle]

    by_proj_factions: dict[str, set[str]] = collections.defaultdict(set)
    by_proj_assets: dict[str, set[str]] = collections.defaultdict(set)
    by_proj_gun: dict[str, tuple[bf2.Template, tuple[float, float]]] = {}
    for map_name, level in levels.items():
        for faction, vehicle in level["spawns"]:
            for pname, gun, limits in vehicle_atgms(vehicle):
                if not map_name.startswith("test_"):
                    by_proj_factions[pname].add(faction)
                by_proj_assets[pname].add(vehicle)
                by_proj_gun.setdefault(pname, (gun, limits))

    result = []
    for ident, name, proj_name, deploy_roots in ATGMS:
        projectile = game.db.get(proj_name)
        if projectile is None:
            continue
        factions = set(by_proj_factions.get(proj_name, ()))
        assets = set(by_proj_assets.get(proj_name, ()))
        gun = None
        limits = None
        for root in deploy_roots:
            factions |= deploy_owners.get(root, set())
            assets.add(root)
            if gun is None and root in game.db.templates:
                for g, anc in game.db.walk(root):
                    if g.kind.lower() == "genericfirearm" and (g.props.get("projectiletemplate", "") or "").lower() == proj_name:
                        gun = g
                        limits = pitch_limits(g, anc)
                        break
        if gun is None and proj_name in by_proj_gun:
            gun, limits = by_proj_gun[proj_name]
        if gun is None or limits is None:
            continue
        lo, hi = limits
        # Fixed launch tubes (e.g. Type 86 / WZ551B rail) guide via gunner sight pitch.
        if abs(hi - lo) < 2.0:
            lo, hi = -10.0, 20.0
        v0 = gun.number("velocity", 0.0)
        vmax = projectile.number("maxspeed", v0)
        accel = projectile.number("acceleration", 0.0)
        ttl = projectile.number("timetolive", 10.0)
        splash = projectile.number("detonation.explosionradius", 12.0)
        result.append(
            {
                "id": ident,
                "name": name,
                "category": "atgm",
                "velocity": v0,
                "acceleration": accel,
                "max_speed": vmax,
                "gravity_modifier": 0.0,
                "drag": 0.0,
                "ttl_s": ttl,
                "splash_m": splash,
                "dispersion_deg": 0.0,
                "min_elev_deg": lo,
                "max_elev_deg": hi,
                "arcs": ["low"],
                "sight_mode": "optic_reticle",
                "ads_fov_deg": 14.0,
                "factions": sorted(factions),
                "assets": sorted(assets),
            }
        )
    return result


def emplacement_geometry(gun: bf2.Template, ancestors: tuple) -> tuple[float, float, tuple[float, float] | None, float]:
    """Return (min_elev_deg, max_elev_deg, yaw_limits, muzzle_height_m) from mount .tweak tree."""

    def vec3(value: str | None) -> tuple[float, float, float]:
        parts = (value or "").split("/")
        out = []
        for idx in range(3):
            try:
                out.append(float(parts[idx]))
            except (IndexError, ValueError):
                out.append(0.0)
        return (out[0], out[1], out[2])

    pitch_offset = sum(vec3(inst.get("setrotation"))[1] for _, inst in ancestors)
    p_low = 0.0
    p_high = 0.0
    yaw_unlimited = False
    yaw_ranges: list[tuple[float, float]] = []
    muzzle_y = 0.0

    for tpl, inst in ancestors:
        muzzle_y += vec3(inst.get("setposition"))[1]
        in_pitch = (tpl.props.get("setinputtopitch") or "").lower()
        in_yaw = (tpl.props.get("setinputtoyaw") or "").lower()
        min_v = tpl.props.get("setminrotation")
        max_v = tpl.props.get("setmaxrotation")

        if in_pitch and in_pitch != "pinone" and min_v and max_v:
            # Skip unresolved script vars like v_fcsMin and dummy fixed angles (min == max).
            try:
                lo_raw = float(min_v.split("/")[1])
                hi_raw = float(max_v.split("/")[1])
            except (IndexError, ValueError):
                lo_raw = hi_raw = 0.0
            if abs(hi_raw - lo_raw) > 0.1:
                p_low += lo_raw
                p_high += hi_raw

        if in_yaw and in_yaw != "pinone":
            if min_v and max_v:
                try:
                    ylo = float(min_v.split("/")[0])
                    yhi = float(max_v.split("/")[0])
                except (IndexError, ValueError):
                    ylo = yhi = 0.0
                if abs(yhi - ylo) > 0.1:
                    yaw_ranges.append((ylo, yhi))
                else:
                    yaw_unlimited = True
            else:
                yaw_unlimited = True

    min_elev = round(-(pitch_offset + p_high), 2) + 0.0
    max_elev = round(-(pitch_offset + p_low), 2) + 0.0
    # 2cm Flakvierling 38 flips pitch axis sign in its mesh (raw -63..+10 -> -10..+63).
    if min_elev < -40.0 and max_elev < 20.0:
        min_elev, max_elev = -max_elev, -min_elev
    # Clamp rare unbounded mount pitch like zpu4 (-12..92 -> -12..88).
    max_elev = min(max_elev, 88.0)

    yaw_limits: tuple[float, float] | None = None
    if not yaw_unlimited and yaw_ranges:
        ylo = round(sum(r[0] for r in yaw_ranges), 1)
        yhi = round(sum(r[1] for r in yaw_ranges), 1)
        if (yhi - ylo) < 359.0:
            yaw_limits = (ylo, yhi)

    muzzle_height = round(max(1.1, min(2.5, muzzle_y)), 2)
    return min_elev, max_elev, yaw_limits, muzzle_height


def static_emplacements(game: Game, levels: dict) -> list[dict]:
    """Extract verified map-spawned static emplacements directly from PR .tweak archives."""
    factions_by_tpl: dict[str, set[str]] = collections.defaultdict(set)
    for map_name, level in levels.items():
        if map_name.startswith("test_"):
            continue
        for faction, tpl in level["spawns"]:
            factions_by_tpl[tpl].add(faction)
            # Propagate faction ownership from composite ship/ATC parents to nested turret aliases.
            if tpl == "gb_carrier_illustrious":
                for child in ("wasp_defence_front_atc", "wasp_defence_back_atc"):
                    factions_by_tpl[child].add(faction)
            elif tpl == "ru_atc_cuba":
                for child in ("sam_sa3_atc", "sam_sa3_atc_alt1", "zpu4_atc"):
                    factions_by_tpl[child].add(faction)

    result = []
    for ident, name, root, proj_match, aliases, ads_fov in STATIC_EMPLACEMENTS:
        if root not in game.db.templates:
            raise SystemExit(f"missing static emplacement template: {root}")
        chosen = None
        for gun, ancestors in game.db.walk(root):
            if gun.kind.lower() != "genericfirearm":
                continue
            proj = projectile_of(game, gun)
            if proj is None or proj.name in ("blankprojectile", "horn_projectile"):
                continue
            if gun.number("velocity", 0.0) <= 0.0 and proj.number("acceleration", 0.0) <= 0.0:
                continue
            if proj_match:
                if proj.name != proj_match:
                    continue
            chosen = (gun, proj, ancestors)
            break
        if chosen is None:
            raise SystemExit(f"no firearm matching {proj_match!r} under {root}")

        gun, proj, ancestors = chosen
        stats = ballistics(game, gun, proj)
        min_elev, max_elev, yaw_limits, muzzle_h = emplacement_geometry(gun, ancestors)
        has_iron_fcs = gun.props.get("hasironfcs") == "1"
        factions: set[str] = set()
        for alias in aliases:
            factions |= factions_by_tpl.get(alias, set())

        entry: dict = {
            "id": ident,
            "name": name,
            "category": "emplacement",
            **stats,
            "min_elev_deg": min_elev,
            "max_elev_deg": max_elev,
            "yaw_min_deg": yaw_limits[0] if yaw_limits else None,
            "yaw_max_deg": yaw_limits[1] if yaw_limits else None,
            "muzzle_height_m": muzzle_h,
            "arcs": usable_arcs(stats, min_elev, max_elev),
            "sight_mode": "ladder_zero" if has_iron_fcs else "optic_reticle",
            "ads_fov_deg": ads_fov,
            "factions": sorted(factions),
            "assets": list(aliases),
        }
        if has_iron_fcs:
            entry.update(
                {
                    "zero_min_m": 100,
                    "zero_max_m": 1500,
                    "zero_step_m": 100,
                    "zero_default_m": 300,
                }
            )
        result.append(entry)
    return result


# ---------------------------------------------------------------- transports

# Ordered substring table from PR:BF2 v1.9.0.1 `python/game/realityconstants.pyc::vehicleTypeMap`.
VEHICLE_TYPE_MAP: tuple[tuple[str, str], ...] = (
    ("cargoship_atlantic_conveyor", "VEHICLE_TYPE_OBJECTIVE"),
    ("_obj_", "VEHICLE_TYPE_OBJECTIVE"),
    ("_jet_a1h", "VEHICLE_TYPE_TURBOPROP"),
    ("_jet_bf109g6", "VEHICLE_TYPE_TURBOPROP"),
    ("_jet_p51d", "VEHICLE_TYPE_TURBOPROP"),
    ("_jet_i16", "VEHICLE_TYPE_TURBOPROP"),
    ("_jet_il2", "VEHICLE_TYPE_TURBOPROP"),
    ("_jet_il2m", "VEHICLE_TYPE_TURBOPROP"),
    ("_jet_la5fn", "VEHICLE_TYPE_TURBOPROP"),
    ("_atm_technical", "VEHICLE_TYPE_APC"),
    ("_apc_mtlb_30mm", "VEHICLE_TYPE_APC"),
    ("_apc_fuchs", "VEHICLE_TYPE_AFV"),
    ("_apc_mtlb", "VEHICLE_TYPE_APC"),
    ("_apc_boragh", "VEHICLE_TYPE_AFV"),
    ("_apc_m113", "VEHICLE_TYPE_AFV"),
    ("_apc_m3", "VEHICLE_TYPE_AFV"),
    ("_apc_m113_logistics", "VEHICLE_TYPE_ALC"),
    ("_apc_mtplb", "VEHICLE_TYPE_ALC"),
    ("_apc_acav", "VEHICLE_TYPE_AFV"),
    ("_apc_ypr50", "VEHICLE_TYPE_AFV"),
    ("_apc_vab", "VEHICLE_TYPE_AFV"),
    ("_apc_wz551a", "VEHICLE_TYPE_AFV"),
    ("_apc_251c", "VEHICLE_TYPE_AFV"),
    ("_ifv_scimitar", "VEHICLE_TYPE_APC"),
    ("_ifv_scorpion", "VEHICLE_TYPE_APC"),
    ("_ifv_coyote", "VEHICLE_TYPE_APC"),
    ("_jep_vn3", "VEHICLE_TYPE_APC"),
    ("_jep_fennek", "VEHICLE_TYPE_APC"),
    ("_shp_pbr", "VEHICLE_TYPE_APC"),
    ("_tnk_", "VEHICLE_TYPE_ARMOR"),
    ("_aav_", "VEHICLE_TYPE_AAV"),
    ("_apc_", "VEHICLE_TYPE_APC"),
    ("_ifv_", "VEHICLE_TYPE_IFV"),
    ("_atm_", "VEHICLE_TYPE_IFV"),
    ("_jet_", "VEHICLE_TYPE_JET"),
    ("_the_", "VEHICLE_TYPE_HELI"),
    ("_ahe_", "VEHICLE_TYPE_HELIATTACK"),
    ("_jep_", "VEHICLE_TYPE_TRANSPORT"),
    ("_jep_brdm2", "VEHICLE_TYPE_TRANSPORT"),
    ("_trk_", "VEHICLE_TYPE_TRANSPORT"),
    ("_civ_", "VEHICLE_TYPE_TRANSPORT"),
    ("_bik_", "VEHICLE_TYPE_TRANSPORT"),
    ("_shp_", "VEHICLE_TYPE_TRANSPORT"),
    ("boat", "VEHICLE_TYPE_FREE"),
    ("soldier", "VEHICLE_TYPE_SOLDIER"),
    ("commandpost", "VEHICLE_TYPE_ASSET"),
    ("rallypoint", "VEHICLE_TYPE_ASSET"),
    ("firebase", "VEHICLE_TYPE_ASSET"),
    ("bunker", "VEHICLE_TYPE_ASSET"),
    ("hideout", "VEHICLE_TYPE_ASSET"),
    ("acv", "VEHICLE_TYPE_ASSET"),
    ("ru_ship_andreev_lpd_atc", "VEHICLE_TYPE_ASSET"),
    ("deployable", "VEHICLE_TYPE_STATIC"),
    ("ats", "VEHICLE_TYPE_STATIC"),
    ("bipod", "VEHICLE_TYPE_STATIC"),
    ("hmg", "VEHICLE_TYPE_STATIC"),
    ("djigit", "VEHICLE_TYPE_STATIC"),
    ("stinger", "VEHICLE_TYPE_STATIC"),
    ("zis", "VEHICLE_TYPE_STATIC"),
    ("zpu", "VEHICLE_TYPE_STATIC"),
    ("uav", "VEHICLE_TYPE_UAV"),
)

WHEELED_ENGINES = frozenset({"c_etnewcar2", "c_etnewcar", "c_etcar"})
GROUND_MOVER_KINDS = frozenset({"foot", "bike", "jeep", "truck", "apc_wheeled", "apc_tracked", "tank"})
TRACKED_TEMPLATE_HINTS = (
    "_bmp",
    "_mtlb",
    "_mtplb",
    "_m113",
    "_warrior",
    "_puma",
    "_namer",
    "_cv90",
    "_ypr",
    "_boragh",
    "_aavp",
    "_lvtp",
    "_scimitar",
    "_scorpion",
    "_type86",
    "type95",
    "_m163",
    "_m2a2",
    "_bwp",
    "_shilka",
    "_tunguska",
    "_gopher",
    "_stormer",
    "_shturm",
    "_zsu57",
)


def collect_spawner_templates(game: Game) -> dict[str, set[str]]:
    """Collect active ObjectSpawner template names per map from levels/*/server.zip."""
    by_map: dict[str, set[str]] = {}
    for folder in sorted((game.mod / "levels").iterdir()):
        map_name = folder.name.lower()
        archive_path = folder / "server.zip"
        # the_falklands is excluded on purpose (non-standard play area, see AGENTS.md).
        if not archive_path.is_file() or map_name == "the_falklands":
            continue
        found: set[str] = set()
        with zipfile.ZipFile(archive_path) as archive:
            names = {n.lower(): n for n in archive.namelist()}
            text = lambda n: bf2.read_zip_entry_capped(archive, names[n]).decode("latin-1")  # noqa: E731
            for name in sorted(names):
                layer = re.match(r"gamemodes/(\w+)/(\d+)/gameplayobjects\.con$", name)
                if not layer or layer[1] in ("gpm_gungame", "gpm_tutorial") or "gungame" in layer[1]:
                    continue
                expanded = _read_con_expanded(text, names, name)
                cur_kind = None
                for line in expanded.splitlines():
                    parts = line.split()
                    if not parts:
                        continue
                    head = parts[0].lower()
                    if head in ("objecttemplate.create", "objecttemplate.activesafe") and len(parts) >= 3:
                        cur_kind = parts[1].lower()
                    elif (
                        cur_kind == "objectspawner"
                        and head == "objecttemplate.setobjecttemplate"
                        and len(parts) >= 3
                        and parts[1] in ("1", "2")
                    ):
                        found.add(parts[2].strip('"').lower())
        if found:
            by_map[map_name] = found
    return by_map


def _vmap_type(template_id: str) -> str | None:
    lower = template_id.lower()
    for pattern, vtype in VEHICLE_TYPE_MAP:
        if pattern in lower:
            return vtype
    return None


def classify_transport(template_id: str, db: bf2.TemplateDb) -> dict:
    """Classify one spawner template using PR vehicleTypeMap, engine type, and PCO seats."""
    lower = template_id.lower()
    root = db.get(lower) or db.get(lower.removesuffix("_bf2"))
    if root is None:
        return {
            "kind": "none",
            "seats": 0,
            "propulsion": "none",
            "amphibious": False,
        }

    seats = 0
    unarmed_passenger_seats = 0
    engines: list[str] = []
    for node, _ in db.walk(root.name, max_depth=32):
        kind_lower = node.kind.lower()
        if kind_lower == "playercontrolobject":
            seats += 1
            if (
                seats > 1
                and "copilot" not in node.name.lower()
                and (node.props.get("aitemplate") or "").strip().lower() == "passenger_the_0_unarmed_ai"
            ):
                unarmed_passenger_seats += 1
        elif kind_lower == "engine":
            eng = (node.props.get("setenginetype") or "").strip().lower()
            if eng:
                engines.append(eng)

    ground_engine = next((e for e in engines if e == "c_ettank" or e in WHEELED_ENGINES), None)
    vtype = _vmap_type(lower)

    if vtype in ("VEHICLE_TYPE_TURBOPROP", "VEHICLE_TYPE_JET", "VEHICLE_TYPE_UAV") or lower.startswith(
        ("air_", "usair_")
    ) or "_air_" in lower:
        kind, propulsion = "none", "fixed_wing"
    elif vtype in ("VEHICLE_TYPE_OBJECTIVE", "VEHICLE_TYPE_ASSET", "VEHICLE_TYPE_STATIC"):
        kind, propulsion = "none", "static"
    elif vtype == "VEHICLE_TYPE_SOLDIER":
        kind, propulsion = "foot", "none"
    elif vtype == "VEHICLE_TYPE_HELI":
        if seats > 0:
            kind, propulsion = "heli", "rotor"
        else:
            kind, propulsion = "none", "none"
    elif vtype == "VEHICLE_TYPE_HELIATTACK" or lower.startswith("ahe_"):
        # Only `_ahe_` variants with dedicated unarmed troop seats (`ch_ahe_z9wa*`, `us_ahe_oh6`)
        # are modelled as transport helis; 2-seat attack helis and armed-gunner variants stay
        # `"unmodelled_heli"` (copilot seats on e.g. `us_ahe_uh1nrockets` also use `passenger_THE_0_unarmed_ai`).
        if seats > 2 and unarmed_passenger_seats > 0:
            kind, propulsion = "heli", "rotor"
        else:
            kind, propulsion = "unmodelled_heli", "rotor"
    elif vtype == "VEHICLE_TYPE_FREE" or "_shp_" in lower or (ground_engine is None and "c_etship" in engines):
        kind, propulsion = "boat", "naval"
    elif vtype == "VEHICLE_TYPE_ARMOR":
        propulsion = "wheeled" if ground_engine in WHEELED_ENGINES else "tracked"
        kind = "tank"
    elif vtype in (
        "VEHICLE_TYPE_APC",
        "VEHICLE_TYPE_AFV",
        "VEHICLE_TYPE_ALC",
        "VEHICLE_TYPE_IFV",
        "VEHICLE_TYPE_AAV",
    ) or lower.startswith("aav_"):
        if ground_engine == "c_ettank":
            kind, propulsion = "apc_tracked", "tracked"
        elif ground_engine in WHEELED_ENGINES:
            kind, propulsion = "apc_wheeled", "wheeled"
        elif any(hint in lower for hint in TRACKED_TEMPLATE_HINTS):
            kind, propulsion = "apc_tracked", "tracked"
        else:
            kind, propulsion = "apc_wheeled", "wheeled"
    elif vtype == "VEHICLE_TYPE_TRANSPORT" or lower.startswith("chjep_"):
        if "_bik_" in lower:
            kind, propulsion = "bike", "wheeled"
        elif "_trk_" in lower:
            if ground_engine == "c_ettank":
                kind, propulsion = "apc_tracked", "tracked"
            else:
                kind, propulsion = "truck", "wheeled"
        else:
            kind, propulsion = "jeep", "wheeled"
    elif lower.startswith("civ_") and "technical" in lower:
        kind, propulsion = "jeep", "wheeled"
    elif ground_engine == "c_ettank":
        kind, propulsion = "apc_tracked", "tracked"
    elif ground_engine in WHEELED_ENGINES:
        kind, propulsion = "jeep", "wheeled"
    elif "c_ethelicopter" in engines:
        kind, propulsion = "unmodelled_heli", "rotor"
    elif "c_etplane" in engines:
        kind, propulsion = "none", "fixed_wing"
    else:
        kind, propulsion = "none", "static"

    amphibious = kind in GROUND_MOVER_KINDS and ground_engine is not None and "c_etship" in engines

    return {
        "kind": kind,
        "seats": seats,
        "propulsion": propulsion,
        "amphibious": amphibious,
    }


def build_transports(game: Game, spawners_by_map: dict[str, set[str]]) -> dict[str, dict]:
    """Resolve all spawned templates across content archives and per-map objects_server.zip."""
    all_templates = sorted({tpl for tpls in spawners_by_map.values() for tpl in tpls})
    entries: dict[str, dict] = {tpl: classify_transport(tpl, game.db) for tpl in all_templates}

    # Process test_* maps first so production map overrides take deterministic precedence.
    ordered_maps = sorted(spawners_by_map, key=lambda m: (0 if m.startswith("test_") else 1, m))
    for map_name in ordered_maps:
        local_zip = game.mod / "levels" / map_name / "objects_server.zip"
        if not local_zip.is_file():
            continue
        map_fs = game.fs.clone()
        try:
            added = map_fs.add_archive(local_zip)
            map_db = bf2.TemplateDb(map_fs, parent=game.db)
            map_db.load_paths(added, force=True)
            for tpl in sorted(spawners_by_map[map_name]):
                resolved = classify_transport(tpl, map_db)
                if resolved != classify_transport(tpl, game.db):
                    entries[tpl] = resolved
        finally:
            map_fs.close()

    return {tpl: entries[tpl] for tpl in sorted(entries)}


def write_transports(game: Game, transports: dict[str, dict]) -> None:
    lines = [
        f"# Generated by tools/extract-game-data/extract.py from PR:BF2 v{game.version} \u2014 do not edit by hand.",
        "",
        f"game_version = {toml_value(game.version)}",
    ]
    for tpl, meta in sorted(transports.items()):
        lines += [
            "",
            f"[transports.{toml_key(tpl)}]",
            f"kind = {toml_value(meta['kind'])}",
            f"seats = {toml_value(meta['seats'])}",
            f"propulsion = {toml_value(meta['propulsion'])}",
        ]
        if meta.get("amphibious"):
            lines.append("amphibious = true")
    (REPO / "data" / "transports.toml").write_text("\n".join(lines) + "\n", encoding="utf-8")


def build_helicopters(game: Game, transports: dict[str, dict]) -> dict[str, dict]:
    """Simulate 30 Hz Refractor 2 flight profiles for every ``kind = "heli"`` transport."""
    mesh_index = heli_sim.MeshIndex(game.fs)
    heli_templates = sorted(
        tpl for tpl, meta in transports.items() if meta.get("kind") == "heli"
    )
    return {
        tpl: heli_sim.simulate_heli_profile(game.db, mesh_index, tpl)
        for tpl in heli_templates
    }


def write_helicopters(game: Game, helicopters: dict[str, dict]) -> None:
    lines = [
        f"# Generated by tools/extract-game-data/extract.py from PR:BF2 v{game.version} \u2014 do not edit by hand.",
        "",
        "version = 1",
    ]
    for tpl, profile in sorted(helicopters.items()):
        key = toml_key(tpl)
        lines += [
            "",
            f"[helicopters.{key}]",
            f"label = {toml_value(profile['label'])}",
            f"cruise_mps = {toml_value(profile['cruise_mps'])}",
            f"accel_mps2 = {toml_value(profile['accel_mps2'])}",
            f"decel_mps2 = {toml_value(profile['decel_mps2'])}",
            f"climb_mps = {toml_value(profile['climb_mps'])}",
            f"spool_s = {toml_value(profile['spool_s'])}",
            f"architecture = {toml_value(profile['architecture'])}",
            f"source = {toml_value(profile['source'])}",
        ]
        ref = profile.get("reference")
        if ref:
            lines += ["", f"[helicopters.{key}.reference]"]
            for ref_key in ("mass_kg", "drag", "hover_throttle", "colmesh_bbox_m"):
                if ref.get(ref_key) is not None:
                    lines.append(f"{ref_key} = {toml_value(ref[ref_key])}")
    (REPO / "data" / "helicopters.toml").write_text("\n".join(lines) + "\n", encoding="utf-8")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--game", type=Path, default=Path(r"C:\Program Files (x86)\Project Reality\Project Reality BF2"))
    parser.add_argument("--check-heightmaps", action="store_true")
    parser.add_argument("--transports-only", action="store_true")
    parser.add_argument("--helis-only", action="store_true")
    args = parser.parse_args()

    game = Game(args.game)
    spawners_by_map = collect_spawner_templates(game)
    transports = build_transports(game, spawners_by_map)
    if args.helis_only:
        helicopters = build_helicopters(game, transports)
        write_helicopters(game, helicopters)
        print(f"PR {game.version}: {len(helicopters)} helicopters")
        return

    write_transports(game, transports)
    if args.transports_only:
        print(f"PR {game.version}: {len(transports)} transports")
        return

    helicopters = build_helicopters(game, transports)
    write_helicopters(game, helicopters)

    source = game.python_config()
    levels = read_levels(game)
    vehicle_entries = vehicle_weapons(game, levels)
    weapons = (
        mortars(game, source)
        + vehicle_entries
        + grenade_launchers(game)
        + atgms(game, source, levels)
        + static_emplacements(game, levels)
    )
    write_weapons(game, weapons, faction_names(source), levels)
    write_maps(game, levels, vehicle_entries)
    print(
        f"PR {game.version}: {len(weapons)} weapons, {len(levels)} maps, "
        f"{len(transports)} transports, {len(helicopters)} helicopters"
    )
    if args.check_heightmaps:
        check_heightmaps(levels)


if __name__ == "__main__":
    main()
