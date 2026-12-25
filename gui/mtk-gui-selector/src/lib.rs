// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

//! Native 3D Minecraft save region selector module for `mtk-gui`.

mod app;
mod camera;
mod chunk_stream;
mod lod_mesher;
mod protocol;
mod render;
mod state;
mod ui;

pub use app::{create_selector_window, load_selector_cli_config, SelectorCliArgs};
