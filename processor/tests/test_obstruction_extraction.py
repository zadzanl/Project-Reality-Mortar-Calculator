import sys
import json
import gzip
import zipfile
from pathlib import Path

import pytest
import numpy as np

sys.path.insert(0, str(Path(__file__).parents[1]))
import extract_obstructions as extractor
from extract_obstructions import (bf2_to_repo, classify, parse_roads, parse_statics,
                                  parse_vegetation, round_obstruction_coordinates,
                                  write_obstruction_artifact)


class FakeClient:
    def __init__(self, data):
        self.data = data

    def namelist(self):
        return list(self.data)

    def read(self, name):
        return self.data[name]


def test_parsers_transform_and_malformed_blocks():
    statics = """
Object.create house_small
Object.absolutePosition 10/20/-30
Object.rotation 0/45/0
Object.create broken
Object.absolutePosition nope
Object.create fence_piece
Object.absolutePosition -10/20/30
Object.rotation 0/90/0
"""
    parsed = parse_statics(statics, 100)
    assert len(parsed) == 2
    assert parsed[0]["class"] == "building"
    assert parsed[0]["x"] == 60.0 and parsed[0]["y"] == 80.0
    assert parsed[0]["rotation_deg"] == 45.0
    assert parsed[1]["class"] == "fence"
    assert classify("unknown_object") == "unclassified"

    vegetation = """
Object.create olive
Object.absoluteTransformation [1/0/0/0][0/1/0/0][0/0/1/0][-10/4/20/1]
Object.create malformed
Object.absoluteTransformation [1/0/0/0]
"""
    plants = parse_vegetation(vegetation, 100)
    assert len(plants) == 1
    assert plants[0]["x"] == 40.0 and plants[0]["y"] == 30.0


def test_road_fixture_and_missing_mesh_are_skipped():
    compiled = """
Object.create dirtroad
Object.geometry.loadMesh Levels\\demo\\Roads\\road_compiled.mesh
Object.absolutePosition 0/0/0
Object.create malformed
Object.geometry.loadMesh Levels\\demo\\Roads\\missing_compiled.mesh
"""
    # Header/vertex details are tested by bf2_road_mesh.py; this parser test
    # verifies missing records do not abort the obstruction extraction.
    roads = parse_roads(compiled, FakeClient({}), "demo", 100, lambda message: None)
    assert roads == []
    assert bf2_to_repo(0, 25, 100) == (50.0, 25.0)


class FakeMesh:
    triangles = [(0, 1, 2)]


def fake_road_vertices(mesh, position):
    return np.array([[0.0, 0.0, 0.0], [4.0, 0.0, 0.0], [0.0, 0.0, 4.0]])


def test_bridge_flag_comes_from_mesh_path_and_format_is_1_1(tmp_path, monkeypatch):
    raw_map = tmp_path / "raw" / "demo"
    output_map = tmp_path / "processed" / "demo"
    raw_map.mkdir(parents=True)
    output_map.mkdir(parents=True)
    (output_map / "metadata.json").write_text(json.dumps({"map_size": 100}), encoding="ascii")
    compiled = (
        "Object.create road_dirt\n"
        "Object.geometry.loadMesh Levels\\demo\\Roads\\bridge1_compiled.mesh\n"
        "Object.absolutePosition 0/0/0\n"
        "Object.create road_dry_medium\n"
        "Object.geometry.loadMesh Levels\\demo\\Roads\\road1_compiled.mesh\n"
        "Object.absolutePosition 0/0/0\n"
    )
    with zipfile.ZipFile(raw_map / "server.zip", "w") as archive:
        archive.writestr("compiledroads.con", compiled)
    with zipfile.ZipFile(raw_map / "client.zip", "w") as archive:
        archive.writestr("roads/bridge1_compiled.mesh", b"bridge")
        archive.writestr("roads/road1_compiled.mesh", b"road")
    monkeypatch.setattr(extractor, "OUT", tmp_path / "processed")
    monkeypatch.setattr(extractor, "decode_compiled_road_mesh",
                        lambda data, member: FakeMesh())
    monkeypatch.setattr(extractor, "road_vertices_world", fake_road_vertices)

    ok, errors = extractor.process_map(raw_map, 1, 1)
    assert ok and errors == 0
    payload = json.loads(gzip.decompress(
        (output_map / "obstructions.json.gz").read_bytes()))
    assert payload["format_version"] == "1.1"
    assert [road["bridge"] for road in payload["roads"]] == [True, False]


def test_obstruction_rounding_preserves_schema_and_non_coordinates():
    payload = {"map_name": "é", "counts": {"roads": 1}, "roads": [
        {"name": "road", "triangles": [[[1.26, -0.04], [2.24, 3.36], [4, 5]]]}],
        "statics": [{"x": 1.26, "y": -0.04, "rotation_deg": 12.345}],
        "vegetation": [{"x": 0.04, "y": 2.26}], "flag": True}
    rounded = round_obstruction_coordinates(payload)
    assert rounded["roads"][0]["triangles"] == [[[1.3, 0.0], [2.2, 3.4], [4, 5]]]
    assert rounded["statics"] == [{"x": 1.3, "y": 0.0, "rotation_deg": 12.345}]
    assert rounded["counts"] == payload["counts"] and rounded["flag"] is True


def test_obstruction_artifact_is_compact_deterministic_and_atomic(tmp_path):
    destination = tmp_path / "obstructions.json.gz"
    payload = {"roads": [], "statics": [{"x": 1.234, "y": 2.345}],
               "vegetation": [], "counts": {"statics": 1}}
    sizes = write_obstruction_artifact(destination, payload)
    first = destination.read_bytes()
    assert sizes == (len(gzip.decompress(first)), len(first))
    assert b", " not in gzip.decompress(first)
    write_obstruction_artifact(destination, payload)
    assert destination.read_bytes() == first
    assert json.loads(gzip.decompress(first).decode("ascii"))["statics"][0]["x"] == 1.2

    destination.write_bytes(b"keep-this-file")
    with pytest.raises(ValueError):
        write_obstruction_artifact(destination, {"roads": [float("nan")]})
    assert destination.read_bytes() == b"keep-this-file"


def test_extraction_error_does_not_replace_existing_artifact(tmp_path, monkeypatch):
    raw_map = tmp_path / "raw" / "demo"
    output_map = tmp_path / "processed" / "demo"
    raw_map.mkdir(parents=True)
    output_map.mkdir(parents=True)
    (output_map / "metadata.json").write_text(json.dumps({"map_size": 100}), encoding="ascii")
    destination = output_map / "obstructions.json.gz"
    destination.write_bytes(b"previous")
    with zipfile.ZipFile(raw_map / "server.zip", "w") as archive:
        archive.writestr("compiledroads.con", "Object.create road\nObject.geometry.loadMesh missing")
    monkeypatch.setattr(extractor, "OUT", tmp_path / "processed")
    ok, errors = extractor.process_map(raw_map, 1, 1)
    assert not ok and errors == 1
    assert destination.read_bytes() == b"previous"


def test_explicit_cli_selection_is_bounded_and_unknown_fails(tmp_path, monkeypatch):
    raw = tmp_path / "raw"
    selected = raw / "demo"
    other = raw / "other"
    selected.mkdir(parents=True)
    other.mkdir()
    (selected / "server.zip").write_bytes(b"")
    (other / "server.zip").write_bytes(b"")
    monkeypatch.setattr(extractor, "RAW", raw)
    calls = []
    monkeypatch.setattr(extractor, "process_map", lambda path, index, total: calls.append(path.name) or (True, 0))
    monkeypatch.setattr(sys, "argv", ["extract_obstructions.py", "demo"])
    assert extractor.main() == 0 and calls == ["demo"]
    calls.clear()
    monkeypatch.setattr(sys, "argv", ["extract_obstructions.py", "missing"])
    assert extractor.main() == 1 and calls == []
    monkeypatch.setattr(sys, "argv", ["extract_obstructions.py", ""])
    assert extractor.main() == 1
