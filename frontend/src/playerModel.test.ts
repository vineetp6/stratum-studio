import { describe, expect, it } from "vitest";
import type { TransitionInfo } from "./bindings";
import { fitFrame, layerMotion, reverseTransition } from "./playerModel";

const tr = (kind: TransitionInfo["kind"]): TransitionInfo => ({ kind, duration_ms: 300, easing: "easeOut" });

describe("playerModel", () => {
  it("reverses direction for slide and push, keeps dissolve", () => {
    expect(reverseTransition(tr({ type: "push", dir: "left" })).kind).toEqual({ type: "push", dir: "right" });
    expect(reverseTransition(tr({ type: "slideIn", dir: "up" })).kind).toEqual({ type: "slideOut", dir: "down" });
    expect(reverseTransition(tr({ type: "slideOut", dir: "left" })).kind).toEqual({ type: "slideIn", dir: "right" });
    expect(reverseTransition(tr({ type: "dissolve" })).kind).toEqual({ type: "dissolve" });
  });

  it("slides the incoming layer in from the opposite side", () => {
    const t = tr({ type: "slideIn", dir: "left" });
    expect(layerMotion("in", t, false).transform).toBe("translate(100%, 0%)");
    expect(layerMotion("in", t, true).transform).toBeUndefined();
    expect(layerMotion("out", t, true).transform).toBeUndefined();
    expect(layerMotion("in", t, false).transition).toContain("cubic-bezier(0, 0, 0.58, 1)");
  });

  it("push moves both layers and slide-out moves only the outgoing one", () => {
    const push = tr({ type: "push", dir: "up" });
    expect(layerMotion("out", push, true).transform).toBe("translate(0%, -100%)");
    expect(layerMotion("in", push, false).transform).toBe("translate(0%, 100%)");
    const out = tr({ type: "slideOut", dir: "down" });
    expect(layerMotion("out", out, true).transform).toBe("translate(0%, 100%)");
    expect(layerMotion("out", out, true).zIndex).toBeGreaterThan(layerMotion("in", out, true).zIndex);
  });

  it("fits frames to the window and devices to the window", () => {
    expect(fitFrame({ w: 400, h: 3000 }, null, { w: 200, h: 500 })).toEqual({ scale: 0.5, viewW: 200, viewH: 500 });
    expect(fitFrame({ w: 100, h: 100 }, null, { w: 800, h: 600 })).toEqual({ scale: 1, viewW: 100, viewH: 100 });
    expect(fitFrame({ w: 100, h: 100 }, { w: 400, h: 800 }, { w: 1000, h: 400 })).toEqual({ scale: 0.5, viewW: 200, viewH: 400 });
  });
});
