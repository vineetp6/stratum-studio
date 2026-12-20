// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { NodeProps } from "./bindings";
import { useViewStore } from "./viewStore";

const ok = { status: "ok", data: null } as const;
const m = vi.hoisted(() => ({ getNodeProps: vi.fn(), setProps: vi.fn() }));

vi.mock("./bindings", () => ({
  commands: { getNodeProps: m.getNodeProps, setProps: m.setProps },
  events: { sceneChanged: { listen: () => Promise.resolve(() => {}) } },
}));

import { Inspector } from "./Inspector";

const props = (id: string, over: Partial<NodeProps> = {}): NodeProps => ({
  id,
  kind: "rectangle",
  x: 10,
  y: 20,
  w: 100,
  h: 50,
  opacity: 1,
  corner_radius: 0,
  point_count: 0,
  inner_ratio: 0.382,
  fills: [{ kind: "solid", color: "#ff0000ff", hash: null }],
  strokes: [],
  ...over,
});

const select = (nodes: NodeProps[]) => {
  m.getNodeProps.mockResolvedValue({ status: "ok", data: nodes });
  useViewStore.setState({ selection: nodes.map((n) => n.id) });
};

beforeEach(() => {
  m.getNodeProps.mockReset();
  m.setProps.mockReset();
  m.setProps.mockResolvedValue(ok);
  useViewStore.setState({ selection: [] });
});
afterEach(cleanup);

describe("Inspector", () => {
  it("shows an empty state without selection", () => {
    render(<Inspector />);
    expect(screen.getByText("Nothing selected")).toBeTruthy();
  });

  it("shows the selected node's values", async () => {
    select([props("a", { opacity: 0.5, corner_radius: 4 })]);
    render(<Inspector />);
    expect(((await screen.findByLabelText("X")) as HTMLInputElement).value).toBe("10");
    expect((screen.getByLabelText("W") as HTMLInputElement).value).toBe("100");
    expect((screen.getByLabelText("Opacity %") as HTMLInputElement).value).toBe("50");
    expect((screen.getByLabelText("Radius") as HTMLInputElement).value).toBe("4");
    expect((screen.getByLabelText("Fill color") as HTMLInputElement).value).toBe("#ff0000");
  });

  it("edits star points and inner ratio, and hides them for other kinds", async () => {
    select([props("s", { kind: "star", point_count: 5, inner_ratio: 0.382 })]);
    render(<Inspector />);
    const pts = (await screen.findByLabelText("Points")) as HTMLInputElement;
    expect(pts.value).toBe("5");
    expect((screen.getByLabelText("Inner %") as HTMLInputElement).value).toBe("38.2");
    fireEvent.change(pts, { target: { value: "7" } });
    fireEvent.keyDown(pts, { key: "Enter" });
    await waitFor(() => expect(m.setProps).toHaveBeenCalledWith([{ node_id: "s", json: JSON.stringify({ point_count: 7 }) }]));
    cleanup();
    select([props("r")]);
    render(<Inspector />);
    await screen.findByLabelText("X");
    expect(screen.queryByLabelText("Points")).toBeNull();
  });

  it("commits a position edit through setProps", async () => {
    select([props("a")]);
    render(<Inspector />);
    const x = (await screen.findByLabelText("X")) as HTMLInputElement;
    fireEvent.change(x, { target: { value: "42" } });
    fireEvent.keyDown(x, { key: "Enter" });
    expect(m.setProps).toHaveBeenCalledWith([{ node_id: "a", json: '{"x":42}' }]);
  });

  it("converts opacity percent to a fraction and rejects out-of-range input", async () => {
    select([props("a")]);
    render(<Inspector />);
    const o = (await screen.findByLabelText("Opacity %")) as HTMLInputElement;
    fireEvent.change(o, { target: { value: "150" } });
    fireEvent.blur(o);
    expect(m.setProps).not.toHaveBeenCalled();
    expect(o.value).toBe("100");
    fireEvent.change(o, { target: { value: "25" } });
    fireEvent.blur(o);
    expect(m.setProps).toHaveBeenCalledWith([{ node_id: "a", json: '{"opacity":0.25}' }]);
  });

  it("edits every selected node and shows Mixed for differing values", async () => {
    select([props("a", { x: 1 }), props("b", { x: 2 })]);
    render(<Inspector />);
    const x = (await screen.findByLabelText("X")) as HTMLInputElement;
    expect(x.value).toBe("");
    expect(x.placeholder).toBe("Mixed");
    fireEvent.change(x, { target: { value: "5" } });
    fireEvent.keyDown(x, { key: "Enter" });
    expect(m.setProps).toHaveBeenCalledWith([
      { node_id: "a", json: '{"x":5}' },
      { node_id: "b", json: '{"x":5}' },
    ]);
  });

  it("changes the fill color keeping alpha, and adds a stroke", async () => {
    select([props("a", { fills: [{ kind: "solid", color: "#ff000080", hash: null }] })]);
    render(<Inspector />);
    fireEvent.change(await screen.findByLabelText("Fill color"), { target: { value: "#00ff00" } });
    expect(m.setProps).toHaveBeenCalledWith([
      { node_id: "a", json: '{"fills":[{"kind":"solid","color":"#00ff0080"}]}' },
    ]);
    fireEvent.click(screen.getByLabelText("Add stroke"));
    await waitFor(() =>
      expect(m.setProps).toHaveBeenLastCalledWith([
        { node_id: "a", json: '{"strokes":[{"paint":{"kind":"solid","color":"#000000"},"width":1}]}' },
      ]),
    );
  });
});
