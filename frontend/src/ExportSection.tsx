import { useState } from "react";
import { commands } from "./bindings";
import { safe, useErrorStore } from "./safe";
import { useViewStore } from "./viewStore";

export const SCALES = [0.5, 1, 2, 3, 4] as const;
export type ExportFormat = "png" | "jpg" | "svg" | "pdf";
export const FORMATS: { value: ExportFormat; label: string }[] = [
  { value: "png", label: "PNG" },
  { value: "jpg", label: "JPG" },
  { value: "svg", label: "SVG" },
  { value: "pdf", label: "PDF" },
];

export interface ExportRow {
  id: number;
  scale: number;
  format: ExportFormat;
}

/** Strips characters that are not allowed in file names. */
export function safeFileName(name: string): string {
  // eslint-disable-next-line no-control-regex
  const cleaned = name.replace(/[\\/:*?"<>|\u0000-\u001f]/g, "_").trim();
  return cleaned === "" ? "Untitled" : cleaned;
}

/** `<name>@<scale>x.<ext>` */
export function exportFileName(name: string, scale: number, format: ExportFormat): string {
  return `${safeFileName(name)}@${scale}x.${format}`;
}

interface Target {
  /** Node ids to export, or null for the whole page. */
  ids: string[] | null;
  name: string;
}

async function runOne(path: string, row: ExportRow, ids: string[] | null): Promise<boolean> {
  switch (row.format) {
    case "png":
      return (await safe(commands.exportImage(path, "png", row.scale, null, ids))) !== undefined;
    case "jpg":
      return (await safe(commands.exportImage(path, "jpeg", row.scale, 90, ids))) !== undefined;
    case "svg":
      return (await safe(commands.exportSvgFile(path, ids))) !== undefined;
    case "pdf":
      return (await safe(commands.exportPdfFile(path, ids))) !== undefined;
  }
}

/** Runs the export rows for the target: a save dialog for one file, a folder picker for several. */
export async function runExport(rows: ExportRow[], names: { id: string; name: string }[] | null, pageName: string) {
  if (rows.length === 0) return;
  // One file per selected node when several are selected, otherwise one for the whole target.
  const items: { ids: string[] | null; name: string }[] =
    names && names.length > 1
      ? names.map((n) => ({ ids: [n.id], name: n.name }))
      : [{ ids: names ? names.map((n) => n.id) : null, name: names?.[0]?.name ?? pageName }];

  if (rows.length === 1 && items.length === 1) {
    const row = rows[0];
    const suggested = row.scale === 1 ? safeFileName(items[0].name) : `${safeFileName(items[0].name)}@${row.scale}x`;
    const path = await safe(commands.pickSavePath(`${suggested}.${row.format}`, row.format));
    if (!path) return;
    await runOne(path, row, items[0].ids);
    return;
  }

  const folder = await safe(commands.pickFolder());
  if (!folder) return;
  const sep = folder.includes("\\") ? "\\" : "/";
  const base = folder.replace(/[\\/]+$/, "");
  const used = new Set<string>();
  for (const item of items) {
    for (const row of rows) {
      let file = exportFileName(item.name, row.scale, row.format);
      // Same-named layers would overwrite each other; number the later ones.
      for (let n = 2; used.has(file.toLowerCase()); n++) {
        file = exportFileName(`${item.name} ${n}`, row.scale, row.format);
      }
      used.add(file.toLowerCase());
      if (!(await runOne(`${base}${sep}${file}`, row, item.ids))) return;
    }
  }
}

let nextRowId = 2;

/** Figma-style Export section: rows of scale and format, and an Export button. */
export function ExportSection() {
  const selection = useViewStore((s) => s.selection);
  const [rows, setRows] = useState<ExportRow[]>([{ id: 1, scale: 1, format: "png" }]);
  const [busy, setBusy] = useState(false);

  const update = (id: number, patch: Partial<ExportRow>) =>
    setRows((rs) => rs.map((r) => (r.id === id ? { ...r, ...patch } : r)));

  const label = selection.length === 0 ? "Export page" : selection.length === 1 ? "Export selection" : `Export ${selection.length} layers`;

  const doExport = async () => {
    setBusy(true);
    try {
      let names: { id: string; name: string }[] | null = null;
      if (selection.length > 0) {
        const tree = await commands.layerTree();
        const byId = new Map(tree.map((n) => [n.id, n.name]));
        names = selection.map((id) => ({ id, name: byId.get(id) ?? "Untitled" }));
      }
      await runExport(rows, names, "Untitled");
    } catch (e) {
      useErrorStore.getState().report(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section data-testid="export-section" className="mt-4 flex flex-col gap-2 border-t border-neutral-700 pt-3">
      <div className="flex items-center justify-between">
        <div className="text-xs text-neutral-400">Export</div>
        <button
          aria-label="Add export"
          className="px-1 text-neutral-300 hover:text-white"
          onClick={() => setRows((rs) => [...rs, { id: nextRowId++, scale: 1, format: "png" }])}
        >
          +
        </button>
      </div>
      {rows.map((r, i) => (
        <div key={r.id} data-testid="export-row" className="flex items-center gap-1">
          <select
            aria-label={`Export scale ${i + 1}`}
            className="w-16 rounded bg-neutral-800 px-1 py-0.5 text-xs"
            value={r.scale}
            onChange={(e) => update(r.id, { scale: Number(e.target.value) })}
          >
            {SCALES.map((s) => (
              <option key={s} value={s}>
                {s}x
              </option>
            ))}
          </select>
          <select
            aria-label={`Export format ${i + 1}`}
            className="w-16 rounded bg-neutral-800 px-1 py-0.5 text-xs"
            value={r.format}
            onChange={(e) => update(r.id, { format: e.target.value as ExportFormat })}
          >
            {FORMATS.map((f) => (
              <option key={f.value} value={f.value}>
                {f.label}
              </option>
            ))}
          </select>
          <button
            aria-label={`Remove export ${i + 1}`}
            className="ml-auto px-1 text-neutral-400 hover:text-white"
            onClick={() => setRows((rs) => rs.filter((x) => x.id !== r.id))}
          >
            −
          </button>
        </div>
      ))}
      <button
        className="rounded bg-neutral-700 px-2 py-1 text-xs hover:bg-neutral-600 disabled:opacity-50"
        disabled={busy || rows.length === 0}
        onClick={() => void doExport()}
      >
        {label}
      </button>
    </section>
  );
}
