// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useViewStore } from "./viewStore";

const m = vi.hoisted(() => ({
  selectionBounds: vi.fn(),
  prototypeOverlay: vi.fn(),
  frameAt: vi.fn(),
  getNodeProps: vi.fn(),
  getInteractions: vi.fn(),
  setInteractions: vi.fn(),
  setSelection: vi.fn(),
  deleteNodes: vi.fn(),
  layerTree: vi.fn(),
  getPrototype: vi.fn(),
  setPrototype: vi.fn(),
  never: { listen: () => Promise.resolve(() => {}) },
}));

vi.mock("./bindings", () => ({
  commands: {
    selectionBounds: m.selectionBounds,
    prototypeOverlay: m.prototypeOverlay,
    frameAt: m.frameAt,
    getNodeProps: m.getNodeProps,
    getInteractions: m.getInteractions,
    setInteractions: m.setInteractions,
    setSelection: m.setSelection,
    deleteNodes: m.deleteNodes,
    layerTree: m.layerTree,
    getPrototype: m.getPrototype,
    setPrototype: m.setPrototype,
    selectAt: vi.fn().mockResolvedValue({ status: "ok", data: [] }),
    beginGesture: vi.fn().mockResolvedValue({ status: "ok", data: null }),
    endGesture: vi.fn().mockResolvedValue({ status: "ok", data: null }),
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

const ok = <T,>(data: T) => ({ status: "ok", data });
const ix = (id: string, target: string) => ({
  id,
  trigger: { type: "onClick" },
  action: { type: "navigate", target },
  transition: { kind: { type: "instant" }, duration_ms: 300, easing: "easeOut" },
});

beforeEach(() => {
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  Element.prototype.setPointerCapture = () => {};
  Element.prototype.releasePointerCapture = () => {};
  Element.prototype.hasPointerCapture = () => false;
  m.selectionBounds.mockReset().mockResolvedValue([{ id: "n1", x: 0, y: 0, w: 100, h: 50, locked: false }]);
  m.prototypeOverlay.mockReset().mockResolvedValue(
    ok({
      nodes: [{ id: "n1", x: 0, y: 0, w: 100, h: 50, links: [{ id: "i1", target: "f2", x: 300, y: 0, w: 200, h: 100 }] }],
      flows: [{ id: "fl", name: "Main", x: 0, y: 0, w: 100, h: 50 }],
    }),
  );
  m.frameAt.mockReset().mockResolvedValue(ok("f2"));
  m.getNodeProps.mockReset().mockResolvedValue(ok([{ id: "f2", x: 300, y: 0, w: 200, h: 100 }]));
  m.getInteractions.mockReset().mockResolvedValue(ok([ix("i1", "f2")]));
  m.setInteractions.mockReset().mockResolvedValue(ok(null));
  m.setSelection.mockReset().mockResolvedValue(ok(null));
  m.deleteNodes.mockReset().mockResolvedValue(ok(null));
  m.layerTree.mockReset().mockResolvedValue([{ id: 'n1', parent: 'root', kind: 'frame', depth: 0 }]);
  m.getPrototype.mockReset().mockResolvedValue(ok({ flows: [{ id: 'fl', name: 'Main', start: 'other' }], device: null, background: null }));
  m.setPrototype.mockReset().mockImplementation(async (p: { flows: unknown[] }) => ok({ flows: p.flows, device: null, background: null }));
  useViewStore.setState({ tool: "select", panelTab: "prototype", selection: ["n1"], activeInteractionId: null, viewport: { pan_x: 0, pan_y: 0, zoom: 1 } });
});
afterEach(cleanup);

describe("Prototype overlay", () => {
  it("hides resize handles and creation tools in prototype mode", async () => {
    render(<CanvasHost />);
    await screen.findByTestId("connection-handle");
    expect(screen.queryByTestId("handle-NW")).toBeNull();
    expect(screen.queryByRole("button", { name: "Rectangle" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Shape" })).toBeNull();
    expect(screen.getByRole("button", { name: "Move" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Hand tool" })).toBeTruthy();

    useViewStore.setState({ panelTab: "design" });
    await waitFor(() => expect(screen.queryByTestId("connection-handle")).toBeNull());
    await screen.findByTestId("handle-NW");
  });

  it("dragging the handle onto a frame appends a Navigate interaction", async () => {
    render(<CanvasHost />);
    const handle = await screen.findByTestId("connection-handle");
    fireEvent.pointerDown(handle, { clientX: 100, clientY: 25, button: 0, pointerId: 1 });
    fireEvent.pointerMove(window, { clientX: 350, clientY: 40, pointerId: 1 });
    await screen.findByTestId("link-preview");
    await screen.findByTestId("link-target");
    expect(m.frameAt).toHaveBeenCalledWith(350, 40, "n1");
    fireEvent.pointerUp(window, { clientX: 350, clientY: 40, pointerId: 1 });
    await waitFor(() => expect(m.setInteractions).toHaveBeenCalledTimes(1));
    const [id, list] = m.setInteractions.mock.calls[0];
    expect(id).toBe("n1");
    expect(list).toHaveLength(2);
    expect(list[1]).toMatchObject({ trigger: { type: "onClick" }, action: { type: "navigate", target: "f2" } });
    await waitFor(() => expect(useViewStore.getState().activeInteractionId).toBe(list[1].id));
  });

  it("releasing away from a frame cancels", async () => {
    m.frameAt.mockResolvedValue(ok(null));
    render(<CanvasHost />);
    const handle = await screen.findByTestId("connection-handle");
    fireEvent.pointerDown(handle, { clientX: 100, clientY: 25, button: 0, pointerId: 1 });
    fireEvent.pointerUp(window, { clientX: 700, clientY: 400, pointerId: 1 });
    await waitFor(() => expect(m.frameAt).toHaveBeenCalled());
    await waitFor(() => expect(screen.queryByTestId("link-preview")).toBeNull());
    expect(m.setInteractions).not.toHaveBeenCalled();
  });

  it("clicking an arrow selects its source and interaction; Delete removes it", async () => {
    useViewStore.setState({ selection: [] });
    render(<CanvasHost />);
    fireEvent.click(await screen.findByTestId("arrow-hit-i1"));
    expect(useViewStore.getState().selection).toEqual(["n1"]);
    expect(useViewStore.getState().activeInteractionId).toBe("i1");
    expect(m.setSelection).toHaveBeenCalledWith(["n1"]);

    fireEvent.keyDown(window, { key: "Delete" });
    await waitFor(() => expect(m.setInteractions).toHaveBeenCalledWith("n1", []));
    expect(m.deleteNodes).not.toHaveBeenCalled();
    expect(useViewStore.getState().activeInteractionId).toBeNull();
  });

  it("dims arrows of other nodes and shows flow tags", async () => {
    useViewStore.setState({ selection: ["other"] });
    render(<CanvasHost />);
    const arrow = await screen.findByTestId("arrow");
    expect(arrow.getAttribute("data-dim")).toBe("true");
    expect((await screen.findByTestId("flow-tag")).textContent).toContain("Main");
  });

  it("shows a flow-start button for a selected unflowed top-level frame and adds a flow", async () => {
    render(<CanvasHost />);
    fireEvent.click(await screen.findByTestId("set-flow-start"));
    await waitFor(() => expect(m.setPrototype).toHaveBeenCalledTimes(1));
    const patch = m.setPrototype.mock.calls[0][0];
    expect(patch.flows).toHaveLength(2);
    expect(patch.flows[1]).toMatchObject({ name: "Flow 1", start: "n1" });
    expect(typeof patch.flows[1].id).toBe("string");
    await waitFor(() => expect(screen.queryByTestId("set-flow-start")).toBeNull());
  });

  it("hides the flow-start button for nested frames, non-frames and frames that already start a flow", async () => {
    m.layerTree.mockResolvedValue([{ id: "n1", parent: "p", kind: "frame", depth: 1 }]);
    render(<CanvasHost />);
    await screen.findByTestId("connection-handle");
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.queryByTestId("set-flow-start")).toBeNull();
    cleanup();
    m.layerTree.mockResolvedValue([{ id: "n1", parent: "root", kind: "rect", depth: 0 }]);
    render(<CanvasHost />);
    await screen.findByTestId("connection-handle");
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.queryByTestId("set-flow-start")).toBeNull();
    cleanup();
    m.layerTree.mockResolvedValue([{ id: "n1", parent: "root", kind: "frame", depth: 0 }]);
    m.getPrototype.mockResolvedValue(ok({ flows: [{ id: "fl", name: "Main", start: "n1" }], device: null, background: null }));
    render(<CanvasHost />);
    await screen.findByTestId("connection-handle");
    await new Promise((r) => setTimeout(r, 20));
    expect(screen.queryByTestId("set-flow-start")).toBeNull();
  });

  it("removes a flow with the tag's remove button and hides controls in design mode", async () => {
    render(<CanvasHost />);
    fireEvent.click(await screen.findByTestId("flow-remove"));
    await waitFor(() => expect(m.setPrototype).toHaveBeenCalledTimes(1));
    expect(m.setPrototype.mock.calls[0][0].flows).toEqual([]);
    useViewStore.setState({ panelTab: "design" });
    await waitFor(() => expect(screen.queryByTestId("set-flow-start")).toBeNull());
    expect(screen.queryByTestId("flow-remove")).toBeNull();
  });
});