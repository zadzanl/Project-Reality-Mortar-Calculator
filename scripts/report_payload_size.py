"""Inventory, validate, and compare the shared offline map payload.

This maintainer-only tool deliberately uses bytes for threshold decisions.  A
decimal percentage is reported for humans, but binary floating point never
decides whether the 25% boundary passed.
"""

from __future__ import annotations

import argparse
import gzip
import hashlib
import json
import re
import math
import sys
from decimal import Decimal, InvalidOperation
from pathlib import Path, PurePosixPath
from typing import Any, Dict, Iterable, List, Optional, Set, Tuple

try:
    from PIL import Image
except ImportError:  # pragma: no cover - the repository declares Pillow.
    Image = None


SCHEMA_VERSION = 1
STRICT_EXIT = 0
VALIDATION_EXIT = 2
EXACT_FALLBACK_EXIT = 3
DEFAULT_HEIGHTMAP_NAMES = ("heightmap.json.gz", "heightmap.json.gzip", "heightmap.json")
REQUIRED_MAP_ASSETS = ("metadata.json", "minimap.png")
OPTIMIZATION_VERSION = "shared-map-v1"
SHA256_RE = re.compile(r"[0-9a-fA-F]{64}\Z")


class InventoryError(ValueError):
    """Raised when payload inventory or metadata is unsafe or inconsistent."""


def _resolved_root(root: Path) -> Path:
    root = Path(root)
    if not root.is_dir():
        raise InventoryError("root does not exist or is not a directory: %s" % root)
    return root.resolve()


def _assert_contained(root: Path, path: Path, label: str) -> None:
    if path.is_symlink():
        raise InventoryError("symlink is not allowed for %s: %s" % (label, path))
    resolved = path.resolve()
    if root not in resolved.parents and resolved != root:
        raise InventoryError("%s escapes root: %s" % (label, path))


def _normalized_relative_path(root: Path, path: Path) -> str:
    relative = path.relative_to(root).as_posix()
    pure = PurePosixPath(relative)
    if pure.is_absolute() or ".." in pure.parts or not relative or relative.startswith("/"):
        raise InventoryError("unsafe asset path: %s" % relative)
    return str(pure)


def _manifest_path_key(path: Any) -> str:
    if not isinstance(path, str) or not path or "\\" in path:
        raise InventoryError("manifest path is not a canonical relative path")
    pure = PurePosixPath(path)
    if pure.is_absolute() or "." in pure.parts or ".." in pure.parts or str(pure) != path:
        raise InventoryError("manifest path is not canonical: %s" % path)
    if path.endswith("heightmap.json.gzip"):
        return path[:-len("heightmap.json.gzip")] + "heightmap.json.gz"
    return path


def _sha256(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def _asset_class(path: str) -> str:
    lower = path.lower()
    if "/processed_maps/" in "/%s" % lower or lower.startswith("processed_maps/"):
        if lower.endswith("heightmap.json.gz") or lower.endswith("heightmap.json.gzip") or lower.endswith("heightmap.json"):
            return "calculation"
        return "visual" if lower.endswith((".png", ".jpg", ".jpeg")) else "map-metadata"
    if lower.endswith((".png", ".jpg", ".jpeg")):
        return "visual"
    return "shared"


def _map_root_and_name(path: str) -> Tuple[Optional[str], Optional[str]]:
    parts = PurePosixPath(path).parts
    for marker in ("processed_maps", "maps"):
        if marker in parts:
            index = parts.index(marker)
            if len(parts) > index + 2:
                return "/".join(parts[: index + 2]), parts[index + 1]
    return None, None


def build_manifest(root: Path) -> Dict[str, Any]:
    """Build a deterministic file manifest for a shared payload root."""
    root = _resolved_root(root)
    files: List[Dict[str, Any]] = []
    seen: Dict[str, str] = {}
    for path in sorted((item for item in root.rglob("*") if item.is_file()), key=lambda item: item.as_posix().casefold()):
        _assert_contained(root, path, "manifest file")
        normalized = _normalized_relative_path(root, path)
        collision_key = normalized.casefold()
        if collision_key in seen:
            raise InventoryError("duplicate normalized path: %s and %s" % (seen[collision_key], normalized))
        seen[collision_key] = normalized
        map_path, map_name = _map_root_and_name(normalized)
        files.append({
            "path": normalized,
            "bytes": path.stat().st_size,
            "sha256": _sha256(path),
            "class": _asset_class(normalized),
            "map_name": map_name,
            "map_path": map_path,
        })
    totals = {"complete_shared_bytes": sum(item["bytes"] for item in files)}
    totals["map_bytes"] = sum(item["bytes"] for item in files if item["map_name"])
    totals["calculation_bytes"] = sum(item["bytes"] for item in files if item["class"] == "calculation")
    totals["visual_bytes"] = sum(item["bytes"] for item in files if item["class"] == "visual")
    map_names = sorted({item["map_name"] for item in files if item["map_name"]})
    return {
        "schema_version": SCHEMA_VERSION,
        "root": str(root),
        "file_count": len(files),
        "map_count": len(map_names),
        "map_names": map_names,
        "totals": totals,
        "total_bytes": totals["complete_shared_bytes"],
        "files": files,
    }


def _load_json(path: Path) -> Dict[str, Any]:
    try:
        with path.open("r", encoding="utf-8") as stream:
            value = json.load(stream)
    except (OSError, json.JSONDecodeError) as error:
        raise InventoryError("invalid JSON: %s (%s)" % (path, error)) from error
    if not isinstance(value, dict):
        raise InventoryError("JSON object required: %s" % path)
    return value


def _read_heightmap(path: Path) -> Dict[str, Any]:
    try:
        if path.suffix in (".gz", ".gzip"):
            with gzip.open(path, "rt", encoding="utf-8") as stream:
                value = json.load(stream)
        else:
            with path.open("r", encoding="utf-8") as stream:
                value = json.load(stream)
    except (OSError, EOFError, gzip.BadGzipFile, json.JSONDecodeError) as error:
        raise InventoryError("invalid heightmap: %s (%s)" % (path, error)) from error
    if not isinstance(value, dict):
        raise InventoryError("heightmap envelope must be an object: %s" % path)
    required = ("resolution", "width", "height", "format", "data")
    if any(key not in value for key in required):
        raise InventoryError("heightmap schema missing required field: %s" % path)
    resolution = value["resolution"]
    if any(isinstance(value[field], bool) or not isinstance(value[field], int) or value[field] < 1 for field in ("resolution", "width", "height")) or value["width"] != resolution or value["height"] != resolution:
        raise InventoryError("heightmap dimensions are invalid: %s" % path)
    if value["format"] != "uint16" or not isinstance(value["data"], list) or len(value["data"]) != resolution * resolution:
        raise InventoryError("heightmap schema or data length is invalid: %s" % path)
    if any(not isinstance(item, int) or isinstance(item, bool) or not 0 <= item <= 65535 for item in value["data"]):
        raise InventoryError("heightmap contains non-uint16 values: %s" % path)
    return value


def _validate_image(path: Path, label: str) -> Dict[str, int]:
    if Image is None:
        raise InventoryError("Pillow is required to validate %s" % path)
    try:
        with Image.open(path) as image:
            image.verify()
        with Image.open(path) as image:
            width, height = image.size
            image.load()
    except Exception as error:  # Pillow exposes several format-specific errors.
        raise InventoryError("invalid %s image: %s (%s)" % (label, path, error)) from error
    if width < 1 or height < 1:
        raise InventoryError("invalid %s image dimensions: %s" % (label, path))
    return {"width": width, "height": height}


def _positive_number(value: Any, field: str) -> None:
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value) or value <= 0:
        raise InventoryError("invalid metadata %s" % field)


def _validate_asset_metadata(record: Dict[str, Any], asset_path: Path, dimensions: Dict[str, int], label: str) -> None:
    """Require an exact optimized asset record and compare it with the file."""
    if set(record) != {"file", "width", "height", "file_size_bytes"}:
        raise InventoryError("invalid optimization asset record: %s" % label)
    if not isinstance(record["file"], str) or not record["file"] or "\\" in record["file"] or "/" in record["file"]:
        raise InventoryError("asset file must be a canonical relative filename: %s" % label)
    if record["file"] != asset_path.name:
        raise InventoryError("metadata asset filename mismatch: %s" % asset_path)
    for field in ("width", "height", "file_size_bytes"):
        if isinstance(record[field], bool) or not isinstance(record[field], int) or record[field] < 1:
            raise InventoryError("invalid asset %s: %s" % (field, label))
    if record["file_size_bytes"] != asset_path.stat().st_size:
        raise InventoryError("metadata byte size mismatch: %s" % asset_path)
    if (record["width"], record["height"]) != (dimensions["width"], dimensions["height"]):
        raise InventoryError("metadata dimensions mismatch: %s" % asset_path)


def _safe_reference(map_dir: Path, reference: Any, field: str) -> Optional[Path]:
    if reference is None:
        return None
    if not isinstance(reference, str) or not reference:
        raise InventoryError("unsafe %s asset reference in %s" % (field, map_dir))
    candidate = PurePosixPath(reference.replace("\\", "/"))
    if candidate.is_absolute() or ".." in candidate.parts or "." in candidate.parts or len(candidate.parts) != 1 or str(candidate) != reference.replace("\\", "/"):
        raise InventoryError("unsafe %s asset reference in %s: %s" % (field, map_dir, reference))
    resolved = (map_dir / Path(*candidate.parts)).resolve()
    if map_dir.resolve() not in resolved.parents and resolved != map_dir.resolve():
        raise InventoryError("unsafe %s asset reference in %s: %s" % (field, map_dir, reference))
    return resolved


def validate_inventory(root: Path, inventory: Path, expected_count: int, allow_unoptimized: bool = False) -> Dict[str, Any]:
    """Validate map identity, referenced assets, metadata, images, and heightmaps."""
    root = _resolved_root(root)
    declared = _load_json(Path(inventory))
    records = declared.get("maps")
    if not isinstance(records, list) or declared.get("count") != expected_count or len(records) != expected_count:
        raise InventoryError("inventory count does not equal expected count %d" % expected_count)
    expected: Set[Tuple[str, str]] = set()
    for record in records:
        if not isinstance(record, dict) or not isinstance(record.get("name"), str) or not isinstance(record.get("path"), str):
            raise InventoryError("inventory contains an invalid map record")
        path = PurePosixPath(record["path"].replace("\\", "/"))
        normalized_path = str(path)
        if path.is_absolute() or ".." in path.parts or "." in path.parts or normalized_path != record["path"].replace("\\", "/") or len(path.parts) != 1:
            raise InventoryError("unsafe inventory map path: %s" % record["path"])
        if any(existing_name == record["name"] for existing_name, _ in expected):
            raise InventoryError("duplicate inventory map name: %s" % record["name"])
        identity = (record["name"], str(path))
        if identity in expected:
            raise InventoryError("duplicate inventory map record: %s" % (identity,))
        expected.add(identity)

    actual_dirs = {item.name for item in root.iterdir() if item.is_dir()}
    expected_paths = {path for _, path in expected}
    if actual_dirs != expected_paths:
        raise InventoryError("map directory set mismatch; missing=%s unexpected=%s" % (sorted(expected_paths - actual_dirs), sorted(actual_dirs - expected_paths)))
    for name, relative_path in sorted(expected):
        map_dir = root / Path(*PurePosixPath(relative_path).parts)
        if map_dir.is_symlink() or root not in map_dir.resolve().parents:
            raise InventoryError("map directory escapes root: %s" % map_dir)
        _assert_contained(root, map_dir / "metadata.json", "metadata")
        metadata = _load_json(map_dir / "metadata.json")
        required_metadata = ("map_name", "map_size", "height_scale", "grid_scale", "heightmap_resolution", "format_version")
        if any(field not in metadata for field in required_metadata):
            raise InventoryError("map metadata is missing required identity/scalar fields: %s" % map_dir)
        if metadata.get("map_name") != name or not isinstance(metadata["format_version"], str) or not metadata["format_version"]:
            raise InventoryError("metadata map_name mismatch: %s" % map_dir)
        for field in ("map_size", "heightmap_resolution"):
            if isinstance(metadata[field], bool) or not isinstance(metadata[field], int) or metadata[field] < 1:
                raise InventoryError("invalid metadata %s: %s" % (field, map_dir))
        for field in ("height_scale", "grid_scale"):
            _positive_number(metadata[field], field)
            heightmap_paths = [map_dir / filename for filename in DEFAULT_HEIGHTMAP_NAMES
                               if (map_dir / filename).exists()]
            if len(heightmap_paths) != 1:
                raise InventoryError("expected exactly one heightmap asset: %s" % map_dir)
            heightmap_path = heightmap_paths[0]
        _assert_contained(root, heightmap_path, "heightmap")
        heightmap = _read_heightmap(heightmap_path)
        if metadata.get("heightmap_resolution") != heightmap["resolution"]:
            raise InventoryError("metadata heightmap resolution mismatch: %s" % map_dir)
        minimap_path = map_dir / "minimap.png"
        if not minimap_path.is_file() or minimap_path.is_symlink():
            raise InventoryError("missing minimap asset: %s" % map_dir)
        minimap_dimensions = _validate_image(minimap_path, "minimap")
        contour = metadata.get("contourmap")
        if "contourmap" in metadata and (
            not isinstance(contour, dict)
            or not isinstance(contour.get("file"), str)
            or not contour["file"]
        ):
            raise InventoryError("invalid contourmap metadata: %s" % map_dir)
        contour_reference = contour.get("file") if isinstance(contour, dict) else None
        contour_file_present = (map_dir / "contourmap.png").is_file()
        if contour_file_present != (contour_reference is not None):
            raise InventoryError("contour metadata and asset presence differ: %s" % map_dir)
        contour_path = _safe_reference(map_dir, contour_reference, "contourmap")
        if contour_path is not None:
            if not contour_path.is_file():
                raise InventoryError("referenced contour asset is missing: %s" % contour_path)
            if contour_path.is_symlink():
                raise InventoryError("contour asset must not be a symlink: %s" % contour_path)
            contour_dimensions = _validate_image(contour_path, "contourmap")
        optimization = metadata.get("optimization")
        if optimization is None:
            if not allow_unoptimized:
                raise InventoryError("optimization metadata is required: %s" % map_dir)
            continue
        if not isinstance(optimization, dict) or set(optimization) != {"version", "heightmap_factor", "image_max_dimension", "image_palette_colors", "assets"}:
            raise InventoryError("invalid optimization metadata: %s" % map_dir)
        if optimization["version"] != OPTIMIZATION_VERSION or optimization["heightmap_factor"] != 2:
            raise InventoryError("unsupported optimization version or factor: %s" % map_dir)
        for field in ("image_max_dimension", "image_palette_colors"):
            if isinstance(optimization[field], bool) or not isinstance(optimization[field], int) or optimization[field] < 1:
                raise InventoryError("invalid optimization %s: %s" % (field, map_dir))
        assets = optimization["assets"]
        expected_asset_names = {"heightmap", "minimap"} | ({"contourmap"} if contour_reference is not None else set())
        if not isinstance(assets, dict) or set(assets) != expected_asset_names:
            raise InventoryError("optimization assets do not match referenced assets: %s" % map_dir)
        _validate_asset_metadata(assets["heightmap"], heightmap_path, {"width": heightmap["width"], "height": heightmap["height"]}, "heightmap")
        _validate_asset_metadata(assets["minimap"], minimap_path, minimap_dimensions, "minimap")
        if contour_path is not None:
            _validate_asset_metadata(assets["contourmap"], contour_path, contour_dimensions, "contourmap")
        for field in ("minimap", "heightmap"):
            reference = metadata.get(field)
            if reference is not None:
                referenced = _safe_reference(map_dir, reference, field)
                if referenced is None or not referenced.is_file():
                    raise InventoryError("referenced %s asset is missing: %s" % (field, map_dir))
    return {"status": "VALID", "root": str(root), "map_count": expected_count, "map_names": sorted(name for name, _ in expected)}


def _validate_manifest(manifest: Dict[str, Any], label: str, verify_root: bool = True) -> Dict[str, Dict[str, Any]]:
    files = manifest.get("files")
    if not isinstance(files, list) or not files:
        raise InventoryError("%s manifest files must be nonempty" % label)
    indexed: Dict[str, Dict[str, Any]] = {}
    for item in files:
        if not isinstance(item, dict):
            raise InventoryError("%s manifest contains an invalid file entry" % label)
        key = _manifest_path_key(item.get("path"))
        if key in indexed:
            raise InventoryError("%s manifest contains duplicate paths" % label)
        if isinstance(item.get("bytes"), bool) or not isinstance(item.get("bytes"), int) or item["bytes"] < 0:
            raise InventoryError("%s manifest contains invalid byte totals" % label)
        if not isinstance(item.get("sha256"), str) or not SHA256_RE.fullmatch(item["sha256"]):
            raise InventoryError("%s manifest contains invalid file hashes" % label)
        derived_path, derived_name = _map_root_and_name(key)
        declared_path, declared_name = item.get("map_path"), item.get("map_name")
        if (derived_path, derived_name) != (declared_path, declared_name):
            raise InventoryError("%s manifest map identity does not match file path" % label)
        indexed[key] = item
    total = sum(item["bytes"] for item in files)
    if manifest.get("total_bytes") != total or manifest.get("totals", {}).get("complete_shared_bytes") != total:
        raise InventoryError("%s manifest byte total is inconsistent" % label)
    if manifest.get("file_count") != len(files):
        raise InventoryError("%s manifest file count is inconsistent" % label)
    identities = {(item["map_path"], item["map_name"]) for item in files if item.get("map_name") is not None}
    if not identities or any(not isinstance(path, str) or not isinstance(name, str) for path, name in identities):
        raise InventoryError("%s manifest map identities are invalid" % label)
    if manifest.get("map_count") != len({name for _, name in identities}):
        raise InventoryError("%s manifest map count is inconsistent" % label)
    expected_totals = {
        "complete_shared_bytes": total,
        "map_bytes": sum(item["bytes"] for item in files if item.get("map_name") is not None),
        "calculation_bytes": sum(item["bytes"] for item in files if item.get("class") == "calculation"),
        "visual_bytes": sum(item["bytes"] for item in files if item.get("class") == "visual"),
    }
    if manifest.get("totals") != expected_totals:
        raise InventoryError("%s manifest derived totals are inconsistent" % label)
    root_value = manifest.get("root")
    if verify_root and isinstance(root_value, str) and Path(root_value).is_dir():
        actual = build_manifest(Path(root_value))
        actual_files = _validate_manifest({**actual, "root": root_value}, "%s actual" % label, verify_root=False)
        if {path: (item["bytes"], item["sha256"]) for path, item in indexed.items()} != {path: (item["bytes"], item["sha256"]) for path, item in actual_files.items()}:
            raise InventoryError("%s manifest does not match actual files" % label)
    return indexed


def _decimal_limit(value: Any) -> Decimal:
    try:
        limit = Decimal(str(value))
    except (InvalidOperation, ValueError) as error:
        raise ValueError("invalid decimal threshold: %s" % value) from error
    if not 0 < limit <= 1:
        raise ValueError("threshold must be greater than 0 and at most 1")
    return limit


def compare_manifests(
    baseline: Dict[str, Any], candidate: Dict[str, Any], strict_limit: float,
    fallback_limit: float, allow_exact_limit_fallback: bool,
) -> Dict[str, Any]:
    """Compare complete and map-only bytes, with exact decimal boundary handling."""
    baseline_files = _validate_manifest(baseline, "baseline")
    candidate_files = _validate_manifest(candidate, "candidate")
    if set(baseline_files) != set(candidate_files):
        raise InventoryError("baseline and candidate file paths differ")
    baseline_identities = {(v.get("map_path"), v.get("map_name")) for v in baseline_files.values() if v.get("map_name") is not None}
    candidate_identities = {(v.get("map_path"), v.get("map_name")) for v in candidate_files.values() if v.get("map_name") is not None}
    if baseline_identities != candidate_identities:
        raise InventoryError("baseline and candidate map identities differ")
    baseline_bytes = baseline["total_bytes"]
    candidate_bytes = candidate["total_bytes"]
    if baseline_bytes <= 0:
        raise ValueError("baseline total bytes must be positive")
    if baseline.get("root") and candidate.get("root") and Path(baseline["root"]).resolve() == Path(candidate["root"]).resolve():
        raise InventoryError("baseline and candidate roots are identical")
    baseline_hashes = {path: item["sha256"] for path, item in baseline_files.items()}
    candidate_hashes = {path: item["sha256"] for path, item in candidate_files.items()}
    if baseline_hashes and baseline_hashes == candidate_hashes:
        raise InventoryError("baseline and candidate checksum sets are identical")
    strict = _decimal_limit(strict_limit)
    fallback = _decimal_limit(fallback_limit)
    ratio = Decimal(candidate_bytes) / Decimal(baseline_bytes)
    if ratio < strict:
        status, exit_code = "STRICT_PASS", STRICT_EXIT
    elif ratio == fallback:
        status = "EXACT_FALLBACK"
        exit_code = STRICT_EXIT if allow_exact_limit_fallback else EXACT_FALLBACK_EXIT
    else:
        status, exit_code = "OVER_LIMIT", VALIDATION_EXIT
    return {
        "status": status,
        "exit_code": exit_code,
        "baseline_bytes": baseline_bytes,
        "candidate_bytes": candidate_bytes,
        "percentage": str((ratio * Decimal(100)).quantize(Decimal("0.000001"))),
        "strict_limit": str(strict),
        "fallback_limit": str(fallback),
        "map_baseline_bytes": baseline.get("totals", {}).get("map_bytes", 0),
        "map_candidate_bytes": candidate.get("totals", {}).get("map_bytes", 0),
    }


def _write_json(path: Path, value: Dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    with path.open("w", encoding="utf-8", newline="\n") as stream:
        json.dump(value, stream, indent=2, sort_keys=True)
        stream.write("\n")


def _parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description="Measure and validate the offline shared map payload.", allow_abbrev=False)
    subparsers = parser.add_subparsers(dest="command", required=True)
    manifest = subparsers.add_parser("manifest", help="build a file manifest")
    manifest.add_argument("--root", type=Path, required=True)
    manifest.add_argument("--output", type=Path, required=True)
    validate = subparsers.add_parser("validate", help="validate a processed-map inventory")
    validate.add_argument("--root", type=Path, required=True)
    validate.add_argument("--inventory", type=Path, required=True)
    validate.add_argument("--expected-count", type=int, required=True)
    validate.add_argument("--allow-unoptimized", action="store_true", help="allow legacy metadata without optimization records")
    compare = subparsers.add_parser("compare", help="compare candidate bytes to a baseline manifest")
    compare.add_argument("--baseline", type=Path, required=True)
    compare.add_argument("--root", type=Path, required=True)
    compare.add_argument("--output", type=Path, required=True)
    compare.add_argument("--strict-limit", type=str, default="0.25")
    compare.add_argument("--fallback-limit", type=str, default="0.25")
    compare.add_argument("--allow-exact-limit-fallback", action="store_true")
    return parser


def main(argv: Optional[List[str]] = None) -> int:
    args = _parser().parse_args(argv)
    try:
        if args.command == "manifest":
            manifest = build_manifest(args.root)
            _write_json(args.output, manifest)
            print(json.dumps({"status": "VALID", "root": manifest["root"], "file_count": manifest["file_count"], "map_count": manifest["map_count"], "totals": manifest["totals"]}, sort_keys=True))
            return 0
        if args.command == "validate":
            result = validate_inventory(args.root, args.inventory, args.expected_count, args.allow_unoptimized)
            print(json.dumps(result, sort_keys=True))
            return 0
        baseline = _load_json(args.baseline)
        candidate = build_manifest(args.root)
        _write_json(args.output, candidate)
        result = compare_manifests(baseline, candidate, args.strict_limit, args.fallback_limit, args.allow_exact_limit_fallback)
        print(json.dumps(result, sort_keys=True))
        return result["exit_code"]
    except (InventoryError, OSError, ValueError) as error:
        print("ERROR: %s" % error, file=sys.stderr)
        return VALIDATION_EXIT


if __name__ == "__main__":
    raise SystemExit(main())