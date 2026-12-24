import { useCallback, useEffect, useMemo, useState, type ReactNode } from "react";
import {
  commands,
  events,
  type AlignKind,
  type AlignTarget,
  type LayerNode,
  type LayoutAxis,
  type PlaceholderKind,
  type RenameMode,
} from "./bindings";
import { safe } from "./safe";
import { useViewStore } from "./viewStore";

type Section = "Align" | "Organise" | "Content" | "Export";

interface ToolDef {
  id: string;
  section: Section;
  name: string;
  description: string;
  icon: string;
  /** Why the tool is unavailable, or null when it can run. */
  blocked: (ctx: Ctx) => string | null;
  run?: (ctx: Ctx) => void | Promise<void>;
}

interface Ctx {
  count: number;
  frames: number;
  texts: number;
  to: AlignTarget;
}

const need = (n: number) => (c: Ctx) => (c.count >= n ? null : `Select at least ${n} layer${n > 1 ? "s" : ""}`);

const ALIGNS: { kind: AlignKind; name: string; icon: string }[] = [
  { kind: "left", name: "Align left", icon: "⇤" },
  { kind: "centerH", name: "Align horizontal centres", icon: "↔" },
  { kind: "right", name: "Align right", icon: "⇥" },
  { kind: "top", name: "Align top", icon: "⤒" },
  { kind: "centerV", name: "Align vertical middles", icon: "↕" },
  { kind: "bottom", name: "Align bottom", icon: "⤓" },
];

const TOOLS: ToolDef[] = [
  ...ALIGNS.map(
    (a): ToolDef => ({
      id: `align-${a.kind}`,
      section: "Align",
      name: a.name,
      description: "Align the selection",
      icon: a.icon,
      blocked: (c) => (c.to === "parent" ? need(1)(c) : need(2)(c)),
      run: async (c) => void (await safe(commands.alignSelection(a.kind, c.to))),
    }),
  ),
  ...(["horizontal", "vertical"] as LayoutAxis[]).map(
    (axis): ToolDef => ({
      id: `distribute-${axis}`,
      section: "Align",
      name: `Distribute ${axis}ly`,
      description: "Even out the gaps between 3 or more layers",
      icon: axis === "horizontal" ? "⇔" : "⇕",
      blocked: need(3),
      run: async () => void (await safe(commands.distributeSelection(axis))),
    }),
  ),
  ...(["horizontal", "vertical"] as LayoutAxis[]).map(
    (axis): ToolDef => ({
      id: `flip-${axis}`,
      section: "Align",
      name: `Flip ${axis}ly`,
      description: "Mirror the selection",
      icon: axis === "horizontal" ? "⇋" : "⥮",
      blocked: need(1),
      run: async () => void (await safe(commands.flipSelection(axis))),
    }),
  ),
  {
    id: "tidy-up",
    section: "Align",
    name: "Tidy up",
    description: "Space the selection evenly in rows or columns",
    icon: "▦",
    blocked: need(2),
    run: async () => void (await safe(commands.tidyUpSelection())),
  },
  {
    id: "group",
    section: "Organise",
    name: "Group selection",
    description: "Wrap the selected layers in a frame",
    icon: "▣",
    blocked: need(1),
    run: async () => void (await safe(commands.groupSelection())),
  },
  {
    id: "ungroup",
    section: "Organise",
    name: "Ungroup",
    description: "Move the children of selected frames out",
    icon: "▢",
    blocked: (c) => (c.frames > 0 ? null : "Select a frame"),
    run: async () => void (await safe(commands.ungroupSelection())),
  },
  {
    id: "rename",
    section: "Organise",
    name: "Rename layers…",
    description: "Replace, prefix, suffix or number layer names",
    icon: "✎",
    blocked: need(1),
  },
  {
    id: "placeholder",
    section: "Content",
    name: "Fill with placeholder text",
    description: "Replace the content of selected text layers",
    icon: "¶",
    blocked: (c) => (c.texts > 0 ? null : "Select a text layer"),
  },
  {
    id: "export-all",
    section: "Export",
    name: "Export all frames as PNG",
    description: "Write every top-level frame to a folder",
    icon: "⭳",
    blocked: () => null,
  },
];

const SECTIONS: Section[] = ["Align", "Organise", "Content", "Export"];

type RenameKind = RenameMode["type"];

/** The name a layer gets under `mode`. `index` is its position in the selection. */
export function renamePreview(names: string[], mode: RenameMode): string[] {
  return names.map((name, i) => {
    switch (mode.type) {
      case "Replace": {
        if (mode.find === "") return name;
        if (mode.case_sensitive) return name.split(mode.find).join(mode.replace);
        const re = new RegExp(mode.find.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"), "gi");
        return name.replace(re, () => mode.replace);
      }
      case "Prefix":
        return mode.prefix + name;
      case "Suffix":
        return name + mode.suffix;
      case "Number":
        return mode.pattern.split("{n}").join(String(mode.start + i));
    }
  });
}

const btn =
  "flex w-full items-center gap-2 rounded px-2 py-1 text-left text-xs enabled:hover:bg-neutral-800 disabled:cursor-not-allowed disabled:text-neutral-600";
const field = "w-full rounded bg-neutral-800 px-2 py-1 text-xs text-neutral-200";

export function ToolsPanel() {
  const selection = useViewStore((s) => s.selection);
  const [rows, setRows] = useState<LayerNode[]>([]);
  const [query, setQuery] = useState("");
  const [to, setTo] = useState<AlignTarget>("selection");
  const [open, setOpen] = useState<string | null>(null);
  const [scale, setScale] = useState(1);
  const [message, setMessage] = useState<string | null>(null);

  const reload = useCallback(async () => {
    try {
      setRows(await commands.layerTree());
    } catch {
      /* no backend: keep current rows */
    }
  }, []);

  useEffect(() => {
    void reload();
  }, [reload, selection]);

  useEffect(() => {
    let off: (() => void) | undefined;
    let cancelled = false;
    try {
      events.sceneChanged
        .listen(() => void reload())
        .then((u) => (cancelled ? u() : (off = u)))
        .catch(() => {});
    } catch {
      /* no event bridge */
    }
    return () => {
      cancelled = true;
      off?.();
    };
  }, [reload]);

  const selected = useMemo(() => rows.filter((r) => selection.includes(r.id)), [rows, selection]);
  const ctx: Ctx = {
    count: selection.length,
    frames: selected.filter((r) => r.kind === "frame").length,
    texts: selected.filter((r) => r.kind === "text").length,
    to,
  };

  const q = query.trim().toLowerCase();
  const visible = TOOLS.filter((t) => !q || `${t.name} ${t.description}`.toLowerCase().includes(q));

  const toggle = (id: string) => setOpen((o) => (o === id ? null : id));

  const exportAll = async () => {
    const folder = await safe(commands.pickFolder());
    if (!folder) return;
    const n = await safe(commands.exportAllFrames(folder, scale));
    if (n !== undefined) setMessage(`Exported ${n} frame${n === 1 ? "" : "s"}`);
  };

  const detail = (t: ToolDef): ReactNode => {
    if (open !== t.id) return null;
    if (t.id === "rename") return <RenameForm names={selected.map((r) => r.name)} />;
    if (t.id === "placeholder") return <PlaceholderForm onDone={setMessage} />;
    if (t.id === "export-all")
      return (
        <div className="flex items-center gap-2 px-2 py-1">
          <select aria-label="Export scale" className={field} value={scale} onChange={(e) => setScale(Number(e.target.value))}>
            <option value={1}>1x</option>
            <option value={2}>2x</option>
          </select>
          <button type="button" className="rounded bg-neutral-700 px-2 py-1 text-xs hover:bg-neutral-600" onClick={() => void exportAll()}>
            Choose folder…
          </button>
        </div>
      );
    return null;
  };

  return (
    <div className="flex h-full flex-col overflow-y-auto" data-testid="tools-panel">
      <div className="p-3 pb-1">Tools</div>
      <div className="px-3 pb-2">
        <input
          type="search"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Search tools"
          aria-label="Search tools"
          className="w-full rounded bg-neutral-800 px-2 py-1 text-xs placeholder:text-neutral-500"
        />
      </div>
      {message && (
        <p className="px-3 pb-2 text-xs text-emerald-400" role="status" data-testid="tools-message">
          {message}
        </p>
      )}
      {visible.length === 0 && <p className="px-3 text-xs text-neutral-500">No tools match</p>}
      {SECTIONS.map((section) => {
        const items = visible.filter((t) => t.section === section);
        if (items.length === 0) return null;
        return (
          <section key={section} className="px-2 pb-2" aria-label={section}>
            <h3 className="px-1 pb-1 text-[10px] uppercase tracking-wide text-neutral-500">{section}</h3>
            {section === "Align" && (
              <div className="flex gap-1 px-1 pb-1 text-xs" role="group" aria-label="Align to">
                <span className="text-neutral-500">Align to:</span>
                {(["selection", "parent"] as AlignTarget[]).map((v) => (
                  <button
                    key={v}
                    type="button"
                    aria-pressed={to === v}
                    onClick={() => setTo(v)}
                    className={`rounded px-1.5 ${to === v ? "bg-neutral-700 text-white" : "text-neutral-400 hover:bg-neutral-800"}`}
                  >
                    {v === "selection" ? "Selection" : "Parent"}
                  </button>
                ))}
              </div>
            )}
            {items.map((t) => {
              const why = t.blocked(ctx);
              return (
                <div key={t.id}>
                  <button
                    type="button"
                    className={btn}
                    disabled={why !== null}
                    title={why ?? t.description}
                    aria-label={t.name}
                    aria-expanded={t.run ? undefined : open === t.id}
                    onClick={() => (t.run ? void t.run(ctx) : toggle(t.id))}
                  >
                    <span aria-hidden className="w-4 text-center">
                      {t.icon}
                    </span>
                    <span className="flex flex-col">
                      <span>{t.name}</span>
                      <span className="text-[10px] text-neutral-500">{t.description}</span>
                    </span>
                  </button>
                  {detail(t)}
                </div>
              );
            })}
          </section>
        );
      })}
    </div>
  );
}

function RenameForm({ names }: { names: string[] }) {
  const [kind, setKind] = useState<RenameKind>("Replace");
  const [find, setFind] = useState("");
  const [replace, setReplace] = useState("");
  const [caseSensitive, setCaseSensitive] = useState(false);
  const [text, setText] = useState("");
  const [pattern, setPattern] = useState("Layer {n}");
  const [start, setStart] = useState(1);

  const mode: RenameMode =
    kind === "Replace"
      ? { type: "Replace", find, replace, case_sensitive: caseSensitive }
      : kind === "Prefix"
        ? { type: "Prefix", prefix: text }
        : kind === "Suffix"
          ? { type: "Suffix", suffix: text }
          : { type: "Number", pattern, start };

  const preview = renamePreview(names, mode).slice(0, 3);

  return (
    <form
      className="flex flex-col gap-1 px-2 py-1"
      aria-label="Rename layers"
      onSubmit={(e) => {
        e.preventDefault();
        void safe(commands.renameLayers(mode));
      }}
    >
      <select aria-label="Rename mode" className={field} value={kind} onChange={(e) => setKind(e.target.value as RenameKind)}>
        <option value="Replace">Replace</option>
        <option value="Prefix">Prefix</option>
        <option value="Suffix">Suffix</option>
        <option value="Number">Number</option>
      </select>
      {kind === "Replace" && (
        <>
          <input aria-label="Find" className={field} placeholder="Find" value={find} onChange={(e) => setFind(e.target.value)} />
          <input aria-label="Replace with" className={field} placeholder="Replace with" value={replace} onChange={(e) => setReplace(e.target.value)} />
          <label className="flex items-center gap-1 text-xs text-neutral-400">
            <input type="checkbox" checked={caseSensitive} onChange={(e) => setCaseSensitive(e.target.checked)} />
            Match case
          </label>
        </>
      )}
      {(kind === "Prefix" || kind === "Suffix") && (
        <input aria-label={kind} className={field} placeholder={kind} value={text} onChange={(e) => setText(e.target.value)} />
      )}
      {kind === "Number" && (
        <>
          <input aria-label="Pattern" className={field} placeholder="Layer {n}" value={pattern} onChange={(e) => setPattern(e.target.value)} />
          <input aria-label="Start at" type="number" className={field} value={start} onChange={(e) => setStart(Math.trunc(Number(e.target.value)) || 0)} />
        </>
      )}
      <ul aria-label="Preview" className="text-[10px] text-neutral-400" data-testid="rename-preview">
        {preview.map((n, i) => (
          <li key={i}>{n}</li>
        ))}
      </ul>
      <button type="submit" className="self-start rounded bg-blue-600 px-2 py-1 text-xs hover:bg-blue-500">
        Apply
      </button>
    </form>
  );
}

function PlaceholderForm({ onDone }: { onDone: (m: string) => void }) {
  const [kind, setKind] = useState<PlaceholderKind>("sentence");
  return (
    <div className="flex items-center gap-2 px-2 py-1">
      <select aria-label="Placeholder kind" className={field} value={kind} onChange={(e) => setKind(e.target.value as PlaceholderKind)}>
        <option value="sentence">Sentence</option>
        <option value="paragraph">Paragraph</option>
        <option value="name">Name</option>
        <option value="number">Number</option>
      </select>
      <button
        type="button"
        className="rounded bg-blue-600 px-2 py-1 text-xs hover:bg-blue-500"
        onClick={async () => {
          const n = await safe(commands.fillPlaceholderText(kind, null));
          if (n !== undefined) onDone(`Filled ${n} text layer${n === 1 ? "" : "s"}`);
        }}
      >
        Fill
      </button>
    </div>
  );
}
