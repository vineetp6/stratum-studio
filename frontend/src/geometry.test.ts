import { describe, expect, it } from "vitest";
import { HANDLES, isCreationTool, isLineTool, normalizeRect, unionBounds, worldDelta, worldToScreenRect } from "./geometry";

const v = { pan_x: 10, pan_y: -20, zoom: 2 };

describe("geometry", () => {
  it("treats the shape tools as creation tools and only line and arrow as line tools", () => {
    for (const t of ["line", "arrow", "polygon", "star"]) expect(isCreationTool(t)).toBe(true);
    expect(isLineTool("line") && isLineTool("arrow")).toBe(true);
    expect(isLineTool("polygon") || isLineTool("rectangle")).toBe(false);
  });

  it("normalizes a drag in any direction", () => {
    expect(normalizeRect(50, 40, 20, 10)).toEqual({ x: 20, y: 10, w: 30, h: 30 });
    expect(normalizeRect(1, 2, 4, 6)).toEqual({ x: 1, y: 2, w: 3, h: 4 });
  });

  it("maps world rects to screen with screen = world * zoom + pan", () => {
    expect(worldToScreenRect(v, { x: 5, y: 5, w: 10, h: 20 })).toEqual({ x: 20, y: -10, w: 20, h: 40 });
  });

  it("converts client deltas to world deltas", () => {
    expect(worldDelta(v, 0, 0, 10, -4)).toEqual({ dx: 5, dy: -2 });
  });

  it("unions bounds", () => {
    expect(unionBounds([])).toBeNull();
    expect(
      unionBounds([
        { x: 0, y: 0, w: 10, h: 10 },
        { x: 20, y: -5, w: 5, h: 5 },
      ]),
    ).toEqual({ x: 0, y: -5, w: 25, h: 15 });
  });

  it("has eight distinct handles", () => {
    expect(new Set(HANDLES.map((h) => h.handle)).size).toBe(8);
  });
});
