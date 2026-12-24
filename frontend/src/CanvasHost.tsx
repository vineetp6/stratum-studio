import { useEffect, useRef, useState } from "react";
import { commands, events, type GestureStart, type GestureUpdate, type ResizeHandle } from "./bindings";
import { isCreationTool, isLineTool, normalizeRect, worldDelta, type CreationTool } from "./geometry";
import { addPoint, dragHandle, emptyPen, isNearFirst, removeLast, toSegments } from "./pen";
import { COMPONENT_DRAG_TYPE, createComponentFromSelection, insertInstance } from "./AssetsPanel";
import { PenOverlay } from "./PenOverlay";
import { addSample, strokeToSegments } from "./pencil";
import { PencilOverlay } from "./PencilOverlay";
import { deleteActiveInteraction, PrototypeOverlay } from "./PrototypeOverlay";
import { SelectionOverlay } from "./SelectionOverlay";
import { ErrorToast } from "./ErrorToast";
import { FrameCanvas } from "./FrameCanvas";
import { safe, useErrorStore } from "./safe";
import { TextEditor } from "./TextEditor";
import { openTextEditor } from "./textEditing";
import { Toolbar } from "./Toolbar";
import { useViewStore, type LeftTab, type Tool } from "./viewStore";
import { screenToWorld, wheelZoomFactor } from "./viewport";
import { zoomByFactor, zoomToFit } from "./zoomActions";

const LEFT_TAB_KEYS: Record<string, LeftTab> = { Digit1: "layers", Digit2: "assets", Digit3: "tools", Digit4: "variables" };

const TOOL_KEYS: Record<string, Tool> = {
  v: "select",
  h: "pan",
  f: "frame",
  r: "rectangle",
  o: "ellipse",
  t: "text",
  l: "line",
  p: "pen",
};


/**
 * Finishes the in-progress Pen path. Fewer than 2 points is cancelled. After creating, the tool
 * returns to Select, consistent with the other creation tools.
 */
async function finishPen(closed: boolean) {
  const s = useViewStore.getState();
  const path = s.pen;
  s.setTool("select");
  if (!path || path.points.length < 2) return;
  const { color, width } = s.drawStroke;
  await safe(commands.createVector(toSegments(path, closed), closed, color, width, null, null));
}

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
  | { kind: "pen"; startX: number; startY: number }
  | { kind: "pencil" }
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

  const [copyCursor, setCopyCursor] = useState(false);
  const lastPointer = useRef<{ x: number; y: number } | null>(null);
  const refreshCopyCursor = async (alt: boolean) => {
    const p = lastPointer.current;
    if (!alt || !p || drag.current || store.getState().tool !== "select") {
      setCopyCursor(false);
      return;
    }
    const w = toWorld(p.x, p.y);
    const bounds = await commands.selectionBounds();
    setCopyCursor(bounds.some((b) => w.x >= b.x && w.x <= b.x + b.w && w.y >= b.y && w.y <= b.y + b.h));
  };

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
      const leftTab = e.altKey && !e.shiftKey ? LEFT_TAB_KEYS[e.code] : undefined;
      if (mod && e.altKey && !e.shiftKey && e.code === "KeyK") {
        // Create component from the selection.
        e.preventDefault();
        void createComponentFromSelection();
      } else if (leftTab) {
        // Alt+1..4 and Ctrl+Alt+1..4 switch the left panel section.
        e.preventDefault();
        s.setLeftTab(leftTab);
      } else if (e.code === "Space") {
        spaceDown.current = true;
        e.preventDefault();
      } else if (mod && e.key.toLowerCase() === "z") {
        // Ctrl+Z and Ctrl+Shift+Z are Edit menu accelerators; the menu runs them.
        e.preventDefault();
      } else if (mod && e.key.toLowerCase() === "d") {
        // Ctrl+D is the Edit > Duplicate accelerator; the menu runs it.
        e.preventDefault();
      } else if (mod && e.key.toLowerCase() === "y") {
        e.preventDefault();
        void safe(commands.redo());
      } else if (e.key === "Enter" && s.tool === "pen" && s.pen) {
        e.preventDefault();
        void finishPen(false);
      } else if ((e.key === "Delete" || e.key === "Backspace") && s.tool === "pen" && s.pen && s.pen.points.length > 0) {
        // A path in progress owns Backspace; never delete the selected nodes.
        e.preventDefault();
        if (e.key === "Backspace") s.setPen(removeLast(s.pen), s.penHover);
      } else if (e.key === "Escape" && drag.current?.kind === "pencil") {
        // Cancels the stroke in progress and stays in the Pencil tool.
        drag.current = null;
        s.setPencil(null);
      } else if (e.key === "Escape" && s.tool === "pen" && s.pen && s.pen.points.length >= 2) {
        void finishPen(false);
      } else if (e.key === "Enter" && !mod && !e.altKey && !(e.target instanceof HTMLButtonElement)) {
        // Enter on a single selected text node edits it.
        if (s.selection.length === 1) {
          e.preventDefault();
          void openTextEditor(s.selection[0]);
        }
      } else if ((e.key === "Delete" || e.key === "Backspace") && s.panelTab === "prototype" && s.activeInteractionId && s.selection.length === 1) {
        // An arrow is selected: remove its interaction, not the node.
        e.preventDefault();
        void deleteActiveInteraction();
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
      } else if (!mod && !e.altKey && e.shiftKey && e.key.toLowerCase() === "e") {
        s.setPanelTab(s.panelTab === "design" ? "prototype" : "design");
      } else if (!mod && !e.altKey && e.shiftKey && e.key.toLowerCase() === "p") {
        s.setTool("pencil");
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
    } else if (e.button === 0 && s.tool === "pencil") {
      const w = toWorld(e.clientX, e.clientY);
      s.setPencil([{ x: w.x, y: w.y }]);
      drag.current = { kind: "pencil" };
    } else if (e.button === 0 && s.tool === "pen") {
      const w = toWorld(e.clientX, e.clientY);
      const path = s.pen ?? emptyPen();
      if (isNearFirst(path, w.x, w.y, s.viewport.zoom)) {
        drag.current = null;
        void finishPen(true);
        return;
      }
      s.setPen(addPoint(path, w.x, w.y), null);
      drag.current = { kind: "pen", startX: e.clientX, startY: e.clientY };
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
        return sel.length > 0 ? { type: "Move", duplicate: e.altKey } : { type: "Marquee", x: w.x, y: w.y };
      });
    }
  };

  const onPointerMove = (e: React.PointerEvent) => {
    const d = drag.current;
    const s = store.getState();
    if (!d) {
      lastPointer.current = { x: e.clientX, y: e.clientY };
      void refreshCopyCursor(e.altKey);
      // Rubber-band preview of the next Pen segment.
      if (s.tool === "pen" && s.pen) s.setPen(s.pen, toWorld(e.clientX, e.clientY));
      return;
    }
    if (d.kind === "pencil") {
      const native = e.nativeEvent;
      const evs = typeof native.getCoalescedEvents === "function" ? native.getCoalescedEvents() : [];
      let pts = s.pencil ?? [];
      for (const ev of evs.length ? evs : [native]) {
        const w = toWorld(ev.clientX, ev.clientY);
        pts = addSample(pts, w.x, w.y, s.viewport.zoom);
      }
      s.setPencil(pts);
    } else if (d.kind === "pen") {
      if (s.pen && Math.hypot(e.clientX - d.startX, e.clientY - d.startY) >= CLICK_SLOP) {
        const w = toWorld(e.clientX, e.clientY);
        s.setPen(dragHandle(s.pen, w.x, w.y), null);
      }
    } else if (d.kind === "pan") {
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
    if (d.kind === "pencil") {
      const pts = s.pencil ?? [];
      s.setPencil(null);
      // Stays in the Pencil tool: freehand drawing is normally repeated. A click (one sample) creates nothing.
      if (e.type !== "pointerup") return;
      const segs = strokeToSegments(pts, s.viewport.zoom);
      if (segs.length === 0) return;
      const { color, width } = s.drawStroke;
      void safe(commands.createVector(segs, false, color, width, null, null));
    } else if (d.kind === "gesture") {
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
        const tool = d.tool;
        void (async () => {
          const id = await safe(commands.createNode(tool, r.x, r.y, r.w, r.h, null));
          // A new text node opens its editor straight away.
          if (id && tool === "text") await openTextEditor(id, true);
        })();
      }
    }
  };

  // Double-click on a text node edits it.
  const onDoubleClick = (e: React.MouseEvent) => {
    if (e.button !== 0 || store.getState().tool !== "select") return;
    const w = toWorld(e.clientX, e.clientY);
    void (async () => {
      const sel = await safe(commands.selectAt(w.x, w.y, false));
      if (sel && sel.length === 1) await openTextEditor(sel[0]);
    })();
  };

  // Alt held over a selected node (select tool) shows the copy cursor: dragging duplicates it.
  useEffect(() => {
    const key = (e: KeyboardEvent) => {
      if (e.key === "Alt") void refreshCopyCursor(e.type === "keydown");
    };
    window.addEventListener("keydown", key);
    window.addEventListener("keyup", key);
    return () => {
      window.removeEventListener("keydown", key);
      window.removeEventListener("keyup", key);
    };
  });

  const zoom = useViewStore((s) => s.viewport.zoom);
  const tool = useViewStore((s) => s.tool);
  const prototypeMode = useViewStore((s) => s.panelTab === "prototype");

  return (
    <div
      ref={ref}
      data-testid="canvas-host"
      className="relative h-full w-full select-none overflow-hidden"
      style={{
        touchAction: "none",
        cursor: tool === "pan" ? "grab" : tool === "select" ? (copyCursor ? "copy" : "default") : "crosshair",
      }}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={endDrag}
      onPointerCancel={endDrag}
      onDoubleClick={onDoubleClick}
      onContextMenu={(e) => e.preventDefault()}
      onDragOver={(e) => {
        if (Array.from(e.dataTransfer?.types ?? []).includes(COMPONENT_DRAG_TYPE)) {
          e.preventDefault();
          e.dataTransfer.dropEffect = "copy";
        }
      }}
      onDrop={(e) => {
        const id = e.dataTransfer?.getData(COMPONENT_DRAG_TYPE);
        if (!id) return;
        e.preventDefault();
        const w = toWorld(e.clientX, e.clientY);
        void (async () => {
          const c = (await commands.listComponents()).find((x) => x.id === id);
          if (c) await insertInstance(c, w.x, w.y);
        })();
      }}
    >
      <FrameCanvas host={ref} />
      <SelectionOverlay onHandleDown={onHandleDown} />
      {prototypeMode && <PrototypeOverlay />}
      <PenOverlay />
      <PencilOverlay />
      <TextEditor />
      <Toolbar />
      <ErrorToast />
      <div
        className="absolute bottom-3 left-3 flex items-center gap-1 rounded bg-neutral-800 p-1 text-xs"
        onPointerDown={(e) => e.stopPropagation()}
      >
        <button className="px-2" onClick={() => zoomByFactor(1 / 1.25)} aria-label="Zoom out">âˆ’</button>
        <span className="w-14 text-center tabular-nums">{Math.round(zoom * 100)}%</span>
        <button className="px-2" onClick={() => zoomByFactor(1.25)} aria-label="Zoom in">+</button>
        <button className="px-2" onClick={() => void zoomToFit()}>Fit</button>
      </div>
    </div>
  );
}
