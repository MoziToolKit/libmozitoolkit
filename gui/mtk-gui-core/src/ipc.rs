//! Typed non-blocking zero-network OS local IPC bridge backed by `mtk_ipc::LocalIpcClient`.

use std::marker::PhantomData;

use mtk_ipc::LocalIpcClient;
use serde::de::DeserializeOwned;
use serde::Serialize;

/// Non-blocking typed duplex bridge exchanging JSON-framed messages over local OS IPC.
pub struct LocalIpcBridge<HostMsg, GuiMsg> {
    client: LocalIpcClient,
    _marker: PhantomData<(fn() -> HostMsg, fn(GuiMsg))>,
}

impl<HostMsg, GuiMsg> LocalIpcBridge<HostMsg, GuiMsg>
where
    HostMsg: DeserializeOwned,
    GuiMsg: Serialize,
{
    /// Connects to a host OS local IPC endpoint (`ipc://...`).
    pub fn connect(ipc_url: &str) -> Result<Self, String> {
        let client = LocalIpcClient::connect(ipc_url)?;
        Ok(Self {
            client,
            _marker: PhantomData,
        })
    }

    /// Sends a typed control message to the host (non-blocking).
    pub fn send(&self, msg: GuiMsg) {
        if let Ok(bytes) = serde_json::to_vec(&msg) {
            let _ = self.client.send_bytes(bytes);
        }
    }

    /// Drains any pending host control messages.
    pub fn poll_messages(&self) -> Vec<HostMsg> {
        let mut out = Vec::new();
        for frame in self.client.poll_bytes() {
            if let Ok(msg) = serde_json::from_slice::<HostMsg>(&frame) {
                out.push(msg);
            }
        }
        out
    }

    /// Flushes queued outbound frames and closes the local IPC channel cleanly.
    pub fn close(&self) {
        self.client.close();
    }
}
