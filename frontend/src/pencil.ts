import type { PathSegment } from "./bindings";

export interface Pt {
  x: number;
  y: number;
}

/** Samples closer than this (screen px) to the previous one are dropped. */
export const MIN_SAMPLE_PX = 1;
/** Ramer–Douglas–Peucker tolerance in screen px. */
export const SIMPLIFY_TOLERANCE_PX = 1.5;

/** Appends a world-space sample unless it is within `minPx` screen pixels of the last one. */
export function addSample(points: Pt[], x: number, y: number, zoom: number, minPx = MIN_SAMPLE_PX): Pt[] {
  const last = points[points.length - 1];
  if (last && Math.hypot(x - last.x, y - last.y) * zoom < minPx) return points;
  return [...points, { x, y }];
}

function distToSegment(p: Pt, a: Pt, b: Pt): number {
  const dx = b.x - a.x;
  const dy = b.y - a.y;
  const len2 = dx * dx + dy * dy;
  if (len2 === 0) return Math.hypot(p.x - a.x, p.y - a.y);
  const t = Math.max(0, Math.min(1, ((p.x - a.x) * dx + (p.y - a.y) * dy) / len2));
  return Math.hypot(p.x - (a.x + t * dx), p.y - (a.y + t * dy));
}

/** Ramer–Douglas–Peucker. `tolerance` is in the same units as the points. Endpoints are always kept. */
export function simplify(points: Pt[], tolerance: number): Pt[] {
  if (points.length < 3) return points.slice();
  const keep = new Array<boolean>(points.length).fill(false);
  keep[0] = keep[points.length - 1] = true;
  const stack: Array<[number, number]> = [[0, points.length - 1]];
  while (stack.length) {
    const [lo, hi] = stack.pop()!;
    let maxD = 0;
    let idx = -1;
    for (let i = lo + 1; i < hi; i++) {
      const d = distToSegment(points[i], points[lo], points[hi]);
      if (d > maxD) {
        maxD = d;
        idx = i;
      }
    }
    if (idx !== -1 && maxD > tolerance) {
      keep[idx] = true;
      stack.push([lo, idx], [idx, hi]);
    }
  }
  return points.filter((_, i) => keep[i]);
}

/**
 * Catmull-Rom spline through `points`, converted to cubic Béziers. The curve passes through
 * every point. Fewer than 2 points gives no path; exactly 2 gives a LineTo.
 */
export function fitCurve(points: Pt[]): PathSegment[] {
  if (points.length < 2) return [];
  const out: PathSegment[] = [{ type: "MoveTo", x: points[0].x, y: points[0].y }];
  if (points.length === 2) {
    out.push({ type: "LineTo", x: points[1].x, y: points[1].y });
    return out;
  }
  for (let i = 0; i < points.length - 1; i++) {
    const p0 = points[Math.max(i - 1, 0)];
    const p1 = points[i];
    const p2 = points[i + 1];
    const p3 = points[Math.min(i + 2, points.length - 1)];
    out.push({
      type: "CubicTo",
      x1: p1.x + (p2.x - p0.x) / 6,
      y1: p1.y + (p2.y - p0.y) / 6,
      x2: p2.x - (p3.x - p1.x) / 6,
      y2: p2.y - (p3.y - p1.y) / 6,
      x: p2.x,
      y: p2.y,
    });
  }
  return out;
}

/** Full pipeline: world-space samples to smooth world-space segments. A single point (a click) gives []. */
export function strokeToSegments(points: Pt[], zoom: number, tolerancePx = SIMPLIFY_TOLERANCE_PX): PathSegment[] {
  if (points.length < 2 || zoom <= 0) return [];
  return fitCurve(simplify(points, tolerancePx / zoom));
}
