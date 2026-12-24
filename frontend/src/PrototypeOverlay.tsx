import { useEffect, useRef, useState } from "react";
import { commands, events, type FlowInfo, type InteractionInfo, type LayerNode, type NodeBounds, type PrototypeOverlay as OverlayData } from "./bindings";
import { worldToScreenRect } from "./geometry";
import { safe } from "./safe";
import { useViewStore } from "./viewStore";
import { screenToWorld } from "./viewport";

const BLUE = "#0d99ff";
const HANDLE_R = 9;

let counter = 0;
const newInteractionId = () => `ix-${Date.now().toString(36)}${(counter++).toString(36)}`;

/** Removes the interaction selected on the canvas (an arrow) from the selected node. Returns true if one was selected. */
export async function deleteActiveInteraction(): Promise<boolean> {
  const { selection, activeInteractionId, setActiveInteractionId } = useViewStore.getState();
  if (!activeInteractionId || selection.length !== 1) return false;
  const list = await safe(commands.getInteractions(selection[0]));
  if (!list) return true;
  setActiveInteractionId(null);
  await safe(commands.setInteractions(selection[0], list.filter((i) => i.id !== activeInteractionId)));
  return true;
}

interface Linking {
  /** Pointer position in overlay (screen) space. */
  x: number;
  y: number;
  frame: { id: string; x: number; y: number; w: number; h: number } | null;
}

/** Cubic from the source's right edge to the target's left edge. */
function arrowPath(sx: number, sy: number, tx: number, ty: number): string {
  const k = Math.max(40, Math.abs(tx - sx) / 2);
  return `M ${sx} ${sy} C ${sx + k} ${sy}, ${tx - k} ${ty}, ${tx} ${ty}`;
}

const Head = ({ x, y }: { x: number; y: number }) => <polygon points={`${x},${y} ${x - 9},${y - 5} ${x - 9},${y + 5}`} />;

/** Prototype mode overlay: connection arrows, flow tags and the connection handle. Screen-space SVG. */
export function PrototypeOverlay() {
  const viewport = useViewStore((s) => s.viewport);
  const selection = useViewStore((s) => s.selection);
  const active = useViewStore((s) => s.activeInteractionId);
  const [data, setData] = useState<OverlayData>({ nodes: [], flows: [] });
  const [bounds, setBounds] = useState<NodeBounds[]>([]);
  const [topFrames, setTopFrames] = useState<string[]>([]);
  const [starts, setStarts] = useState<string[]>([]);
  const [linking, setLinking] = useState<Linking | null>(null);
  const svg = useRef<SVGSVGElement>(null);
  const stop = useRef<(() => void) | null>(null);

  useEffect(() => {
    let cancelled = false;
    const refresh = () => {
      commands.prototypeOverlay().then((r) => !cancelled && r.status === "ok" && setData(r.data)).catch(() => {});
      commands.selectionBounds().then((b) => !cancelled && setBounds(b)).catch(() => {});
      Promise.resolve()
        .then(() => commands.layerTree())
        .then((tree: LayerNode[]) => !cancelled && setTopFrames(tree.filter((n) => n.kind === "frame" && n.depth === 0).map((n) => n.id)))
        .catch(() => {});
      Promise.resolve()
        .then(() => commands.getPrototype())
        .then((r) => !cancelled && r.status === "ok" && setStarts(r.data.flows.map((f) => f.start)))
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

  useEffect(() => () => stop.current?.(), []);

  const local = (cx: number, cy: number) => {
    const r = svg.current?.getBoundingClientRect();
    return { x: cx - (r?.left ?? 0), y: cy - (r?.top ?? 0) };
  };

  const single = selection.length === 1 ? bounds.find((b) => b.id === selection[0]) : undefined;
  const handle = single ? worldToScreenRect(viewport, single) : null;

  const startLink = (e: React.PointerEvent) => {
    if (e.button !== 0 || !single) return;
    e.stopPropagation();
    e.preventDefault();
    const source = single.id;
    let seq = 0;
    const world = (cx: number, cy: number) => {
      const p = local(cx, cy);
      return { p, w: screenToWorld(useViewStore.getState().viewport, p.x, p.y) };
    };
    const frameAt = async (cx: number, cy: number) => {
      const { w } = world(cx, cy);
      const id = await safe(commands.frameAt(w.x, w.y, source));
      return id ?? null;
    };
    const onMove = (ev: PointerEvent) => {
      const mine = ++seq;
      const { p } = world(ev.clientX, ev.clientY);
      setLinking((l) => ({ x: p.x, y: p.y, frame: l?.frame ?? null }));
      void (async () => {
        const id = await frameAt(ev.clientX, ev.clientY);
        if (mine !== seq) return;
        if (!id) return setLinking((l) => (l ? { ...l, frame: null } : l));
        const props = await safe(commands.getNodeProps([id]));
        if (mine !== seq || !props?.[0]) return;
        const f = props[0];
        setLinking((l) => (l ? { ...l, frame: { id, x: f.x, y: f.y, w: f.w, h: f.h } } : l));
      })();
    };
    const finish = () => {
      window.removeEventListener("pointermove", onMove);
      window.removeEventListener("pointerup", onUp);
      window.removeEventListener("pointercancel", onCancel);
      stop.current = null;
      seq++;
      setLinking(null);
    };
    const onCancel = () => finish();
    const onUp = (ev: PointerEvent) => {
      finish();
      void (async () => {
        const target = await frameAt(ev.clientX, ev.clientY);
        if (!target) return;
        const list = await safe(commands.getInteractions(source));
        if (!list) return;
        const added: InteractionInfo = {
          id: newInteractionId(),
          trigger: { type: "onClick" },
          action: { type: "navigate", target },
          transition: { kind: { type: "instant" }, duration_ms: 300, easing: "easeOut" },
        };
        const ok = await safe(commands.setInteractions(source, [...list, added]));
        if (ok !== undefined) useViewStore.getState().setActiveInteractionId(added.id);
      })();
    };
    stop.current = finish;
    window.addEventListener("pointermove", onMove);
    window.addEventListener("pointerup", onUp);
    window.addEventListener("pointercancel", onCancel);
    const { p } = world(e.clientX, e.clientY);
    setLinking({ x: p.x, y: p.y, frame: null });
  };

  const selectArrow = (nodeId: string, interactionId: string) => {
    const s = useViewStore.getState();
    s.setSelection([nodeId]);
    s.setActiveInteractionId(interactionId);
    void safe(commands.setSelection([nodeId]));
  };

  const hasSelection = selection.length > 0;

  /** Rewrites the full flow list from the current document state (one undo step). */
  const editFlows = async (change: (flows: FlowInfo[]) => FlowInfo[]) => {
    const p = await safe(commands.getPrototype());
    if (!p) return;
    const r = await safe(commands.setPrototype({ flows: change(p.flows), device: null, clear_device: null, background: null }));
    if (r) setStarts(r.flows.map((f) => f.start));
  };
  const addFlowFor = (frame: string) =>
    editFlows((flows) => {
      let n = 1;
      while (flows.some((f) => f.name === `Flow ${n}`)) n++;
      return [...flows, { id: `flow-${Date.now().toString(36)}${(counter++).toString(36)}`, name: `Flow ${n}`, start: frame }];
    });
  const removeFlow = (id: string) => editFlows((flows) => flows.filter((f) => f.id !== id));

  const pillFrame =
    selection.length === 1 && topFrames.includes(selection[0]) && !starts.includes(selection[0])
      ? bounds.find((b) => b.id === selection[0])
      : undefined;
  const pill = pillFrame ? worldToScreenRect(viewport, pillFrame) : null;

  return (
    <svg ref={svg} data-testid="prototype-overlay" className="pointer-events-none absolute inset-0 h-full w-full overflow-hidden">
      {data.flows.map((f) => {
        const r = worldToScreenRect(viewport, f);
        return (
          <g key={f.id} data-testid="flow-tag">
            <text x={r.x} y={r.y - 6} fill={BLUE} fontSize={12} fontWeight={600}>
              {`▷ ${f.name}`}
            </text>
            <g
              role="button"
              aria-label="Remove flow"
              data-testid="flow-remove"
              transform={`translate(${r.x + f.name.length * 7 + 38}, ${r.y - 10})`}
              style={{ pointerEvents: "all", cursor: "pointer" }}
              onPointerDown={(e) => e.stopPropagation()}
              onClick={() => void removeFlow(f.id)}
            >
              <circle r={7} fill={BLUE} />
              <path d="M -2.5 -2.5 L 2.5 2.5 M 2.5 -2.5 L -2.5 2.5" stroke="#fff" strokeWidth={1.5} strokeLinecap="round" />
            </g>
          </g>
        );
      })}
      {data.nodes.flatMap((n) => {
        const src = worldToScreenRect(viewport, n);
        const own = selection.includes(n.id);
        return n.links.map((l) => {
          const dst = worldToScreenRect(viewport, l);
          const sx = src.x + src.w;
          const sy = src.y + src.h / 2;
          const tx = dst.x;
          const ty = dst.y + dst.h / 2;
          const dim = hasSelection && !own;
          const isActive = own && active === l.id;
          return (
            <g key={`${n.id}:${l.id}`} data-testid="arrow" data-dim={dim} data-active={isActive} style={{ opacity: dim ? 0.25 : 1 }} stroke={BLUE} fill={BLUE}>
              <path d={arrowPath(sx, sy, tx, ty)} fill="none" strokeWidth={isActive || own ? 2.5 : 1.5} />
              <g stroke="none">
                <Head x={tx} y={ty} />
              </g>
              <path
                data-testid={`arrow-hit-${l.id}`}
                d={arrowPath(sx, sy, tx, ty)}
                fill="none"
                stroke="transparent"
                strokeWidth={12}
                className="pointer-events-auto cursor-pointer"
                style={{ pointerEvents: "stroke" }}
                onPointerDown={(e) => e.stopPropagation()}
                onClick={() => selectArrow(n.id, l.id)}
              />
            </g>
          );
        });
      })}
      {linking?.frame && (() => {
        const r = worldToScreenRect(viewport, linking.frame);
        return <rect data-testid="link-target" x={r.x} y={r.y} width={r.w} height={r.h} fill={`${BLUE}22`} stroke={BLUE} strokeWidth={2} />;
      })()}
      {linking && handle && (
        <g stroke={BLUE} fill={BLUE} data-testid="link-preview">
          <path d={arrowPath(handle.x + handle.w, handle.y + handle.h / 2, linking.x, linking.y)} fill="none" strokeWidth={2} />
          <g stroke="none">
            <Head x={linking.x} y={linking.y} />
          </g>
        </g>
      )}
      {pill && pillFrame && (
        <g
          role="button"
          aria-label="Set as flow starting point"
          data-testid="set-flow-start"
          transform={`translate(${pill.x}, ${pill.y - 28})`}
          style={{ pointerEvents: "all", cursor: "pointer" }}
          onPointerDown={(e) => e.stopPropagation()}
          onClick={() => void addFlowFor(pillFrame.id)}
        >
          <rect width={172} height={22} rx={11} fill={BLUE} />
          <text x={86} y={15} textAnchor="middle" fill="#fff" fontSize={11} fontWeight={600}>
            {"▷ Set as flow starting point"}
          </text>
        </g>
      )}
      {handle && (
        <g
          data-testid="connection-handle"
          transform={`translate(${handle.x + handle.w}, ${handle.y + handle.h / 2})`}
          style={{ pointerEvents: "all", cursor: "crosshair" }}
          onPointerDown={startLink}
        >
          <circle r={HANDLE_R} fill={BLUE} stroke="#fff" strokeWidth={1.5} />
          <path d="M -4 0 H 4 M 0 -4 V 4" stroke="#fff" strokeWidth={1.8} strokeLinecap="round" />
        </g>
      )}
    </svg>
  );
}
