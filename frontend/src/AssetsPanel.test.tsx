// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useViewStore } from "./viewStore";

const ok = <T,>(data: T) => ({ status: "ok", data }) as const;
const m = vi.hoisted(() => ({
  listComponents: vi.fn(),
  getStyles: vi.fn(),
  createInstance: vi.fn(),
  createComponent: vi.fn(),
  createColorStyle: vi.fn(),
  createTextStyle: vi.fn(),
  applyStyle: vi.fn(),
  renameStyle: vi.fn(),
  deleteStyle: vi.fn(),
  updateColorStyle: vi.fn(),
  updateTextStyle: vi.fn(),
  updateInstances: vi.fn(),
  goToMain: vi.fn(),
  deleteNodes: vi.fn(),
  setProps: vi.fn(),
  setSelection: vi.fn(),
  renderFramePng: vi.fn(),
}));

vi.mock("./bindings", () => ({
  commands: m,
  events: { sceneChanged: { listen: () => Promise.resolve(() => {}) } },
}));

import { AssetsPanel, COMPONENT_DRAG_TYPE, groupComponents, insertInstance } from "./AssetsPanel";

const comp = (id: string, name: string, w = 100, h = 40) => ({ id, name, w, h, instance_count: 0 });
const COMPONENTS = [comp("c1", "Button/Primary"), comp("c2", "Button/Secondary"), comp("c3", "Card")];
const STYLES = {
  colors: [{ id: "s1", name: "Brand", color: "#ff0000ff" }],
  texts: [{ id: "t1", name: "Heading Style", font_family: "Noto Sans", font_size: 18, font_weight: 700, line_height: 1.2, letter_spacing: 0, text_align: "left" }],
};

beforeEach(() => {
  for (const f of Object.values(m)) f.mockReset();
  m.listComponents.mockResolvedValue(COMPONENTS);
  m.getStyles.mockResolvedValue(STYLES);
  m.renderFramePng.mockResolvedValue({ status: "error", error: { type: "Failed", message: "GPU unavailable" } });
  for (const k of ["createInstance", "createComponent", "createColorStyle", "createTextStyle", "goToMain"] as const) m[k].mockResolvedValue(ok("new-id"));
  for (const k of ["applyStyle", "renameStyle", "deleteStyle", "updateColorStyle", "updateTextStyle", "updateInstances", "deleteNodes", "setProps", "setSelection"] as const) m[k].mockResolvedValue(ok(null));
  useViewStore.setState({ selection: [], viewport: { pan_x: 0, pan_y: 0, zoom: 1 }, canvasSize: { w: 800, h: 600 } });
});
afterEach(cleanup);

const renderPanel = async () => {
  render(<AssetsPanel />);
  await screen.findByTestId("component-c1");
};

describe("groupComponents", () => {
  it("groups by prefix before the slash, ungrouped first", () => {
    const g = groupComponents(COMPONENTS);
    expect(g.map((x) => x.group)).toEqual([null, "Button"]);
    expect(g[1].items.map((c) => c.id)).toEqual(["c1", "c2"]);
  });
});

describe("AssetsPanel", () => {
  it("lists components in groups and styles", async () => {
    await renderPanel();
    expect(screen.getByTestId("group-Button")).toBeTruthy();
    expect(screen.getByText("Primary")).toBeTruthy();
    expect(screen.getByText("Card")).toBeTruthy();
    expect(screen.getByText("Brand")).toBeTruthy();
    expect(screen.getByText("Heading Style · 18/Auto")).toBeTruthy();
  });

  it("filters components and styles by the search text", async () => {
    await renderPanel();
    fireEvent.change(screen.getByLabelText("Search assets"), { target: { value: "head" } });
    expect(screen.queryByTestId("component-c1")).toBeNull();
    expect(screen.queryByText("Brand")).toBeNull();
    expect(screen.getByText(/Heading Style/)).toBeTruthy();
    fireEvent.change(screen.getByLabelText("Search assets"), { target: { value: "sec" } });
    expect(screen.getByTestId("component-c2")).toBeTruthy();
    expect(screen.queryByTestId("component-c1")).toBeNull();
  });

  it("click inserts an instance centred on the viewport centre", async () => {
    useViewStore.setState({ viewport: { pan_x: 100, pan_y: 0, zoom: 2 } });
    await renderPanel();
    fireEvent.click(screen.getByTestId("component-c1"));
    // centre screen (400,300) → world (150,150); component is 100x40
    await waitFor(() => expect(m.createInstance).toHaveBeenCalledWith("c1", 100, 130));
    await waitFor(() => expect(useViewStore.getState().selection).toEqual(["new-id"]));
  });

  it("dragging a component sets the drag payload", async () => {
    await renderPanel();
    const setData = vi.fn();
    fireEvent.dragStart(screen.getByTestId("component-c3"), { dataTransfer: { setData, effectAllowed: "" } });
    expect(setData).toHaveBeenCalledWith(COMPONENT_DRAG_TYPE, "c3");
  });

  it("insertInstance places the instance centred on the drop point", async () => {
    await insertInstance(comp("c3", "Card", 60, 20), 500, 400);
    expect(m.createInstance).toHaveBeenCalledWith("c3", 470, 390);
  });

  it("Create component sends the selection", async () => {
    await renderPanel();
    fireEvent.click(screen.getByLabelText("Create component"));
    expect(m.createComponent).not.toHaveBeenCalled();
    act(() => useViewStore.setState({ selection: ["a", "b"] }));
    fireEvent.click(screen.getByLabelText("Create component"));
    await waitFor(() => expect(m.createComponent).toHaveBeenCalledWith(["a", "b"]));
  });

  it("creates a colour style from the selection and starts a rename", async () => {
    useViewStore.setState({ selection: ["n1"] });
    await renderPanel();
    m.getStyles.mockResolvedValue({ ...STYLES, colors: [...STYLES.colors, { id: "new-id", name: "Color 2", color: "#00000000" }] });
    fireEvent.click(screen.getByLabelText("Create colour style"));
    await waitFor(() => expect(m.createColorStyle).toHaveBeenCalledWith("Color 2", "n1"));
    const input = await screen.findByLabelText("Style name");
    fireEvent.change(input, { target: { value: "Accent" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(m.renameStyle).toHaveBeenCalledWith("new-id", "Accent"));
  });

  it("creates a text style with the default name", async () => {
    useViewStore.setState({ selection: ["n1"] });
    await renderPanel();
    fireEvent.click(screen.getByLabelText("Create text style"));
    await waitFor(() => expect(m.createTextStyle).toHaveBeenCalledWith("Text style 2", "n1"));
  });

  it("applies colour styles to fill, Alt-click and the slot button to stroke, text styles to text", async () => {
    useViewStore.setState({ selection: ["n1"] });
    await renderPanel();
    fireEvent.click(screen.getByTestId("color-style-s1"));
    await waitFor(() => expect(m.applyStyle).toHaveBeenCalledWith(["n1"], "s1", "fill"));
    fireEvent.click(screen.getByTestId("color-style-s1"), { altKey: true });
    await waitFor(() => expect(m.applyStyle).toHaveBeenCalledWith(["n1"], "s1", "stroke"));
    m.applyStyle.mockClear();
    fireEvent.click(screen.getByLabelText("Apply Brand as stroke"));
    await waitFor(() => expect(m.applyStyle).toHaveBeenCalledTimes(1));
    fireEvent.click(screen.getByTestId("text-style-t1"));
    await waitFor(() => expect(m.applyStyle).toHaveBeenCalledWith(["n1"], "t1", "text"));
  });

  const menuAction = (testId: string, item: string) => {
    fireEvent.contextMenu(screen.getByTestId(testId));
    fireEvent.click(screen.getByRole("menuitem", { name: item }));
  };

  it("component context menu runs the right commands", async () => {
    await renderPanel();
    menuAction("component-c1", "Update instances");
    expect(m.updateInstances).toHaveBeenCalledWith("c1");
    menuAction("component-c1", "Go to main component");
    await waitFor(() => expect(m.goToMain).toHaveBeenCalledWith("c1"));
    menuAction("component-c1", "Delete component");
    expect(m.deleteNodes).toHaveBeenCalledWith(["c1"]);
    menuAction("component-c1", "Rename");
    const input = await screen.findByLabelText("Component name");
    fireEvent.change(input, { target: { value: "Button/Main" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(m.setProps).toHaveBeenCalledWith([{ node_id: "c1", json: JSON.stringify({ name: "Button/Main" }) }]));
  });

  it("style context menu renames, deletes and edits", async () => {
    await renderPanel();
    menuAction("color-style-s1", "Delete");
    expect(m.deleteStyle).toHaveBeenCalledWith("s1");

    menuAction("color-style-s1", "Edit");
    fireEvent.change(await screen.findByLabelText("Edit colour"), { target: { value: "#00ff00" } });
    await waitFor(() => expect(m.updateColorStyle).toHaveBeenCalledWith("s1", { name: null, color: "#00ff00ff" }));

    menuAction("text-style-t1", "Edit");
    const size = await screen.findByLabelText("Font size");
    fireEvent.change(size, { target: { value: "24" } });
    fireEvent.blur(size);
    await waitFor(() => expect(m.updateTextStyle).toHaveBeenCalledWith("t1", expect.objectContaining({ font_size: 24 })));
  });
});
