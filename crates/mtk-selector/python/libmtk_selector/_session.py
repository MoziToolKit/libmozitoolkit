"""Host-agnostic launcher, OS process adapter, and zero-network local IPC for `mtk-selector`."""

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
from typing import Any, Optional, Sequence, Tuple, Union

from ._version import __version__

_PathLike = Union[str, os.PathLike[str]]
_Bounds3 = Tuple[int, int, int]
_SelectionInput = Union[Tuple[_Bounds3, _Bounds3], Sequence[int]]

_ACTIVE_SESSIONS: set["SelectorSession"] = set()
_SESSIONS_LOCK = threading.Lock()


def _exe_name() -> str:
    return "mtk-selector.exe" if sys.platform == "win32" else "mtk-selector"


def _workspace_binary_candidates(exe: str) -> list[Path]:
    """Resolves cargo target binaries when imported directly from a source checkout."""
    pkg_dir = Path(__file__).resolve().parent
    parents = pkg_dir.parents
    if len(parents) >= 4:
        repo_root = parents[3]
        if (repo_root / "Cargo.toml").is_file() and (
            repo_root / "crates" / "mtk-selector" / "Cargo.toml"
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

    cache_dir = Path(tempfile.gettempdir()) / f"libmtk-selector-{__version__}"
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
    """Locates the `mtk-selector` native executable without mutating filesystem permissions.

    Search order:
    1. Explicit `override` path (if passed).
    2. Wheel-bundled binary inside `libmtk_selector/_bin/`.
    3. `MTK_SELECTOR_BIN` environment variable (used by source-dev bootstrap / custom overrides).
    4. Workspace `target/{release,debug}/` when running directly from a source checkout.
    """
    exe = _exe_name()
    candidates: list[Path] = []
    if override is not None:
        candidates.append(Path(override))
    else:
        candidates.append(Path(__file__).resolve().parent / "_bin" / exe)
        env_bin = os.environ.get("MTK_SELECTOR_BIN")
        if env_bin:
            candidates.append(Path(env_bin))
        candidates.extend(_workspace_binary_candidates(exe))

    for cand in candidates:
        if cand.is_file():
            return cand
    return None


def is_available(override: Optional[_PathLike] = None) -> bool:
    """Returns True when a launchable `mtk-selector` native executable is present."""
    return binary_path(override=override) is not None


def _create_default_ipc_server() -> Any:
    """Creates a native OS local IPC server (`ipc://...`) via `libmtk_py.LocalIpcServer`."""
    try:
        import libmtk_py
    except ImportError as exc:
        raise RuntimeError(
            "libmtk_py is required to host the OS local IPC channel for mtk-selector "
            "(or pass an explicit `ipc_server` created via `libmtk_py.LocalIpcServer`)."
        ) from exc
    return libmtk_py.LocalIpcServer(prefix="mtk-selector")


def _normalize_initial_selection(
    selection: Optional[_SelectionInput],
) -> Optional[list[int]]:
    if selection is None:
        return None
    if len(selection) == 2 and isinstance(selection[0], (tuple, list)):
        a, b = selection[0], selection[1]
        if len(a) != 3 or len(b) != 3:
            raise ValueError(f"Expected 3D corner tuples for initial_selection, got {selection!r}")
        return [int(a[0]), int(a[1]), int(a[2]), int(b[0]), int(b[1]), int(b[2])]
    if len(selection) == 6:
        return [int(v) for v in selection]
    raise ValueError(
        "initial_selection must be ((min_x, min_y, min_z), (max_x, max_y, max_z)) "
        f"or a 6-int sequence, got {selection!r}"
    )


_DEFAULT_MESHING_OPTIONS: dict[str, Any] = {
    "weld_mode": "manifold",
    "region_chunks": 4,
    "enable_ao": True,
    "mesh_fluids": True,
    "origin_mode": "bottom_center",
    "origin_anchor": [0.0, 0.0, 0.0],
    "enable_ctm": True,
    "enable_animated_textures": True,
    "smooth_biome_blend": True,
    "enable_greedy_meshing": True,
}
_VALID_WELD_MODES = frozenset(("manifold", "per_vertex", "none"))
_VALID_REGION_CHUNKS = frozenset((0, 1, 2, 4, 8, 16))
_VALID_ORIGIN_MODES = frozenset(("bottom_center", "manual", "world_origin"))


def _normalize_vec3f(raw: Any) -> Optional[list[float]]:
    if isinstance(raw, (list, tuple)) and len(raw) == 3:
        try:
            vals = [float(raw[0]), float(raw[1]), float(raw[2])]
            if all(v == v and abs(v) != float("inf") for v in vals):
                return vals
        except (TypeError, ValueError):
            pass
    return None


def _normalize_origin_anchor(raw: Any) -> list[float]:
    return _normalize_vec3f(raw) or [0.0, 0.0, 0.0]


def _normalize_anchor_state(raw: Optional[dict[str, Any]]) -> dict[str, Any]:
    out: dict[str, Any] = {
        "locked_anchor": None,
        "editing": False,
        "preview_anchor": None,
        "snap_step": 1.0,
    }
    if not isinstance(raw, dict):
        return out
    if raw.get("locked_anchor") is not None:
        out["locked_anchor"] = _normalize_vec3f(raw.get("locked_anchor"))
    if "editing" in raw and raw["editing"] is not None:
        out["editing"] = bool(raw["editing"])
    if raw.get("preview_anchor") is not None:
        out["preview_anchor"] = _normalize_vec3f(raw.get("preview_anchor"))
    if "snap_step" in raw and raw["snap_step"] is not None:
        try:
            step = float(raw["snap_step"])
            if step == step and step >= 0.0 and abs(step) != float("inf"):
                out["snap_step"] = step
        except (TypeError, ValueError):
            pass
    return out


def _normalize_meshing_options(raw: Optional[dict[str, Any]]) -> dict[str, Any]:
    out = dict(_DEFAULT_MESHING_OPTIONS)
    out["origin_anchor"] = list(_DEFAULT_MESHING_OPTIONS["origin_anchor"])
    if not isinstance(raw, dict):
        return out
    if "weld_mode" in raw:
        wm = str(raw["weld_mode"]).strip()
        if wm in _VALID_WELD_MODES:
            out["weld_mode"] = wm
    if "region_chunks" in raw:
        try:
            rc = int(str(raw["region_chunks"]).strip())
            if rc in _VALID_REGION_CHUNKS:
                out["region_chunks"] = rc
        except (TypeError, ValueError):
            pass
    if "origin_mode" in raw:
        om = str(raw["origin_mode"]).strip().lower()
        if om in _VALID_ORIGIN_MODES:
            out["origin_mode"] = om
    if "origin_anchor" in raw and raw["origin_anchor"] is not None:
        out["origin_anchor"] = _normalize_origin_anchor(raw["origin_anchor"])
    for key in (
        "enable_ao",
        "mesh_fluids",
        "enable_ctm",
        "enable_animated_textures",
        "smooth_biome_blend",
        "enable_greedy_meshing",
    ):
        if key in raw and raw[key] is not None:
            out[key] = bool(raw[key])
    return out


def _normalize_target(raw: dict[str, Any]) -> dict[str, Any]:
    item = dict(raw)
    if "meshing_options" in item:
        item["meshing_options"] = _normalize_meshing_options(item["meshing_options"])
    if "anchor" in item:
        item["anchor"] = _normalize_anchor_state(item["anchor"])
    else:
        item["anchor"] = _normalize_anchor_state(None)
    return item


def _normalize_event(raw: dict[str, Any]) -> Optional[dict[str, Any]]:
    mtype = raw.get("type")
    if mtype == "draft_updated":
        dim = str(raw.get("dimension") or "overworld")
        raw_tid = raw.get("target_id")
        target_id = str(raw_tid) if isinstance(raw_tid, str) and raw_tid else None
        mn = raw.get("min")
        mx = raw.get("max")
        min_t = (
            (int(mn[0]), int(mn[1]), int(mn[2]))
            if isinstance(mn, list) and len(mn) == 3
            else None
        )
        max_t = (
            (int(mx[0]), int(mx[1]), int(mx[2]))
            if isinstance(mx, list) and len(mx) == 3
            else None
        )
        return {
            "type": "draft_updated",
            "revision": int(raw.get("revision") or 0),
            "target_id": target_id,
            "dimension": dim,
            "min": min_t,
            "max": max_t,
            "meshing_options": _normalize_meshing_options(raw.get("meshing_options")),
            "anchor": _normalize_anchor_state(raw.get("anchor")),
        }
    if mtype == "target_selected":
        raw_tid = raw.get("target_id")
        target_id = str(raw_tid) if isinstance(raw_tid, str) and raw_tid else None
        return {
            "type": "target_selected",
            "target_id": target_id,
        }
    if mtype == "commit_anchor":
        raw_tid = raw.get("target_id")
        target_id = str(raw_tid) if isinstance(raw_tid, str) and raw_tid else None
        anchor_mc = _normalize_vec3f(raw.get("anchor_mc"))
        if target_id is None or anchor_mc is None:
            return None
        return {
            "type": "commit_anchor",
            "target_id": target_id,
            "anchor_mc": (anchor_mc[0], anchor_mc[1], anchor_mc[2]),
            "compensate_in_place": bool(raw.get("compensate_in_place", True)),
        }
    if mtype in ("apply", "apply_and_close"):
        dim = str(raw.get("dimension") or "overworld")
        mn = raw.get("min")
        mx = raw.get("max")
        if not (isinstance(mn, list) and len(mn) == 3 and isinstance(mx, list) and len(mx) == 3):
            return None
        raw_tid = raw.get("target_id")
        target_id = str(raw_tid) if isinstance(raw_tid, str) and raw_tid else None
        return {
            "type": mtype,
            "close_after": mtype == "apply_and_close",
            "target_id": target_id,
            "dimension": dim,
            "min": (int(mn[0]), int(mn[1]), int(mn[2])),
            "max": (int(mx[0]), int(mx[1]), int(mx[2])),
            "meshing_options": _normalize_meshing_options(raw.get("meshing_options")),
        }
    if mtype == "cancel":
        return {"type": "cancel", "close_after": True}
    return None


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


class SelectorSession:
    """Manages one live `mtk-selector` native process and its zero-network OS local IPC channel.

    Host-agnostic by design: callers pump events on their own UI/main thread via
    `poll_events()` and push state updates back via `send_state_sync()` / `send_status()`.
    """

    def __init__(
        self,
        *,
        world_dir: _PathLike,
        cache_path: Optional[_PathLike] = None,
        skin_cache_dir: Optional[_PathLike] = None,
        dimension: Optional[str] = None,
        initial_selection: Optional[_SelectionInput] = None,
        window_title: Optional[str] = None,
        translation_file: Optional[_PathLike] = None,
        ui_scale: float = 1.0,
        theme: Optional[dict[str, Any]] = None,
        meshing_options: Optional[dict[str, Any]] = None,
        targets: Optional[Sequence[dict[str, Any]]] = None,
        active_target_id: Optional[str] = None,
        ipc_server: Optional[Any] = None,
        binary: Optional[_PathLike] = None,
    ) -> None:
        self.world_dir = Path(world_dir).resolve()
        self.cache_path = Path(cache_path).resolve() if cache_path else None
        self.skin_cache_dir = Path(skin_cache_dir).resolve() if skin_cache_dir else None
        self.dimension = dimension
        self.initial_selection = _normalize_initial_selection(initial_selection)
        self.window_title = window_title
        self.translation_file = Path(translation_file).resolve() if translation_file else None
        self.ui_scale = float(ui_scale) if ui_scale and float(ui_scale) > 0.25 else 1.0
        self.theme = dict(theme) if theme is not None else None
        self.meshing_options = _normalize_meshing_options(meshing_options)
        self.targets = [_normalize_target(t) for t in targets] if targets else []
        self.active_target_id = str(active_target_id) if active_target_id else None
        self._ipc_server_override = ipc_server
        self._binary_override = binary

        self._stderr_tail: "deque[str]" = deque(maxlen=64)
        self._stderr_lock = threading.Lock()
        self._ipc: Optional[Any] = None
        self._proc: Optional[subprocess.Popen[bytes]] = None
        self._binary_resolved: Optional[Path] = None
        self._closed = False

    def start(self) -> "SelectorSession":
        """Starts the native OS local IPC server and spawns `mtk-selector --session-stdin`."""
        if self._proc is not None:
            return self

        raw_bin = binary_path(override=self._binary_override)
        if raw_bin is None:
            raise FileNotFoundError(
                "mtk-selector native binary not found. Install the matching libmtk_selector wheel, "
                "or in development mode build it with `cargo build-selector`."
            )
        bin_path = _ensure_executable(raw_bin)
        self._binary_resolved = bin_path

        ipc = (
            self._ipc_server_override
            if self._ipc_server_override is not None
            else _create_default_ipc_server()
        )
        self._ipc = ipc

        payload: dict[str, Any] = {
            "world_dir": str(self.world_dir),
            "cache_path": str(self.cache_path) if self.cache_path else None,
            "skin_cache_dir": str(self.skin_cache_dir) if self.skin_cache_dir else None,
            "dimension": self.dimension,
            "initial_selection": self.initial_selection,
            "ipc_url": str(ipc.url),
            "window_title": self.window_title,
            "translation_file": str(self.translation_file) if self.translation_file else None,
            "ui_scale": self.ui_scale,
            "theme": self.theme,
            "meshing_options": self.meshing_options,
            "targets": self.targets,
            "active_target_id": self.active_target_id,
        }

        try:
            proc = subprocess.Popen([str(bin_path), "--session-stdin"], **_spawn_kwargs())
            self._proc = proc
        except Exception:
            self.close()
            raise

        with _SESSIONS_LOCK:
            _ACTIVE_SESSIONS.add(self)

        threading.Thread(
            target=self._drain_stderr,
            name="libmtk-selector-stderr",
            daemon=True,
        ).start()

        assert self._proc.stdin is not None
        try:
            self._proc.stdin.write(json.dumps(payload).encode("utf-8"))
            self._proc.stdin.flush()
        except OSError:
            pass
        finally:
            try:
                self._proc.stdin.close()
            except OSError:
                pass

        return self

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

    def poll_events(self) -> list[dict[str, Any]]:
        """Drains all pending IPC control events without blocking."""
        ipc = self._ipc
        if ipc is None or self._closed:
            return []
        events: list[dict[str, Any]] = []
        for frame in ipc.poll():
            try:
                parsed = json.loads(frame.decode("utf-8"))
            except (UnicodeDecodeError, json.JSONDecodeError):
                continue
            if isinstance(parsed, dict):
                event = _normalize_event(parsed)
                if event is not None:
                    events.append(event)
        return events

    def send_status(self, *, busy: bool, message: str) -> bool:
        """Sends a `sync_status` feedback line back to the running `mtk-selector` HUD."""
        return self._send_host_message(
            {
                "type": "sync_status",
                "busy": bool(busy),
                "message": str(message),
            }
        )

    def send_state_sync(
        self,
        targets: Sequence[dict[str, Any]],
        *,
        revision: int = 0,
        active_target_id: Optional[str] = None,
    ) -> bool:
        """Pushes an authoritative host state snapshot (targets, meshing options, draft bounds, anchor)."""
        return self._send_host_message(
            {
                "type": "state_sync",
                "revision": int(revision),
                "targets": [_normalize_target(t) for t in targets],
                "active_target_id": str(active_target_id) if active_target_id else None,
            }
        )

    def send_close(self) -> bool:
        """Requests the running `mtk-selector` window to exit gracefully."""
        return self._send_host_message({"type": "close"})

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
        """Closes the local IPC server and terminates the `mtk-selector` child process if running."""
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

    def __enter__(self) -> "SelectorSession":
        return self.start()

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.close()


def open_session(
    *,
    world_dir: _PathLike,
    cache_path: Optional[_PathLike] = None,
    skin_cache_dir: Optional[_PathLike] = None,
    dimension: Optional[str] = None,
    initial_selection: Optional[_SelectionInput] = None,
    window_title: Optional[str] = None,
    translation_file: Optional[_PathLike] = None,
    ui_scale: float = 1.0,
    theme: Optional[dict[str, Any]] = None,
    meshing_options: Optional[dict[str, Any]] = None,
    targets: Optional[Sequence[dict[str, Any]]] = None,
    active_target_id: Optional[str] = None,
    ipc_server: Optional[Any] = None,
    binary: Optional[_PathLike] = None,
) -> SelectorSession:
    """Starts a new `mtk-selector` session and returns its live `SelectorSession` handle."""
    session = SelectorSession(
        world_dir=world_dir,
        cache_path=cache_path,
        skin_cache_dir=skin_cache_dir,
        dimension=dimension,
        initial_selection=initial_selection,
        window_title=window_title,
        translation_file=translation_file,
        ui_scale=ui_scale,
        theme=theme,
        meshing_options=meshing_options,
        targets=targets,
        active_target_id=active_target_id,
        ipc_server=ipc_server,
        binary=binary,
    )
    return session.start()


def close_all_sessions() -> None:
    """Closes all active `mtk-selector` child processes started in this Python process."""
    with _SESSIONS_LOCK:
        sessions = list(_ACTIVE_SESSIONS)
    for session in sessions:
        session.close()


atexit.register(close_all_sessions)
