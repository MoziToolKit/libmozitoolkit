"""Integration tests for `libmtk_py.LocalIpcServer` and `unstable.testing.LocalIpcClient`."""

from __future__ import annotations

import json
import time

import libmtk_py


def test_local_ipc_server_client_roundtrip_and_eof():
    with libmtk_py.LocalIpcServer(prefix="pytest-ipc") as server:
        assert server.url.startswith("ipc://")
        assert server.is_connected is False

        # Early send queued before client connects must still arrive after accept.
        early_payload = json.dumps({"type": "state_sync", "revision": 1}).encode("utf-8")
        assert server.send(early_payload) is True

        with libmtk_py.unstable.testing.LocalIpcClient(server.url) as client:
            assert client.is_connected is True
            reply_payload = json.dumps({"type": "draft_updated", "revision": 7}).encode("utf-8")
            assert client.send(reply_payload) is True

            got_client: list[bytes] = []
            got_server: list[bytes] = []
            deadline = time.monotonic() + 5.0
            while time.monotonic() < deadline and (not got_client or not got_server):
                got_client.extend(client.poll())
                got_server.extend(server.poll())
                if not got_client or not got_server:
                    time.sleep(0.01)

            assert got_client == [early_payload]
            assert got_server == [reply_payload]
            assert server.is_connected is True

        # Peer close must transition server.is_connected -> False cleanly.
        deadline = time.monotonic() + 3.0
        while time.monotonic() < deadline and server.is_connected:
            time.sleep(0.01)
        assert server.is_connected is False
