#!/usr/bin/env python3
"""
Wheel build script for libmozitoolkit (libmtk_py + libmtk_blender_dna + libmtk_selector).

Builds:
  - `libmtk_py` & `libmtk_blender_dna`: abi3-compatible PyO3 wheels via maturin.
  - `libmtk_selector`: `py3-none-<platform>` wheel bundling the standalone `mtk-selector` binary
    inside `libmtk_selector/_bin/` plus its host-agnostic Python IPC wrapper.
Compatible with Python 3.10+, Blender 4.2+ (Python 3.11), and Blender 5.x (Python 3.13).
"""

import argparse
import base64
import hashlib
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import zipfile

try:
    import tomllib
except ImportError:
    tomllib = None

from wheel_version import apply_wheel_version, compute_wheel_version, restore_wheel_files

# Windows consoles/pipes default to the legacy ANSI code page, which cannot
# encode the emoji progress output. Force UTF-8 so build logs never crash.
for _stream in (sys.stdout, sys.stderr):
    if hasattr(_stream, "reconfigure"):
        _stream.reconfigure(encoding="utf-8", errors="replace")


def find_maturin_executable() -> list[str]:
    """Finds a working maturin executable or python -m maturin invocation."""
    repo_root = Path(__file__).resolve().parent.parent
    for venv_dir in [repo_root / ".venv", repo_root / "venv"]:
        candidate = venv_dir / "bin" / "maturin"
        if candidate.exists() and os.access(candidate, os.X_OK):
            return [str(candidate)]
        candidate_win = venv_dir / "Scripts" / "maturin.exe"
        if candidate_win.exists() and os.access(candidate_win, os.X_OK):
            return [str(candidate_win)]

    which_maturin = shutil.which("maturin")
    if which_maturin:
        return [which_maturin]

    cargo_maturin = Path.home() / ".cargo" / "bin" / "maturin"
    if cargo_maturin.exists() and os.access(cargo_maturin, os.X_OK):
        return [str(cargo_maturin)]

    python_candidates = [
        sys.executable,
        "/Applications/Blender.app/Contents/Resources/5.2/python/bin/python3.13",
        "/Applications/Blender.app/Contents/Resources/4.2/python/bin/python3.11",
        "/opt/blender-5.2.0-linux-x64/5.2/python/bin/python3.13",
        "/opt/homebrew/bin/python3",
        shutil.which("python3"),
    ]
    for py in python_candidates:
        if py and Path(py).exists():
            try:
                res = subprocess.run(
                    [py, "-m", "maturin", "--version"],
                    stdout=subprocess.PIPE,
                    stderr=subprocess.PIPE,
                    text=True,
                    check=False,
                )
                if res.returncode == 0:
                    return [py, "-m", "maturin"]
            except Exception:
                pass

    raise RuntimeError(
        "Could not find 'maturin'. Please install it via 'brew install maturin', 'pip install maturin', or 'cargo install maturin'."
    )


def build_wheel_for_manifest(
    manifest: Path,
    *,
    out_dir: Path,
    release: bool = True,
    target: str | None = None,
    sdist: bool = False,
) -> list[Path]:
    """Builds one maturin wheel from a manifest."""
    if not manifest.exists():
        raise FileNotFoundError(f"Missing Cargo.toml at {manifest}")

    out_dir = Path(out_dir).resolve()
    out_dir.mkdir(parents=True, exist_ok=True)

    maturin_cmd = find_maturin_executable()
    print(f"📦 Using maturin: {' '.join(maturin_cmd)}")
    print(f"📁 Manifest path: {manifest}")
    print(f"🎯 Output directory: {out_dir}")

    cmd = list(maturin_cmd) + [
        "build",
        "-m",
        str(manifest),
        "--out",
        str(out_dir),
    ]
    if release:
        cmd.append("--release")
    if target:
        cmd.extend(["--target", target])
    if sdist:
        cmd.append("--sdist")

    print(f"🚀 Running: {' '.join(cmd)}")
    result = subprocess.run(cmd, cwd=str(manifest.parent.parent.parent), check=False)
    if result.returncode != 0:
        raise RuntimeError(f"maturin build failed with exit code {result.returncode}")
    return list(out_dir.glob("*.whl"))


SELECTOR_PLATFORM_TAGS = {
    "x86_64-unknown-linux-gnu": "manylinux_2_28_x86_64",
    "aarch64-unknown-linux-gnu": "manylinux_2_28_aarch64",
    "x86_64-pc-windows-msvc": "win_amd64",
    "aarch64-pc-windows-msvc": "win_arm64",
    "x86_64-apple-darwin": "macosx_11_0_x86_64",
    "aarch64-apple-darwin": "macosx_11_0_arm64",
}

_ZIP_FIXED_TIME = (2026, 1, 1, 0, 0, 0)


def _detect_host_triple() -> str:
    system = platform.system().lower()
    machine = platform.machine().lower()
    if system == "darwin":
        return "aarch64-apple-darwin" if machine in ("arm64", "aarch64") else "x86_64-apple-darwin"
    if system == "linux":
        return (
            "aarch64-unknown-linux-gnu"
            if machine in ("arm64", "aarch64")
            else "x86_64-unknown-linux-gnu"
        )
    if system in ("windows", "win32"):
        return (
            "aarch64-pc-windows-msvc"
            if machine in ("arm64", "aarch64")
            else "x86_64-pc-windows-msvc"
        )
    raise RuntimeError(f"Unsupported host platform for selector wheel: {system} ({machine})")


def _read_selector_wheel_version(repo_root: Path) -> str:
    pyproject = repo_root / "crates" / "mtk-selector" / "python" / "pyproject.toml"
    text = pyproject.read_text(encoding="utf-8")
    if tomllib is not None:
        ver = str(tomllib.loads(text).get("project", {}).get("version", "")).strip()
        if ver:
            return ver
    m = re.search(r'^version\s*=\s*"([^"]+)"', text, flags=re.MULTILINE)
    if not m:
        raise RuntimeError(f"Could not read [project].version from {pyproject}")
    return m.group(1).strip()


def _write_zip_entry(
    zf: zipfile.ZipFile,
    arcname: str,
    data: bytes,
    *,
    mode: int,
    records: list[tuple[str, str, int]],
) -> None:
    info = zipfile.ZipInfo(arcname, date_time=_ZIP_FIXED_TIME)
    info.compress_type = zipfile.ZIP_DEFLATED
    info.create_system = 3  # Unix permissions preserved in external_attr
    info.external_attr = ((0o100000 | mode) & 0xFFFF) << 16
    zf.writestr(info, data)
    digest = base64.urlsafe_b64encode(hashlib.sha256(data).digest()).rstrip(b"=").decode("ascii")
    records.append((arcname, f"sha256={digest}", len(data)))


def build_selector_wheel(
    out_dir: Path,
    *,
    release: bool = True,
    target: str | None = None,
    platform_tag: str | None = None,
    binary_path: Path | None = None,
    repo_root: Path | None = None,
) -> Path:
    """Builds the `libmtk_selector` (`py3-none-<platform>`) wheel bundling `mtk-selector`."""
    root = (repo_root or Path(__file__).resolve().parent.parent).resolve()
    out_dir = Path(out_dir).resolve()
    out_dir.mkdir(parents=True, exist_ok=True)

    triple = target or _detect_host_triple()
    plat_tag = platform_tag or SELECTOR_PLATFORM_TAGS.get(triple)
    if not plat_tag:
        raise RuntimeError(
            f"Unsupported target triple {triple!r} for selector wheel. "
            "Pass --selector-platform-tag explicitly."
        )

    is_windows_target = "windows" in triple or plat_tag.startswith("win")
    exe_name = "mtk-selector.exe" if is_windows_target else "mtk-selector"

    if binary_path is not None:
        bin_file = Path(binary_path).resolve()
        if not bin_file.is_file():
            raise FileNotFoundError(f"Provided --selector-binary does not exist: {bin_file}")
    else:
        cmd = ["cargo", "build", "-p", "mtk-selector"]
        if release:
            cmd.append("--release")
        if target:
            cmd.extend(["--target", target])
        env = os.environ.copy()
        if "apple-darwin" in triple:
            env.setdefault("MACOSX_DEPLOYMENT_TARGET", "11.0")
        print(f"🚀 Running: {' '.join(cmd)}")
        res = subprocess.run(cmd, cwd=str(root), env=env, check=False)
        if res.returncode != 0:
            raise RuntimeError(f"cargo build -p mtk-selector failed with exit code {res.returncode}")
        profile = "release" if release else "debug"
        bin_file = (
            root / "target" / target / profile / exe_name
            if target
            else root / "target" / profile / exe_name
        )
        if not bin_file.is_file():
            raise FileNotFoundError(f"Expected compiled selector binary at {bin_file}")

    version = _read_selector_wheel_version(root)
    dist_name = "libmtk_selector"
    wheel_name = f"{dist_name}-{version}-py3-none-{plat_tag}.whl"
    wheel_path = out_dir / wheel_name
    dist_info = f"{dist_name}-{version}.dist-info"
    pkg_src = root / "crates" / "mtk-selector" / "python" / "libmtk_selector"

    if not pkg_src.is_dir():
        raise FileNotFoundError(f"Missing selector Python package directory at {pkg_src}")

    records: list[tuple[str, str, int]] = []
    with zipfile.ZipFile(wheel_path, "w", compression=zipfile.ZIP_DEFLATED) as zf:
        for py_file in sorted(pkg_src.rglob("*.py")):
            if "__pycache__" in py_file.parts:
                continue
            rel = py_file.relative_to(pkg_src).as_posix()
            _write_zip_entry(
                zf,
                f"libmtk_selector/{rel}",
                py_file.read_bytes(),
                mode=0o644,
                records=records,
            )

        _write_zip_entry(
            zf,
            f"libmtk_selector/_bin/{exe_name}",
            bin_file.read_bytes(),
            mode=0o755,
            records=records,
        )

        metadata = (
            "Metadata-Version: 2.1\n"
            "Name: libmtk-selector\n"
            f"Version: {version}\n"
            "Summary: Host-agnostic Python launcher and IPC client for the mtk-selector 3D Minecraft save selector\n"
            "License: AGPL-3.0-or-later\n"
            "Requires-Python: >=3.10\n"
        ).encode("utf-8")
        _write_zip_entry(zf, f"{dist_info}/METADATA", metadata, mode=0o644, records=records)

        for doc_name in ("LICENSE", "ADDITIONAL_TERMS.md", "NOTICE"):
            doc_path = LIB_ROOT / doc_name
            if doc_path.is_file():
                _write_zip_entry(
                    zf,
                    f"{dist_info}/licenses/{doc_name}",
                    doc_path.read_bytes(),
                    mode=0o644,
                    records=records,
                )

        wheel_meta = (
            "Wheel-Version: 1.0\n"
            "Generator: libmozitoolkit-build-wheels\n"
            "Root-Is-Purelib: false\n"
            f"Tag: py3-none-{plat_tag}\n"
        ).encode("utf-8")
        _write_zip_entry(zf, f"{dist_info}/WHEEL", wheel_meta, mode=0o644, records=records)

        record_arcname = f"{dist_info}/RECORD"
        record_lines = [f"{name},{digest},{size}" for name, digest, size in records]
        record_lines.append(f"{record_arcname},,")
        record_info = zipfile.ZipInfo(record_arcname, date_time=_ZIP_FIXED_TIME)
        record_info.compress_type = zipfile.ZIP_DEFLATED
        record_info.create_system = 3
        record_info.external_attr = (0o100644) << 16
        zf.writestr(record_info, ("\n".join(record_lines) + "\n").encode("utf-8"))

    print(
        f"📦 Built selector wheel: {wheel_path.name} "
        f"({wheel_path.stat().st_size / 1024 / 1024:.2f} MB)"
    )
    return wheel_path


def build_wheels(
    out_dir: Path | None = None,
    release: bool = True,
    target: str | None = None,
    sdist: bool = False,
    *,
    selector_only: bool = False,
    selector_platform_tag: str | None = None,
    selector_binary: Path | None = None,
) -> list[Path]:
    """Builds the core, standalone host-adapter, and 3D selector wheels."""
    repo_root = Path(__file__).resolve().parent.parent
    if out_dir is None:
        out_dir = repo_root / "target" / "wheels"
    out_dir = Path(out_dir).resolve()
    out_dir.mkdir(parents=True, exist_ok=True)

    before = set(out_dir.glob("*.whl")) if out_dir.exists() else set()
    if not selector_only:
        manifests = [
            repo_root / "bindings" / "mtk-py" / "Cargo.toml",
            repo_root / "adapters" / "blender" / "mtk-blender-dna-py" / "Cargo.toml",
        ]
        for manifest in manifests:
            build_wheel_for_manifest(
                manifest,
                out_dir=out_dir,
                release=release,
                target=target,
                sdist=sdist,
            )

    build_selector_wheel(
        out_dir,
        release=release,
        target=target,
        platform_tag=selector_platform_tag,
        binary_path=selector_binary,
        repo_root=repo_root,
    )

    built_wheels = sorted(set(out_dir.glob("*.whl")) - before)
    if not built_wheels:
        built_wheels = sorted(out_dir.glob("*.whl"))
    print(f"\n✅ Build successful! Produced {len(built_wheels)} wheel(s):")
    for whl in built_wheels:
        print(f"  • {whl.name} ({whl.stat().st_size / 1024 / 1024:.2f} MB)")
    return built_wheels


TARGET_ALIASES = {
    "linux-x64": "x86_64-unknown-linux-gnu",
    "linux-arm64": "aarch64-unknown-linux-gnu",
    "windows-x64": "x86_64-pc-windows-msvc",
    "windows-arm64": "aarch64-pc-windows-msvc",
    "macos-x64": "x86_64-apple-darwin",
    "macos-arm64": "aarch64-apple-darwin",
}


def main():
    parser = argparse.ArgumentParser(description="Build libmtk_py Python wheels")
    parser.add_argument(
        "--out-dir",
        "-o",
        type=str,
        default=None,
        help="Destination directory for built wheels",
    )
    parser.add_argument(
        "--target",
        type=str,
        default=None,
        help="Target platform triple (or alias: linux-x64, linux-arm64, windows-x64, windows-arm64, macos-x64, macos-arm64)",
    )
    parser.add_argument(
        "--debug",
        action="store_true",
        help="Build in debug mode instead of release mode",
    )
    parser.add_argument(
        "--copy-to-mozitoolkit",
        action="store_true",
        help="Automatically copy built wheels to MoziToolKit/wheels/",
    )
    parser.add_argument(
        "--channel",
        choices=("dev", "beta", "release"),
        default=None,
        help="Optional wheel version channel ('dev' stamps <base>.dev<unix_ts>, 'beta' stamps <base>b<n>, 'release' enforces <base>)",
    )
    parser.add_argument(
        "--timestamp",
        type=int,
        default=None,
        help="Override unix timestamp when --channel dev is used",
    )
    parser.add_argument(
        "--beta-number",
        type=int,
        default=None,
        help="Positive prerelease number when --channel beta is used (e.g. 1 -> <base>b1)",
    )
    parser.add_argument(
        "--selector-only",
        action="store_true",
        help="Build only the libmtk_selector wheel",
    )
    parser.add_argument(
        "--selector-binary",
        type=str,
        default=None,
        help="Use a pre-compiled mtk-selector binary instead of invoking cargo build",
    )
    parser.add_argument(
        "--selector-platform-tag",
        type=str,
        default=None,
        help="Override PEP 425 platform tag for the libmtk_selector wheel (e.g. manylinux_2_28_x86_64)",
    )

    args = parser.parse_args()

    target_triple = TARGET_ALIASES.get(args.target, args.target) if args.target else None

    repo_root = Path(__file__).resolve().parent.parent
    mozi_wheels_dir = repo_root.parent / "MoziToolKit" / "wheels"

    out_path = Path(args.out_dir) if args.out_dir else None
    if args.copy_to_mozitoolkit and out_path is None:
        out_path = mozi_wheels_dir

    originals = None
    if args.channel:
        wheel_ver = compute_wheel_version(
            args.channel,
            timestamp=args.timestamp,
            beta_number=args.beta_number,
            repo_root=repo_root,
        )
        print(f"🏷️  Using {args.channel} wheel version: {wheel_ver}")
        originals = apply_wheel_version(wheel_ver, repo_root=repo_root)

    try:
        built = build_wheels(
            out_dir=out_path,
            release=not args.debug,
            target=target_triple,
            selector_only=args.selector_only,
            selector_platform_tag=args.selector_platform_tag,
            selector_binary=Path(args.selector_binary) if args.selector_binary else None,
        )
    finally:
        if originals is not None:
            restore_wheel_files(originals)

    if args.copy_to_mozitoolkit and out_path != mozi_wheels_dir:
        mozi_wheels_dir.mkdir(parents=True, exist_ok=True)
        for whl in built:
            dest = mozi_wheels_dir / whl.name
            shutil.copy2(whl, dest)
            print(f"📋 Copied to MoziToolKit wheels: {dest.name}")


if __name__ == "__main__":
    main()
