import sys
from pathlib import Path

import numpy as np
import pytest

sys.path.insert(0, str(Path(__file__).parents[1]))
from terrain_artifact import (BLOCKED, quantize_continuous_grid,
                              dequantize_continuous_grid)


def test_stress_all_blocked_sentinel():
    """All-blocked arrays (array == -1.0 everywhere).
    Must verify offset = -1.0, scale = 0.0, raw q = 0, exact dequantize == -1.0.
    """
    for shape in [(1,), (10,), (64, 64), (100, 200)]:
        arr = np.full(shape, -1.0, dtype=np.float32)
        raw, meta = quantize_continuous_grid(arr, "<u2", sentinel=-1.0)
        assert meta["dtype"] == "<u2"
        assert meta["offset"] == -1.0
        assert meta["scale"] == 0.0
        assert meta["min"] == -1.0
        assert meta["max"] == -1.0
        assert raw.shape == shape
        assert raw.dtype == np.dtype("<u2")
        assert (raw == 0).all()

        deq = dequantize_continuous_grid(raw, meta)
        assert deq.shape == shape
        assert (deq == -1.0).all()
        # Verify bitwise raw bytes are all 0x00
        assert raw.tobytes() == b"\x00" * raw.nbytes


def test_stress_all_passable_zero_variance():
    """All-passable arrays with zero variance.
    1. sentinel=None: scale = 0.0, offset = C, raw = 0, dequantize == C.
    2. sentinel=-1.0: offset = -1.0, scale = (C - (-1.0)) / 65535, raw = 65535, dequantize == C.
    """
    # 1. sentinel=None for <u2 and u1
    for val in [1.0, 0.0, -10.0, 42.5, 1000.0]:
        arr = np.full((32, 32), val, dtype=np.float32)
        for dt in ["<u2", "u1"]:
            raw, meta = quantize_continuous_grid(arr, dt)
            assert meta["scale"] == 0.0
            assert meta["offset"] == float(val)
            assert meta["min"] == float(val)
            assert meta["max"] == float(val)
            assert (raw == 0).all()
            deq = dequantize_continuous_grid(raw, meta)
            assert np.allclose(deq, val, atol=1e-5)

    # 2. sentinel=-1.0 with passable constant array (cost grid without blocked cells)
    for cost_val in [0.5, 1.0, 2.0, 100.0]:
        arr_cost = np.full((16, 16), cost_val, dtype=np.float32)
        raw, meta = quantize_continuous_grid(arr_cost, "<u2", sentinel=-1.0)
        assert meta["offset"] == -1.0
        expected_scale = (cost_val - (-1.0)) / 65535.0
        assert np.isclose(meta["scale"], expected_scale)
        assert (raw == 65535).all()
        deq = dequantize_continuous_grid(raw, meta)
        assert np.allclose(deq, cost_val, atol=1e-4)


def test_stress_high_dynamic_range_with_sentinels():
    """High dynamic range arrays: costs 0.5 to 1000.0 with -1.0 sentinels.
    Verify:
      - All -1.0 sentinels map to q = 0 and dequantize to exact -1.0 (error == 0.0).
      - No passable cost maps to q = 0 (zero collision).
      - All passable costs map to [1, 65535].
      - Maximum dequantization error satisfies <= scale / 2.0 (with float32 precision epsilon).
    """
    np.random.seed(42)
    n = 100000
    costs = np.random.uniform(0.5, 1000.0, size=n).astype(np.float32)
    # Inject 20% sentinels
    blocked_mask = np.random.rand(n) < 0.20
    costs[blocked_mask] = -1.0

    # Ensure explicit boundary test cases
    costs[0] = -1.0
    costs[1] = 0.5
    costs[2] = 1000.0
    costs[3] = 0.500001
    costs[4] = 999.9999
    blocked_mask[0] = True
    blocked_mask[1:5] = False

    raw, meta = quantize_continuous_grid(costs, "<u2", sentinel=-1.0)
    deq = dequantize_continuous_grid(raw, meta)

    # Invariants
    assert meta["offset"] == -1.0
    scale = meta["scale"]
    assert np.isclose(scale, (1000.0 - (-1.0)) / 65535.0)

    # 1. Blocked sentinels
    blocked_idx = np.where(blocked_mask)[0]
    assert len(blocked_idx) > 0
    assert (raw[blocked_idx] == 0).all(), "All blocked cells must map to q = 0"
    # Exact IEEE-754 preservation (-1.0 + 0 * scale == -1.0)
    assert (deq[blocked_idx] == -1.0).all(), "Dequantized sentinels must equal exact -1.0"
    assert np.max(np.abs(deq[blocked_idx] - (-1.0))) == 0.0

    # 2. Passable cells
    passable_idx = np.where(~blocked_mask)[0]
    assert len(passable_idx) > 0
    assert not (raw[passable_idx] == 0).any(), "Passable cell mapped to q = 0 (collision detected!)"
    assert (raw[passable_idx] >= 1).all(), "Passable cells must be >= 1"
    assert (raw[passable_idx] <= 65535).all(), "Passable cells must be <= 65535"

    # Minimum passable cell q check (0.5 maps to around 98)
    assert raw[1] == np.clip(np.round((0.5 - (-1.0)) / scale), 1, 65535)
    assert raw[2] == 65535

    # 3. Precision bound: |deq - costs| <= scale / 2.0 (+ float32 spacing tolerance)
    half_scale = scale / 2.0
    passable_errors = np.abs(deq[passable_idx] - costs[passable_idx])
    max_error = passable_errors.max()
    # At 1000.0, float32 spacing is ~6.1e-5
    float32_eps = float(np.spacing(np.float32(1000.0)))
    assert max_error <= half_scale + float32_eps, (
        f"Max error {max_error} exceeded half_scale {half_scale} + eps {float32_eps}"
    )


def test_stress_diagnostic_uint16_negative_and_extreme():
    """Diagnostic uint16 (<u2) grids with negative values and huge ranges."""
    # 1. Elevation below sea level: -430.0m to +8848.0m
    elev = np.linspace(-430.0, 8848.0, 50000, dtype=np.float32)
    raw, meta = quantize_continuous_grid(elev, "<u2")
    deq = dequantize_continuous_grid(raw, meta)
    assert meta["offset"] == -430.0
    scale = meta["scale"]
    assert np.isclose(scale, (8848.0 - (-430.0)) / 65535.0)
    errors = np.abs(deq - elev)
    float32_eps = float(np.spacing(np.float32(8848.0)))
    assert errors.max() <= scale / 2.0 + float32_eps

    # 2. Huge dynamic range: -1e6 to +1e6
    huge = np.linspace(-1e6, 1e6, 10000, dtype=np.float32)
    raw_h, meta_h = quantize_continuous_grid(huge, "<u2")
    deq_h = dequantize_continuous_grid(raw_h, meta_h)
    assert meta_h["offset"] == -1e6
    scale_h = meta_h["scale"]
    errors_h = np.abs(deq_h - huge)
    float32_eps_h = float(np.spacing(np.float32(1e6)))
    assert errors_h.max() <= scale_h / 2.0 + float32_eps_h


def test_stress_diagnostic_uint8():
    """Diagnostic uint8 (u1) grids across multiple domains."""
    # 1. Normalized diagnostic [0.0, 1.0]
    norm_grid = np.linspace(0.0, 1.0, 2048, dtype=np.float32)
    raw, meta = quantize_continuous_grid(norm_grid, "u1")
    deq = dequantize_continuous_grid(raw, meta)
    assert meta["dtype"] == "u1"
    assert meta["offset"] == 0.0
    assert np.isclose(meta["scale"], 1.0 / 255.0)
    assert (raw.min() == 0) and (raw.max() == 255)
    errors = np.abs(deq - norm_grid)
    assert errors.max() <= meta["scale"] / 2.0 + 1e-6

    # 2. Angle diagnostic [0.0, 45.0] (degrees)
    angles = np.linspace(0.0, 45.0, 1000, dtype=np.float32)
    raw_a, meta_a = quantize_continuous_grid(angles, "u1")
    deq_a = dequantize_continuous_grid(raw_a, meta_a)
    assert meta_a["dtype"] == "u1"
    assert meta_a["offset"] == 0.0
    assert np.isclose(meta_a["scale"], 45.0 / 255.0)
    errors_a = np.abs(deq_a - angles)
    assert errors_a.max() <= meta_a["scale"] / 2.0 + 1e-5

    # 3. Signed diagnostic [-15.0, 15.0]
    signed_grid = np.linspace(-15.0, 15.0, 1000, dtype=np.float32)
    raw_s, meta_s = quantize_continuous_grid(signed_grid, "u1")
    deq_s = dequantize_continuous_grid(raw_s, meta_s)
    assert meta_s["offset"] == -15.0
    assert np.isclose(meta_s["scale"], 30.0 / 255.0)
    errors_s = np.abs(deq_s - signed_grid)
    assert errors_s.max() <= meta_s["scale"] / 2.0 + 1e-5


def test_stress_boundary_and_invalid_inputs():
    """Boundary conditions: empty arrays, single-cell arrays, invalid types and sentinels."""
    # 1. Empty arrays
    empty = np.array([], dtype=np.float32)
    r_u2, m_u2 = quantize_continuous_grid(empty, "<u2")
    assert r_u2.shape == (0,)
    assert m_u2["scale"] == 0.0 and m_u2["offset"] == 0.0

    r_s, m_s = quantize_continuous_grid(empty, "<u2", sentinel=-1.0)
    assert r_s.shape == (0,)
    assert m_s["scale"] == 0.0 and m_s["offset"] == -1.0

    r_u1, m_u1 = quantize_continuous_grid(empty, "u1")
    assert r_u1.shape == (0,)
    assert m_u1["scale"] == 0.0 and m_u1["offset"] == 0.0

    # 2. Single-cell arrays
    single_val = np.array([37.0], dtype=np.float32)
    r_sv, m_sv = quantize_continuous_grid(single_val, "<u2")
    assert r_sv[0] == 0
    assert dequantize_continuous_grid(r_sv, m_sv)[0] == 37.0

    single_sent = np.array([-1.0], dtype=np.float32)
    r_ss, m_ss = quantize_continuous_grid(single_sent, "<u2", sentinel=-1.0)
    assert r_ss[0] == 0
    assert dequantize_continuous_grid(r_ss, m_ss)[0] == -1.0

    single_pass = np.array([4.2], dtype=np.float32)
    r_sp, m_sp = quantize_continuous_grid(single_pass, "<u2", sentinel=-1.0)
    assert r_sp[0] == 65535
    assert np.isclose(dequantize_continuous_grid(r_sp, m_sp)[0], 4.2)

    # 3. Invalid types and sentinels
    with pytest.raises(ValueError, match="unsupported dtype"):
        quantize_continuous_grid(single_val, "<u4")

    with pytest.raises(ValueError, match="unsupported sentinel"):
        quantize_continuous_grid(single_val, "u1", sentinel=-1.0)

    with pytest.raises(ValueError, match="unsupported sentinel"):
        quantize_continuous_grid(single_val, "<u2", sentinel=0.0)


def test_stress_bitwise_repeatability_and_serialization(tmp_path):
    """Verify bitwise identical bytes, metadata reproducibility, and disk round-trip."""
    np.random.seed(98765)
    for trial in range(5):
        grid = np.random.uniform(-100.0, 500.0, size=(64, 64)).astype(np.float32)
        raw_1, meta_1 = quantize_continuous_grid(grid, "<u2")
        raw_2, meta_2 = quantize_continuous_grid(grid, "<u2")
        assert raw_1.tobytes() == raw_2.tobytes()
        assert meta_1 == meta_2

        # Disk roundtrip
        out_bin = tmp_path / f"trial_{trial}.bin"
        raw_1.tofile(out_bin)
        reloaded = np.fromfile(out_bin, dtype="<u2").reshape(grid.shape)
        assert np.array_equal(raw_1, reloaded)
        deq = dequantize_continuous_grid(reloaded, meta_1)
        assert np.all(np.abs(deq - grid) <= meta_1["scale"] / 2.0 + 1e-4)


def test_stress_large_scale_random_oracle():
    """Large scale random oracle with 200,000 cells across varying distributions."""
    np.random.seed(1337)
    # Log-uniform passable costs from 0.5 to 500.0
    passable = np.exp(np.random.uniform(np.log(0.5), np.log(500.0), size=200000)).astype(np.float32)
    blocked = np.random.rand(200000) < 0.25
    costs = np.where(blocked, -1.0, passable).astype(np.float32)

    raw, meta = quantize_continuous_grid(costs, "<u2", sentinel=-1.0)
    deq = dequantize_continuous_grid(raw, meta)

    # Invariants verification
    assert (raw[blocked] == 0).all()
    assert (deq[blocked] == -1.0).all()
    assert not (raw[~blocked] == 0).any()
    assert (raw[~blocked] >= 1).all()

    half_scale = meta["scale"] / 2.0
    float32_eps = float(np.spacing(np.float32(500.0)))
    errors = np.abs(deq[~blocked] - costs[~blocked])
    assert errors.max() <= half_scale + float32_eps


def test_stress_strided_and_shapes():
    """Verify non-contiguous memory views and arbitrary shapes."""
    arr = np.arange(100, dtype=np.float32).reshape((10, 10))
    strided = arr[::2, ::2]  # non-contiguous view
    raw, meta = quantize_continuous_grid(strided, "<u2")
    deq = dequantize_continuous_grid(raw, meta)
    assert raw.shape == strided.shape
    assert deq.shape == strided.shape
    assert np.all(np.abs(deq - strided) <= meta["scale"] / 2.0 + 1e-4)

    # Strided with sentinel
    arr_s = np.where(arr % 3 == 0, -1.0, arr).astype(np.float32)
    strided_s = arr_s[::2, ::2]
    raw_s, meta_s = quantize_continuous_grid(strided_s, "<u2", sentinel=-1.0)
    deq_s = dequantize_continuous_grid(raw_s, meta_s)
    assert raw_s.shape == strided_s.shape
    assert (deq_s[strided_s == -1.0] == -1.0).all()
