// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useViewStore } from "./viewStore";

const m = vi.hoisted(() => ({ getPrototype: vi.fn(), layerTree: vi.fn() }));
vi.mock("./bindings", () => ({
  commands: { getPrototype: m.getPrototype, layerTree: m.layerTree },
  events: { sceneChanged: { listen: () => Promise.resolve(() => {}) } },
}));

import { PresentButton, selectedFrame } from "./PresentButton";

const node = (id: string, parent: string, depth: number, kind: string) => ({ id, parent, depth, kind, index: 0, name: id });
const tree = [node("f1", "root", 0, "frame"), node("r1", "f1", 1, "rectangle"), node("r0", "root", 0, "rectangle")] as never[];

beforeEach(() => {
  m.getPrototype.mockResolvedValue({
    status: "ok",
    data: { flows: [{ id: "a", name: "Onboarding", start: "f2" }, { id: "b", name: "Checkout", start: "f3" }], device: null, background: "#000000" },
  });
  m.layerTree.mockResolvedValue(tree);
  useViewStore.setState({ selection: [], player: null });
});
afterEach(cleanup);

describe("PresentButton", () => {
  it("finds the top-level frame of the selection", () => {
    expect(selectedFrame(tree, ["r1"])?.id).toBe("f1");
    expect(selectedFrame(tree, ["r0"])).toBeNull();
    expect(selectedFrame(tree, ["r1", "f1"])).toBeNull();
  });

  it("presents the first flow, or the selected frame", async () => {
    render(<PresentButton />);
    const play = screen.getByLabelText("Present");
    await waitFor(() => expect((play as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(play);
    expect(useViewStore.getState().player).toEqual({ start: "f2", flowName: "Onboarding" });
    useViewStore.setState({ selection: ["r1"] });
    await waitFor(() => expect(useViewStore.getState().selection).toEqual(["r1"]));
    fireEvent.click(play);
    expect(useViewStore.getState().player).toEqual({ start: "f1", flowName: null });
  });

  it("lists flows in the dropdown", async () => {
    render(<PresentButton />);
    fireEvent.click(screen.getByLabelText("Choose flow to present"));
    fireEvent.click(await screen.findByText("Checkout"));
    expect(useViewStore.getState().player).toEqual({ start: "f3", flowName: "Checkout" });
  });
});
