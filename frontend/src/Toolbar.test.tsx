// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { Toolbar } from "./Toolbar";
import { useViewStore } from "./viewStore";

describe("Toolbar", () => {
  beforeEach(() => useViewStore.setState({ tool: "select", lastShape: "rectangle" }));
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
