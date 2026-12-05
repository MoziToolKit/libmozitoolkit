use crossbeam_channel::Sender;

use crate::protocol::{encode_packet, Packet, ProtocolError};

/// Encodes `packet` and queues it for the transport thread.
///
/// The encoding error is returned so callers can surface it (an oversized identifier or a
/// malformed UUID is host data, not a transport failure). The channel send itself stays
/// best-effort because the transport thread may already be gone.
pub(crate) fn queue_packet(
    sender: &Sender<ClientCommand>,
    packet: &Packet,
) -> Result<(), ProtocolError> {
    let bytes = encode_packet(packet)?;
    let _ = sender.send(ClientCommand::Send(bytes));
    Ok(())
}

/// Commands sent from the session controller to the network client thread.
#[derive(Debug)]
pub(crate) enum ClientCommand {
    /// Send raw binary packet to server.
    Send(Vec<u8>),
    /// Terminate connection and worker thread.
    Stop,
}

/// Network client status messages.
#[derive(Debug, Clone)]
pub(crate) enum ClientMessage {
    Status(String),
    /// Non-fatal transport diagnostics (e.g. a single undecodable frame).
    /// Must NOT be interpreted as a connection status change.
    Warning(String),
    /// The active socket was lost; the client thread is reconnecting.
    ConnectionLost,
    PacketReceived {
        packet: Packet,
        bytes: usize,
    },
    /// A background player skin texture has finished downloading.
    SkinDownloaded(String),
    Disconnected,
}
