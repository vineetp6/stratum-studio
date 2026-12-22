import { useEffect, useState } from "react";
import { commands, events, type NodeBounds, type ResizeHandle } from "./bindings";
import { HANDLES, isLineTool, unionBounds, worldToScreenRect, worldToScreenX, worldToScreenY } from "./geometry";
import { useViewStore } from "./viewStore";

const HANDLE_SIZE = 8;

/** Selection outlines and resize handles, alignment guides, marquee and creation preview. */
export function SelectionOverlay({ onHandleDown }: { onHandleDown: (h: ResizeHandle, e: React.PointerEvent) => void }) {
  const viewport = useViewStore((s) => s.viewport);
  const selection = useViewStore((s) => s.selection);
  const guides = useViewStore((s) => s.guides);
  const marquee = useViewStore((s) => s.marquee);
  const creation = useViewStore((s) => s.creation);
  const tool = useViewStore((s) => s.tool);
  const prototypeMode = useViewStore((s) => s.panelTab === "prototype");
  const [bounds, setBounds] = useState<NodeBounds[]>([]);

  // Refresh bounds when the selection or the scene changes.
  useEffect(() => {
    let cancelled = false;
    const refresh = () => {
      commands
        .selectionBounds()
        .then((b) => !cancelled && setBounds(b))
        .catch(() => {});
    };
    refresh();
    let off: (() => void) | undefined;
    events.sceneChanged
      .listen(refresh)
      .then((u) => (cancelled ? u() : (off = u)))
      .catch(() => {});
    return () => {
      cancelled = true;
      off?.();
    };
  }, [selection]);

  const visible = selection.length === 0 ? [] : bounds;
  const box = visible.length > 0 ? unionBounds(visible) : null;
  const screen = box ? worldToScreenRect(viewport, box) : null;
  // Handles resize one node, so show them for a single unlocked selection.
  const showHandles = !prototypeMode && visible.length === 1 && !visible[0].locked;
  const line = "absolute bg-fuchsia-500";

  return (
    <div className="pointer-events-none absolute inset-0 overflow-hidden" data-testid="selection-overlay">
      {visible.map((b) => {
        const r = worldToScreenRect(viewport, b);
        return (
          <div
            key={b.id}
            className="absolute border border-blue-500"
            style={{ left: r.x, top: r.y, width: r.w, height: r.h }}
          />
        );
      })}
      {screen && showHandles &&
        HANDLES.map((h) => (
          <div
            key={h.handle}
            data-testid={`handle-${h.handle}`}
            className="pointer-events-auto absolute border border-blue-500 bg-white"
            style={{
              left: screen.x + screen.w * h.fx - HANDLE_SIZE / 2,
              top: screen.y + screen.h * h.fy - HANDLE_SIZE / 2,
              width: HANDLE_SIZE,
              height: HANDLE_SIZE,
              cursor: h.cursor,
            }}
            onPointerDown={(e) => onHandleDown(h.handle, e)}
          />
        ))}
      {guides.map((g, i) =>
        g.vertical ? (
          <div key={i} data-testid="guide" className={`${line} top-0 h-full w-px`} style={{ left: worldToScreenX(viewport, g.position) }} />
        ) : (
          <div key={i} data-testid="guide" className={`${line} left-0 h-px w-full`} style={{ top: worldToScreenY(viewport, g.position) }} />
        ),
      )}
      {marquee && (
        <div
          data-testid="marquee"
          className="absolute border border-blue-400 bg-blue-400/10"
          style={(() => {
            const r = worldToScreenRect(viewport, marquee);
            return { left: r.x, top: r.y, width: r.w, height: r.h };
          })()}
        />
      )}
      {creation && isLineTool(tool) && (
        <svg data-testid="creation-preview" className="absolute inset-0 h-full w-full">
          <line
            x1={worldToScreenX(viewport, creation.x)}
            y1={worldToScreenY(viewport, creation.y)}
            x2={worldToScreenX(viewport, creation.x + creation.w)}
            y2={worldToScreenY(viewport, creation.y + creation.h)}
            stroke="#60a5fa"
            strokeWidth={1.5}
            strokeDasharray="4 3"
          />
        </svg>
      )}
      {creation && !isLineTool(tool) && (
        <div
          data-testid="creation-preview"
          className="absolute border border-dashed border-blue-400 bg-blue-400/10"
          style={(() => {
            const r = worldToScreenRect(viewport, creation);
            return { left: r.x, top: r.y, width: r.w, height: r.h };
          })()}
        />
      )}
    </div>
  );
}
