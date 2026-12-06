//! # Native Live Sync Client Transport
//!
//! Dedicated background thread client supporting WebSocket (`ws://` / `wss://`) via
//! `tungstenite` and cross-platform local IPC (`ipc://`) via `interprocess`, with
//! auto-reconnect and packet routing.

mod types;

pub(crate) use types::{queue_packet, ClientCommand, ClientMessage};

use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crossbeam_channel::{Receiver, Sender};
use tungstenite::protocol::Message;
use url::Url;

use crate::protocol::{decode_packet, encode_packet, Packet};
use crate::transport_ipc::{
    connect_ipc_stream, resolve_ipc_name_from_url, write_ipc_frame_cancellable, IpcFrameReader,
    IpcReadError,
};

/// Manages the background WebSocket transport thread.
pub(crate) struct SyncClient {
    running: Arc<AtomicBool>,
    cmd_sender: Sender<ClientCommand>,
    active_tcp: Arc<Mutex<Option<TcpStream>>>,
    thread_handle: Option<JoinHandle<()>>,
}

impl SyncClient {
    /// Spawns a new background client connecting to `url` (`ws://...`, `wss://...`, or `ipc://...`).
    pub(crate) fn connect(
        url_str: String,
        msg_sender: Sender<ClientMessage>,
        auto_reconnect: bool,
        max_reconnect_attempts: usize,
    ) -> Result<Self, String> {
        let parsed =
            Url::parse(&url_str).map_err(|e| format!("Invalid Sync URL '{}': {}", url_str, e))?;
        let is_ipc = match parsed.scheme() {
            "ipc" => {
                resolve_ipc_name_from_url(&url_str)?;
                true
            }
            "ws" | "wss" => false,
            other => {
                return Err(format!("Unsupported Sync URL scheme '{}'", other));
            }
        };

        let running = Arc::new(AtomicBool::new(true));
        let active_tcp = Arc::new(Mutex::new(None));
        let (cmd_sender, cmd_receiver) = crossbeam_channel::unbounded::<ClientCommand>();

        let running_clone = running.clone();
        let active_tcp_clone = active_tcp.clone();
        let handle = thread::spawn(move || {
            if is_ipc {
                Self::run_ipc_loop(
                    url_str,
                    msg_sender,
                    cmd_receiver,
                    running_clone,
                    auto_reconnect,
                    max_reconnect_attempts,
                );
            } else {
                Self::run_loop(
                    url_str,
                    msg_sender,
                    cmd_receiver,
                    running_clone,
                    active_tcp_clone,
                    auto_reconnect,
                    max_reconnect_attempts,
                );
            }
        });

        Ok(Self {
            running,
            cmd_sender,
            active_tcp,
            thread_handle: Some(handle),
        })
    }

    /// Returns a cloned command sender to allow worker threads to send commands to the server.
    pub(crate) fn get_cmd_sender(&self) -> Sender<ClientCommand> {
        self.cmd_sender.clone()
    }

    /// Stops the client thread cleanly and immediately shuts down the underlying TCP connection.
    pub(crate) fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        let _ = self.cmd_sender.send(ClientCommand::Stop);
        if let Ok(mut guard) = self.active_tcp.lock() {
            if let Some(stream) = guard.take() {
                let _ = stream.shutdown(std::net::Shutdown::Both);
            }
        }
        if let Some(handle) = self.thread_handle.take() {
            let _ = handle.join();
        }
    }

    fn drain_stale_commands(cmd_receiver: &Receiver<ClientCommand>) -> bool {
        while let Ok(cmd) = cmd_receiver.try_recv() {
            if matches!(cmd, ClientCommand::Stop) {
                return true;
            }
        }
        false
    }

    fn run_loop(
        url_str: String,
        msg_sender: Sender<ClientMessage>,
        cmd_receiver: Receiver<ClientCommand>,
        running: Arc<AtomicBool>,
        active_tcp: Arc<Mutex<Option<TcpStream>>>,
        auto_reconnect: bool,
        max_reconnect_attempts: usize,
    ) {
        let mut attempts = 0;

        while running.load(Ordering::Relaxed) {
            if attempts > 0 {
                let _ = msg_sender.send(ClientMessage::Status(format!(
                    "RECONNECTING... ({}/{})",
                    attempts, max_reconnect_attempts
                )));
            } else {
                let _ = msg_sender.send(ClientMessage::Status("CONNECTING...".to_string()));
            }

            match tungstenite::connect(&url_str) {
                Ok((mut socket, _response)) => {
                    if Self::drain_stale_commands(&cmd_receiver) {
                        let _ = socket.close(None);
                        let _ = msg_sender.send(ClientMessage::Disconnected);
                        return;
                    }
                    attempts = 0;
                    let _ = msg_sender.send(ClientMessage::Status("CONNECTED".to_string()));

                    // Set underlying TCP stream read timeout, enable nodelay, and store cloned handle for instant shutdown
                    if let tungstenite::stream::MaybeTlsStream::Plain(ref s) = socket.get_ref() {
                        let _ = s.set_read_timeout(Some(Duration::from_millis(100)));
                        let _ = s.set_nodelay(true);
                        if let Ok(cloned) = s.try_clone() {
                            if let Ok(mut guard) = active_tcp.lock() {
                                *guard = Some(cloned);
                            }
                        }
                    }

                    while running.load(Ordering::Relaxed) {
                        let mut connection_lost = false;

                        // Check for outgoing commands
                        while let Ok(cmd) = cmd_receiver.try_recv() {
                            match cmd {
                                ClientCommand::Send(data) => {
                                    if let Err(e) = socket.send(Message::Binary(data.into())) {
                                        let _ = msg_sender.send(ClientMessage::Status(format!(
                                            "Send error: {}",
                                            e
                                        )));
                                        connection_lost = true;
                                        break;
                                    }
                                }
                                ClientCommand::Stop => {
                                    let _ = socket.close(None);
                                    if let Ok(mut guard) = active_tcp.lock() {
                                        if let Some(s) = guard.take() {
                                            let _ = s.shutdown(std::net::Shutdown::Both);
                                        }
                                    }
                                    let _ = msg_sender.send(ClientMessage::Disconnected);
                                    return;
                                }
                            }
                        }

                        if connection_lost {
                            break;
                        }

                        // Read incoming messages
                        match socket.read() {
                            Ok(Message::Binary(bin)) => {
                                let bytes = bin.len();
                                match decode_packet(&bin) {
                                    Ok(Packet::Ping { timestamp }) => {
                                        if let Ok(pong_bytes) =
                                            encode_packet(&Packet::Pong { timestamp })
                                        {
                                            if let Err(e) =
                                                socket.send(Message::Binary(pong_bytes.into()))
                                            {
                                                let _ = msg_sender.send(ClientMessage::Status(
                                                    format!("Pong send error: {}", e),
                                                ));
                                                break;
                                            }
                                        }
                                    }
                                    Ok(packet) => {
                                        let _ = msg_sender
                                            .send(ClientMessage::PacketReceived { packet, bytes });
                                    }
                                    Err(e) => {
                                        // A corrupt frame must never tear down the
                                        // session or flip the UI to disconnected.
                                        let _ = msg_sender.send(ClientMessage::Warning(format!(
                                            "Packet decode error: {}",
                                            e
                                        )));
                                    }
                                }
                            }
                            Ok(Message::Ping(payload)) => {
                                let _ = socket.send(Message::Pong(payload));
                            }
                            Ok(Message::Close(_)) => {
                                let _ = msg_sender.send(ClientMessage::Status(
                                    "Server closed the connection".to_string(),
                                ));
                                break;
                            }
                            Ok(_) => {}
                            Err(tungstenite::Error::Io(ref e))
                                if e.kind() == std::io::ErrorKind::WouldBlock
                                    || e.kind() == std::io::ErrorKind::TimedOut
                                    || e.kind() == std::io::ErrorKind::Interrupted =>
                            {
                                // Normal timeout: continue poll loop
                                continue;
                            }
                            Err(e) => {
                                if !running.load(Ordering::Relaxed) {
                                    break;
                                }
                                let _ = msg_sender.send(ClientMessage::Status(format!(
                                    "Connection error: {}",
                                    e
                                )));
                                break;
                            }
                        }
                    }

                    // Clear active TCP reference on disconnect/loop exit
                    if let Ok(mut guard) = active_tcp.lock() {
                        *guard = None;
                    }

                    if Self::drain_stale_commands(&cmd_receiver) {
                        let _ = msg_sender.send(ClientMessage::Disconnected);
                        return;
                    }

                    if running.load(Ordering::Relaxed) && auto_reconnect {
                        let _ = msg_sender.send(ClientMessage::ConnectionLost);
                    }
                }
                Err(e) => {
                    attempts += 1;
                    if !auto_reconnect || attempts > max_reconnect_attempts {
                        let _ = msg_sender.send(ClientMessage::Status(format!(
                            "DISCONNECTED (Connection failed: {})",
                            e
                        )));
                        break;
                    }
                    let _ = msg_sender.send(ClientMessage::Status(format!(
                        "Connection failed: {}. Retrying ({}/{})...",
                        e, attempts, max_reconnect_attempts
                    )));
                }
            }

            if running.load(Ordering::Relaxed)
                && auto_reconnect
                && attempts <= max_reconnect_attempts
            {
                // Non-blocking backoff: wake up immediately if Stop command received
                match cmd_receiver.recv_timeout(Duration::from_millis(1500)) {
                    Ok(ClientCommand::Stop) => {
                        let _ = msg_sender.send(ClientMessage::Disconnected);
                        return;
                    }
                    Ok(ClientCommand::Send(_)) => {}
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                        let _ = msg_sender.send(ClientMessage::Disconnected);
                        return;
                    }
                }
            } else {
                break;
            }
        }

        let _ = msg_sender.send(ClientMessage::Disconnected);
    }

    fn run_ipc_loop(
        url_str: String,
        msg_sender: Sender<ClientMessage>,
        cmd_receiver: Receiver<ClientCommand>,
        running: Arc<AtomicBool>,
        auto_reconnect: bool,
        max_reconnect_attempts: usize,
    ) {
        let mut attempts = 0;

        while running.load(Ordering::Relaxed) {
            if attempts > 0 {
                let _ = msg_sender.send(ClientMessage::Status(format!(
                    "RECONNECTING... ({}/{})",
                    attempts, max_reconnect_attempts
                )));
            } else {
                let _ = msg_sender.send(ClientMessage::Status("CONNECTING...".to_string()));
            }

            match connect_ipc_stream(&url_str) {
                Ok(stream) => {
                    if Self::drain_stale_commands(&cmd_receiver) {
                        let _ = msg_sender.send(ClientMessage::Disconnected);
                        return;
                    }
                    attempts = 0;
                    let _ = msg_sender.send(ClientMessage::Status("CONNECTED".to_string()));

                    let mut reader = IpcFrameReader::new();
                    while running.load(Ordering::Relaxed) {
                        let mut did_work = false;
                        let mut connection_lost = false;

                        while let Ok(cmd) = cmd_receiver.try_recv() {
                            did_work = true;
                            match cmd {
                                ClientCommand::Send(data) => {
                                    if let Err(e) =
                                        write_ipc_frame_cancellable(&stream, &data, Some(&running))
                                    {
                                        let _ = msg_sender.send(ClientMessage::Status(format!(
                                            "IPC send error: {}",
                                            e
                                        )));
                                        connection_lost = true;
                                        break;
                                    }
                                }
                                ClientCommand::Stop => {
                                    let _ = msg_sender.send(ClientMessage::Disconnected);
                                    return;
                                }
                            }
                        }

                        if connection_lost {
                            break;
                        }

                        loop {
                            match reader.poll_frame(&stream) {
                                Ok(Some(bin)) => {
                                    did_work = true;
                                    let bytes = bin.len();
                                    match decode_packet(&bin) {
                                        Ok(Packet::Ping { timestamp }) => {
                                            if let Ok(pong_bytes) =
                                                encode_packet(&Packet::Pong { timestamp })
                                            {
                                                if let Err(e) = write_ipc_frame_cancellable(
                                                    &stream,
                                                    &pong_bytes,
                                                    Some(&running),
                                                ) {
                                                    let _ = msg_sender.send(ClientMessage::Status(
                                                        format!("IPC pong send error: {}", e),
                                                    ));
                                                    connection_lost = true;
                                                    break;
                                                }
                                            }
                                        }
                                        Ok(packet) => {
                                            let _ =
                                                msg_sender.send(ClientMessage::PacketReceived {
                                                    packet,
                                                    bytes,
                                                });
                                        }
                                        Err(e) => {
                                            let _ = msg_sender.send(ClientMessage::Warning(
                                                format!("Packet decode error: {}", e),
                                            ));
                                        }
                                    }
                                }
                                Ok(None) => break,
                                Err(IpcReadError::Closed) => {
                                    let _ = msg_sender.send(ClientMessage::Status(
                                        "Server closed the IPC connection".to_string(),
                                    ));
                                    connection_lost = true;
                                    break;
                                }
                                Err(IpcReadError::InvalidFrameSize(sz)) => {
                                    let _ = msg_sender.send(ClientMessage::Status(format!(
                                        "IPC framing error: invalid frame length {}",
                                        sz
                                    )));
                                    connection_lost = true;
                                    break;
                                }
                                Err(IpcReadError::Io(e)) => {
                                    if running.load(Ordering::Relaxed) {
                                        let _ = msg_sender.send(ClientMessage::Status(format!(
                                            "IPC connection error: {}",
                                            e
                                        )));
                                    }
                                    connection_lost = true;
                                    break;
                                }
                            }
                        }

                        if connection_lost {
                            break;
                        }

                        if !did_work {
                            thread::sleep(Duration::from_millis(2));
                        }
                    }

                    if Self::drain_stale_commands(&cmd_receiver) {
                        let _ = msg_sender.send(ClientMessage::Disconnected);
                        return;
                    }

                    if running.load(Ordering::Relaxed) && auto_reconnect {
                        let _ = msg_sender.send(ClientMessage::ConnectionLost);
                    }
                }
                Err(e) => {
                    attempts += 1;
                    if !auto_reconnect || attempts > max_reconnect_attempts {
                        let _ = msg_sender.send(ClientMessage::Status(format!(
                            "DISCONNECTED (IPC connection failed: {})",
                            e
                        )));
                        break;
                    }
                    let _ = msg_sender.send(ClientMessage::Status(format!(
                        "IPC connection failed: {}. Retrying ({}/{})...",
                        e, attempts, max_reconnect_attempts
                    )));
                }
            }

            if running.load(Ordering::Relaxed)
                && auto_reconnect
                && attempts <= max_reconnect_attempts
            {
                match cmd_receiver.recv_timeout(Duration::from_millis(1500)) {
                    Ok(ClientCommand::Stop) => {
                        let _ = msg_sender.send(ClientMessage::Disconnected);
                        return;
                    }
                    Ok(ClientCommand::Send(_)) => {}
                    Err(crossbeam_channel::RecvTimeoutError::Timeout) => {}
                    Err(crossbeam_channel::RecvTimeoutError::Disconnected) => {
                        let _ = msg_sender.send(ClientMessage::Disconnected);
                        return;
                    }
                }
            } else {
                break;
            }
        }

        let _ = msg_sender.send(ClientMessage::Disconnected);
    }
}

impl Drop for SyncClient {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
#[path = "../transport_tests.rs"]
mod tests;
