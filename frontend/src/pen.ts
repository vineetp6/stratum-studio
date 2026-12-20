import type { PathSegment } from "./bindings";

/** An anchor in world space. `handle` is the out-handle offset; the in-handle mirrors it. */
export interface PenPoint {
  x: number;
  y: number;
  handle: { dx: number; dy: number } | null;
}

/** A path being drawn with the Pen tool (immutable; every function returns a new value). */
export interface PenPath {
  points: PenPoint[];
}

/** Distance (screen px) within which a click on the first point closes the path. */
export const CLOSE_RADIUS_PX = 8;

export const emptyPen = (): PenPath => ({ points: [] });

/** Appends a corner point. */
export const addPoint = (p: PenPath, x: number, y: number): PenPath => ({
  points: [...p.points, { x, y, handle: null }],
});

/** Drags the last point's out-handle to world position (x, y); the in-handle mirrors it. */
export function dragHandle(p: PenPath, x: number, y: number): PenPath {
  if (p.points.length === 0) return p;
  const last = p.points[p.points.length - 1];
  const dx = x - last.x;
  const dy = y - last.y;
  const handle = dx === 0 && dy === 0 ? null : { dx, dy };
  return { points: [...p.points.slice(0, -1), { ...last, handle }] };
}

export const removeLast = (p: PenPath): PenPath => ({ points: p.points.slice(0, -1) });

/** True when (x, y) is within `radiusPx` screen pixels of the first point and a path of 2+ points exists. */
export function isNearFirst(p: PenPath, x: number, y: number, zoom: number, radiusPx = CLOSE_RADIUS_PX): boolean {
  if (p.points.length < 2 || zoom <= 0) return false;
  return Math.hypot(x - p.points[0].x, y - p.points[0].y) * zoom <= radiusPx;
}

function segment(a: PenPoint, b: PenPoint): PathSegment {
  if (!a.handle && !b.handle) return { type: "LineTo", x: b.x, y: b.y };
  const out = a.handle ?? { dx: 0, dy: 0 };
  const inn = b.handle ?? { dx: 0, dy: 0 };
  return {
    type: "CubicTo",
    x1: a.x + out.dx,
    y1: a.y + out.dy,
    x2: b.x - inn.dx,
    y2: b.y - inn.dy,
    x: b.x,
    y: b.y,
  };
}

/** World-space path commands. Corners give LineTo; any handle gives CubicTo. Closed adds the closing segment and Close. */
export function toSegments(p: PenPath, closed: boolean): PathSegment[] {
  const pts = p.points;
  if (pts.length === 0) return [];
  const out: PathSegment[] = [{ type: "MoveTo", x: pts[0].x, y: pts[0].y }];
  for (let i = 1; i < pts.length; i++) out.push(segment(pts[i - 1], pts[i]));
  if (closed && pts.length > 1) {
    const last = pts[pts.length - 1];
    if (last.handle || pts[0].handle) out.push(segment(last, pts[0]));
    out.push({ type: "Close" });
  }
  return out;
}
