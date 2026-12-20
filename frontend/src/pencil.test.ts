import { describe, expect, it } from "vitest";
import { addSample, fitCurve, simplify, strokeToSegments } from "./pencil";

describe("pencil", () => {
  it("RDP removes collinear points and keeps endpoints", () => {
    const pts = [0, 1, 2, 3, 4].map((i) => ({ x: i * 10, y: 0 }));
    expect(simplify(pts, 0.5)).toEqual([pts[0], pts[4]]);
  });

  it("RDP keeps a corner beyond tolerance", () => {
    const pts = [{ x: 0, y: 0 }, { x: 10, y: 10 }, { x: 20, y: 0 }];
    expect(simplify(pts, 1)).toHaveLength(3);
  });

  it("addSample skips points under 1 screen px", () => {
    const a = addSample([], 0, 0, 2);
    expect(addSample(a, 0.4, 0, 2)).toBe(a);
    expect(addSample(a, 0.6, 0, 2)).toHaveLength(2);
  });

  it("output starts with MoveTo and the curve passes through the simplified points", () => {
    const pts = [{ x: 0, y: 0 }, { x: 10, y: 20 }, { x: 30, y: 25 }, { x: 50, y: 0 }];
    const segs = fitCurve(pts);
    expect(segs[0]).toEqual({ type: "MoveTo", x: 0, y: 0 });
    segs.slice(1).forEach((s, i) => {
      expect(s.type).toBe("CubicTo");
      if (s.type === "CubicTo") expect([s.x, s.y]).toEqual([pts[i + 1].x, pts[i + 1].y]);
    });
  });

  it("two points give a LineTo; a single point gives nothing", () => {
    expect(strokeToSegments([{ x: 0, y: 0 }, { x: 5, y: 5 }], 1).map((s) => s.type)).toEqual(["MoveTo", "LineTo"]);
    expect(strokeToSegments([{ x: 0, y: 0 }], 1)).toEqual([]);
  });
});
