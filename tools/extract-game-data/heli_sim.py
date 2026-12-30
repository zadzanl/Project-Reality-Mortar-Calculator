"""30 Hz Refractor 2 helicopter flight-profile simulator for PR:BF2 v1.9.0.1.

Maintainer tooling only (standard library only; reuses ``bf2.py``).

Models the binary-recovered Battlefield 2 / Refractor 2 ``c_ETHelicopter``,
``c_ETRocket``, ``Wing``, and ``PhysicsNode`` integration loop at 30 Hz
(``dt = 1/30 s``, ``g = -14.73 m/s^2``, hidden per-tick damping ``0.99``,
sea-level density ``rho = 1.0``) using vehicle ``.tweak`` templates and LOD-1
``.collisionmesh`` physics bounding boxes.

Equations adapted from B2BF/OpenBF2 disassembly:
- ``Code/BF2/Game/Objects/Game/Engine.cpp`` (``handleUpdate``, ``updatePhysics``,
  ``forceIntoEngine``, ``feedbackLoop``, ``getCurrentRatio``, ``getCurrentTorque``)
- ``Code/BF2/Game/Objects/Game/EngineBase.cpp`` (``mapInputToWantedAngle``,
  ``mapWantedAngleToAngle``, ``handlePlayerInput``)
- ``Code/BF2/Game/Objects/Game/RotationalBundle.cpp`` (``calculateAndClipAngle``)
- ``Code/BF2/Game/Objects/EngineTemplate.cpp`` & ``Core/OverTimeDistribution.cpp``
- ``Code/BF2/Physics/PhysicsWing.cpp`` (``calculateLift``, ``updatePhysics``)
- ``Code/BF2/Physics/PhysicsNode.cpp`` (``updatePositionalDragAdvanced``,
  ``updatePositionalPhysics``, ``getInverseInertia``)

Modeling assumptions & caveats:
1. Rigid longitudinal 3-DOF trim (vertical, horizontal, pitch) with steady-state
   yaw/roll assumed zero; RotorHead1 + RotorHead2 cancel relative gimbal angle
   while shifting the thrust application point by ``L * sin(theta_gimbal)`` to
   generate cyclic pitch torque.
2. Sea-level density baseline ``rho = 1.0`` (``airDensityZeroAtHeight`` has 0
   overrides across all PR:BF2 v1.9.0.1 levels and archives).
3. ``accel_mps2`` is derived from the asymptotic trapezoidal takeoff penalty
   ``dt_pen = T - X(T) / cruise_mps`` (``accel = 0.5 * cruise_mps / dt_pen``)
   starting from level hover (``theta = 0``, ``v = 0``, settled RPM, full
   collective) under a PD cyclic pitch controller targeting cruise pitch.
   Note: In Refractor 2, engine thrust and ``horizontalSpeedMagnifier`` do NOT
   divide by ``mass``; consequently ``ch_the_z8`` (``hsm = 6.0``, ``+4 deg``
   forward mast tilt, ``drag = 2.0`` capping cruise at ``~48 m/s``) accelerates
   to its lower cruise speed faster than ``us_the_mh6`` (``hsm = 4.0``,
   ``drag = 0.0``, ``~59 m/s`` cruise), even though ``us_the_mh6`` has ~3x
   higher pitch angular agility, higher climb rate, and higher cruise speed.
4. ``decel_mps2`` is derived from a 3-DOF nose-up flare (``-15 deg`` target
   pitch, ``0.3`` collective) from ``cruise_mps`` to ``<= 0.5 m/s`` via
   ``0.5 * cruise_mps^2 / stopping_distance``.
5. ``us_the_mv22`` (Group D tiltrotor with rotating ``Nacelles`` and
   ``c_ETPlane`` motors) cannot be faithfully solved by the pure-heli loop and
   receives explicit ``architecture = "tiltrotor"``,
   ``source = "fallback:tiltrotor_transition"`` values.
"""

from __future__ import annotations

import math
import posixpath
import re
import struct
from dataclasses import dataclass

import bf2

DT = 1.0 / 30.0
ENGINE_GRAVITY = -14.73
POS_DAMPING = 0.99
ROT_DAMPING = 0.99
DEFAULT_GEAR_RATIO = 0.94  # EngineTemplate ctor: m_numberOfGears = 1 -> key 100
FORCE_REG_LIMIT = 20.0
MAX_ACCEL = 1000.0
MAX_SPEED = 1500.0

# Colmesh parser safety bounds matching tools/pack-maps/src/colmesh.rs
MAX_GEOMS = 64
MAX_SUBGEOMS = 256
MAX_COLS = 16
MAX_VERTS = 250_000
MAX_FACES = 500_000
MAX_BSP_NODES = 500_000
MAX_FACE_REFS = 2_000_000
MAX_ADJ = 1_500_000

# EngineTemplate::m_distributionA default torque curve keys
_TORQUE_KEYS = ((0, 0.7), (10, 0.8), (30, 0.9), (60, 1.0), (85, 0.85), (100, 0.7))
_TORQUE_SAMPLES = [1.0] * 102
for _i in range(len(_TORQUE_KEYS) - 1):
    _x0, _y0 = _TORQUE_KEYS[_i]
    _x1, _y1 = _TORQUE_KEYS[_i + 1]
    for _j in range(_x0, _x1 + 1):
        _TORQUE_SAMPLES[_j] = (_y0 * (_x1 - _j) + _y1 * (_j - _x0)) / (_x1 - _x0)

# Curated display labels for PR:BF2 transport helicopters (precedence tier 1).
HELI_LABELS: dict[str, str] = {
    "arg_the_chinook_ch47c": "CH-47C",
    "arg_the_uh1h": "UH-1H",
    "cf_the_ch146": "CH-146",
    "cf_the_ch146_c6": "CH-146",
    "cf_the_ch146_m134": "CH-146 CAS",
    "cf_the_chinook": "CH-147F",
    "cf_the_uh1n": "CH-135",
    "cf_the_uh1n_c6": "CH-135",
    "ch_ahe_z9wa": "Z-9WA",
    "ch_ahe_z9wa_23mm_guns": "Z-9WA 23mm",
    "ch_ahe_z9wa_23mm_guns_sp": "Z-9WA 23mm",
    "ch_the_mi17": "Mi-17",
    "ch_the_mi171e": "Mi-171E",
    "ch_the_z8": "Z-8KA",
    "ch_the_z9b": "Zhi-9B",
    "fr_the_chinook": "CH-147",
    "fr_the_nh90": "NH90 TTH",
    "fr_the_nh90_navy": "NH90 NFH",
    "fr_the_panther": "Panther",
    "gb_the_chinook": "Chinook HC.4",
    "gb_the_chinook_ch1": "Chinook HC1",
    "gb_the_gazelle": "Gazelle",
    "gb_the_lynx": "Lynx AH.7",
    "gb_the_lynx_ah9a": "Lynx AH.9A",
    "gb_the_lynx_ah9a_hmg": "Lynx AH.9A",
    "gb_the_lynx_alt": "Lynx AH.7",
    "gb_the_lynx_l7a2": "Lynx AH.7",
    "gb_the_lynx_l7a2_alt": "Lynx AH.7",
    "gb_the_merlin": "Merlin HC3",
    "gb_the_wessex": "Wessex HU.5",
    "ger_the_nh90": "NH90 TTH",
    "ger_the_uh1d": "UH-1D",
    "ger_the_uh1d_mg3": "UH-1D",
    "idf_the_uh60": "UH-60L Yanshuf",
    "mec_the_mi17": "Mi-17",
    "mec_the_mi17_sp": "Mi-17",
    "mec_the_sa341h": "SOKO HO-42",
    "nl_the_chinook": "CH-47D",
    "nl_the_nh90": "NH90 TTH",
    "nva_the_mi17": "Mi-17",
    "pl_the_mi17": "Mi-17",
    "pl_the_sokol": "W-3T Sokol",
    "ru_the_ka29t": "Ka-29",
    "ru_the_ka29t_gatling": "Ka-29",
    "ru_the_mi8": "Mi-8MT",
    "ru_the_mi8amtsh": "Mi-8AMTSh",
    "saf_the_mi8": "Mi-8T",
    "saf_the_sa341l": "SA 342L",
    "us_ahe_oh6": "OH-6",
    "us_the_chinook": "CH-47D",
    "us_the_h-34": "H-34",
    "us_the_mh6": "MH-6",
    "us_the_mv22": "MV-22",
    "us_the_uh1c": "UH-1C",
    "us_the_uh1c_sp": "UH-1C",
    "us_the_uh1d": "UH-1D",
    "us_the_uh1d_medevac": "UH-1D",
    "us_the_uh1n": "UH-1N",
    "us_the_uh1n_m240d": "UH-1N",
    "us_the_uh1n_sp": "UH-1N",
    "us_the_uh60": "UH-60L",
    "us_the_uh60_alt": "UH-60L",
    "us_the_uh60_soar": "MH-60L",
}

TILTROTOR_FALLBACK = {
    "cruise_mps": 50.0,
    "accel_mps2": 5.0,
    "decel_mps2": 5.0,
    "climb_mps": 10.0,
    "spool_s": 30.0,
}


@dataclass(frozen=True)
class ColChannel:
    col_type: int
    verts: list[tuple[float, float, float]]
    faces: list[tuple[int, int, int]]
    bbox_min: tuple[float, float, float]
    bbox_max: tuple[float, float, float]


@dataclass(frozen=True)
class ColMesh:
    version: int
    subgeoms: list[list[ColChannel]]


class _Cursor:
    __slots__ = ("data", "pos")

    def __init__(self, data: bytes):
        self.data = data
        self.pos = 0

    def remaining(self) -> int:
        return len(self.data) - self.pos

    def take(self, n: int) -> memoryview:
        if n < 0 or self.pos + n > len(self.data):
            raise ValueError(
                f"colmesh truncated at offset {self.pos} (needed {n}, remaining {self.remaining()})"
            )
        view = memoryview(self.data)[self.pos : self.pos + n]
        self.pos += n
        return view

    def skip(self, n: int) -> None:
        self.take(n)

    def read_u8(self) -> int:
        return self.take(1)[0]

    def read_u32(self) -> int:
        return struct.unpack_from("<I", self.take(4))[0]

    def read_f32_finite(self) -> float:
        val = struct.unpack_from("<f", self.take(4))[0]
        if not math.isfinite(val):
            raise ValueError(f"non-finite float in colmesh at offset {self.pos - 4}")
        return val

    def read_vec3(self) -> tuple[float, float, float]:
        return (self.read_f32_finite(), self.read_f32_finite(), self.read_f32_finite())


def parse_colmesh(data: bytes) -> ColMesh:
    """Parse a PR:BF2 ``.collisionmesh`` (v8/v9/v10) with strict bounds & exact EOF."""
    cur = _Cursor(data)
    zero = cur.read_u32()
    if zero != 0:
        raise ValueError(f"unexpected colmesh header magic {zero}")
    version = cur.read_u32()
    if version not in (8, 9, 10):
        raise ValueError(f"unsupported colmesh version {version}")
    num_geoms = cur.read_u32()
    if num_geoms > MAX_GEOMS:
        raise ValueError(f"colmesh num_geoms {num_geoms} exceeds cap {MAX_GEOMS}")

    geom0_subgeoms: list[list[ColChannel]] = []

    for g in range(num_geoms):
        num_subgeoms = cur.read_u32()
        if num_subgeoms > MAX_SUBGEOMS:
            raise ValueError(f"colmesh num_subgeoms {num_subgeoms} exceeds cap {MAX_SUBGEOMS}")
        for _s in range(num_subgeoms):
            num_cols = cur.read_u32()
            if num_cols > MAX_COLS:
                raise ValueError(f"colmesh num_cols {num_cols} exceeds cap {MAX_COLS}")
            cols: list[ColChannel] = []
            for c in range(num_cols):
                col_type = cur.read_u32() if version >= 9 else c
                num_faces = cur.read_u32()
                if num_faces > MAX_FACES:
                    raise ValueError(f"colmesh num_faces {num_faces} exceeds cap {MAX_FACES}")
                face_bytes = num_faces * 8
                if face_bytes > cur.remaining():
                    raise ValueError("colmesh faces exceed remaining bytes")
                face_buf = cur.take(face_bytes)
                faces = [
                    (v0, v1, v2)
                    for v0, v1, v2, _mat in struct.iter_unpack("<HHHH", face_buf)
                ]

                num_verts = cur.read_u32()
                if num_verts > MAX_VERTS:
                    raise ValueError(f"colmesh num_verts {num_verts} exceeds cap {MAX_VERTS}")
                vert_bytes = num_verts * 12
                vid_bytes = num_verts * 2
                if vert_bytes + vid_bytes > cur.remaining():
                    raise ValueError("colmesh vertices exceed remaining bytes")
                vert_buf = cur.take(vert_bytes)
                verts: list[tuple[float, float, float]] = []
                for idx, (vx, vy, vz) in enumerate(struct.iter_unpack("<fff", vert_buf)):
                    if not (math.isfinite(vx) and math.isfinite(vy) and math.isfinite(vz)):
                        raise ValueError(f"non-finite vertex {idx} in colmesh")
                    verts.append((vx, vy, vz))

                for v0, v1, v2 in faces:
                    if v0 >= num_verts or v1 >= num_verts or v2 >= num_verts:
                        raise ValueError(
                            f"colmesh face index ({v0}, {v1}, {v2}) out of bounds for {num_verts} verts"
                        )

                cur.skip(vid_bytes)
                bbox_min = cur.read_vec3()
                bbox_max = cur.read_vec3()

                bsp_flag = cur.read_u8()
                if bsp_flag == 0x30:
                    pass
                elif bsp_flag == 0x31:
                    # 6 floats (bsp_bbox)
                    for _ in range(6):
                        cur.read_f32_finite()
                    num_bsp_nodes = cur.read_u32()
                    if num_bsp_nodes > MAX_BSP_NODES:
                        raise ValueError(
                            f"colmesh num_bsp_nodes {num_bsp_nodes} exceeds cap {MAX_BSP_NODES}"
                        )
                    cur.skip(num_bsp_nodes * 16)
                    num_face_refs = cur.read_u32()
                    if num_face_refs > MAX_FACE_REFS:
                        raise ValueError(
                            f"colmesh num_face_refs {num_face_refs} exceeds cap {MAX_FACE_REFS}"
                        )
                    cur.skip(num_face_refs * 2)
                    if version >= 10:
                        num_adj = cur.read_u32()
                        if num_adj > MAX_ADJ:
                            raise ValueError(f"colmesh num_adj {num_adj} exceeds cap {MAX_ADJ}")
                        cur.skip(num_adj * 4)
                else:
                    raise ValueError(f"unexpected colmesh bsp_flag 0x{bsp_flag:02x}")

                if g == 0:
                    cols.append(
                        ColChannel(
                            col_type=col_type,
                            verts=verts,
                            faces=faces,
                            bbox_min=bbox_min,
                            bbox_max=bbox_max,
                        )
                    )
            if g == 0:
                geom0_subgeoms.append(cols)

    if cur.remaining() != 0:
        raise ValueError(f"colmesh has {cur.remaining()} unexpected trailing bytes")

    return ColMesh(version=version, subgeoms=geom0_subgeoms)


def select_intact_channel(mesh: ColMesh) -> ColChannel:
    """Select intact ``geom[0]`` channel: ``col1`` physics primary, fallback ``col0``/``col2``.

    Inspects ``subgeom[0]`` if non-empty, else the first non-empty subgeom
    (e.g. ``subgeom[1]`` on BF2 vehicles where ``s0`` is empty 1P and ``s1`` is
    intact 3P hull), never falling through from an intact subgeom into ``s2`` wreck.
    """
    for sg in mesh.subgeoms:
        by_type = {ch.col_type: ch for ch in sg if ch.faces and ch.verts}
        if not by_type:
            continue
        for want_type in (1, 0, 2):
            if want_type in by_type:
                return by_type[want_type]
    raise ValueError("colmesh geom[0] has no non-empty col1/col0/col2 channel")


def read_collisionmesh_aabb(data: bytes) -> tuple[float, float, float]:
    """Return positive ``(width, height, depth)`` AABB extents in metres."""
    mesh = parse_colmesh(data)
    ch = select_intact_channel(mesh)
    dims = tuple(ch.bbox_max[i] - ch.bbox_min[i] for i in range(3))
    if any(not math.isfinite(d) or d <= 0.0 for d in dims):
        raise ValueError(f"degenerate colmesh bbox extents: {dims}")
    return dims  # type: ignore[return-value]


class MeshIndex:
    """Case-insensitive `.collisionmesh` index over a ``bf2.VirtualFs``."""

    def __init__(self, fs: bf2.VirtualFs):
        self.fs = fs
        self.by_path: dict[str, str] = {}
        self.by_stem: dict[str, list[str]] = {}
        for path in sorted(fs.files):
            if path.endswith(".collisionmesh"):
                self.by_path[path] = path
                stem = posixpath.basename(path)[: -len(".collisionmesh")]
                self.by_stem.setdefault(stem, []).append(path)

    def resolve(self, root: bf2.Template) -> str:
        """Resolve `.collisionmesh` matching ``tools/pack-maps/src/dsm.rs`` precedence."""
        tpl_dir = posixpath.dirname(root.source)
        candidates = (
            root.props.get("collisionmesh"),
            root.props.get("setcollisionmesh"),
            root.props.get("geometry"),
        )
        for raw in candidates:
            if not raw:
                continue
            stem = raw.strip().strip('"').lower()
            if not stem:
                continue
            same_dir = (
                f"{tpl_dir}/meshes/{stem}.collisionmesh"
                if tpl_dir
                else f"meshes/{stem}.collisionmesh"
            )
            if same_dir in self.by_path:
                return self.by_path[same_dir]
            matches = self.by_stem.get(stem)
            if matches:
                return matches[-1]
        raise FileNotFoundError(
            f"missing .collisionmesh for template {root.name!r} (source={root.source!r})"
        )


def select_main_rotor(db: bf2.TemplateDb, root_name: str) -> tuple[bf2.Template, tuple]:
    """Select the single main lift rotor (`c_ETHelicopter`, `PIThrottle`, non-pure, diff > 0)."""
    matches: list[tuple[bf2.Template, tuple]] = []
    for node, ancestors in db.walk(root_name):
        if node.kind.lower() != "engine":
            continue
        eng_type = (node.props.get("setenginetype") or "").strip().lower()
        roll_in = (node.props.get("setinputtoroll") or "").strip().lower()
        pure = (node.props.get("purerotational") or "0").strip()
        diff = node.number("setdifferential", 0.0) or 0.0
        if (
            eng_type == "c_ethelicopter"
            and roll_in == "pithrottle"
            and pure != "1"
            and diff > 0.0
        ):
            matches.append((node, ancestors))
    if len(matches) != 1:
        raise ValueError(
            f"{root_name}: expected exact 1 main c_ETHelicopter rotor, found {len(matches)}: "
            f"{[m[0].name for m in matches]}"
        )
    return matches[0]


def select_rocket_engine(db: bf2.TemplateDb, root_name: str) -> tuple[bf2.Template, tuple] | None:
    """Select optional auxiliary lift engine (`c_ETRocket`, `startAutoRotateOnEnter == 1`)."""
    matches: list[tuple[bf2.Template, tuple]] = []
    for node, ancestors in db.walk(root_name):
        if node.kind.lower() != "engine":
            continue
        eng_type = (node.props.get("setenginetype") or "").strip().lower()
        auto_rot = (node.props.get("startautorotateonenter") or "0").strip()
        if eng_type == "c_etrocket" and auto_rot == "1":
            matches.append((node, ancestors))
    if len(matches) > 1:
        raise ValueError(
            f"{root_name}: expected at most 1 c_ETRocket engine, found {len(matches)}"
        )
    return matches[0] if matches else None


def is_tiltrotor(db: bf2.TemplateDb, root_name: str) -> bool:
    """Return True if the airframe pairs tiltrotor nacelles / c_ETPlane propulsion."""
    if root_name.lower().removesuffix("_bf2") == "us_the_mv22":
        return True
    has_plane = any(
        node.kind.lower() == "engine"
        and (node.props.get("setenginetype") or "").strip().lower() == "c_etplane"
        for node, _ in db.walk(root_name)
    )
    return has_plane


def resolve_heli_label(template_id: str, root: bf2.Template) -> str:
    """Resolve short display label via curated table -> HUD name -> stem token."""
    key = template_id.lower()
    if key in HELI_LABELS:
        return HELI_LABELS[key]
    base = key.removesuffix("_bf2")
    if base in HELI_LABELS:
        return HELI_LABELS[base]
    hud = (root.props.get("vehiclehud.hudname") or root.props.get("displayname") or "").strip()
    if hud:
        stripped = re.sub(r"^(?:US|UK|GB|RU|CH|PLA|CF|GER|FR|NL|MEC|IDF|NVA|PL|SAF|ARG)\s+", "", hud)
        if stripped:
            return stripped
    stem = re.sub(r"^[a-z0-9]+_(?:the|ahe)_", "", base)
    return stem.replace("_", " ").upper()


def _sample_torque(rpm: float, base_torque: float) -> float:
    f = min(abs(rpm), 1.0) * 100.0
    idx = int(f)
    frac = f - idx
    return (frac * _TORQUE_SAMPLES[idx + 1] + (1.0 - frac) * _TORQUE_SAMPLES[idx]) * base_torque


def _vec3(raw: str | None, default: tuple[float, float, float] = (0.0, 0.0, 0.0)) -> tuple[float, float, float]:
    if not raw:
        return default
    parts = raw.split("/")
    out = []
    for i in range(3):
        try:
            out.append(float(parts[i]))
        except (IndexError, ValueError):
            out.append(default[i])
    return (out[0], out[1], out[2])


def _mat_rx(deg: float):
    r = math.radians(deg)
    c, s = math.cos(r), math.sin(r)
    return ((1.0, 0.0, 0.0), (0.0, c, s), (0.0, -s, c))


def _mat_ry(deg: float):
    r = math.radians(deg)
    c, s = math.cos(r), math.sin(r)
    return ((c, 0.0, -s), (0.0, 1.0, 0.0), (s, 0.0, c))


def _mat_rz(deg: float):
    r = math.radians(deg)
    c, s = math.cos(r), math.sin(r)
    return ((c, s, 0.0), (-s, c, 0.0), (0.0, 0.0, 1.0))


def _mul_m3(a, b):
    return tuple(
        tuple(sum(a[r][k] * b[k][c] for k in range(3)) for c in range(3))
        for r in range(3)
    )


def _rot_bf2(yaw: float, pitch: float, roll: float):
    # DirectX 9 left-handed row-vector rotation: Rz(roll) * Rx(pitch) * Ry(yaw)
    return _mul_m3(_mul_m3(_mat_rz(roll), _mat_rx(pitch)), _mat_ry(yaw))


class _EngineState:
    """Refractor 2 `Engine` state for `c_ETHelicopter` (33) and `c_ETRocket` (17)."""

    def __init__(self, tpl: bf2.Template, mast_pitch_deg: float, is_rocket: bool = False):
        self.is_rocket = is_rocket
        self.mast_pitch = mast_pitch_deg
        self.torque = tpl.number("settorque", 60.0)
        self.diff = tpl.number("setdifferential", 10.0)
        gr_str = tpl.props.get("setgearratios", "")
        gr_parts = [float(x) for x in gr_str.split()] if gr_str else []
        self.gear_ratio = gr_parts[4] if len(gr_parts) >= 5 else DEFAULT_GEAR_RATIO
        self.hsm = tpl.number("horizontalspeedmagnifier", 1.0)
        self.max_rot_z = _vec3(tpl.props.get("setmaxrotation"))[2]
        self.min_rot_z = _vec3(tpl.props.get("setminrotation"))[2]
        self.acc_z = _vec3(tpl.props.get("setacceleration"))[2]
        self.max_spd_z = _vec3(tpl.props.get("setmaxspeed"))[2]
        self.auto_reset = (tpl.props.get("setautomaticreset") or "0").strip() == "1"
        self.def_aoa = tpl.number("defaultangleofattack", 0.0)
        self.max_aoa = tpl.number("maxangleofattack", 20.0)
        self.atk_spd = tpl.number("attackspeed", 0.0)
        self.no_prop_spd = tpl.number("nopropellereffectatspeed", 500.0)
        self.no_perp_spd = tpl.number("noeffectatperpspeed", 10000.0)
        self.damp_h_vel = tpl.number("damphorizontalvel", 0.0)
        self.damp_h_fac = tpl.number("damphorizontalvelfactor", 0.0)
        self.damp_h_ang = tpl.number("horizontaldampangle", -1.0)
        self.damp_h_ang_fac = tpl.number("horizontaldampanglefactor", 1.0)
        self.can_rev = (tpl.props.get("canreverse") or "1").strip() == "1"
        self.rot_z = 0.0
        self.rot_spd_z = 0.0
        self.rpm = 0.0
        self.angle = 0.0
        self.fb = 0.0

    def reset(self) -> None:
        self.rot_z = 0.0
        self.rot_spd_z = 0.0
        self.rpm = 0.0
        self.angle = 0.0
        self.fb = 0.0

    def snapshot(self) -> tuple[float, float, float, float, float]:
        return (self.rot_z, self.rot_spd_z, self.rpm, self.angle, self.fb)

    def restore(self, state: tuple[float, float, float, float, float]) -> None:
        self.rot_z, self.rot_spd_z, self.rpm, self.angle, self.fb = state

    def settle(self, throttle_in: float = 1.0) -> None:
        self.reset()
        self.rot_z = self.max_rot_z
        fwd = _rot_bf2(0.0, self.mast_pitch, 0.0)[2]
        for _ in range(240):
            self.step(throttle_in, 0.0, fwd, 0.0, 0.0, 0.0)

    def step(
        self,
        throttle_in: float,
        pitch_deg: float,
        fwd_vec: tuple[float, float, float],
        vx: float,
        vy: float,
        vz: float,
    ) -> tuple[float, float, float, float]:
        uz = throttle_in
        if not self.can_rev and self.acc_z * uz < 0.0:
            uz = 0.0

        if self.is_rocket:
            rot_in_z = 1.0
        else:
            direction = 1.0 if self.acc_z > 0.0 else -1.0
            wanted = math.radians(
                self.def_aoa + max(-1.0, min(1.0, direction * uz)) * (self.max_aoa - self.def_aoa)
            )
            if self.atk_spd > 0.0:
                step_ang = math.radians(self.atk_spd) * DT
                if self.angle <= wanted:
                    self.angle = min(wanted, self.angle + step_ang)
                else:
                    self.angle = max(wanted, self.angle - step_ang)
            else:
                self.angle = wanted
            rot_in_z = direction

        if self.acc_z != 0.0 and self.max_spd_z != 0.0:
            if self.auto_reset:
                target = (rot_in_z if self.acc_z > 0.0 else -rot_in_z) * self.max_rot_z
                step = abs(self.acc_z) * DT
                self.rot_z = min(target, self.rot_z + step) if target > self.rot_z else max(target, self.rot_z - step)
            else:
                target = (rot_in_z if self.acc_z > 0.0 else -rot_in_z) * self.max_spd_z
                step = abs(self.acc_z) * DT
                self.rot_spd_z = (
                    min(target, self.rot_spd_z + step)
                    if target > self.rot_spd_z
                    else max(target, self.rot_spd_z - step)
                )
                self.rot_z += self.rot_spd_z * DT
            self.rot_z = max(self.min_rot_z, min(self.max_rot_z, self.rot_z))

        turn_ratio = self.rot_z / self.max_rot_z if self.max_rot_z != 0.0 else 0.0
        next_in = max(-1.0, min(1.2, self.rpm + 0.05 * (turn_ratio - self.fb - 0.5 * self.rpm)))
        if abs(next_in) < 0.01:
            next_in = 0.0
        self.rpm = next_in
        self.fb = 0.0

        fx, fy, fz = fwd_vec
        current_ratio = 3.5 * self.diff / self.gear_ratio
        cur_torque = _sample_torque(self.rpm, self.torque)

        if not self.is_rocket:
            flow = fx * vx + fy * vy + fz * vz
            v_eng = abs(self.rpm) * 0.1 + abs(self.rpm) * self.rpm
            fb_ratio = current_ratio * v_eng / cur_torque
            self.fb = max(-1.25, min(1.25, fb_ratio * 0.99))
            if abs(self.fb) < 0.001:
                self.fb = 0.0

            force_scalar = (
                -flow * (abs(self.angle) + 1.0) / self.no_prop_spd
                + (current_ratio * v_eng) * self.angle
            )
            perp_ratio = min(1.0, max(0.0, math.hypot(vx, vz) / self.no_perp_spd))
            force_scalar *= 1.0 - perp_ratio
            if self.rpm < 1.1920929e-7:
                force_scalar *= 0.05

            ax, ay, az = fx * force_scalar, fy * force_scalar, fz * force_scalar
            if force_scalar < FORCE_REG_LIMIT and self.damp_h_ang > 0.0:
                vh = math.hypot(vx, vz)
                if vh < self.damp_h_vel:
                    if vh > 0.01:
                        half = 0.5 * self.damp_h_vel
                        damp = (
                            self.damp_h_fac * vh
                            if vh <= half
                            else self.damp_h_fac * (self.damp_h_vel - vh)
                        )
                        ax += (vx / vh) * damp
                        az += (vz / vh) * damp
                    ang_lim = math.radians(self.damp_h_ang)
                    ang = math.acos(max(0.0, min(1.0, math.cos(math.radians(pitch_deg)))))
                    if ang < ang_lim:
                        hf = math.sin(
                            (ang * (math.pi * 0.5 / ang_lim / self.damp_h_ang_fac))
                            % (2.0 * math.pi)
                        )
                        ax = fx * hf * force_scalar
                        az = fz * hf * force_scalar
            if self.rpm > 1.1920929e-7:
                extra = (self.hsm - 1.0) * force_scalar
                ax += fx * extra
                az += fz * extra
            return ax, ay, az, force_scalar

        # c_ETRocket (17 = 0x10 | 0x01): constant-RPM auto-rotating auxiliary lift
        flow = vx * fx + vy * fy + vz * fz
        rel_in = self.rpm - flow / self.no_prop_spd
        scalar = abs(self.rpm) * 0.1 + abs(rel_in) * rel_in
        fb_ratio = current_ratio * scalar / cur_torque
        self.fb = fb_ratio * 0.99
        if abs(self.fb) < 0.001:
            self.fb = 0.0
        s = current_ratio * scalar
        return fx * s, fy * s, fz * s, s


def _collect_airframe(db: bf2.TemplateDb, mesh_index: MeshIndex, root: bf2.Template):
    mass = root.number("mass", 1000.0) or 1000.0
    drag = root.number("drag", 0.0) or 0.0
    drag_mod = _vec3(root.props.get("dragmodifier"), (1.0, 1.0, 1.0))
    grav_mod = root.number("gravitymodifier", 1.0) or 1.0
    inertia_mod = _vec3(root.props.get("inertiamodifier"), (1.0, 1.0, 1.0))

    mesh_path = mesh_index.resolve(root)
    bbox = read_collisionmesh_aabb(mesh_index.fs.read(mesh_path))
    w, h, d = bbox
    inv_ix = 3.0 / (h * h + d * d) / (1.5 * inertia_mod[0])
    area_x = 0.25 * 3.14 * h * d * drag_mod[0]
    area_y = 0.25 * 3.14 * d * w * drag_mod[1]
    area_z = 0.25 * 3.14 * h * w * drag_mod[2]

    main_node, main_anc = select_main_rotor(db, root.name)
    mast_pitch = sum(_vec3(inst.get("setrotation"))[1] for _, inst in main_anc)
    main_eng = _EngineState(main_node, mast_pitch, is_rocket=False)

    lever = 1.5
    if len(main_anc) > 1:
        rh_max_p = _vec3(main_anc[1][0].props.get("setmaxrotation"))[1]
        rh_pos_y = _vec3(main_anc[1][1].get("setposition"))[1]
        cand_lever = abs(rh_pos_y) * math.sin(math.radians(abs(rh_max_p)))
        if cand_lever > 0.05:
            lever = cand_lever

    rkt_pair = select_rocket_engine(db, root.name)
    rkt_eng = None
    if rkt_pair is not None:
        rkt_node, rkt_anc = rkt_pair
        rkt_mast = sum(_vec3(inst.get("setrotation"))[1] for _, inst in rkt_anc)
        rkt_eng = _EngineState(rkt_node, rkt_mast, is_rocket=True)

    wings = []
    for node, anc in db.walk(root.name):
        if node.kind.lower() != "wing":
            continue
        wl = (node.number("setwinglift", 0.0) or 0.0) + (node.number("setflaplift", 0.0) or 0.0)
        if wl == 0.0:
            continue
        m_w = ((1.0, 0.0, 0.0), (0.0, 1.0, 0.0), (0.0, 0.0, 1.0))
        pos_w = (0.0, 0.0, 0.0)
        for _, inst in anc:
            r = _vec3(inst.get("setrotation"))
            m_w = _mul_m3(_rot_bf2(r[0], r[1], r[2]), m_w)
            p = _vec3(inst.get("setposition"))
            pos_w = (pos_w[0] + p[0], pos_w[1] + p[1], pos_w[2] + p[2])
        wings.append((wl, m_w, pos_w))

    return {
        "mass": mass,
        "drag": drag,
        "grav_mod": grav_mod,
        "bbox": bbox,
        "inv_ix": inv_ix,
        "lever": lever,
        "areas": (area_x, area_y, area_z),
        "main_eng": main_eng,
        "rkt_eng": rkt_eng,
        "wings": wings,
    }


def _apply_wings_and_drag(
    af: dict,
    m_body,
    wing_normals: list[tuple[float, tuple[float, float, float], tuple[float, float, float]]],
    vx: float,
    vy: float,
    vz: float,
    ax: float,
    ay: float,
    az: float,
) -> tuple[float, float, float, float]:
    bx, by, bz = m_body[0], m_body[1], m_body[2]
    alpha_x = 0.0
    spd = math.sqrt(vx * vx + vy * vy + vz * vz)
    if spd > 0.0:
        ux, uy, uz = vx / spd, vy / spd, vz / spd
        for wl, (nx, ny, nz), (wx, wy, wz) in wing_normals:
            dot = max(-1.0, min(1.0, ux * nx + uy * ny + uz * nz))
            deg = math.degrees(math.asin(dot))
            curve = ((45.0 - abs(deg)) * deg / 506.25) if abs(deg) < 45.0 else 0.0
            f = max(-200.0, min(200.0, (curve * 0.75 + dot * 0.25) * spd * spd * (ENGINE_GRAVITY * wl / -9.82) * 0.0025))
            fx_w, fy_w, fz_w = -f * nx, -f * ny, -f * nz
            ax += fx_w
            ay += fy_w
            az += fz_w
            ry_w = bx[1] * wx + by[1] * wy + bz[1] * wz
            rz_w = bx[2] * wx + by[2] * wy + bz[2] * wz
            alpha_x += (ry_w * fz_w - rz_w * fy_w) * af["inv_ix"]

        drag = af["drag"]
        if drag > 0.0:
            area_x, area_y, area_z = af["areas"]
            dscale = spd * drag / af["mass"]
            px_s = (vx * bx[0] + vy * bx[1] + vz * bx[2]) * dscale * area_x
            py_s = (vx * by[0] + vy * by[1] + vz * by[2]) * dscale * area_y
            pz_s = (vx * bz[0] + vy * bz[1] + vz * bz[2]) * dscale * area_z
            dx = bx[0] * px_s + by[0] * py_s + bz[0] * pz_s
            dy = bx[1] * px_s + by[1] * py_s + bz[1] * pz_s
            dz = bx[2] * px_s + by[2] * py_s + bz[2] * pz_s
            ax -= min(abs(vx) * 30.0, abs(dx)) * (1.0 if dx >= 0.0 else -1.0)
            ay -= min(abs(vy) * 30.0, abs(dy)) * (1.0 if dy >= 0.0 else -1.0)
            az -= min(abs(vz) * 30.0, abs(dz)) * (1.0 if dz >= 0.0 else -1.0)

    return ax, ay, az, alpha_x


def simulate_heli_profile(
    db: bf2.TemplateDb,
    mesh_index: MeshIndex,
    template_id: str,
) -> dict:
    """Run the 30 Hz Refractor 2 simulation for one transport helicopter template."""
    root = db.get(template_id) or db.get(template_id.removesuffix("_bf2"))
    if root is None:
        raise ValueError(f"missing template {template_id!r} in TemplateDb")

    label = resolve_heli_label(template_id, root)
    if is_tiltrotor(db, root.name):
        return {
            "label": label,
            **TILTROTOR_FALLBACK,
            "architecture": "tiltrotor",
            "source": "fallback:tiltrotor_transition",
            "reference": {
                "mass_kg": round(root.number("mass", 0.0) or 0.0, 2),
                "drag": round(root.number("drag", 0.0) or 0.0, 4),
            },
        }

    af = _collect_airframe(db, mesh_index, root)
    main_eng: _EngineState = af["main_eng"]
    rkt_eng: _EngineState | None = af["rkt_eng"]
    grav_abs = abs(ENGINE_GRAVITY * af["grav_mod"])

    # 1. Cold-start rotor spool-up to hover liftoff threshold
    main_eng.reset()
    if rkt_eng:
        rkt_eng.reset()
    fwd0_m = _rot_bf2(0.0, main_eng.mast_pitch, 0.0)[2]
    fwd0_r = _rot_bf2(0.0, rkt_eng.mast_pitch, 0.0)[2] if rkt_eng else None
    spool_s = None
    for tick in range(3600):
        _, ay, _, _ = main_eng.step(1.0, 0.0, fwd0_m, 0.0, 0.0, 0.0)
        if rkt_eng:
            _, ry, _, _ = rkt_eng.step(1.0, 0.0, fwd0_r, 0.0, 0.0, 0.0)
            ay += ry
        if ay > grav_abs:
            spool_s = tick * DT
            break
    if spool_s is None:
        raise ValueError(f"{template_id}: rotor failed to reach hover lift within 120 s")

    # 2. Level hover throttle (bisection at settled RPM, theta = 0, v = 0)
    # RPM and rot_z at v = 0 are independent of throttle_in (which sets collective AoA),
    # so settling once at 1.0 and evaluating throttle via a single angle step is exact.
    main_eng.settle(1.0)
    settled_main = main_eng.snapshot()
    if rkt_eng:
        rkt_eng.settle(1.0)
        settled_rkt = rkt_eng.snapshot()
    else:
        settled_rkt = None

    lo, hi = 0.0, 1.0
    for _ in range(28):
        mid = 0.5 * (lo + hi)
        main_eng.restore(settled_main)
        main_eng.angle = math.radians(
            main_eng.def_aoa + max(-1.0, min(1.0, (1.0 if main_eng.acc_z > 0.0 else -1.0) * mid)) * (main_eng.max_aoa - main_eng.def_aoa)
        )
        _, ay, _, _ = main_eng.step(mid, 0.0, fwd0_m, 0.0, 0.0, 0.0)
        if rkt_eng and settled_rkt is not None:
            rkt_eng.restore(settled_rkt)
            _, ry, _, _ = rkt_eng.step(mid, 0.0, fwd0_r, 0.0, 0.0, 0.0)
            ay += ry
        if ay >= grav_abs:
            hi = mid
        else:
            lo = mid
    hover_throttle = 0.5 * (lo + hi)

    def eval_steady_pitch(pitch_deg: float, n_ticks: int = 450) -> tuple[float, float]:
        main_eng.restore(settled_main)
        if rkt_eng and settled_rkt is not None:
            rkt_eng.restore(settled_rkt)
        fwd_m = _rot_bf2(0.0, pitch_deg + main_eng.mast_pitch, 0.0)[2]
        fwd_r = _rot_bf2(0.0, pitch_deg + rkt_eng.mast_pitch, 0.0)[2] if rkt_eng else None
        m_body = _rot_bf2(0.0, pitch_deg, 0.0)
        wing_normals = [(wl, _mul_m3(mr, m_body)[1], pw) for wl, mr, pw in af["wings"]]
        vx, vy, vz, ay_g = 0.0, 0.0, 0.0, 0.0
        for _ in range(n_ticks):
            ax, ay, az, _ = main_eng.step(1.0, pitch_deg, fwd_m, vx, vy, vz)
            if rkt_eng:
                rx, ry, rz, _ = rkt_eng.step(1.0, pitch_deg, fwd_r, vx, vy, vz)
                ax += rx
                ay += ry
                az += rz
            ax, ay, az, _ = _apply_wings_and_drag(af, m_body, wing_normals, vx, vy, vz, ax, ay, az)
            ay += ay_g
            amag = math.sqrt(ax * ax + ay * ay + az * az)
            if amag > MAX_ACCEL:
                s = MAX_ACCEL / amag
                ax *= s
                ay *= s
                az *= s
            vx = (vx + ax * DT) * POS_DAMPING
            vy = (vy + ay * DT) * POS_DAMPING
            vz = (vz + az * DT) * POS_DAMPING
            ay_g = ENGINE_GRAVITY * af["grav_mod"]
        return vz, vy

    # 3. Vertical climb rate (level pitch = 0) and level cruise speed (pitch sweep)
    _, climb_mps = eval_steady_pitch(0.0, 450)
    best_vz, best_p = 0.0, 0.0
    for p_int in range(0, 45):
        vz, vy = eval_steady_pitch(float(p_int), 420)
        if vy >= -0.05 and vz > best_vz:
            best_vz, best_p = vz, float(p_int)
        elif p_int > 2 and vy < -0.5:
            break
    # Sub-degree refinement around best_p
    for delta in (-0.5, -0.25, 0.25, 0.5):
        p_cand = max(0.0, best_p + delta)
        vz, vy = eval_steady_pitch(p_cand, 450)
        if vy >= -0.05 and vz > best_vz:
            best_vz, best_p = vz, p_cand
    cruise_mps = best_vz

    # 4. 3-DOF longitudinal takeoff acceleration (hover -> cruise pitch)
    main_eng.settle(1.0)
    if rkt_eng:
        rkt_eng.settle(1.0)
    theta, omega = 0.0, 0.0
    vx, vy, vz, z_dist, ay_g = 0.0, 0.0, 0.0, 0.0, 0.0
    acc_ticks = 450
    for _ in range(acc_ticks):
        cyc = max(-1.0, min(1.0, (best_p - theta) * 0.3 - math.degrees(omega) * 0.1))
        fwd_m = _rot_bf2(0.0, theta + main_eng.mast_pitch, 0.0)[2]
        ax, ay, az, f_main = main_eng.step(1.0, theta, fwd_m, vx, vy, vz)
        if rkt_eng:
            fwd_r = _rot_bf2(0.0, theta + rkt_eng.mast_pitch, 0.0)[2]
            rx, ry, rz, _ = rkt_eng.step(1.0, theta, fwd_r, vx, vy, vz)
            ax += rx
            ay += ry
            az += rz
        alpha_x = (cyc * af["lever"] * f_main) * af["inv_ix"]
        m_body = _rot_bf2(0.0, theta, 0.0)
        wing_normals = [(wl, _mul_m3(mr, m_body)[1], pw) for wl, mr, pw in af["wings"]]
        ax, ay, az, w_alpha = _apply_wings_and_drag(af, m_body, wing_normals, vx, vy, vz, ax, ay, az)
        alpha_x += w_alpha
        ay += ay_g
        amag = math.sqrt(ax * ax + ay * ay + az * az)
        if amag > MAX_ACCEL:
            s = MAX_ACCEL / amag
            ax *= s
            ay *= s
            az *= s
        omega = (omega + alpha_x * DT) * ROT_DAMPING
        theta += math.degrees(omega * DT)
        old_vz = vz
        vx = (vx + ax * DT) * POS_DAMPING
        vy = (vy + ay * DT) * POS_DAMPING
        vz = (vz + az * DT) * POS_DAMPING
        z_dist += 0.5 * (old_vz + vz) * DT
        ay_g = ENGINE_GRAVITY * af["grav_mod"]

    dt_pen = max(0.2, acc_ticks * DT - z_dist / cruise_mps)
    accel_mps2 = 0.5 * cruise_mps / dt_pen

    # 5. 3-DOF nose-up flare deceleration (-15 deg target pitch, 0.3 collective)
    main_eng.settle(0.3)
    if rkt_eng:
        rkt_eng.settle(0.3)
    theta, omega = best_p, 0.0
    vx, vy, vz, z_stop = 0.0, 0.0, cruise_mps, 0.0
    ay_g = ENGINE_GRAVITY * af["grav_mod"]
    for _ in range(600):
        cyc = max(-1.0, min(1.0, (-15.0 - theta) * 0.3 - math.degrees(omega) * 0.1))
        fwd_m = _rot_bf2(0.0, theta + main_eng.mast_pitch, 0.0)[2]
        ax, ay, az, f_main = main_eng.step(0.3, theta, fwd_m, vx, vy, vz)
        if rkt_eng:
            fwd_r = _rot_bf2(0.0, theta + rkt_eng.mast_pitch, 0.0)[2]
            rx, ry, rz, _ = rkt_eng.step(0.3, theta, fwd_r, vx, vy, vz)
            ax += rx
            ay += ry
            az += rz
        alpha_x = (cyc * af["lever"] * f_main) * af["inv_ix"]
        m_body = _rot_bf2(0.0, theta, 0.0)
        wing_normals = [(wl, _mul_m3(mr, m_body)[1], pw) for wl, mr, pw in af["wings"]]
        ax, ay, az, w_alpha = _apply_wings_and_drag(af, m_body, wing_normals, vx, vy, vz, ax, ay, az)
        alpha_x += w_alpha
        ay += ay_g
        amag = math.sqrt(ax * ax + ay * ay + az * az)
        if amag > MAX_ACCEL:
            s = MAX_ACCEL / amag
            ax *= s
            ay *= s
            az *= s
        omega = (omega + alpha_x * DT) * ROT_DAMPING
        theta += math.degrees(omega * DT)
        old_vz = vz
        vx = (vx + ax * DT) * POS_DAMPING
        vy = (vy + ay * DT) * POS_DAMPING
        vz = (vz + az * DT) * POS_DAMPING
        z_stop += 0.5 * (old_vz + vz) * DT
        ay_g = ENGINE_GRAVITY * af["grav_mod"]
        if vz <= 0.5:
            break
    decel_mps2 = 0.5 * cruise_mps * cruise_mps / max(1.0, z_stop)

    arch = "hybrid_rocket" if rkt_eng is not None else "pure_heli"
    return {
        "label": label,
        "cruise_mps": round(cruise_mps, 2),
        "accel_mps2": round(accel_mps2, 2),
        "decel_mps2": round(decel_mps2, 2),
        "climb_mps": round(climb_mps, 2),
        "spool_s": round(spool_s, 2),
        "architecture": arch,
        "source": "sim:pr-1.9.0.1",
        "reference": {
            "mass_kg": round(af["mass"], 2),
            "drag": round(af["drag"], 4),
            "hover_throttle": round(hover_throttle, 3),
            "colmesh_bbox_m": [round(x, 3) for x in af["bbox"]],
        },
    }
