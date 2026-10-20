#!/usr/bin/env python3
"""Build the allowlisted browser map-data package used by Android staging.

This deliberately packages only the base calculator assets. Flow, terrain,
obstruction, and processor/QA artifacts remain maintainer-side until a
separate runtime contract is approved.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import sys
import tempfile
from pathlib import Path
from typing import Any


class PackagingError(ValueError):
    """An actionable input or packaging contract error."""


_REQUIRED_FILES = ("metadata.json",)
_OPTIONAL_FILES = ("minimap.png", "contourmap.png")
_HEIGHTMAP_CANDIDATES = ("heightmap.json.gz", "heightmap.json.gzip", "heightmap.json")


def _under_root(path: Path, root: Path, description: str) -> Path:
    """Resolve a path and reject symlink or traversal escapes from root."""
    try:
        resolved = path.resolve(strict=True)
        resolved.relative_to(root)
    except (FileNotFoundError, OSError) as exc:
        raise PackagingError(f"{description} does not exist: {path}") from exc
    except ValueError as exc:
        raise PackagingError(f"{description} escapes source root: {path}") from exc
    return resolved


def _relative_manifest_path(value: Any, field: str) -> Path:
    if not isinstance(value, str) or not value.strip():
        raise PackagingError(f"manifest {field} must be a non-empty relative path")
    candidate = Path(value)
    if (
        candidate.is_absolute()
        or bool(candidate.drive)
        or value.startswith(("/", "\\"))
        or any(part == ".." for part in candidate.parts)
    ):
        raise PackagingError(f"manifest {field} must not be absolute or contain '..': {value!r}")
    if candidate == Path(".") or any(part == "" for part in candidate.parts):
        raise PackagingError(f"manifest {field} is not a safe map path: {value!r}")
    return candidate


def _load_map_entries(maps_manifest: Path) -> list[dict[str, Any]]:
    try:
        with maps_manifest.open("r", encoding="utf-8") as handle:
            document = json.load(handle)
    except (OSError, UnicodeError, json.JSONDecodeError) as exc:
        raise PackagingError(f"cannot read maps manifest {maps_manifest}: {exc}") from exc

    entries = document.get("maps") if isinstance(document, dict) else None
    if not isinstance(entries, list):
        raise PackagingError("maps manifest must contain a list at key 'maps'")
    if not entries:
        raise PackagingError("maps manifest must contain at least one map entry")

    result: list[dict[str, Any]] = []
    seen_paths: set[Path] = set()
    for index, entry in enumerate(entries):
        if not isinstance(entry, dict):
            raise PackagingError(f"maps manifest entry {index} must be an object")
        name = entry.get("name")
        if not isinstance(name, str) or not name.strip():
            raise PackagingError(f"maps manifest entry {index} must have a non-empty string name")
        map_path = _relative_manifest_path(entry.get("path"), f"entry {index} path")
        if map_path in seen_paths:
            raise PackagingError(f"duplicate map path in manifest: {map_path}")
        seen_paths.add(map_path)
        result.append({"name": name, "path": map_path})
    return result


def _file_record(relative_path: Path, source_path: Path, file_class: str) -> dict[str, Any]:
    return {
        "class": file_class,
        "path": relative_path.as_posix(),
        "bytes": source_path.stat().st_size,
    }


def _validate_selections(
    source_root: Path,
    entries: list[dict[str, Any]],
    include_contours: bool,
) -> tuple[list[tuple[Path, Path, str]], list[dict[str, str]]]:
    """Resolve and validate every source asset before destructive cleanup."""
    selections: list[tuple[Path, Path, str]] = []
    missing_optional: list[dict[str, str]] = []

    for entry in entries:
        map_path = entry["path"]
        source_map = _under_root(source_root / map_path, source_root, f"map path {map_path}")
        if not source_map.is_dir():
            raise PackagingError(f"map path is not a directory: {map_path}")

        selected: list[tuple[str, str]] = [("metadata.json", "metadata")]
        heightmap_name = next(
            (name for name in _HEIGHTMAP_CANDIDATES if (source_map / name).exists()), None
        )
        if heightmap_name is None:
            raise PackagingError(f"map {map_path} is missing required metadata/heightmap asset")
        selected.append((heightmap_name, "heightmap"))
        if (source_map / "metadata.json").exists() is False:
            raise PackagingError(f"map {map_path} is missing required metadata.json")
        if (source_map / "minimap.png").exists():
            selected.append(("minimap.png", "minimap"))
        else:
            missing_optional.append({"map": map_path.as_posix(), "file": "minimap.png"})
        if include_contours:
            if (source_map / "contourmap.png").exists():
                selected.append(("contourmap.png", "contour"))
            else:
                missing_optional.append({"map": map_path.as_posix(), "file": "contourmap.png"})

        for filename, file_class in selected:
            source_file = _under_root(source_map / filename, source_root, f"asset {map_path / filename}")
            if not source_file.is_file():
                raise PackagingError(f"required asset is not a regular file: {map_path / filename}")
            selections.append((map_path / filename, source_file, file_class))

    return selections, missing_optional


def _reject_destination_symlink_components(destination_input: Path) -> None:
    """Reject existing symlink components before resolving the destination.

    Python 3.11 exposes symbolic links through ``Path.is_symlink()``, but it
    does not provide a portable, complete test for every Windows junction or
    reparse-point kind. Such objects remain a documented residual risk.
    """
    absolute_input = Path(os.path.abspath(destination_input))
    current = Path(absolute_input.anchor)
    for component in absolute_input.parts[1:]:
        current /= component
        if current.is_symlink():
            if current == absolute_input:
                raise PackagingError(f"destination root must not be a symlink: {destination_input}")
            raise PackagingError(
                f"destination root must not contain a symlink component: {current}"
            )


def _remove_owned_path(path: Path) -> None:
    if path.is_symlink() or path.is_file():
        path.unlink()
    elif path.is_dir():
        shutil.rmtree(path)


def _validate_existing_audit_path(audit_path: Path) -> None:
    """Reject an existing audit pathname that is not a regular, non-link file."""
    if (audit_path.exists() or audit_path.is_symlink()) and (
        audit_path.is_symlink() or not audit_path.is_file()
    ):
        raise PackagingError(f"existing audit path must be a regular file: {audit_path}")


def _commit_staged_package(
    staged_destination: Path,
    staged_audit: Path,
    destination_root: Path,
    audit_path: Path,
) -> None:
    """Publish staged outputs, restoring owned old paths if publication fails."""
    parent = destination_root.parent
    destination_backup: Path | None = None
    audit_backup: Path | None = None
    moved_destination = False
    moved_audit = False
    published_destination = False
    published_audit = False
    try:
        if destination_root.is_symlink():
            raise PackagingError(f"destination root must not be a symlink: {destination_root}")
        _validate_existing_audit_path(audit_path)
        destination_backup = Path(
            tempfile.mkdtemp(prefix=f".{destination_root.name}.backup-", dir=parent)
        )
        shutil.rmtree(destination_backup)
        if audit_path.exists() or audit_path.is_symlink():
            audit_fd, audit_backup_name = tempfile.mkstemp(
                prefix=f".{audit_path.name}.backup-", dir=parent
            )
            audit_backup = Path(audit_backup_name)
            os.close(audit_fd)
            audit_backup.unlink()
        if destination_root.exists():
            os.replace(destination_root, destination_backup)
            moved_destination = True
        if audit_path.exists() or audit_path.is_symlink():
            os.replace(audit_path, audit_backup)
            moved_audit = True
        os.replace(staged_destination, destination_root)
        published_destination = True
        os.replace(staged_audit, audit_path)
        published_audit = True
    except Exception:
        if published_audit:
            _remove_owned_path(audit_path)
        if moved_audit and audit_backup is not None and audit_backup.exists():
            os.replace(audit_backup, audit_path)
        if published_destination:
            _remove_owned_path(destination_root)
        if moved_destination and destination_backup is not None and destination_backup.exists():
            os.replace(destination_backup, destination_root)
        raise
    finally:
        if destination_backup is not None and destination_backup.exists():
            _remove_owned_path(destination_backup)
        if audit_backup is not None and audit_backup.exists():
            _remove_owned_path(audit_backup)


def build_runtime_package(
    source_root: Path,
    destination_root: Path,
    maps_manifest: Path,
    include_contours: bool = False,
) -> dict[str, Any]:
    """Copy the base runtime allowlist and return its deterministic audit data."""
    source_root = Path(source_root).resolve()
    maps_manifest = Path(maps_manifest)
    if not source_root.is_dir():
        raise PackagingError(f"source root is not a directory: {source_root}")
    if not maps_manifest.is_file():
        raise PackagingError(f"maps manifest is not a file: {maps_manifest}")

    entries = _load_map_entries(maps_manifest)
    destination_input = Path(destination_root)
    _reject_destination_symlink_components(destination_input)
    destination_root = destination_input.resolve(strict=False)
    if destination_root == Path.cwd() or destination_root == Path(destination_root.anchor):
        raise PackagingError(f"destination root must be a dedicated non-root directory: {destination_root}")
    if destination_root == source_root or source_root.is_relative_to(destination_root):
        raise PackagingError(f"destination root must not contain the source root: {destination_root}")
    if destination_root.is_relative_to(source_root):
        raise PackagingError(f"destination root must not be inside the source root: {destination_root}")
    selections, missing_optional = _validate_selections(source_root, entries, include_contours)
    if destination_root.exists() and not destination_root.is_dir():
        raise PackagingError(f"destination root is not a directory: {destination_root}")

    destination_root.parent.mkdir(parents=True, exist_ok=True)
    staging_root: Path | None = None
    staged_audit: Path | None = None
    try:
        staging_root = Path(
            tempfile.mkdtemp(
                prefix=f".{destination_root.name}.staging-", dir=destination_root.parent
            )
        )
        audit_fd, staged_audit_name = tempfile.mkstemp(
            prefix=f".{destination_root.name}.audit-", suffix=".tmp", dir=destination_root.parent
        )
        staged_audit = Path(staged_audit_name)
        os.close(audit_fd)
        copied: list[dict[str, Any]] = []
        totals_by_extension: dict[str, int] = {}
        totals_by_class: dict[str, int] = {}

        for relative_path, source_file, file_class in selections:
            map_path = relative_path.parent
            destination_map = staging_root / map_path
            destination_map.mkdir(parents=True, exist_ok=True)
            destination_file = staging_root / relative_path
            shutil.copyfile(source_file, destination_file)
            record = _file_record(relative_path, source_file, file_class)
            copied.append(record)
            totals_by_extension[source_file.suffix] = totals_by_extension.get(source_file.suffix, 0) + record["bytes"]
            totals_by_class[file_class] = totals_by_class.get(file_class, 0) + record["bytes"]

        copied.sort(key=lambda record: record["path"])
        missing_optional.sort(key=lambda record: (record["map"], record["file"]))
        manifest = {
            "schema_version": 1,
            "profile": "base-with-contours" if include_contours else "base",
            "map_count": len(entries),
            "files": copied,
            "missing_optional_files": missing_optional,
            "totals": {
                "file_count": len(copied),
                "bytes": sum(record["bytes"] for record in copied),
                "by_extension": dict(sorted(totals_by_extension.items())),
                "by_class": dict(sorted(totals_by_class.items())),
            },
        }
        manifest_path = "runtime-package-manifest.json"
        manifest["manifest_path"] = manifest_path
        audit_path = destination_root.parent / manifest_path
        with staged_audit.open("w", encoding="utf-8", newline="\n") as handle:
            json.dump(manifest, handle, ensure_ascii=True, separators=(",", ":"), sort_keys=True)
            handle.write("\n")
        _commit_staged_package(staging_root, staged_audit, destination_root, audit_path)
        return manifest
    finally:
        if staging_root is not None and staging_root.exists():
            shutil.rmtree(staging_root, ignore_errors=True)
        if staged_audit is not None and staged_audit.exists():
            staged_audit.unlink(missing_ok=True)


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-root", type=Path, required=True)
    parser.add_argument("--destination-root", type=Path, required=True)
    parser.add_argument("--maps-manifest", type=Path, required=True)
    parser.add_argument("--include-contours", action="store_true")
    args = parser.parse_args(argv)
    try:
        result = build_runtime_package(
            args.source_root, args.destination_root, args.maps_manifest, args.include_contours
        )
    except PackagingError as exc:
        print(f"ERROR: {exc}", file=sys.stderr)
        return 1
    totals = result["totals"]
    print(
        f"Packaged {result['map_count']} maps, {totals['file_count']} files, "
        f"{totals['bytes']} bytes; manifest: {result['manifest_path']}"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
