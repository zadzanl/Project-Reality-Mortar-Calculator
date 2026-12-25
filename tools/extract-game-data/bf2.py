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


class VirtualFs:
    """Case-insensitive view of the object archives, rooted at ``objects/``."""

    def __init__(self, content_dir: Path):
        self.files: dict[str, tuple[zipfile.ZipFile, str]] = {}
        for name in OBJECT_ARCHIVES:
            archive = zipfile.ZipFile(content_dir / name)
            for entry in archive.namelist():
                self.files["objects/" + entry.lower().replace("\\", "/")] = (archive, entry)

    def read(self, path: str) -> bytes:
        archive, entry = self.files[path]
        return archive.read(entry)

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
    def __init__(self, fs: VirtualFs):
        self.fs = fs
        self.templates: dict[str, Template] = {}
        self._active: Template | None = None
        self._child: list | None = None
        self._loaded_paths: set[str] = set()

    def load_all(self) -> None:
        for suffix in (".con", ".tweak"):
            for path in sorted(self.fs.files):
                if path.endswith(suffix) and path not in self._loaded_paths:
                    self._active = None
                    self._child = None
                    self._run(path, [], 0)

    def get(self, name: str) -> Template | None:
        return self.templates.get(name.lower())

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
            template = self.templates.get(name)
            if template is None:
                template = self.templates[name] = Template(name, kind, path)
            self._active, self._child = template, None
        elif command == "active" and values:
            self._active, self._child = self.templates.get(values[0].lower()), None
        elif self._active is None:
            return
        elif command == "addtemplate" and values:
            self._child = [values[0].lower(), {}]
            self._active.children.append(self._child)
        elif command in ("setposition", "setrotation") and self._child is not None:
            self._child[1][command] = " ".join(values)
        else:
            self._active.props[command] = " ".join(values).strip('"')

    def walk(self, name: str, seen: set | None = None, path: tuple = ()):
        """Yield ``(template, ancestors)`` for ``name`` and every descendant."""
        seen = set() if seen is None else seen
        template = self.get(name)
        if template is None or name.lower() in seen:
            return
        seen.add(name.lower())
        yield template, path
        for child_name, instance in template.children:
            yield from self.walk(child_name, seen, path + ((template, instance),))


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
