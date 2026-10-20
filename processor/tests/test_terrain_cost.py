import gzip
import json
import sys
import zipfile
from pathlib import Path

import numpy as np
import pytest

sys.path.insert(0, str(Path(__file__).parents[1]))
from build_terrain_cost import (confirmed_water_mask, candidate_water_mask,
                                compute_cost)
import build_terrain_cost as terrain
from terrain_features import compute_features


def test_flat_cost_is_passable_without_roads():
    shape = (2, 2)
    agg = {key: np.zeros(shape) for key in (
        "slope_deg_mean", "slope_deg_max", "edge_rise_m_max",
        "edge_grade_max", "roughness_m_mean")}
    config = {"profiles": {"infantry": {
        "max_slope_deg": {"value": 50}, "slope_full_penalty_deg": {"value": 30},
        "step_max_m": {"value": 0.5}, "step_penalty_m": {"value": 1.0}}},
        "multipliers": {key: {"value": value} for key, value in {
            "slope_max": 4, "step_max": 2, "road": 1, "water": 8,
            "water_candidate": 1, "vegetation_dense": 2,
            "roughness_max": 2}.items()},
        "grid": {"roughness_ref_m": {"value": 0.25},
                 "roughness_multiplier_enabled": {"value": 0},
                 "smooth_slope_deg": {"value": 6},
                 "smooth_roughness_m": {"value": 0.1}}}
    costs, classes, info = compute_cost(
        agg, np.zeros(shape, dtype=np.uint8), np.zeros(shape, bool),
        np.ones(shape), np.zeros(shape, bool), config, "infantry")
    assert np.all(costs == 1.0)
    assert np.all(classes == 1)
    assert info["blocked_cells"] == 0


@pytest.fixture
def config():
    # Inline, deliberately synthetic thresholds; no dependency on tuning defaults.
    return {
        "profiles": {"infantry": {
            "max_slope_deg": {"value": 45},
            "slope_full_penalty_deg": {"value": 30},
            "step_max_m": {"value": 0.5},
            "step_penalty_m": {"value": 1.0}}},
        "multipliers": {key: {"value": value} for key, value in {
            "slope_max": 4, "step_max": 2, "road": 0.5, "water": 8,
            "water_candidate": 1, "building": 5,
            "vegetation_dense": 2, "roughness_max": 2}.items()},
        "grid": {key: {"value": value} for key, value in {
            "cell_size_m": 4, "roughness_window_m": 6,
            "roughness_ref_m": 0.25, "roughness_multiplier_enabled": 0,
            "smooth_slope_deg": 6, "smooth_roughness_m": 0.1}.items()},
        "vegetation": {"density_radius_m": {"value": 0},
                       "dense_count": {"value": 2}},
        "water": {"flat_epsilon_deg": {"value": 1},
                  "candidate_min_area_m2": {"value": 4},
                  "basin_margin_m": {"value": 0.1}},
        "footprints_m": {"building": {"value": 4}},
    }


def _step_agg(shape, rise_m, slope_mean_deg=0.0):
    agg = {key: np.zeros(shape) for key in (
        "slope_deg_mean", "slope_deg_max", "edge_rise_m_max",
        "edge_grade_max", "roughness_m_mean")}
    agg["edge_rise_m_max"] = np.full(shape, rise_m)
    agg["slope_deg_mean"] = np.full(shape, slope_mean_deg)
    return agg


def _cost_for_step(agg, config):
    shape = agg["edge_rise_m_max"].shape
    cost, _, _ = compute_cost(
        agg, np.zeros(shape, dtype=np.uint8), np.zeros(shape, bool),
        np.ones(shape), np.zeros(shape, bool), config, "infantry")
    return cost


def test_step_above_threshold_costs_more_than_small_step(config):
    """AC-2: a ledge with low mean slope is priced by edge rise alone."""
    small = _cost_for_step(_step_agg((1, 1), 0.5), config)
    ledge = _cost_for_step(_step_agg((1, 1), 3.0), config)
    assert small[0, 0] == pytest.approx(1.0)
    assert ledge[0, 0] == pytest.approx(2.0)  # step_max multiplier
    assert ledge[0, 0] > small[0, 0]


def test_high_slope_and_small_step_is_not_double_charged(config):
    """AC-3: max(slope, step), not slope * step.

    slope 15 deg of a 30 deg full-penalty ramp -> 2.5x.
    rise 1.5 m above a 1.0 m threshold -> 1.5x.
    Multiplication would give 3.75x.
    """
    agg = _step_agg((1, 1), 1.5, slope_mean_deg=15.0)
    cost = _cost_for_step(agg, config)
    assert cost[0, 0] == pytest.approx(2.5)


@pytest.mark.parametrize("geometry", ["step", "ridge"])
@pytest.mark.parametrize("height,blocked", [(1.5, False), (2.5, True)])
def test_step_and_ridge_hazards_survive_aggregation_and_roads(config, geometry, height, blocked):
    elevation = np.zeros((9, 9))
    if geometry == "step":
        elevation[:, 3:] = height
    else:
        elevation[:, 3] = height
    features = compute_features(elevation, 2.0, 6.0)
    agg = terrain.aggregate(features, elevation, 2, 4)
    assert agg["edge_rise_m_max"][0, 0] == height
    assert agg["edge_grade_max"][0, 0] == height / 2.0
    assert agg["slope_deg_mean"][0, 0] < agg["slope_deg_max"][0, 0]
    shape = (2, 2)
    costs = []
    for roads in (np.zeros(shape, bool), np.ones(shape, bool)):
        cost, classes, info = compute_cost(
            agg, np.zeros(shape, np.uint8), roads, np.ones(shape),
            np.zeros(shape, bool), config, "infantry")
        costs.append(cost)
        assert (cost[0, 0] == terrain.BLOCKED) == blocked
        assert classes[0, 0] == (4 if blocked else 3)
        # The ridge's falling face also touches the right-hand aggregate cells.
        expected_blocked = (4 if geometry == "ridge" else 2) if blocked else 0
        assert info["blocked_cells"] == expected_blocked
    if not blocked:
        assert costs[1][0, 0] == pytest.approx(costs[0][0, 0] * 0.5)


def test_explicit_roads_exclude_decals_and_keep_terrain_class(config):
    triangle = [[0, 0], [4, 0], [0, 4]]
    decal_triangle = [[4, 4], [8, 4], [4, 8]]
    roads = [{"name": "dirtroad", "triangles": [triangle]}]
    roads += [{"name": name, "triangles": [decal_triangle]} for name in
              ("STAIN", "decal", "parkinglot", "oilstain")]
    mask, kept, filtered = terrain.rasterize_roads(roads, 2, 2, 4.0)
    np.testing.assert_array_equal(mask, [[True, False], [False, False]])
    assert (kept, filtered) == (1, 4)
    elevation = np.zeros((5, 5))
    agg = terrain.aggregate(compute_features(elevation, 2.0, 6.0), elevation, 2, 2)
    cost, classes, _ = compute_cost(
        agg, np.zeros((2, 2), np.uint8), mask, np.ones((2, 2)),
        np.zeros((2, 2), bool), config, "infantry")
    np.testing.assert_array_equal(cost, [[0.5, 1], [1, 1]])
    assert np.all(classes == 1)


def test_tagged_bridge_road_produces_candidate_mask_value_2():
    triangle = [[0, 0], [4, 0], [0, 4]]
    tagged = [{"name": "road_dry_medium", "bridge": True, "triangles": [triangle]}]
    mask, bridges = terrain.build_bridge_mask(tagged, 2, 2, 4.0)
    assert mask is not None
    assert mask[0, 0] == 2
    assert not (mask == 1).any()
    assert bridges["candidate_policy"] == "candidate_permitted"
    assert bridges["coverage"] == "candidates"
    assert bridges["crossings"] == [{
        "id": "bridge_1", "status": "candidate", "cells": 1,
        "permitted": True, "verdict": "unknown"}]
    untagged = [{"name": "road_dry_medium", "triangles": [triangle]}]
    assert terrain.build_bridge_mask(untagged, 2, 2, 4.0) == (None, None)


def test_boundary_water_does_not_confirm_isolated_below_sea_depression():
    elevation = np.full((7, 7), 10.0)
    elevation[0:3, 1] = -1.0
    elevation[4:6, 4:6] = -1.0
    expected = np.zeros((7, 7), bool)
    expected[0:3, 1] = True
    np.testing.assert_array_equal(confirmed_water_mask(elevation, 0.0), expected)


def test_flat_basin_is_candidate_but_flat_dry_field_is_not():
    basin = np.full((9, 9), 12.0)
    basin[2:7, 2:7] = 10.0
    slope = compute_features(basin, 1.0, 3.0)["slope_deg"]
    confirmed = confirmed_water_mask(basin, 0.0)
    candidate = candidate_water_mask(basin, slope, confirmed, 0.0, 1.0, 9.0, 1.0, 0.1)
    expected = np.zeros((9, 9), bool)
    expected[3:6, 3:6] = True
    # Keep this end-to-end assertion: a hand-supplied slope mask would hide
    # the equal-height border ring left by native central differences.
    np.testing.assert_array_equal(candidate, expected)
    assert not confirmed.any()
    dry = np.full((9, 9), 10.0)
    assert not candidate_water_mask(
        dry, np.zeros_like(dry), confirmed, 0.0, 1.0, 9.0, 1.0, 0.1).any()


def test_candidate_basin_area_threshold_and_flat_dry_field():
    elevation = np.full((7, 7), 12.0)
    elevation[2:5, 2:5] = 10.0
    # Isolate the component/area rule from the native-gradient integration above.
    slope = np.full((7, 7), 10.0)
    slope[2:5, 2:5] = 0.0
    confirmed = np.zeros((7, 7), bool)
    expected = np.zeros((7, 7), bool)
    expected[2:5, 2:5] = True
    np.testing.assert_array_equal(candidate_water_mask(
        elevation, slope, confirmed, 0.0, 1.0, 36.0, 4.0, 0.1), expected)
    assert not candidate_water_mask(
        elevation, slope, confirmed, 0.0, 1.0, 37.0, 4.0, 0.1).any()
    assert not candidate_water_mask(
        np.full((7, 7), 10.0), np.zeros((7, 7)), confirmed,
        0.0, 1.0, 36.0, 4.0, 0.1).any()


def test_water_static_and_dense_vegetation_raise_cost_without_blocking(config):
    elevation = np.zeros((5, 5))
    agg = terrain.aggregate(compute_features(elevation, 2.0, 6.0), elevation, 2, 2)
    static, counts = terrain.static_multiplier(
        [{"class": "building", "x": 2, "y": 2}], 2, 2, 4.0, {"building": 4}, 5)
    dense, dense_count = terrain.vegetation_density(
        [{"x": 2, "y": 2}, {"x": 2, "y": 2}], 2, 2, 4.0, 0.0, 2)
    assert counts == {"building": 1}
    assert static[0, 0] == 5
    assert dense_count == 1 and dense[0, 0]
    water = np.array([[1, 0], [0, 2]], dtype=np.uint8)
    cost, classes, info = compute_cost(
        agg, water, np.zeros((2, 2), bool), static, dense, config, "infantry")
    np.testing.assert_array_equal(cost, [[80, 5], [5, 1]])
    assert np.isfinite(cost).all() and (cost > 0).all()
    np.testing.assert_array_equal(classes, [[5, 3], [3, 6]])
    assert info["blocked_cells"] == 0


@pytest.mark.parametrize("state,names,has_client,decoded,referenced", [
    ("no_road_definitions", [], False, 0, 0),
    ("no_road_definitions", ["decal", "oilstain"], False, 0, 0),
    ("missing_client_zip", ["road_a"], False, 0, 1),
    ("missing_mesh_records", ["road_a"], True, 0, 1),
    ("partial", ["road_a", "road_b"], True, 1, 2),
    ("complete", ["road_a", "decal"], True, 1, 1),
])
def test_road_coverage_reads_real_zip_archives(
        tmp_path, monkeypatch, state, names, has_client, decoded, referenced):
    monkeypatch.setattr(terrain, "RAW", tmp_path)
    map_dir = tmp_path / "demo"
    map_dir.mkdir()
    with zipfile.ZipFile(map_dir / "server.zip", "w") as archive:
        archive.writestr("Roads/CompiledRoads.con", "\n".join(
            "Object.create " + name for name in names))
    if has_client:
        with zipfile.ZipFile(map_dir / "client.zip", "w") as archive:
            archive.writestr("fixture.txt", "coverage consumes decoded count, not mesh bytes")
    result = terrain.road_coverage("demo", decoded)
    assert result["state"] == state
    assert result["referenced_segments"] == referenced


@pytest.mark.parametrize("spacing", [2.0, 8.0])
@pytest.mark.parametrize("road_references", [False, True])
def test_compressed_pipeline_coverage_coarse_grid_and_repeatable_bytes(
        tmp_path, monkeypatch, config, spacing, road_references):
    output = tmp_path / "processed"
    raw = tmp_path / "raw"
    map_dir = output / "demo"
    map_dir.mkdir(parents=True)
    (raw / "demo").mkdir(parents=True)
    config_path = tmp_path / "config.json"
    config_path.write_text(json.dumps(config), encoding="ascii")
    monkeypatch.setattr(terrain, "OUT", output)
    monkeypatch.setattr(terrain, "RAW", raw)
    monkeypatch.setattr(terrain, "CONFIG_PATH", config_path)
    metadata = {"map_size": 8 * spacing, "height_scale": 163.8375, "sea_level_m": 0}
    (map_dir / "metadata.json").write_text(json.dumps(metadata), encoding="ascii")
    with gzip.open(map_dir / "heightmap.json.gz", "wt", encoding="ascii") as handle:
        json.dump({"resolution": 9, "data": [4000] * 81}, handle)
    with gzip.open(map_dir / "obstructions.json.gz", "wt", encoding="ascii") as handle:
        json.dump({"roads": [], "statics": [], "vegetation": []}, handle)
    with zipfile.ZipFile(raw / "demo" / "server.zip", "w") as archive:
        archive.writestr("Roads/compiledroads.con",
                         "Object.create road_a" if road_references else "")
    assert terrain.process_map("demo", 1, 1, config)
    terrain_dir = map_dir / "terrain"
    first = {path.relative_to(terrain_dir).as_posix(): path.read_bytes()
             for path in terrain_dir.rglob("*") if path.is_file()}
    assert {"sidecar.json", "road_mask.bin", "water.bin",
            "infantry/cost.bin", "infantry/classes.bin", "infantry/sidecar.json"} <= set(first)
    sidecar = json.loads(first["sidecar.json"])
    assert sidecar["provenance"]["obstructions"].endswith("obstructions.json.gz")
    assert set(sidecar["diagnostics"]) == {
        "slope_deg_mean", "slope_deg_max", "edge_rise_m_max", "edge_grade_max",
        "roughness_m_mean", "elevation_mean", "static_multiplier", "vegetation_dense"}
    cells = 8 if spacing == 8 else 4
    assert sidecar["grid"]["rows"] == sidecar["grid"]["cols"] == cells
    assert sidecar["grid"]["cell_size_m"] == max(4, spacing)
    assert sidecar["grid"]["source_spacing_m"] == spacing
    assert sidecar["grid"]["degraded_source_resolution"] == (spacing > 4)
    assert sidecar["roads"]["state"] == (
        "missing_client_zip" if road_references else "no_road_definitions")
    np.testing.assert_array_equal(np.frombuffer(first["infantry/cost.bin"], dtype="<u2"),
                                  np.full(cells * cells, 65535, dtype="<u2"))
    assert first["road_mask.bin"] == bytes(cells * cells)
    assert first["water.bin"] == bytes(cells * cells)
    assert first["infantry/classes.bin"] == bytes([1]) * (cells * cells)
    assert terrain.process_map("demo", 1, 1, config)
    second = {path.relative_to(terrain_dir).as_posix(): path.read_bytes()
              for path in terrain_dir.rglob("*") if path.is_file()}
    assert second == first


def test_obstruction_loader_plain_fallback_and_missing(tmp_path):
    payload = {"roads": [{"name": "r"}], "statics": [], "vegetation": []}
    map_dir = tmp_path / "map"
    map_dir.mkdir()
    (map_dir / "obstructions.json").write_text(json.dumps(payload), encoding="ascii")
    loaded, source = terrain.load_obstructions(map_dir)
    assert loaded == payload and source == "obstructions.json"
    (map_dir / "obstructions.json").unlink()
    loaded, source = terrain.load_obstructions(map_dir)
    assert loaded == {"roads": [], "statics": [], "vegetation": []} and source is None


def test_malformed_obstruction_does_not_become_empty(tmp_path):
    map_dir = tmp_path / "map"
    map_dir.mkdir()
    (map_dir / "obstructions.json.gz").write_bytes(b"not gzip")
    with pytest.raises((OSError, EOFError, ValueError)):
        terrain.load_obstructions(map_dir)


def test_raw_south_rows_reach_south_artifact_and_minimap(tmp_path, monkeypatch, config):
    """Guard the whole boundary: flip terrain once, never flip world-space roads.

    Raw row 0 is south; repository/image row 0 is north. Real-map orientation
    was cross-checked against gameplay object heights, not inferred from this
    synthetic fixture (see research-orientation-002.md).
    """
    from PIL import Image
    from terrain_artifact import load_terrain_artifact
    import render_qa as qa

    map_dir = tmp_path / "processed_maps" / "demo"
    map_dir.mkdir(parents=True)
    monkeypatch.setattr(terrain, "OUT", map_dir.parent)
    monkeypatch.setattr(terrain, "RAW", tmp_path / "raw")
    config_path = tmp_path / "config.json"
    config_path.write_text(json.dumps(config), encoding="ascii")
    monkeypatch.setattr(terrain, "CONFIG_PATH", config_path)
    monkeypatch.setattr(qa, "ROOT", tmp_path)
    monkeypatch.setattr(qa, "OUTPUT", tmp_path / "qa")

    # Low southern shore, high northern plateau; no east/west symmetry assumption.
    samples = np.zeros((9, 9), dtype=np.uint16)
    samples[4:, :] = 10
    source = map_dir / "heightmap.json.gz"
    with gzip.open(source, "wt", encoding="ascii") as handle:
        json.dump({"resolution": 9, "data": samples.ravel().tolist()}, handle)
    source_bytes = source.read_bytes()
    (map_dir / "metadata.json").write_text(json.dumps({
        "map_size": 16, "height_scale": 65535, "sea_level_m": 1}), encoding="ascii")
    (map_dir / "obstructions.json").write_text(json.dumps({
        "roads": [{"name": "road", "triangles": [[[0, 0], [4, 0], [0, 4]]]}],
        "statics": [], "vegetation": []}), encoding="ascii")
    base_color = (40, 50, 60, 255)
    Image.new("RGBA", (160, 160), base_color).save(map_dir / "minimap.png")

    assert terrain.process_map("demo", 1, 1, config)
    artifact = load_terrain_artifact(map_dir / "terrain")
    np.testing.assert_allclose(artifact["diagnostics"]["elevation_mean"][:, 0],
                               [10, 10, 5, 0], atol=1e-3)
    np.testing.assert_array_equal(artifact["water"][:, 0], [0, 0, 1, 1])
    assert artifact["road_mask"][0, 0] == 1
    assert artifact["road_mask"].sum() == 1
    assert artifact["costs"][0, 0] == pytest.approx(0.5, abs=1e-3)
    assert artifact["costs"][-1, 0] == pytest.approx(8, abs=1e-3)
    assert artifact["classes"][0, 0] == 1
    assert artifact["classes"][-1, 0] == 5
    assert artifact["grid"]["heightmap_orientation"] == (
        "raw rows vertically flipped once into minimap/image coordinates")
    assert source.read_bytes() == source_bytes

    qa.render("demo")
    with Image.open(qa.OUTPUT / "qa_terrain_demo.png") as image:
        # Interior pixels avoid the coverage label and road outlines.
        for pixel, category in (((20, 35), 1), ((20, 140), 5)):
            expected = Image.alpha_composite(
                Image.new("RGBA", (1, 1), base_color),
                Image.new("RGBA", (1, 1), qa.COLORS[category])).getpixel((0, 0))
            assert image.getpixel(pixel) == expected


def test_bridge_deck_preservation_when_present(tmp_path, monkeypatch, config):
    output = tmp_path / "processed"
    raw = tmp_path / "raw"
    map_dir = output / "bridge_demo"
    terrain_dir = map_dir / "terrain"
    terrain_dir.mkdir(parents=True)
    (raw / "bridge_demo").mkdir(parents=True)

    config_path = tmp_path / "config.json"
    config_path.write_text(json.dumps(config), encoding="ascii")
    monkeypatch.setattr(terrain, "OUT", output)
    monkeypatch.setattr(terrain, "RAW", raw)
    monkeypatch.setattr(terrain, "CONFIG_PATH", config_path)

    metadata = {"map_size": 16, "height_scale": 100.0, "sea_level_m": 0}
    (map_dir / "metadata.json").write_text(json.dumps(metadata), encoding="ascii")

    # 4x4 simulation cells (cells = 4)
    cells = 4
    with gzip.open(map_dir / "heightmap.json.gz", "wt", encoding="ascii") as handle:
        json.dump({"resolution": 9, "data": [1000] * 81}, handle)
    with gzip.open(map_dir / "obstructions.json.gz", "wt", encoding="ascii") as handle:
        json.dump({"roads": [], "statics": [], "vegetation": []}, handle)

    # Pre-existing bridge_mask.bin and sidecar.json with "bridges"
    bridge_mask = np.zeros((cells, cells), dtype=np.uint8)
    bridge_mask[1, 1] = 1  # confirmed bridge
    bridge_mask[1, 2] = 2  # candidate bridge
    bridge_mask.tofile(terrain_dir / "bridge_mask.bin")

    old_bridges = {
        "candidate_policy": "candidate_permitted",
        "coverage": "candidates",
        "crossings": [{"id": "b1", "status": "candidate"}]
    }
    old_sidecar = {
        "format_version": "1.1",
        "artifact": "terrain_cost",
        "bridges": old_bridges,
    }
    (terrain_dir / "sidecar.json").write_text(json.dumps(old_sidecar), encoding="ascii")

    assert terrain.process_map("bridge_demo", 1, 1, config)

    # Verify bridge_mask.bin was preserved
    assert (terrain_dir / "bridge_mask.bin").is_file()
    preserved_mask = np.fromfile(terrain_dir / "bridge_mask.bin", dtype=np.uint8).reshape((cells, cells))
    np.testing.assert_array_equal(preserved_mask, bridge_mask)

    # Verify sidecar preserved bridges
    sidecar = json.loads((terrain_dir / "sidecar.json").read_text(encoding="ascii"))
    assert sidecar["format_version"] == "1.2"
    assert sidecar["bridges"] == old_bridges
    assert "bridge_mask" in sidecar["units"]

    # Verify classes and cost for bridge deck cells
    from terrain_artifact import load_terrain_artifact
    artifact = load_terrain_artifact(terrain_dir, profile="infantry")
    assert artifact["classes"][1, 1] == 7
    assert artifact["classes"][1, 2] == 7
    assert artifact["costs"][1, 1] == pytest.approx(1.0, abs=0.01)
    assert artifact["costs"][1, 2] == pytest.approx(1.0, abs=0.01)


def test_process_map_writes_candidate_bridge_mask_and_sidecar(tmp_path, monkeypatch, config):
    output = tmp_path / "processed"
    raw = tmp_path / "raw"
    map_dir = output / "bridge_demo"
    map_dir.mkdir(parents=True)
    (raw / "bridge_demo").mkdir(parents=True)
    config_path = tmp_path / "config.json"
    config_path.write_text(json.dumps(config), encoding="ascii")
    monkeypatch.setattr(terrain, "OUT", output)
    monkeypatch.setattr(terrain, "RAW", raw)
    monkeypatch.setattr(terrain, "CONFIG_PATH", config_path)
    (map_dir / "metadata.json").write_text(
        json.dumps({"map_size": 16, "height_scale": 100.0, "sea_level_m": 0}),
        encoding="ascii")
    with gzip.open(map_dir / "heightmap.json.gz", "wt", encoding="ascii") as handle:
        json.dump({"resolution": 9, "data": [1000] * 81}, handle)
    with gzip.open(map_dir / "obstructions.json.gz", "wt", encoding="ascii") as handle:
        json.dump({"roads": [
            {"name": "road_dry_medium", "bridge": True,
             "triangles": [[[0, 0], [4, 0], [0, 4]]]},
            {"name": "road_dirt", "bridge": False,
             "triangles": [[[8, 8], [12, 8], [8, 12]]]},
        ], "statics": [], "vegetation": []}, handle)

    assert terrain.process_map("bridge_demo", 1, 1, config)
    terrain_dir = map_dir / "terrain"
    mask = np.fromfile(terrain_dir / "bridge_mask.bin", dtype=np.uint8).reshape((4, 4))
    assert mask[0, 0] == 2
    assert not (mask == 1).any()
    assert mask[2, 2] == 0
    sidecar = json.loads((terrain_dir / "sidecar.json").read_text(encoding="ascii"))
    assert sidecar["bridges"]["candidate_policy"] == "candidate_permitted"
    assert sidecar["bridges"]["coverage"] == "candidates"
    assert sidecar["bridges"]["crossings"][0]["status"] == "candidate"
    assert sidecar["bridges"]["crossings"][0]["permitted"] is True
    assert sidecar["bridges"]["crossings"][0]["verdict"] == "unknown"
    assert sidecar["units"]["bridge_mask"].startswith("uint8")