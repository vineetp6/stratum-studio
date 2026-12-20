import { useEffect, useRef } from "react";
import { commands, events, type GestureStart, type GestureUpdate, type ResizeHandle } from "./bindings";
import { isCreationTool, isLineTool, normalizeRect, worldDelta, type CreationTool } from "./geometry";
import { SelectionOverlay } from "./SelectionOverlay";
import { ErrorToast } from "./ErrorToast";
import { FrameCanvas } from "./FrameCanvas";
import { safe, useErrorStore } from "./safe";
import { Toolbar } from "./Toolbar";
import { useViewStore, type Tool } from "./viewStore";
import { screenToWorld, wheelZoomFactor } from "./viewport";
import { zoomByFactor, zoomToFit } from "./zoomActions";

const TOOL_KEYS: Record<string, Tool> = {
  v: "select",
  h: "pan",
  f: "frame",
  r: "rectangle",
  o: "ellipse",
  t: "text",
  l: "line",
};

/** A drag shorter than this (screen px) with a creation tool counts as a click. */
const CLICK_SLOP = 3;

interface GestureDrag {
  kind: "gesture";
  startX: number;
  startY: number;
  /** Resolves true once the backend gesture began and every queued update succeeded. */
  chain: Promise<boolean>;
  next: GestureUpdate | null;
  running: boolean;
}

type Drag =
  | { kind: "pan"; x: number; y: number }
  | { kind: "create"; tool: CreationTool; startX: number; startY: number; wx: number; wy: number }
  | GestureDrag;

export function CanvasHost() {
  const ref = useRef<HTMLDivElement>(null);
  const drag = useRef<Drag | null>(null);
  const spaceDown = useRef(false);
  const store = useViewStore;

  // Mirror viewport changes to Rust (coalesced to one call per frame).
  useEffect(() => {
    let raf = 0;
    const unsub = store.subscribe((s, prev) => {
      if (s.viewport === prev.viewport) return;
      cancelAnimationFrame(raf);
      raf = requestAnimationFrame(() => void safe(commands.setViewport(store.getState().viewport)));
    });
    return () => {
      cancelAnimationFrame(raf);
      unsub();
    };
  }, [store]);

  // Selection is owned by Rust; mirror it into view state.
  useEffect(() => {
    let off: (() => void) | undefined;
    let cancelled = false;
    events.selectionChanged
      .listen((e) => store.getState().setSelection(e.payload.selected_ids))
      .then((u) => (cancelled ? u() : (off = u)))
      .catch(() => {});
    return () => {
      cancelled = true;
      off?.();
    };
  }, [store]);

  const toWorld = (clientX: number, clientY: number) => {
    const r = ref.current?.getBoundingClientRect();
    return screenToWorld(store.getState().viewport, clientX - (r?.left ?? 0), clientY - (r?.top ?? 0));
  };

  // Backend menu events: zoom actions need view state, failures go to the toast.
  useEffect(() => {
    const offs: Array<() => void> = [];
    let cancelled = false;
    const keep = (p: Promise<() => void>) =>
      p.then((u) => (cancelled ? u() : offs.push(u))).catch(() => {});
    keep(
      events.menuAction.listen((e) => {
        if (e.payload.action === "zoom-in") zoomByFactor(1.25);
        else if (e.payload.action === "zoom-out") zoomByFactor(1 / 1.25);
        else if (e.payload.action === "zoom-to-fit") void zoomToFit();
      }),
    );
    keep(events.commandFailed.listen((e) => useErrorStore.getState().report(e.payload.message)));
    return () => {
      cancelled = true;
      offs.forEach((u) => u());
    };
  }, []);

  // Wheel must be non-passive to preventDefault.
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const s = store.getState();
      if (e.ctrlKey || e.metaKey) {
        const r = el.getBoundingClientRect();
        s.zoomAt(e.clientX - r.left, e.clientY - r.top, wheelZoomFactor(e.deltaY));
      } else {
        s.panBy(-e.deltaX, -e.deltaY);
      }
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [store]);

  useEffect(() => {
    const isEditable = (t: EventTarget | null) =>
      t instanceof HTMLElement && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName));
    const down = (e: KeyboardEvent) => {
      if (isEditable(e.target)) return;
      const s = store.getState();
      const mod = e.ctrlKey || e.metaKey;
      if (e.code === "Space") {
        spaceDown.current = true;
        e.preventDefault();
      } else if (mod && e.key.toLowerCase() === "z") {
        // Ctrl+Z and Ctrl+Shift+Z are Edit menu accelerators; the menu runs them.
        e.preventDefault();
      } else if (mod && e.key.toLowerCase() === "y") {
        e.preventDefault();
        void safe(commands.redo());
      } else if (e.key === "Delete" || e.key === "Backspace") {
        if (s.selection.length) void safe(commands.deleteNodes(s.selection));
      } else if (e.shiftKey && e.key === "1") {
        void zoomToFit();
      } else if (e.key === "Escape") {
        if (drag.current?.kind === "create") {
          drag.current = null;
          s.clearOverlay();
        }
        s.clearSelection();
        s.setTool("select");
      } else if (!mod && !e.altKey && e.shiftKey && e.key.toLowerCase() === "l") {
        s.setTool("arrow");
      } else if (!mod && !e.altKey && TOOL_KEYS[e.key.toLowerCase()]) {
        s.setTool(TOOL_KEYS[e.key.toLowerCase()]);
      }
    };
    const up = (e: KeyboardEvent) => {
      if (e.code === "Space") spaceDown.current = false;
    };
    window.addEventListener("keydown", down);
    window.addEventListener("keyup", up);
    return () => {
      window.removeEventListener("keydown", down);
      window.removeEventListener("keyup", up);
    };
  }, [store]);

  /** Opens a backend gesture. `prepare` runs first (for example a click selection). */
  const startGesture = (e: React.PointerEvent, prepare: () => Promise<GestureStart | null>) => {
    const d: GestureDrag = {
      kind: "gesture",
      startX: e.clientX,
      startY: e.clientY,
      next: null,
      running: false,
      chain: (async () => {
        const start = await prepare();
        return start ? (await safe(commands.beginGesture(start))) !== undefined : false;
      })(),
    };
    drag.current = d;
  };

  const pump = (d: GestureDrag) => {
    if (d.running) return;
    d.running = true;
    d.chain = d.chain.then(async (ok) => {
      while (ok && d.next) {
        const u = d.next;
        d.next = null;
        const fb = await safe(commands.updateGesture(u));
        if (!fb) ok = false;
        else store.getState().setOverlay({ guides: fb.guides, marquee: fb.marquee });
      }
      d.running = false;
      return ok;
    });
  };

  const onHandleDown = (handle: ResizeHandle, e: React.PointerEvent) => {
    if (e.button !== 0) return;
    e.stopPropagation();
    ref.current?.setPointerCapture(e.pointerId);
    startGesture(e, async () => ({ type: "Resize", handle }));
  };

  const onPointerDown = (e: React.PointerEvent) => {
    ref.current?.setPointerCapture(e.pointerId);
    const s = store.getState();
    const panning = e.button === 1 || spaceDown.current || s.tool === "pan";
    if (panning) {
      drag.current = { kind: "pan", x: e.clientX, y: e.clientY };
    } else if (e.button === 0 && isCreationTool(s.tool)) {
      const w = toWorld(e.clientX, e.clientY);
      drag.current = { kind: "create", tool: s.tool, startX: e.clientX, startY: e.clientY, wx: w.x, wy: w.y };
    } else if (e.button === 0) {
      const w = toWorld(e.clientX, e.clientY);
      if (e.shiftKey) {
        // Shift-click toggles selection and does not start a drag.
        void safe(commands.selectAt(w.x, w.y, true));
        drag.current = null;
        return;
      }
      startGesture(e, async () => {
        // Rust owns selection and reports it back through selection-changed.
        const sel = await safe(commands.selectAt(w.x, w.y, false));
        if (!sel) return null;
        return sel.length > 0 ? { type: "Move" } : { type: "Marquee", x: w.x, y: w.y };
      });
    }
  };

  const onPointerMove = (e: React.PointerEvent) => {
    const d = drag.current;
    if (!d) return;
    const s = store.getState();
    if (d.kind === "pan") {
      s.panBy(e.clientX - d.x, e.clientY - d.y);
      d.x = e.clientX;
      d.y = e.clientY;
    } else if (d.kind === "create") {
      const w = toWorld(e.clientX, e.clientY);
      // Lines and arrows keep the drag direction (signed w and h) for the preview.
      s.setOverlay({
        creation: isLineTool(d.tool)
          ? { x: d.wx, y: d.wy, w: w.x - d.wx, h: w.y - d.wy }
          : normalizeRect(d.wx, d.wy, w.x, w.y),
      });
    } else {
      const w = toWorld(e.clientX, e.clientY);
      const { dx, dy } = worldDelta(s.viewport, d.startX, d.startY, e.clientX, e.clientY);
      d.next = {
        dx,
        dy,
        x: w.x,
        y: w.y,
        zoom: s.viewport.zoom,
        // Ctrl/Cmd disables snapping; Shift keeps the aspect ratio while resizing.
        disable_snap: e.ctrlKey || e.metaKey,
        constrain: e.shiftKey,
      };
      pump(d);
    }
  };

  const endDrag = (e: React.PointerEvent) => {
    const d = drag.current;
    drag.current = null;
    if (ref.current?.hasPointerCapture(e.pointerId)) ref.current.releasePointerCapture(e.pointerId);
    if (!d) return;
    const s = store.getState();
    if (d.kind === "gesture") {
      void d.chain.then(async () => {
        await safe(commands.endGesture());
        store.getState().clearOverlay();
      });
    } else if (d.kind === "create") {
      const w = toWorld(e.clientX, e.clientY);
      const click = Math.hypot(e.clientX - d.startX, e.clientY - d.startY) < CLICK_SLOP;
      // Lines and arrows keep the drag direction as the signs of w and h.
      const r = click
        ? { x: d.wx, y: d.wy, w: 0, h: 0 }
        : isLineTool(d.tool)
          ? { x: d.wx, y: d.wy, w: w.x - d.wx, h: w.y - d.wy }
          : normalizeRect(d.wx, d.wy, w.x, w.y);
      s.clearOverlay();
      if (e.type === "pointerup") {
        s.setTool("select");
        void safe(commands.createNode(d.tool, r.x, r.y, r.w, r.h, null));
      }
    }
  };

  const zoom = useViewStore((s) => s.viewport.zoom);
  const tool = useViewStore((s) => s.tool);

  return (
    <div
      ref={ref}
      data-testid="canvas-host"
      className="relative h-full w-full select-none overflow-hidden"
      style={{
        touchAction: "none",
        cursor: tool === "pan" ? "grab" : tool === "select" ? "default" : "crosshair",
      }}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={endDrag}
      onPointerCancel={endDrag}
      onContextMenu={(e) => e.preventDefault()}
    >
      <FrameCanvas host={ref} />
      <SelectionOverlay onHandleDown={onHandleDown} />
      <Toolbar />
      <ErrorToast />
      <div
        className="absolute bottom-3 left-3 flex items-center gap-1 rounded bg-neutral-800 p-1 text-xs"
        onPointerDown={(e) => e.stopPropagation()}
      >
        <button className="px-2" onClick={() => zoomByFactor(1 / 1.25)} aria-label="Zoom out">−</button>
        <span className="w-14 text-center tabular-nums">{Math.round(zoom * 100)}%</span>
        <button className="px-2" onClick={() => zoomByFactor(1.25)} aria-label="Zoom in">+</button>
        <button className="px-2" onClick={() => void zoomToFit()}>Fit</button>
      </div>
    </div>
  );
}
