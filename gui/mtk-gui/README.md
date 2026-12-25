# mtk-gui

Unified single-process multi-window native GUI sidecar binary and `libmtk_gui` Python wheel for MoziToolKit.

## Subcommands

- `mtk-gui host --control-ipc <ipc://...>` — Persistent per-host daemon multiplexing multiple native windows (`selector` and future editors) over one OS local IPC channel, with deduplicated foreground raise, zero-copy CPU/GPU asset sharing, per-window `catch_unwind` fault isolation, and hard-crash recovery snapshot replay. Exits immediately when the last window closes or the host IPC disconnects.
- `mtk-gui selector ...` — Standalone native 3D Minecraft save region selector window (`mtk-gui-selector`).

## Python API (`libmtk_gui`)

- `binary_path(override=None)` / `is_available(override=None)`
- `open_selector_session(...) -> SelectorSession` (reuses, focuses, and hot-updates existing windows for the same `world_dir`)
- `SelectorSession` (`was_reused`, `window_id`, `focus`, `update_session`, `poll_events`, `send_status`, `send_state_sync`, `send_close`, `is_running`, `exit_code`, `recent_stderr`, `close`)
- `close_all_sessions()`
- `api_version()` / `version()`
