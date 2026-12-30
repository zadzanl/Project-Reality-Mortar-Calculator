"""Unit and catalog validation tests for ``tools/extract-game-data/heli_sim.py``."""

from __future__ import annotations

import math
import struct
import sys
import tomllib
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
sys.path.insert(0, str(HERE))

import bf2  # noqa: E402
import heli_sim  # noqa: E402

EXPECTED_GROUP_B = frozenset(
    {
        "ch_the_mi171e",
        "fr_the_nh90",
        "fr_the_nh90_navy",
        "gb_the_lynx",
        "gb_the_lynx_alt",
        "gb_the_lynx_l7a2",
        "gb_the_lynx_l7a2_alt",
        "ger_the_nh90",
        "nl_the_nh90",
        "pl_the_sokol",
        "ru_the_ka29t",
        "ru_the_ka29t_gatling",
        "ru_the_mi8amtsh",
    }
)


def _pack_col_channel(
    version: int,
    col_type: int,
    verts: list[tuple[float, float, float]],
    faces: list[tuple[int, int, int]],
    bbox_min: tuple[float, float, float] | None = None,
    bbox_max: tuple[float, float, float] | None = None,
    bsp_flag: int = 0x31,
) -> bytes:
    if bbox_min is None:
        bbox_min = tuple(min(v[i] for v in verts) for i in range(3))
    if bbox_max is None:
        bbox_max = tuple(max(v[i] for v in verts) for i in range(3))

    chunks: list[bytes] = []
    if version >= 9:
        chunks.append(struct.pack("<I", col_type))
    chunks.append(struct.pack("<I", len(faces)))
    for v0, v1, v2 in faces:
        chunks.append(struct.pack("<HHHH", v0, v1, v2, 0))
    chunks.append(struct.pack("<I", len(verts)))
    for x, y, z in verts:
        chunks.append(struct.pack("<fff", x, y, z))
    for i in range(len(verts)):
        chunks.append(struct.pack("<H", i))
    chunks.append(struct.pack("<3f3f", *bbox_min, *bbox_max))
    chunks.append(struct.pack("<B", bsp_flag))
    if bsp_flag == 0x31:
        chunks.append(struct.pack("<6f", *bbox_min, *bbox_max))
        chunks.append(struct.pack("<I", 0))  # num_bsp_nodes
        chunks.append(struct.pack("<I", 0))  # num_face_refs
        if version >= 10:
            chunks.append(struct.pack("<I", 0))  # num_adj
    return b"".join(chunks)


def _build_colmesh(
    version: int,
    subgeoms: list[list[tuple[int, list[tuple[float, float, float]], list[tuple[int, int, int]], tuple[float, float, float] | None, tuple[float, float, float] | None]]],
    bsp_flag: int = 0x31,
) -> bytes:
    chunks = [struct.pack("<III", 0, version, 1), struct.pack("<I", len(subgeoms))]
    for sg in subgeoms:
        chunks.append(struct.pack("<I", len(sg)))
        for col_type, verts, faces, bmin, bmax in sg:
            chunks.append(_pack_col_channel(version, col_type, verts, faces, bmin, bmax, bsp_flag))
    return b"".join(chunks)


class _DummyFs:
    files: dict = {}


def _make_dummy_db() -> bf2.TemplateDb:
    db = bf2.TemplateDb(_DummyFs())  # type: ignore[arg-type]

    def add(kind: str, name: str, props: dict[str, str], children: list[str] | None = None) -> None:
        tpl = bf2.Template(name, kind, f"objects/vehicles/air/{name}/{name}.tweak")
        tpl.props.update(props)
        for ch in children or ():
            tpl.children.append([ch, {}])
        db.templates[name] = tpl

    add("PlayerControlObject", "test_heli", {"mass": "5000"}, ["dummy_main", "taxi_eng", "tail_eng", "real_rotor", "rkt_eng"])
    add(
        "Engine",
        "dummy_main",
        {
            "setenginetype": "c_ETHelicopter",
            "setinputtoroll": "PIThrottle",
            "purerotational": "0",
            "setdifferential": "0",
        },
    )
    add(
        "Engine",
        "taxi_eng",
        {
            "setenginetype": "c_ETHelicopter",
            "setinputtoroll": "PIPitch",
            "purerotational": "0",
            "setdifferential": "1.0",
        },
    )
    add(
        "Engine",
        "tail_eng",
        {
            "setenginetype": "c_ETHelicopter",
            "setinputtoroll": "PIYaw",
            "purerotational": "1",
            "setdifferential": "40",
        },
    )
    add(
        "Engine",
        "real_rotor",
        {
            "setenginetype": "c_ETHelicopter",
            "setinputtoroll": "PIThrottle",
            "purerotational": "0",
            "setdifferential": "180",
            "settorque": "80",
        },
    )
    add(
        "Engine",
        "rkt_eng",
        {
            "setenginetype": "c_ETRocket",
            "startautorotateonenter": "1",
            "setdifferential": "65",
            "settorque": "35",
        },
    )
    return db


class ColmeshParserTests(unittest.TestCase):
    def test_parses_v8_v9_v10_and_prefers_col1_over_col0_col2(self) -> None:
        verts_c0 = [(0.0, 0.0, 0.0), (2.0, 0.0, 0.0), (0.0, 3.0, 4.0)]
        verts_c1 = [(-1.5, 0.0, -2.0), (1.5, 0.0, -2.0), (0.0, 4.0, 6.0)]
        faces = [(0, 1, 2)]

        for ver in (8, 9, 10):
            # subgeom[0] non-empty
            blob = _build_colmesh(
                ver,
                [[(0, verts_c0, faces, None, None), (1, verts_c1, faces, None, None)]],
            )
            dims = heli_sim.read_collisionmesh_aabb(blob)
            self.assertAlmostEqual(dims[0], 3.0, places=5)
            self.assertAlmostEqual(dims[1], 4.0, places=5)
            self.assertAlmostEqual(dims[2], 8.0, places=5)

    def test_selects_subgeom1_when_subgeom0_empty_without_merging_wreck(self) -> None:
        verts_intact = [(-1.0, 0.0, -4.0), (1.0, 0.0, -4.0), (0.0, 3.5, 4.0)]
        verts_wreck = [(-9.0, 0.0, -9.0), (9.0, 0.0, -9.0), (0.0, 9.0, 9.0)]
        faces = [(0, 1, 2)]
        blob = _build_colmesh(
            10,
            [
                [],
                [(0, verts_wreck, faces, None, None), (1, verts_intact, faces, None, None)],
                [(1, verts_wreck, faces, None, None)],
            ],
            bsp_flag=0x30,
        )
        dims = heli_sim.read_collisionmesh_aabb(blob)
        self.assertEqual(tuple(round(x, 4) for x in dims), (2.0, 3.5, 8.0))

    def test_falls_back_to_col0_then_col2_when_col1_missing(self) -> None:
        verts = [(0.0, 0.0, 0.0), (5.0, 0.0, 0.0), (0.0, 2.0, 7.0)]
        faces = [(0, 1, 2)]
        blob = _build_colmesh(10, [[(2, verts, faces, None, None)]])
        self.assertEqual(tuple(round(x, 4) for x in heli_sim.read_collisionmesh_aabb(blob)), (5.0, 2.0, 7.0))

    def test_rejects_malformed_colmesh_inputs(self) -> None:
        verts = [(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (0.0, 2.0, 3.0)]
        faces = [(0, 1, 2)]
        valid = _build_colmesh(10, [[(1, verts, faces, None, None)]])

        # Truncated
        with self.assertRaises(ValueError):
            heli_sim.read_collisionmesh_aabb(valid[:8])
        with self.assertRaises(ValueError):
            heli_sim.read_collisionmesh_aabb(valid[:-1])

        # Trailing byte
        with self.assertRaises(ValueError):
            heli_sim.read_collisionmesh_aabb(valid + b"\x00")

        # Bad magic / version
        with self.assertRaises(ValueError):
            heli_sim.read_collisionmesh_aabb(struct.pack("<III", 1, 10, 1))
        with self.assertRaises(ValueError):
            heli_sim.read_collisionmesh_aabb(struct.pack("<III", 0, 11, 1))

        # Oversized num_geoms / num_verts
        with self.assertRaises(ValueError):
            heli_sim.read_collisionmesh_aabb(struct.pack("<III", 0, 10, heli_sim.MAX_GEOMS + 1))

        # Out-of-bounds face index
        oob = _build_colmesh(10, [[(1, verts, [(0, 1, 9)], None, None)]])
        with self.assertRaises(ValueError):
            heli_sim.read_collisionmesh_aabb(oob)

        # NaN vertex
        nan_verts = [(math.nan, 0.0, 0.0), (1.0, 0.0, 0.0), (0.0, 2.0, 3.0)]
        with self.assertRaises(ValueError):
            heli_sim.read_collisionmesh_aabb(_build_colmesh(10, [[(1, nan_verts, faces, None, None)]]))

        # Degenerate zero-extent bbox
        flat_verts = [(0.0, 0.0, 0.0), (1.0, 0.0, 0.0), (0.0, 0.0, 3.0)]
        with self.assertRaises(ValueError):
            heli_sim.read_collisionmesh_aabb(_build_colmesh(10, [[(1, flat_verts, faces, None, None)]]))


class EngineSelectionAndLabelTests(unittest.TestCase):
    def test_selects_only_real_main_rotor_and_rocket(self) -> None:
        db = _make_dummy_db()
        main, _ = heli_sim.select_main_rotor(db, "test_heli")
        self.assertEqual(main.name, "real_rotor")

        rkt = heli_sim.select_rocket_engine(db, "test_heli")
        self.assertIsNotNone(rkt)
        self.assertEqual(rkt[0].name, "rkt_eng")

        # Duplicate valid main rotor must raise
        db.templates["real_rotor_2"] = db.templates["real_rotor"].clone()
        db.templates["real_rotor_2"].name = "real_rotor_2"
        db.templates["test_heli"].children.append(["real_rotor_2", {}])
        with self.assertRaises(ValueError):
            heli_sim.select_main_rotor(db, "test_heli")

    def test_label_precedence(self) -> None:
        tpl = bf2.Template("xx_the_custom_heli", "PlayerControlObject", "objects/vehicles/air/x.tweak")
        tpl.props["vehiclehud.hudname"] = "UK Custom Bird"
        self.assertEqual(heli_sim.resolve_heli_label("us_the_uh60", tpl), "UH-60L")
        self.assertEqual(heli_sim.resolve_heli_label("xx_the_custom_heli", tpl), "Custom Bird")
        tpl.props.clear()
        self.assertEqual(heli_sim.resolve_heli_label("xx_the_custom_heli", tpl), "CUSTOM HELI")


class HelicoptersCatalogTests(unittest.TestCase):
    def test_generated_catalog_matches_transports_and_physics_orderings(self) -> None:
        transports = tomllib.loads((REPO / "data" / "transports.toml").read_text(encoding="utf-8"))
        expected_helis = sorted(
            tpl for tpl, meta in transports["transports"].items() if meta.get("kind") == "heli"
        )
        self.assertEqual(len(expected_helis), 63)

        catalog = tomllib.loads((REPO / "data" / "helicopters.toml").read_text(encoding="utf-8"))
        self.assertEqual(catalog["version"], 1)
        helis = catalog["helicopters"]
        self.assertEqual(sorted(helis.keys()), expected_helis)

        pure_count = 0
        hybrid_count = 0
        tilt_count = 0
        for tpl, entry in helis.items():
            self.assertTrue(entry["label"].strip())
            for field in ("cruise_mps", "accel_mps2", "decel_mps2", "climb_mps"):
                val = float(entry[field])
                self.assertTrue(math.isfinite(val) and val > 0.0, f"{tpl}.{field}={val}")
            spool = float(entry["spool_s"])
            self.assertTrue(math.isfinite(spool) and spool >= 0.0, f"{tpl}.spool_s={spool}")

            arch = entry["architecture"]
            if tpl == "us_the_mv22":
                self.assertEqual(arch, "tiltrotor")
                self.assertEqual(entry["source"], "fallback:tiltrotor_transition")
                tilt_count += 1
            elif tpl in EXPECTED_GROUP_B:
                self.assertEqual(arch, "hybrid_rocket")
                self.assertEqual(entry["source"], "sim:pr-1.9.0.1")
                hybrid_count += 1
            else:
                self.assertEqual(arch, "pure_heli")
                self.assertEqual(entry["source"], "sim:pr-1.9.0.1")
                pure_count += 1

            if entry["source"] == "sim:pr-1.9.0.1":
                self.assertGreaterEqual(entry["cruise_mps"], 20.0)
                self.assertLessEqual(entry["cruise_mps"], 90.0)

        self.assertEqual(pure_count, 49)
        self.assertEqual(hybrid_count, 13)
        self.assertEqual(tilt_count, 1)

        # Verified Refractor 2 physical orderings:
        # Note: ch_the_z8 has higher linear accel_mps2 than us_the_mh6 in Refractor 2 because
        # PR:BF2 assigns ch_the_z8 horizontalSpeedMagnifier = 6.0 (vs 4.0 on us_the_mh6),
        # +4 deg forward mast tilt, and drag = 2.0 (capping cruise at ~48 m/s), while
        # Engine::updatePhysics applies thrust without dividing by mass. Meanwhile us_the_mh6
        # clearly beats ch_the_z8 in cruise_mps, climb_mps, and decel_mps2.
        self.assertGreater(helis["gb_the_lynx"]["cruise_mps"], helis["us_the_chinook"]["cruise_mps"])
        self.assertGreater(helis["us_the_mh6"]["cruise_mps"], helis["ch_the_z8"]["cruise_mps"])
        self.assertGreater(helis["us_the_mh6"]["climb_mps"], helis["ch_the_z8"]["climb_mps"])
        self.assertGreater(helis["us_the_mh6"]["decel_mps2"], helis["ch_the_z8"]["decel_mps2"])
        self.assertGreater(helis["us_the_mh6"]["accel_mps2"], helis["ru_the_mi8"]["accel_mps2"])


if __name__ == "__main__":
    unittest.main()
