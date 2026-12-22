//! Non-blocking duplex byte-frame local IPC server and client channels.
//!
//! Uses a single dedicated background I/O thread per endpoint (no stream cloning required,
//! guaranteeing identical non-blocking behavior on macOS/Linux UDS and Windows Named Pipes).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossbeam_channel::{unbounded, Receiver, Sender};
use interprocess::local_socket::prelude::*;
use interprocess::local_socket::Stream;

use crate::local::{
    bind_ipc_listener, configure_accepted_ipc_stream, connect_ipc_stream, format_ipc_url,
    sanitize_endpoint_id, socket_file_path_for_endpoint, write_ipc_frame_cancellable,
    IpcFrameReader, IpcReadError, MAX_IPC_FRAME_SIZE,
};

static CHANNEL_SEQ: AtomicU64 = AtomicU64::new(1);

fn default_channel_dir() -> PathBuf {
    // Prefer `/tmp/mtk-ipc` on Unix so full socket paths stay well below macOS's 104-byte
    // `sockaddr_un.sun_path` limit (macOS `$TMPDIR` under `/var/folders/...` consumes ~50+ bytes).
    #[cfg(not(windows))]
    {
        let tmp = Path::new("/tmp");
        if tmp.is_dir() {
            return tmp.join("mtk-ipc");
        }
    }
    std::env::temp_dir().join("mtk-ipc")
}

/// Runs a single-thread non-blocking duplex pump on an already-connected local IPC `stream`.
fn pump_duplex_stream(
    stream: Stream,
    rx_out: Receiver<Vec<u8>>,
    tx_in: Sender<Vec<u8>>,
    running: Arc<AtomicBool>,
    connected: Arc<AtomicBool>,
) {
    connected.store(true, Ordering::Release);
    let mut reader = IpcFrameReader::new();

    while running.load(Ordering::Acquire) {
        let mut did_work = false;

        // 1. Drain all queued outbound frames.
        while let Ok(payload) = rx_out.try_recv() {
            did_work = true;
            if payload.is_empty() || payload.len() > MAX_IPC_FRAME_SIZE {
                continue;
            }
            if write_ipc_frame_cancellable(&stream, &payload, Some(&running)).is_err() {
                connected.store(false, Ordering::Release);
                return;
            }
        }

        // 2. Drain all immediately available inbound frames without blocking.
        loop {
            match reader.poll_frame(&stream) {
                Ok(Some(frame)) => {
                    did_work = true;
                    if tx_in.send(frame).is_err() {
                        connected.store(false, Ordering::Release);
                        return;
                    }
                }
                Ok(None) => break,
                Err(
                    IpcReadError::Closed | IpcReadError::InvalidFrameSize(_) | IpcReadError::Io(_),
                ) => {
                    connected.store(false, Ordering::Release);
                    return;
                }
            }
        }

        if !did_work {
            thread::sleep(Duration::from_millis(1));
        }
    }

    // Best-effort final flush of any pending outbound frames queued right before close().
    while let Ok(payload) = rx_out.try_recv() {
        if !payload.is_empty()
            && payload.len() <= MAX_IPC_FRAME_SIZE
            && write_ipc_frame_cancellable(&stream, &payload, None).is_err()
        {
            break;
        }
    }
    connected.store(false, Ordering::Release);
}

/// Single-peer non-blocking duplex local IPC server (`ipc://...`, UDS / Windows Named Pipe).
pub struct LocalIpcServer {
    url: String,
    sock_path: Option<PathBuf>,
    tx_out: Sender<Vec<u8>>,
    rx_in: Receiver<Vec<u8>>,
    running: Arc<AtomicBool>,
    connected: Arc<AtomicBool>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl LocalIpcServer {
    /// Binds a new unique local IPC listener under `dir` (default: OS temp `mtk-ipc/`).
    pub fn bind(prefix: &str, dir: Option<&Path>) -> Result<Self, String> {
        let base_dir = dir.map(PathBuf::from).unwrap_or_else(default_channel_dir);
        #[cfg(not(windows))]
        std::fs::create_dir_all(&base_dir).map_err(|e| {
            format!(
                "Failed creating IPC socket directory '{}': {}",
                base_dir.display(),
                e
            )
        })?;

        let clean_prefix = sanitize_endpoint_id(prefix);
        let seq = CHANNEL_SEQ.fetch_add(1, Ordering::Relaxed);
        let endpoint_id = format!("{clean_prefix}-{}-{seq}", std::process::id());
        let listener = bind_ipc_listener(&endpoint_id, &base_dir)?;
        let url = format_ipc_url(&endpoint_id, &base_dir, false);
        let sock_path = socket_file_path_for_endpoint(&endpoint_id, &base_dir);

        let (tx_out, rx_out) = unbounded::<Vec<u8>>();
        let (tx_in, rx_in) = unbounded::<Vec<u8>>();
        let running = Arc::new(AtomicBool::new(true));
        let connected = Arc::new(AtomicBool::new(false));

        let running_bg = running.clone();
        let connected_bg = connected.clone();
        let handle = thread::Builder::new()
            .name(format!("{clean_prefix}-ipc-srv"))
            .spawn(move || {
                // Accept one peer non-blockingly while still running.
                let accepted = loop {
                    if !running_bg.load(Ordering::Acquire) {
                        return;
                    }
                    match listener.accept() {
                        Ok(stream) => break stream,
                        Err(ref e) if e.kind() == io::ErrorKind::WouldBlock => {
                            thread::sleep(Duration::from_millis(2));
                        }
                        Err(_) => return,
                    }
                };
                configure_accepted_ipc_stream(&accepted);
                pump_duplex_stream(accepted, rx_out, tx_in, running_bg, connected_bg);
            })
            .map_err(|e| format!("Failed spawning IPC server thread: {e}"))?;

        Ok(Self {
            url,
            sock_path,
            tx_out,
            rx_in,
            running,
            connected,
            worker: Mutex::new(Some(handle)),
        })
    }

    /// Canonical `ipc://...` endpoint URL for the peer client to connect to.
    #[inline]
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Returns `true` while a peer client is actively connected.
    #[inline]
    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    /// Enqueues a framed byte payload to send to the peer (non-blocking).
    ///
    /// Frames queued before the peer finishes connecting are buffered and delivered
    /// immediately upon accept. Returns `false` if the server is closed or payload is invalid.
    pub fn send_bytes(&self, payload: Vec<u8>) -> bool {
        if !self.running.load(Ordering::Acquire)
            || payload.is_empty()
            || payload.len() > MAX_IPC_FRAME_SIZE
        {
            return false;
        }
        self.tx_out.send(payload).is_ok()
    }

    /// Drains all received byte frames without blocking.
    pub fn poll_bytes(&self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while let Ok(frame) = self.rx_in.try_recv() {
            out.push(frame);
        }
        out
    }

    /// Stops the background I/O thread, drops the socket, and removes the Unix socket file.
    pub fn close(&self) {
        self.running.store(false, Ordering::Release);
        if let Ok(mut guard) = self.worker.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
        if let Some(ref p) = self.sock_path {
            let _ = std::fs::remove_file(p);
        }
    }
}

impl Drop for LocalIpcServer {
    fn drop(&mut self) {
        self.close();
    }
}

/// Non-blocking duplex local IPC client (`ipc://...`, UDS / Windows Named Pipe).
pub struct LocalIpcClient {
    tx_out: Sender<Vec<u8>>,
    rx_in: Receiver<Vec<u8>>,
    running: Arc<AtomicBool>,
    connected: Arc<AtomicBool>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl LocalIpcClient {
    /// Connects to an `ipc://...` endpoint exposed by `LocalIpcServer`.
    pub fn connect(url: &str) -> Result<Self, String> {
        let default_dir = default_channel_dir();
        let stream = connect_ipc_stream(url, &default_dir)?;

        let (tx_out, rx_out) = unbounded::<Vec<u8>>();
        let (tx_in, rx_in) = unbounded::<Vec<u8>>();
        let running = Arc::new(AtomicBool::new(true));
        let connected = Arc::new(AtomicBool::new(true));

        let running_bg = running.clone();
        let connected_bg = connected.clone();
        let handle = thread::Builder::new()
            .name("mtk-ipc-client".to_string())
            .spawn(move || {
                pump_duplex_stream(stream, rx_out, tx_in, running_bg, connected_bg);
            })
            .map_err(|e| format!("Failed spawning IPC client thread: {e}"))?;

        Ok(Self {
            tx_out,
            rx_in,
            running,
            connected,
            worker: Mutex::new(Some(handle)),
        })
    }

    /// Returns `true` while connected to the server.
    #[inline]
    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Acquire)
    }

    /// Enqueues a framed byte payload to send to the server (non-blocking).
    pub fn send_bytes(&self, payload: Vec<u8>) -> bool {
        if !self.running.load(Ordering::Acquire)
            || !self.connected.load(Ordering::Acquire)
            || payload.is_empty()
            || payload.len() > MAX_IPC_FRAME_SIZE
        {
            return false;
        }
        self.tx_out.send(payload).is_ok()
    }

    /// Drains all received byte frames without blocking.
    pub fn poll_bytes(&self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        while let Ok(frame) = self.rx_in.try_recv() {
            out.push(frame);
        }
        out
    }

    /// Flushes pending outbound frames, closes the socket, and joins the background thread.
    pub fn close(&self) {
        self.running.store(false, Ordering::Release);
        if let Ok(mut guard) = self.worker.lock() {
            if let Some(handle) = guard.take() {
                let _ = handle.join();
            }
        }
    }
}

impl Drop for LocalIpcClient {
    fn drop(&mut self) {
        self.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn duplex_server_and_client_exchange_frames_and_clean_up() {
        let server = LocalIpcServer::bind("test-chan", None).expect("bind server");
        let url = server.url().to_string();
        assert!(url.starts_with("ipc://"));

        // Queuing a message before client connects must still be delivered once connected.
        assert!(server.send_bytes(b"from-host-early".to_vec()));

        let client = LocalIpcClient::connect(&url).expect("connect client");
        assert!(client.send_bytes(b"from-client".to_vec()));

        let deadline = Instant::now() + Duration::from_secs(3);
        let mut host_got = Vec::new();
        let mut client_got = Vec::new();
        while Instant::now() < deadline && (host_got.is_empty() || client_got.is_empty()) {
            host_got.extend(server.poll_bytes());
            client_got.extend(client.poll_bytes());
            if host_got.is_empty() || client_got.is_empty() {
                thread::sleep(Duration::from_millis(5));
            }
        }

        assert_eq!(host_got, vec![b"from-client".to_vec()]);
        assert_eq!(client_got, vec![b"from-host-early".to_vec()]);
        assert!(server.is_connected());
        assert!(client.is_connected());

        client.close();
        let eof_deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < eof_deadline && server.is_connected() {
            thread::sleep(Duration::from_millis(5));
        }
        assert!(!server.is_connected());

        let sock_path = server.sock_path.clone();
        server.close();
        if let Some(p) = sock_path {
            assert!(!p.exists(), "Unix socket file must be cleaned up on close");
        }
    }
}
