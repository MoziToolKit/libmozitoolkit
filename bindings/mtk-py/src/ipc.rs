//! Minimal Python FFI wrappers around `mtk_ipc::{LocalIpcServer, LocalIpcClient}`.
//!
//! Provides host-agnostic, zero-network OS local IPC (Unix Domain Sockets on macOS/Linux,
//! Named Pipes on Windows) with standard framed `bytes` exchange.

use std::path::Path;

use pyo3::exceptions::PyOSError;
use pyo3::prelude::*;
use pyo3::types::PyBytes;

/// Single-peer non-blocking duplex OS local IPC server (`ipc://...`).
#[pyclass(name = "LocalIpcServer")]
pub(crate) struct PyLocalIpcServer {
    inner: mtk_ipc::LocalIpcServer,
}

#[pymethods]
impl PyLocalIpcServer {
    #[new]
    #[pyo3(signature = (prefix = "mtk-ipc", dir = None))]
    fn new(prefix: &str, dir: Option<&str>) -> PyResult<Self> {
        let dir_path = dir.map(Path::new);
        let inner = mtk_ipc::LocalIpcServer::bind(prefix, dir_path).map_err(PyOSError::new_err)?;
        Ok(Self { inner })
    }

    /// Canonical `ipc://...` endpoint URL for the peer client.
    #[getter]
    fn url(&self) -> &str {
        self.inner.url()
    }

    /// Returns `True` while a peer client is actively connected.
    #[getter]
    fn is_connected(&self) -> bool {
        self.inner.is_connected()
    }

    /// Enqueues one framed byte payload to send to the peer (non-blocking).
    fn send(&self, data: &[u8]) -> bool {
        self.inner.send_bytes(data.to_vec())
    }

    /// Drains all received byte frames without blocking.
    fn poll<'py>(&self, py: Python<'py>) -> Vec<Bound<'py, PyBytes>> {
        self.inner
            .poll_bytes()
            .into_iter()
            .map(|frame| PyBytes::new(py, &frame))
            .collect()
    }

    /// Closes the listener/stream, joins the I/O thread, and removes the Unix socket file.
    fn close(&self, py: Python<'_>) {
        py.detach(|| self.inner.close());
    }

    fn __enter__(slf: Py<Self>) -> Py<Self> {
        slf
    }

    #[pyo3(signature = (_exc_type = None, _exc_value = None, _traceback = None))]
    fn __exit__(
        &self,
        py: Python<'_>,
        _exc_type: Option<&Bound<'_, PyAny>>,
        _exc_value: Option<&Bound<'_, PyAny>>,
        _traceback: Option<&Bound<'_, PyAny>>,
    ) {
        self.close(py);
    }
}

/// Test-only non-blocking duplex OS local IPC client (`unstable.testing.LocalIpcClient`).
#[pyclass(name = "LocalIpcClient")]
pub(crate) struct PyLocalIpcClient {
    inner: mtk_ipc::LocalIpcClient,
}

#[pymethods]
impl PyLocalIpcClient {
    #[new]
    fn new(py: Python<'_>, url: &str) -> PyResult<Self> {
        let owned = url.to_string();
        let inner = py
            .detach(|| mtk_ipc::LocalIpcClient::connect(&owned))
            .map_err(PyOSError::new_err)?;
        Ok(Self { inner })
    }

    #[getter]
    fn is_connected(&self) -> bool {
        self.inner.is_connected()
    }

    fn send(&self, data: &[u8]) -> bool {
        self.inner.send_bytes(data.to_vec())
    }

    fn poll<'py>(&self, py: Python<'py>) -> Vec<Bound<'py, PyBytes>> {
        self.inner
            .poll_bytes()
            .into_iter()
            .map(|frame| PyBytes::new(py, &frame))
            .collect()
    }

    fn close(&self, py: Python<'_>) {
        py.detach(|| self.inner.close());
    }

    fn __enter__(slf: Py<Self>) -> Py<Self> {
        slf
    }

    #[pyo3(signature = (_exc_type = None, _exc_value = None, _traceback = None))]
    fn __exit__(
        &self,
        py: Python<'_>,
        _exc_type: Option<&Bound<'_, PyAny>>,
        _exc_value: Option<&Bound<'_, PyAny>>,
        _traceback: Option<&Bound<'_, PyAny>>,
    ) {
        self.close(py);
    }
}
