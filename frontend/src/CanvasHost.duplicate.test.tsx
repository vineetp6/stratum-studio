// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useViewStore } from "./viewStore";

const m = vi.hoisted(() => ({
  selectAt: vi.fn(),
  beginGesture: vi.fn(),
  updateGesture: vi.fn(),
  endGesture: vi.fn(),
  selectionBounds: vi.fn(),
  never: { listen: () => Promise.resolve(() => {}) },
}));

vi.mock("./bindings", () => ({
  commands: {
    selectAt: m.selectAt,
    beginGesture: m.beginGesture,
    updateGesture: m.updateGesture,
    endGesture: m.endGesture,
    selectionBounds: m.selectionBounds,
    prototypeOverlay: vi.fn().mockResolvedValue({ status: "ok", data: { nodes: [], flows: [] } }),
    setViewport: vi.fn().mockResolvedValue({ status: "ok", data: null }),
    setCanvasSize: vi.fn().mockResolvedValue({ status: "ok", data: null }),
    takeFrame: vi.fn().mockResolvedValue({ status: "ok", data: null }),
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
const pt = (x: number, y: number, alt = false) => ({ clientX: x, clientY: y, button: 0, pointerId: 1, altKey: alt });

beforeEach(() => {
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  Element.prototype.setPointerCapture = () => {};
  Element.prototype.releasePointerCapture = () => {};
  Element.prototype.hasPointerCapture = () => false;
  m.selectAt.mockReset().mockResolvedValue({ status: "ok", data: ["n1"] });
  m.beginGesture.mockReset().mockResolvedValue({ status: "ok", data: null });
  m.updateGesture.mockReset().mockResolvedValue({ status: "ok", data: { guides: [], marquee: null, selection: null, changed_ids: [] } });
  m.endGesture.mockReset().mockResolvedValue({ status: "ok", data: null });
  m.selectionBounds.mockReset().mockResolvedValue([{ id: "n1", x: 0, y: 0, w: 100, h: 100, locked: false }]);
  useViewStore.setState({ tool: "select", viewport: { pan_x: 0, pan_y: 0, zoom: 1 } });
});
afterEach(cleanup);

describe("CanvasHost duplicate", () => {
  it("Alt+pointerdown begins a duplicating move; plain pointerdown does not", async () => {
    render(<CanvasHost />);
    fireEvent.pointerDown(host(), pt(10, 10, true));
    await waitFor(() => expect(m.beginGesture).toHaveBeenCalledWith({ type: "Move", duplicate: true }));
    fireEvent.pointerUp(host(), pt(10, 10, true));
    await waitFor(() => expect(m.endGesture).toHaveBeenCalled());

    m.beginGesture.mockClear();
    fireEvent.pointerDown(host(), pt(10, 10));
    await waitFor(() => expect(m.beginGesture).toHaveBeenCalledWith({ type: "Move", duplicate: false }));
  });

  it("shows the copy cursor while Alt is held over the selection", async () => {
    render(<CanvasHost />);
    fireEvent.pointerMove(host(), pt(50, 50, true));
    await waitFor(() => expect(host().style.cursor).toBe("copy"));
    fireEvent.pointerMove(host(), pt(500, 500, true));
    await waitFor(() => expect(host().style.cursor).toBe("default"));
    fireEvent.pointerMove(host(), pt(50, 50, true));
    await waitFor(() => expect(host().style.cursor).toBe("copy"));
    fireEvent.keyUp(window, { key: "Alt" });
    await waitFor(() => expect(host().style.cursor).toBe("default"));
  });
});

describe("CanvasHost panel tab shortcut", () => {
  it("Shift+E toggles the panel tab and is ignored in inputs", () => {
    useViewStore.setState({ panelTab: "design" });
    render(<CanvasHost />);
    fireEvent.keyDown(window, { key: "E", shiftKey: true });
    expect(useViewStore.getState().panelTab).toBe("prototype");
    fireEvent.keyDown(window, { key: "E", shiftKey: true });
    expect(useViewStore.getState().panelTab).toBe("design");
    const input = document.createElement("input");
    document.body.appendChild(input);
    fireEvent.keyDown(input, { key: "E", shiftKey: true });
    expect(useViewStore.getState().panelTab).toBe("design");
    input.remove();
  });
});
