// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useViewStore } from "./viewStore";

const never = vi.hoisted(() => ({ listen: () => Promise.resolve(() => {}) }));
const ok = vi.hoisted(() => ({ status: "ok", data: null }));

vi.mock("./bindings", () => ({
  commands: {
    selectionBounds: vi.fn().mockResolvedValue([]),
    prototypeOverlay: vi.fn().mockResolvedValue({ status: "ok", data: { nodes: [], flows: [] } }),
    setViewport: vi.fn().mockResolvedValue(ok),
    setCanvasSize: vi.fn().mockResolvedValue(ok),
    takeFrame: vi.fn().mockResolvedValue(ok),
  },
  events: { menuAction: never, selectionChanged: never, sceneChanged: never, frameReady: never, commandFailed: never },
}));

import { AssetsPanel } from "./AssetsPanel";
import { CanvasHost } from "./CanvasHost";
import { LeftRail } from "./LeftRail";
import { ToolsPanel } from "./ToolsPanel";
import { VariablesPanel } from "./VariablesPanel";

function Harness() {
  const tab = useViewStore((s) => s.leftTab);
  return (
    <>
      <LeftRail />
      {tab === "assets" && <AssetsPanel />}
      {tab === "tools" && <ToolsPanel />}
      {tab === "variables" && <VariablesPanel />}
      <CanvasHost />
    </>
  );
}

const pressed = (name: string) => screen.getByRole("button", { name }).getAttribute("aria-pressed");

beforeEach(() => {
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  useViewStore.setState({ leftTab: "layers" });
});
afterEach(cleanup);

describe("LeftRail", () => {
  it("renders four items with Layers active by default", () => {
    render(<Harness />);
    for (const n of ["Layers", "Assets", "Tools", "Variables"]) expect(screen.getByRole("button", { name: n })).toBeTruthy();
    expect(pressed("Layers")).toBe("true");
    expect(pressed("Assets")).toBe("false");
    expect(useViewStore.getState().leftTab).toBe("layers");
  });

  it("clicking an item switches the panel and aria-pressed; clicking the active item keeps it", () => {
    render(<Harness />);
    fireEvent.click(screen.getByRole("button", { name: "Assets" }));
    expect(screen.getByTestId("assets-panel")).toBeTruthy();
    expect(pressed("Assets")).toBe("true");
    expect(pressed("Layers")).toBe("false");
    fireEvent.click(screen.getByRole("button", { name: "Assets" }));
    expect(screen.getByTestId("assets-panel")).toBeTruthy();
    expect(pressed("Assets")).toBe("true");
    fireEvent.click(screen.getByRole("button", { name: "Variables" }));
    expect(screen.getByTestId("variables-panel")).toBeTruthy();
  });

  it("Alt+2 / Alt+3 / Alt+4 / Alt+1 switch sections", () => {
    render(<Harness />);
    fireEvent.keyDown(window, { key: "2", code: "Digit2", altKey: true });
    expect(screen.getByTestId("assets-panel")).toBeTruthy();
    fireEvent.keyDown(window, { key: "3", code: "Digit3", altKey: true, ctrlKey: true });
    expect(screen.getByTestId("tools-panel")).toBeTruthy();
    fireEvent.keyDown(window, { key: "4", code: "Digit4", altKey: true });
    expect(pressed("Variables")).toBe("true");
    fireEvent.keyDown(window, { key: "1", code: "Digit1", altKey: true });
    expect(pressed("Layers")).toBe("true");
  });

  it("ignores Alt+digit while typing in an input", () => {
    render(<Harness />);
    fireEvent.click(screen.getByRole("button", { name: "Assets" }));
    fireEvent.keyDown(screen.getByLabelText("Search assets"), { key: "3", code: "Digit3", altKey: true });
    expect(useViewStore.getState().leftTab).toBe("assets");
  });
});
