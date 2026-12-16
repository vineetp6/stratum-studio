import { commands } from "./bindings";
import { useViewStore, type Tool } from "./viewStore";

const TOOLS: { tool: Tool; label: string; key: string }[] = [
  { tool: "select", label: "Select", key: "V" },
  { tool: "pan", label: "Pan", key: "H" },
  { tool: "frame", label: "Frame", key: "F" },
  { tool: "rectangle", label: "Rectangle", key: "R" },
  { tool: "ellipse", label: "Ellipse", key: "O" },
  { tool: "text", label: "Text", key: "T" },
];

export function Toolbar() {
  const tool = useViewStore((s) => s.tool);
  const setTool = useViewStore((s) => s.setTool);
  return (
    <div
      role="toolbar"
      aria-label="Tools"
      className="absolute left-1/2 top-3 flex -translate-x-1/2 items-center gap-1 rounded bg-neutral-800 p-1 text-xs"
      onPointerDown={(e) => e.stopPropagation()}
    >
      {TOOLS.map((t) => (
        <button
          key={t.tool}
          title={`${t.label} (${t.key})`}
          aria-pressed={tool === t.tool}
          className={`rounded px-2 py-1 ${tool === t.tool ? "bg-blue-600" : "hover:bg-neutral-700"}`}
          onClick={() => setTool(t.tool)}
        >
          {t.label}
        </button>
      ))}
      <span className="mx-1 h-4 w-px bg-neutral-600" />
      <button title="Undo (Ctrl+Z)" className="rounded px-2 py-1 hover:bg-neutral-700" onClick={() => void commands.undo()}>
        Undo
      </button>
      <button title="Redo (Ctrl+Shift+Z)" className="rounded px-2 py-1 hover:bg-neutral-700" onClick={() => void commands.redo()}>
        Redo
      </button>
    </div>
  );
}
