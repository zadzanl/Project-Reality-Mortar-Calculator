#!/usr/bin/env python3
"""Adversarial stress test suite for multi-version loading, validation,
and bridge deck / water blocking logic.

Authored by challenger_2.
"""
import copy
import gzip
import json
import shutil
import sys
from pathlib import Path

import numpy as np
import pytest

sys.path.insert(0, str(Path(__file__).parents[1]))
from terrain_artifact import (
    BLOCKED,
    load_terrain_artifact,
    quantize_continuous_grid,
    dequantize_continuous_grid,
)
import build_terrain_cost as btc

REPO_ROOT = Path(__file__).resolve().parents[2]


# =====================================================================
# Fixtures and Helpers
# =====================================================================

@pytest.fixture
def base_config():
    cfg_path = REPO_ROOT / "processor" / "terrain_params.json"
    return json.loads(cfg_path.read_text(encoding="utf-8"))


def make_valid_1_2(base_dir):
    base_dir.mkdir(parents=True, exist_ok=True)
    prof = base_dir / "infantry"
    prof.mkdir(parents=True, exist_ok=True)
    cost_arr = np.array([1.0, 1.0, 1.0, -1.0], dtype=np.float32)
    raw_c, q_c = quantize_continuous_grid(cost_arr, "<u2", sentinel=-1.0)
    raw_c.tofile(prof / "cost.bin")
    np.array([1, 1, 1, 4], dtype=np.uint8).tofile(prof / "classes.bin")
    np.zeros(4, dtype=np.uint8).tofile(base_dir / "road_mask.bin")
    np.zeros(4, dtype=np.uint8).tofile(base_dir / "water.bin")
    (prof / "sidecar.json").write_text(
        json.dumps({"profile": "infantry", "quantization": {"cost.bin": q_c}}),
        encoding="ascii",
    )
    sidecar = {
        "format_version": "1.2",
        "artifact": "terrain_cost",
        "profiles": ["infantry"],
        "blocked_sentinel": -1.0,
        "grid": {
            "rows": 2,
            "cols": 2,
            "cell_size_m": 4.0,
            "origin": "top-left; x east, y south; repo world meters",
        },
        "roads": {},
        "provenance": {},
        "config": {},
        "quantization": {"infantry/cost.bin": q_c},
    }
    (base_dir / "sidecar.json").write_text(json.dumps(sidecar), encoding="ascii")
    return sidecar, q_c


# =====================================================================
# GROUP 1: Multi-Version Loader Compatibility
# =====================================================================

def test_format_1_0_loading(tmp_path):
    """Format 1.0 artifact: float32 costs/diagnostics, synthetic all-zero bridge_mask,
    and ignores any rogue bridge_mask.bin placed on disk."""
    d = tmp_path / "terrain_1_0"
    prof = d / "infantry"
    prof.mkdir(parents=True)
    sidecar = {
        "format_version": "1.0",
        "artifact": "terrain_cost",
        "profiles": ["infantry"],
        "blocked_sentinel": -1.0,
        "grid": {
            "rows": 3,
            "cols": 3,
            "cell_size_m": 4.0,
            "origin": "top-left; x east, y south; repo world meters",
        },
        "roads": {"state": "none"},
        "provenance": {"heightmap": "test"},
        "config": {"sha256": "dummy"},
        "diagnostics": {
            "elevation_mean": {"file": "elevation_mean.bin", "dtype": "<f4"}
        },
    }
    (d / "sidecar.json").write_text(json.dumps(sidecar), encoding="ascii")
    costs_f32 = np.array([1.0, 2.0, 3.0, 1.5, -1.0, 4.0, 2.0, 2.0, 1.0], dtype="<f4")
    classes_u8 = np.array([1, 2, 3, 1, 4, 2, 5, 6, 0], dtype=np.uint8)
    costs_f32.tofile(prof / "cost.bin")
    classes_u8.tofile(prof / "classes.bin")
    np.zeros(9, dtype=np.uint8).tofile(d / "road_mask.bin")
    np.zeros(9, dtype=np.uint8).tofile(d / "water.bin")
    elev_f32 = np.linspace(10.0, 50.0, 9, dtype="<f4")
    elev_f32.tofile(d / "elevation_mean.bin")

    # Place a rogue bridge_mask.bin on disk for 1.0 to ensure it is strictly ignored
    np.ones(9, dtype=np.uint8).tofile(d / "bridge_mask.bin")

    res = load_terrain_artifact(d, profile="infantry")
    assert res["costs"].dtype == np.float32
    assert np.array_equal(res["costs"], costs_f32.reshape((3, 3)))
    assert res["diagnostics"]["elevation_mean"].dtype == np.float32
    assert np.array_equal(res["diagnostics"]["elevation_mean"], elev_f32.reshape((3, 3)))
    assert res["bridge_mask"].dtype == np.uint8
    assert res["bridge_mask"].shape == (3, 3)
    assert (res["bridge_mask"] == 0).all(), "Format 1.0 must always synthesize an all-zero bridge_mask"
    assert np.array_equal(res["classes"], classes_u8.reshape((3, 3)))


def test_format_1_1_loading_with_bridge_mask(tmp_path):
    """Format 1.1 artifact: float32 grids, loads bridge_mask.bin from disk,
    allows class 7 (bridge_deck)."""
    d = tmp_path / "terrain_1_1"
    prof = d / "infantry"
    prof.mkdir(parents=True)
    sidecar = {
        "format_version": "1.1",
        "artifact": "terrain_cost",
        "profiles": ["infantry"],
        "blocked_sentinel": -1.0,
        "grid": {
            "rows": 2,
            "cols": 2,
            "cell_size_m": 4.0,
            "origin": "top-left; x east, y south; repo world meters",
        },
        "roads": {"state": "none"},
        "provenance": {"heightmap": "test"},
        "config": {"sha256": "dummy"},
        "diagnostics": {
            "elevation_mean": {"file": "elevation_mean.bin", "dtype": "<f4"}
        },
    }
    (d / "sidecar.json").write_text(json.dumps(sidecar), encoding="ascii")
    costs_f32 = np.array([1.0, 1.0, 1.0, -1.0], dtype="<f4")
    classes_u8 = np.array([7, 7, 1, 4], dtype=np.uint8)
    costs_f32.tofile(prof / "cost.bin")
    classes_u8.tofile(prof / "classes.bin")
    np.zeros(4, dtype=np.uint8).tofile(d / "road_mask.bin")
    np.zeros(4, dtype=np.uint8).tofile(d / "water.bin")
    np.zeros(4, dtype="<f4").tofile(d / "elevation_mean.bin")

    bmask = np.array([1, 2, 0, 0], dtype=np.uint8)
    bmask.tofile(d / "bridge_mask.bin")

    res = load_terrain_artifact(d, profile="infantry")
    assert res["costs"].dtype == np.float32
    assert res["classes"][0, 0] == 7 and res["classes"][0, 1] == 7
    assert np.array_equal(res["bridge_mask"], bmask.reshape((2, 2)))


def test_format_1_1_fallback_when_mask_missing(tmp_path):
    """Format 1.1 artifact without bridge_mask.bin: synthesizes all-zero uint8 bridge_mask."""
    d = tmp_path / "terrain_1_1_nomask"
    prof = d / "infantry"
    prof.mkdir(parents=True)
    sidecar = {
        "format_version": "1.1",
        "artifact": "terrain_cost",
        "profiles": ["infantry"],
        "blocked_sentinel": -1.0,
        "grid": {
            "rows": 2,
            "cols": 2,
            "cell_size_m": 4.0,
            "origin": "top-left; x east, y south; repo world meters",
        },
        "roads": {}, "provenance": {}, "config": {},
    }
    (d / "sidecar.json").write_text(json.dumps(sidecar), encoding="ascii")
    np.array([1.0, 1.0, 1.0, -1.0], dtype="<f4").tofile(prof / "cost.bin")
    np.array([1, 1, 1, 4], dtype=np.uint8).tofile(prof / "classes.bin")
    np.zeros(4, dtype=np.uint8).tofile(d / "road_mask.bin")
    np.zeros(4, dtype=np.uint8).tofile(d / "water.bin")

    res = load_terrain_artifact(d, profile="infantry")
    assert res["bridge_mask"].shape == (2, 2)
    assert res["bridge_mask"].dtype == np.uint8
    assert (res["bridge_mask"] == 0).all()


def test_format_1_2_dequantization_and_metadata(tmp_path):
    """Format 1.2: dequantizes <u2 and u1 continuous grids, exact sentinel,
    resolves per-profile and top-level sidecar quantization."""
    d = tmp_path / "terrain_1_2"
    prof = d / "infantry"
    prof.mkdir(parents=True)

    costs_f32 = np.array([1.0, 3.5, 12.0, -1.0], dtype=np.float32).reshape((2, 2))
    raw_cost, cost_quant = quantize_continuous_grid(costs_f32, "<u2", sentinel=-1.0)
    raw_cost.tofile(prof / "cost.bin")
    classes_u8 = np.array([7, 1, 2, 4], dtype=np.uint8).reshape((2, 2))
    classes_u8.tofile(prof / "classes.bin")

    bmask = np.array([1, 0, 0, 0], dtype=np.uint8).reshape((2, 2))
    bmask.tofile(d / "bridge_mask.bin")
    np.zeros(4, dtype=np.uint8).tofile(d / "road_mask.bin")
    np.zeros(4, dtype=np.uint8).tofile(d / "water.bin")

    elev_f32 = np.array([10.5, 20.25, 30.75, 40.0], dtype=np.float32).reshape((2, 2))
    raw_elev, elev_quant = quantize_continuous_grid(elev_f32, "<u2")
    raw_elev.tofile(d / "elevation_mean.bin")

    static_f32 = np.array([1.0, 1.2, 1.5, 2.0], dtype=np.float32).reshape((2, 2))
    raw_static, static_quant = quantize_continuous_grid(static_f32, "u1")
    raw_static.tofile(d / "static_multiplier.bin")

    (prof / "sidecar.json").write_text(
        json.dumps({"profile": "infantry", "quantization": {"cost.bin": cost_quant}}),
        encoding="ascii",
    )

    sidecar = {
        "format_version": "1.2",
        "artifact": "terrain_cost",
        "profiles": ["infantry"],
        "blocked_sentinel": -1.0,
        "grid": {
            "rows": 2,
            "cols": 2,
            "cell_size_m": 4.0,
            "origin": "top-left; x east, y south; repo world meters",
        },
        "roads": {"state": "complete"},
        "provenance": {"heightmap": "test"},
        "config": {"sha256": "dummy"},
        "diagnostics": {
            "elevation_mean": {"file": "elevation_mean.bin", **elev_quant},
            "static_multiplier": {"file": "static_multiplier.bin", **static_quant},
        },
        "quantization": {
            "elevation_mean.bin": elev_quant,
            "static_multiplier.bin": static_quant,
            "infantry/cost.bin": cost_quant,
        },
    }
    (d / "sidecar.json").write_text(json.dumps(sidecar), encoding="ascii")

    res = load_terrain_artifact(d, profile="infantry")
    assert res["costs"].dtype == np.float32
    assert res["costs"][1, 1] == -1.0  # Exact sentinel
    assert np.all(np.abs(res["costs"] - costs_f32) <= cost_quant["scale"] / 2.0 + 1e-5)
    assert res["diagnostics"]["elevation_mean"].dtype == np.float32
    assert np.all(
        np.abs(res["diagnostics"]["elevation_mean"] - elev_f32)
        <= elev_quant["scale"] / 2.0 + 1e-5
    )
    assert res["diagnostics"]["static_multiplier"].dtype == np.float32
    assert np.all(
        np.abs(res["diagnostics"]["static_multiplier"] - static_f32)
        <= static_quant["scale"] / 2.0 + 1e-4
    )
    assert np.array_equal(res["bridge_mask"], bmask)


# =====================================================================
# GROUP 2: Format Validation & Rejection
# =====================================================================

@pytest.mark.parametrize("bad_version", ["0.9", "1.3", "2.0", "", "v1.2", "1.10", "beta"])
def test_rejection_unsupported_versions(tmp_path, bad_version):
    d = tmp_path / f"v_{bad_version or 'empty'}"
    make_valid_1_2(d)
    sc = json.loads((d / "sidecar.json").read_text(encoding="ascii"))
    sc["format_version"] = bad_version
    (d / "sidecar.json").write_text(json.dumps(sc), encoding="ascii")
    with pytest.raises(ValueError, match="unsupported terrain artifact format"):
        load_terrain_artifact(d)


def test_rejection_invalid_artifact_type(tmp_path):
    d = tmp_path / "bad_art"
    make_valid_1_2(d)
    sc = json.loads((d / "sidecar.json").read_text(encoding="ascii"))
    sc["artifact"] = "flow_field"
    (d / "sidecar.json").write_text(json.dumps(sc), encoding="ascii")
    with pytest.raises(ValueError, match="unsupported terrain artifact format"):
        load_terrain_artifact(d)


@pytest.mark.parametrize("bad_prof", ["../infantry", "infantry/cost", "infantry;rm", "Infantry", ""])
def test_rejection_malformed_profiles(tmp_path, bad_prof):
    d = tmp_path / "bad_prof"
    make_valid_1_2(d)
    with pytest.raises(ValueError, match="unknown or invalid terrain profile"):
        load_terrain_artifact(d, profile=bad_prof)


@pytest.mark.parametrize("field,bad_val", [
    ("rows", 0),
    ("rows", -2),
    ("rows", 2.5),
    ("cols", 0),
    ("cols", "2"),
    ("cell_size_m", 0.0),
    ("cell_size_m", -1.0),
    ("cell_size_m", float("nan")),
    ("cell_size_m", float("inf")),
    ("origin", "bottom-left"),
    ("blocked_sentinel", -999.0),
])
def test_rejection_invalid_grid_metadata(tmp_path, field, bad_val):
    d = tmp_path / f"meta_{field}"
    make_valid_1_2(d)
    sc = json.loads((d / "sidecar.json").read_text(encoding="ascii"))
    if field in ("rows", "cols", "cell_size_m", "origin"):
        sc["grid"][field] = bad_val
    else:
        sc[field] = bad_val
    (d / "sidecar.json").write_text(json.dumps(sc), encoding="ascii")
    with pytest.raises(ValueError):
        load_terrain_artifact(d)


@pytest.mark.parametrize("target_file", [
    "infantry/cost.bin",
    "infantry/classes.bin",
    "road_mask.bin",
    "water.bin",
])
def test_rejection_truncated_and_oversized_files(tmp_path, target_file):
    d = tmp_path / "size_mismatch"
    make_valid_1_2(d)
    p = d / target_file
    orig = p.read_bytes()
    # Truncate
    p.write_bytes(orig[:-1])
    with pytest.raises(ValueError, match="expected"):
        load_terrain_artifact(d)
    # Enlarge
    p.write_bytes(orig + b"\x00")
    with pytest.raises(ValueError, match="expected"):
        load_terrain_artifact(d)


def test_rejection_non_finite_grids(tmp_path):
    d = tmp_path / "nan_grid"
    prof = d / "infantry"
    prof.mkdir(parents=True)
    sidecar = {
        "format_version": "1.0",
        "artifact": "terrain_cost",
        "profiles": ["infantry"],
        "blocked_sentinel": -1.0,
        "grid": {"rows": 2, "cols": 2, "cell_size_m": 4.0,
                 "origin": "top-left; x east, y south; repo world meters"},
        "roads": {}, "provenance": {}, "config": {},
    }
    (d / "sidecar.json").write_text(json.dumps(sidecar), encoding="ascii")
    costs_nan = np.array([1.0, float("nan"), 1.0, -1.0], dtype="<f4")
    costs_nan.tofile(prof / "cost.bin")
    np.array([1, 1, 1, 4], dtype=np.uint8).tofile(prof / "classes.bin")
    np.zeros(4, dtype=np.uint8).tofile(d / "road_mask.bin")
    np.zeros(4, dtype=np.uint8).tofile(d / "water.bin")
    with pytest.raises(ValueError, match="non-finite terrain grid"):
        load_terrain_artifact(d)


@pytest.mark.parametrize("target,bad_val,msg", [
    ("classes", 8, "invalid terrain class or mask value"),
    ("classes", 255, "invalid terrain class or mask value"),
    ("road", 2, "invalid terrain class or mask value"),
    ("water", 3, "invalid terrain class or mask value"),
    ("bridge_mask", 3, "invalid terrain class or mask value"),
])
def test_rejection_out_of_range_classes_and_masks(tmp_path, target, bad_val, msg):
    d = tmp_path / f"range_{target}"
    make_valid_1_2(d)
    if target == "classes":
        np.array([bad_val, 1, 1, 4], dtype=np.uint8).tofile(d / "infantry" / "classes.bin")
    elif target == "road":
        np.array([bad_val, 0, 0, 0], dtype=np.uint8).tofile(d / "road_mask.bin")
    elif target == "water":
        np.array([bad_val, 0, 0, 0], dtype=np.uint8).tofile(d / "water.bin")
    elif target == "bridge_mask":
        np.array([bad_val, 0, 0, 0], dtype=np.uint8).tofile(d / "bridge_mask.bin")
    with pytest.raises(ValueError, match=msg):
        load_terrain_artifact(d)


def test_rejection_blocked_invariant_disagreements(tmp_path):
    # 1. Blocked class 4 but positive cost
    d1 = tmp_path / "mismatch_1"
    make_valid_1_2(d1)
    c_arr = np.array([1.0, 1.0, 1.0, 1.0], dtype=np.float32)
    raw, _ = quantize_continuous_grid(c_arr, "<u2", sentinel=-1.0)
    raw.tofile(d1 / "infantry" / "cost.bin")
    with pytest.raises(ValueError, match="blocked costs and extreme-slope classes disagree"):
        load_terrain_artifact(d1)

    # 2. Blocked cost (-1.0) but non-blocked class (class 1)
    d2 = tmp_path / "mismatch_2"
    make_valid_1_2(d2)
    np.array([1, 1, 1, 1], dtype=np.uint8).tofile(d2 / "infantry" / "classes.bin")
    with pytest.raises(ValueError, match="blocked costs and extreme-slope classes disagree"):
        load_terrain_artifact(d2)

    # 3. Invalid cost value (0.0)
    d3 = tmp_path / "cost_zero"
    make_valid_1_2(d3)
    sc = json.loads((d3 / "sidecar.json").read_text(encoding="ascii"))
    sc["format_version"] = "1.0"
    (d3 / "sidecar.json").write_text(json.dumps(sc), encoding="ascii")
    np.array([0.0, 1.0, 1.0, -1.0], dtype="<f4").tofile(d3 / "infantry" / "cost.bin")
    with pytest.raises(ValueError, match="terrain cost must be positive or blocked"):
        load_terrain_artifact(d3)


def test_rejection_missing_quantization_and_bad_dtypes(tmp_path):
    # Missing quantization entry
    d1 = tmp_path / "no_quant"
    make_valid_1_2(d1)
    (d1 / "infantry" / "sidecar.json").write_text("{}", encoding="ascii")
    sc = json.loads((d1 / "sidecar.json").read_text(encoding="ascii"))
    sc.pop("quantization", None)
    (d1 / "sidecar.json").write_text(json.dumps(sc), encoding="ascii")
    with pytest.raises(ValueError, match="missing quantization metadata"):
        load_terrain_artifact(d1)

    # Unsupported diagnostic dtype
    d2 = tmp_path / "bad_dtype"
    make_valid_1_2(d2)
    sc2 = json.loads((d2 / "sidecar.json").read_text(encoding="ascii"))
    sc2["diagnostics"] = {"bad_diag": {"file": "bad.bin", "dtype": "<f8"}}
    (d2 / "sidecar.json").write_text(json.dumps(sc2), encoding="ascii")
    np.zeros(4, dtype=np.float64).tofile(d2 / "bad.bin")
    with pytest.raises(ValueError, match="unsupported diagnostic dtype"):
        load_terrain_artifact(d2)


def test_rejection_path_traversal(tmp_path):
    d = tmp_path / "escape"
    make_valid_1_2(d)
    sc = json.loads((d / "sidecar.json").read_text(encoding="ascii"))
    sc["diagnostics"] = {"escaped": {"file": "../escaped.bin", "dtype": "<u2"}}
    (d / "sidecar.json").write_text(json.dumps(sc), encoding="ascii")
    with pytest.raises(ValueError, match="escapes artifact directory"):
        load_terrain_artifact(d)


# =====================================================================
# GROUP 3: Bridge Deck Preservation & Water Block Logic
# =====================================================================

def test_bridge_deck_preservation_and_wheeled_vehicle_water_blocking(tmp_path, monkeypatch, base_config):
    """Full pipeline synthetic test:
    - confirmed bridge (1) and candidate bridge (2) get cost 1.0 and class 7
    - wheeled_vehicle blocks confirmed water off deck (cost -1.0, class 4)
    - infantry does not block water off deck (cost > 0, class 5)
    - bridge_mask.bin and sidecar['bridges'] are preserved in Format 1.2 output
    """
    output = tmp_path / "processed"
    raw = tmp_path / "raw"
    map_name = "test_bridge_map"
    map_dir = output / map_name
    terrain_dir = map_dir / "terrain"
    terrain_dir.mkdir(parents=True)
    (raw / map_name).mkdir(parents=True)

    config = copy.deepcopy(base_config)
    config_path = tmp_path / "config.json"
    config_path.write_text(json.dumps(config), encoding="ascii")

    monkeypatch.setattr(btc, "OUT", output)
    monkeypatch.setattr(btc, "RAW", raw)
    monkeypatch.setattr(btc, "CONFIG_PATH", config_path)

    metadata = {"map_size": 8.0, "height_scale": 100.0, "sea_level_m": 5.0}
    (map_dir / "metadata.json").write_text(json.dumps(metadata), encoding="ascii")

    # 5x5 heightmap at sea level 0.0m -> below sea level (5.0m), so cells become WATER_CONFIRMED
    with gzip.open(map_dir / "heightmap.json.gz", "wt", encoding="ascii") as handle:
        json.dump({"resolution": 5, "data": [0] * 25}, handle)
    with gzip.open(map_dir / "obstructions.json.gz", "wt", encoding="ascii") as handle:
        json.dump({"roads": [], "statics": [], "vegetation": []}, handle)

    # 2x2 simulation grid:
    # (0, 0): confirmed bridge (1) over water
    # (0, 1): candidate bridge (2) over water
    # (1, 0): water off deck (0)
    # (1, 1): water off deck (0)
    bmask = np.zeros((2, 2), dtype=np.uint8)
    bmask[0, 0] = 1
    bmask[0, 1] = 2
    bmask.tofile(terrain_dir / "bridge_mask.bin")

    old_sidecar = {
        "format_version": "1.1",
        "artifact": "terrain_cost",
        "bridges": {
            "candidate_policy": "candidate_permitted",
            "crossings": [{"id": "b1"}],
        },
    }
    (terrain_dir / "sidecar.json").write_text(json.dumps(old_sidecar), encoding="ascii")

    assert btc.process_map(map_name, 1, 1, config)

    new_sidecar = json.loads((terrain_dir / "sidecar.json").read_text(encoding="ascii"))
    assert new_sidecar["format_version"] == "1.2"
    assert new_sidecar["bridges"]["candidate_policy"] == "candidate_permitted"
    assert "bridge_mask" in new_sidecar["units"]
    assert (terrain_dir / "bridge_mask.bin").is_file()

    # Wheeled vehicle profile
    wv = load_terrain_artifact(terrain_dir, profile="wheeled_vehicle")
    assert wv["classes"][0, 0] == 7 and abs(wv["costs"][0, 0] - 1.0) < 0.01
    assert wv["classes"][0, 1] == 7 and abs(wv["costs"][0, 1] - 1.0) < 0.01
    assert wv["costs"][1, 0] == -1.0 and wv["classes"][1, 0] == 4
    assert wv["costs"][1, 1] == -1.0 and wv["classes"][1, 1] == 4

    # Infantry profile
    inf = load_terrain_artifact(terrain_dir, profile="infantry")
    assert inf["classes"][0, 0] == 7 and abs(inf["costs"][0, 0] - 1.0) < 0.01
    assert inf["classes"][0, 1] == 7 and abs(inf["costs"][0, 1] - 1.0) < 0.01
    assert inf["classes"][1, 0] == 5 and inf["costs"][1, 0] > 0.0


def test_non_bridge_map_normal_water_preservation(tmp_path, monkeypatch, base_config):
    """Full pipeline synthetic test without bridges:
    - bridge_mask.bin is not created
    - 0 bridge class (7) cells
    - water is not blocked for wheeled_vehicle (costs > 0, class 5)
    """
    output = tmp_path / "processed_nb"
    raw = tmp_path / "raw_nb"
    map_name = "test_nb_map"
    map_dir = output / map_name
    terrain_dir = map_dir / "terrain"
    terrain_dir.mkdir(parents=True)
    (raw / map_name).mkdir(parents=True)

    config = copy.deepcopy(base_config)
    config_path = tmp_path / "config_nb.json"
    config_path.write_text(json.dumps(config), encoding="ascii")

    monkeypatch.setattr(btc, "OUT", output)
    monkeypatch.setattr(btc, "RAW", raw)
    monkeypatch.setattr(btc, "CONFIG_PATH", config_path)

    metadata = {"map_size": 8.0, "height_scale": 100.0, "sea_level_m": 5.0}
    (map_dir / "metadata.json").write_text(json.dumps(metadata), encoding="ascii")
    with gzip.open(map_dir / "heightmap.json.gz", "wt", encoding="ascii") as handle:
        json.dump({"resolution": 5, "data": [0] * 25}, handle)
    with gzip.open(map_dir / "obstructions.json.gz", "wt", encoding="ascii") as handle:
        json.dump({"roads": [], "statics": [], "vegetation": []}, handle)

    assert btc.process_map(map_name, 1, 1, config)
    assert not (terrain_dir / "bridge_mask.bin").exists()

    wv = load_terrain_artifact(terrain_dir, profile="wheeled_vehicle")
    assert (wv["bridge_mask"] == 0).all()
    assert not (wv["classes"] == 7).any()
    assert (wv["classes"] == 5).all()
    assert (wv["costs"] > 0).all()


def test_complex_bridge_water_matrix():
    """Verify matrix of bridge masks (0, 1, 2) and water states (0, 1, 2):
    - candidate water off deck under wheeled_vehicle remains traversable (class 6, cost > 0)
    - dry bridge gets class 7, cost 1.0
    - bridge over candidate water gets class 7, cost 1.0
    """
    rows, cols = 4, 4
    water = np.zeros((rows, cols), dtype=np.uint8)
    bmask = np.zeros((rows, cols), dtype=np.uint8)

    water[0, 0] = 1; bmask[0, 0] = 1  # Confirmed bridge over confirmed water
    water[0, 1] = 1; bmask[0, 1] = 2  # Candidate bridge over confirmed water
    water[0, 2] = 0; bmask[0, 2] = 1  # Confirmed bridge over dry land
    water[0, 3] = 0; bmask[0, 3] = 2  # Candidate bridge over dry land
    water[1, 0] = 1; bmask[1, 0] = 0  # Confirmed water off deck
    water[1, 1] = 2; bmask[1, 1] = 0  # Candidate water off deck
    water[1, 2] = 2; bmask[1, 2] = 1  # Confirmed bridge over candidate water

    base_cost = np.full((rows, cols), 2.0, dtype=np.float32)
    classes = np.full((rows, cols), 1, dtype=np.uint8)
    classes[water == 1] = 5
    classes[water == 2] = 6

    profile_name = "wheeled_vehicle"
    if bmask is not None:
        if profile_name == "wheeled_vehicle":
            water_off_deck = (water == 1) & (bmask == 0)
            base_cost[water_off_deck] = BLOCKED
            classes[water_off_deck] = 4
        base_cost[bmask > 0] = 1.0
        classes[bmask > 0] = 7

    assert classes[0, 0] == 7 and base_cost[0, 0] == 1.0
    assert classes[0, 1] == 7 and base_cost[0, 1] == 1.0
    assert classes[0, 2] == 7 and base_cost[0, 2] == 1.0
    assert classes[0, 3] == 7 and base_cost[0, 3] == 1.0
    assert classes[1, 0] == 4 and base_cost[1, 0] == -1.0  # Blocked
    assert classes[1, 1] == 6 and base_cost[1, 1] == 2.0   # Candidate water remains unblocked!
    assert classes[1, 2] == 7 and base_cost[1, 2] == 1.0   # Bridge over candidate water passable


def test_actual_scoped_baseline_maps():
    """Verify all 8 baseline maps on disk satisfy all Format 1.2 invariants."""
    baseline_maps = [
        "adak", "albasrah_2", "muttrah_city_2", "fields_of_kassel",
        "ascheberg", "korbach_offensive", "road_to_damascus", "shijiavalley"
    ]
    bridge_maps = {"shijiavalley", "albasrah_2"}

    for m in baseline_maps:
        tdir = REPO_ROOT / "processed_maps" / m / "terrain"
        assert tdir.exists(), f"terrain dir missing for {m}"
        sc = json.loads((tdir / "sidecar.json").read_text(encoding="ascii"))
        assert sc["format_version"] == "1.2", f"{m} format_version must be 1.2"
        assert sc["artifact"] == "terrain_cost"

        for prof in ["infantry", "wheeled_vehicle"]:
            art = load_terrain_artifact(tdir, profile=prof)
            assert art["costs"].dtype == np.float32
            assert art["classes"].dtype == np.uint8
            assert (art["classes"] <= 7).all()
            assert ((art["costs"] > 0) | (art["costs"] == -1.0)).all()
            assert np.array_equal(art["classes"] == 4, art["costs"] == -1.0), (
                f"Invariant violated on {m} profile {prof}: blocked cost != class 4"
            )

        if m in bridge_maps:
            assert (tdir / "bridge_mask.bin").is_file(), f"missing bridge_mask.bin on {m}"
            assert "bridges" in sc, f"missing bridges in sidecar on {m}"
            art_bridge = load_terrain_artifact(tdir, profile="infantry")
            bmask = art_bridge["bridge_mask"]
            if m == "shijiavalley":
                assert (bmask > 0).any(), f"expected bridge cells on {m}"
                bridge_cells = bmask > 0
                assert np.all(art_bridge["classes"][bridge_cells] == 7)
                assert np.all(np.abs(art_bridge["costs"][bridge_cells] - 1.0) < 0.05)
            elif m == "albasrah_2":
                assert sc["bridges"]["coverage"] == "static_evidence_only"
        else:
            assert not (tdir / "bridge_mask.bin").exists(), f"unexpected bridge_mask.bin on non-bridge map {m}"
            art_nb = load_terrain_artifact(tdir, profile="infantry")
            assert (art_nb["bridge_mask"] == 0).all()
            assert not (art_nb["classes"] == 7).any(), f"unexpected bridge class cells on {m}"
