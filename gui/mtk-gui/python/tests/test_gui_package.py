"""Unit and real-process multi-window host IPC tests for the `libmtk_gui` Python wrapper."""

from __future__ import annotations

import os
from pathlib import Path
import stat
import sys
import textwrap
import time

import pytest

# Ensure local source checkout is importable even before wheel install.
_PKG_ROOT = Path(__file__).resolve().parents[1]
if str(_PKG_ROOT) not in sys.path:
    sys.path.insert(0, str(_PKG_ROOT))

import libmtk_gui  # noqa: E402
from libmtk_gui import _host  # noqa: E402


def _make_fake_host_script(tmp_path: Path, body: str, *, executable: bool = True) -> Path:
    """Creates a real executable child process speaking the `mtk-gui host --control-ipc` protocol."""
    if sys.platform == "win32":
        py_path = tmp_path / "fake_host_impl.py"
        py_path.write_text(textwrap.dedent(body), encoding="utf-8")
        cmd_path = tmp_path / "mtk-gui.cmd"
        cmd_path.write_text(f'@"{sys.executable}" "{py_path}" %*\r\n', encoding="utf-8")
        return cmd_path

    script = tmp_path / "mtk-gui"
    script.write_text(f"#!{sys.executable}\n" + textwrap.dedent(body), encoding="utf-8")
    os.chmod(script, 0o755 if executable else 0o644)
    return script


@pytest.fixture(autouse=True)
def _cleanup_host():
    yield
    libmtk_gui.close_all_sessions()
    _host._HOST._restart_timestamps.clear()


def test_public_api_surface_is_minimal_and_consistent():
    public = sorted(n for n in dir(libmtk_gui) if not n.startswith("_"))
    assert public == [
        "SelectorSession",
        "api_version",
        "binary_path",
        "close_all_sessions",
        "is_available",
        "open_selector_session",
        "version",
    ]
    assert libmtk_gui.api_version() == 2
    assert libmtk_gui.version() == libmtk_gui.__version__
    assert len(libmtk_gui.version()) > 0


def test_binary_path_override_and_env(tmp_path, monkeypatch):
    fake_bin = tmp_path / ("mtk-gui.exe" if sys.platform == "win32" else "mtk-gui")
    fake_bin.write_bytes(b"stub")

    assert libmtk_gui.binary_path(override=fake_bin) == fake_bin
    assert libmtk_gui.is_available(override=fake_bin) is True
    assert libmtk_gui.binary_path(override=tmp_path / "missing") is None
    assert libmtk_gui.is_available(override=tmp_path / "missing") is False

    monkeypatch.setenv("MTK_GUI_BIN", str(fake_bin))
    resolved = libmtk_gui.binary_path()
    assert resolved is not None
    assert resolved.is_file()


def test_single_process_multiplex_reuse_fault_isolation_and_last_close(tmp_path):
    """Verifies 1 daemon PID hosts 2 worlds, reuses same world, isolates faults, and exits on last close."""
    fake_bin = _make_fake_host_script(
        tmp_path,
        """
        import json, os, sys, time
        import libmtk_py

        assert sys.argv[1] == "host" and sys.argv[2] == "--control-ipc", sys.argv
        ipc_url = sys.argv[3]
        assert ipc_url.startswith("ipc://")

        # Flood stderr beyond typical 64 KiB pipe buffer to verify drain thread.
        for i in range(1500):
            sys.stderr.write(f"diag-line-{i:04d} " + ("x" * 64) + "\\n")
        sys.stderr.flush()

        windows = {}
        with libmtk_py.unstable.testing.LocalIpcClient(ipc_url) as client:
            def send(obj):
                client.send(json.dumps(obj).encode("utf-8"))

            send({"type": "host_ready", "pid": os.getpid()})
            deadline = time.monotonic() + 15.0
            while time.monotonic() < deadline:
                for raw in client.poll():
                    cmd = json.loads(raw.decode("utf-8"))
                    ctype = cmd["type"]
                    if ctype == "open_window":
                        wid = cmd["window_id"]
                        windows[wid] = cmd
                        send({"type": "window_opened", "window_id": wid, "dedup_key": cmd["dedup_key"], "reused": False})
                        send({
                            "type": "window_message",
                            "window_id": wid,
                            "payload": {
                                "type": "draft_updated",
                                "revision": 1,
                                "target_id": cmd["config"].get("active_target_id"),
                                "dimension": cmd["config"].get("dimension") or "overworld",
                                "min": [0, 60, 0],
                                "max": [15, 75, 15],
                                "meshing_options": cmd["config"].get("meshing_options") or {},
                                "anchor": {},
                            },
                        })
                    elif ctype == "update_window":
                        wid = cmd["window_id"]
                        assert cmd["focus"] is True
                        send({
                            "type": "window_message",
                            "window_id": wid,
                            "payload": {
                                "type": "sync_status_echo",
                            },
                        })
                        send({
                            "type": "window_message",
                            "window_id": wid,
                            "payload": {
                                "type": "draft_updated",
                                "revision": 2,
                                "target_id": cmd["config"].get("active_target_id"),
                                "dimension": cmd["config"].get("dimension") or "overworld",
                                "min": [1, 61, 1],
                                "max": [20, 80, 20],
                                "meshing_options": cmd["config"].get("meshing_options") or {},
                                "anchor": {},
                            },
                        })
                    elif ctype == "window_message":
                        wid = cmd["window_id"]
                        payload = cmd["payload"]
                        if payload.get("message") == "trigger_fault":
                            windows.pop(wid, None)
                            send({
                                "type": "window_faulted",
                                "window_id": wid,
                                "error": "simulated window panic",
                                "recovery_snapshot": {"dimension": "overworld"},
                            })
                        else:
                            send({
                                "type": "window_message",
                                "window_id": wid,
                                "payload": {
                                    "type": "apply",
                                    "target_id": None,
                                    "dimension": "the_end",
                                    "min": [-4, 0, -4],
                                    "max": [4, 64, 4],
                                    "meshing_options": {"weld_mode": "manifold", "region_chunks": 0},
                                },
                            })
                    elif ctype == "close_window":
                        wid = cmd["window_id"]
                        windows.pop(wid, None)
                        send({"type": "window_closed", "window_id": wid, "reason": "host_closed"})
                        if not windows:
                            sys.exit(0)
                    elif ctype == "shutdown":
                        sys.exit(0)
                time.sleep(0.01)
        """,
        executable=False,
    )
    if os.name != "nt":
        assert not (fake_bin.stat().st_mode & stat.S_IXUSR)

    world_a = tmp_path / "world_a"
    world_b = tmp_path / "world_b"
    world_a.mkdir()
    world_b.mkdir()

    # 1. Open World A -> spawns daemon.
    sess_a = libmtk_gui.open_selector_session(
        world_dir=world_a,
        dimension="overworld",
        meshing_options={"region_chunks": 2},
        binary=fake_bin,
    )
    assert sess_a.was_reused is False
    pid_first = _host._HOST.host_pid()
    assert pid_first is not None

    # 2. Open World B -> reuses the EXACT same daemon PID!
    sess_b = libmtk_gui.open_selector_session(
        world_dir=world_b,
        dimension="the_nether",
        binary=fake_bin,
    )
    assert sess_b.was_reused is False
    assert _host._HOST.host_pid() == pid_first
    assert sess_a.window_id != sess_b.window_id

    # 3. Re-open World A -> deduplicated, returns reused=True, sends update_window(focus=True).
    sess_a_dup = libmtk_gui.open_selector_session(
        world_dir=world_a,
        dimension="the_end",
        binary=fake_bin,
    )
    assert sess_a_dup.was_reused is True
    assert sess_a_dup.window_id == sess_a.window_id
    assert _host._HOST.host_pid() == pid_first

    # Collect routed draft events independently.
    evts_a = []
    evts_b = []
    deadline = time.monotonic() + 8.0
    while time.monotonic() < deadline and (len(evts_a) < 2 or len(evts_b) < 1):
        evts_a.extend(sess_a.poll_events())
        evts_b.extend(sess_b.poll_events())
        time.sleep(0.02)
    assert len(evts_a) == 2
    assert evts_a[0]["dimension"] == "overworld"
    assert evts_a[1]["dimension"] == "the_end"
    assert evts_a[1]["min"] == (1, 61, 1)
    assert len(evts_b) == 1
    assert evts_b[0]["dimension"] == "the_nether"

    # 4. Soft fault in Window A only closes A; Window B remains alive & responsive!
    assert sess_a.send_status(busy=False, message="trigger_fault") is True
    fault_evts = []
    deadline = time.monotonic() + 5.0
    while time.monotonic() < deadline and not fault_evts:
        fault_evts.extend(sess_a.poll_events())
        time.sleep(0.02)
    assert len(fault_evts) == 1
    assert fault_evts[0]["type"] == "window_faulted"
    assert "simulated window panic" in fault_evts[0]["error"]
    assert sess_a.is_running() is False
    assert sess_b.is_running() is True

    assert sess_b.send_status(busy=False, message="still_alive") is True
    b_reply = []
    deadline = time.monotonic() + 5.0
    while time.monotonic() < deadline and not b_reply:
        b_reply.extend(sess_b.poll_events())
        time.sleep(0.02)
    assert len(b_reply) == 1
    assert b_reply[0]["type"] == "apply"
    assert b_reply[0]["dimension"] == "the_end"
    assert "diag-line-1499" in sess_b.recent_stderr()

    # 5. Closing the last window shuts down the daemon cleanly.
    sess_b.close()
    assert sess_b.is_running() is False
    assert _host._HOST.host_pid() is None


def test_hard_crash_auto_respawns_and_replays_recovery_snapshots(tmp_path):
    """Hard daemon exit (SIGSEGV-like) auto-respawns a fresh host and restores window snapshots."""
    crash_marker = tmp_path / "crashed_once.flag"
    fake_bin = _make_fake_host_script(
        tmp_path,
        f"""
        import json, os, sys, time
        import libmtk_py

        marker = {str(crash_marker)!r}
        ipc_url = sys.argv[3]
        with libmtk_py.unstable.testing.LocalIpcClient(ipc_url) as client:
            def send(obj):
                client.send(json.dumps(obj).encode("utf-8"))

            send({{"type": "host_ready", "pid": os.getpid()}})
            deadline = time.monotonic() + 15.0
            while time.monotonic() < deadline:
                for raw in client.poll():
                    cmd = json.loads(raw.decode("utf-8"))
                    if cmd["type"] == "open_window":
                        wid = cmd["window_id"]
                        send({{"type": "window_opened", "window_id": wid, "dedup_key": cmd["dedup_key"], "reused": False}})
                        snap = cmd["config"].get("recovery_snapshot")
                        if snap is None:
                            send({{
                                "type": "recovery_snapshot",
                                "window_id": wid,
                                "snapshot": {{"dimension": "the_nether", "camera_distance": 77.0}},
                            }})
                        else:
                            send({{
                                "type": "window_message",
                                "window_id": wid,
                                "payload": {{
                                    "type": "draft_updated",
                                    "revision": 99,
                                    "target_id": None,
                                    "dimension": snap["dimension"],
                                    "min": [0, 0, 0],
                                    "max": [7, 7, 7],
                                    "meshing_options": {{}},
                                    "anchor": {{}},
                                }},
                            }})
                    elif cmd["type"] == "window_message":
                        if not os.path.exists(marker):
                            open(marker, "w").close()
                            os._exit(139)
                    elif cmd["type"] == "shutdown":
                        sys.exit(0)
                time.sleep(0.01)
        """,
    )

    world = tmp_path / "world_recover"
    world.mkdir()
    sess = libmtk_gui.open_selector_session(world_dir=world, binary=fake_bin)
    old_pid = _host._HOST.host_pid()

    # Wait until the recovery snapshot has been received by the supervisor.
    deadline = time.monotonic() + 5.0
    while time.monotonic() < deadline and (
        sess._window is None or sess._window.recovery_snapshot is None
    ):
        sess.poll_events()
        time.sleep(0.02)
    assert sess._window is not None
    assert sess._window.recovery_snapshot == {"dimension": "the_nether", "camera_distance": 77.0}

    # Trigger hard crash in daemon.
    assert sess.send_status(busy=False, message="crash_now") is True

    recovered_evts = []
    deadline = time.monotonic() + 8.0
    while time.monotonic() < deadline and len(recovered_evts) < 2:
        recovered_evts.extend(sess.poll_events())
        time.sleep(0.02)

    assert _host._HOST.host_pid() is not None
    assert _host._HOST.host_pid() != old_pid
    assert any(e["type"] == "host_recovered" and e["exit_code"] == 139 for e in recovered_evts)
    assert any(e["type"] == "draft_updated" and e["dimension"] == "the_nether" for e in recovered_evts)
    assert sess.is_running() is True


def test_close_all_sessions_terminates_active_host(tmp_path):
    fake_bin = _make_fake_host_script(
        tmp_path,
        """
        import sys, time
        time.sleep(60)
        """,
    )
    session = libmtk_gui.open_selector_session(world_dir=tmp_path, binary=fake_bin)
    assert session.is_running() is True
    libmtk_gui.close_all_sessions()
    assert session.is_running() is False
    assert _host._HOST.host_pid() is None


def test_invalid_initial_selection_rejected(tmp_path):
    with pytest.raises(ValueError):
        libmtk_gui.SelectorSession(
            world_dir=tmp_path,
            initial_selection=[1, 2, 3],
        )
