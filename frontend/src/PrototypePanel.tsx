import { useCallback, useEffect, useRef, useState } from "react";
import {
  commands,
  events,
  type ActionInfo,
  type DeviceInfo,
  type DirectionInfo,
  type EasingInfo,
  type FlowInfo,
  type InteractionInfo,
  type LayerNode,
  type PrototypeInfo,
  type PrototypePatch,
  type TransitionInfo,
  type TriggerInfo,
} from "./bindings";
import { parseHex } from "./DesignPanel";
import { safe } from "./safe";
import { useViewStore } from "./viewStore";

export const DEVICES: { label: string; device: DeviceInfo | null }[] = [
  { label: "None", device: null },
  { label: "iPhone 14", device: { preset: "iPhone 14", w: 390, h: 844 } },
  { label: "iPhone SE", device: { preset: "iPhone SE", w: 375, h: 667 } },
  { label: "Android", device: { preset: "Android", w: 360, h: 800 } },
  { label: "iPad", device: { preset: "iPad", w: 820, h: 1180 } },
  { label: "Desktop", device: { preset: "Desktop", w: 1440, h: 1024 } },
];

const EMPTY_PATCH: PrototypePatch = { flows: null, device: null, clear_device: null, background: null };
const DIRECTIONS: DirectionInfo[] = ["left", "right", "up", "down"];
const DIR_ARROW: Record<DirectionInfo, string> = { left: "←", right: "→", up: "↑", down: "↓" };
const EASINGS: { value: EasingInfo; label: string }[] = [
  { value: "linear", label: "Linear" },
  { value: "easeIn", label: "Ease in" },
  { value: "easeOut", label: "Ease out" },
  { value: "easeInOut", label: "Ease in and out" },
];

let counter = 0;
const newId = (prefix: string) => `${prefix}-${Date.now().toString(36)}${(counter++).toString(36)}`;

const fieldCls = "rounded bg-neutral-800 px-1 py-0.5 text-xs";

function useSceneReload(reload: () => Promise<void>) {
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
}

/** Commits a number field on blur or Enter. */
function NumberField({ label, value, onCommit }: { label: string; value: number; onCommit: (v: number) => void }) {
  const [text, setText] = useState(String(value));
  useEffect(() => setText(String(value)), [value]);
  const commit = () => {
    const v = Number(text);
    if (text.trim() === "" || !Number.isFinite(v) || v < 0) return setText(String(value));
    const r = Math.round(v);
    setText(String(r));
    if (r !== value) onCommit(r);
  };
  return (
    <input
      aria-label={label}
      className={`${fieldCls} w-14 text-right`}
      value={text}
      onChange={(e) => setText(e.target.value)}
      onBlur={commit}
      onKeyDown={(e) => {
        if (e.key === "Enter") commit();
        if (e.key === "Escape") setText(String(value));
      }}
    />
  );
}

function FlowRow({ flow, frames, onChange, onDelete }: { flow: FlowInfo; frames: LayerNode[]; onChange: (f: FlowInfo) => void; onDelete: () => void }) {
  const [name, setName] = useState(flow.name);
  useEffect(() => setName(flow.name), [flow.name]);
  const commit = () => {
    const n = name.trim();
    if (n === "") return setName(flow.name);
    if (n !== flow.name) onChange({ ...flow, name: n });
  };
  return (
    <div className="flex items-center gap-1" data-testid="flow-row">
      <input
        aria-label="Flow name"
        className={`${fieldCls} w-full min-w-0`}
        value={name}
        onChange={(e) => setName(e.target.value)}
        onBlur={commit}
        onKeyDown={(e) => {
          if (e.key === "Enter") commit();
          if (e.key === "Escape") setName(flow.name);
        }}
      />
      <select
        aria-label="Starting frame"
        className={`${fieldCls} w-24 shrink-0`}
        value={flow.start}
        onChange={(e) => onChange({ ...flow, start: e.target.value })}
      >
        {!frames.some((f) => f.id === flow.start) && <option value={flow.start}>(missing)</option>}
        {frames.map((f) => (
          <option key={f.id} value={f.id}>
            {f.name}
          </option>
        ))}
      </select>
      <button aria-label="Delete flow" className="px-1 text-neutral-400 hover:text-neutral-100" onClick={onDelete}>
        ✕
      </button>
    </div>
  );
}

function FlowsAndSettings() {
  const [proto, setProto] = useState<PrototypeInfo | null>(null);
  const [frames, setFrames] = useState<LayerNode[]>([]);
  const [hex, setHex] = useState("");
  const seq = useRef(0);

  const reload = useCallback(async () => {
    const mine = ++seq.current;
    const [p, tree] = await Promise.all([safe(commands.getPrototype()), commands.layerTree().catch(() => [] as LayerNode[])]);
    if (mine !== seq.current) return;
    if (p) setProto(p);
    setFrames(tree.filter((n) => n.kind === "frame" && n.depth === 0));
  }, []);
  useSceneReload(reload);

  const shownHex = proto ? proto.background.replace("#", "").toUpperCase() : "";
  useEffect(() => setHex(shownHex), [shownHex]);

  if (!proto) return null;

  const apply = async (patch: Partial<PrototypePatch>) => {
    const p = await safe(commands.setPrototype({ ...EMPTY_PATCH, ...patch }));
    if (p) setProto(p);
  };
  const setFlows = (flows: FlowInfo[]) => apply({ flows });

  const addFlow = () => {
    if (frames.length === 0) return;
    void setFlows([...proto.flows, { id: newId("flow"), name: `Flow ${proto.flows.length + 1}`, start: frames[0].id }]);
  };

  const commitHex = () => {
    const c = parseHex(hex);
    if (!c) return setHex(shownHex);
    setHex(c.slice(1).toUpperCase());
    if (c !== proto.background.toLowerCase()) void apply({ background: c });
  };

  const deviceLabel = DEVICES.find((d) => (d.device?.preset ?? null) === (proto.device?.preset ?? null))?.label ?? "None";

  return (
    <div className="flex flex-col gap-4">
      <section data-testid="flows-section" className="flex flex-col gap-2">
        <div className="flex items-center justify-between text-xs text-neutral-400">
          <span>Flows</span>
          <button aria-label="Add flow" disabled={frames.length === 0} className="px-1 text-base leading-none hover:text-neutral-100 disabled:opacity-40" onClick={addFlow}>
            +
          </button>
        </div>
        {frames.length === 0 && <div className="text-xs text-neutral-500">Add a frame to create a flow.</div>}
        {proto.flows.map((f) => (
          <FlowRow
            key={f.id}
            flow={f}
            frames={frames}
            onChange={(next) => void setFlows(proto.flows.map((x) => (x.id === f.id ? next : x)))}
            onDelete={() => void setFlows(proto.flows.filter((x) => x.id !== f.id))}
          />
        ))}
      </section>
      <section data-testid="prototype-settings" className="flex flex-col gap-2">
        <div className="text-xs text-neutral-400">Prototype settings</div>
        <select
          aria-label="Device"
          className={`${fieldCls} w-full`}
          value={deviceLabel}
          onChange={(e) => {
            const d = DEVICES.find((x) => x.label === e.target.value);
            if (!d) return;
            void (d.device ? apply({ device: d.device }) : apply({ clear_device: true }));
          }}
        >
          {DEVICES.map((d) => (
            <option key={d.label} value={d.label}>
              {d.device ? `${d.label} ${d.device.w}×${d.device.h}` : d.label}
            </option>
          ))}
        </select>
        <div className="flex items-center gap-2">
          <input
            type="color"
            aria-label="Prototype background swatch"
            className="h-6 w-6 shrink-0 cursor-pointer rounded border border-neutral-600 bg-transparent p-0"
            value={proto.background.slice(0, 7)}
            onChange={(e) => void apply({ background: e.target.value })}
          />
          <input
            aria-label="Prototype background"
            className={`${fieldCls} w-full min-w-0 uppercase`}
            value={hex}
            onChange={(e) => setHex(e.target.value)}
            onBlur={commitHex}
            onKeyDown={(e) => {
              if (e.key === "Enter") commitHex();
              if (e.key === "Escape") setHex(shownHex);
            }}
          />
        </div>
      </section>
    </div>
  );
}

const TRIGGERS: { type: TriggerInfo["type"]; label: string }[] = [
  { type: "onClick", label: "On click" },
  { type: "onHover", label: "On hover" },
  { type: "whilePressing", label: "While pressing" },
  { type: "afterDelay", label: "After delay" },
];
const ACTIONS: { type: ActionInfo["type"]; label: string }[] = [
  { type: "navigate", label: "Navigate to" },
  { type: "back", label: "Back" },
  { type: "openUrl", label: "Open URL" },
  { type: "scrollTo", label: "Scroll to" },
];
const TRANSITIONS: { type: TransitionInfo["kind"]["type"]; label: string }[] = [
  { type: "instant", label: "Instant" },
  { type: "dissolve", label: "Dissolve" },
  { type: "slideIn", label: "Slide in" },
  { type: "slideOut", label: "Slide out" },
  { type: "push", label: "Push" },
];

function describeInteraction(i: InteractionInfo, nameOf: (id: string) => string): string {
  const t = TRIGGERS.find((x) => x.type === i.trigger.type)?.label ?? "";
  const a = i.action;
  const target = a.type === "navigate" ? `Navigate to ${nameOf(a.target)}` : a.type === "scrollTo" ? `Scroll to ${nameOf(a.target)}` : a.type === "back" ? "Back" : "Open URL";
  return `${t} → ${target}`;
}

function InteractionEditor({
  value,
  frames,
  nodes,
  nodeId,
  onChange,
}: {
  value: InteractionInfo;
  frames: LayerNode[];
  nodes: LayerNode[];
  nodeId: string;
  onChange: (i: InteractionInfo) => void;
}) {
  const [url, setUrl] = useState(value.action.type === "openUrl" ? value.action.url : "");
  const shownUrl = value.action.type === "openUrl" ? value.action.url : "";
  useEffect(() => setUrl(shownUrl), [shownUrl]);

  const firstOther = (list: LayerNode[]) => list.find((n) => n.id !== nodeId)?.id ?? "";
  const { trigger, action, transition } = value;
  const kind = transition.kind;
  const hasDir = kind.type === "slideIn" || kind.type === "slideOut" || kind.type === "push";

  const setTrigger = (type: string) => {
    if (type === trigger.type) return;
    onChange({ ...value, trigger: type === "afterDelay" ? { type, ms: 1000 } : ({ type } as TriggerInfo) });
  };
  const setAction = (type: string) => {
    if (type === action.type) return;
    const next: ActionInfo =
      type === "navigate" ? { type, target: firstOther(frames) } : type === "scrollTo" ? { type, target: firstOther(nodes) } : type === "openUrl" ? { type, url: "" } : { type: "back" };
    onChange({ ...value, action: next });
  };
  const setKind = (type: string) => {
    if (type === kind.type) return;
    const k = type === "instant" || type === "dissolve" ? { type } : { type, dir: hasDir && "dir" in kind ? kind.dir : ("left" as DirectionInfo) };
    onChange({ ...value, transition: { ...transition, kind: k as TransitionInfo["kind"] } });
  };
  const commitUrl = () => {
    if (action.type === "openUrl" && url !== action.url) onChange({ ...value, action: { type: "openUrl", url } });
  };

  return (
    <div className="flex flex-col gap-1.5 rounded bg-neutral-800/60 p-2" data-testid="interaction-editor">
      <div className="flex items-center gap-1">
        <select aria-label="Trigger" className={`${fieldCls} w-full`} value={trigger.type} onChange={(e) => setTrigger(e.target.value)}>
          {TRIGGERS.map((t) => (
            <option key={t.type} value={t.type}>
              {t.label}
            </option>
          ))}
        </select>
        {trigger.type === "afterDelay" && (
          <NumberField label="Delay (ms)" value={trigger.ms} onCommit={(ms) => onChange({ ...value, trigger: { type: "afterDelay", ms } })} />
        )}
      </div>
      <select aria-label="Action" className={`${fieldCls} w-full`} value={action.type} onChange={(e) => setAction(e.target.value)}>
        {ACTIONS.map((a) => (
          <option key={a.type} value={a.type}>
            {a.label}
          </option>
        ))}
      </select>
      {action.type === "navigate" && (
        <select aria-label="Target frame" className={`${fieldCls} w-full`} value={action.target} onChange={(e) => onChange({ ...value, action: { type: "navigate", target: e.target.value } })}>
          {!frames.some((f) => f.id === action.target) && <option value={action.target}>(missing)</option>}
          {frames.map((f) => (
            <option key={f.id} value={f.id}>
              {f.name}
            </option>
          ))}
        </select>
      )}
      {action.type === "scrollTo" && (
        <select aria-label="Target node" className={`${fieldCls} w-full`} value={action.target} onChange={(e) => onChange({ ...value, action: { type: "scrollTo", target: e.target.value } })}>
          {!nodes.some((f) => f.id === action.target) && <option value={action.target}>(missing)</option>}
          {nodes.map((f) => (
            <option key={f.id} value={f.id}>
              {f.name}
            </option>
          ))}
        </select>
      )}
      {action.type === "openUrl" && (
        <input
          aria-label="URL"
          className={`${fieldCls} w-full`}
          value={url}
          onChange={(e) => setUrl(e.target.value)}
          onBlur={commitUrl}
          onKeyDown={(e) => {
            if (e.key === "Enter") commitUrl();
            if (e.key === "Escape") setUrl(shownUrl);
          }}
        />
      )}
      <select aria-label="Transition" className={`${fieldCls} w-full`} value={kind.type} onChange={(e) => setKind(e.target.value)}>
        {TRANSITIONS.map((t) => (
          <option key={t.type} value={t.type}>
            {t.label}
          </option>
        ))}
      </select>
      {hasDir && "dir" in kind && (
        <div className="flex gap-1" role="group" aria-label="Direction">
          {DIRECTIONS.map((d) => (
            <button
              key={d}
              aria-label={`Direction ${d}`}
              aria-pressed={kind.dir === d}
              className={`flex-1 rounded px-1 py-0.5 text-xs ${kind.dir === d ? "bg-neutral-600" : "bg-neutral-800"}`}
              onClick={() => kind.dir !== d && onChange({ ...value, transition: { ...transition, kind: { type: kind.type, dir: d } as TransitionInfo["kind"] } })}
            >
              {DIR_ARROW[d]}
            </button>
          ))}
        </div>
      )}
      {kind.type !== "instant" && (
        <div className="flex items-center gap-1">
          <NumberField label="Duration (ms)" value={transition.duration_ms} onCommit={(ms) => onChange({ ...value, transition: { ...transition, duration_ms: ms } })} />
          <span className="text-xs text-neutral-400">ms</span>
          <select
            aria-label="Easing"
            className={`${fieldCls} w-full`}
            value={transition.easing}
            onChange={(e) => onChange({ ...value, transition: { ...transition, easing: e.target.value as EasingInfo } })}
          >
            {EASINGS.map((x) => (
              <option key={x.value} value={x.value}>
                {x.label}
              </option>
            ))}
          </select>
        </div>
      )}
    </div>
  );
}

function Interactions({ nodeId }: { nodeId: string }) {
  const [list, setList] = useState<InteractionInfo[] | null>(null);
  const [tree, setTree] = useState<LayerNode[]>([]);
  const [open, setOpen] = useState<string | null>(null);
  const active = useViewStore((s) => s.activeInteractionId);
  useEffect(() => {
    if (active) setOpen(active);
  }, [active]);
  const seq = useRef(0);

  const reload = useCallback(async () => {
    const mine = ++seq.current;
    const [l, t] = await Promise.all([safe(commands.getInteractions(nodeId)), commands.layerTree().catch(() => [] as LayerNode[])]);
    if (mine !== seq.current) return;
    setList(l ?? []);
    setTree(t);
  }, [nodeId]);
  useEffect(() => setList(null), [nodeId]);
  useSceneReload(reload);

  if (!list) return null;

  const frames = tree.filter((n) => n.kind === "frame" && n.depth === 0);
  const nodes = tree.filter((n) => n.id !== nodeId);
  const nameOf = (id: string) => tree.find((n) => n.id === id)?.name ?? "(missing)";

  const save = async (next: InteractionInfo[]) => {
    const ok = await safe(commands.setInteractions(nodeId, next));
    if (ok !== undefined) setList(next);
  };

  const add = () => {
    const target = frames.find((f) => f.id !== nodeId)?.id;
    if (!target) return;
    const i: InteractionInfo = {
      id: newId("ix"),
      trigger: { type: "onClick" },
      action: { type: "navigate", target },
      transition: { kind: { type: "instant" }, duration_ms: 300, easing: "easeOut" },
    };
    setOpen(i.id);
    void save([...list, i]);
  };

  return (
    <section data-testid="interactions-section" className="flex flex-col gap-2">
      <div className="flex items-center justify-between text-xs text-neutral-400">
        <span>Interactions</span>
        <button
          aria-label="Add interaction"
          disabled={!frames.some((f) => f.id !== nodeId)}
          className="px-1 text-base leading-none hover:text-neutral-100 disabled:opacity-40"
          onClick={add}
        >
          +
        </button>
      </div>
      {list.map((i) => (
        <div key={i.id} className="flex flex-col gap-1" data-testid="interaction-row">
          <div className="flex items-center gap-1">
            <button className="w-full truncate rounded px-1 py-0.5 text-left text-xs hover:bg-neutral-800" aria-expanded={open === i.id} onClick={() => setOpen(open === i.id ? null : i.id)}>
              {describeInteraction(i, nameOf)}
            </button>
            <button aria-label="Remove interaction" className="px-1 text-neutral-400 hover:text-neutral-100" onClick={() => void save(list.filter((x) => x.id !== i.id))}>
              ✕
            </button>
          </div>
          {open === i.id && (
            <InteractionEditor value={i} frames={frames} nodes={nodes} nodeId={nodeId} onChange={(next) => void save(list.map((x) => (x.id === i.id ? next : x)))} />
          )}
        </div>
      ))}
    </section>
  );
}

/** Prototype tab content: interactions of the selected node, or flows and settings. */
export function PrototypePanel() {
  const selection = useViewStore((s) => s.selection);
  if (selection.length === 0) return <FlowsAndSettings />;
  if (selection.length > 1) return <div className="text-xs text-neutral-400">Select a single layer to edit interactions</div>;
  return <Interactions nodeId={selection[0]} />;
}
