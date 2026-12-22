// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useViewStore } from "./viewStore";

const m = vi.hoisted(() => ({
  exportImage: vi.fn(),
  exportSvgFile: vi.fn(),
  exportPdfFile: vi.fn(),
  pickSavePath: vi.fn(),
  pickFolder: vi.fn(),
  layerTree: vi.fn(),
}));

vi.mock("./bindings", () => ({ commands: m }));

import { ExportSection, exportFileName } from "./ExportSection";

const ok = { status: "ok", data: null };

beforeEach(() => {
  for (const k of ["exportImage", "exportSvgFile", "exportPdfFile"] as const) m[k].mockResolvedValue(ok);
  m.pickSavePath.mockResolvedValue({ status: "ok", data: "C:\\out\\a.png" });
  m.pickFolder.mockResolvedValue({ status: "ok", data: "C:\\out" });
  m.layerTree.mockResolvedValue([
    { id: "a", name: "Hero" },
    { id: "b", name: "Card" },
  ]);
  useViewStore.setState({ selection: [] });
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("ExportSection", () => {
  it("adds and removes rows", () => {
    render(<ExportSection />);
    expect(screen.getAllByTestId("export-row")).toHaveLength(1);
    fireEvent.click(screen.getByLabelText("Add export"));
    expect(screen.getAllByTestId("export-row")).toHaveLength(2);
    fireEvent.click(screen.getByLabelText("Remove export 1"));
    expect(screen.getAllByTestId("export-row")).toHaveLength(1);
  });

  it("exports the whole page through a save dialog when nothing is selected", async () => {
    render(<ExportSection />);
    fireEvent.change(screen.getByLabelText("Export scale 1"), { target: { value: "2" } });
    fireEvent.change(screen.getByLabelText("Export format 1"), { target: { value: "jpg" } });
    fireEvent.click(screen.getByText("Export page"));
    await waitFor(() => expect(m.exportImage).toHaveBeenCalled());
    expect(m.pickSavePath).toHaveBeenCalledWith("Untitled@2x.jpg", "jpg");
    expect(m.exportImage).toHaveBeenCalledWith("C:\\out\\a.png", "jpeg", 2, 90, null);
  });

  it("exports the selected node ids as SVG", async () => {
    useViewStore.setState({ selection: ["a"] });
    render(<ExportSection />);
    fireEvent.change(screen.getByLabelText("Export format 1"), { target: { value: "svg" } });
    fireEvent.click(screen.getByText("Export selection"));
    await waitFor(() => expect(m.exportSvgFile).toHaveBeenCalledWith("C:\\out\\a.png", ["a"]));
    expect(m.pickSavePath).toHaveBeenCalledWith("Hero.svg", "svg");
  });

  it("does nothing when the dialog is cancelled", async () => {
    m.pickSavePath.mockResolvedValue({ status: "ok", data: null });
    render(<ExportSection />);
    fireEvent.click(screen.getByText("Export page"));
    await waitFor(() => expect(m.pickSavePath).toHaveBeenCalled());
    expect(m.exportImage).not.toHaveBeenCalled();
  });

  it("uses the folder flow with several rows", async () => {
    render(<ExportSection />);
    fireEvent.click(screen.getByLabelText("Add export"));
    fireEvent.change(screen.getByLabelText("Export scale 2"), { target: { value: "3" } });
    fireEvent.change(screen.getByLabelText("Export format 2"), { target: { value: "pdf" } });
    fireEvent.click(screen.getByText("Export page"));
    await waitFor(() => expect(m.exportPdfFile).toHaveBeenCalled());
    expect(m.pickSavePath).not.toHaveBeenCalled();
    expect(m.exportImage).toHaveBeenCalledWith("C:\\out\\Untitled@1x.png", "png", 1, null, null);
    expect(m.exportPdfFile).toHaveBeenCalledWith("C:\\out\\Untitled@3x.pdf", null);
  });

  it("writes one file per node when several are selected", async () => {
    useViewStore.setState({ selection: ["a", "b"] });
    render(<ExportSection />);
    fireEvent.click(screen.getByText("Export 2 layers"));
    await waitFor(() => expect(m.exportImage).toHaveBeenCalledTimes(2));
    expect(m.exportImage).toHaveBeenCalledWith("C:\\out\\Hero@1x.png", "png", 1, null, ["a"]);
    expect(m.exportImage).toHaveBeenCalledWith("C:\\out\\Card@1x.png", "png", 1, null, ["b"]);
  });
});

describe("exportFileName", () => {
  it("builds name@scale.ext and strips illegal characters", () => {
    expect(exportFileName("a/b", 0.5, "png")).toBe("a_b@0.5x.png");
  });
});
