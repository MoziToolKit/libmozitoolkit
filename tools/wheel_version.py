#!/usr/bin/env python3
"""Manage PEP 440 wheel versions for libmtk_py, libmtk_blender_dna, and libmtk_selector.

Reads the canonical SemVer base version from Cargo.toml `[workspace.package]`
and computes/applies one of three channels:
  - release channel: `<base>` (e.g. `2.1.0`)
  - beta channel: `<base>b<n>` (PEP 440 prerelease corresponding to `<base>-beta.<n>`, e.g. `2.1.0b1`)
  - dev rolling channel: `<base>.dev<unix_ts>` (e.g. `2.1.0.dev1796630000`)
"""

from __future__ import annotations

import argparse
from pathlib import Path
import re
import sys
import time

try:
    import tomllib
except ImportError:  # pragma: no cover - CI/local use Python 3.11+
    tomllib = None  # type: ignore[assignment]


PYPROJECT_FILES = (
    Path("bindings/mtk-py/pyproject.toml"),
    Path("adapters/blender/mtk-blender-dna-py/pyproject.toml"),
    Path("crates/mtk-selector/python/pyproject.toml"),
)

VERSION_PY_FILES = (
    Path("crates/mtk-selector/python/libmtk_selector/_version.py"),
)


def repo_root_default() -> Path:
    return Path(__file__).resolve().parent.parent


def read_workspace_base_version(repo_root: Path) -> str:
    cargo_path = repo_root / "Cargo.toml"
    text = cargo_path.read_text(encoding="utf-8")
    if tomllib is not None:
        data = tomllib.loads(text)
        raw = str(data.get("workspace", {}).get("package", {}).get("version", "")).strip()
        if raw:
            return raw.split("-", 1)[0].split("+", 1)[0]
    match = re.search(
        r'^\[workspace\.package\][^\[]*?^version\s*=\s*"([^"]+)"',
        text,
        flags=re.MULTILINE | re.DOTALL,
    )
    if not match:
        raise RuntimeError(f"Could not find [workspace.package].version in {cargo_path}")
    raw = match.group(1).strip()
    return raw.split("-", 1)[0].split("+", 1)[0]


def compute_wheel_version(
    channel: str,
    *,
    timestamp: int | None = None,
    beta_number: int | None = None,
    repo_root: Path | None = None,
) -> str:
    root = repo_root or repo_root_default()
    base = read_workspace_base_version(root)
    if not re.fullmatch(r"\d+\.\d+\.\d+", base):
        raise ValueError(f"Expected X.Y.Z base version in Cargo.toml, got {base!r}")
    if channel == "release":
        return base
    if channel == "beta":
        if beta_number is None or int(beta_number) <= 0:
            raise ValueError(f"Beta prerelease number must be a positive integer, got {beta_number!r}")
        return f"{base}b{int(beta_number)}"
    if channel == "dev":
        ts = int(time.time()) if timestamp is None else int(timestamp)
        if ts <= 0:
            raise ValueError(f"Unix timestamp must be positive, got {ts}")
        return f"{base}.dev{ts}"
    raise ValueError(f"Unsupported channel: {channel!r} (expected 'dev', 'beta', or 'release')")


def _replace_project_version(pyproject_text: str, new_version: str) -> str:
    lines = pyproject_text.splitlines(keepends=True)
    in_project = False
    replaced = False
    out: list[str] = []
    for line in lines:
        stripped = line.strip()
        if stripped.startswith("["):
            in_project = stripped == "[project]"
        elif in_project and not stripped.startswith("#"):
            m = re.match(r'^(\s*version\s*=\s*)(["\'])([^"\']*)(\2)(.*)$', line, flags=re.DOTALL)
            if m and not replaced:
                line = f'{m.group(1)}"{new_version}"{m.group(5)}'
                replaced = True
        out.append(line)
    if not replaced:
        raise RuntimeError("Could not locate [project].version in pyproject.toml")
    return "".join(out)


def _replace_dunder_version(py_text: str, new_version: str) -> str:
    updated, count = re.subn(
        r'^(\s*__version__\s*=\s*)(["\'])([^"\']*)(\2)(.*)$',
        rf'\1"{new_version}"\5',
        py_text,
        count=1,
        flags=re.MULTILINE,
    )
    if count != 1:
        raise RuntimeError("Could not locate __version__ assignment in _version.py")
    return updated


def apply_wheel_version(
    version: str,
    *,
    repo_root: Path | None = None,
) -> dict[Path, str]:
    root = repo_root or repo_root_default()
    if not re.fullmatch(r"\d+\.\d+\.\d+(?:b\d+|\.dev\d+)?", version):
        raise ValueError(
            f"Wheel version must be 'X.Y.Z', 'X.Y.Zb<N>', or 'X.Y.Z.dev<unix_ts>', got {version!r}"
        )
    originals: dict[Path, str] = {}
    for rel in PYPROJECT_FILES:
        path = root / rel
        original = path.read_text(encoding="utf-8")
        originals[path] = original
        updated = _replace_project_version(original, version)
        if updated != original:
            path.write_text(updated, encoding="utf-8")
    for rel in VERSION_PY_FILES:
        path = root / rel
        original = path.read_text(encoding="utf-8")
        originals[path] = original
        updated = _replace_dunder_version(original, version)
        if updated != original:
            path.write_text(updated, encoding="utf-8")
    return originals


def restore_wheel_files(originals: dict[Path, str]) -> None:
    for path, content in originals.items():
        path.write_text(content, encoding="utf-8")


def main() -> int:
    parser = argparse.ArgumentParser(description="Resolve or apply libmozitoolkit wheel version.")
    subparsers = parser.add_subparsers(dest="cmd", required=True)

    p_resolve = subparsers.add_parser("resolve", help="Print resolved wheel version")
    p_resolve.add_argument("--channel", choices=("dev", "beta", "release"), required=True)
    p_resolve.add_argument("--timestamp", type=int, default=None)
    p_resolve.add_argument("--beta-number", type=int, default=None)

    p_apply = subparsers.add_parser("apply", help="Write resolved version into pyproject.toml files")
    p_apply.add_argument("--channel", choices=("dev", "beta", "release"), default=None)
    p_apply.add_argument("--timestamp", type=int, default=None)
    p_apply.add_argument("--beta-number", type=int, default=None)
    p_apply.add_argument("--version", default=None)

    args = parser.parse_args()
    root = repo_root_default()

    if args.cmd == "resolve":
        print(
            compute_wheel_version(
                args.channel,
                timestamp=args.timestamp,
                beta_number=args.beta_number,
                repo_root=root,
            )
        )
        return 0

    if args.cmd == "apply":
        if args.version:
            target = args.version.strip()
        elif args.channel:
            target = compute_wheel_version(
                args.channel,
                timestamp=args.timestamp,
                beta_number=args.beta_number,
                repo_root=root,
            )
        else:
            print("error: pass either --version or --channel", file=sys.stderr)
            return 2
        apply_wheel_version(target, repo_root=root)
        stamped = ", ".join(str(p) for p in (*PYPROJECT_FILES, *VERSION_PY_FILES))
        print(f"Applied wheel version {target} to {stamped}")
        return 0

    return 2


if __name__ == "__main__":
    sys.exit(main())
