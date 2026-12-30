"""Minimal reader for Refractor 2 (.con/.tweak) templates and .baf animations.

Maintainer tooling only: it reads a local Project Reality install, read-only.
Standard library only.
"""

from __future__ import annotations

import posixpath
import re
import struct
import zipfile
from pathlib import Path

OBJECT_ARCHIVES = (
    "objects_weapons_server.zip",
    "objects_vehicles_server.zip",
    "objects_common_server.zip",
)

MAX_ZIP_ENTRY_BYTES = 64 * 1024 * 1024


def read_zip_entry_capped(
    archive: zipfile.ZipFile,
    entry: str | zipfile.ZipInfo,
    max_bytes: int = MAX_ZIP_ENTRY_BYTES,
) -> bytes:
    """Read a ZIP entry, enforcing ``max_bytes`` on header and decompressed stream."""
    if max_bytes < 0:
        raise ValueError(f"invalid max_bytes {max_bytes}")
    info = entry if isinstance(entry, zipfile.ZipInfo) else archive.getinfo(entry)
    if info.file_size < 0 or info.file_size > max_bytes:
        raise ValueError(
            f"zip entry {info.filename!r} declared size {info.file_size} exceeds {max_bytes} bytes"
        )
    chunks: list[bytes] = []
    total = 0
    chunk_size = 64 * 1024
    with archive.open(entry, "r") as stream:
        while True:
            to_read = min(chunk_size, max_bytes - total + 1)
            chunk = stream.read(to_read)
            if not chunk:
                break
            total += len(chunk)
            if total > max_bytes:
                raise ValueError(
                    f"zip entry {info.filename!r} decompressed stream exceeds {max_bytes} bytes"
                )
            chunks.append(chunk)
    return b"".join(chunks)


class VirtualFs:
    """Case-insensitive view of the object archives, rooted at ``objects/``."""

    def __init__(self, content_dir: Path, archives: tuple[str, ...] = OBJECT_ARCHIVES):
        self.files: dict[str, tuple[zipfile.ZipFile, str]] = {}
        self.archives: list[zipfile.ZipFile] = []
        for name in archives:
            self.add_archive(content_dir / name)

    def add_archive(self, archive_path: Path) -> list[str]:
        archive = zipfile.ZipFile(archive_path)
        self.archives.append(archive)
        added: list[str] = []
        for entry in archive.namelist():
            key = "objects/" + entry.lower().replace("\\", "/")
            self.files[key] = (archive, entry)
            added.append(key)
        return added

    def close(self) -> None:
        for archive in self.archives:
            archive.close()
        self.archives.clear()

    def clone(self) -> VirtualFs:
        copy = VirtualFs.__new__(VirtualFs)
        copy.files = self.files.copy()
        copy.archives = []
        return copy

    def read(self, path: str) -> bytes:
        archive, entry = self.files[path]
        return read_zip_entry_capped(archive, entry)

    def text(self, path: str) -> str:
        return self.read(path).decode("latin-1")

    def resolve(self, current: str, target: str) -> str | None:
        target = target.strip('"').lower().replace("\\", "/")
        for base in (posixpath.dirname(current), "", "objects"):
            candidate = posixpath.normpath(posixpath.join(base, target))
            for path in (candidate, candidate + ".con", candidate + ".tweak"):
                if path in self.files:
                    return path
        return None


class Template:
    def __init__(self, name: str, kind: str, source: str):
        self.name = name
        self.kind = kind
        self.source = source
        self.props: dict[str, str] = {}
        # Each child is [child_name_lower, {instance transform props}].
        self.children: list[list] = []

    def clone(self) -> Template:
        copy = Template(self.name, self.kind, self.source)
        copy.props = self.props.copy()
        copy.children = [[child_name, inst.copy()] for child_name, inst in self.children]
        return copy

    def number(self, key: str, default: float | None = None) -> float | None:
        raw = self.props.get(key.lower())
        if raw is None:
            return default
        # Distributions look like "CRD_NONE/30/0/0"; the value is the second field.
        if raw.startswith("CRD_"):
            parts = raw.split("/")
            if len(parts) < 2:
                return default
            raw = parts[1]
        match = re.search(r"-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?", raw)
        return float(match.group()) if match else default


class TemplateDb:
    def __init__(self, fs: VirtualFs, parent: TemplateDb | None = None):
        self.fs = fs
        self.parent = parent
        self.templates: dict[str, Template] = {}
        self._active: Template | None = None
        self._child: list | None = None
        self._loaded_paths: set[str] = set() if parent is None else parent._loaded_paths.copy()

    def load_paths(self, paths: list[str], force: bool = False) -> None:
        unique = sorted(set(paths))
        for suffix in (".con", ".tweak"):
            for path in unique:
                if path.endswith(suffix) and (force or path not in self._loaded_paths):
                    self._active = None
                    self._child = None
                    self._run(path, [], 0)

    def load_all(self) -> None:
        self.load_paths(list(self.fs.files))

    def get(self, name: str) -> Template | None:
        key = name.lower()
        local = self.templates.get(key)
        if local is not None:
            return local
        return self.parent.get(key) if self.parent is not None else None

    def _get_mutable(self, name: str) -> Template | None:
        key = name.lower()
        local = self.templates.get(key)
        if local is not None:
            return local
        if self.parent is not None:
            inherited = self.parent.get(key)
            if inherited is not None:
                cloned = inherited.clone()
                self.templates[key] = cloned
                return cloned
        return None

    def _run(self, path: str, args: list[str], depth: int) -> None:
        if depth > 6:
            return
        if not args:
            self._loaded_paths.add(path)
        # Stack of [this_branch_active, any_branch_taken, parent_active].
        stack: list[list[bool]] = []
        in_rem = False
        for line in self.fs.text(path).splitlines():
            line = line.strip()
            if not line:
                continue
            for index, value in enumerate(args, start=1):
                line = line.replace(f"v_arg{index}", value)
            words = line.split()
            head = words[0].lower()
            if in_rem:
                in_rem = head != "endrem"
                continue
            if head == "beginrem":
                in_rem = True
                continue
            if head == "rem":
                continue
            active = not stack or stack[-1][0]
            if head == "if":
                result = active and _condition(words[1:])
                stack.append([result, result, active])
                continue
            if head == "elseif" and stack:
                _, taken, parent = stack[-1]
                result = parent and not taken and _condition(words[1:])
                stack[-1] = [result, taken or result, parent]
                continue
            if head == "else" and stack:
                _, taken, parent = stack[-1]
                stack[-1] = [parent and not taken, True, parent]
                continue
            if head == "endif" and stack:
                stack.pop()
                continue
            if not active:
                continue
            if head in ("include", "run") and len(words) > 1:
                target = self.fs.resolve(path, words[1])
                if target:
                    self._run(target, [w.strip('"') for w in words[2:]], depth + 1)
                continue
            if head.startswith("objecttemplate."):
                self._apply(head[len("objecttemplate."):], words[1:], path)

    def _apply(self, command: str, values: list[str], path: str) -> None:
        if command in ("create", "activesafe") and len(values) >= 2:
            kind, name = values[0], values[1].lower()
            template = self._get_mutable(name)
            if template is None:
                template = self.templates[name] = Template(name, kind, path)
            self._active, self._child = template, None
        elif command == "active" and values:
            self._active, self._child = self._get_mutable(values[0].lower()), None
        elif self._active is None:
            return
        elif command == "addtemplate" and values:
            self._child = [values[0].lower(), {}]
            self._active.children.append(self._child)
        elif command in ("setposition", "setrotation") and self._child is not None:
            self._child[1][command] = " ".join(values)
        else:
            self._active.props[command] = " ".join(values).strip('"')

    def walk(
        self,
        name: str,
        seen: frozenset[str] | set[str] | None = None,
        path: tuple = (),
        max_depth: int = 32,
    ):
        """Yield ``(template, ancestors)`` for ``name`` and every descendant."""
        active_path = frozenset() if seen is None else frozenset(seen)
        key = name.lower()
        template = self.get(key)
        if template is None or key in active_path or len(path) >= max_depth:
            return
        next_path = active_path | {key}
        yield template, path
        for child_name, instance in template.children:
            yield from self.walk(child_name, next_path, path + ((template, instance),), max_depth)


def _condition(words: list[str]) -> bool:
    if len(words) < 3:
        return False
    left, op, right = words[0].strip('"').lower(), words[1], words[2].strip('"').lower()
    if op == "==":
        return left == right
    if op == "!=":
        return left != right
    return False


def parse_baf(data: bytes) -> dict[int, list[tuple[float, ...]]]:
    """Decode a BF2 animation into ``{bone: [(qx, qy, qz, qw, x, y, z), ...]}``."""
    version, bone_count = struct.unpack_from("<IH", data, 0)
    if version != 4:
        raise ValueError(f"unsupported .baf version {version}")
    bones = struct.unpack_from(f"<{bone_count}H", data, 6)
    offset = 6 + 2 * bone_count
    frames, precision = struct.unpack_from("<IB", data, offset)
    offset += 5
    result = {}
    for bone in bones:
        offset += 2  # total size of this bone's channels
        channels = []
        for _ in range(7):
            words = struct.unpack_from("<H", data, offset)[0]
            offset += 2
            end = offset + 2 * words
            values: list[int] = []
            while offset < end:
                head, block_words = struct.unpack_from("<BB", data, offset)
                count = head & 0x7F
                if block_words == 0:
                    raise ValueError("corrupt .baf block")
                if head & 0x80:
                    values += [struct.unpack_from("<h", data, offset + 2)[0]] * count
                else:
                    values += struct.unpack_from(f"<{count}h", data, offset + 2)
                offset += 2 * block_words
            if len(values) != frames:
                raise ValueError("frame count mismatch in .baf")
            channels.append(values)
        result[bone] = [
            tuple(channels[i][f] / 32767.0 for i in range(4))
            + tuple(channels[i][f] / (1 << precision) for i in range(4, 7))
            for f in range(frames)
        ]
    return result
