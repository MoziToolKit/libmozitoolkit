"""Unit and real-process IPC tests for the `libmtk_selector` Python wrapper."""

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

import libmtk_selector  # noqa: E402


def _make_fake_selector_script(tmp_path: Path, body: str, *, executable: bool = True) -> Path:
    """Creates a real executable child process that speaks the `mtk-selector` IPC protocol."""
    if sys.platform == "win32":
        py_path = tmp_path / "fake_selector_impl.py"
        py_path.write_text(textwrap.dedent(body), encoding="utf-8")
        cmd_path = tmp_path / "mtk-selector.cmd"
        cmd_path.write_text(f'@"{sys.executable}" "{py_path}" %*\r\n', encoding="utf-8")
        return cmd_path

    script = tmp_path / "mtk-selector"
    script.write_text(f"#!{sys.executable}\n" + textwrap.dedent(body), encoding="utf-8")
    os.chmod(script, 0o755 if executable else 0o644)
    return script


def test_public_api_surface_is_minimal_and_consistent():
    public = sorted(n for n in dir(libmtk_selector) if not n.startswith("_"))
    assert public == [
        "SelectorSession",
        "api_version",
        "binary_path",
        "close_all_sessions",
        "is_available",
        "open_session",
        "version",
    ]
    assert isinstance(libmtk_selector.api_version(), int)
    assert libmtk_selector.api_version() >= 1
    assert libmtk_selector.version() == libmtk_selector.__version__
    assert len(libmtk_selector.version()) > 0


def test_binary_path_override_and_env(tmp_path, monkeypatch):
    fake_bin = tmp_path / ("mtk-selector.exe" if sys.platform == "win32" else "mtk-selector")
    fake_bin.write_bytes(b"stub")

    assert libmtk_selector.binary_path(override=fake_bin) == fake_bin
    assert libmtk_selector.is_available(override=fake_bin) is True
    assert libmtk_selector.binary_path(override=tmp_path / "missing") is None
    assert libmtk_selector.is_available(override=tmp_path / "missing") is False

    monkeypatch.setenv("MTK_SELECTOR_BIN", str(fake_bin))
    # Only checks MTK_SELECTOR_BIN if wheel `_bin/` does not exist (source checkout).
    resolved = libmtk_selector.binary_path()
    assert resolved is not None
    assert resolved.is_file()


def test_real_process_ipc_roundtrip_and_stderr_drain(tmp_path):
    """Spawns a real child process over loopback TCP JSONL and verifies bidirectional IPC + stderr."""
    # Emit >128 KB to stderr (larger than default 64 KB OS pipe buffer) to guarantee
    # `_drain_stderr` prevents child deadlock while preserving tail diagnostics.
    fake_bin = _make_fake_selector_script(
        tmp_path,
        """
        import json, socket, sys, time

        assert "--session-stdin" in sys.argv
        cfg = json.loads(sys.stdin.read())
        assert cfg["dimension"] == "nether"
        assert cfg["initial_selection"] == [1, 2, 3, 10, 20, 30]
        assert cfg["translation_file"].endswith("zh_HANS.json")
        assert abs(cfg["ui_scale"] - 1.25) < 1e-6
        assert cfg["theme"]["is_dark"] is True
        assert cfg["skin_cache_dir"] is not None
        assert cfg["meshing_options"]["region_chunks"] == 2
        assert cfg["meshing_options"]["enable_ctm"] is False
        assert cfg["targets"] == [
            {
                "id": "uuid-1",
                "name": "Castle",
                "dimension": "nether",
                "min": [1, 2, 3],
                "max": [10, 20, 30],
                "meshing_options": {
                    "weld_mode": "per_vertex",
                    "region_chunks": 8,
                    "enable_ao": False,
                    "mesh_fluids": True,
                    "origin_mode": "bottom_center",
                    "origin_anchor": [0.0, 0.0, 0.0],
                    "enable_ctm": True,
                    "enable_animated_textures": True,
                    "smooth_biome_blend": True,
                    "enable_greedy_meshing": True,
                },
            }
        ]
        assert cfg["active_target_id"] == "uuid-1"

        # Flood stderr beyond typical 64 KiB pipe buffer
        for i in range(2000):
            sys.stderr.write(f"diag-line-{i:04d} " + ("x" * 64) + "\\n")
        sys.stderr.flush()

        host, port_str = cfg["ipc_addr"].split(":")
        with socket.create_connection((host, int(port_str)), timeout=5.0) as sock:
            sock.sendall((json.dumps({
                "type": "apply",
                "target_id": "uuid-1",
                "dimension": "nether",
                "min": [1, 2, 3],
                "max": [11, 22, 33],
                "meshing_options": {
                    "weld_mode": "per_vertex",
                    "region_chunks": 8,
                    "enable_ao": False,
                    "mesh_fluids": False,
                    "origin_mode": "manual",
                    "origin_anchor": [12.5, 64.0, -8.0],
                    "enable_ctm": False,
                    "enable_animated_textures": False,
                    "smooth_biome_blend": False,
                    "enable_greedy_meshing": False,
                },
            }) + "\\n").encode("utf-8"))

            with sock.makefile("r", encoding="utf-8") as reader:
                status_line = reader.readline()
                status = json.loads(status_line)
                assert status["type"] == "sync_status"
                assert status["busy"] is False
                assert status["message"] == "Synced OK"

                targets_line = reader.readline()
                tmsg = json.loads(targets_line)
                assert tmsg["type"] == "targets_updated"
                assert tmsg["active_target_id"] == "uuid-2"
                assert len(tmsg["targets"]) == 1

            sock.sendall((json.dumps({
                "type": "apply_and_close",
                "target_id": None,
                "dimension": "the_end",
                "min": [-5, 0, -5],
                "max": [5, 64, 5],
                "meshing_options": {
                    "weld_mode": "manifold",
                    "region_chunks": 0,
                },
            }) + "\\n").encode("utf-8"))
        """,
        executable=False,  # Also exercises POSIX +x self-healing!
    )

    if os.name != "nt":
        assert not (fake_bin.stat().st_mode & stat.S_IXUSR)

    tr_file = tmp_path / "zh_HANS.json"
    tr_file.write_text('{"top.spawn": "出生点"}', encoding="utf-8")

    session = libmtk_selector.open_session(
        world_dir=tmp_path,
        cache_path=tmp_path / "assets.mtkcache",
        skin_cache_dir=tmp_path / "skins",
        dimension="nether",
        initial_selection=((1, 2, 3), (10, 20, 30)),
        window_title="Test Selector",
        translation_file=tr_file,
        ui_scale=1.25,
        theme={"is_dark": True},
        meshing_options={"region_chunks": "2", "enable_ctm": False},
        targets=[
            {
                "id": "uuid-1",
                "name": "Castle",
                "dimension": "nether",
                "min": [1, 2, 3],
                "max": [10, 20, 30],
                "meshing_options": {
                    "weld_mode": "per_vertex",
                    "region_chunks": "8",
                    "enable_ao": False,
                },
            }
        ],
        active_target_id="uuid-1",
        binary=fake_bin,
    )
    try:
        # Wait for first `apply` event
        first_events = []
        deadline = time.monotonic() + 10.0
        while time.monotonic() < deadline and not first_events:
            first_events = session.poll_events()
            if not first_events:
                time.sleep(0.02)

        assert len(first_events) == 1
        assert first_events[0] == {
            "type": "apply",
            "close_after": False,
            "target_id": "uuid-1",
            "dimension": "nether",
            "min": (1, 2, 3),
            "max": (11, 22, 33),
            "meshing_options": {
                "weld_mode": "per_vertex",
                "region_chunks": 8,
                "enable_ao": False,
                "mesh_fluids": False,
                "origin_mode": "manual",
                "origin_anchor": [12.5, 64.0, -8.0],
                "enable_ctm": False,
                "enable_animated_textures": False,
                "smooth_biome_blend": False,
                "enable_greedy_meshing": False,
            },
        }

        assert session.send_status(busy=False, message="Synced OK") is True
        assert (
            session.send_targets(
                [
                    {
                        "id": "uuid-2",
                        "name": "New_Castle",
                        "dimension": "nether",
                        "min": [1, 2, 3],
                        "max": [11, 22, 33],
                    }
                ],
                active_target_id="uuid-2",
            )
            is True
        )

        # Wait for `apply_and_close`
        second_events = []
        deadline = time.monotonic() + 10.0
        while time.monotonic() < deadline and not second_events:
            second_events = session.poll_events()
            if not second_events:
                time.sleep(0.02)

        assert len(second_events) == 1
        assert second_events[0] == {
            "type": "apply_and_close",
            "close_after": True,
            "target_id": None,
            "dimension": "the_end",
            "min": (-5, 0, -5),
            "max": (5, 64, 5),
            "meshing_options": {
                "weld_mode": "manifold",
                "region_chunks": 0,
                "enable_ao": True,
                "mesh_fluids": True,
                "origin_mode": "bottom_center",
                "origin_anchor": [0.0, 0.0, 0.0],
                "enable_ctm": True,
                "enable_animated_textures": True,
                "smooth_biome_blend": True,
                "enable_greedy_meshing": True,
            },
        }

        # Wait for clean process exit
        deadline = time.monotonic() + 5.0
        while time.monotonic() < deadline and session.exit_code() is None:
            time.sleep(0.02)
        assert session.exit_code() == 0
        assert "diag-line-1999" in session.recent_stderr()
    finally:
        session.close()


def test_close_all_sessions_terminates_active_children(tmp_path):
    fake_bin = _make_fake_selector_script(
        tmp_path,
        """
        import sys, time
        _ = sys.stdin.read()
        time.sleep(60)
        """,
    )
    session = libmtk_selector.open_session(world_dir=tmp_path, binary=fake_bin)
    assert session.is_running() is True
    libmtk_selector.close_all_sessions()
    assert session.is_running() is False
    assert session.exit_code() is not None


def test_invalid_initial_selection_rejected(tmp_path):
    with pytest.raises(ValueError):
        libmtk_selector.SelectorSession(
            world_dir=tmp_path,
            initial_selection=[1, 2, 3],
        )
