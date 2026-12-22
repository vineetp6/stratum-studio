import type { DirectionInfo, EasingInfo, TransitionInfo, TransitionKindInfo } from "./bindings";

export const EASING_CSS: Record<EasingInfo, string> = {
  linear: "linear",
  easeIn: "cubic-bezier(0.42, 0, 1, 1)",
  easeOut: "cubic-bezier(0, 0, 0.58, 1)",
  easeInOut: "cubic-bezier(0.42, 0, 0.58, 1)",
};

const OPPOSITE: Record<DirectionInfo, DirectionInfo> = { left: "right", right: "left", up: "down", down: "up" };
/** Unit vector of the movement for a direction (screen space, y down). */
const VECTOR: Record<DirectionInfo, [number, number]> = { left: [-1, 0], right: [1, 0], up: [0, -1], down: [0, 1] };

/** The transition played when going back over `tr`: same effect, opposite direction. */
export function reverseTransition(tr: TransitionInfo): TransitionInfo {
  const k = tr.kind;
  let kind: TransitionKindInfo = k;
  if (k.type === "slideIn") kind = { type: "slideOut", dir: OPPOSITE[k.dir] };
  else if (k.type === "slideOut") kind = { type: "slideIn", dir: OPPOSITE[k.dir] };
  else if (k.type === "push") kind = { type: "push", dir: OPPOSITE[k.dir] };
  return { ...tr, kind };
}

export interface LayerMotion {
  transform?: string;
  opacity?: number;
  zIndex: number;
  transition: string;
}

const translate = (dir: DirectionInfo, sign: 1 | -1) => {
  const [x, y] = VECTOR[dir];
  return `translate(${x * sign * 100}%, ${y * sign * 100}%)`;
};

/**
 * Inline style of the incoming or outgoing layer. `run` is false for the start state and true
 * for the end state; the CSS transition animates between them.
 */
export function layerMotion(role: "in" | "out", tr: TransitionInfo, run: boolean): LayerMotion {
  const ease = EASING_CSS[tr.easing];
  const transition = `transform ${tr.duration_ms}ms ${ease}, opacity ${tr.duration_ms}ms ${ease}`;
  const k = tr.kind;
  const incoming = role === "in";
  switch (k.type) {
    case "dissolve":
      return { opacity: incoming ? (run ? 1 : 0) : 1, zIndex: incoming ? 2 : 1, transition };
    case "slideIn":
      return { transform: incoming && !run ? translate(k.dir, -1) : undefined, zIndex: incoming ? 2 : 1, transition };
    case "slideOut":
      return { transform: !incoming && run ? translate(k.dir, 1) : undefined, zIndex: incoming ? 1 : 2, transition };
    case "push": {
      const transform = incoming ? (run ? undefined : translate(k.dir, -1)) : run ? translate(k.dir, 1) : undefined;
      return { transform, zIndex: incoming ? 2 : 1, transition };
    }
    default:
      return { zIndex: incoming ? 2 : 1, transition };
  }
}

/** Display scale of a frame (CSS px per frame unit) and the viewport size it is shown in. */
export function fitFrame(
  frame: { w: number; h: number },
  device: { w: number; h: number } | null,
  avail: { w: number; h: number },
): { scale: number; viewW: number; viewH: number } {
  const aw = Math.max(1, avail.w);
  const ah = Math.max(1, avail.h);
  if (device) {
    const scale = Math.min(1, aw / device.w, ah / device.h);
    return { scale, viewW: device.w * scale, viewH: device.h * scale };
  }
  const scale = Math.min(1, aw / Math.max(1, frame.w));
  return { scale, viewW: frame.w * scale, viewH: Math.min(frame.h * scale, ah) };
}
