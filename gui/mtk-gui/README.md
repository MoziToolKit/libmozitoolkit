# mtk-gui

Unified native GUI sidecar binary and `libmtk_gui` Python wheel for MoziToolKit.

## Subcommands

- `mtk-gui selector ...` — Native 3D Minecraft save region selector (`mtk-gui-selector`).

## Python API (`libmtk_gui`)

- `binary_path(override=None)` / `is_available(override=None)`
- `open_selector_session(...) -> SelectorSession`
- `SelectorSession` (`poll_events`, `send_status`, `send_state_sync`, `send_close`, `is_running`, `exit_code`, `recent_stderr`, `close`)
- `close_all_sessions()`
- `api_version()` / `version()`
