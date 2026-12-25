"""Host-agnostic logical window handle for `mtk-gui selector` inside `mtk-gui host`."""

from __future__ import annotations

from pathlib import Path
from typing import Any, Optional, Sequence, Tuple, Union

from ._host import _HOST, _IpcServerFactory, _LogicalWindow, _PathLike

_Bounds3 = Tuple[int, int, int]
_SelectionInput = Union[Tuple[_Bounds3, _Bounds3], Sequence[int]]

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
    if mtype == "window_faulted":
        return {
            "type": "window_faulted",
            "error": str(raw.get("error") or "window faulted"),
            "recovery_snapshot": raw.get("recovery_snapshot"),
            "stderr": str(raw.get("stderr") or ""),
        }
    if mtype == "host_recovered":
        return {
            "type": "host_recovered",
            "exit_code": raw.get("exit_code"),
            "stderr": str(raw.get("stderr") or ""),
        }
    return None


class SelectorSession:
    """Handle to one logical 3D Selector window hosted inside the shared `mtk-gui host` process."""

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
        ipc_server_factory: Optional[_IpcServerFactory] = None,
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
        self._ipc_server_factory = ipc_server_factory
        self._binary_override = binary
        self._window: Optional[_LogicalWindow] = None
        self._was_reused = False
        self._closed = False

    def _build_payload(self) -> dict[str, Any]:
        return {
            "world_dir": str(self.world_dir),
            "cache_path": str(self.cache_path) if self.cache_path else None,
            "skin_cache_dir": str(self.skin_cache_dir) if self.skin_cache_dir else None,
            "dimension": self.dimension,
            "initial_selection": self.initial_selection,
            "window_title": self.window_title,
            "translation_file": str(self.translation_file) if self.translation_file else None,
            "ui_scale": self.ui_scale,
            "theme": self.theme,
            "meshing_options": self.meshing_options,
            "targets": self.targets,
            "active_target_id": self.active_target_id,
        }

    @property
    def was_reused(self) -> bool:
        """True if `start()` raised and updated an already-open window for the same `world_dir`."""
        return self._was_reused

    @property
    def window_id(self) -> Optional[str]:
        return self._window.window_id if self._window is not None else None

    def start(self) -> "SelectorSession":
        """Opens (or focuses and hot-updates) a selector window inside the shared `mtk-gui host`."""
        if self._window is not None:
            return self
        win, reused = _HOST.open_or_reuse_window(
            tool="selector",
            dedup_key=str(self.world_dir),
            config=self._build_payload(),
            binary=self._binary_override,
            ipc_server_factory=self._ipc_server_factory,
        )
        self._window = win
        self._was_reused = reused
        self._closed = False
        return self

    def focus(self) -> bool:
        """Raises this selector window to the foreground."""
        if self._window is None or self._closed:
            return False
        return _HOST.focus_window(self._window.window_id)

    def update_session(
        self,
        *,
        cache_path: Optional[_PathLike] = None,
        skin_cache_dir: Optional[_PathLike] = None,
        dimension: Optional[str] = None,
        initial_selection: Optional[_SelectionInput] = None,
        window_title: Optional[str] = None,
        translation_file: Optional[_PathLike] = None,
        ui_scale: Optional[float] = None,
        theme: Optional[dict[str, Any]] = None,
        meshing_options: Optional[dict[str, Any]] = None,
        targets: Optional[Sequence[dict[str, Any]]] = None,
        active_target_id: Optional[str] = None,
        focus: bool = True,
    ) -> bool:
        """Hot-updates parameters/assets in-place on the live selector window."""
        if cache_path is not None:
            self.cache_path = Path(cache_path).resolve()
        if skin_cache_dir is not None:
            self.skin_cache_dir = Path(skin_cache_dir).resolve()
        if dimension is not None:
            self.dimension = dimension
        if initial_selection is not None:
            self.initial_selection = _normalize_initial_selection(initial_selection)
        if window_title is not None:
            self.window_title = window_title
        if translation_file is not None:
            self.translation_file = Path(translation_file).resolve()
        if ui_scale is not None and float(ui_scale) > 0.25:
            self.ui_scale = float(ui_scale)
        if theme is not None:
            self.theme = dict(theme)
        if meshing_options is not None:
            self.meshing_options = _normalize_meshing_options(meshing_options)
        if targets is not None:
            self.targets = [_normalize_target(t) for t in targets]
        self.active_target_id = str(active_target_id) if active_target_id else None

        if self._window is None or self._closed:
            return False
        return _HOST.update_window(
            self._window.window_id,
            self._build_payload(),
            focus=focus,
        )

    def poll_events(self) -> list[dict[str, Any]]:
        """Drains all pending control events for this logical selector window without blocking."""
        if self._window is None:
            return []
        events: list[dict[str, Any]] = []
        raw_frames = _HOST.poll_window_frames(self._window.window_id)
        if not raw_frames and self._window.queue:
            # Drain terminal fault/recovery events attached right as the window was removed.
            while self._window.queue:
                raw_frames.append(self._window.queue.popleft())
        for parsed in raw_frames:
            event = _normalize_event(parsed)
            if event is not None:
                events.append(event)
        return events

    def send_status(self, *, busy: bool, message: str) -> bool:
        """Sends a `sync_status` feedback line back to the running selector HUD."""
        if self._window is None or self._closed:
            return False
        return _HOST.send_window_message(
            self._window.window_id,
            {
                "type": "sync_status",
                "busy": bool(busy),
                "message": str(message),
            },
        )

    def send_state_sync(
        self,
        targets: Sequence[dict[str, Any]],
        *,
        revision: int = 0,
        active_target_id: Optional[str] = None,
    ) -> bool:
        """Pushes an authoritative host state snapshot (targets, meshing options, draft bounds, anchor)."""
        if self._window is None or self._closed:
            return False
        return _HOST.send_window_message(
            self._window.window_id,
            {
                "type": "state_sync",
                "revision": int(revision),
                "targets": [_normalize_target(t) for t in targets],
                "active_target_id": str(active_target_id) if active_target_id else None,
            },
        )

    def send_close(self) -> bool:
        """Requests this selector window to exit gracefully."""
        if self._window is None or self._closed:
            return False
        return _HOST.send_window_message(self._window.window_id, {"type": "close"})

    def is_running(self) -> bool:
        """Returns True while this logical selector window is alive inside `mtk-gui host`."""
        return (
            not self._closed
            and self._window is not None
            and _HOST.is_window_running(self._window.window_id)
        )

    def exit_code(self) -> Optional[int]:
        if self._window is None:
            return None
        return _HOST.window_exit_code(self._window.window_id)

    def recent_stderr(self) -> str:
        return _HOST.recent_stderr()

    def close(self) -> None:
        if self._closed:
            return
        self._closed = True
        if self._window is not None:
            _HOST.close_window(self._window.window_id)

    def __enter__(self) -> "SelectorSession":
        return self.start()

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        self.close()


def open_selector_session(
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
    ipc_server_factory: Optional[_IpcServerFactory] = None,
    binary: Optional[_PathLike] = None,
) -> SelectorSession:
    """Opens (or reuses and raises) a `mtk-gui selector` window inside the shared host process."""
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
        ipc_server_factory=ipc_server_factory,
        binary=binary,
    )
    return session.start()
