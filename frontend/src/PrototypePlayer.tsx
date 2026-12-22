import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import {
  commands,
  events,
  type ActionInfo,
  type Hotspot,
  type PlayerFrame,
  type PrototypeInfo,
  type TransitionInfo,
} from "./bindings";
import { fitFrame, layerMotion, reverseTransition } from "./playerModel";
import { describeError, safe } from "./safe";
import { useViewStore } from "./viewStore";

interface Loaded {
  url: string;
  frame: PlayerFrame;
}
interface Entry {
  id: string;
  /** Transition used to arrive here; null for the first frame. */
  via: TransitionInfo | null;
}
interface Anim {
  from: string;
  to: string;
  tr: TransitionInfo;
}

const INSTANT: TransitionInfo = { kind: { type: "instant" }, duration_ms: 0, easing: "linear" };
const BAR_H = 40;
const PAD = 16;

function toBytes(data: unknown): Uint8Array {
  if (data instanceof ArrayBuffer) return new Uint8Array(data);
  if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer.slice(data.byteOffset, data.byteOffset + data.byteLength) as ArrayBuffer);
  if (Array.isArray(data)) return new Uint8Array(data as number[]);
  throw new Error("unexpected frame data");
}

async function fetchFrame(id: string): Promise<Loaded> {
  const dpr = Math.min(4, Math.max(1, window.devicePixelRatio || 1));
  const [png, info] = await Promise.all([commands.renderFramePng(id, dpr), commands.playerHotspots(id)]);
  if (png.status === "error") throw new Error(describeError(png.error));
  if (info.status === "error") throw new Error(describeError(info.error));
  const url = URL.createObjectURL(new Blob([toBytes(png.data) as BlobPart], { type: "image/png" }));
  return { url, frame: info.data };
}

const isTimer = (h: Hotspot) => h.interactions.every((i) => i.trigger.type === "afterDelay");

/** Full-window prototype player. Renders nothing while no player is open. */
export function PrototypePlayer() {
  const player = useViewStore((s) => s.player);
  return player ? <Player start={player.start} flowName={player.flowName} /> : null;
}

function Player({ start, flowName }: { start: string; flowName: string | null }) {
  const close = useViewStore((s) => s.closePlayer);
  const [proto, setProto] = useState<PrototypeInfo | null>(null);
  const [frames, setFrames] = useState<Record<string, Loaded>>({});
  const [stack, setStack] = useState<Entry[]>([]);
  const [epoch, setEpoch] = useState(0);
  const [anim, setAnim] = useState<Anim | null>(null);
  const [run, setRun] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [flash, setFlash] = useState(false);
  const [size, setSize] = useState({ w: window.innerWidth, h: window.innerHeight });

  const stackRef = useRef<Entry[]>([]);
  const framesRef = useRef<Record<string, Loaded>>({});
  const cacheRef = useRef(new Map<string, Promise<Loaded>>());
  const animTimer = useRef<ReturnType<typeof setTimeout>>();
  const flashTimer = useRef<ReturnType<typeof setTimeout>>();
  const hoverRef = useRef<{ depth: number; x: number; y: number; w: number; h: number } | null>(null);
  const scrollerRef = useRef<HTMLDivElement | null>(null);
  const stageRef = useRef<HTMLDivElement | null>(null);
  const scaleRef = useRef(1);

  const ensure = useCallback((id: string) => {
    let p = cacheRef.current.get(id);
    if (!p) {
      p = fetchFrame(id);
      cacheRef.current.set(id, p);
      p.then(
        (l) => {
          framesRef.current = { ...framesRef.current, [id]: l };
          setFrames(framesRef.current);
        },
        () => cacheRef.current.delete(id),
      );
    }
    return p;
  }, []);

  const fail = useCallback((e: unknown) => setError(describeError(e)), []);

  const commit = useCallback((next: Entry[]) => {
    stackRef.current = next;
    setStack(next);
    setEpoch((n) => n + 1);
  }, []);

  const startAnim = useCallback((from: string, to: string, tr: TransitionInfo) => {
    clearTimeout(animTimer.current);
    if (tr.kind.type === "instant" || tr.duration_ms <= 0) return setAnim(null);
    setRun(false);
    setAnim({ from, to, tr });
    animTimer.current = setTimeout(() => setAnim(null), tr.duration_ms);
  }, []);

  const navigate = useCallback(
    async (target: string, tr: TransitionInfo) => {
      try {
        await ensure(target);
      } catch (e) {
        return fail(e);
      }
      const cur = stackRef.current[stackRef.current.length - 1];
      commit([...stackRef.current, { id: target, via: tr }]);
      startAnim(cur?.id ?? target, target, tr);
    },
    [commit, ensure, fail, startAnim],
  );

  const back = useCallback(async () => {
    const s = stackRef.current;
    if (s.length < 2) return;
    const [leaving, prev] = [s[s.length - 1], s[s.length - 2]];
    try {
      await ensure(prev.id);
    } catch (e) {
      return fail(e);
    }
    commit(s.slice(0, -1));
    startAnim(leaving.id, prev.id, reverseTransition(leaving.via ?? INSTANT));
  }, [commit, ensure, fail, startAnim]);

  const restart = useCallback(() => {
    clearTimeout(animTimer.current);
    setAnim(null);
    hoverRef.current = null;
    commit([{ id: start, via: null }]);
  }, [commit, start]);

  const act = useCallback(
    (action: ActionInfo, tr: TransitionInfo) => {
      switch (action.type) {
        case "navigate":
          return void navigate(action.target, tr);
        case "back":
          return void back();
        case "openUrl":
          return void safe(commands.openUrl(action.url));
        case "scrollTo": {
          const cur = stackRef.current[stackRef.current.length - 1];
          const anchor = cur && framesRef.current[cur.id]?.frame.anchors.find((a) => a.id === action.target);
          if (anchor && scrollerRef.current) scrollerRef.current.scrollTop = anchor.y * scaleRef.current;
        }
      }
    },
    [back, navigate],
  );

  /** Goes back if the frame opened by a hover or press is still the one on top. */
  const releaseTo = useCallback(
    (depth: number) => {
      if (stackRef.current.length === depth + 1) void back();
    },
    [back],
  );

  // Load the start frame and the prototype settings.
  useEffect(() => {
    let alive = true;
    void safe(commands.getPrototype()).then((p) => alive && p && setProto(p));
    ensure(start).then(
      () => alive && commit([{ id: start, via: null }]),
      (e) => alive && fail(e),
    );
    const cache = cacheRef.current;
    let off: (() => void) | undefined;
    events.sceneChanged
      .listen(() => cache.clear())
      .then((u) => (alive ? (off = u) : u()))
      .catch(() => {});
    return () => {
      alive = false;
      off?.();
      clearTimeout(animTimer.current);
      clearTimeout(flashTimer.current);
      if (typeof URL.revokeObjectURL === "function") Object.values(framesRef.current).forEach((l) => URL.revokeObjectURL(l.url));
    };
  }, [commit, ensure, fail, start]);

  useEffect(() => {
    const onResize = () => setSize({ w: window.innerWidth, h: window.innerHeight });
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  // Keys are handled here while the player is open; the editor underneath must not see them.
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      e.stopImmediatePropagation();
      if (e.key === "Escape") close();
      else if (e.key === "Backspace" || (e.altKey && e.key === "ArrowLeft")) void back();
      else if ((e.key === "r" || e.key === "R") && !e.ctrlKey && !e.metaKey && !e.altKey) restart();
      else return;
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [back, close, restart]);

  // Start the end state of a transition after the start state has been laid out.
  useLayoutEffect(() => {
    if (!anim) return;
    void stageRef.current?.offsetWidth;
    setRun(true);
  }, [anim]);

  const current = stack[stack.length - 1];
  const loaded = current ? frames[current.id] : undefined;

  // After-delay interactions start when their frame is shown.
  useEffect(() => {
    if (!loaded) return;
    const timers: ReturnType<typeof setTimeout>[] = [];
    for (const h of loaded.frame.hotspots) {
      for (const i of h.interactions) {
        if (i.trigger.type === "afterDelay") timers.push(setTimeout(() => act(i.action, i.transition), i.trigger.ms));
      }
    }
    return () => timers.forEach(clearTimeout);
  }, [loaded, epoch, act]);

  const device = proto?.device ?? null;
  const fit = loaded
    ? fitFrame(loaded.frame, device, { w: size.w - PAD * 2, h: size.h - BAR_H - PAD * 2 })
    : { scale: 1, viewW: 0, viewH: 0 };
  scaleRef.current = fit.scale;
  const s = fit.scale;

  const flashHotspots = () => {
    setFlash(true);
    clearTimeout(flashTimer.current);
    flashTimer.current = setTimeout(() => setFlash(false), 700);
  };

  const onStageMove = (e: React.MouseEvent) => {
    const h = hoverRef.current;
    if (!h) return;
    const content = stageRef.current?.querySelector('[data-layer="in"] [data-content]');
    if (!content) return;
    const r = content.getBoundingClientRect();
    const x = (e.clientX - r.left) / s;
    const y = (e.clientY - r.top) / s;
    if (x < h.x || x > h.x + h.w || y < h.y || y > h.y + h.h) {
      hoverRef.current = null;
      releaseTo(h.depth);
    }
  };
  const leaveHover = () => {
    const h = hoverRef.current;
    hoverRef.current = null;
    if (h) releaseTo(h.depth);
  };

  const press = (h: Hotspot) => {
    const ix = h.interactions.find((i) => i.trigger.type === "whilePressing");
    if (!ix) return;
    const depth = stackRef.current.length;
    act(ix.action, ix.transition);
    const up = () => {
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", up);
      releaseTo(depth);
    };
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", up);
  };

  const hotspotEl = (h: Hotspot) => {
    if (isTimer(h)) return null;
    const find = (t: string) => h.interactions.find((i) => i.trigger.type === t);
    return (
      <div
        key={h.id}
        data-testid="hotspot"
        data-node={h.id}
        className="absolute"
        style={{
          left: h.x * s,
          top: h.y * s,
          width: h.w * s,
          height: h.h * s,
          cursor: "pointer",
          outline: flash ? "2px solid #3b82f6" : undefined,
          background: flash ? "rgba(59,130,246,0.15)" : undefined,
        }}
        onClick={(e) => {
          const ix = find("onClick");
          if (!ix) return;
          e.stopPropagation();
          act(ix.action, ix.transition);
        }}
        onMouseEnter={() => {
          const ix = find("onHover");
          if (!ix) return;
          hoverRef.current = { depth: stackRef.current.length, x: h.x, y: h.y, w: h.w, h: h.h };
          act(ix.action, ix.transition);
        }}
        onPointerDown={() => press(h)}
      />
    );
  };

  const layer = (role: "in" | "out", id: string) => {
    const l = frames[id];
    if (!l) return null;
    const motion = anim ? layerMotion(role, anim.tr, run) : { zIndex: 1 };
    return (
      <div
        key={`${role}:${id}`}
        data-layer={role}
        ref={role === "in" ? scrollerRef : undefined}
        className="absolute inset-0 overflow-y-auto overflow-x-hidden"
        style={{ ...motion, pointerEvents: role === "in" ? "auto" : "none", scrollbarWidth: "none" }}
      >
        <div data-content className="relative" style={{ width: l.frame.w * s, height: l.frame.h * s }}>
          <img src={l.url} alt={l.frame.name} draggable={false} className="block select-none" style={{ width: l.frame.w * s, height: l.frame.h * s }} />
          {role === "in" && l.frame.hotspots.map(hotspotEl)}
        </div>
      </div>
    );
  };

  const flowLabel = flowName ?? "Prototype";
  return (
    <div
      role="dialog"
      aria-label="Prototype player"
      className="fixed inset-0 z-50 flex flex-col text-neutral-100"
      style={{ background: proto?.background ?? "#1e1e1e" }}
    >
      <div className="flex items-center justify-between bg-black/60 px-3 text-xs" style={{ height: BAR_H }}>
        <div className="truncate">
          <span data-testid="player-flow">{flowLabel}</span>
          <span className="mx-2 text-neutral-400">/</span>
          <span data-testid="player-frame">{loaded?.frame.name ?? ""}</span>
        </div>
        <div className="flex gap-2">
          <button className="rounded px-2 py-1 hover:bg-white/10" onClick={restart}>
            Restart
          </button>
          <button className="rounded px-2 py-1 hover:bg-white/10" onClick={close}>
            Close
          </button>
        </div>
      </div>
      <div
        className="flex min-h-0 flex-1 items-center justify-center"
        onClick={flashHotspots}
        onMouseMove={onStageMove}
        onMouseLeave={leaveHover}
      >
        {error ? (
          <div role="alert" className="max-w-md rounded bg-red-900/80 p-4 text-sm">
            {error}
          </div>
        ) : !loaded ? (
          <div className="text-sm text-neutral-300">Loading…</div>
        ) : (
          <div ref={stageRef} className="relative overflow-hidden shadow-xl" style={{ width: fit.viewW, height: fit.viewH, background: "#fff" }}>
            {anim && layer("out", anim.from)}
            {layer("in", current.id)}
          </div>
        )}
      </div>
    </div>
  );
}
