// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useViewStore } from "./viewStore";

const m = vi.hoisted(() => ({
  getPageSettings: vi.fn(),
  setPageSettings: vi.fn(),
  zoomToFit: vi.fn(),
}));

vi.mock("./bindings", () => ({
  commands: { getPageSettings: m.getPageSettings, setPageSettings: m.setPageSettings, zoomToFit: m.zoomToFit },
  events: { sceneChanged: { listen: () => Promise.resolve(() => {}) } },
}));
vi.mock("./Inspector", () => ({ Inspector: () => <div data-testid="inspector" /> }));

import { DesignPanel, parseHex } from "./DesignPanel";

const page = { color: "#e5e5e5", opacity: 1, visible: true, show_in_exports: false };
const patch = (p: object) => ({ color: null, opacity: null, visible: null, show_in_exports: null, ...p });

beforeEach(() => {
  m.getPageSettings.mockResolvedValue({ status: "ok", data: page });
  m.setPageSettings.mockResolvedValue({ status: "ok", data: page });
  m.zoomToFit.mockResolvedValue({ status: "ok", data: { pan_x: 5, pan_y: 6, zoom: 0.5 } });
  useViewStore.setState({
    selection: [],
    viewport: { pan_x: 0, pan_y: 0, zoom: 1 },
    canvasSize: { w: 1000, h: 600 },
  });
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

const pageSection = async () => {
  render(<DesignPanel />);
  await screen.findByTestId("page-section");
  // The section renders before the page settings load; wait for them.
  await waitFor(() => expect((screen.getByLabelText("Page colour") as HTMLInputElement).value).toBe("E5E5E5"));
};

describe("parseHex", () => {
  it("accepts 3 or 6 digits with or without #", () => {
    expect(parseHex("abc")).toBe("#aabbcc");
    expect(parseHex("#A1B2C3")).toBe("#a1b2c3");
    expect(parseHex("12")).toBeNull();
    expect(parseHex("gggggg")).toBeNull();
  });
});

describe("DesignPanel", () => {
  it("shows the Page section without a selection", async () => {
    await pageSection();
    expect(screen.queryByTestId("inspector")).toBeNull();
    expect((screen.getByLabelText("Page colour") as HTMLInputElement).value).toBe("E5E5E5");
  });

  it("shows the Inspector with a selection", () => {
    useViewStore.setState({ selection: ["a"] });
    render(<DesignPanel />);
    expect(screen.getByTestId("inspector")).toBeTruthy();
    expect(screen.queryByTestId("page-section")).toBeNull();
  });

  it("commits hex, reverting invalid input", async () => {
    await pageSection();
    const input = screen.getByLabelText("Page colour") as HTMLInputElement;
    fireEvent.change(input, { target: { value: "fa0" } });
    fireEvent.blur(input);
    await waitFor(() => expect(m.setPageSettings).toHaveBeenCalledWith(patch({ color: "#ffaa00" })));
    m.setPageSettings.mockClear();
    fireEvent.change(input, { target: { value: "zz" } });
    fireEvent.blur(input);
    expect(m.setPageSettings).not.toHaveBeenCalled();
    expect(input.value).toBe("E5E5E5");
  });

  it("commits opacity clamped to 0-100", async () => {
    await pageSection();
    const input = screen.getByLabelText("Page opacity");
    fireEvent.change(input, { target: { value: "250" } });
    fireEvent.blur(input);
    fireEvent.change(input, { target: { value: "40" } });
    fireEvent.blur(input);
    await waitFor(() => expect(m.setPageSettings).toHaveBeenCalledWith(patch({ opacity: 0.4 })));
  });

  it("toggles visibility and show in exports", async () => {
    await pageSection();
    fireEvent.click(screen.getByLabelText("Hide page colour"));
    await waitFor(() => expect(m.setPageSettings).toHaveBeenCalledWith(patch({ visible: false })));
    fireEvent.click(screen.getByLabelText("Show in exports"));
    await waitFor(() => expect(m.setPageSettings).toHaveBeenCalledWith(patch({ show_in_exports: true })));
  });

  it("zoom menu sets zoom around the canvas centre", async () => {
    render(<DesignPanel />);
    const open = () => fireEvent.click(screen.getByLabelText("Zoom"));
    open();
    fireEvent.click(screen.getByText("200%"));
    const v = useViewStore.getState().viewport;
    expect(v.zoom).toBeCloseTo(2);
    expect(v.pan_x).toBeCloseTo(-500);
    expect(v.pan_y).toBeCloseTo(-300);
    open();
    fireEvent.click(screen.getByText("50%"));
    expect(useViewStore.getState().viewport.zoom).toBeCloseTo(0.5);
    open();
    fireEvent.click(screen.getByText("Zoom in"));
    expect(useViewStore.getState().viewport.zoom).toBeCloseTo(0.625);
    open();
    fireEvent.click(screen.getByText("Zoom out"));
    expect(useViewStore.getState().viewport.zoom).toBeCloseTo(0.5);
    open();
    fireEvent.click(screen.getByText("Zoom to fit"));
    await waitFor(() => expect(m.zoomToFit).toHaveBeenCalledWith(1000, 600));
    await waitFor(() => expect(useViewStore.getState().viewport.pan_x).toBe(5));
  });
});
