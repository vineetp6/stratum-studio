// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useViewStore } from "./viewStore";

const m = vi.hoisted(() => ({
  layerTree: vi.fn(),
  alignSelection: vi.fn(),
  distributeSelection: vi.fn(),
  flipSelection: vi.fn(),
  tidyUpSelection: vi.fn(),
  renameLayers: vi.fn(),
  groupSelection: vi.fn(),
  ungroupSelection: vi.fn(),
  fillPlaceholderText: vi.fn(),
  exportAllFrames: vi.fn(),
  pickFolder: vi.fn(),
}));

vi.mock("./bindings", () => ({
  commands: m,
  events: { sceneChanged: { listen: () => Promise.resolve(() => {}) } },
}));

import { ToolsPanel, renamePreview } from "./ToolsPanel";

const ok = (data: unknown = null) => ({ status: "ok", data });
const node = (id: string, name: string, kind: string) => ({ id, name, kind });

beforeEach(() => {
  m.layerTree.mockResolvedValue([
    node("a", "Hero", "rectangle"),
    node("b", "Hero Card", "frame"),
    node("c", "Title", "text"),
    node("d", "Footer", "rectangle"),
  ]);
  for (const k of ["alignSelection", "distributeSelection", "flipSelection", "tidyUpSelection", "groupSelection", "ungroupSelection"] as const)
    m[k].mockResolvedValue(ok());
  m.renameLayers.mockResolvedValue(ok(2));
  m.fillPlaceholderText.mockResolvedValue(ok(1));
  m.exportAllFrames.mockResolvedValue(ok(3));
  m.pickFolder.mockResolvedValue(ok("C:\\out"));
  useViewStore.setState({ selection: [] });
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

const btn = (name: string) => screen.getByRole("button", { name }) as HTMLButtonElement;

async function select(ids: string[]) {
  useViewStore.setState({ selection: ids });
  await waitFor(() => expect(m.layerTree).toHaveBeenCalled());
}

describe("ToolsPanel", () => {
  it("disables tools by selection count and kinds", async () => {
    render(<ToolsPanel />);
    expect(btn("Align left").disabled).toBe(true);
    expect(btn("Group selection").disabled).toBe(true);
    expect(btn("Export all frames as PNG").disabled).toBe(false);
    await select(["a"]);
    await waitFor(() => expect(btn("Group selection").disabled).toBe(false));
    expect(btn("Align left").disabled).toBe(true);
    expect(btn("Ungroup").disabled).toBe(true);
    expect(btn("Fill with placeholder text").disabled).toBe(true);
    await select(["a", "b", "c"]);
    await waitFor(() => expect(btn("Ungroup").disabled).toBe(false));
    expect(btn("Align left").disabled).toBe(false);
    expect(btn("Distribute horizontally").disabled).toBe(false);
    expect(btn("Tidy up").disabled).toBe(false);
    expect(btn("Fill with placeholder text").disabled).toBe(false);
    await select(["a", "b"]);
    await waitFor(() => expect(btn("Distribute vertically").disabled).toBe(true));
  });

  it("calls align with each kind and the parent target", async () => {
    render(<ToolsPanel />);
    await select(["a", "d"]);
    const names: [string, string][] = [
      ["Align left", "left"],
      ["Align horizontal centres", "centerH"],
      ["Align right", "right"],
      ["Align top", "top"],
      ["Align vertical middles", "centerV"],
      ["Align bottom", "bottom"],
    ];
    for (const [n, kind] of names) {
      fireEvent.click(btn(n));
      await waitFor(() => expect(m.alignSelection).toHaveBeenLastCalledWith(kind, "selection"));
    }
    fireEvent.click(screen.getByRole("button", { name: "Parent" }));
    fireEvent.click(btn("Align left"));
    await waitFor(() => expect(m.alignSelection).toHaveBeenLastCalledWith("left", "parent"));
  });

  it("allows parent alignment with one layer", async () => {
    render(<ToolsPanel />);
    await select(["a"]);
    fireEvent.click(screen.getByRole("button", { name: "Parent" }));
    expect(btn("Align top").disabled).toBe(false);
  });

  it("calls distribute, flip, tidy up, group and ungroup", async () => {
    render(<ToolsPanel />);
    await select(["a", "b", "d"]);
    await waitFor(() => expect(btn("Ungroup").disabled).toBe(false));
    fireEvent.click(btn("Distribute horizontally"));
    fireEvent.click(btn("Distribute vertically"));
    fireEvent.click(btn("Flip horizontally"));
    fireEvent.click(btn("Flip vertically"));
    fireEvent.click(btn("Tidy up"));
    fireEvent.click(btn("Group selection"));
    fireEvent.click(btn("Ungroup"));
    await waitFor(() => expect(m.ungroupSelection).toHaveBeenCalledTimes(1));
    expect(m.distributeSelection.mock.calls).toEqual([["horizontal"], ["vertical"]]);
    expect(m.flipSelection.mock.calls).toEqual([["horizontal"], ["vertical"]]);
    expect(m.tidyUpSelection).toHaveBeenCalledTimes(1);
    expect(m.groupSelection).toHaveBeenCalledTimes(1);
  });

  it("renames with the chosen mode and previews the first three names", async () => {
    m.layerTree.mockResolvedValue([
      node("a", "Box 1", "rectangle"),
      node("b", "Box 2", "rectangle"),
      node("c", "Box 3", "rectangle"),
      node("d", "Box 4", "rectangle"),
    ]);
    render(<ToolsPanel />);
    await select(["a", "b", "c", "d"]);
    await waitFor(() => expect(btn("Rename layers…").disabled).toBe(false));
    fireEvent.click(btn("Rename layers…"));
    fireEvent.change(screen.getByLabelText("Find"), { target: { value: "box" } });
    fireEvent.change(screen.getByLabelText("Replace with"), { target: { value: "Card" } });
    expect(screen.getAllByRole("listitem").map((l) => l.textContent)).toEqual(["Card 1", "Card 2", "Card 3"]);
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    await waitFor(() =>
      expect(m.renameLayers).toHaveBeenLastCalledWith({ type: "Replace", find: "box", replace: "Card", case_sensitive: false }),
    );

    fireEvent.change(screen.getByLabelText("Rename mode"), { target: { value: "Prefix" } });
    fireEvent.change(screen.getByLabelText("Prefix"), { target: { value: "x-" } });
    expect(screen.getAllByRole("listitem")[0].textContent).toBe("x-Box 1");
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    await waitFor(() => expect(m.renameLayers).toHaveBeenLastCalledWith({ type: "Prefix", prefix: "x-" }));

    fireEvent.change(screen.getByLabelText("Rename mode"), { target: { value: "Number" } });
    fireEvent.change(screen.getByLabelText("Pattern"), { target: { value: "Item {n}" } });
    fireEvent.change(screen.getByLabelText("Start at"), { target: { value: "5" } });
    expect(screen.getAllByRole("listitem").map((l) => l.textContent)).toEqual(["Item 5", "Item 6", "Item 7"]);
    fireEvent.click(screen.getByRole("button", { name: "Apply" }));
    await waitFor(() => expect(m.renameLayers).toHaveBeenLastCalledWith({ type: "Number", pattern: "Item {n}", start: 5 }));
  });

  it("computes suffix and case-sensitive previews", () => {
    expect(renamePreview(["a"], { type: "Suffix", suffix: "!" })).toEqual(["a!"]);
    expect(renamePreview(["Box box"], { type: "Replace", find: "box", replace: "x", case_sensitive: true })).toEqual(["Box x"]);
  });

  it("fills placeholder text for selected text layers", async () => {
    render(<ToolsPanel />);
    await select(["c"]);
    await waitFor(() => expect(btn("Fill with placeholder text").disabled).toBe(false));
    fireEvent.click(btn("Fill with placeholder text"));
    fireEvent.change(screen.getByLabelText("Placeholder kind"), { target: { value: "name" } });
    fireEvent.click(screen.getByRole("button", { name: "Fill" }));
    await waitFor(() => expect(m.fillPlaceholderText).toHaveBeenCalledWith("name", null));
  });

  it("exports all frames: picks a folder, then exports at the chosen scale", async () => {
    render(<ToolsPanel />);
    fireEvent.click(btn("Export all frames as PNG"));
    fireEvent.change(screen.getByLabelText("Export scale"), { target: { value: "2" } });
    fireEvent.click(screen.getByRole("button", { name: "Choose folder…" }));
    await waitFor(() => expect(m.exportAllFrames).toHaveBeenCalledWith("C:\\out", 2));
    expect(m.pickFolder.mock.invocationCallOrder[0]).toBeLessThan(m.exportAllFrames.mock.invocationCallOrder[0]);
    expect((await screen.findByTestId("tools-message")).textContent).toBe("Exported 3 frames");
  });

  it("does not export when the folder picker is cancelled", async () => {
    m.pickFolder.mockResolvedValue(ok(null));
    render(<ToolsPanel />);
    fireEvent.click(btn("Export all frames as PNG"));
    fireEvent.click(screen.getByRole("button", { name: "Choose folder…" }));
    await waitFor(() => expect(m.pickFolder).toHaveBeenCalled());
    expect(m.exportAllFrames).not.toHaveBeenCalled();
  });

  it("filters tools by name and description", () => {
    render(<ToolsPanel />);
    fireEvent.change(screen.getByLabelText("Search tools"), { target: { value: "flip" } });
    expect(screen.queryByRole("button", { name: "Align left" })).toBeNull();
    expect(screen.getByRole("button", { name: "Flip vertically" })).toBeTruthy();
    fireEvent.change(screen.getByLabelText("Search tools"), { target: { value: "folder" } });
    expect(screen.getByRole("button", { name: "Export all frames as PNG" })).toBeTruthy();
    fireEvent.change(screen.getByLabelText("Search tools"), { target: { value: "zzz" } });
    expect(screen.getByText("No tools match")).toBeTruthy();
  });
});
