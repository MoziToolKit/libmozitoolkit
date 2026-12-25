"""Host-agnostic single-process multi-window supervisor for `mtk-gui host`."""

from __future__ import annotations

import atexit
from collections import deque
import ctypes
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from typing import Any, Callable, Optional, Union

from ._version import __version__

_PathLike = Union[str, os.PathLike[str]]
_IpcServerFactory = Callable[[], Any]

_MAX_AUTO_RESTARTS = 2
_RESTART_WINDOW_S = 15.0


def _exe_name() -> str:
    return "mtk-gui.exe" if sys.platform == "win32" else "mtk-gui"


def _workspace_binary_candidates(exe: str) -> list[Path]:
    """Resolves cargo target binaries when imported directly from a source checkout."""
    pkg_dir = Path(__file__).resolve().parent
    parents = pkg_dir.parents
    if len(parents) >= 4:
        repo_root = parents[3]
        if (repo_root / "Cargo.toml").is_file() and (
            repo_root / "gui" / "mtk-gui" / "Cargo.toml"
        ).is_file():
            return [
                repo_root / "target" / "release" / exe,
                repo_root / "target" / "debug" / exe,
            ]
    return []


def _ensure_executable(path: Path) -> Path:
    """Ensures the resolved binary is executable on POSIX (self-heals stripped zip permissions)."""
    if os.name == "nt":
        return path
    if os.access(path, os.X_OK):
        return path
    try:
        mode = path.stat().st_mode
        os.chmod(path, mode | 0o755)
        if os.access(path, os.X_OK):
            return path
    except OSError:
        pass

    cache_dir = Path(tempfile.gettempdir()) / f"libmtk-gui-{__version__}"
    cache_dir.mkdir(parents=True, exist_ok=True)
    staged = cache_dir / path.name
    src_stat = path.stat()
    if (
        not staged.is_file()
        or staged.stat().st_size != src_stat.st_size
        or not os.access(staged, os.X_OK)
    ):
        tmp_path = cache_dir / f".{path.name}.{os.getpid()}.tmp"
        try:
            shutil.copy2(path, tmp_path)
            os.chmod(tmp_path, 0o755)
            os.replace(tmp_path, staged)
        finally:
            if tmp_path.exists():
                try:
                    tmp_path.unlink()
                except OSError:
                    pass
    return staged


def binary_path(override: Optional[_PathLike] = None) -> Optional[Path]:
    """Locates the `mtk-gui` native executable without mutating filesystem permissions.

    Search order:
    1. Explicit `override` path (if passed).
    2. Wheel-bundled binary inside `libmtk_gui/_bin/`.
    3. `MTK_GUI_BIN` environment variable (used by source-dev bootstrap / custom overrides).
    4. Workspace `target/{release,debug}/` when running directly from a source checkout.
    """
    exe = _exe_name()
    candidates: list[Path] = []
    if override is not None:
        candidates.append(Path(override))
    else:
        candidates.append(Path(__file__).resolve().parent / "_bin" / exe)
        env_bin = os.environ.get("MTK_GUI_BIN")
        if env_bin:
            candidates.append(Path(env_bin))
        candidates.extend(_workspace_binary_candidates(exe))

    for cand in candidates:
        if cand.is_file():
            return cand
    return None


def is_available(override: Optional[_PathLike] = None) -> bool:
    """Returns True when a launchable `mtk-gui` native executable is present."""
    return binary_path(override=override) is not None


def _create_default_ipc_server() -> Any:
    """Creates a native OS local IPC server (`ipc://...`) via `libmtk_py.LocalIpcServer`."""
    try:
        import libmtk_py
    except ImportError as exc:
        raise RuntimeError(
            "libmtk_py is required to host the OS local IPC channel for mtk-gui "
            "(or pass an explicit `ipc_server_factory`)."
        ) from exc
    return libmtk_py.LocalIpcServer(prefix="mtk-gui-host")


def _spawn_kwargs() -> dict[str, Any]:
    kwargs: dict[str, Any] = {
        "stdin": subprocess.DEVNULL,
        "stdout": subprocess.DEVNULL,
        "stderr": subprocess.PIPE,
    }
    if sys.platform == "win32":
        creationflags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
        if creationflags:
            kwargs["creationflags"] = creationflags
    return kwargs


def _allow_foreground_on_windows(pid: Optional[int]) -> None:
    if sys.platform != "win32" or not pid:
        return
    try:
        ctypes.windll.user32.AllowSetForegroundWindow(int(pid))
    except Exception:
        pass


class _LogicalWindow:
    """Host-side state record for one logical window multiplexed inside `mtk-gui host`."""

    __slots__ = (
        "window_id",
        "tool",
        "dedup_key",
        "config",
        "queue",
        "recovery_snapshot",
        "opened",
        "closed",
        "last_exit_code",
    )

    def __init__(
        self,
        *,
        window_id: str,
        tool: str,
        dedup_key: str,
        config: dict[str, Any],
    ) -> None:
        self.window_id = window_id
        self.tool = tool
        self.dedup_key = dedup_key
        self.config = dict(config)
        self.queue: deque[dict[str, Any]] = deque()
        self.recovery_snapshot: Optional[dict[str, Any]] = None
        self.opened = False
        self.closed = False
        self.last_exit_code: Optional[int] = None


class _GuiHostSupervisor:
    """Manages one shared `mtk-gui host` child process for this Python session.

    Provides:
    - Single-process multi-window multiplexing with zero-copy asset sharing across windows.
    - Deduplication & foreground activation when reopening an already-open document key.
    - Per-window soft fault isolation (a `window_faulted` event only closes that window).
    - Hard-crash detection with circuit-broken auto-respawn and `recovery_snapshot` replay.
    """

    def __init__(self) -> None:
        self._lock = threading.RLock()
        self._proc: Optional[subprocess.Popen[bytes]] = None
        self._ipc: Optional[Any] = None
        self._ipc_factory: Optional[_IpcServerFactory] = None
        self._binary_override: Optional[_PathLike] = None
        self._host_pid: Optional[int] = None
        self._last_exit_code: Optional[int] = None
        self._stderr_tail: deque[str] = deque(maxlen=128)
        self._stderr_lock = threading.Lock()
        self._next_window_seq = 1
        self._windows_by_id: dict[str, _LogicalWindow] = {}
        self._id_by_dedup_key: dict[str, str] = {}
        self._restart_timestamps: deque[float] = deque()
        self._recovery_dir: Optional[Path] = None

    def _ensure_recovery_dir(self) -> Optional[Path]:
        if self._recovery_dir is not None:
            return self._recovery_dir
        try:
            d = Path(tempfile.gettempdir()) / f"mtk-gui-recovery-{os.getpid()}"
            d.mkdir(parents=True, exist_ok=True)
            self._recovery_dir = d
            return d
        except OSError:
            return None

    def _persist_snapshot(self, window_id: str, snapshot: dict[str, Any]) -> None:
        rdir = self._ensure_recovery_dir()
        if rdir is None:
            return
        target = rdir / f"{window_id}.json"
        tmp = rdir / f".{window_id}.{threading.get_ident()}.tmp"
        try:
            tmp.write_text(json.dumps(snapshot), encoding="utf-8")
            os.replace(tmp, target)
        except OSError:
            try:
                if tmp.exists():
                    tmp.unlink()
            except OSError:
                pass

    def _delete_snapshot(self, window_id: str) -> None:
        if self._recovery_dir is None:
            return
        try:
            p = self._recovery_dir / f"{window_id}.json"
            if p.exists():
                p.unlink()
        except OSError:
            pass

    def _cleanup_recovery_dir(self) -> None:
        if self._recovery_dir is None:
            return
        try:
            shutil.rmtree(self._recovery_dir, ignore_errors=True)
        except Exception:
            pass
        self._recovery_dir = None

    def _drain_stderr(self, proc: subprocess.Popen[bytes]) -> None:
        if proc.stderr is None:
            return
        try:
            for raw in proc.stderr:
                line = raw.decode("utf-8", errors="replace").rstrip("\r\n")
                with self._stderr_lock:
                    self._stderr_tail.append(line)
        except OSError:
            pass
        finally:
            try:
                proc.stderr.close()
            except OSError:
                pass

    def _send_command(self, payload: dict[str, Any]) -> bool:
        ipc = self._ipc
        if ipc is None:
            return False
        try:
            return bool(ipc.send(json.dumps(payload).encode("utf-8")))
        except Exception:
            return False

    def _spawn_daemon_locked(
        self,
        *,
        binary: Optional[_PathLike],
        ipc_server_factory: Optional[_IpcServerFactory],
        clear_stderr: bool = True,
    ) -> None:
        raw_bin = binary_path(override=binary)
        if raw_bin is None:
            raise FileNotFoundError(
                "mtk-gui native binary not found. Install the matching libmtk_gui wheel, "
                "or in development mode build it with `cargo build-gui`."
            )
        bin_path = _ensure_executable(raw_bin)
        factory = ipc_server_factory or self._ipc_factory or _create_default_ipc_server
        self._ipc_factory = factory
        self._binary_override = binary

        ipc = factory()
        if clear_stderr:
            with self._stderr_lock:
                self._stderr_tail.clear()

        try:
            proc = subprocess.Popen(
                [str(bin_path), "host", "--control-ipc", str(ipc.url)],
                **_spawn_kwargs(),
            )
        except Exception:
            try:
                ipc.close()
            except Exception:
                pass
            raise

        self._ipc = ipc
        self._proc = proc
        self._host_pid = proc.pid
        self._last_exit_code = None

        threading.Thread(
            target=self._drain_stderr,
            args=(proc,),
            name="libmtk-gui-host-stderr",
            daemon=True,
        ).start()

    def _teardown_ipc_locked(self) -> None:
        ipc = self._ipc
        self._ipc = None
        if ipc is not None:
            try:
                ipc.close()
            except Exception:
                pass

    def _remove_window_locked(self, window_id: str) -> Optional[_LogicalWindow]:
        win = self._windows_by_id.pop(window_id, None)
        if win is not None:
            if win.dedup_key and self._id_by_dedup_key.get(win.dedup_key) == window_id:
                self._id_by_dedup_key.pop(win.dedup_key, None)
            self._delete_snapshot(window_id)
        return win

    def _handle_host_crash_locked(self, rc: int) -> None:
        self._last_exit_code = rc
        self._proc = None
        self._host_pid = None
        self._teardown_ipc_locked()

        live_windows = list(self._windows_by_id.values())
        if not live_windows:
            self._cleanup_recovery_dir()
            return

        now = time.monotonic()
        while self._restart_timestamps and (now - self._restart_timestamps[0]) > _RESTART_WINDOW_S:
            self._restart_timestamps.popleft()

        stderr_snapshot = self.recent_stderr()
        if len(self._restart_timestamps) >= _MAX_AUTO_RESTARTS:
            for win in live_windows:
                win.closed = True
                win.last_exit_code = rc
                win.queue.append(
                    {
                        "type": "window_faulted",
                        "error": f"mtk-gui host exited repeatedly (code {rc})",
                        "recovery_snapshot": win.recovery_snapshot,
                        "stderr": stderr_snapshot,
                    }
                )
                self._remove_window_locked(win.window_id)
            self._cleanup_recovery_dir()
            return

        self._restart_timestamps.append(now)
        try:
            self._spawn_daemon_locked(
                binary=self._binary_override,
                ipc_server_factory=self._ipc_factory,
                clear_stderr=False,
            )
        except Exception as exc:
            for win in live_windows:
                win.closed = True
                win.last_exit_code = rc
                win.queue.append(
                    {
                        "type": "window_faulted",
                        "error": f"mtk-gui host crashed (code {rc}) and failed to restart: {exc}",
                        "recovery_snapshot": win.recovery_snapshot,
                        "stderr": stderr_snapshot,
                    }
                )
                self._remove_window_locked(win.window_id)
            self._cleanup_recovery_dir()
            return

        for win in live_windows:
            replay_cfg = dict(win.config)
            if win.recovery_snapshot is not None:
                replay_cfg["recovery_snapshot"] = win.recovery_snapshot
            self._send_command(
                {
                    "type": "open_window",
                    "window_id": win.window_id,
                    "tool": win.tool,
                    "dedup_key": win.dedup_key,
                    "config": replay_cfg,
                }
            )
            win.queue.append(
                {
                    "type": "host_recovered",
                    "exit_code": rc,
                    "stderr": stderr_snapshot,
                }
            )

    def _pump_ipc_locked(self) -> None:
        ipc = self._ipc
        if ipc is not None:
            try:
                frames = ipc.poll()
            except Exception:
                frames = []
            for frame in frames:
                try:
                    msg = json.loads(frame.decode("utf-8"))
                except (UnicodeDecodeError, json.JSONDecodeError):
                    continue
                if not isinstance(msg, dict):
                    continue
                mtype = msg.get("type")
                if mtype == "host_ready":
                    pid = msg.get("pid")
                    if isinstance(pid, int):
                        self._host_pid = pid
                        _allow_foreground_on_windows(pid)
                elif mtype == "window_opened":
                    wid = msg.get("window_id")
                    if isinstance(wid, str) and wid in self._windows_by_id:
                        self._windows_by_id[wid].opened = True
                elif mtype == "window_message":
                    wid = msg.get("window_id")
                    payload = msg.get("payload")
                    if isinstance(wid, str) and isinstance(payload, dict):
                        win = self._windows_by_id.get(wid)
                        if win is not None:
                            win.queue.append(payload)
                elif mtype == "recovery_snapshot":
                    wid = msg.get("window_id")
                    snap = msg.get("snapshot")
                    if isinstance(wid, str) and isinstance(snap, dict):
                        win = self._windows_by_id.get(wid)
                        if win is not None:
                            win.recovery_snapshot = snap
                            self._persist_snapshot(wid, snap)
                elif mtype == "window_closed":
                    wid = msg.get("window_id")
                    if isinstance(wid, str):
                        win = self._remove_window_locked(wid)
                        if win is not None:
                            win.closed = True
                            win.last_exit_code = 0
                elif mtype == "window_faulted":
                    wid = msg.get("window_id")
                    if isinstance(wid, str):
                        win = self._remove_window_locked(wid)
                        if win is not None:
                            win.closed = True
                            snap = msg.get("recovery_snapshot")
                            if isinstance(snap, dict):
                                win.recovery_snapshot = snap
                            win.queue.append(
                                {
                                    "type": "window_faulted",
                                    "error": str(msg.get("error") or "window faulted"),
                                    "recovery_snapshot": win.recovery_snapshot,
                                }
                            )

        proc = self._proc
        if proc is not None:
            rc = proc.poll()
            if rc is not None:
                self._handle_host_crash_locked(rc)
        elif not self._windows_by_id and self._ipc is not None:
            self._teardown_ipc_locked()

    def open_or_reuse_window(
        self,
        *,
        tool: str,
        dedup_key: str,
        config: dict[str, Any],
        binary: Optional[_PathLike] = None,
        ipc_server_factory: Optional[_IpcServerFactory] = None,
    ) -> tuple[_LogicalWindow, bool]:
        with self._lock:
            self._pump_ipc_locked()

            full_key = f"{tool}:{dedup_key}" if dedup_key else ""
            if full_key:
                existing_id = self._id_by_dedup_key.get(full_key)
                if existing_id is not None:
                    win = self._windows_by_id.get(existing_id)
                    if win is not None and not win.closed and self._proc is not None:
                        win.config = dict(config)
                        _allow_foreground_on_windows(self._host_pid)
                        self._send_command(
                            {
                                "type": "update_window",
                                "window_id": existing_id,
                                "config": dict(config),
                                "focus": True,
                            }
                        )
                        return win, True

            if self._proc is None or self._proc.poll() is not None:
                self._teardown_ipc_locked()
                self._spawn_daemon_locked(
                    binary=binary,
                    ipc_server_factory=ipc_server_factory,
                )

            window_id = f"win-{self._next_window_seq}"
            self._next_window_seq += 1
            win = _LogicalWindow(
                window_id=window_id,
                tool=tool,
                dedup_key=full_key,
                config=config,
            )
            self._windows_by_id[window_id] = win
            if full_key:
                self._id_by_dedup_key[full_key] = window_id

            _allow_foreground_on_windows(self._host_pid)
            self._send_command(
                {
                    "type": "open_window",
                    "window_id": window_id,
                    "tool": tool,
                    "dedup_key": full_key,
                    "config": dict(config),
                }
            )
            return win, False

    def poll_window_frames(self, window_id: str) -> list[dict[str, Any]]:
        with self._lock:
            self._pump_ipc_locked()
            win = self._windows_by_id.get(window_id)
            if win is not None:
                out = list(win.queue)
                win.queue.clear()
                return out
            return []

    def send_window_message(self, window_id: str, payload: dict[str, Any]) -> bool:
        with self._lock:
            self._pump_ipc_locked()
            if window_id not in self._windows_by_id:
                return False
            return self._send_command(
                {
                    "type": "window_message",
                    "window_id": window_id,
                    "payload": payload,
                }
            )

    def focus_window(self, window_id: str) -> bool:
        with self._lock:
            self._pump_ipc_locked()
            if window_id not in self._windows_by_id:
                return False
            _allow_foreground_on_windows(self._host_pid)
            return self._send_command({"type": "focus_window", "window_id": window_id})

    def update_window(
        self, window_id: str, config: dict[str, Any], *, focus: bool = True
    ) -> bool:
        with self._lock:
            self._pump_ipc_locked()
            win = self._windows_by_id.get(window_id)
            if win is None:
                return False
            win.config = dict(config)
            if focus:
                _allow_foreground_on_windows(self._host_pid)
            return self._send_command(
                {
                    "type": "update_window",
                    "window_id": window_id,
                    "config": dict(config),
                    "focus": bool(focus),
                }
            )

    def close_window(self, window_id: str) -> None:
        with self._lock:
            win = self._remove_window_locked(window_id)
            if win is not None:
                win.closed = True
                if self._proc is not None and self._proc.poll() is None:
                    self._send_command({"type": "close_window", "window_id": window_id})
            if not self._windows_by_id and self._proc is not None:
                self._shutdown_daemon_locked()

    def is_window_running(self, window_id: str) -> bool:
        with self._lock:
            self._pump_ipc_locked()
            win = self._windows_by_id.get(window_id)
            return (
                win is not None
                and not win.closed
                and self._proc is not None
                and self._proc.poll() is None
            )

    def window_exit_code(self, window_id: str) -> Optional[int]:
        with self._lock:
            self._pump_ipc_locked()
            win = self._windows_by_id.get(window_id)
            if win is not None:
                return win.last_exit_code
            return self._last_exit_code

    def host_pid(self) -> Optional[int]:
        with self._lock:
            return self._host_pid

    def recent_stderr(self) -> str:
        with self._stderr_lock:
            return "\n".join(self._stderr_tail)

    def _shutdown_daemon_locked(self) -> None:
        proc = self._proc
        if proc is not None and proc.poll() is None:
            self._send_command({"type": "shutdown"})
            try:
                proc.wait(timeout=1.5)
            except subprocess.TimeoutExpired:
                try:
                    proc.terminate()
                except OSError:
                    pass
                try:
                    proc.wait(timeout=1.0)
                except subprocess.TimeoutExpired:
                    try:
                        proc.kill()
                    except OSError:
                        pass
            except OSError:
                pass
        if proc is not None:
            self._last_exit_code = proc.poll()
        self._proc = None
        self._host_pid = None
        self._teardown_ipc_locked()
        self._cleanup_recovery_dir()

    def close_all_sessions(self) -> None:
        with self._lock:
            for win in list(self._windows_by_id.values()):
                win.closed = True
            self._windows_by_id.clear()
            self._id_by_dedup_key.clear()
            self._shutdown_daemon_locked()


_HOST = _GuiHostSupervisor()


def close_all_sessions() -> None:
    """Closes all logical windows and terminates the shared `mtk-gui host` process."""
    _HOST.close_all_sessions()


atexit.register(close_all_sessions)
