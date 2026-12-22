"""Host-agnostic Python launcher and IPC client for the `mtk-selector` 3D save selector."""

from ._session import (
    SelectorSession,
    binary_path,
    close_all_sessions,
    is_available,
    open_session,
)
from ._version import __version__

# v2: added `skin_cache_dir` (local-only disk hit, zero network) and optional
#     `enable_animated_textures` (default False) to `SelectorSession` / `open_session`.
# v3: replaced hardcoded `language` with host-supplied external JSON `translation_file`.
# v4: added bidirectional Blender target-container binding (`targets`, `active_target_id`,
#     `send_targets`, and `target_id` on `apply` / `apply_and_close` events).
# v5: replaced `enable_animated_textures` with full per-container `meshing_options` across
#     `open_session`, `targets`, and `apply` / `apply_and_close` events.
# v6: replaced `origin_centered` in `meshing_options` with explicit `origin_mode`
#     ("bottom_center" | "manual" | "world_origin") and `origin_anchor` ([x, y, z]).
_API_VERSION = 6


def api_version() -> int:
    """Returns the integer Python API contract version for `libmtk_selector`."""
    return _API_VERSION


def version() -> str:
    """Returns the package version string (PEP 440)."""
    return __version__


__all__ = [
    "SelectorSession",
    "__version__",
    "api_version",
    "binary_path",
    "close_all_sessions",
    "is_available",
    "open_session",
    "version",
]
