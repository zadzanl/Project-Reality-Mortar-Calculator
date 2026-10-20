#!/usr/bin/env python3
"""Repair processed map metadata from authoritative heightdata.con values.

MAINTAINER-ONLY. End users never run this script.

Why this exists: processor/process_maps.ipynb falls back to guessed values
(map_size 2048/4096, height_scale 300) when it cannot parse terrain.con or
init.con. Those guesses shrink the terrain grid and inflate slope. This script
rewrites the affected metadata fields from heightdata.con, which is the
authoritative source.

Usage:
    python processor/repair_map_metadata.py shijiavalley
    python processor/repair_map_metadata.py            # all maps
"""
import json
import re
import sys
from pathlib import Path

from bf2_mapinfo import read_mapinfo

ROOT = Path(__file__).resolve().parent.parent
RAW = ROOT / "raw_map_data"
OUT = ROOT / "processed_maps"
EXCLUDED = {"the_falklands"}
SOURCE = "heightdata.con setHeightmapSize / setScale"


def main():
    requested = sys.argv[1:]
    if requested and any(not name or not re.fullmatch(r"[a-z0-9_]+", name)
                         for name in requested):
        print("error: map selections must be non-empty lowercase map names")
        return 1
    available = {path.name: path for path in RAW.iterdir()
                 if path.is_dir() and path.name not in EXCLUDED
                 and (path / "server.zip").exists()}
    if requested:
        unknown = [name for name in requested if name not in available]
        if unknown:
            print("error: unknown or unavailable map: " + ", ".join(unknown))
            return 1
        names = requested
    else:
        names = sorted(available)

    repaired = 0
    skipped = []
    for name in names:
        info = read_mapinfo(available[name] / "server.zip")
        metadata_path = OUT / name / "metadata.json"
        try:
            metadata = json.loads(metadata_path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            skipped.append(name)
            continue
        required = ("map_size", "height_scale", "heightmap_resolution")
        missing = [key for key in required if info[key] is None]
        if missing:
            skipped.append(name + ":" + ",".join(missing))
            continue
        metadata["map_size"] = info["map_size"]
        metadata["height_scale"] = info["height_scale"]
        metadata["heightmap_resolution"] = info["heightmap_resolution"]
        # The notebook derives grid_scale = map_size / 13 and the calculator
        # reads it for coordinate conversion. Leaving it stale after a
        # map_size repair would misplace every dropdown coordinate.
        metadata["grid_scale"] = info["map_size"] / 13
        if info["sea_level_m"] is not None:
            metadata["sea_level_m"] = info["sea_level_m"]
        metadata["heightmap_size_source"] = SOURCE
        metadata_path.write_text(json.dumps(metadata, indent=2) + "\n",
                                 encoding="ascii")
        repaired += 1
        print("Repaired %s: map_size=%s height_scale=%s grid_scale=%.6f"
              % (name, info["map_size"], info["height_scale"],
                 metadata["grid_scale"]))
    print("Repaired metadata:", repaired)
    print("Unverifiable:", ", ".join(skipped) if skipped else "none")
    return 0


if __name__ == "__main__":
    sys.exit(main())
