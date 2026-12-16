import { beforeEach, describe, expect, it } from "vitest";
import { useViewStore } from "./viewStore";
import {
  DEFAULT_VIEWPORT,
  MAX_ZOOM,
  MIN_ZOOM,
  screenToWorld,
  zoomAt,
} from "./viewport";

describe("viewport math", () => {
  it("zoomAt keeps the world point under the pointer fixed", () => {
    const v = { pan_x: 30, pan_y: -20, zoom: 1.5 };
    const before = screenToWorld(v, 200, 120);
    const after = screenToWorld(zoomAt(v, 200, 120, 2.3), 200, 120);
    expect(after.x).toBeCloseTo(before.x, 9);
    expect(after.y).toBeCloseTo(before.y, 9);
  });

  it("clamps zoom to [0.02, 256]", () => {
    expect(zoomAt(DEFAULT_VIEWPORT, 0, 0, 1e9).zoom).toBe(MAX_ZOOM);
    expect(zoomAt(DEFAULT_VIEWPORT, 0, 0, 1e-9).zoom).toBe(MIN_ZOOM);
  });
});

describe("view store", () => {
  beforeEach(() =>
    useViewStore.setState({ tool: "select", selection: [], viewport: DEFAULT_VIEWPORT }),
  );

  it("pans by exactly the delta", () => {
    useViewStore.getState().panBy(10, -5);
    expect(useViewStore.getState().viewport).toEqual({ pan_x: 10, pan_y: -5, zoom: 1 });
  });

  it("sets and clears gesture overlays", () => {
    const s = useViewStore.getState();
    s.setOverlay({ guides: [{ vertical: true, position: 5 }], marquee: { x: 0, y: 0, w: 1, h: 1 } });
    expect(useViewStore.getState().guides).toHaveLength(1);
    expect(useViewStore.getState().marquee).not.toBeNull();
    useViewStore.getState().clearOverlay();
    expect(useViewStore.getState().guides).toEqual([]);
    expect(useViewStore.getState().marquee).toBeNull();
  });

  it("sets tool and de-duplicates selection", () => {
    const s = useViewStore.getState();
    s.setTool("rectangle");
    s.setSelection(["a", "b", "a"]);
    expect(useViewStore.getState().tool).toBe("rectangle");
    expect(useViewStore.getState().selection).toEqual(["a", "b"]);
    useViewStore.getState().clearSelection();
    expect(useViewStore.getState().selection).toEqual([]);
  });
});
