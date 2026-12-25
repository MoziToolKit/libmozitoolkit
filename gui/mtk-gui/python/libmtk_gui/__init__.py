# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
# Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

"""Host-agnostic Python launcher and zero-network local IPC client for `mtk-gui`."""

from ._process import binary_path, close_all_sessions, is_available
from ._selector import SelectorSession, open_selector_session
from ._version import __version__

# v1: initial unified `libmtk_gui` wheel bundling the `mtk-gui` multicall binary
#     (`selector` subcommand + `open_selector_session` / `SelectorSession`).
_API_VERSION = 1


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
