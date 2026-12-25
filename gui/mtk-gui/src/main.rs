// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

//! `mtk-gui` unified native GUI sidecar executable for MoziToolKit.

use clap::{Parser, Subcommand};

#[derive(Parser, Debug)]
#[command(name = "mtk-gui", about = "MoziToolKit unified native GUI suite")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Launch the native 3D Minecraft save region selector.
    Selector(mtk_gui_selector::SelectorCliArgs),
}

fn main() {
    let cli = Cli::parse();
    let result = match cli.command {
        Commands::Selector(args) => mtk_gui_selector::run_selector(args),
    };
    if let Err(err) = result {
        eprintln!("[mtk-gui] {err}");
        std::process::exit(1);
    }
}
