import type { NodeBounds, ResizeHandle, ViewportState } from "./bindings";

export interface Rect {
  x: number;
  y: number;
  w: number;
  h: number;
}

/** Tools that create a node by dragging a rectangle. */
export const CREATION_TOOLS = ["frame", "rectangle", "ellipse", "text", "line", "arrow", "polygon", "star"] as const;
export type CreationTool = (typeof CREATION_TOOLS)[number];

export const isCreationTool = (t: string): t is CreationTool =>
  (CREATION_TOOLS as readonly string[]).includes(t);

/** Tools whose created node follows the drag direction (start point to end point). */
export const isLineTool = (t: string): boolean => t === "line" || t === "arrow";

/** The rectangle spanned by two corners, whichever direction the drag went. */
export function normalizeRect(x0: number, y0: number, x1: number, y1: number): Rect {
  return { x: Math.min(x0, x1), y: Math.min(y0, y1), w: Math.abs(x1 - x0), h: Math.abs(y1 - y0) };
}

/** Screen = world * zoom + pan. */
export function worldToScreenRect(v: ViewportState, r: Rect): Rect {
  return { x: r.x * v.zoom + v.pan_x, y: r.y * v.zoom + v.pan_y, w: r.w * v.zoom, h: r.h * v.zoom };
}

export function worldToScreenX(v: ViewportState, x: number): number {
  return x * v.zoom + v.pan_x;
}

export function worldToScreenY(v: ViewportState, y: number): number {
  return y * v.zoom + v.pan_y;
}

/** Union of the bounds, or null when empty. */
export function unionBounds(bs: Pick<NodeBounds, "x" | "y" | "w" | "h">[]): Rect | null {
  if (bs.length === 0) return null;
  const x0 = Math.min(...bs.map((b) => b.x));
  const y0 = Math.min(...bs.map((b) => b.y));
  const x1 = Math.max(...bs.map((b) => b.x + b.w));
  const y1 = Math.max(...bs.map((b) => b.y + b.h));
  return { x: x0, y: y0, w: x1 - x0, h: y1 - y0 };
}

/** Resize handles with their position as a fraction of the box and their cursor. */
export const HANDLES: { handle: ResizeHandle; fx: number; fy: number; cursor: string }[] = [
  { handle: "NW", fx: 0, fy: 0, cursor: "nwse-resize" },
  { handle: "N", fx: 0.5, fy: 0, cursor: "ns-resize" },
  { handle: "NE", fx: 1, fy: 0, cursor: "nesw-resize" },
  { handle: "E", fx: 1, fy: 0.5, cursor: "ew-resize" },
  { handle: "SE", fx: 1, fy: 1, cursor: "nwse-resize" },
  { handle: "S", fx: 0.5, fy: 1, cursor: "ns-resize" },
  { handle: "SW", fx: 0, fy: 1, cursor: "nesw-resize" },
  { handle: "W", fx: 0, fy: 0.5, cursor: "ew-resize" },
];

/** Total world-space delta of a pointer drag between two client positions. */
export function worldDelta(v: ViewportState, fromX: number, fromY: number, toX: number, toY: number) {
  return { dx: (toX - fromX) / v.zoom, dy: (toY - fromY) / v.zoom };
}
