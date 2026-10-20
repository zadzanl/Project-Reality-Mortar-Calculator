import gzip
import json
import sys
from pathlib import Path

import pytest

sys.path.insert(0, str(Path(__file__).parents[1]))
import render_qa


def test_render_obstruction_loader_prefers_gzip_and_falls_back(tmp_path):
    payload = {"roads": [{"name": "gzip"}], "statics": [], "vegetation": []}
    plain = tmp_path / "obstructions.json"
    compressed = tmp_path / "obstructions.json.gz"
    plain.write_text(json.dumps({"roads": [{"name": "plain"}]}), encoding="ascii")
    with gzip.open(compressed, "wt", encoding="ascii") as handle:
        json.dump(payload, handle)
    loaded, source = render_qa.load_obstructions(tmp_path)
    assert loaded["roads"] == payload["roads"] and source == "obstructions.json.gz"
    compressed.unlink()
    loaded, source = render_qa.load_obstructions(tmp_path)
    assert loaded["roads"][0]["name"] == "plain" and source == "obstructions.json"
    plain.unlink()
    loaded, source = render_qa.load_obstructions(tmp_path)
    assert loaded == {"roads": [], "statics": [], "vegetation": [], "counts": {}}
    assert source is None


def test_render_obstruction_loader_rejects_malformed_artifact(tmp_path):
    (tmp_path / "obstructions.json.gz").write_bytes(b"bad")
    with pytest.raises((OSError, EOFError, ValueError)):
        render_qa.load_obstructions(tmp_path)