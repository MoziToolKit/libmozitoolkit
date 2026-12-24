# SPDX-License-Identifier: AGPL-3.0-or-later
# Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
# Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

from .libmtk_py import *
from . import libmtk_py

__doc__ = getattr(libmtk_py, "__doc__", "")
if hasattr(libmtk_py, "__all__"):
    __all__ = libmtk_py.__all__
