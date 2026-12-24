// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { NodeProps } from "./bindings";
import { useViewStore } from "./viewStore";

const ok = { status: "ok", data: null } as const;
const m = vi.hoisted(() => ({
  getNodeProps: vi.fn(),
  setProps: vi.fn(),
  getStyles: vi.fn(),
  getVariables: vi.fn(),
  bindVariable: vi.fn(),
  unbindVariable: vi.fn(),
}));

vi.mock("./bindings", () => ({
  commands: m,
  events: { sceneChanged: { listen: () => Promise.resolve(() => {}) } },
}));

import { Inspector } from "./Inspector";

const node = (over: Partial<NodeProps> = {}): NodeProps => ({
  id: "a",
  kind: "rectangle",
  x: 0,
  y: 0,
  w: 100,
  h: 50,
  opacity: 1,
  corner_radius: 0,
  point_count: 0,
  inner_ratio: 0.382,
  fills: [{ kind: "solid", color: "#ff0000ff", hash: null }],
  strokes: [],
  text: null,
  fill_style: null,
  stroke_style: null,
  text_style: null,
  bindings: {},
  ...over,
});

const variables = {
  collections: [
    {
      id: "c1",
      name: "Brand",
      active_mode: "m1",
      modes: [{ id: "m1", name: "Light" }],
      variables: [
        { id: "vc", name: "primary", kind: "color", values: [] },
        { id: "vn", name: "gap", kind: "number", values: [] },
        { id: "vb", name: "shown", kind: "boolean", values: [] },
      ],
    },
  ],
};

beforeEach(() => {
  for (const f of Object.values(m)) f.mockReset();
  m.getStyles.mockResolvedValue({ colors: [], texts: [] });
  m.getVariables.mockResolvedValue(variables);
  m.bindVariable.mockResolvedValue(ok);
  m.unbindVariable.mockResolvedValue(ok);
  m.getNodeProps.mockResolvedValue({ status: "ok", data: [node()] });
  useViewStore.setState({ selection: ["a"] });
});
afterEach(cleanup);

describe("Inspector variable bindings", () => {
  it("lists only variables of the matching type and binds the choice", async () => {
    render(<Inspector />);
    fireEvent.click(await screen.findByLabelText("Bind fill to variable"));
    const menu = screen.getByRole("menu", { name: "Fill variables" });
    expect(within(menu).getByRole("menuitem", { name: "primary" })).toBeTruthy();
    expect(within(menu).queryByRole("menuitem", { name: "gap" })).toBeNull();
    fireEvent.click(within(menu).getByRole("menuitem", { name: "primary" }));
    await waitFor(() => expect(m.bindVariable).toHaveBeenCalledWith(["a"], "fill", "vc"));
  });

  it("offers number variables for opacity", async () => {
    render(<Inspector />);
    fireEvent.click(await screen.findByLabelText("Bind opacity % to variable"));
    const menu = screen.getByRole("menu", { name: "Opacity % variables" });
    expect(within(menu).getByRole("menuitem", { name: "gap" })).toBeTruthy();
    expect(within(menu).queryByRole("menuitem", { name: "primary" })).toBeNull();
  });

  it("shows a chip for a bound property and unbinds it", async () => {
    m.getNodeProps.mockResolvedValue({ status: "ok", data: [node({ bindings: { opacity: { variable_id: "vn", name: "gap" } } })] });
    render(<Inspector />);
    const chip = await screen.findByTestId("binding-opacity");
    expect(chip.textContent).toContain("gap");
    fireEvent.click(within(chip).getByLabelText("Unbind opacity %"));
    await waitFor(() => expect(m.unbindVariable).toHaveBeenCalledWith(["a"], "opacity"));
  });
});
