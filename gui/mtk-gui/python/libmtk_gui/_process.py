"""Host-agnostic process launcher, binary discovery, and local IPC base for `mtk-gui`."""

from __future__ import annotations

import atexit
from collections import deque
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import threading
from typing import Any, Optional, Union

from ._version import __version__

_PathLike = Union[str, os.PathLike[str]]

_ACTIVE_SESSIONS: set["GuiProcessSession"] = set()
_SESSIONS_LOCK = threading.Lock()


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


def _create_default_ipc_server(prefix: str) -> Any:
    """Creates a native OS local IPC server (`ipc://...`) via `libmtk_py.LocalIpcServer`."""
    try:
        import libmtk_py
    except ImportError as exc:
        raise RuntimeError(
            "libmtk_py is required to host the OS local IPC channel for mtk-gui "
            "(or pass an explicit `ipc_server` created via `libmtk_py.LocalIpcServer`)."
        ) from exc
    return libmtk_py.LocalIpcServer(prefix=prefix)


def _spawn_kwargs() -> dict[str, Any]:
    kwargs: dict[str, Any] = {
        "stdin": subprocess.PIPE,
        "stdout": subprocess.DEVNULL,
        "stderr": subprocess.PIPE,
    }
    if sys.platform == "win32":
        creationflags = getattr(subprocess, "CREATE_NO_WINDOW", 0)
        if creationflags:
            kwargs["creationflags"] = creationflags
    return kwargs


class GuiProcessSession:
    """Base lifecycle and zero-network local IPC session for one `mtk-gui <subcommand>` child process."""

    def __init__(
        self,
        *,
        subcommand: str,
        ipc_prefix: str = "mtk-gui",
        ipc_server: Optional[Any] = None,
        binary: Optional[_PathLike] = None,
    ) -> None:
        self._subcommand = subcommand
        self._ipc_prefix = ipc_prefix
        self._ipc_server_override = ipc_server
        self._binary_override = binary
        self._stderr_tail: "deque[str]" = deque(maxlen=64)
        self._stderr_lock = threading.Lock()
        self._ipc: Optional[Any] = None
        self._proc: Optional[subprocess.Popen[bytes]] = None
        self._binary_resolved: Optional[Path] = None
        self._closed = False

    def _start_process(self, payload: dict[str, Any]) -> None:
        if self._proc is not None:
            return

        raw_bin = binary_path(override=self._binary_override)
        if raw_bin is None:
            raise FileNotFoundError(
                "mtk-gui native binary not found. Install the matching libmtk_gui wheel, "
                "or in development mode build it with `cargo build-gui`."
            )
        bin_path = _ensure_executable(raw_bin)
        self._binary_resolved = bin_path

        ipc = (
            self._ipc_server_override
            if self._ipc_server_override is not None
            else _create_default_ipc_server(self._ipc_prefix)
        )
        self._ipc = ipc

        full_payload = dict(payload)
        full_payload["ipc_url"] = str(ipc.url)

        try:
            proc = subprocess.Popen(
                [str(bin_path), self._subcommand, "--session-stdin"],
                **_spawn_kwargs(),
            )
            self._proc = proc
        except Exception:
            self.close()
            raise

        with _SESSIONS_LOCK:
            _ACTIVE_SESSIONS.add(self)

        threading.Thread(
            target=self._drain_stderr,
            name=f"libmtk-gui-{self._subcommand}-stderr",
            daemon=True,
        ).start()

        assert self._proc.stdin is not None
        try:
            self._proc.stdin.write(json.dumps(full_payload).encode("utf-8"))
            self._proc.stdin.flush()
        except OSError:
            pass
        finally:
            try:
                self._proc.stdin.close()
            except OSError:
                pass

    def _drain_stderr(self) -> None:
        proc = self._proc
        if proc is None or proc.stderr is None:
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

    def _poll_raw_frames(self) -> list[dict[str, Any]]:
        ipc = self._ipc
        if ipc is None or self._closed:
            return []
        out: list[dict[str, Any]] = []
        for frame in ipc.poll():
            try:
                parsed = json.loads(frame.decode("utf-8"))
            except (UnicodeDecodeError, json.JSONDecodeError):
                continue
            if isinstance(parsed, dict):
                out.append(parsed)
        return out

    def _send_host_message(self, payload: dict[str, Any]) -> bool:
        ipc = self._ipc
        if ipc is None or self._closed:
            return False
        try:
            data = json.dumps(payload).encode("utf-8")
            return bool(ipc.send(data))
        except Exception:
            return False

    def is_running(self) -> bool:
        """Returns True while the session is open and the child process is still alive."""
        return not self._closed and self._proc is not None and self._proc.poll() is None

    def exit_code(self) -> Optional[int]:
        """Returns the child process exit code if exited, or None while running."""
        if self._proc is None:
            return None
        return self._proc.poll()

    def recent_stderr(self) -> str:
        """Returns the last captured stderr lines from the native process for diagnostics."""
        with self._stderr_lock:
            return "\n".join(self._stderr_tail)

    def close(self) -> None:
        """Closes the local IPC server and terminates the `mtk-gui` child process if running."""
        if self._closed:
            return
        self._closed = True

        ipc = self._ipc
        self._ipc = None
        if ipc is not None:
            try:
                ipc.close()
            except Exception:
                pass

        proc = self._proc
        if proc is not None and proc.poll() is None:
            try:
                proc.terminate()
            except OSError:
                pass
            try:
                proc.wait(timeout=1.5)
            except subprocess.TimeoutExpired:
                try:
                    proc.kill()
                except OSError:
                    pass
            except OSError:
                pass

        with _SESSIONS_LOCK:
            _ACTIVE_SESSIONS.discard(self)


def close_all_sessions() -> None:
    """Closes all active `mtk-gui` child processes started in this Python process."""
    with _SESSIONS_LOCK:
        sessions = list(_ACTIVE_SESSIONS)
    for session in sessions:
        session.close()


atexit.register(close_all_sessions)
