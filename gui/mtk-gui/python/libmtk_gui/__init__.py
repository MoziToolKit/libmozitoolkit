# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
# Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

"""Host-agnostic Python launcher and zero-network local IPC client for `mtk-gui`."""

from ._host import binary_path, close_all_sessions, is_available
from ._selector import SelectorSession, open_selector_session
from ._version import __version__

# v2: single-process multi-window `mtk-gui host` daemon with deduplicated foreground raise,
#     shared CPU/GPU assets, in-place hot reload, per-window fault isolation, and crash recovery.
_API_VERSION = 2


def api_version() -> int:
    """Returns the integer Python API contract version for `libmtk_gui`."""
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
    "open_selector_session",
    "version",
]
