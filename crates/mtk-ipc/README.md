# `mtk-ipc`

Cross-platform OS local IPC transport framing and non-blocking duplex channels for `libmozitoolkit`.

## Responsibilities

- **Local Socket Transport (`local.rs`)**:
  - Unix Domain Sockets on macOS / Linux and Named Pipes (with Win32 `PeekNamedPipe` non-blocking probe) on Windows via `interprocess::local_socket`.
  - Canonical `[u32 LE length][payload]` binary framing (`IpcFrameReader`, `write_ipc_frame_cancellable`, `MAX_IPC_FRAME_SIZE`).
  - `ipc://` endpoint URL formatting, resolution, and endpoint ID sanitization.
- **Non-Blocking Duplex Channel (`channel.rs`)**:
  - `LocalIpcServer` and `LocalIpcClient`: single-thread non-blocking I/O pumps over framed OS local sockets with clean peer EOF detection and automatic Unix socket file cleanup on drop.

## Consumers

- `mtk-sync`: reuses the low-level local socket framing primitives for local Minecraft ↔ Blender Live Sync (leaving its WebSocket transport and binary RFC protocol untouched).
- `mtk-gui-core` & `mtk-py`: uses `LocalIpcServer` / `LocalIpcClient` for zero-network, loopback-free bidirectional GUI control-plane IPC between Blender and the unified `mtk-gui` sidecar.
