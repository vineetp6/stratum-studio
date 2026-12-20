import { useEffect, useRef, useState, type ReactNode } from "react";
import { useViewStore, type ShapeTool, type Tool } from "./viewStore";

const svg = (children: ReactNode) => (
  <svg width="18" height="18" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.8" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    {children}
  </svg>
);

const ICONS: Record<Tool, ReactNode> = {
  select: svg(<path d="M5 3l14 7-6 2-2 6z" />),
  pan: svg(<path d="M8 12V5a1.5 1.5 0 013 0v6m0-1V4a1.5 1.5 0 013 0v7m0-5a1.5 1.5 0 013 0v8a6 6 0 01-6 6h-1a6 6 0 01-5-3l-3-5a1.5 1.5 0 012.5-1.5L8 14" />),
  frame: svg(<path d="M9 3v18M15 3v18M3 9h18M3 15h18" />),
  rectangle: svg(<rect x="4" y="4" width="16" height="16" rx="1" />),
  line: svg(<path d="M5 19L19 5" />),
  arrow: svg(<path d="M5 19L19 5M10 5h9v9" />),
  ellipse: svg(<circle cx="12" cy="12" r="8" />),
  polygon: svg(<path d="M12 3l9 7-3.5 11h-11L3 10z" />),
  star: svg(<path d="M12 3l2.6 5.6 6.1.7-4.5 4.2 1.2 6L12 16.5 6.6 19.5l1.2-6L3.3 9.3l6.1-.7z" />),
  text: svg(<path d="M5 6V4h14v2M12 4v16M9 20h6" />),
};

const LABELS: Record<Tool, string> = {
  select: "Move", pan: "Hand tool", frame: "Frame", rectangle: "Rectangle", line: "Line",
  arrow: "Arrow", ellipse: "Ellipse", polygon: "Polygon", star: "Star", text: "Text",
};
const KEYS: Partial<Record<Tool, string>> = {
  select: "V", pan: "H", frame: "F", rectangle: "R", line: "L", arrow: "Shift+L", ellipse: "O", text: "T",
};

const MOVE_ITEMS: Tool[] = ["select", "pan"];
const SHAPE_ITEMS: ShapeTool[] = ["rectangle", "line", "arrow", "ellipse", "polygon", "star"];

const btn = (active: boolean) =>
  `flex h-8 items-center justify-center rounded-md ${active ? "bg-[#0d99ff] text-white" : "text-neutral-200 hover:bg-neutral-700"}`;

function ToolButton({ tool, icon }: { tool: Tool; icon?: Tool }) {
  const active = useViewStore((s) => s.tool === tool);
  const setTool = useViewStore((s) => s.setTool);
  const k = KEYS[tool];
  return (
    <button
      title={k ? `${LABELS[tool]} (${k})` : LABELS[tool]}
      aria-label={LABELS[tool]}
      aria-pressed={active}
      className={`${btn(active)} w-8`}
      onClick={() => setTool(tool)}
    >
      {ICONS[icon ?? tool]}
    </button>
  );
}

function Group<T extends Tool>({ items, current, name }: { items: T[]; current: T; name: string }) {
  const tool = useViewStore((s) => s.tool);
  const setTool = useViewStore((s) => s.setTool);
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  const active = (items as Tool[]).includes(tool);

  useEffect(() => {
    if (!open) return;
    const onDown = (e: PointerEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) setOpen(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setOpen(false);
    };
    document.addEventListener("pointerdown", onDown);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("pointerdown", onDown);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);

  const k = KEYS[current];
  return (
    <div ref={ref} className="relative flex items-center">
      <button
        title={k ? `${LABELS[current]} (${k})` : LABELS[current]}
        aria-label={name}
        aria-pressed={active}
        className={`${btn(active)} w-8 rounded-r-none`}
        onClick={() => setTool(current)}
      >
        {ICONS[current]}
      </button>
      <button
        title={`${name} options`}
        aria-label={`${name} options`}
        aria-haspopup="menu"
        aria-expanded={open}
        className={`${btn(active)} w-4 rounded-l-none`}
        onClick={() => setOpen((o) => !o)}
      >
        <svg width="10" height="10" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="3" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
          <path d="M6 9l6 6 6-6" />
        </svg>
      </button>
      {open && (
        <div role="menu" aria-label={`${name} menu`} className="absolute bottom-full left-0 mb-2 w-48 rounded-lg bg-neutral-800 p-1 shadow-xl ring-1 ring-black/40">
          {items.map((t) => (
            <button
              key={t}
              role="menuitemradio"
              aria-checked={tool === t}
              className="flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-xs hover:bg-[#0d99ff]"
              onClick={() => {
                setTool(t);
                setOpen(false);
              }}
            >
              <span className="w-3 text-center">{tool === t ? "✓" : ""}</span>
              {ICONS[t]}
              <span className="flex-1">{LABELS[t]}</span>
              <span className="text-neutral-400">{KEYS[t]}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

export function Toolbar() {
  const lastShape = useViewStore((s) => s.lastShape);
  const tool = useViewStore((s) => s.tool);
  const moveCurrent: Tool = tool === "pan" ? "pan" : "select";
  return (
    <div
      role="toolbar"
      aria-label="Tools"
      className="absolute bottom-4 left-1/2 flex -translate-x-1/2 items-center gap-1 rounded-xl bg-neutral-800 p-1.5 text-xs text-neutral-100 shadow-lg ring-1 ring-black/40"
      onPointerDown={(e) => e.stopPropagation()}
    >
      <Group name="Move" items={MOVE_ITEMS} current={moveCurrent} />
      <ToolButton tool="frame" />
      <Group name="Shape" items={SHAPE_ITEMS} current={lastShape} />
      <ToolButton tool="text" />
    </div>
  );
}
