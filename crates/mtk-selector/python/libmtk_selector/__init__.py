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
_API_VERSION = 2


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
