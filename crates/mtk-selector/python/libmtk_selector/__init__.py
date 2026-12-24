# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
# Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

"""Host-agnostic Python launcher and zero-network local IPC client for `mtk-selector`."""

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
# v7: migrated transport from loopback TCP JSONL to zero-network OS local IPC (`mtk-ipc` via
#     `libmtk_py.LocalIpcServer`, `ipc_url`), replaced `send_targets` with revisioned
#     `send_state_sync`, and added bidirectional real-time `draft_updated`, `target_selected`,
#     and per-container `anchor` sync events.
# v8: added `commit_anchor` event (`SelectorMessage::CommitAnchor`) for lightweight in-place
#     world-anchor recentering directly from 3D Selector.
_API_VERSION = 8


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
