import gzip
import hashlib
import importlib.util
import json
import os
from pathlib import Path

import pytest

from PIL import Image


SCRIPT = Path(__file__).parents[1] / "report_payload_size.py"
SPEC = importlib.util.spec_from_file_location("report_payload_size", SCRIPT)
REPORT = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(REPORT)


def _write_fixture(root: Path, optimized: bool = True, contour: bool = True) -> Path:
    map_dir = root / "map-one"
    map_dir.mkdir(parents=True)
    heightmap = {"resolution": 3, "width": 3, "height": 3, "format": "uint16", "data": list(range(9))}
    with (map_dir / "heightmap.json.gz").open("wb") as raw:
        with gzip.GzipFile(fileobj=raw, mode="wb", mtime=0) as stream:
            stream.write(json.dumps(heightmap, separators=(",", ":")).encode("utf-8"))
    Image.new("RGB", (4, 2), (10, 20, 30)).save(map_dir / "minimap.png")
    if contour:
        Image.new("RGBA", (3, 3), (40, 50, 60, 255)).save(map_dir / "contourmap.png")
    metadata = {
        "map_name": "map-one", "map_size": 2048, "height_scale": 300,
        "grid_scale": 157.5, "heightmap_resolution": 3, "format_version": "1.0"
    }
    if contour:
        metadata["contourmap"] = {"file": "contourmap.png"}
    if optimized:
        assets = {
            "heightmap": {"file": "heightmap.json.gz", "width": 3, "height": 3,
                          "file_size_bytes": (map_dir / "heightmap.json.gz").stat().st_size},
            "minimap": {"file": "minimap.png", "width": 4, "height": 2,
                        "file_size_bytes": (map_dir / "minimap.png").stat().st_size},
        }
        if contour:
            assets["contourmap"] = {"file": "contourmap.png", "width": 3, "height": 3,
                                    "file_size_bytes": (map_dir / "contourmap.png").stat().st_size}
        metadata["optimization"] = {
            "version": "shared-map-v1", "heightmap_factor": 2,
            "image_max_dimension": 2048, "image_palette_colors": 256, "assets": assets,
        }
    (map_dir / "metadata.json").write_text(json.dumps(metadata), encoding="utf-8")
    inventory = root / "maps.json"
    inventory.write_text(json.dumps({"count": 1, "maps": [{"name": "map-one", "path": "map-one"}]}), encoding="utf-8")
    return inventory


def _payload_manifest(root: Path, map_name: str = "map-one") -> dict:
    payload = root / "processed_maps" / map_name
    payload.mkdir(parents=True)
    (payload / "data.bin").write_bytes(b"payload")
    (payload / "heightmap.json.gzip").write_bytes(b"heightmap")
    (root / "index.html").write_text("index", encoding="utf-8")
    return REPORT.build_manifest(root)


def test_report_module_exposes_approved_signatures():
    assert callable(REPORT.build_manifest)
    assert callable(REPORT.validate_inventory)
    assert callable(REPORT.compare_manifests)


def test_valid_optimized_fixture_passes(tmp_path):
    inventory = _write_fixture(tmp_path)
    assert REPORT.validate_inventory(tmp_path, inventory, 1)["status"] == "VALID"


def test_duplicate_compressed_heightmaps_are_rejected(tmp_path):
    inventory = _write_fixture(tmp_path)
    map_dir = tmp_path / "map-one"
    (map_dir / "heightmap.json.gzip").write_bytes((map_dir / "heightmap.json.gz").read_bytes())
    with pytest.raises(REPORT.InventoryError, match="exactly one heightmap"):
        REPORT.validate_inventory(tmp_path, inventory, 1)


@pytest.mark.parametrize("contour", [{}, {"file": None}, {"file": ""}])
def test_malformed_optional_contour_metadata_is_rejected(tmp_path, contour):
    inventory = _write_fixture(tmp_path, contour=False)
    metadata_path = tmp_path / "map-one" / "metadata.json"
    metadata = json.loads(metadata_path.read_text(encoding="utf-8"))
    metadata["contourmap"] = contour
    metadata_path.write_text(json.dumps(metadata), encoding="utf-8")
    with pytest.raises(REPORT.InventoryError, match="invalid contourmap metadata"):
        REPORT.validate_inventory(tmp_path, inventory, 1)


def test_legacy_fixture_requires_explicit_opt_in(tmp_path):
    inventory = _write_fixture(tmp_path, optimized=False)
    with pytest.raises(REPORT.InventoryError, match="optimization metadata is required"):
        REPORT.validate_inventory(tmp_path, inventory, 1)
    assert REPORT.validate_inventory(tmp_path, inventory, 1, allow_unoptimized=True)["status"] == "VALID"


@pytest.mark.parametrize("mutation", [
    lambda metadata: metadata["optimization"].pop("version"),
    lambda metadata: metadata["optimization"]["assets"]["heightmap"].update(file_size_bytes=1),
    lambda metadata: metadata["optimization"]["assets"]["heightmap"].update(width=4),
    lambda metadata: metadata["optimization"]["assets"]["minimap"].update(height=99),
])
def test_nested_optimization_metadata_must_match_files(tmp_path, mutation):
    inventory = _write_fixture(tmp_path)
    metadata_path = tmp_path / "map-one" / "metadata.json"
    metadata = json.loads(metadata_path.read_text(encoding="utf-8"))
    mutation(metadata)
    metadata_path.write_text(json.dumps(metadata), encoding="utf-8")
    with pytest.raises(REPORT.InventoryError):
        REPORT.validate_inventory(tmp_path, inventory, 1)


def test_invalid_heightmap_values_are_rejected_before_any_conversion(tmp_path):
    inventory = _write_fixture(tmp_path)
    heightmap_path = tmp_path / "map-one" / "heightmap.json.gz"
    invalid = {"resolution": 3, "width": 3, "height": 3, "format": "uint16", "data": [0, -1, 2, 3, 4, 5, 6, 7, 65536]}
    with gzip.open(heightmap_path, "wt", encoding="utf-8") as stream:
        json.dump(invalid, stream)
    with pytest.raises(REPORT.InventoryError, match="non-uint16"):
        REPORT.validate_inventory(tmp_path, inventory, 1)


@pytest.mark.parametrize("field,value", [("height_scale", float("nan")), ("grid_scale", 0), ("map_size", True)])
def test_invalid_map_metadata_numbers_are_rejected(tmp_path, field, value):
    inventory = _write_fixture(tmp_path)
    metadata_path = tmp_path / "map-one" / "metadata.json"
    metadata = json.loads(metadata_path.read_text(encoding="utf-8"))
    metadata[field] = value
    metadata_path.write_text(json.dumps(metadata), encoding="utf-8")
    with pytest.raises(REPORT.InventoryError, match="metadata"):
        REPORT.validate_inventory(tmp_path, inventory, 1)


def test_unsafe_contour_reference_is_rejected(tmp_path):
    inventory = _write_fixture(tmp_path)
    metadata_path = tmp_path / "map-one" / "metadata.json"
    metadata = json.loads(metadata_path.read_text(encoding="utf-8"))
    metadata["contourmap"]["file"] = "nested/contourmap.png"
    metadata_path.write_text(json.dumps(metadata), encoding="utf-8")
    with pytest.raises(REPORT.InventoryError, match="unsafe"):
        REPORT.validate_inventory(tmp_path, inventory, 1)


def test_orphan_contour_file_is_rejected(tmp_path):
    inventory = _write_fixture(tmp_path, optimized=False, contour=False)
    Image.new("RGBA", (3, 3), (40, 50, 60, 255)).save(tmp_path / "map-one" / "contourmap.png")
    with pytest.raises(REPORT.InventoryError, match="contour"):
        REPORT.validate_inventory(tmp_path, inventory, 1, allow_unoptimized=True)


@pytest.mark.parametrize("filename", ["metadata.json", "heightmap.json.gz"])
def test_symlinked_payload_inputs_are_rejected(tmp_path, filename):
    inventory = _write_fixture(tmp_path)
    target = tmp_path / "outside"
    target.write_text("outside", encoding="utf-8")
    link = tmp_path / "map-one" / filename
    link.unlink()
    try:
        os.symlink(target, link)
    except (OSError, NotImplementedError):
        pytest.skip("symlink creation is unavailable")
    with pytest.raises(REPORT.InventoryError, match="symlink|invalid heightmap"):
        REPORT.validate_inventory(tmp_path, inventory, 1)


def test_manifest_rejects_symlinked_payload_file(tmp_path):
    target = tmp_path / "outside.bin"
    target.write_bytes(b"outside")
    link = tmp_path / "payload.bin"
    try:
        os.symlink(target, link)
    except (OSError, NotImplementedError):
        pytest.skip("symlink creation is unavailable")
    with pytest.raises(REPORT.InventoryError, match="symlink"):
        REPORT.build_manifest(tmp_path)


def test_empty_manifest_and_missing_map_are_rejected():
    valid_file = {"path": "processed_maps/map-one/data.bin", "bytes": 1, "sha256": hashlib.sha256(b"x").hexdigest(), "class": "shared", "map_name": "map-one", "map_path": "processed_maps/map-one"}
    base = {"root": "base", "file_count": 1, "map_count": 1, "total_bytes": 1,
            "totals": {"complete_shared_bytes": 1, "map_bytes": 1, "calculation_bytes": 0, "visual_bytes": 0}, "files": [valid_file]}
    with pytest.raises(REPORT.InventoryError, match="nonempty"):
        REPORT.compare_manifests({**base, "files": [], "file_count": 0, "map_count": 0}, base, .25, .25, False)
    missing = {**base, "files": [{**valid_file, "path": "processed_maps/other/data.bin", "map_name": "other", "map_path": "processed_maps/other"}], "map_count": 1}
    with pytest.raises(REPORT.InventoryError, match="paths differ"):
        REPORT.compare_manifests(base, missing, .25, .25, False)


def test_gzip_suffix_normalization_is_the_only_path_difference(tmp_path):
    baseline_root = tmp_path / "baseline"
    candidate_root = tmp_path / "candidate"
    baseline = _payload_manifest(baseline_root)
    candidate = _payload_manifest(candidate_root)
    baseline["root"] = "baseline"
    candidate["root"] = "candidate"
    baseline_file = next(item for item in baseline["files"] if item["path"].endswith("heightmap.json.gzip"))
    candidate_file = next(item for item in candidate["files"] if item["path"].endswith("heightmap.json.gzip"))
    baseline_file["path"] = "processed_maps/map-one/heightmap.json.gzip"
    candidate_file["path"] = "processed_maps/map-one/heightmap.json.gz"
    candidate_file["sha256"] = baseline_file["sha256"]
    next(item for item in candidate["files"] if item["path"].endswith("data.bin"))["sha256"] = "b" * 64
    for manifest, total in ((baseline, 400), (candidate, 100)):
        for item, value in zip(manifest["files"], (50, 50, 300) if manifest is baseline else (12, 13, 75)):
            item["bytes"] = value
        manifest["total_bytes"] = total
        manifest["totals"] = {"complete_shared_bytes": total, "map_bytes": 350 if manifest is baseline else 88,
                               "calculation_bytes": 300 if manifest is baseline else 75, "visual_bytes": 0}
    assert REPORT.compare_manifests(baseline, candidate, .25, .25, False)["status"] == "EXACT_FALLBACK"


def test_compare_requires_nonempty_hashes_and_exact_boundary():
    def manifest(total, digest):
        item = {"path": "processed_maps/map-one/data.bin", "bytes": total, "sha256": digest, "class": "calculation", "map_name": "map-one", "map_path": "processed_maps/map-one"}
        return {"root": str(total), "file_count": 1, "map_count": 1, "total_bytes": total,
            "totals": {"complete_shared_bytes": total, "map_bytes": total, "calculation_bytes": total, "visual_bytes": 0}, "files": [item]}
    baseline = manifest(400, "a" * 64)
    candidate = manifest(100, "b" * 64)
    assert REPORT.compare_manifests(baseline, candidate, .25, .25, False)["exit_code"] == 3
    with pytest.raises(REPORT.InventoryError, match="hashes"):
        REPORT.compare_manifests(manifest(400, ""), candidate, .25, .25, False)


def test_manifest_identity_must_match_its_path():
    item = {"path": "processed_maps/map-one/data.bin", "bytes": 1, "sha256": "a" * 64,
            "class": "shared", "map_name": "fake", "map_path": "processed_maps/fake"}
    manifest = {"root": "missing", "file_count": 1, "map_count": 1, "total_bytes": 1,
                "totals": {"complete_shared_bytes": 1, "map_bytes": 1, "calculation_bytes": 0, "visual_bytes": 0}, "files": [item]}
    with pytest.raises(REPORT.InventoryError, match="identity"):
        REPORT.compare_manifests(manifest, manifest, .25, .25, False)