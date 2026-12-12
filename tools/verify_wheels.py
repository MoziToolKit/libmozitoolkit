#!/usr/bin/env python3
"""
Verify that a directory contains one abi3 wheel per supported platform.

Used by the wheel release workflow as a release gate, and useful locally:

    python tools/verify_wheels.py dist
    python tools/verify_wheels.py target/wheels --platforms linux-x64
    python tools/verify_wheels.py dist --prefix libmtk_selector --expected-abi none --require-member libmtk_selector/_bin/mtk-selector
    python tools/verify_wheels.py dist --prefix libmtk_blender_dna --max-size-bytes 1500000

Exit codes:
    0  every requested platform has exactly one wheel
    1  a platform is missing, duplicated, or has an unexpected wheel
    2  invalid command-line usage
"""

from __future__ import annotations

import argparse
from pathlib import Path
import sys
import zipfile

# Windows pipes default to the legacy ANSI code page, which cannot encode the
# checkmark in the summary line.
for _stream in (sys.stdout, sys.stderr):
    if hasattr(_stream, "reconfigure"):
        _stream.reconfigure(encoding="utf-8", errors="replace")

DEFAULT_PLATFORMS = (
    "linux-x64",
    "linux-arm64",
    "windows-x64",
    "windows-arm64",
    "macos-x64",
    "macos-arm64",
)


def wheel_version(filename: str) -> str:
    """Return the version component parsed from a wheel filename."""
    if not filename.endswith(".whl"):
        raise ValueError(f"not a wheel: {filename}")
    parts = filename[: -len(".whl")].split("-")
    if len(parts) < 5:
        raise ValueError(f"malformed wheel filename: {filename}")
    return parts[1]


def wheel_metadata_version(wheel_path: Path) -> str | None:
    """Read the `Version:` field from `*.dist-info/METADATA` inside a wheel."""
    with zipfile.ZipFile(wheel_path, "r") as zf:
        for name in zf.namelist():
            if name.endswith(".dist-info/METADATA") and name.count("/") == 1:
                text = zf.read(name).decode("utf-8", errors="replace")
                for line in text.splitlines():
                    if line.startswith("Version:"):
                        return line.split(":", 1)[1].strip()
    return None


def wheel_tags(filename: str) -> tuple[str, str, list[str]]:
    """Return (python_tag, abi_tag, platform_tags) parsed from a wheel filename.

    Wheel filename layout::

        {distribution}-{version}(-{build})?-{python}-{abi}-{platform}.whl

    The platform component may itself be a dot-separated list of compatible
    tags, e.g. ``manylinux_2_17_x86_64.manylinux2014_x86_64``.
    """
    if not filename.endswith(".whl"):
        raise ValueError(f"not a wheel: {filename}")
    parts = filename[: -len(".whl")].split("-")
    if len(parts) < 5:
        raise ValueError(f"malformed wheel filename: {filename}")
    return parts[-3], parts[-2], parts[-1].split(".")


def platforms_from_tags(tags: list[str]) -> set[str]:
    """Map a wheel's platform tags to Blender-style platform identifiers."""
    found: set[str] = set()
    for tag in tags:
        tag = tag.lower()
        if tag.startswith(("manylinux", "linux")):
            if tag.endswith("x86_64"):
                found.add("linux-x64")
            elif tag.endswith(("aarch64", "arm64")):
                found.add("linux-arm64")
        elif tag == "win_amd64":
            found.add("windows-x64")
        elif tag == "win_arm64":
            found.add("windows-arm64")
        elif tag.startswith("macosx"):
            if tag.endswith("universal2"):
                found.update(("macos-x64", "macos-arm64"))
            elif tag.endswith("arm64"):
                found.add("macos-arm64")
            elif tag.endswith("x86_64"):
                found.add("macos-x64")
    return found


def main() -> int:
    parser = argparse.ArgumentParser(
        description="Verify a wheel directory covers every supported platform exactly once.",
    )
    parser.add_argument(
        "directory",
        nargs="?",
        default="dist",
        help="Directory containing the downloaded .whl files (default: dist)",
    )
    parser.add_argument(
        "--platforms",
        default=",".join(DEFAULT_PLATFORMS),
        help="Comma-separated platform ids to require (default: all six)",
    )
    parser.add_argument(
        "--prefix",
        default="libmtk_py",
        help="Only consider wheels whose filename starts with this prefix (default: libmtk_py)",
    )
    parser.add_argument(
        "--expected-abi",
        choices=("abi3", "none", "any"),
        default="abi3",
        help="Required wheel ABI tag (default: abi3; use 'none' for py3-none-<platform> wheels)",
    )
    parser.add_argument(
        "--require-member",
        default="",
        help="Fail if no archive member inside a matched wheel contains this substring",
    )
    parser.add_argument(
        "--max-size-bytes",
        type=int,
        default=0,
        help="Fail if any matching wheel exceeds this size (0 = unlimited)",
    )
    parser.add_argument(
        "--expected-version",
        default="",
        help="Fail if any matching wheel does not match this PEP 440 version",
    )
    args = parser.parse_args()

    platforms = [item.strip() for item in args.platforms.split(",") if item.strip()]
    unknown = sorted(set(platforms) - set(DEFAULT_PLATFORMS))
    if unknown:
        print(f"error: unknown platform id(s): {', '.join(unknown)}", file=sys.stderr)
        print(f"       supported: {', '.join(DEFAULT_PLATFORMS)}", file=sys.stderr)
        return 2

    wheel_dir = Path(args.directory)
    if not wheel_dir.is_dir():
        print(f"error: not a directory: {wheel_dir}", file=sys.stderr)
        return 1

    wheels = sorted(wheel_dir.glob("*.whl"))
    if not wheels:
        print(f"error: no .whl files found in {wheel_dir}", file=sys.stderr)
        return 1

    by_platform: dict[str, list[Path]] = {platform: [] for platform in platforms}
    ignored: list[Path] = []
    errors: list[str] = []

    for wheel in wheels:
        if args.prefix and not wheel.name.lower().startswith(args.prefix.lower()):
            ignored.append(wheel)
            continue

        if args.max_size_bytes and wheel.stat().st_size > args.max_size_bytes:
            errors.append(
                f"{wheel.name}: {wheel.stat().st_size} bytes exceeds "
                f"the {args.max_size_bytes}-byte budget"
            )

        try:
            python_tag, abi_tag, tags = wheel_tags(wheel.name)
            file_ver = wheel_version(wheel.name)
        except ValueError as exc:
            errors.append(str(exc))
            continue

        if args.expected_version:
            if file_ver != args.expected_version:
                errors.append(
                    f"{wheel.name}: filename version {file_ver!r} != expected {args.expected_version!r}"
                )
            meta_ver = wheel_metadata_version(wheel)
            if meta_ver != args.expected_version:
                errors.append(
                    f"{wheel.name}: METADATA version {meta_ver!r} != expected {args.expected_version!r}"
                )

        if args.expected_abi != "any" and abi_tag != args.expected_abi:
            errors.append(
                f"{wheel.name}: expected a {args.expected_abi} wheel "
                f"(python={python_tag}, abi={abi_tag})"
            )

        if args.require_member:
            with zipfile.ZipFile(wheel, "r") as zf:
                if not any(args.require_member in member for member in zf.namelist()):
                    errors.append(
                        f"{wheel.name}: missing required archive member matching {args.require_member!r}"
                    )

        matched = platforms_from_tags(tags) & set(platforms)
        if not matched:
            errors.append(f"{wheel.name}: no supported platform tag in {tags}")
            continue

        for platform in matched:
            by_platform[platform].append(wheel)

    print(f"Checked {len(wheels)} wheel(s) in {wheel_dir}:")
    for platform in platforms:
        matches = by_platform[platform]
        if not matches:
            print(f"  MISSING   {platform}")
            errors.append(f"{platform}: no wheel")
        elif len(matches) > 1:
            names = ", ".join(wheel.name for wheel in matches)
            print(f"  DUPLICATE {platform}: {names}")
            errors.append(f"{platform}: {len(matches)} wheels")
        else:
            print(f"  OK        {platform:<13} {matches[0].name}")

    for wheel in ignored:
        print(f"  ignored   (unrelated wheel) {wheel.name}")

    if errors:
        print("\nWheel matrix is invalid:", file=sys.stderr)
        for error in errors:
            print(f"  - {error}", file=sys.stderr)
        return 1

    print(f"\n✅ Wheel matrix covers all {len(platforms)} platform(s).")
    return 0


if __name__ == "__main__":
    sys.exit(main())
