#!/usr/bin/env python3
"""Read and decode binary terrain movement artifacts without recomputing physics.

ROLE: Internal Storage Library. Imported by build_flow_fields.py, render_qa.py, and tests.
INPUTS: Directory containing terrain/ (sidecar.json, cost.bin, classes.bin, road_mask.bin, water.bin).
OUTPUTS: Dict containing decoded 2D NumPy grids and validated metadata.
"""
import json
import hashlib
import re
from pathlib import Path

import numpy as np


BLOCKED = -1.0


def quantize_continuous_grid(array, dtype, sentinel=None):
    """Deterministically quantize a continuous floating-point grid.

    If sentinel == -1.0 and dtype == "<u2":
      Fixed offset = -1.0.
      q = 0 is strictly reserved for array == -1.0 (BLOCKED).
      Passable cells map to [1, 65535] with scale = (max_val - (-1.0)) / 65535.0.
      If no passable cells, scale = 0.0, raw array all zeros (<u2).
    If sentinel is None:
      Standard linear quantization mapping [min_val, max_val] to [0, max_int].
      For "<u2" / uint16, max_int = 65535.
      For "u1" / uint8, max_int = 255.
      If max_val == min_val, offset = min_val, scale = 0.0, raw is all zeros.
    """
    arr = np.asarray(array, dtype=np.float64)
    dt = np.dtype(dtype)
    if dt == np.dtype("<u2"):
        dtype_str = "<u2"
    elif dt == np.dtype("u1"):
        dtype_str = "u1"
    else:
        dtype_str = str(dtype)

    if sentinel == -1.0 and dtype_str == "<u2":
        offset = -1.0
        is_blocked = (arr == -1.0)
        passable = arr[~is_blocked]
        raw = np.zeros(arr.shape, dtype="<u2")
        min_val = float(arr.min()) if arr.size > 0 else -1.0
        max_val = float(arr.max()) if arr.size > 0 else -1.0
        if len(passable) == 0:
            scale = 0.0
        else:
            passable_max = float(passable.max())
            scale = (passable_max - (-1.0)) / 65535.0
            if scale == 0.0:
                passable_raw = np.full(passable.shape, 1, dtype="<u2")
            else:
                passable_raw = np.clip(np.round((passable - (-1.0)) / scale), 1, 65535).astype("<u2")
            raw[~is_blocked] = passable_raw
        raw[is_blocked] = 0
        meta = {
            "dtype": dtype_str,
            "offset": offset,
            "scale": scale,
            "min": min_val,
            "max": max_val,
        }
        return raw, meta

    if sentinel is None:
        min_val = float(arr.min()) if arr.size > 0 else 0.0
        max_val = float(arr.max()) if arr.size > 0 else 0.0
        if dtype_str == "<u2":
            max_int = 65535
        elif dtype_str == "u1":
            max_int = 255
        else:
            raise ValueError("unsupported dtype for linear quantization: %s" % dtype_str)

        if max_val == min_val:
            offset = min_val
            scale = 0.0
            raw = np.zeros(arr.shape, dtype=dtype_str)
        else:
            offset = min_val
            scale = (max_val - min_val) / float(max_int)
            raw = np.clip(np.round((arr - offset) / scale), 0, max_int).astype(dtype_str)

        meta = {
            "dtype": dtype_str,
            "offset": offset,
            "scale": scale,
            "min": min_val,
            "max": max_val,
        }
        return raw, meta

    raise ValueError("unsupported sentinel / dtype combination: sentinel=%s, dtype=%s" % (sentinel, dtype))


def dequantize_continuous_grid(raw, entry):
    """Dequantize an integer grid using sidecar metadata {offset, scale}."""
    raw_arr = np.asarray(raw)
    offset = float(entry.get("offset", 0.0))
    scale = float(entry.get("scale", 0.0))
    return (offset + raw_arr.astype(np.float64) * scale).astype(np.float32)


def terrain_generation_id(sidecar):
    """Return a deterministic identity for a complete terrain artifact set."""
    identity = dict(sidecar)
    identity.pop("generation_id", None)
    payload = json.dumps(identity, sort_keys=True, separators=(",", ":"),
                         allow_nan=False).encode("ascii")
    return "terrain-" + hashlib.sha256(payload).hexdigest()[:16]


def load_terrain_artifact(path, profile="infantry"):
    """Load and validate the later flow solver's terrain input contract."""
    root = Path(path)
    sidecar = json.loads((root / "sidecar.json").read_text(encoding="ascii"))
    format_version = sidecar.get("format_version")
    if format_version not in ("1.0", "1.1", "1.2") or sidecar.get("artifact") != "terrain_cost":
        raise ValueError("unsupported terrain artifact format")
    if not re.fullmatch(r"[a-z0-9_]+", profile) or profile not in sidecar["profiles"]:
        raise ValueError("unknown or invalid terrain profile")
    grid = sidecar["grid"]
    rows, cols = grid["rows"], grid["cols"]
    if any(type(n) is not int or n <= 0 for n in (rows, cols)):
        raise ValueError("terrain dimensions must be positive integers")
    cell_size = float(grid["cell_size_m"])
    if not np.isfinite(cell_size) or cell_size <= 0:
        raise ValueError("terrain cell size must be finite and positive")
    if sidecar.get("blocked_sentinel") != BLOCKED:
        raise ValueError("unsupported blocked sentinel")
    if grid.get("origin") != "top-left; x east, y south; repo world meters":
        raise ValueError("unsupported terrain grid origin")

    def read_grid(filename, dtype):
        file_path = (root / filename).resolve()
        if not file_path.is_relative_to(root.resolve()):
            raise ValueError("terrain grid path escapes artifact directory")
        expected_bytes = rows * cols * np.dtype(dtype).itemsize
        if file_path.stat().st_size != expected_bytes:
            raise ValueError("%s: expected %d bytes" % (filename, expected_bytes))
        # Explicit endian and shape: raw fromfile stores neither in the file.
        # https://numpy.org/doc/stable/reference/generated/numpy.fromfile.html
        values = np.fromfile(file_path, dtype=dtype).reshape(rows, cols)
        if not np.isfinite(values).all():
            raise ValueError("non-finite terrain grid: " + filename)
        return values

    if format_version == "1.2":
        top_quant = sidecar.get("quantization", {})
        pquant = {}
        ps_path = root / profile / "sidecar.json"
        if ps_path.is_file():
            try:
                pquant = json.loads(ps_path.read_text(encoding="ascii")).get("quantization", {})
            except Exception:
                pquant = {}
        cost_quant = pquant.get("cost.bin") or top_quant.get(profile + "/cost.bin")
        if cost_quant is None:
            raise ValueError("missing quantization metadata for %s/cost.bin in format 1.2" % profile)
        cost_dtype = cost_quant.get("dtype", "<u2")
        raw_cost = read_grid(profile + "/cost.bin", cost_dtype)
        costs = dequantize_continuous_grid(raw_cost, cost_quant)
    else:
        costs = read_grid(profile + "/cost.bin", "<f4")

    classes = read_grid(profile + "/classes.bin", "u1")
    road = read_grid("road_mask.bin", "u1")
    water = read_grid("water.bin", "u1")

    bridge_mask_path = root / "bridge_mask.bin"
    if format_version in ("1.1", "1.2") and bridge_mask_path.is_file():
        bridge_mask = read_grid("bridge_mask.bin", "u1")
    else:
        bridge_mask = np.zeros((rows, cols), dtype=np.uint8)

    if not ((costs > 0) | (costs == BLOCKED)).all():
        raise ValueError("terrain cost must be positive or blocked (-1)")
    if (classes > 7).any() or (road > 1).any() or (water > 2).any() or (bridge_mask > 2).any():
        raise ValueError("invalid terrain class or mask value")
    if not np.array_equal(classes == 4, costs == BLOCKED):
        raise ValueError("blocked costs and extreme-slope classes disagree")

    diagnostics = {}
    for name, info in sidecar.get("diagnostics", {}).items():
        if format_version == "1.2":
            diag_dtype = info.get("dtype")
            if diag_dtype not in ("<u2", "u1", "<f4"):
                raise ValueError("unsupported diagnostic dtype: %s" % diag_dtype)
            raw_diag = read_grid(info["file"], diag_dtype)
            if "scale" in info or "offset" in info:
                diagnostics[name] = dequantize_continuous_grid(raw_diag, info)
            else:
                diagnostics[name] = raw_diag
        else:
            if info["dtype"] != "<f4":
                raise ValueError("unsupported diagnostic dtype")
            diagnostics[name] = read_grid(info["file"], "<f4")

    return {
        "rows": rows,
        "cols": cols,
        "origin": grid["origin"],
        "cell_size_m": cell_size,
        "grid": grid,
        "sidecar": sidecar,
        "diagnostics": diagnostics,
        "costs": costs.reshape(rows, cols),
        "classes": classes.reshape(rows, cols),
        "road_mask": road.reshape(rows, cols),
        "water": water.reshape(rows, cols),
        "bridge_mask": bridge_mask.reshape(rows, cols),
        "passability_sentinel": BLOCKED,
        "source_coverage": sidecar.get("roads", {}),
        "provenance": sidecar.get("provenance", {}),
        "config": sidecar.get("config", {}),
    }