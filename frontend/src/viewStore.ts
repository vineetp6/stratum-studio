import { create } from "zustand";
import type { GuideLine, MarqueeRect, ViewportState } from "./bindings";
import type { Rect } from "./geometry";
import { DEFAULT_VIEWPORT, panBy, zoomAt } from "./viewport";

export type Tool = "select" | "pan" | "frame" | "rectangle" | "ellipse" | "text";

export interface ViewState {
  tool: Tool;
  selection: string[];
  viewport: ViewportState;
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
  panBy: (dx: number, dy: number) => void;
  zoomAt: (px: number, py: number, factor: number) => void;
  setOverlay: (o: { guides?: GuideLine[]; marquee?: MarqueeRect | null; creation?: Rect | null }) => void;
  clearOverlay: () => void;
}

export const useViewStore = create<ViewState>((set) => ({
  tool: "select",
  selection: [],
  viewport: DEFAULT_VIEWPORT,
  guides: [],
  marquee: null,
  creation: null,
  setTool: (tool) => set({ tool }),
  setSelection: (ids) => set({ selection: [...new Set(ids)] }),
  clearSelection: () => set({ selection: [] }),
  setViewport: (viewport) => set({ viewport }),
  panBy: (dx, dy) => set((s) => ({ viewport: panBy(s.viewport, dx, dy) })),
  zoomAt: (px, py, f) => set((s) => ({ viewport: zoomAt(s.viewport, px, py, f) })),
  setOverlay: (o) => set(o),
  clearOverlay: () => set({ guides: [], marquee: null, creation: null }),
}));
