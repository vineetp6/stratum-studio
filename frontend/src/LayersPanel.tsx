import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { FixedSizeList, type ListChildComponentProps } from "react-window";
import { commands, events, type LayerNode, type Result } from "./bindings";
import { dropPosition, resolveDrop, visibleRows, type DropPosition } from "./layersModel";
import { useViewStore } from "./viewStore";

export const ROW_HEIGHT = 28;
const FALLBACK_HEIGHT = 400;

/** Await a command; IPC failures and NotImplemented are swallowed so the panel stays usable. */
async function run<T>(p: Promise<Result<T, unknown>>): Promise<boolean> {
  try {
    return (await p).status === "ok";
  } catch {
    return false;
  }
}

interface RowContext {
  rows: LayerNode[];
  selected: ReadonlySet<string>;
  collapsed: ReadonlySet<string>;
  editing: string | null;
  drop: { id: string; position: DropPosition } | null;
  onSelect: (id: string, additive: boolean) => void;
  onToggleCollapse: (id: string) => void;
  onToggle: (id: string, key: "visible" | "locked", value: boolean) => void;
  onStartRename: (id: string) => void;
  onCommitRename: (id: string, name: string | null) => void;
  onDragStart: (id: string) => void;
  onDragOver: (id: string, position: DropPosition) => void;
  onDrop: (id: string, position: DropPosition) => void;
  onDragEnd: () => void;
}

const displayName = (n: LayerNode) => n.name || n.kind;

const Row = memo(function Row({ index, style, data }: ListChildComponentProps<RowContext>) {
  const n = data.rows[index];
  const selected = data.selected.has(n.id);
  const collapsed = data.collapsed.has(n.id);
  const editing = data.editing === n.id;
  const drop = data.drop?.id === n.id ? data.drop.position : null;

  const positionFor = (e: React.DragEvent) => {
    const r = e.currentTarget.getBoundingClientRect();
    return dropPosition(r.height > 0 ? (e.clientY - r.top) / r.height : 0.5, n.is_container);
  };

  return (
    <div
      style={style}
      role="treeitem"
      aria-level={n.depth + 1}
      aria-selected={selected}
      aria-expanded={n.is_container ? !collapsed : undefined}
      data-testid={`layer-${n.id}`}
      data-drop={drop ?? undefined}
      draggable={!editing}
      className={[
        "flex items-center gap-1 pr-1 text-xs",
        selected ? "bg-blue-600/40" : "hover:bg-neutral-800",
        drop === "inside" ? "outline outline-1 outline-blue-400" : "",
        drop === "above" ? "border-t-2 border-blue-400" : "",
        drop === "below" ? "border-b-2 border-blue-400" : "",
        n.visible ? "" : "opacity-50",
      ].join(" ")}
      onClick={(e) => data.onSelect(n.id, e.shiftKey || e.ctrlKey || e.metaKey)}
      onDragStart={(e) => {
        if (e.dataTransfer) {
          e.dataTransfer.effectAllowed = "move";
          e.dataTransfer.setData("text/plain", n.id);
        }
        data.onDragStart(n.id);
      }}
      onDragOver={(e) => {
        e.preventDefault();
        data.onDragOver(n.id, positionFor(e));
      }}
      onDrop={(e) => {
        e.preventDefault();
        data.onDrop(n.id, positionFor(e));
      }}
      onDragEnd={data.onDragEnd}
    >
      <span style={{ width: n.depth * 12 }} className="shrink-0" />
      {n.is_container ? (
        <button
          className="w-4 shrink-0 text-neutral-400"
          aria-label={collapsed ? "Expand" : "Collapse"}
          onClick={(e) => {
            e.stopPropagation();
            data.onToggleCollapse(n.id);
          }}
        >
          {collapsed ? "▸" : "▾"}
        </button>
      ) : (
        <span className="w-4 shrink-0" />
      )}
      {editing ? (
        <input
          autoFocus
          defaultValue={n.name}
          aria-label="Layer name"
          className="min-w-0 flex-1 bg-neutral-700 px-1"
          onClick={(e) => e.stopPropagation()}
          onFocus={(e) => e.currentTarget.select()}
          onBlur={(e) => data.onCommitRename(n.id, e.currentTarget.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") data.onCommitRename(n.id, e.currentTarget.value);
            else if (e.key === "Escape") data.onCommitRename(n.id, null);
            e.stopPropagation();
          }}
        />
      ) : (
        <span className="min-w-0 flex-1 truncate" onDoubleClick={() => data.onStartRename(n.id)}>
          {displayName(n)}
        </span>
      )}
      <button
        aria-label={n.visible ? "Hide" : "Show"}
        aria-pressed={!n.visible}
        className="w-5 shrink-0"
        onClick={(e) => {
          e.stopPropagation();
          data.onToggle(n.id, "visible", !n.visible);
        }}
      >
        {n.visible ? "👁" : "—"}
      </button>
      <button
        aria-label={n.locked ? "Unlock" : "Lock"}
        aria-pressed={n.locked}
        className="w-5 shrink-0"
        onClick={(e) => {
          e.stopPropagation();
          data.onToggle(n.id, "locked", !n.locked);
        }}
      >
        {n.locked ? "🔒" : "🔓"}
      </button>
    </div>
  );
});

export function LayersPanel() {
  const [rows, setRows] = useState<LayerNode[]>([]);
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(new Set());
  const [editing, setEditing] = useState<string | null>(null);
  const [drop, setDrop] = useState<RowContext["drop"]>(null);
  const [height, setHeight] = useState(FALLBACK_HEIGHT);
  const dragId = useRef<string | null>(null);
  const box = useRef<HTMLDivElement>(null);
  const list = useRef<FixedSizeList<RowContext>>(null);
  const selection = useViewStore((s) => s.selection);
  const selected = useMemo(() => new Set(selection), [selection]);

  const reload = useCallback(async () => {
    try {
      setRows(await commands.layerTree());
    } catch {
      /* no backend (e.g. plain browser): keep the current rows */
    }
  }, []);

  // Initial load, then refresh on scene-changed.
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

  // Fill the available height.
  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const measure = () => setHeight(el.clientHeight || FALLBACK_HEIGHT);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const shown = useMemo(() => visibleRows(rows, collapsed), [rows, collapsed]);

  // Keep a canvas selection visible in the list.
  useEffect(() => {
    const first = selection[0];
    const i = first ? shown.findIndex((r) => r.id === first) : -1;
    if (i >= 0) list.current?.scrollToItem(i);
  }, [selection, shown]);

  const select = useCallback(
    (id: string, additive: boolean) => {
      const s = useViewStore.getState();
      const next = additive
        ? s.selection.includes(id)
          ? s.selection.filter((x) => x !== id)
          : [...s.selection, id]
        : [id];
      s.setSelection(next);
      void run(commands.setSelection(next));
    },
    [],
  );

  const toggle = useCallback(
    async (id: string, key: "visible" | "locked", value: boolean) => {
      await run(commands.setProps([{ node_id: id, json: JSON.stringify({ [key]: value }) }]));
      void reload();
    },
    [reload],
  );

  const commitRename = useCallback(
    async (id: string, name: string | null) => {
      setEditing((cur) => (cur === id ? null : cur));
      const old = rows.find((r) => r.id === id)?.name;
      const next = name?.trim();
      if (!next || next === old) return;
      await run(commands.setProps([{ node_id: id, json: JSON.stringify({ name: next }) }]));
      void reload();
    },
    [rows, reload],
  );

  const endDrag = useCallback(() => {
    dragId.current = null;
    setDrop(null);
  }, []);

  const performDrop = useCallback(
    async (targetId: string, position: DropPosition) => {
      const id = dragId.current;
      endDrag();
      if (!id) return;
      const t = resolveDrop(rows, id, targetId, position);
      if (!t) return;
      const current = rows.find((r) => r.id === id);
      const ok =
        current?.parent === t.newParent
          ? await run(commands.reorder(id, t.index))
          : await run(commands.reparent(id, t.newParent, t.index));
      if (ok) void reload();
    },
    [rows, reload, endDrag],
  );

  const context = useMemo<RowContext>(
    () => ({
      rows: shown,
      selected,
      collapsed,
      editing,
      drop,
      onSelect: select,
      onToggleCollapse: (id) =>
        setCollapsed((c) => {
          const n = new Set(c);
          if (!n.delete(id)) n.add(id);
          return n;
        }),
      onToggle: (id, key, value) => void toggle(id, key, value),
      onStartRename: setEditing,
      onCommitRename: (id, name) => void commitRename(id, name),
      onDragStart: (id) => {
        dragId.current = id;
      },
      onDragOver: (id, position) => {
        const d = dragId.current;
        const valid = d && resolveDrop(rows, d, id, position);
        setDrop((cur) => {
          const next = valid ? { id, position } : null;
          return cur?.id === next?.id && cur?.position === next?.position ? cur : next;
        });
      },
      onDrop: (id, position) => void performDrop(id, position),
      onDragEnd: endDrag,
    }),
    [shown, selected, collapsed, editing, drop, rows, select, toggle, commitRename, performDrop, endDrag],
  );

  return (
    <div ref={box} className="h-full min-h-0 w-full" role="tree" aria-label="Layers" aria-multiselectable>
      {shown.length === 0 ? (
        <div className="p-2 text-xs text-neutral-500">No layers</div>
      ) : (
        <FixedSizeList
          ref={list}
          height={height}
          width="100%"
          itemCount={shown.length}
          itemSize={ROW_HEIGHT}
          itemData={context}
          itemKey={(i, d) => d.rows[i].id}
          overscanCount={8}
        >
          {Row}
        </FixedSizeList>
      )}
    </div>
  );
}
