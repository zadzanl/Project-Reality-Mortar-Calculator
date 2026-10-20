from __future__ import annotations

import json
from pathlib import Path

import pytest

from processor.package_runtime import PackagingError, build_runtime_package


def _write_manifest(root: Path, entries: list[dict[str, str]]) -> Path:
    path = root / "mapsList.json"
    path.write_text(json.dumps({"maps": entries}), encoding="utf-8")
    return path


def _make_map(root: Path, name: str = "alpha", *, contours: bool = True) -> Path:
    map_dir = root / name
    map_dir.mkdir(parents=True)
    (map_dir / "metadata.json").write_text('{"map_size": 1}', encoding="utf-8")
    (map_dir / "heightmap.json.gz").write_bytes(b"heightmap")
    (map_dir / "minimap.png").write_bytes(b"minimap")
    if contours:
        (map_dir / "contourmap.png").write_bytes(b"contours")
    (map_dir / "terrain").mkdir()
    (map_dir / "terrain" / "cost.bin").write_bytes(b"must not copy")
    (map_dir / "flow").mkdir()
    (map_dir / "flow" / "field.bin").write_bytes(b"must not copy")
    (map_dir / "obstructions.json").write_text("must not copy", encoding="utf-8")
    (map_dir / "qa.png").write_bytes(b"must not copy")
    return map_dir


def test_base_package_copies_only_allowlist_and_records_missing_optional(tmp_path: Path) -> None:
    source = tmp_path / "processed_maps"
    destination = tmp_path / "www" / "processed_maps"
    source.mkdir()
    _make_map(source, contours=False)
    manifest = _write_manifest(tmp_path, [{"name": "alpha", "path": "alpha"}])

    result = build_runtime_package(source, destination, manifest)

    assert sorted(path.relative_to(destination).as_posix() for path in destination.rglob("*") if path.is_file()) == [
        "alpha/heightmap.json.gz",
        "alpha/metadata.json",
        "alpha/minimap.png",
    ]
    assert result["profile"] == "base"
    assert result["missing_optional_files"] == []
    assert not (destination / "alpha" / "terrain").exists()
    assert not (destination / "alpha" / "flow").exists()
    assert not (destination / "alpha" / "obstructions.json").exists()
    assert not (destination / "alpha" / "qa.png").exists()
    assert (destination.parent / "runtime-package-manifest.json").is_file()


def test_malformed_manifest_is_rejected(tmp_path: Path) -> None:
    source = tmp_path / "source"
    source.mkdir()
    manifest = tmp_path / "mapsList.json"
    manifest.write_text('{"maps": {}}', encoding="utf-8")

    with pytest.raises(PackagingError, match="list"):
        build_runtime_package(source, tmp_path / "destination", manifest)


def test_empty_manifest_is_rejected_before_package_audit(tmp_path: Path) -> None:
    source = tmp_path / "source"
    source.mkdir()
    manifest = _write_manifest(tmp_path, [])
    destination = tmp_path / "destination"

    with pytest.raises(PackagingError, match="at least one map"):
        build_runtime_package(source, destination, manifest)

    assert not destination.exists()
    assert not (tmp_path / "runtime-package-manifest.json").exists()


def test_current_directory_cannot_be_used_as_destination_root(tmp_path: Path) -> None:
    source = tmp_path / "source"
    source.mkdir()
    _make_map(source)
    manifest = _write_manifest(tmp_path, [{"name": "alpha", "path": "alpha"}])

    with pytest.raises(PackagingError, match="dedicated non-root"):
        build_runtime_package(source, Path.cwd(), manifest)


def test_destination_nested_inside_source_is_rejected_without_deleting_source(
    tmp_path: Path,
) -> None:
    source = tmp_path / "source"
    source.mkdir()
    _make_map(source)
    manifest = _write_manifest(tmp_path, [{"name": "alpha", "path": "alpha"}])
    metadata = (source / "alpha" / "metadata.json").read_bytes()
    heightmap = (source / "alpha" / "heightmap.json.gz").read_bytes()

    with pytest.raises(PackagingError, match="inside the source root"):
        build_runtime_package(source, source / "alpha" / "output", manifest)

    assert (source / "alpha" / "metadata.json").read_bytes() == metadata
    assert (source / "alpha" / "heightmap.json.gz").read_bytes() == heightmap


@pytest.mark.parametrize("map_path", ["../outside", "C:/outside", "/outside"])
def test_unsafe_map_paths_are_rejected(tmp_path: Path, map_path: str) -> None:
    source = tmp_path / "source"
    source.mkdir()
    manifest = _write_manifest(tmp_path, [{"name": "bad", "path": map_path}])

    with pytest.raises(PackagingError, match="absolute|relative|safe"):
        build_runtime_package(source, tmp_path / "destination", manifest)


def test_duplicate_map_paths_are_rejected(tmp_path: Path) -> None:
    source = tmp_path / "source"
    source.mkdir()
    manifest = _write_manifest(
        tmp_path,
        [{"name": "one", "path": "same"}, {"name": "two", "path": "same"}],
    )

    with pytest.raises(PackagingError, match="duplicate"):
        build_runtime_package(source, tmp_path / "destination", manifest)


def test_missing_required_assets_are_rejected(tmp_path: Path) -> None:
    source = tmp_path / "source"
    source.mkdir()
    map_dir = source / "alpha"
    map_dir.mkdir()
    (map_dir / "metadata.json").write_text("{}", encoding="utf-8")
    manifest = _write_manifest(tmp_path, [{"name": "alpha", "path": "alpha"}])

    with pytest.raises(PackagingError, match="heightmap"):
        build_runtime_package(source, tmp_path / "destination", manifest)

    (map_dir / "heightmap.json.gz").write_bytes(b"heightmap")
    (map_dir / "metadata.json").unlink()
    with pytest.raises(PackagingError, match="metadata"):
        build_runtime_package(source, tmp_path / "destination-2", manifest)


def test_audit_manifest_is_deterministic(tmp_path: Path) -> None:
    source = tmp_path / "source"
    source.mkdir()
    _make_map(source)
    manifest = _write_manifest(tmp_path, [{"name": "alpha", "path": "alpha"}])

    first = build_runtime_package(source, tmp_path / "one" / "processed_maps", manifest)
    first_bytes = (tmp_path / "one" / "runtime-package-manifest.json").read_bytes()
    second = build_runtime_package(source, tmp_path / "two" / "processed_maps", manifest)
    second_bytes = (tmp_path / "two" / "runtime-package-manifest.json").read_bytes()

    assert first_bytes == second_bytes
    assert first["files"] == second["files"]
    assert first["totals"] == second["totals"]
    assert first["manifest_path"] == "runtime-package-manifest.json"
    assert json.loads(first_bytes) == first
    assert json.loads(second_bytes) == second


def test_reused_destination_removes_stale_forbidden_and_old_map_files(tmp_path: Path) -> None:
    source = tmp_path / "source"
    source.mkdir()
    _make_map(source)
    manifest = _write_manifest(tmp_path, [{"name": "alpha", "path": "alpha"}])
    destination = tmp_path / "www" / "processed_maps"
    (destination / "alpha" / "flow").mkdir(parents=True)
    (destination / "alpha" / "flow" / "field.bin").write_bytes(b"stale")
    (destination / "alpha" / "terrain").mkdir()
    (destination / "alpha" / "terrain" / "cost.bin").write_bytes(b"stale")
    (destination / "old-map").mkdir()
    (destination / "old-map" / "metadata.json").write_text("stale", encoding="utf-8")

    build_runtime_package(source, destination, manifest)

    assert not (destination / "alpha" / "flow").exists()
    assert not (destination / "alpha" / "terrain").exists()
    assert not (destination / "old-map").exists()
    assert (destination / "alpha" / "metadata.json").is_file()
    assert destination.parent.is_dir()


def test_include_contours_controls_contour_copy_and_profile(tmp_path: Path) -> None:
    source = tmp_path / "source"
    source.mkdir()
    _make_map(source)
    manifest = _write_manifest(tmp_path, [{"name": "alpha", "path": "alpha"}])

    base = build_runtime_package(source, tmp_path / "base" / "processed_maps", manifest)
    with_contours = build_runtime_package(
        source, tmp_path / "contours" / "processed_maps", manifest, include_contours=True
    )

    assert not (tmp_path / "base" / "processed_maps" / "alpha" / "contourmap.png").exists()
    assert (tmp_path / "contours" / "processed_maps" / "alpha" / "contourmap.png").is_file()
    assert base["profile"] == "base"
    assert with_contours["profile"] == "base-with-contours"
    assert with_contours["totals"]["by_class"]["contour"] == len(b"contours")


def test_missing_optional_assets_are_reported(tmp_path: Path) -> None:
    source = tmp_path / "source"
    source.mkdir()
    map_dir = _make_map(source)
    (map_dir / "minimap.png").unlink()
    (map_dir / "contourmap.png").unlink()
    manifest = _write_manifest(tmp_path, [{"name": "alpha", "path": "alpha"}])

    result = build_runtime_package(
        source, tmp_path / "destination" / "processed_maps", manifest, include_contours=True
    )

    assert result["missing_optional_files"] == [
        {"map": "alpha", "file": "contourmap.png"},
        {"map": "alpha", "file": "minimap.png"},
    ]


def test_symlink_escape_is_rejected_when_supported(tmp_path: Path) -> None:
    source = tmp_path / "source"
    source.mkdir()
    outside = tmp_path / "outside"
    outside.mkdir()
    _make_map(outside)
    link = source / "linked"
    try:
        link.symlink_to(outside / "alpha", target_is_directory=True)
    except (OSError, NotImplementedError):
        pytest.skip("symlinks are unavailable in this environment")
    manifest = _write_manifest(tmp_path, [{"name": "linked", "path": "linked"}])

    with pytest.raises(PackagingError, match="escapes"):
        build_runtime_package(source, tmp_path / "destination", manifest)


def test_existing_destination_symlink_is_rejected_without_touching_target(tmp_path: Path) -> None:
    source = tmp_path / "source"
    source.mkdir()
    _make_map(source)
    manifest = _write_manifest(tmp_path, [{"name": "alpha", "path": "alpha"}])
    external = tmp_path / "external"
    external.mkdir()
    sentinel = external / "sentinel.txt"
    sentinel.write_bytes(b"preserve")
    destination = tmp_path / "destination-link"
    try:
        destination.symlink_to(external, target_is_directory=True)
    except (OSError, NotImplementedError):
        pytest.skip("symlinks are unavailable in this environment")

    with pytest.raises(PackagingError, match="must not be a symlink"):
        build_runtime_package(source, destination, manifest)

    assert destination.is_symlink()
    assert sentinel.read_bytes() == b"preserve"


def test_failed_rebuild_preserves_existing_destination_and_audit(tmp_path: Path) -> None:
    source = tmp_path / "source"
    source.mkdir()
    _make_map(source, "alpha")
    manifest = _write_manifest(tmp_path, [{"name": "alpha", "path": "alpha"}])
    destination = tmp_path / "www" / "processed_maps"
    build_runtime_package(source, destination, manifest)
    (destination / "old-output.bin").write_bytes(b"old output")
    audit = destination.parent / "runtime-package-manifest.json"
    old_destination_bytes = {
        path.relative_to(destination).as_posix(): path.read_bytes()
        for path in destination.rglob("*")
        if path.is_file()
    }
    old_audit_bytes = audit.read_bytes()

    manifest = _write_manifest(
        tmp_path,
        [{"name": "alpha", "path": "alpha"}, {"name": "missing", "path": "missing"}],
    )
    with pytest.raises(PackagingError, match="map path missing"):
        build_runtime_package(source, destination, manifest)

    assert {
        path.relative_to(destination).as_posix(): path.read_bytes()
        for path in destination.rglob("*")
        if path.is_file()
    } == old_destination_bytes
    assert audit.read_bytes() == old_audit_bytes


def test_existing_audit_directory_is_rejected_without_touching_outputs(tmp_path: Path) -> None:
    source = tmp_path / "source"
    source.mkdir()
    _make_map(source)
    manifest = _write_manifest(tmp_path, [{"name": "alpha", "path": "alpha"}])
    destination = tmp_path / "www" / "processed_maps"
    build_runtime_package(source, destination, manifest)
    (destination / "old-output.bin").write_bytes(b"old output")
    audit = destination.parent / "runtime-package-manifest.json"
    audit.unlink()
    audit.mkdir()
    sentinel = audit / "sentinel.txt"
    sentinel.write_bytes(b"preserve")
    old_destination = {
        path.relative_to(destination).as_posix(): path.read_bytes()
        for path in destination.rglob("*")
        if path.is_file()
    }

    with pytest.raises(PackagingError, match="regular file"):
        build_runtime_package(source, destination, manifest)

    assert {
        path.relative_to(destination).as_posix(): path.read_bytes()
        for path in destination.rglob("*")
        if path.is_file()
    } == old_destination
    assert sentinel.read_bytes() == b"preserve"
    assert audit.is_dir()
    assert not list(destination.parent.glob(".processed_maps.staging-*"))
    assert not list(destination.parent.glob(".processed_maps.backup-*"))
    assert not list(destination.parent.glob(".runtime-package-manifest.json.backup-*"))


def test_staging_audit_allocation_failure_cleans_staging_and_preserves_outputs(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    source = tmp_path / "source"
    source.mkdir()
    _make_map(source)
    manifest = _write_manifest(tmp_path, [{"name": "alpha", "path": "alpha"}])
    destination = tmp_path / "www" / "processed_maps"
    build_runtime_package(source, destination, manifest)
    audit = destination.parent / "runtime-package-manifest.json"
    old_audit = audit.read_bytes()
    (destination / "old-output.bin").write_bytes(b"old output")
    old_destination = {
        path.relative_to(destination).as_posix(): path.read_bytes()
        for path in destination.rglob("*")
        if path.is_file()
    }
    import processor.package_runtime as package_runtime

    def fail_staged_audit_allocation(*args: object, **kwargs: object) -> tuple[int, str]:
        raise OSError("injected staged audit allocation failure")

    monkeypatch.setattr(package_runtime.tempfile, "mkstemp", fail_staged_audit_allocation)
    with pytest.raises(OSError, match="staged audit allocation failure"):
        build_runtime_package(source, destination, manifest)

    assert {
        path.relative_to(destination).as_posix(): path.read_bytes()
        for path in destination.rglob("*")
        if path.is_file()
    } == old_destination
    assert audit.read_bytes() == old_audit
    assert not list(destination.parent.glob(".processed_maps.staging-*"))
    assert not list(destination.parent.glob(".processed_maps.audit-*.tmp"))


def test_commit_audit_backup_allocation_failure_rolls_back_and_cleans_temps(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    source = tmp_path / "source"
    source.mkdir()
    _make_map(source)
    manifest = _write_manifest(tmp_path, [{"name": "alpha", "path": "alpha"}])
    destination = tmp_path / "www" / "processed_maps"
    build_runtime_package(source, destination, manifest)
    audit = destination.parent / "runtime-package-manifest.json"
    old_audit = audit.read_bytes()
    (destination / "old-output.bin").write_bytes(b"old output")
    old_destination = {
        path.relative_to(destination).as_posix(): path.read_bytes()
        for path in destination.rglob("*")
        if path.is_file()
    }
    import processor.package_runtime as package_runtime

    original_mkstemp = package_runtime.tempfile.mkstemp

    def fail_audit_backup_allocation(*args: object, **kwargs: object) -> tuple[int, str]:
        prefix = kwargs.get("prefix", args[1] if len(args) > 1 else "")
        if str(prefix).startswith(".runtime-package-manifest.json.backup-"):
            raise OSError("injected audit backup allocation failure")
        return original_mkstemp(*args, **kwargs)

    monkeypatch.setattr(package_runtime.tempfile, "mkstemp", fail_audit_backup_allocation)
    with pytest.raises(OSError, match="audit backup allocation failure"):
        build_runtime_package(source, destination, manifest)

    assert {
        path.relative_to(destination).as_posix(): path.read_bytes()
        for path in destination.rglob("*")
        if path.is_file()
    } == old_destination
    assert audit.read_bytes() == old_audit
    assert not list(destination.parent.glob(".processed_maps.staging-*"))
    assert not list(destination.parent.glob(".processed_maps.audit-*.tmp"))
    assert not list(destination.parent.glob(".processed_maps.backup-*"))
    assert not list(destination.parent.glob(".runtime-package-manifest.json.backup-*"))


def test_destination_publication_failure_rolls_back_and_cleans_transaction_artifacts(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    source = tmp_path / "source"
    source.mkdir()
    _make_map(source)
    manifest = _write_manifest(tmp_path, [{"name": "alpha", "path": "alpha"}])
    destination = tmp_path / "www" / "processed_maps"
    build_runtime_package(source, destination, manifest)
    (destination / "old-output.bin").write_bytes(b"old output")
    audit = destination.parent / "runtime-package-manifest.json"
    old_destination = {
        path.relative_to(destination).as_posix(): path.read_bytes()
        for path in destination.rglob("*")
        if path.is_file()
    }
    old_audit = audit.read_bytes()

    import processor.package_runtime as package_runtime

    original_replace = package_runtime.os.replace
    failed_publications: list[tuple[Path, Path]] = []

    def fail_staged_destination(source_path: Path, destination_path: Path) -> None:
        # Current commit order: old destination, old audit, staged destination, staged audit.
        source_path = Path(source_path)
        destination_path = Path(destination_path)
        if (
            destination_path == destination
            and source_path.name.startswith(f".{destination.name}.staging-")
        ):
            assert not destination.exists()
            assert not audit.exists()
            assert list(destination.parent.glob(".processed_maps.backup-*"))
            assert list(destination.parent.glob(".runtime-package-manifest.json.backup-*"))
            failed_publications.append((source_path, destination_path))
            raise OSError("injected staged destination publication failure")
        original_replace(source_path, destination_path)

    monkeypatch.setattr(package_runtime.os, "replace", fail_staged_destination)
    with pytest.raises(OSError, match="staged destination publication failure"):
        build_runtime_package(source, destination, manifest)

    assert len(failed_publications) == 1
    assert {
        path.relative_to(destination).as_posix(): path.read_bytes()
        for path in destination.rglob("*")
        if path.is_file()
    } == old_destination
    assert audit.read_bytes() == old_audit
    assert not list(destination.parent.glob(".processed_maps.staging-*"))
    assert not list(destination.parent.glob(".processed_maps.audit-*.tmp"))
    assert not list(destination.parent.glob(".processed_maps.backup-*"))
    assert not list(destination.parent.glob(".runtime-package-manifest.json.backup-*"))


def test_audit_publication_failure_rolls_back_and_cleans_transaction_artifacts(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    source = tmp_path / "source"
    source.mkdir()
    _make_map(source)
    manifest = _write_manifest(tmp_path, [{"name": "alpha", "path": "alpha"}])
    destination = tmp_path / "www" / "processed_maps"
    build_runtime_package(source, destination, manifest)
    (destination / "old-output.bin").write_bytes(b"old output")
    audit = destination.parent / "runtime-package-manifest.json"
    old_destination = {
        path.relative_to(destination).as_posix(): path.read_bytes()
        for path in destination.rglob("*")
        if path.is_file()
    }
    old_audit = audit.read_bytes()

    import processor.package_runtime as package_runtime

    original_replace = package_runtime.os.replace
    destination_published = False
    failed_publications: list[tuple[Path, Path]] = []

    def fail_staged_audit(source_path: Path, destination_path: Path) -> None:
        # Current commit order publishes the staged audit immediately after the destination.
        nonlocal destination_published
        source_path = Path(source_path)
        destination_path = Path(destination_path)
        if (
            destination_path == destination
            and source_path.name.startswith(f".{destination.name}.staging-")
        ):
            original_replace(source_path, destination_path)
            destination_published = True
            return
        if (
            destination_published
            and destination_path == audit
            and source_path.name.startswith(f".{destination.name}.audit-")
            and source_path.name.endswith(".tmp")
        ):
            assert destination.is_dir()
            assert not (destination / "old-output.bin").exists()
            assert not audit.exists()
            assert list(destination.parent.glob(".processed_maps.backup-*"))
            assert list(destination.parent.glob(".runtime-package-manifest.json.backup-*"))
            failed_publications.append((source_path, destination_path))
            raise OSError("injected staged audit publication failure")
        original_replace(source_path, destination_path)

    monkeypatch.setattr(package_runtime.os, "replace", fail_staged_audit)
    with pytest.raises(OSError, match="staged audit publication failure"):
        build_runtime_package(source, destination, manifest)

    assert destination_published
    assert len(failed_publications) == 1
    assert {
        path.relative_to(destination).as_posix(): path.read_bytes()
        for path in destination.rglob("*")
        if path.is_file()
    } == old_destination
    assert audit.read_bytes() == old_audit
    assert not list(destination.parent.glob(".processed_maps.staging-*"))
    assert not list(destination.parent.glob(".processed_maps.audit-*.tmp"))
    assert not list(destination.parent.glob(".processed_maps.backup-*"))
    assert not list(destination.parent.glob(".runtime-package-manifest.json.backup-*"))


def test_copy_failure_after_staging_copy_preserves_existing_outputs(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    source = tmp_path / "source"
    source.mkdir()
    _make_map(source)
    manifest = _write_manifest(tmp_path, [{"name": "alpha", "path": "alpha"}])
    destination = tmp_path / "www" / "processed_maps"
    build_runtime_package(source, destination, manifest)
    (destination / "old-output.bin").write_bytes(b"old output")
    audit = destination.parent / "runtime-package-manifest.json"
    old_destination = {
        path.relative_to(destination).as_posix(): path.read_bytes()
        for path in destination.rglob("*")
        if path.is_file()
    }
    old_audit = audit.read_bytes()
    import processor.package_runtime as package_runtime

    original_copyfile = package_runtime.shutil.copyfile
    calls = 0

    def failing_copyfile(source_file: Path, destination_file: Path) -> None:
        nonlocal calls
        calls += 1
        if calls == 2:
            raise OSError("injected copy failure")
        original_copyfile(source_file, destination_file)

    monkeypatch.setattr(package_runtime.shutil, "copyfile", failing_copyfile)
    with pytest.raises(OSError, match="injected copy failure"):
        build_runtime_package(source, destination, manifest)

    assert {
        path.relative_to(destination).as_posix(): path.read_bytes()
        for path in destination.rglob("*")
        if path.is_file()
    } == old_destination
    assert audit.read_bytes() == old_audit
    assert not list(destination.parent.glob(".processed_maps.staging-*"))
    assert not list(destination.parent.glob(".processed_maps.audit-*.tmp"))


def test_audit_write_failure_preserves_existing_outputs(
    tmp_path: Path, monkeypatch: pytest.MonkeyPatch
) -> None:
    source = tmp_path / "source"
    source.mkdir()
    _make_map(source)
    manifest = _write_manifest(tmp_path, [{"name": "alpha", "path": "alpha"}])
    destination = tmp_path / "www" / "processed_maps"
    build_runtime_package(source, destination, manifest)
    (destination / "old-output.bin").write_bytes(b"old output")
    audit = destination.parent / "runtime-package-manifest.json"
    old_destination = {
        path.relative_to(destination).as_posix(): path.read_bytes()
        for path in destination.rglob("*")
        if path.is_file()
    }
    old_audit = audit.read_bytes()

    def failing_dump(*args: object, **kwargs: object) -> None:
        raise OSError("injected audit failure")

    import processor.package_runtime as package_runtime

    monkeypatch.setattr(package_runtime.json, "dump", failing_dump)
    with pytest.raises(OSError, match="injected audit failure"):
        build_runtime_package(source, destination, manifest)

    assert {
        path.relative_to(destination).as_posix(): path.read_bytes()
        for path in destination.rglob("*")
        if path.is_file()
    } == old_destination
    assert audit.read_bytes() == old_audit
    assert not list(destination.parent.glob(".processed_maps.staging-*"))
    assert not list(destination.parent.glob(".processed_maps.audit-*.tmp"))


def test_invalid_utf8_manifest_is_rejected(tmp_path: Path) -> None:
    source = tmp_path / "source"
    source.mkdir()
    manifest = tmp_path / "mapsList.json"
    manifest.write_bytes(b'{"maps": [\xff]}')

    with pytest.raises(PackagingError, match="cannot read maps manifest"):
        build_runtime_package(source, tmp_path / "destination", manifest)


def test_destination_ancestor_symlink_is_rejected_when_supported(tmp_path: Path) -> None:
    source = tmp_path / "source"
    source.mkdir()
    _make_map(source)
    manifest = _write_manifest(tmp_path, [{"name": "alpha", "path": "alpha"}])
    external = tmp_path / "external"
    external.mkdir()
    linked_parent = tmp_path / "linked-parent"
    try:
        linked_parent.symlink_to(external, target_is_directory=True)
    except (OSError, NotImplementedError):
        pytest.skip("symlinks are unavailable in this environment")

    with pytest.raises(PackagingError, match="symlink component"):
        build_runtime_package(source, linked_parent / "destination", manifest)

    assert not (external / "destination").exists()
