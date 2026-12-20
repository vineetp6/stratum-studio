import { describe, expect, it } from "vitest";
import { addPoint, dragHandle, emptyPen, isNearFirst, removeLast, toSegments } from "./pen";

const path = (...pts: Array<[number, number]>) => pts.reduce((p, [x, y]) => addPoint(p, x, y), emptyPen());

describe("pen", () => {
  it("corner points give MoveTo and LineTo", () => {
    expect(toSegments(path([0, 0], [10, 0], [10, 10]), false)).toEqual([
      { type: "MoveTo", x: 0, y: 0 },
      { type: "LineTo", x: 10, y: 0 },
      { type: "LineTo", x: 10, y: 10 },
    ]);
  });

  it("dragHandle mirrors handles into CubicTo", () => {
    let p = path([0, 0]);
    p = dragHandle(p, 5, 0); // out (5,0)
    p = addPoint(p, 20, 0);
    p = dragHandle(p, 25, 5); // out (5,5), in (-5,-5)
    expect(toSegments(p, false)[1]).toEqual({ type: "CubicTo", x1: 5, y1: 0, x2: 15, y2: -5, x: 20, y: 0 });
  });

  it("a handle on only one end still gives a cubic", () => {
    const p = dragHandle(path([0, 0], [10, 0]), 10, 4);
    expect(toSegments(p, false)[1]).toEqual({ type: "CubicTo", x1: 0, y1: 0, x2: 10, y2: -4, x: 10, y: 0 });
  });

  it("zero-length drag leaves a corner", () => {
    const p = dragHandle(path([3, 4]), 3, 4);
    expect(p.points[0].handle).toBeNull();
  });

  it("closed path ends with Close, with a closing cubic only when handles exist", () => {
    expect(toSegments(path([0, 0], [10, 0], [10, 10]), true).slice(-1)).toEqual([{ type: "Close" }]);
    expect(toSegments(path([0, 0], [10, 0], [10, 10]), true)).toHaveLength(4);
    const p = dragHandle(path([0, 0], [10, 0], [10, 10]), 12, 12);
    const segs = toSegments(p, true);
    expect(segs[segs.length - 2]).toEqual({ type: "CubicTo", x1: 12, y1: 12, x2: 0, y2: 0, x: 0, y: 0 });
  });

  it("removeLast drops the final point", () => {
    expect(removeLast(path([0, 0], [1, 1])).points).toHaveLength(1);
    expect(removeLast(emptyPen()).points).toHaveLength(0);
  });

  it("isNearFirst uses screen pixels and needs 2+ points", () => {
    const p = path([0, 0], [100, 100]);
    expect(isNearFirst(p, 4, 0, 2)).toBe(true); // 8px
    expect(isNearFirst(p, 5, 0, 2)).toBe(false); // 10px
    expect(isNearFirst(p, 20, 0, 0.5)).toBe(false); // 10px
    expect(isNearFirst(p, 16, 0, 0.5)).toBe(true); // 8px
    expect(isNearFirst(path([0, 0]), 0, 0, 1)).toBe(false);
  });

  it("empty path has no segments", () => {
    expect(toSegments(emptyPen(), true)).toEqual([]);
  });
});
