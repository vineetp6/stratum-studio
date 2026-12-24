import { create } from "zustand";
import type { GuideLine, MarqueeRect, TextEditInfo, ViewportState } from "./bindings";
import type { Rect } from "./geometry";
import type { PenPath } from "./pen";
import type { Pt } from "./pencil";
import { DEFAULT_VIEWPORT, panBy, zoomAt } from "./viewport";

export type Tool = "select" | "pan" | "frame" | "rectangle" | "ellipse" | "text" | "line" | "arrow" | "polygon" | "star" | "pen" | "pencil";

export type ShapeTool = "rectangle" | "line" | "arrow" | "ellipse" | "polygon" | "star";
export type PenGroupTool = "pen" | "pencil";
export const SHAPE_TOOLS: readonly ShapeTool[] = ["rectangle", "line", "arrow", "ellipse", "polygon", "star"];

/** The text node whose editor overlay is open. `created` is true right after the Text tool made it. */
export type EditingText = TextEditInfo & { created: boolean };

export type LeftTab = "layers" | "assets" | "tools" | "variables";

export interface ViewState {
  /** Text node being edited in the overlay editor, if any. */
  editingText: EditingText | null;
  setEditingText: (t: EditingText | null) => void;
  /** Last shape tool chosen; shown on the toolbar shape button. */
  lastShape: ShapeTool;
  /** Last pen-group tool chosen; shown on the toolbar pen button. */
  lastPenTool: PenGroupTool;
  /** Toolbar mode: Design shows all tools, Draw shows Move, Pencil and stroke pickers. */
  mode: "design" | "draw";
  setMode: (mode: "design" | "draw") => void;
  tool: Tool;
  /** Section shown in the left panel, chosen from the left rail. */
  leftTab: LeftTab;
  setLeftTab: (tab: LeftTab) => void;
  /** Right panel tab. */
  panelTab: "design" | "prototype";
  setPanelTab: (tab: "design" | "prototype") => void;
  /** The prototype player, when open: the frame it starts on and the flow it was started from. */
  player: { start: string; flowName: string | null } | null;
  openPlayer: (start: string, flowName: string | null) => void;
  closePlayer: () => void;
  /** Interaction selected on the canvas (an arrow) or expanded in the Prototype panel. Belongs to the single selected node. */
  activeInteractionId: string | null;
  setActiveInteractionId: (id: string | null) => void;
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
  /** Pen path being drawn (world space) and the pointer position for the rubber-band preview. */
  pen: PenPath | null;
  penHover: { x: number; y: number } | null;
  setPen: (pen: PenPath | null, hover?: { x: number; y: number } | null) => void;
  /** Freehand stroke samples (world space) while the Pencil tool is drawing. */
  pencil: Pt[] | null;
  setPencil: (pts: Pt[] | null) => void;
  /** Stroke used for new vector paths from the Pen and Pencil tools. */
  drawStroke: { color: string; width: number };
  setDrawStroke: (s: Partial<{ color: string; width: number }>) => void;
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
  editingText: null,
  setEditingText: (editingText) => set({ editingText }),
  tool: "select",
  leftTab: "layers",
  setLeftTab: (leftTab) => set({ leftTab }),
  panelTab: "design",
  setPanelTab: (panelTab) =>
    set((s) => ({
      panelTab,
      // Creation tools are design-only.
      ...(panelTab === "prototype" && s.tool !== "select" && s.tool !== "pan" ? { tool: "select" as Tool, pen: null, penHover: null, pencil: null } : {}),
    })),
  player: null,
  openPlayer: (start, flowName) => set({ player: { start, flowName } }),
  closePlayer: () => set({ player: null }),
  activeInteractionId: null,
  setActiveInteractionId: (activeInteractionId) => set({ activeInteractionId }),
  lastShape: "rectangle",
  lastPenTool: "pen",
  mode: "design",
  setMode: (mode) =>
    set((s) => ({
      mode,
      ...(mode === s.mode ? {} : { tool: mode === "draw" ? "pencil" : "select", pen: null, penHover: null, pencil: null, lastPenTool: mode === "draw" ? "pencil" : s.lastPenTool }),
    })),
  selection: [],
  viewport: DEFAULT_VIEWPORT,
  canvasSize: { w: 0, h: 0 },
  guides: [],
  marquee: null,
  creation: null,
  pen: null,
  penHover: null,
  setPen: (pen, hover = null) => set({ pen, penHover: hover }),
  pencil: null,
  setPencil: (pencil) => set({ pencil }),
  drawStroke: { color: "#000000", width: 2 },
  setDrawStroke: (p) => set((s) => ({ drawStroke: { ...s.drawStroke, ...p } })),
  setTool: (tool) =>
    set((s) => ({ tool, ...(tool !== "pen" ? { pen: null, penHover: null } : {}), ...(tool !== "pencil" ? { pencil: null } : {}), lastPenTool: tool === "pen" || tool === "pencil" ? tool : s.lastPenTool, lastShape: (SHAPE_TOOLS as readonly string[]).includes(tool) ? (tool as ShapeTool) : s.lastShape })),
  setSelection: (ids) =>
    set((s) => {
      const next = [...new Set(ids)];
      const same = next.length === s.selection.length && next.every((id, i) => id === s.selection[i]);
      return same ? { selection: next } : { selection: next, activeInteractionId: null };
    }),
  clearSelection: () => set({ selection: [], activeInteractionId: null }),
  setViewport: (viewport) => set({ viewport }),
  setCanvasSize: (w, h) => set({ canvasSize: { w, h } }),
  panBy: (dx, dy) => set((s) => ({ viewport: panBy(s.viewport, dx, dy) })),
  zoomAt: (px, py, f) => set((s) => ({ viewport: zoomAt(s.viewport, px, py, f) })),
  setOverlay: (o) => set(o),
  clearOverlay: () => set({ guides: [], marquee: null, creation: null }),
}));
