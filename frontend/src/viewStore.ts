import { create } from "zustand";
import type { GuideLine, MarqueeRect, ViewportState } from "./bindings";
import type { Rect } from "./geometry";
import { DEFAULT_VIEWPORT, panBy, zoomAt } from "./viewport";

export type Tool = "select" | "pan" | "frame" | "rectangle" | "ellipse" | "text" | "line" | "arrow" | "polygon" | "star";

export type ShapeTool = "rectangle" | "line" | "arrow" | "ellipse" | "polygon" | "star";
export const SHAPE_TOOLS: readonly ShapeTool[] = ["rectangle", "line", "arrow", "ellipse", "polygon", "star"];

export interface ViewState {
  /** Last shape tool chosen; shown on the toolbar shape button. */
  lastShape: ShapeTool;
  tool: Tool;
  selection: string[];
  viewport: ViewportState;
  /** Canvas host size in CSS px, reported by FrameCanvas. */
  canvasSize: { w: number; h: number };
  /** Alignment guides shown while a snap is active (world space). */
  guides: GuideLine[];
  /** Marquee rectangle while one is being dragged (world space). */
  marquee: MarqueeRect | null;
  /** Preview of the node being created by a creation-tool drag (world space). */
  creation: Rect | null;
  setTool: (tool: Tool) => void;
  setSelection: (ids: string[]) => void;
  clearSelection: () => void;
  setViewport: (v: ViewportState) => void;
  setCanvasSize: (w: number, h: number) => void;
  panBy: (dx: number, dy: number) => void;
  zoomAt: (px: number, py: number, factor: number) => void;
  setOverlay: (o: { guides?: GuideLine[]; marquee?: MarqueeRect | null; creation?: Rect | null }) => void;
  clearOverlay: () => void;
}

export const useViewStore = create<ViewState>((set) => ({
  tool: "select",
  lastShape: "rectangle",
  selection: [],
  viewport: DEFAULT_VIEWPORT,
  canvasSize: { w: 0, h: 0 },
  guides: [],
  marquee: null,
  creation: null,
  setTool: (tool) =>
    set((s) => ({ tool, lastShape: (SHAPE_TOOLS as readonly string[]).includes(tool) ? (tool as ShapeTool) : s.lastShape })),
  setSelection: (ids) => set({ selection: [...new Set(ids)] }),
  clearSelection: () => set({ selection: [] }),
  setViewport: (viewport) => set({ viewport }),
  setCanvasSize: (w, h) => set({ canvasSize: { w, h } }),
  panBy: (dx, dy) => set((s) => ({ viewport: panBy(s.viewport, dx, dy) })),
  zoomAt: (px, py, f) => set((s) => ({ viewport: zoomAt(s.viewport, px, py, f) })),
  setOverlay: (o) => set(o),
  clearOverlay: () => set({ guides: [], marquee: null, creation: null }),
}));
