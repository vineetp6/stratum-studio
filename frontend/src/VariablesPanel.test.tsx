// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const ok = { status: "ok", data: null } as const;
const m = vi.hoisted(() => ({
  getVariables: vi.fn(),
  createCollection: vi.fn(),
  renameCollection: vi.fn(),
  deleteCollection: vi.fn(),
  addMode: vi.fn(),
  renameMode: vi.fn(),
  deleteMode: vi.fn(),
  setActiveMode: vi.fn(),
  createVariable: vi.fn(),
  renameVariable: vi.fn(),
  deleteVariable: vi.fn(),
  setVariableValue: vi.fn(),
}));

vi.mock("./bindings", () => ({
  commands: m,
  events: { sceneChanged: { listen: () => Promise.resolve(() => {}) } },
}));

import { VariablesPanel } from "./VariablesPanel";

const data = {
  collections: [
    {
      id: "c1",
      name: "Brand",
      active_mode: "m1",
      modes: [
        { id: "m1", name: "Light" },
        { id: "m2", name: "Dark" },
      ],
      variables: [
        { id: "v1", name: "colors/primary", kind: "color", values: [{ mode_id: "m1", value: { type: "color", value: "#ff0000" } }, { mode_id: "m2", value: { type: "color", value: "#00ff00" } }] },
        { id: "v2", name: "gap", kind: "number", values: [{ mode_id: "m1", value: { type: "number", value: 8 } }, { mode_id: "m2", value: { type: "number", value: 16 } }] },
        { id: "v3", name: "title", kind: "string", values: [{ mode_id: "m1", value: { type: "string", value: "Hi" } }, { mode_id: "m2", value: { type: "string", value: "Yo" } }] },
        { id: "v4", name: "flag", kind: "boolean", values: [{ mode_id: "m1", value: { type: "boolean", value: false } }, { mode_id: "m2", value: { type: "boolean", value: true } }] },
      ],
    },
  ],
};

beforeEach(() => {
  for (const f of Object.values(m)) f.mockReset().mockResolvedValue(ok);
  m.getVariables.mockResolvedValue(data);
  m.createCollection.mockResolvedValue({ status: "ok", data: "c9" });
});
afterEach(cleanup);

describe("VariablesPanel", () => {
  it("renders a column per mode and a row per variable, grouped by prefix", async () => {
    render(<VariablesPanel />);
    await screen.findAllByTestId("variable-row");
    expect(screen.getAllByTestId("mode-header")).toHaveLength(2);
    expect(screen.getAllByTestId("variable-row")).toHaveLength(4);
    expect(screen.getByTestId("variable-group").textContent).toBe("colors");
  });

  it("creates a collection, a variable and a mode with the right commands", async () => {
    render(<VariablesPanel />);
    await screen.findAllByTestId("variable-row");
    fireEvent.click(screen.getByLabelText("Add collection"));
    await waitFor(() => expect(m.createCollection).toHaveBeenCalledWith("Collection 2"));
    fireEvent.click(screen.getByLabelText("Create variable"));
    fireEvent.click(screen.getByRole("menuitem", { name: "Boolean" }));
    await waitFor(() => expect(m.createVariable).toHaveBeenCalledWith("c1", "Variable 5", "boolean"));
    fireEvent.click(screen.getByLabelText("Add mode"));
    await waitFor(() => expect(m.addMode).toHaveBeenCalledWith("c1", "Mode 3"));
  });

  it("edits cells with typed values", async () => {
    render(<VariablesPanel />);
    await screen.findAllByTestId("variable-row");
    // Two modes share the label; the first is the Light column.
    const [gap] = screen.getAllByLabelText("gap value");
    fireEvent.change(gap, { target: { value: "12" } });
    fireEvent.blur(gap);
    await waitFor(() => expect(m.setVariableValue).toHaveBeenCalledWith("c1", "v2", "m1", { type: "number", value: 12 }));

    const [title] = screen.getAllByLabelText("title value");
    fireEvent.change(title, { target: { value: "Hello" } });
    fireEvent.blur(title);
    await waitFor(() => expect(m.setVariableValue).toHaveBeenCalledWith("c1", "v3", "m1", { type: "string", value: "Hello" }));

    const [flag] = screen.getAllByLabelText("flag value");
    fireEvent.click(flag);
    await waitFor(() => expect(m.setVariableValue).toHaveBeenCalledWith("c1", "v4", "m1", { type: "boolean", value: true }));

    const hex = screen.getAllByLabelText("colors/primary value").find((e) => (e as HTMLInputElement).type === "text")!;
    fireEvent.change(hex, { target: { value: "#0000ff" } });
    fireEvent.blur(hex);
    await waitFor(() => expect(m.setVariableValue).toHaveBeenCalledWith("c1", "v1", "m1", { type: "color", value: "#0000ff" }));
  });

  it("switches the active mode", async () => {
    render(<VariablesPanel />);
    await screen.findAllByTestId("variable-row");
    fireEvent.change(screen.getByLabelText("Active mode"), { target: { value: "m2" } });
    await waitFor(() => expect(m.setActiveMode).toHaveBeenCalledWith("c1", "m2"));
  });
});
