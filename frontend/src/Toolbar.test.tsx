// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { Toolbar } from "./Toolbar";
import { useViewStore } from "./viewStore";

describe("Toolbar", () => {
  beforeEach(() => useViewStore.setState({ tool: "select", lastShape: "rectangle", lastPenTool: "pen", mode: "design", drawStroke: { color: "#000000", width: 2 } }));

  it("pen dropdown selects pencil and updates the group icon", () => {
    render(<Toolbar />);
    const before = screen.getByRole("button", { name: "Pen" }).innerHTML;
    fireEvent.click(screen.getByRole("button", { name: "Pen options" }));
    fireEvent.click(screen.getByRole("menuitemradio", { name: /Pencil/ }));
    expect(useViewStore.getState().tool).toBe("pencil");
    expect(useViewStore.getState().lastPenTool).toBe("pencil");
    const pen = screen.getByRole("button", { name: "Pen" });
    expect(pen.innerHTML).not.toBe(before);
    expect(pen.title).toBe("Pencil (Shift+P)");
  });

  it("mode toggle swaps the tool set and selects pencil, then Move", () => {
    render(<Toolbar />);
    expect(screen.getByRole("button", { name: "Text" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Draw mode" }));
    expect(useViewStore.getState().mode).toBe("draw");
    expect(useViewStore.getState().tool).toBe("pencil");
    expect(screen.queryByRole("button", { name: "Text" })).toBeNull();
    expect(screen.getByRole("button", { name: "Stroke color" })).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Design mode" }));
    expect(useViewStore.getState().tool).toBe("select");
    expect(screen.getByRole("button", { name: "Text" })).toBeTruthy();
  });

  it("colour and width pickers call setDrawStroke", () => {
    render(<Toolbar />);
    fireEvent.click(screen.getByRole("button", { name: "Draw mode" }));
    fireEvent.click(screen.getByRole("button", { name: "Stroke color" }));
    fireEvent.click(screen.getByRole("menuitemradio", { name: "Color #f24822" }));
    expect(useViewStore.getState().drawStroke.color).toBe("#f24822");
    fireEvent.change(screen.getByLabelText("Custom stroke color"), { target: { value: "#123456" } });
    expect(useViewStore.getState().drawStroke.color).toBe("#123456");
    fireEvent.click(screen.getByRole("button", { name: "Stroke width" }));
    fireEvent.click(screen.getByRole("menuitemradio", { name: "8 px" }));
    expect(useViewStore.getState().drawStroke).toEqual({ color: "#123456", width: 8 });
  });
  afterEach(cleanup);

  it("choosing a shape sets the tool and updates the shape button", () => {
    render(<Toolbar />);
    const before = screen.getByRole("button", { name: "Shape" }).innerHTML;
    fireEvent.click(screen.getByRole("button", { name: "Shape options" }));
    fireEvent.click(screen.getByRole("menuitemradio", { name: /Star/ }));
    expect(useViewStore.getState().tool).toBe("star");
    expect(useViewStore.getState().lastShape).toBe("star");
    expect(screen.queryByRole("menu")).toBeNull();
    const shape = screen.getByRole("button", { name: "Shape" });
    expect(shape.innerHTML).not.toBe(before);
    expect(shape.title).toBe("Star");
    expect(shape.getAttribute("aria-pressed")).toBe("true");
  });

  it("highlights the button for the tool set via keyboard shortcut state", () => {
    render(<Toolbar />);
    expect(screen.getByRole("button", { name: "Move" }).getAttribute("aria-pressed")).toBe("true");
    act(() => useViewStore.getState().setTool("text"));
    expect(screen.getByRole("button", { name: "Text" }).getAttribute("aria-pressed")).toBe("true");
    expect(screen.getByRole("button", { name: "Move" }).getAttribute("aria-pressed")).toBe("false");
  });

  it("closes the popover on Escape", () => {
    render(<Toolbar />);
    fireEvent.click(screen.getByRole("button", { name: "Move options" }));
    expect(screen.getByRole("menu")).toBeTruthy();
    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
  });
});
