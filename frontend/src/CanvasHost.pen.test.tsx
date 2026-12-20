// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useViewStore } from "./viewStore";

const m = vi.hoisted(() => ({
  createVector: vi.fn(),
  deleteNodes: vi.fn(),
  never: { listen: () => Promise.resolve(() => {}) },
}));

vi.mock("./bindings", () => ({
  commands: {
    createVector: m.createVector,
    deleteNodes: m.deleteNodes,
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
const click = (x: number, y: number) => {
  fireEvent.pointerDown(host(), pt(x, y));
  fireEvent.pointerUp(host(), pt(x, y));
};
const key = (k: string) => fireEvent.keyDown(window, { key: k });

beforeEach(() => {
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  Element.prototype.setPointerCapture = () => {};
  Element.prototype.releasePointerCapture = () => {};
  Element.prototype.hasPointerCapture = () => false;
  m.createVector.mockReset().mockResolvedValue({ status: "ok", data: "v1" });
  m.deleteNodes.mockReset().mockResolvedValue({ status: "ok", data: null });
  useViewStore.setState({
    tool: "select",
    selection: [],
    pen: null,
    penHover: null,
    viewport: { pan_x: 0, pan_y: 0, zoom: 1 },
  });
});
afterEach(cleanup);

describe("CanvasHost Pen tool", () => {
  it("P selects the pen tool", () => {
    render(<CanvasHost />);
    key("p");
    expect(useViewStore.getState().tool).toBe("pen");
  });

  it("clicks add corners and Enter creates an open path, then returns to select", () => {
    render(<CanvasHost />);
    key("p");
    click(10, 10);
    click(100, 10);
    click(100, 80);
    key("Enter");
    expect(m.createVector).toHaveBeenCalledTimes(1);
    expect(m.createVector).toHaveBeenCalledWith(
      [
        { type: "MoveTo", x: 10, y: 10 },
        { type: "LineTo", x: 100, y: 10 },
        { type: "LineTo", x: 100, y: 80 },
      ],
      false,
      "#000000",
      2,
      null,
      null,
    );
    expect(useViewStore.getState().tool).toBe("select");
    expect(useViewStore.getState().pen).toBeNull();
  });

  it("clicking the first point closes the path", () => {
    render(<CanvasHost />);
    key("p");
    click(10, 10);
    click(100, 10);
    click(100, 80);
    click(12, 12);
    const [segs, closed] = m.createVector.mock.calls[0];
    expect(closed).toBe(true);
    expect(segs).toHaveLength(4);
    expect(segs[3]).toEqual({ type: "Close" });
  });

  it("dragging sets mirrored handles", () => {
    render(<CanvasHost />);
    key("p");
    click(0, 0);
    fireEvent.pointerDown(host(), pt(100, 0));
    fireEvent.pointerMove(host(), pt(120, 20));
    fireEvent.pointerUp(host(), pt(120, 20));
    key("Enter");
    expect(m.createVector.mock.calls[0][0][1]).toEqual({ type: "CubicTo", x1: 0, y1: 0, x2: 80, y2: -20, x: 100, y: 0 });
  });

  it("Backspace removes the last point and does not delete selected nodes", () => {
    useViewStore.setState({ selection: ["n1"] });
    render(<CanvasHost />);
    key("p");
    click(10, 10);
    click(50, 50);
    key("Backspace");
    expect(m.deleteNodes).not.toHaveBeenCalled();
    expect(useViewStore.getState().pen?.points).toHaveLength(1);
  });

  it("Escape with fewer than 2 points cancels without creating", () => {
    render(<CanvasHost />);
    key("p");
    click(10, 10);
    key("Escape");
    expect(m.createVector).not.toHaveBeenCalled();
    expect(useViewStore.getState().tool).toBe("select");
    expect(useViewStore.getState().pen).toBeNull();
  });

  it("Escape with 2+ points finishes the open path", () => {
    render(<CanvasHost />);
    key("p");
    click(10, 10);
    click(50, 50);
    key("Escape");
    expect(m.createVector).toHaveBeenCalledTimes(1);
    expect(m.createVector.mock.calls[0][1]).toBe(false);
  });

  it("switching tool cancels the path", () => {
    render(<CanvasHost />);
    key("p");
    click(10, 10);
    click(50, 50);
    key("v");
    expect(m.createVector).not.toHaveBeenCalled();
    expect(useViewStore.getState().pen).toBeNull();
  });

  it("pointer move updates the preview and the overlay draws anchors", () => {
    render(<CanvasHost />);
    key("p");
    click(10, 10);
    fireEvent.pointerMove(host(), pt(60, 60));
    expect(useViewStore.getState().penHover).toEqual({ x: 60, y: 60 });
    expect(screen.getAllByTestId("pen-anchor")).toHaveLength(1);
  });
});
