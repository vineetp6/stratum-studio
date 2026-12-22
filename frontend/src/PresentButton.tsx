import { useCallback, useEffect, useState } from "react";
import { commands, events, type FlowInfo, type LayerNode } from "./bindings";
import { useViewStore } from "./viewStore";

/** The top-level frame holding the single selected node, if any. */
export function selectedFrame(tree: LayerNode[], selection: string[]): LayerNode | null {
  if (selection.length !== 1) return null;
  const byId = new Map(tree.map((n) => [n.id, n]));
  let node = byId.get(selection[0]);
  while (node && node.depth > 0) node = byId.get(node.parent);
  return node && node.kind.toLowerCase() === "frame" ? node : null;
}

/** Play button with a flow dropdown: presents the selected frame, or the first flow. */
export function PresentButton() {
  const openPlayer = useViewStore((s) => s.openPlayer);
  const selection = useViewStore((s) => s.selection);
  const [flows, setFlows] = useState<FlowInfo[]>([]);
  const [tree, setTree] = useState<LayerNode[]>([]);
  const [open, setOpen] = useState(false);

  const reload = useCallback(async () => {
    try {
      const [p, t] = await Promise.all([commands.getPrototype(), commands.layerTree()]);
      if (p.status === "ok") setFlows(p.data.flows);
      setTree(t);
    } catch {
      /* The button stays disabled when the document cannot be read. */
    }
  }, []);

  useEffect(() => {
    void reload();
    let off: (() => void) | undefined;
    let cancelled = false;
    events.sceneChanged
      .listen(() => void reload())
      .then((u) => (cancelled ? u() : (off = u)))
      .catch(() => {});
    return () => {
      cancelled = true;
      off?.();
    };
  }, [reload]);

  const frame = selectedFrame(tree, selection);
  const flowOfFrame = frame ? flows.find((f) => f.start === frame.id) : undefined;
  const target = frame ? { start: frame.id, name: flowOfFrame?.name ?? null } : flows[0] ? { start: flows[0].start, name: flows[0].name } : null;

  return (
    <div className="relative flex items-center">
      <button
        aria-label="Present"
        title={target ? "Present" : "Add a flow or select a frame to present"}
        disabled={!target}
        className="rounded-l px-2 py-1 text-sm hover:bg-neutral-800 disabled:opacity-40"
        onClick={() => target && openPlayer(target.start, target.name)}
      >
        ▷
      </button>
      <button
        aria-label="Choose flow to present"
        aria-haspopup="menu"
        aria-expanded={open}
        className="rounded-r px-1 py-1 text-xs hover:bg-neutral-800"
        onClick={() => setOpen((o) => !o)}
      >
        ⌄
      </button>
      {open && (
        <div role="menu" className="absolute left-0 top-full z-10 mt-1 w-44 rounded border border-neutral-700 bg-neutral-800 py-1 text-xs shadow-lg">
          {flows.length === 0 && <div className="px-3 py-1 text-neutral-400">No flows</div>}
          {flows.map((f) => (
            <button
              key={f.id}
              role="menuitem"
              className="block w-full truncate px-3 py-1 text-left hover:bg-neutral-700"
              onClick={() => {
                setOpen(false);
                openPlayer(f.start, f.name);
              }}
            >
              {f.name}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}
