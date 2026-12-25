// SPDX-License-Identifier: AGPL-3.0-or-later
// Copyright (C) 2024-2026 Mozi Arasaka (mozi1924)
// Additional terms under GNU AGPLv3 Section 7 apply; see ADDITIONAL_TERMS.md.

//! `mtk-gui` unified native GUI sidecar executable for MoziToolKit.

use clap::{Parser, Subcommand};
use mtk_gui_core::{run_host_daemon, run_standalone_window, ToolFactory};

#[derive(Parser, Debug)]
#[command(name = "mtk-gui", about = "MoziToolKit unified native GUI suite")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Run the single-process multi-window GUI host daemon attached to a local IPC control endpoint.
    Host {
        /// Local OS IPC endpoint URL (`ipc://...`) served by the host (e.g. Blender / libmtk_gui).
        #[arg(long)]
        control_ipc: String,
    },
    /// Launch a standalone native 3D Minecraft save region selector window.
    Selector(mtk_gui_selector::SelectorCliArgs),
}

fn make_tool_factory() -> ToolFactory {
    Box::new(|tool, config, asset_hub| match tool {
        "selector" => mtk_gui_selector::create_selector_window(config, asset_hub),
        other => Err(format!("Unknown mtk-gui tool '{other}'")),
    })
}

fn main() {
    let cli = Cli::parse();
    let result = match cli.command {
        Commands::Host { control_ipc } => run_host_daemon(&control_ipc, make_tool_factory()),
        Commands::Selector(args) => mtk_gui_selector::load_selector_cli_config(args)
            .and_then(|cfg| run_standalone_window("selector", cfg, make_tool_factory())),
    };
    if let Err(err) = result {
        eprintln!("[mtk-gui] {err}");
        std::process::exit(1);
    }
}
