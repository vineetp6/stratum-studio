// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useViewStore } from "./viewStore";

const m = vi.hoisted(() => ({
  createVector: vi.fn(),
  never: { listen: () => Promise.resolve(() => {}) },
}));

vi.mock("./bindings", () => ({
  commands: {
    createVector: m.createVector,
    setViewport: vi.fn().mockResolvedValue({ status: "ok", data: null }),
    setCanvasSize: vi.fn().mockResolvedValue({ status: "ok", data: null }),
    takeFrame: vi.fn().mockResolvedValue({ status: "ok", data: null }),
    selectionBounds: vi.fn().mockResolvedValue([]),
  },
  events: {
    menuAction: m.never,
    selectionChanged: m.never,
    sceneChanged: m.never,
    frameReady: m.never,
    commandFailed: m.never,
  },
}));

import { CanvasHost } from "./CanvasHost";

const host = () => screen.getByTestId("canvas-host");
const pt = (x: number, y: number) => ({ clientX: x, clientY: y, button: 0, pointerId: 1 });

beforeEach(() => {
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  Element.prototype.setPointerCapture = () => {};
  Element.prototype.releasePointerCapture = () => {};
  Element.prototype.hasPointerCapture = () => false;
  m.createVector.mockReset().mockResolvedValue({ status: "ok", data: "v1" });
  useViewStore.setState({
    tool: "select",
    pencil: null,
    drawStroke: { color: "#ff0000", width: 4 },
    viewport: { pan_x: 0, pan_y: 0, zoom: 1 },
  });
});
afterEach(cleanup);

describe("CanvasHost Pencil tool", () => {
  it("Shift+P selects the pencil tool", () => {
    render(<CanvasHost />);
    fireEvent.keyDown(window, { key: "P", shiftKey: true });
    expect(useViewStore.getState().tool).toBe("pencil");
  });

  it("a drag creates one open vector with the store stroke and stays in pencil", () => {
    useViewStore.setState({ tool: "pencil" });
    render(<CanvasHost />);
    fireEvent.pointerDown(host(), pt(0, 0));
    fireEvent.pointerMove(host(), pt(20, 10));
    expect(screen.getByTestId("pencil-overlay")).toBeTruthy();
    fireEvent.pointerMove(host(), pt(40, 30));
    fireEvent.pointerUp(host(), pt(40, 30));
    expect(m.createVector).toHaveBeenCalledTimes(1);
    const [segs, closed, color, width, fill, parent] = m.createVector.mock.calls[0];
    expect(segs[0]).toEqual({ type: "MoveTo", x: 0, y: 0 });
    expect(closed).toBe(false);
    expect([color, width, fill, parent]).toEqual(["#ff0000", 4, null, null]);
    expect(useViewStore.getState().tool).toBe("pencil");
    expect(useViewStore.getState().pencil).toBeNull();
  });

  it("a click creates nothing", () => {
    useViewStore.setState({ tool: "pencil" });
    render(<CanvasHost />);
    fireEvent.pointerDown(host(), pt(5, 5));
    fireEvent.pointerUp(host(), pt(5, 5));
    expect(m.createVector).not.toHaveBeenCalled();
  });

  it("Escape cancels the stroke in progress", () => {
    useViewStore.setState({ tool: "pencil" });
    render(<CanvasHost />);
    fireEvent.pointerDown(host(), pt(0, 0));
    fireEvent.pointerMove(host(), pt(20, 10));
    fireEvent.keyDown(window, { key: "Escape" });
    fireEvent.pointerUp(host(), pt(20, 10));
    expect(m.createVector).not.toHaveBeenCalled();
    expect(useViewStore.getState().pencil).toBeNull();
  });
});
