// @vitest-environment jsdom
import { act, cleanup, createEvent, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LayerNode } from "./bindings";
import { dropPosition, resolveDrop, visibleRows } from "./layersModel";
import { useViewStore } from "./viewStore";

const ok = { status: "ok", data: null } as const;
const m = vi.hoisted(() => ({
  layerTree: vi.fn(),
  setProps: vi.fn(),
  setSelection: vi.fn(),
  reorder: vi.fn(),
  reparent: vi.fn(),
  sceneListener: null as null | (() => void),
}));

vi.mock("./bindings", () => ({
  commands: {
    layerTree: m.layerTree,
    setProps: m.setProps,
    setSelection: m.setSelection,
    reorder: m.reorder,
    reparent: m.reparent,
  },
  events: {
    sceneChanged: {
      listen: (cb: () => void) => {
        m.sceneListener = cb;
        return Promise.resolve(() => {});
      },
    },
  },
}));

import { LayersPanel } from "./LayersPanel";

const ROOT = "root";
const node = (id: string, parent: string, index: number, depth: number, over: Partial<LayerNode> = {}): LayerNode => ({
  id,
  parent,
  index,
  depth,
  name: id.toUpperCase(),
  kind: "rectangle",
  visible: true,
  locked: false,
  is_container: false,
  is_component: false,
  child_count: 0,
  ...over,
});

// Scene order: F(frame: a, b), c.   Display order: c, F, b, a.
const TREE: LayerNode[] = [
  node("f", ROOT, 0, 0, { is_container: true, child_count: 2, kind: "frame" }),
  node("a", "f", 0, 1),
  node("b", "f", 1, 1),
  node("c", ROOT, 1, 0),
];

beforeEach(() => {
  for (const f of [m.layerTree, m.setProps, m.setSelection, m.reorder, m.reparent]) f.mockReset();
  m.layerTree.mockResolvedValue(TREE);
  for (const f of [m.setProps, m.setSelection, m.reorder, m.reparent]) f.mockResolvedValue(ok);
  useViewStore.setState({ selection: [] });
  // jsdom has no layout: give every row a 28px box starting at y = 0.
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue({
    top: 0, left: 0, right: 100, bottom: 28, width: 100, height: 28, x: 0, y: 0, toJSON: () => ({}),
  });
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

const renderPanel = async () => {
  render(<LayersPanel />);
  await screen.findByTestId("layer-f");
};

const order = () => screen.getAllByRole("treeitem").map((e) => e.getAttribute("data-testid"));

describe("layersModel", () => {
  it("lists topmost first and hides collapsed subtrees", () => {
    expect(visibleRows(TREE, new Set()).map((r) => r.id)).toEqual(["c", "f", "b", "a"]);
    expect(visibleRows(TREE, new Set(["f"])).map((r) => r.id)).toEqual(["c", "f"]);
  });

  it("maps pointer position to a drop position", () => {
    expect(dropPosition(0.1, true)).toBe("above");
    expect(dropPosition(0.5, true)).toBe("inside");
    expect(dropPosition(0.9, true)).toBe("below");
    expect(dropPosition(0.4, false)).toBe("above");
    expect(dropPosition(0.6, false)).toBe("below");
  });

  it("resolves drops to parent and index, and rejects invalid ones", () => {
    // Above c (the top layer) = last in scene order of the root's children.
    expect(resolveDrop(TREE, "a", "c", "above")).toEqual({ newParent: ROOT, index: 2 });
    // Below c = before it in scene order, after f.
    expect(resolveDrop(TREE, "a", "c", "below")).toEqual({ newParent: ROOT, index: 1 });
    // Reorder within f: drop a above b (b is the only other sibling).
    expect(resolveDrop(TREE, "a", "b", "above")).toEqual({ newParent: "f", index: 1 });
    expect(resolveDrop(TREE, "c", "f", "inside")).toEqual({ newParent: "f", index: 2 });
    expect(resolveDrop(TREE, "f", "a", "above")).toBeNull();
    expect(resolveDrop(TREE, "f", "f", "inside")).toBeNull();
    expect(resolveDrop(TREE, "a", "c", "inside")).toBeNull();
  });
});

describe("LayersPanel", () => {
  it("renders the tree in draw order with depth, and collapses frames", async () => {
    await renderPanel();
    expect(order()).toEqual(["layer-c", "layer-f", "layer-b", "layer-a"]);
    expect(screen.getByTestId("layer-a").getAttribute("aria-level")).toBe("2");
    fireEvent.click(screen.getByLabelText("Collapse"));
    expect(order()).toEqual(["layer-c", "layer-f"]);
  });

  it("virtualizes large trees", async () => {
    m.layerTree.mockResolvedValue(Array.from({ length: 5000 }, (_, i) => node(`n${i}`, ROOT, i, 0)));
    render(<LayersPanel />);
    await screen.findAllByRole("treeitem");
    expect(screen.getAllByRole("treeitem").length).toBeLessThan(40);
  });

  it("clicking selects through the backend and highlights; canvas selection highlights too", async () => {
    await renderPanel();
    fireEvent.click(screen.getByTestId("layer-a"));
    expect(m.setSelection).toHaveBeenCalledWith(["a"]);
    expect(screen.getByTestId("layer-a").getAttribute("aria-selected")).toBe("true");
    fireEvent.click(screen.getByTestId("layer-c"), { shiftKey: true });
    expect(m.setSelection).toHaveBeenLastCalledWith(["a", "c"]);

    act(() => useViewStore.getState().setSelection(["b"]));
    expect(screen.getByTestId("layer-b").getAttribute("aria-selected")).toBe("true");
    expect(screen.getByTestId("layer-a").getAttribute("aria-selected")).toBe("false");
  });

  it("renames on double click and commits with Enter", async () => {
    await renderPanel();
    fireEvent.doubleClick(screen.getByText("C"));
    const input = screen.getByLabelText("Layer name");
    fireEvent.change(input, { target: { value: "Hero" } });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(m.setProps).toHaveBeenCalledWith([{ node_id: "c", json: '{"name":"Hero"}' }]);
  });

  it("cancels a rename with Escape", async () => {
    await renderPanel();
    fireEvent.doubleClick(screen.getByText("C"));
    const input = screen.getByLabelText("Layer name");
    fireEvent.change(input, { target: { value: "Nope" } });
    fireEvent.keyDown(input, { key: "Escape" });
    expect(m.setProps).not.toHaveBeenCalled();
    expect(screen.queryByLabelText("Layer name")).toBeNull();
  });

  it("toggles visibility and lock without selecting", async () => {
    await renderPanel();
    const row = screen.getByTestId("layer-c");
    fireEvent.click(row.querySelector('[aria-label="Hide"]')!);
    expect(m.setProps).toHaveBeenLastCalledWith([{ node_id: "c", json: '{"visible":false}' }]);
    fireEvent.click(row.querySelector('[aria-label="Lock"]')!);
    expect(m.setProps).toHaveBeenLastCalledWith([{ node_id: "c", json: '{"locked":true}' }]);
    expect(m.setSelection).not.toHaveBeenCalled();
  });

  it("reparents when dropped inside a frame and reorders within a parent", async () => {
    await renderPanel();
    const drag = (from: string, to: string, clientY: number) => {
      fireEvent.dragStart(screen.getByTestId(`layer-${from}`));
      // jsdom drag events carry no coordinates, so define clientY explicitly.
      for (const type of ["dragOver", "drop"] as const) {
        const ev = createEvent[type](screen.getByTestId(`layer-${to}`));
        Object.defineProperty(ev, "clientY", { value: clientY });
        fireEvent(screen.getByTestId(`layer-${to}`), ev);
      }
    };
    drag("c", "f", 14); // middle of a frame row: inside
    await vi.waitFor(() => expect(m.reparent).toHaveBeenCalledWith("c", "f", 2));

    drag("a", "b", 2); // upper half of b: above it, same parent
    await vi.waitFor(() => expect(m.reorder).toHaveBeenCalledWith("a", 1));
  });

  it("ignores invalid drops", async () => {
    await renderPanel();
    fireEvent.dragStart(screen.getByTestId("layer-f"));
    fireEvent.drop(screen.getByTestId("layer-a"));
    expect(m.reparent).not.toHaveBeenCalled();
    expect(m.reorder).not.toHaveBeenCalled();
  });

  it("reloads the tree on scene-changed", async () => {
    await renderPanel();
    m.layerTree.mockResolvedValue([node("z", ROOT, 0, 0)]);
    await act(async () => m.sceneListener?.());
    await screen.findByTestId("layer-z");
    expect(screen.queryByTestId("layer-c")).toBeNull();
  });
});
