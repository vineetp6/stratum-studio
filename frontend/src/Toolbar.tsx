import { useEffect, useRef, useState, type ReactNode } from "react";
import { useViewStore, type PenGroupTool, type ShapeTool, type Tool } from "./viewStore";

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
  pen: svg(<path d="M12 19l7-7-3-3-7 7-1 4zM15 6l3 3M4 20l4-1" />),
  pencil: svg(<path d="M4 20c3-1 4-5 7-8s5 0 9-6" />),
};

const LABELS: Record<Tool, string> = {
  select: "Move", pan: "Hand tool", frame: "Frame", rectangle: "Rectangle", line: "Line",
  arrow: "Arrow", ellipse: "Ellipse", polygon: "Polygon", star: "Star", text: "Text", pen: "Pen", pencil: "Pencil",
};
const KEYS: Partial<Record<Tool, string>> = {
  select: "V", pan: "H", frame: "F", rectangle: "R", line: "L", arrow: "Shift+L", ellipse: "O", text: "T", pen: "P", pencil: "Shift+P",
};

const MOVE_ITEMS: Tool[] = ["select", "pan"];
const SHAPE_ITEMS: ShapeTool[] = ["rectangle", "line", "arrow", "ellipse", "polygon", "star"];

const PEN_ITEMS: PenGroupTool[] = ["pen", "pencil"];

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

const SWATCHES = ["#000000", "#ffffff", "#f24822", "#ffcd29", "#14ae5c", "#0d99ff", "#9747ff"];
const WIDTHS = [1, 2, 4, 8, 16];

function usePopover() {
  const [open, setOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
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
  return { open, setOpen, ref };
}

function ColorPicker() {
  const color = useViewStore((s) => s.drawStroke.color);
  const setDrawStroke = useViewStore((s) => s.setDrawStroke);
  const { open, setOpen, ref } = usePopover();
  return (
    <div ref={ref} className="relative flex items-center">
      <button
        title="Stroke color"
        aria-label="Stroke color"
        aria-haspopup="menu"
        aria-expanded={open}
        className={`${btn(false)} w-8`}
        onClick={() => setOpen((o) => !o)}
      >
        <span className="h-4 w-4 rounded-full ring-1 ring-neutral-400" style={{ backgroundColor: color }} />
      </button>
      {open && (
        <div role="menu" aria-label="Stroke color menu" className="absolute bottom-full left-0 mb-2 flex items-center gap-1 rounded-lg bg-neutral-800 p-2 shadow-xl ring-1 ring-black/40">
          {SWATCHES.map((c) => (
            <button
              key={c}
              role="menuitemradio"
              aria-checked={color.toLowerCase() === c}
              aria-label={`Color ${c}`}
              title={c}
              className={`h-5 w-5 rounded-full ring-1 ${color.toLowerCase() === c ? "ring-2 ring-[#0d99ff]" : "ring-neutral-500"}`}
              style={{ backgroundColor: c }}
              onClick={() => setDrawStroke({ color: c })}
            />
          ))}
          <input
            type="color"
            aria-label="Custom stroke color"
            title="Custom color"
            value={color}
            className="h-5 w-6 cursor-pointer border-0 bg-transparent p-0"
            onChange={(e) => setDrawStroke({ color: e.target.value })}
          />
        </div>
      )}
    </div>
  );
}

function WidthPicker() {
  const width = useViewStore((s) => s.drawStroke.width);
  const setDrawStroke = useViewStore((s) => s.setDrawStroke);
  const { open, setOpen, ref } = usePopover();
  return (
    <div ref={ref} className="relative flex items-center">
      <button
        title="Stroke width"
        aria-label="Stroke width"
        aria-haspopup="menu"
        aria-expanded={open}
        className={`${btn(false)} gap-1 px-2`}
        onClick={() => setOpen((o) => !o)}
      >
        {svg(<path d="M4 7h16M4 12h16M4 18h16" strokeWidth="1" />)}
        <span>{width}px</span>
      </button>
      {open && (
        <div role="menu" aria-label="Stroke width menu" className="absolute bottom-full left-0 mb-2 w-28 rounded-lg bg-neutral-800 p-1 shadow-xl ring-1 ring-black/40">
          {WIDTHS.map((w) => (
            <button
              key={w}
              role="menuitemradio"
              aria-checked={width === w}
              aria-label={`${w} px`}
              className="flex w-full items-center gap-2 rounded px-2 py-1.5 text-left text-xs hover:bg-[#0d99ff]"
              onClick={() => {
                setDrawStroke({ width: w });
                setOpen(false);
              }}
            >
              <span className="w-3 text-center">{width === w ? "✓" : ""}</span>
              <span className="flex-1">{w} px</span>
              <span className="w-8 rounded-full bg-current" style={{ height: Math.min(w, 8) }} />
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

const DRAW_ICON = svg(<path d="M3 17c3-6 5-6 7-2s4 2 6-4l2-4M17 20l4-4" />);
const DESIGN_ICON = svg(<><rect x="3" y="3" width="13" height="13" rx="1" /><path d="M13 13l8 3-3 1.5L16 21z" /></>);

function ModeToggle() {
  const mode = useViewStore((s) => s.mode);
  const setMode = useViewStore((s) => s.setMode);
  const item = (m: "draw" | "design", label: string, icon: ReactNode) => (
    <button
      title={label}
      aria-label={label}
      aria-pressed={mode === m}
      className={`flex h-7 w-8 items-center justify-center rounded-md ${mode === m ? "bg-neutral-100 text-neutral-900" : "text-neutral-200 hover:bg-neutral-700"}`}
      onClick={() => setMode(m)}
    >
      {icon}
    </button>
  );
  return (
    <div role="group" aria-label="Mode" className="flex items-center gap-0.5 rounded-lg bg-neutral-900 p-0.5">
      {item("draw", "Draw mode", DRAW_ICON)}
      {item("design", "Design mode", DESIGN_ICON)}
    </div>
  );
}

export function Toolbar() {
  const lastShape = useViewStore((s) => s.lastShape);
  const lastPenTool = useViewStore((s) => s.lastPenTool);
  const mode = useViewStore((s) => s.mode);
  const tool = useViewStore((s) => s.tool);
  const prototypeMode = useViewStore((s) => s.panelTab === "prototype");
  const moveCurrent: Tool = tool === "pan" ? "pan" : "select";
  return (
    <div
      role="toolbar"
      aria-label="Tools"
      className="absolute bottom-4 left-1/2 flex -translate-x-1/2 items-center gap-1 rounded-xl bg-neutral-800 p-1.5 text-xs text-neutral-100 shadow-lg ring-1 ring-black/40"
      onPointerDown={(e) => e.stopPropagation()}
    >
      {prototypeMode ? (
        <>
          <ToolButton tool="select" />
          <ToolButton tool="pan" />
        </>
      ) : mode === "design" ? (
        <>
          <Group name="Move" items={MOVE_ITEMS} current={moveCurrent} />
          <ToolButton tool="frame" />
          <Group name="Shape" items={SHAPE_ITEMS} current={lastShape} />
          <Group name="Pen" items={PEN_ITEMS} current={lastPenTool} />
          <ToolButton tool="text" />
        </>
      ) : (
        <>
          <ToolButton tool="select" />
          <ToolButton tool="pencil" />
          <ColorPicker />
          <WidthPicker />
        </>
      )}
      {!prototypeMode && (
        <>
          <div role="separator" aria-orientation="vertical" className="mx-1 h-5 w-px bg-neutral-600" />
          <ModeToggle />
        </>
      )}
    </div>
  );
}
