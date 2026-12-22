#![deny(unsafe_code)]
//! # mtk-ipc
//!
//! Cross-platform OS local IPC transport framing (Unix Domain Sockets on macOS/Linux,
//! Named Pipes on Windows) and non-blocking duplex byte-frame channels for `libmozitoolkit`.
//!
//! Shared by:
//! - `mtk-sync` (low-level framed local socket transport alongside WebSocket),
//! - `mtk-selector` and `mtk-py` (zero-network local control-plane IPC channels).

mod channel;
mod local;

pub use channel::{LocalIpcClient, LocalIpcServer};
pub use local::{
    bind_ipc_listener, configure_accepted_ipc_stream, connect_ipc_stream, format_ipc_url,
    resolve_ipc_name_from_url, sanitize_endpoint_id, write_ipc_frame_cancellable, IpcFrameReader,
    IpcReadError,
};
