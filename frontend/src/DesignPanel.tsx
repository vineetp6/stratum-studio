import { useCallback, useEffect, useRef, useState } from "react";
import { commands, events, type PageSettingsInfo, type PageSettingsPatch } from "./bindings";
import { ExportSection } from "./ExportSection";
import { Inspector } from "./Inspector";
import { PresentButton } from "./PresentButton";
import { PrototypePanel } from "./PrototypePanel";
import { safe } from "./safe";
import { useViewStore } from "./viewStore";
import { zoomByFactor, zoomToFit, zoomToPercent } from "./zoomActions";

/** Parses `#rgb`, `rgb`, `#rrggbb` or `rrggbb` into lowercase `#rrggbb`, or null. */
export function parseHex(text: string): string | null {
  const m = /^#?([0-9a-f]{3}|[0-9a-f]{6})$/i.exec(text.trim());
  if (!m) return null;
  let h = m[1].toLowerCase();
  if (h.length === 3) h = [...h].map((c) => c + c).join("");
  return "#" + h;
}

const EMPTY_PATCH: PageSettingsPatch = { color: null, opacity: null, visible: null, show_in_exports: null };

function ZoomMenu() {
  const zoom = useViewStore((s) => s.viewport.zoom);
  const [open, setOpen] = useState(false);
  const item = (label: string, run: () => void) => (
    <button
      key={label}
      role="menuitem"
      className="block w-full px-3 py-1 text-left hover:bg-neutral-700"
      onClick={() => {
        setOpen(false);
        run();
      }}
    >
      {label}
    </button>
  );
  return (
    <div className="relative">
      <button
        aria-label="Zoom"
        aria-haspopup="menu"
        aria-expanded={open}
        className="flex items-center gap-1 rounded px-2 py-1 text-xs tabular-nums hover:bg-neutral-800"
        onClick={() => setOpen((o) => !o)}
      >
        {Math.round(zoom * 100)}% <span aria-hidden>⌄</span>
      </button>
      {open && (
        <div role="menu" className="absolute right-0 z-10 mt-1 w-36 rounded border border-neutral-700 bg-neutral-800 py-1 text-xs shadow-lg">
          {item("Zoom in", () => zoomByFactor(1.25))}
          {item("Zoom out", () => zoomByFactor(1 / 1.25))}
          {item("Zoom to fit", () => void zoomToFit())}
          <div className="my-1 border-t border-neutral-700" />
          {item("50%", () => zoomToPercent(50))}
          {item("100%", () => zoomToPercent(100))}
          {item("200%", () => zoomToPercent(200))}
        </div>
      )}
    </div>
  );
}

export function PageSection() {
  const [page, setPage] = useState<PageSettingsInfo | null>(null);
  const [hex, setHex] = useState("");
  const [opacity, setOpacity] = useState("");
  const seq = useRef(0);

  const reload = useCallback(async () => {
    const mine = ++seq.current;
    const p = await safe(commands.getPageSettings());
    if (p && mine === seq.current) setPage(p);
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

  const shownHex = page ? page.color.replace("#", "").toUpperCase() : "";
  const shownOpacity = page ? String(Math.round(page.opacity * 100)) : "";
  useEffect(() => setHex(shownHex), [shownHex]);
  useEffect(() => setOpacity(shownOpacity), [shownOpacity]);

  if (!page) return null;

  const apply = async (patch: Partial<PageSettingsPatch>) => {
    const p = await safe(commands.setPageSettings({ ...EMPTY_PATCH, ...patch }));
    if (p) setPage(p);
  };

  const commitHex = () => {
    const c = parseHex(hex);
    if (!c) return setHex(shownHex);
    setHex(c.slice(1).toUpperCase());
    if (c !== page.color.toLowerCase()) void apply({ color: c });
  };

  const commitOpacity = () => {
    const v = Number(opacity);
    if (opacity.trim() === "" || !Number.isFinite(v)) return setOpacity(shownOpacity);
    const clamped = Math.min(100, Math.max(0, v));
    setOpacity(String(Math.round(clamped)));
    if (Math.round(clamped) !== Math.round(page.opacity * 100)) void apply({ opacity: clamped / 100 });
  };

  return (
    <section data-testid="page-section" className="flex flex-col gap-2">
      <div className="text-xs text-neutral-400">Page</div>
      <div className="flex items-center gap-2">
        <input
          type="color"
          aria-label="Page colour swatch"
          className="h-6 w-6 shrink-0 cursor-pointer rounded border border-neutral-600 bg-transparent p-0"
          value={page.color.slice(0, 7)}
          onChange={(e) => void apply({ color: e.target.value })}
        />
        <input
          aria-label="Page colour"
          className="w-full min-w-0 rounded bg-neutral-800 px-1 py-0.5 text-xs uppercase"
          value={hex}
          onChange={(e) => setHex(e.target.value)}
          onBlur={commitHex}
          onKeyDown={(e) => {
            if (e.key === "Enter") commitHex();
            if (e.key === "Escape") setHex(shownHex);
          }}
        />
        <div className="flex items-center gap-0.5">
          <input
            aria-label="Page opacity"
            className="w-10 rounded bg-neutral-800 px-1 py-0.5 text-right text-xs"
            value={opacity}
            onChange={(e) => setOpacity(e.target.value)}
            onBlur={commitOpacity}
            onKeyDown={(e) => {
              if (e.key === "Enter") commitOpacity();
              if (e.key === "Escape") setOpacity(shownOpacity);
            }}
          />
          <span className="text-xs text-neutral-400">%</span>
        </div>
        <button
          aria-label={page.visible ? "Hide page colour" : "Show page colour"}
          aria-pressed={page.visible}
          className={`px-1 ${page.visible ? "text-neutral-100" : "text-neutral-500"}`}
          onClick={() => void apply({ visible: !page.visible })}
        >
          {page.visible ? "👁" : "◌"}
        </button>
      </div>
      <label className="flex items-center gap-2 text-xs">
        <input
          type="checkbox"
          checked={page.show_in_exports}
          onChange={(e) => void apply({ show_in_exports: e.target.checked })}
        />
        Show in exports
      </label>
    </section>
  );
}

/** Right panel: Design / Prototype tabs with a zoom menu. */
export function DesignPanel() {
  const hasSelection = useViewStore((s) => s.selection.length > 0);
  const tab = useViewStore((s) => s.panelTab);
  const setTab = useViewStore((s) => s.setPanelTab);
  const tabBtn = (id: "design" | "prototype", label: string) => (
    <button
      role="tab"
      aria-selected={tab === id}
      className={`rounded-full px-3 py-0.5 text-xs ${tab === id ? "bg-neutral-700 font-semibold" : "text-neutral-400 hover:text-neutral-200"}`}
      onClick={() => setTab(id)}
    >
      {label}
    </button>
  );
  return (
    <div className="flex flex-col text-sm">
      <div className="flex items-center justify-between px-2 pt-2">
        <PresentButton />
      </div>
      <div className="flex items-center justify-between border-b border-neutral-700 p-2">
        <div role="tablist" className="flex items-center gap-1">
          {tabBtn("design", "Design")}
          {tabBtn("prototype", "Prototype")}
        </div>
        <ZoomMenu />
      </div>
      <div className="p-3">
        {tab === "prototype" ? (
          <PrototypePanel />
        ) : (
          <>
            {hasSelection ? <Inspector /> : <PageSection />}
            <ExportSection />
          </>
        )}
      </div>
    </div>
  );
}