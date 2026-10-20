import hashlib
import json
import sys

import numpy as np
import pytest

from pathlib import Path
sys.path.insert(0, str(Path(__file__).parents[1]))
from terrain_artifact import (BLOCKED, load_terrain_artifact,
                              quantize_continuous_grid, dequantize_continuous_grid)


def test_quantize_dequantize_roundtrip():
    # Linear quantization for <u2
    arr_u2 = np.linspace(-50.0, 150.0, 200, dtype=np.float64)
    raw_u2, meta_u2 = quantize_continuous_grid(arr_u2, "<u2")
    assert meta_u2["dtype"] == "<u2"
    assert raw_u2.dtype == np.dtype("<u2")
    deq_u2 = dequantize_continuous_grid(raw_u2, meta_u2)
    assert np.all(np.abs(deq_u2 - arr_u2) <= meta_u2["scale"] / 2.0 + 1e-5)

    # Linear quantization for u1
    arr_u1 = np.linspace(0.0, 10.0, 100, dtype=np.float64)
    raw_u1, meta_u1 = quantize_continuous_grid(arr_u1, "u1")
    assert meta_u1["dtype"] == "u1"
    assert raw_u1.dtype == np.dtype("u1")
    deq_u1 = dequantize_continuous_grid(raw_u1, meta_u1)
    assert np.all(np.abs(deq_u1 - arr_u1) <= meta_u1["scale"] / 2.0 + 1e-4)


def test_quantize_dequantize_sentinel_blocked():
    costs = np.array([-1.0, 0.5, 1.0, 2.5, 5.0, 20.0, -1.0, 100.0], dtype=np.float64)
    raw, meta = quantize_continuous_grid(costs, "<u2", sentinel=-1.0)
    assert meta["dtype"] == "<u2"
    assert meta["offset"] == -1.0
    assert raw[0] == 0 and raw[6] == 0
    passable_idx = [1, 2, 3, 4, 5, 7]
    assert (raw[passable_idx] >= 1).all()

    deq = dequantize_continuous_grid(raw, meta)
    # Exact sentinel preservation (error = 0.0)
    assert deq[0] == -1.0
    assert deq[6] == -1.0
    assert np.all(np.abs(deq[passable_idx] - costs[passable_idx]) <= meta["scale"] / 2.0 + 1e-5)


def test_quantize_dequantize_constant_grid():
    # Constant array without sentinel
    arr_const = np.full((3, 3), 42.0, dtype=np.float64)
    raw, meta = quantize_continuous_grid(arr_const, "<u2")
    assert meta["scale"] == 0.0
    assert meta["offset"] == 42.0
    assert (raw == 0).all()
    deq = dequantize_continuous_grid(raw, meta)
    assert np.allclose(deq, 42.0)

    # Constant array with sentinel (all blocked)
    arr_blocked = np.full((3, 3), -1.0, dtype=np.float64)
    raw_b, meta_b = quantize_continuous_grid(arr_blocked, "<u2", sentinel=-1.0)
    assert meta_b["scale"] == 0.0
    assert meta_b["offset"] == -1.0
    assert (raw_b == 0).all()
    deq_b = dequantize_continuous_grid(raw_b, meta_b)
    assert (deq_b == -1.0).all()


def test_loader_returns_flow_contract(tmp_path):
    root = tmp_path / "terrain"
    profile = root / "infantry"
    profile.mkdir(parents=True)
    sidecar = {"format_version": "1.0", "artifact": "terrain_cost",
               "profiles": ["infantry"], "blocked_sentinel": -1.0,
               "grid": {"rows": 2, "cols": 2, "cell_size_m": 4.0,
                         "origin": "top-left; x east, y south; repo world meters"},
               "roads": {"state": "missing_client_zip"},
               "provenance": {"heightmap": "fixture"}, "config": {"sha256": "x"}}
    (root / "sidecar.json").write_text(json.dumps(sidecar), encoding="ascii")
    np.array([1, 2, 3, 4], dtype="<f4").tofile(profile / "cost.bin")
    np.array([1, 1, 2, 2], dtype=np.uint8).tofile(profile / "classes.bin")
    np.zeros(4, dtype=np.uint8).tofile(root / "road_mask.bin")
    np.zeros(4, dtype=np.uint8).tofile(root / "water.bin")
    result = load_terrain_artifact(root)
    assert result["costs"].shape == (2, 2)
    assert result["passability_sentinel"] == -1.0
    assert result["source_coverage"]["state"] == "missing_client_zip"
    assert result["bridge_mask"].shape == (2, 2)
    assert (result["bridge_mask"] == 0).all()


def test_loader_format_1_1_disk_bridge_mask(tmp_path):
    root = tmp_path / "terrain"
    profile = root / "infantry"
    profile.mkdir(parents=True)
    sidecar = {"format_version": "1.1", "artifact": "terrain_cost",
               "profiles": ["infantry"], "blocked_sentinel": -1.0,
               "grid": {"rows": 2, "cols": 2, "cell_size_m": 4.0,
                         "origin": "top-left; x east, y south; repo world meters"},
               "roads": {"state": "complete"},
               "provenance": {"heightmap": "fixture"}, "config": {"sha256": "x"}}
    (root / "sidecar.json").write_text(json.dumps(sidecar), encoding="ascii")
    np.array([1.0, 1.0, 1.0, 2.0], dtype="<f4").tofile(profile / "cost.bin")
    np.array([7, 7, 1, 2], dtype=np.uint8).tofile(profile / "classes.bin")
    np.zeros(4, dtype=np.uint8).tofile(root / "road_mask.bin")
    np.zeros(4, dtype=np.uint8).tofile(root / "water.bin")
    bridge_mask = np.array([1, 2, 0, 0], dtype=np.uint8)
    bridge_mask.tofile(root / "bridge_mask.bin")
    result = load_terrain_artifact(root)
    assert result["classes"][0, 0] == 7
    assert np.array_equal(result["bridge_mask"], bridge_mask.reshape((2, 2)))


def test_loader_format_1_2_quantized(tmp_path):
    root = tmp_path / "terrain"
    profile = root / "infantry"
    profile.mkdir(parents=True)

    costs_orig = np.array([1.0, 1.0, -1.0, 2.0], dtype=np.float32).reshape((2, 2))
    raw_cost, cost_quant = quantize_continuous_grid(costs_orig, "<u2", sentinel=-1.0)
    raw_cost.tofile(profile / "cost.bin")

    classes = np.array([7, 1, 4, 2], dtype=np.uint8).reshape((2, 2))
    classes.tofile(profile / "classes.bin")

    bridge_mask = np.array([1, 0, 0, 0], dtype=np.uint8).reshape((2, 2))
    bridge_mask.tofile(root / "bridge_mask.bin")

    np.zeros(4, dtype=np.uint8).tofile(root / "road_mask.bin")
    np.zeros(4, dtype=np.uint8).tofile(root / "water.bin")

    elev_orig = np.array([10.0, 20.0, 30.0, 40.0], dtype=np.float32).reshape((2, 2))
    raw_elev, elev_quant = quantize_continuous_grid(elev_orig, "<u2")
    raw_elev.tofile(root / "elevation_mean.bin")

    profile_sidecar = {
        "profile": "infantry",
        "quantization": {"cost.bin": cost_quant},
    }
    (profile / "sidecar.json").write_text(json.dumps(profile_sidecar), encoding="ascii")

    sidecar = {
        "format_version": "1.2",
        "artifact": "terrain_cost",
        "profiles": ["infantry"],
        "blocked_sentinel": -1.0,
        "grid": {"rows": 2, "cols": 2, "cell_size_m": 4.0,
                 "origin": "top-left; x east, y south; repo world meters"},
        "roads": {"state": "complete"},
        "provenance": {"heightmap": "fixture"},
        "config": {"sha256": "x"},
        "diagnostics": {
            "elevation_mean": {
                "file": "elevation_mean.bin",
                **elev_quant,
            }
        },
        "quantization": {
            "elevation_mean.bin": elev_quant,
            "infantry/cost.bin": cost_quant,
        },
    }
    (root / "sidecar.json").write_text(json.dumps(sidecar), encoding="ascii")

    result = load_terrain_artifact(root)
    assert result["costs"][1, 0] == -1.0  # blocked sentinel exact
    assert np.all(np.abs(result["costs"] - costs_orig) <= cost_quant["scale"] / 2.0 + 1e-5)
    assert np.array_equal(result["bridge_mask"], bridge_mask)
    assert "elevation_mean" in result["diagnostics"]
    assert np.all(np.abs(result["diagnostics"]["elevation_mean"] - elev_orig) <= elev_quant["scale"] / 2.0 + 1e-5)


def test_loader_rejects_wrong_grid_length(tmp_path):
    root = tmp_path / "terrain"
    profile = root / "infantry"
    profile.mkdir(parents=True)
    sidecar = {"format_version": "1.0", "artifact": "terrain_cost",
               "profiles": ["infantry"], "blocked_sentinel": -1.0,
               "grid": {"rows": 2, "cols": 2, "cell_size_m": 4.0,
                         "origin": "top-left; x east, y south; repo world meters"},
               "roads": {}, "provenance": {}, "config": {}}
    (root / "sidecar.json").write_text(json.dumps(sidecar), encoding="ascii")
    for path in (profile / "cost.bin", profile / "classes.bin",
                 root / "road_mask.bin", root / "water.bin"):
        path.write_bytes(b"\x00")
    with pytest.raises(ValueError, match="expected 16 bytes"):
        load_terrain_artifact(root)