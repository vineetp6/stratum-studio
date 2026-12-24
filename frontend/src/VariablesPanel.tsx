import { useCallback, useEffect, useRef, useState } from "react";
import { commands, events, type CollectionInfo, type VariableInfo, type VariableKind, type VariableValue } from "./bindings";
import { safe } from "./safe";

const KINDS: [VariableKind, string][] = [
  ["color", "Color"],
  ["number", "Number"],
  ["string", "String"],
  ["boolean", "Boolean"],
];
const HEX = /^#[0-9a-f]{6}([0-9a-f]{2})?$/i;

/** Text input that commits on blur or Enter and reverts on Escape. */
function TextCommit({ value, label, onCommit, className }: { value: string; label: string; onCommit: (v: string) => void; className?: string }) {
  const [text, setText] = useState(value);
  useEffect(() => setText(value), [value]);
  const commit = () => {
    const t = text.trim();
    if (t === "" || t === value) setText(value);
    else onCommit(t);
  };
  return (
    <input
      aria-label={label}
      className={`min-w-0 rounded bg-transparent px-1 py-0.5 hover:bg-neutral-800 focus:bg-neutral-800 ${className ?? ""}`}
      value={text}
      onChange={(e) => setText(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => {
        if (e.key === "Enter") commit();
        if (e.key === "Escape") setText(value);
      }}
    />
  );
}

function Cell({ variable, value, onSet }: { variable: VariableInfo; value: VariableValue | undefined; onSet: (v: VariableValue) => void }) {
  const label = `${variable.name} value`;
  const [text, setText] = useState("");
  const shown = value === undefined ? "" : value.type === "boolean" ? "" : String(value.value);
  useEffect(() => setText(shown), [shown]);
  if (!value) return null;
  if (value.type === "boolean") {
    return (
      <button
        role="switch"
        aria-checked={value.value}
        aria-label={label}
        className={`rounded px-2 py-0.5 text-xs ${value.value ? "bg-blue-600" : "bg-neutral-700"}`}
        onClick={() => onSet({ type: "boolean", value: !value.value })}
      >
        {value.value ? "true" : "false"}
      </button>
    );
  }
  if (value.type === "color") {
    const alpha = value.value.length === 9 ? value.value.slice(7) : "";
    const commitHex = () => {
      if (HEX.test(text) && text.toLowerCase() !== value.value.toLowerCase()) onSet({ type: "color", value: text });
      else setText(shown);
    };
    return (
      <div className="flex items-center gap-1">
        <input
          type="color"
          aria-label={`${label} swatch`}
          className="h-5 w-5 shrink-0 cursor-pointer border-0 bg-transparent p-0"
          value={value.value.slice(0, 7)}
          onChange={(e) => onSet({ type: "color", value: e.target.value + alpha })}
        />
        <input
          aria-label={label}
          className="w-full min-w-0 rounded bg-transparent px-1 py-0.5 text-xs hover:bg-neutral-800 focus:bg-neutral-800"
          value={text}
          onChange={(e) => setText(e.target.value)}
          onBlur={commitHex}
          onKeyDown={(e) => e.key === "Enter" && commitHex()}
        />
      </div>
    );
  }
  const commit = () => {
    if (value.type === "number") {
      const n = Number(text);
      if (text.trim() === "" || !Number.isFinite(n)) setText(shown);
      else if (n !== value.value) onSet({ type: "number", value: n });
    } else if (text !== value.value) {
      onSet({ type: "string", value: text });
    }
  };
  return (
    <input
      aria-label={label}
      className="w-full min-w-0 rounded bg-transparent px-1 py-0.5 text-xs hover:bg-neutral-800 focus:bg-neutral-800"
      value={text}
      onChange={(e) => setText(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => {
        if (e.key === "Enter") commit();
        if (e.key === "Escape") setText(shown);
      }}
    />
  );
}

export function VariablesPanel() {
  const [cols, setCols] = useState<CollectionInfo[]>([]);
  const [selected, setSelected] = useState<string | null>(null);
  const [menu, setMenu] = useState<"none" | "collection" | "create">("none");
  const [renaming, setRenaming] = useState(false);
  const seq = useRef(0);

  const reload = useCallback(async () => {
    const mine = ++seq.current;
    try {
      const r = await commands.getVariables();
      if (mine === seq.current) setCols(r.collections);
    } catch {
      /* variables unavailable */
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

  const col = cols.find((c) => c.id === selected) ?? cols[0];

  const run = async (p: Promise<unknown>) => {
    await p;
    await reload();
  };

  const addCollection = async () => {
    const id = await safe(commands.createCollection(`Collection ${cols.length + 1}`));
    if (id) setSelected(id);
    await reload();
  };
  const addVariable = async (kind: VariableKind) => {
    setMenu("none");
    if (!col) return;
    await run(safe(commands.createVariable(col.id, `Variable ${col.variables.length + 1}`, kind)));
  };

  // Group rows by the part of the name before the last "/".
  const rows: { group: string | null; variable: VariableInfo; leaf: string }[] = [];
  if (col) {
    const parsed = col.variables.map((v) => {
      const i = v.name.lastIndexOf("/");
      return { group: i >= 0 ? v.name.slice(0, i) : null, variable: v, leaf: i >= 0 ? v.name.slice(i + 1) : v.name };
    });
    const groups = [...new Set(parsed.map((p) => p.group))];
    groups.sort((a, b) => (a === null ? -1 : b === null ? 1 : 0));
    for (const g of groups) rows.push(...parsed.filter((p) => p.group === g));
  }

  return (
    <div className="flex h-full min-h-0 flex-col" data-testid="variables-panel">
      <div className="flex items-center gap-1 p-3 pb-1">
        <span className="flex-1">Variables</span>
      </div>
      <div className="relative flex items-center gap-1 px-3 pb-2">
        <select
          aria-label="Collection"
          className="min-w-0 flex-1 rounded bg-neutral-800 px-1 py-1 text-xs"
          value={col?.id ?? ""}
          onChange={(e) => {
            setSelected(e.target.value);
            setRenaming(false);
          }}
        >
          {cols.length === 0 && <option value="">No collections</option>}
          {cols.map((c) => (
            <option key={c.id} value={c.id}>{c.name}</option>
          ))}
        </select>
        <button aria-label="Add collection" className="rounded bg-neutral-800 px-2 py-0.5" onClick={() => void addCollection()}>
          +
        </button>
        {col && (
          <button aria-label="Collection menu" className="rounded bg-neutral-800 px-2 py-0.5" onClick={() => setMenu(menu === "collection" ? "none" : "collection")}>
            ⋯
          </button>
        )}
        {menu === "collection" && col && (
          <div role="menu" aria-label="Collection actions" className="absolute right-3 top-8 z-20 min-w-28 rounded bg-neutral-800 py-1 text-xs shadow-lg">
            <button
              role="menuitem"
              className="block w-full px-2 py-0.5 text-left hover:bg-neutral-700"
              onClick={() => {
                setMenu("none");
                setRenaming(true);
              }}
            >
              Rename
            </button>
            <button
              role="menuitem"
              className="block w-full px-2 py-0.5 text-left hover:bg-neutral-700"
              onClick={() => {
                setMenu("none");
                void run(safe(commands.deleteCollection(col.id)));
              }}
            >
              Delete
            </button>
          </div>
        )}
      </div>
      {col && renaming && (
        <div className="px-3 pb-2">
          <TextCommit
            label="Collection name"
            value={col.name}
            className="w-full bg-neutral-800 text-xs"
            onCommit={(name) => {
              setRenaming(false);
              void run(safe(commands.renameCollection(col.id, name)));
            }}
          />
        </div>
      )}
      {col && (
        <div className="flex items-center gap-2 px-3 pb-2 text-xs">
          <label className="flex items-center gap-1 text-neutral-400">
            Mode
            <select
              aria-label="Active mode"
              className="rounded bg-neutral-800 px-1 py-0.5 text-neutral-100"
              value={col.active_mode}
              onChange={(e) => void run(safe(commands.setActiveMode(col.id, e.target.value)))}
            >
              {col.modes.map((m) => (
                <option key={m.id} value={m.id}>{m.name}</option>
              ))}
            </select>
          </label>
          <div className="relative ml-auto">
            <button aria-label="Create variable" className="rounded bg-neutral-800 px-2 py-0.5" onClick={() => setMenu(menu === "create" ? "none" : "create")}>
              + Create variable
            </button>
            {menu === "create" && (
              <div role="menu" aria-label="Variable type" className="absolute right-0 top-6 z-20 min-w-24 rounded bg-neutral-800 py-1 shadow-lg">
                {KINDS.map(([k, label]) => (
                  <button key={k} role="menuitem" className="block w-full px-2 py-0.5 text-left hover:bg-neutral-700" onClick={() => void addVariable(k)}>
                    {label}
                  </button>
                ))}
              </div>
            )}
          </div>
        </div>
      )}
      {!col ? (
        <p className="px-3 text-xs text-neutral-500">No collections yet. Use + to create one.</p>
      ) : (
        <div className="min-h-0 flex-1 overflow-auto px-3 pb-3">
          <table className="w-full table-fixed border-collapse text-xs" data-testid="variables-table">
            <thead>
              <tr className="text-left text-neutral-400">
                <th className="w-40 py-1 font-normal">Name</th>
                {col.modes.map((m) => (
                  <th key={m.id} className="w-36 py-1 font-normal" data-testid="mode-header">
                    <div className="flex items-center">
                      <TextCommit label={`Mode ${m.name} name`} value={m.name} className="w-full" onCommit={(n) => void run(safe(commands.renameMode(col.id, m.id, n)))} />
                      {col.modes.length > 1 && (
                        <button aria-label={`Delete mode ${m.name}`} className="px-1 text-neutral-500" onClick={() => void run(safe(commands.deleteMode(col.id, m.id)))}>
                          ×
                        </button>
                      )}
                    </div>
                  </th>
                ))}
                <th className="w-8 py-1 font-normal">
                  <button aria-label="Add mode" className="rounded bg-neutral-800 px-2" onClick={() => void run(safe(commands.addMode(col.id, `Mode ${col.modes.length + 1}`)))}>
                    +
                  </button>
                </th>
              </tr>
            </thead>
            <tbody>
              {rows.map((r, i) => {
                const v = r.variable;
                return [
                  r.group !== null && rows[i - 1]?.group !== r.group ? (
                    <tr key={`g-${r.group}`} data-testid="variable-group">
                      <td colSpan={col.modes.length + 2} className="pt-2 text-neutral-500">{r.group}</td>
                    </tr>
                  ) : null,
                  <tr key={v.id} className="border-t border-neutral-800" data-testid="variable-row">
                    <td className="py-1">
                      <div className="flex items-center">
                        <TextCommit
                          label={`${v.name} name`}
                          value={r.leaf}
                          className="w-full"
                          onCommit={(n) => void run(safe(commands.renameVariable(col.id, v.id, r.group !== null ? `${r.group}/${n}` : n)))}
                        />
                      </div>
                    </td>
                    {col.modes.map((m) => (
                      <td key={m.id} className="py-1 pr-1">
                        <Cell
                          variable={v}
                          value={v.values.find((x) => x.mode_id === m.id)?.value}
                          onSet={(value) => void run(safe(commands.setVariableValue(col.id, v.id, m.id, value)))}
                        />
                      </td>
                    ))}
                    <td className="py-1 text-right">
                      <button aria-label={`Delete ${v.name}`} className="px-1 text-neutral-500" onClick={() => void run(safe(commands.deleteVariable(col.id, v.id)))}>
                        ×
                      </button>
                    </td>
                  </tr>,
                ];
              })}
            </tbody>
          </table>
          {col.variables.length === 0 && <p className="pt-2 text-neutral-500">No variables yet.</p>}
        </div>
      )}
    </div>
  );
}
