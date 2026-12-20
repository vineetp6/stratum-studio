import { useCallback, useEffect, useRef, useState } from "react";
import { commands, events, type NodeProps, type PaintInfo } from "./bindings";
import { useViewStore } from "./viewStore";

type NumKey = "x" | "y" | "w" | "h" | "corner_radius";

/** Families the renderer can draw. Only the bundled Noto Sans exists; others fall back to it. */
export const FONT_FAMILIES = ["Noto Sans"];
const WEIGHTS: [number, string][] = [
  [100, "Thin"],
  [200, "Extra Light"],
  [300, "Light"],
  [400, "Regular"],
  [500, "Medium"],
  [600, "Semi Bold"],
  [700, "Bold"],
  [800, "Extra Bold"],
  [900, "Black"],
];
const ALIGNS = ["left", "center", "right"] as const;

/** The shared value of `get` across nodes, or `undefined` when they differ. */
function common<T>(nodes: NodeProps[], get: (n: NodeProps) => T): T | undefined {
  const first = get(nodes[0]);
  return nodes.every((n) => JSON.stringify(get(n)) === JSON.stringify(first)) ? first : undefined;
}

const fmt = (n: number) => String(Math.round(n * 100) / 100);

function NumberField({
  label,
  value,
  onCommit,
  min,
  max,
  integer,
}: {
  label: string;
  value: number | undefined;
  onCommit: (v: number) => void;
  min?: number;
  max?: number;
  integer?: boolean;
}) {
  const shown = value === undefined ? "" : fmt(value);
  const [text, setText] = useState(shown);
  useEffect(() => setText(shown), [shown]);
  const commit = () => {
    const v = Number(text);
    if (text.trim() === "" || !Number.isFinite(v) || (integer && !Number.isInteger(v)) || (min !== undefined && v < min) || (max !== undefined && v > max)) {
      setText(shown);
      return;
    }
    if (v !== value) onCommit(v);
  };
  return (
    <label className="flex items-center gap-1 text-xs">
      <span className="w-14 text-neutral-400">{label}</span>
      <input
        aria-label={label}
        className="w-full rounded bg-neutral-800 px-1 py-0.5"
        value={text}
        placeholder={value === undefined ? "Mixed" : undefined}
        onChange={(e) => setText(e.target.value)}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key === "Enter") commit();
          if (e.key === "Escape") setText(shown);
        }}
      />
    </label>
  );
}

const hex6 = (c: string | null | undefined) => (c ?? "#000000").slice(0, 7);
const alphaOf = (c: string | null | undefined) => (c && c.length === 9 ? c.slice(7) : "");

function ColorRow({
  label,
  paint,
  mixed,
  onChange,
  onRemove,
  onAdd,
}: {
  label: string;
  paint: PaintInfo | undefined;
  mixed: boolean;
  onChange: (color: string) => void;
  onRemove: () => void;
  onAdd: () => void;
}) {
  const solid = paint?.kind === "solid";
  return (
    <div className="flex items-center gap-1 text-xs">
      <span className="w-14 text-neutral-400">{label}</span>
      {mixed ? (
        <span className="text-neutral-500">Mixed</span>
      ) : paint ? (
        <>
          {solid ? (
            <input
              type="color"
              aria-label={`${label} color`}
              value={hex6(paint.color)}
              onChange={(e) => onChange(e.target.value + alphaOf(paint.color))}
            />
          ) : (
            <span className="text-neutral-400">Image</span>
          )}
          <button aria-label={`Remove ${label.toLowerCase()}`} className="px-1 text-neutral-400" onClick={onRemove}>
            −
          </button>
        </>
      ) : (
        <button aria-label={`Add ${label.toLowerCase()}`} className="px-1 text-neutral-400" onClick={onAdd}>
          +
        </button>
      )}
    </div>
  );
}

export function Inspector() {
  const selection = useViewStore((s) => s.selection);
  const [nodes, setNodes] = useState<NodeProps[]>([]);
  const seq = useRef(0);

  const reload = useCallback(async () => {
    const mine = ++seq.current;
    const ids = useViewStore.getState().selection;
    if (ids.length === 0) {
      setNodes([]);
      return;
    }
    try {
      const r = await commands.getNodeProps(ids);
      if (mine === seq.current) setNodes(r.status === "ok" ? r.data : []);
    } catch {
      if (mine === seq.current) setNodes([]);
    }
  }, []);

  useEffect(() => {
    void reload();
  }, [selection, reload]);

  useEffect(() => {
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

  /** Applies the same partial patch to every selected node. */
  const patchAll = (patch: Record<string, unknown>) => {
    const json = JSON.stringify(patch);
    void commands
      .setProps(nodes.map((n) => ({ node_id: n.id, json })))
      .then(() => reload())
      .catch(() => {});
  };

  if (nodes.length === 0) return <div className="text-xs text-neutral-500">Nothing selected</div>;

  const fill0 = common(nodes, (n) => n.fills[0] ?? null);
  const stroke0 = common(nodes, (n) => n.strokes[0] ?? null);
  const fillMixed = fill0 === undefined;
  const strokeMixed = stroke0 === undefined;
  // Edits to the first paint keep any further paints the nodes already have.
  const withFirst = (list: unknown[] | undefined, first: unknown) => [first, ...(list ?? []).slice(1)];

  const num = (label: string, key: NumKey, min?: number) => (
    <NumberField label={label} value={common(nodes, (n) => n[key])} min={min} onCommit={(v) => patchAll({ [key]: v })} />
  );
  const opacity = common(nodes, (n) => n.opacity);

  /** Per-node paint patches, since nodes may have different tails of paints. */
  const patchEach = (build: (n: NodeProps) => Record<string, unknown>) => {
    void commands
      .setProps(nodes.map((n) => ({ node_id: n.id, json: JSON.stringify(build(n)) })))
      .then(() => reload())
      .catch(() => {});
  };

  const textNodes = nodes.every((n) => n.text) ? nodes : null;
  const ts = <T,>(get: (t: NonNullable<NodeProps["text"]>) => T) => (textNodes ? common(textNodes, (n) => get(n.text!)) : undefined);
  const family = ts((t) => t.font_family);
  const weight = ts((t) => t.font_weight);
  const align = ts((t) => t.text_align);

  return (
    <div className="flex flex-col gap-2" data-testid="inspector">
      <div className="text-xs text-neutral-400">{nodes.length === 1 ? nodes[0].kind : `${nodes.length} selected`}</div>
      <div className="grid grid-cols-2 gap-2">
        {num("X", "x")}
        {num("Y", "y")}
        {num("W", "w", 0)}
        {num("H", "h", 0)}
      </div>
      {num("Radius", "corner_radius", 0)}
      {nodes.every((n) => n.kind === "polygon" || n.kind === "star") && (
        <NumberField
          label="Points"
          value={common(nodes, (n) => n.point_count)}
          min={3}
          max={100}
          integer
          onCommit={(v) => patchAll({ point_count: v })}
        />
      )}
      {nodes.every((n) => n.kind === "star") && (
        <NumberField
          label="Inner %"
          value={(() => {
            const r = common(nodes, (n) => n.inner_ratio);
            return r === undefined ? undefined : r * 100;
          })()}
          min={5}
          max={95}
          onCommit={(v) => patchAll({ inner_ratio: v / 100 })}
        />
      )}
      <NumberField
        label="Opacity %"
        value={opacity === undefined ? undefined : opacity * 100}
        min={0}
        max={100}
        onCommit={(v) => patchAll({ opacity: v / 100 })}
      />
      <ColorRow
        label="Fill"
        paint={fill0 ?? undefined}
        mixed={fillMixed}
        onChange={(color) =>
          patchEach((n) => ({ fills: withFirst(n.fills, { kind: "solid", color }) }))
        }
        onRemove={() => patchEach((n) => ({ fills: n.fills.slice(1) }))}
        onAdd={() => patchEach((n) => ({ fills: [{ kind: "solid", color: "#d9d9d9" }, ...n.fills] }))}
      />
      <ColorRow
        label="Stroke"
        paint={stroke0?.paint}
        mixed={strokeMixed}
        onChange={(color) =>
          patchEach((n) => ({
            strokes: withFirst(n.strokes, { paint: { kind: "solid", color }, width: n.strokes[0]?.width ?? 1 }),
          }))
        }
        onRemove={() => patchEach((n) => ({ strokes: n.strokes.slice(1) }))}
        onAdd={() =>
          patchEach((n) => ({
            strokes: [{ paint: { kind: "solid", color: "#000000" }, width: 1 }, ...n.strokes],
          }))
        }
      />
      {stroke0 && (
        <NumberField
          label="Stroke W"
          value={stroke0.width}
          min={0}
          onCommit={(v) => patchEach((n) => ({ strokes: withFirst(n.strokes, { ...n.strokes[0], width: v }) }))}
        />
      )}
      {textNodes && (
        <div className="flex flex-col gap-1" data-testid="inspector-text">
          <div className="text-xs text-neutral-400">Text</div>
          <label className="flex items-center gap-1 text-xs">
            <span className="w-14 text-neutral-400">Font</span>
            <select
              aria-label="Font family"
              className="w-full rounded bg-neutral-800 px-1 py-0.5"
              value={family ?? ""}
              onChange={(e) => patchAll({ font_family: e.target.value })}
            >
              {family === undefined && <option value="" disabled>Mixed</option>}
              {family !== undefined && !FONT_FAMILIES.includes(family) && <option value={family}>{family} (unavailable)</option>}
              {FONT_FAMILIES.map((f) => (
                <option key={f} value={f}>{f}</option>
              ))}
            </select>
          </label>
          <label className="flex items-center gap-1 text-xs">
            <span className="w-14 text-neutral-400">Weight</span>
            <select
              aria-label="Font weight"
              className="w-full rounded bg-neutral-800 px-1 py-0.5"
              value={weight === undefined ? "" : String(weight)}
              onChange={(e) => patchAll({ font_weight: Number(e.target.value) })}
            >
              {weight === undefined && <option value="" disabled>Mixed</option>}
              {WEIGHTS.map(([w, name]) => (
                <option key={w} value={w}>{name}</option>
              ))}
            </select>
          </label>
          <NumberField label="Size" value={ts((t) => t.font_size)} min={0.1} max={1000} onCommit={(v) => patchAll({ font_size: v })} />
          <NumberField label="Line height" value={ts((t) => t.line_height)} min={0.1} onCommit={(v) => patchAll({ line_height: v })} />
          <NumberField label="Spacing" value={ts((t) => t.letter_spacing)} onCommit={(v) => patchAll({ letter_spacing: v })} />
          <div className="flex items-center gap-1 text-xs" role="group" aria-label="Text alignment">
            <span className="w-14 text-neutral-400">Align</span>
            {ALIGNS.map((a) => (
              <button
                key={a}
                aria-label={`Align ${a}`}
                aria-pressed={align === a}
                className={`rounded px-2 py-0.5 ${align === a ? "bg-blue-600" : "bg-neutral-800"}`}
                onClick={() => align !== a && patchAll({ text_align: a })}
              >
                {a[0].toUpperCase()}
              </button>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}
