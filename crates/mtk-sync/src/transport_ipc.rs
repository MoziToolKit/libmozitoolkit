//! Thin `mtk-sync` adapter over shared `mtk-ipc` local socket transport primitives,
//! binding `crate::discovery::default_registry_dir()` for short `ipc://<id>` URLs.

use interprocess::local_socket::{Name, Stream};

pub(crate) use mtk_ipc::{
    bind_ipc_listener, configure_accepted_ipc_stream, format_ipc_url, sanitize_endpoint_id,
    write_ipc_frame_cancellable, IpcFrameReader, IpcReadError,
};

/// Resolves an `ipc://` URL using `mtk-sync`'s default instance registry directory.
pub(crate) fn resolve_ipc_name_from_url(url_str: &str) -> Result<Name<'static>, String> {
    let default_dir = crate::discovery::default_registry_dir();
    mtk_ipc::resolve_ipc_name_from_url(url_str, &default_dir)
}

/// Connects a local socket stream to an `ipc://` URL using `mtk-sync`'s default registry directory.
pub(crate) fn connect_ipc_stream(url_str: &str) -> Result<Stream, String> {
    let default_dir = crate::discovery::default_registry_dir();
    mtk_ipc::connect_ipc_stream(url_str, &default_dir)
}
