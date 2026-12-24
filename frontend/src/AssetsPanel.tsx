import { useCallback, useEffect, useMemo, useState } from "react";
import { commands, events, type ColorStyleInfo, type ComponentInfo, type StylesInfo, type TextStyleEntry } from "./bindings";
import { safe } from "./safe";
import { useViewStore } from "./viewStore";
import { screenToWorld } from "./viewport";

export const COMPONENT_DRAG_TYPE = "application/x-stratum-component";
const THUMB = 48;

/** Group name of a component: the part of the name before the first "/", or null. */
export function groupOf(name: string): string | null {
  const i = name.indexOf("/");
  return i > 0 ? name.slice(0, i).trim() : null;
}

/** Name shown inside its group ("Button/Primary" → "Primary"). */
export function leafName(name: string): string {
  const i = name.indexOf("/");
  return i > 0 ? name.slice(i + 1).trim() || name : name;
}

export interface ComponentGroup {
  group: string | null;
  items: ComponentInfo[];
}

/** Groups components by name prefix. Ungrouped components come first; groups sort by name. */
export function groupComponents(list: ComponentInfo[]): ComponentGroup[] {
  const map = new Map<string | null, ComponentInfo[]>();
  for (const c of list) {
    const g = groupOf(c.name);
    map.set(g, [...(map.get(g) ?? []), c]);
  }
  const groups = [...map.entries()].map(([group, items]) => ({ group, items }));
  return groups.sort((a, b) => (a.group === null ? -1 : b.group === null ? 1 : a.group.localeCompare(b.group)));
}

const matches = (name: string, q: string) => name.toLowerCase().includes(q.trim().toLowerCase());

/** Line height as a multiple of the size; 1.2 is the automatic default. */
export function textStyleSummary(t: TextStyleEntry): string {
  const lh = t.line_height === 1.2 ? "Auto" : String(Math.round(t.font_size * t.line_height * 100) / 100);
  return `${t.name} · ${Math.round(t.font_size * 100) / 100}/${lh}`;
}

/** World point at the centre of the visible canvas. */
export function viewportCentre() {
  const s = useViewStore.getState();
  return screenToWorld(s.viewport, s.canvasSize.w / 2, s.canvasSize.h / 2);
}

/** Inserts an instance centred on (cx, cy) and selects it. */
export async function insertInstance(c: ComponentInfo, cx: number, cy: number) {
  const id = await safe(commands.createInstance(c.id, cx - c.w / 2, cy - c.h / 2));
  if (id) {
    useViewStore.getState().setSelection([id]);
    await safe(commands.setSelection([id]));
  }
  return id;
}

/** Makes a component from the current selection. Does nothing without a selection. */
export async function createComponentFromSelection() {
  const sel = useViewStore.getState().selection;
  if (sel.length === 0) return undefined;
  return safe(commands.createComponent(sel));
}

// Thumbnails are cached by component id and dropped when the scene changes.
const thumbs = new Map<string, Promise<string | null>>();

function toBytes(data: unknown): Uint8Array | null {
  if (data instanceof ArrayBuffer) return new Uint8Array(data);
  if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength) as ArrayBuffer);
  if (Array.isArray(data)) return new Uint8Array(data as number[]);
  return null;
}

function loadThumb(c: ComponentInfo): Promise<string | null> {
  let p = thumbs.get(c.id);
  if (!p) {
    const scale = Math.min(2, (THUMB * 2) / Math.max(1, c.w, c.h));
    p = (async () => {
      try {
        const r = await commands.renderFramePng(c.id, scale);
        if (r.status !== "ok") return null;
        const bytes = toBytes(r.data);
        if (!bytes) return null;
        return URL.createObjectURL(new Blob([bytes as BlobPart], { type: "image/png" }));
      } catch {
        return null; // GPU unavailable or no backend: show the placeholder
      }
    })();
    thumbs.set(c.id, p);
  }
  return p;
}

function clearThumbs() {
  for (const p of thumbs.values()) void p.then((u) => u && URL.revokeObjectURL?.(u));
  thumbs.clear();
}

function Thumb({ c, version }: { c: ComponentInfo; version: number }) {
  const [url, setUrl] = useState<string | null>(null);
  useEffect(() => {
    let live = true;
    void loadThumb(c).then((u) => live && setUrl(u));
    return () => {
      live = false;
    };
  }, [c, version]);
  return (
    <div className="flex shrink-0 items-center justify-center overflow-hidden rounded bg-neutral-800" style={{ width: THUMB, height: THUMB }} data-testid={`thumb-${c.id}`}>
      {url ? <img src={url} alt="" className="max-h-full max-w-full object-contain" draggable={false} /> : <span className="text-neutral-600" aria-hidden="true">◇</span>}
    </div>
  );
}

type Target = { kind: "component"; c: ComponentInfo } | { kind: "color"; s: ColorStyleInfo } | { kind: "text"; s: TextStyleEntry };

function InlineName({ initial, label, onDone }: { initial: string; label: string; onDone: (name: string | null) => void }) {
  return (
    <input
      autoFocus
      defaultValue={initial}
      aria-label={label}
      className="min-w-0 flex-1 rounded bg-neutral-700 px-1 text-xs"
      onClick={(e) => e.stopPropagation()}
      onFocus={(e) => e.currentTarget.select()}
      onBlur={(e) => onDone(e.currentTarget.value)}
      onKeyDown={(e) => {
        if (e.key === "Enter") onDone(e.currentTarget.value);
        else if (e.key === "Escape") onDone(null);
        e.stopPropagation();
      }}
    />
  );
}

function SectionHeader({ title, action }: { title: string; action?: React.ReactNode }) {
  return (
    <div className="mt-2 flex items-center justify-between px-3 py-1 text-xs font-semibold text-neutral-300">
      <span>{title}</span>
      {action}
    </div>
  );
}

export function AssetsPanel() {
  const [components, setComponents] = useState<ComponentInfo[]>([]);
  const [styles, setStyles] = useState<StylesInfo>({ colors: [], texts: [] });
  const [query, setQuery] = useState("");
  const [version, setVersion] = useState(0);
  const [menu, setMenu] = useState<{ x: number; y: number; target: Target } | null>(null);
  const [renaming, setRenaming] = useState<string | null>(null);
  const [sizeEdit, setSizeEdit] = useState<string | null>(null);
  const [colorEdit, setColorEdit] = useState<string | null>(null);

  const reload = useCallback(async () => {
    try {
      const [c, s] = await Promise.all([commands.listComponents(), commands.getStyles()]);
      setComponents(c);
      setStyles(s);
    } catch {
      /* no backend: keep what is shown */
    }
  }, []);

  useEffect(() => {
    void reload();
    let off: (() => void) | undefined;
    let cancelled = false;
    events.sceneChanged
      .listen(() => {
        clearThumbs();
        setVersion((v) => v + 1);
        void reload();
      })
      .then((u) => (cancelled ? u() : (off = u)))
      .catch(() => {});
    return () => {
      cancelled = true;
      off?.();
    };
  }, [reload]);

  useEffect(() => {
    if (!menu) return;
    const close = () => setMenu(null);
    window.addEventListener("pointerdown", close);
    window.addEventListener("keydown", close);
    return () => {
      window.removeEventListener("pointerdown", close);
      window.removeEventListener("keydown", close);
    };
  }, [menu]);

  const shownComponents = useMemo(() => components.filter((c) => matches(c.name, query)), [components, query]);
  const groups = useMemo(() => groupComponents(shownComponents), [shownComponents]);
  const colors = useMemo(() => styles.colors.filter((s) => matches(s.name, query)), [styles, query]);
  const texts = useMemo(() => styles.texts.filter((s) => matches(s.name, query)), [styles, query]);

  const selection = () => useViewStore.getState().selection;

  const insert = (c: ComponentInfo) => {
    const p = viewportCentre();
    void insertInstance(c, p.x, p.y);
  };

  const createStyle = async (kind: "color" | "text") => {
    const from = selection()[0] ?? null;
    const n = (kind === "color" ? styles.colors.length : styles.texts.length) + 1;
    const name = kind === "color" ? `Color ${n}` : `Text style ${n}`;
    const id = await safe(kind === "color" ? commands.createColorStyle(name, from) : commands.createTextStyle(name, from));
    await reload();
    if (id) setRenaming(id);
  };

  const applyColor = async (s: ColorStyleInfo, slot: "fill" | "stroke") => {
    const sel = selection();
    if (sel.length) await safe(commands.applyStyle(sel, s.id, slot));
  };

  const applyText = async (s: TextStyleEntry) => {
    const sel = selection();
    if (sel.length) await safe(commands.applyStyle(sel, s.id, "text"));
  };

  const commitStyleName = async (id: string, old: string, name: string | null) => {
    setRenaming(null);
    const next = name?.trim();
    if (next && next !== old) await safe(commands.renameStyle(id, next));
    await reload();
  };

  const commitComponentName = async (c: ComponentInfo, name: string | null) => {
    setRenaming(null);
    const next = name?.trim();
    if (next && next !== c.name) await safe(commands.setProps([{ node_id: c.id, json: JSON.stringify({ name: next }) }]));
    await reload();
  };

  const openMenu = (e: React.MouseEvent, target: Target) => {
    e.preventDefault();
    setMenu({ x: e.clientX, y: e.clientY, target });
  };

  const item = (label: string, run: () => void) => (
    <button
      key={label}
      role="menuitem"
      className="block w-full px-3 py-1 text-left hover:bg-neutral-700"
      onPointerDown={(e) => e.stopPropagation()}
      onClick={() => {
        setMenu(null);
        run();
      }}
    >
      {label}
    </button>
  );

  const menuItems = (t: Target) => {
    if (t.kind === "component") {
      const c = t.c;
      return [
        item("Rename", () => setRenaming(c.id)),
        item("Update instances", () => void safe(commands.updateInstances(c.id))),
        item("Go to main component", () => void goToMain(c)),
        item("Delete component", () => void safe(commands.deleteNodes([c.id]))),
      ];
    }
    const rename = item("Rename", () => setRenaming(t.s.id));
    const del = item("Delete", () => void safe(commands.deleteStyle(t.s.id)));
    const edit = item("Edit", () => (t.kind === "color" ? setColorEdit(t.s.id) : setSizeEdit(t.s.id)));
    return [rename, edit, del];
  };

  const goToMain = async (c: ComponentInfo) => {
    const main = await safe(commands.goToMain(c.id));
    if (main) {
      useViewStore.getState().setSelection([main]);
      await safe(commands.setSelection([main]));
    }
  };

  const plus = (label: string, onClick: () => void) => (
    <button aria-label={label} title={label} className="rounded px-1.5 text-neutral-400 hover:bg-neutral-700" onClick={onClick}>
      +
    </button>
  );

  return (
    <div className="flex h-full flex-col" data-testid="assets-panel">
      <div className="p-3 pb-1">Assets</div>
      <div className="px-3 pb-2">
        <input
          type="search"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          placeholder="Search assets"
          aria-label="Search assets"
          className="w-full rounded bg-neutral-800 px-2 py-1 text-xs placeholder:text-neutral-500"
        />
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto pb-3 text-xs">
        <SectionHeader
          title="Components"
          action={
            <button
              aria-label="Create component"
              title="Create component (Ctrl+Alt+K)"
              className="rounded px-1.5 text-neutral-400 hover:bg-neutral-700"
              onClick={() => void createComponentFromSelection()}
            >
              ◇+
            </button>
          }
        />
        {shownComponents.length === 0 && <p className="px-3 text-neutral-500">{components.length === 0 ? "No components yet" : "No matches"}</p>}
        {groups.map((g) => (
          <div key={g.group ?? "(none)"} data-testid={g.group ? `group-${g.group}` : "group-ungrouped"}>
            {g.group && <div className="px-3 pt-1 text-neutral-500">{g.group}</div>}
            {g.items.map((c) => (
              <div
                key={c.id}
                role="button"
                tabIndex={0}
                data-testid={`component-${c.id}`}
                draggable={renaming !== c.id}
                className="flex cursor-pointer items-center gap-2 px-3 py-1 hover:bg-neutral-800"
                onClick={() => renaming !== c.id && insert(c)}
                onKeyDown={(e) => e.key === "Enter" && renaming !== c.id && insert(c)}
                onDragStart={(e) => {
                  e.dataTransfer.effectAllowed = "copy";
                  e.dataTransfer.setData(COMPONENT_DRAG_TYPE, c.id);
                }}
                onContextMenu={(e) => openMenu(e, { kind: "component", c })}
              >
                <Thumb c={c} version={version} />
                {renaming === c.id ? (
                  <InlineName initial={c.name} label="Component name" onDone={(n) => void commitComponentName(c, n)} />
                ) : (
                  <span className="min-w-0 flex-1 truncate">{g.group ? leafName(c.name) : c.name}</span>
                )}
              </div>
            ))}
          </div>
        ))}

        <SectionHeader title="Colour styles" action={plus("Create colour style", () => void createStyle("color"))} />
        {colors.length === 0 && <p className="px-3 text-neutral-500">{styles.colors.length === 0 ? "No colour styles" : "No matches"}</p>}
        {colors.map((s) => (
          <div
            key={s.id}
            data-testid={`color-style-${s.id}`}
            role="button"
            tabIndex={0}
            className="flex cursor-pointer items-center gap-2 px-3 py-1 hover:bg-neutral-800"
            onClick={(e) => void applyColor(s, e.altKey ? "stroke" : "fill")}
            onContextMenu={(e) => openMenu(e, { kind: "color", s })}
          >
            {colorEdit === s.id ? (
              <input
                type="color"
                aria-label="Edit colour"
                value={s.color.slice(0, 7)}
                autoFocus
                onClick={(e) => e.stopPropagation()}
                onBlur={() => setColorEdit(null)}
                onChange={(e) => void safe(commands.updateColorStyle(s.id, { name: null, color: e.target.value + s.color.slice(7) }))}
              />
            ) : (
              <span className="h-5 w-5 shrink-0 rounded border border-neutral-600" style={{ background: s.color }} aria-hidden="true" />
            )}
            {renaming === s.id ? (
              <InlineName initial={s.name} label="Style name" onDone={(n) => void commitStyleName(s.id, s.name, n)} />
            ) : (
              <span className="min-w-0 flex-1 truncate">{s.name}</span>
            )}
            <button
              aria-label={`Apply ${s.name} as stroke`}
              title="Apply as stroke"
              className="rounded px-1 text-neutral-500 hover:bg-neutral-700"
              onClick={(e) => {
                e.stopPropagation();
                void applyColor(s, "stroke");
              }}
            >
              ▢
            </button>
          </div>
        ))}

        <SectionHeader title="Text styles" action={plus("Create text style", () => void createStyle("text"))} />
        {texts.length === 0 && <p className="px-3 text-neutral-500">{styles.texts.length === 0 ? "No text styles" : "No matches"}</p>}
        {texts.map((s) => (
          <div
            key={s.id}
            data-testid={`text-style-${s.id}`}
            role="button"
            tabIndex={0}
            className="flex cursor-pointer items-center gap-2 px-3 py-1 hover:bg-neutral-800"
            onClick={() => void applyText(s)}
            onContextMenu={(e) => openMenu(e, { kind: "text", s })}
          >
            <span className="w-6 shrink-0 text-center text-sm" style={{ fontWeight: s.font_weight }} aria-hidden="true">
              Ag
            </span>
            {renaming === s.id ? (
              <InlineName initial={s.name} label="Style name" onDone={(n) => void commitStyleName(s.id, s.name, n)} />
            ) : sizeEdit === s.id ? (
              <input
                autoFocus
                type="number"
                min={0.1}
                aria-label="Font size"
                defaultValue={s.font_size}
                className="w-16 rounded bg-neutral-700 px-1"
                onClick={(e) => e.stopPropagation()}
                onBlur={(e) => {
                  const v = Number(e.currentTarget.value);
                  setSizeEdit(null);
                  if (Number.isFinite(v) && v > 0 && v !== s.font_size) void safe(commands.updateTextStyle(s.id, { name: null, font_family: null, font_size: v, font_weight: null, line_height: null, letter_spacing: null, text_align: null }));
                }}
                onKeyDown={(e) => {
                  if (e.key === "Enter") e.currentTarget.blur();
                  if (e.key === "Escape") setSizeEdit(null);
                  e.stopPropagation();
                }}
              />
            ) : (
              <span className="min-w-0 flex-1 truncate">{textStyleSummary(s)}</span>
            )}
          </div>
        ))}
      </div>
      {menu && (
        <div role="menu" className="fixed z-50 min-w-40 rounded bg-neutral-800 py-1 text-xs shadow-lg" style={{ left: menu.x, top: menu.y }}>
          {menuItems(menu.target)}
        </div>
      )}
    </div>
  );
}
