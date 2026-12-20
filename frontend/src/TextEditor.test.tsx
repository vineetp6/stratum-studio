// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { TextEditInfo } from "./bindings";
import { useViewStore } from "./viewStore";

const ok = { status: "ok", data: null } as const;
const m = vi.hoisted(() => {
  const never = { listen: () => Promise.resolve(() => {}) };
  return {
    getTextEditInfo: vi.fn(),
    setEditingText: vi.fn(),
    setProps: vi.fn(),
    createNode: vi.fn(),
    selectAt: vi.fn(),
    never,
  };
});

vi.mock("./bindings", () => ({
  commands: {
    getTextEditInfo: m.getTextEditInfo,
    setEditingText: m.setEditingText,
    setProps: m.setProps,
    createNode: m.createNode,
    selectAt: m.selectAt,
    setViewport: vi.fn().mockResolvedValue({ status: "ok", data: null }),
    setCanvasSize: vi.fn().mockResolvedValue({ status: "ok", data: null }),
    takeFrame: vi.fn().mockResolvedValue({ status: "ok", data: null }),
    selectionBounds: vi.fn().mockResolvedValue([]),
  },
  events: {
    menuAction: m.never,
    selectionChanged: m.never,
    sceneChanged: m.never,
    frameReady: m.never,
    commandFailed: m.never,
  },
}));

import { CanvasHost } from "./CanvasHost";
import { TextEditor } from "./TextEditor";
import { openTextEditor } from "./textEditing";

const info = (over: Partial<TextEditInfo> = {}): TextEditInfo => ({
  id: "a1",
  x: 10,
  y: 20,
  w: 100,
  h: 24,
  string: "",
  family: "Noto Sans",
  size: 16,
  weight: 400,
  line_height: 1.2,
  letter_spacing: 0,
  align: "left",
  auto_width: true,
  color: "rgba(0, 0, 0, 1)",
  ...over,
});

const reply = (data: unknown) => ({ status: "ok", data }) as const;
const editor = () => screen.getByTestId("text-editor") as HTMLTextAreaElement;
const lastJson = () => JSON.parse(m.setProps.mock.calls[m.setProps.mock.calls.length - 1][0][0].json);

beforeEach(() => {
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  for (const f of [m.getTextEditInfo, m.setEditingText, m.setProps, m.createNode, m.selectAt]) f.mockReset();
  m.getTextEditInfo.mockResolvedValue(reply(info()));
  m.setEditingText.mockResolvedValue(ok);
  m.setProps.mockResolvedValue(ok);
  useViewStore.setState({
    editingText: null,
    tool: "select",
    selection: [],
    viewport: { pan_x: 5, pan_y: 7, zoom: 2 },
  });
});
afterEach(cleanup);

describe("TextEditor", () => {
  it("opens focused over the node, scaled by the zoom, and hides the node in Rust", async () => {
    render(<TextEditor />);
    await act(() => openTextEditor("a1", true));
    const el = editor();
    expect(document.activeElement).toBe(el);
    expect(m.setEditingText).toHaveBeenCalledWith("a1");
    expect(el.style.left).toBe("25px"); // 10 * 2 + 5
    expect(el.style.top).toBe("47px"); // 20 * 2 + 7
    expect(el.style.fontSize).toBe("32px");
    expect(el.style.color).toBe("rgb(0, 0, 0)");
  });

  it("commits the typed string through setProps on blur as one call", async () => {
    render(<TextEditor />);
    await act(() => openTextEditor("a1", true));
    fireEvent.change(editor(), { target: { value: "hello" } });
    fireEvent.blur(editor());
    await waitFor(() => expect(m.setProps).toHaveBeenCalledTimes(1));
    expect(m.setProps.mock.calls[0][0]).toEqual([{ node_id: "a1", json: '{"text":"hello"}' }]);
    expect(useViewStore.getState().editingText).toBeNull();
    await waitFor(() => expect(m.setEditingText).toHaveBeenLastCalledWith(null));
    expect(screen.queryByTestId("text-editor")).toBeNull();
  });

  it("Escape commits, Ctrl+Enter commits, Enter does not", async () => {
    render(<TextEditor />);
    await act(() => openTextEditor("a1", true));
    fireEvent.change(editor(), { target: { value: "a\nb" } });
    fireEvent.keyDown(editor(), { key: "Enter" });
    expect(m.setProps).not.toHaveBeenCalled();
    fireEvent.keyDown(editor(), { key: "Escape" });
    await waitFor(() => expect(m.setProps).toHaveBeenCalledTimes(1));
    expect(lastJson()).toEqual({ text: "a\nb" });

    await act(() => openTextEditor("a1"));
    fireEvent.change(editor(), { target: { value: "again" } });
    fireEvent.keyDown(editor(), { key: "Enter", ctrlKey: true });
    await waitFor(() => expect(m.setProps).toHaveBeenCalledTimes(2));
    expect(lastJson()).toEqual({ text: "again" });
  });

  it("commits once when Escape is followed by the blur from unmounting", async () => {
    render(<TextEditor />);
    await act(() => openTextEditor("a1", true));
    const el = editor();
    fireEvent.change(el, { target: { value: "x" } });
    fireEvent.keyDown(el, { key: "Escape" });
    fireEvent.blur(el);
    await waitFor(() => expect(m.setProps).toHaveBeenCalled());
    expect(m.setProps).toHaveBeenCalledTimes(1);
  });

  it("an empty string is sent so Rust deletes the node", async () => {
    render(<TextEditor />);
    await act(() => openTextEditor("a1", true));
    fireEvent.blur(editor());
    await waitFor(() => expect(m.setProps).toHaveBeenCalledTimes(1));
    expect(lastJson()).toEqual({ text: "" });
  });

  it("re-opens with the current string, and an unchanged string records nothing", async () => {
    m.getTextEditInfo.mockResolvedValue(reply(info({ string: "existing", auto_width: false })));
    render(<TextEditor />);
    await act(() => openTextEditor("a1"));
    expect(editor().value).toBe("existing");
    fireEvent.blur(editor());
    await waitFor(() => expect(m.setEditingText).toHaveBeenLastCalledWith(null));
    expect(m.setProps).not.toHaveBeenCalled();
  });

  it("does not open for a node that is not text", async () => {
    m.getTextEditInfo.mockResolvedValue(reply(null));
    render(<TextEditor />);
    expect(await openTextEditor("a1")).toBe(false);
    expect(screen.queryByTestId("text-editor")).toBeNull();
    expect(m.setEditingText).not.toHaveBeenCalled();
  });
});

describe("CanvasHost text editing", () => {
  it("opens the editor after a click with the Text tool creates a node", async () => {
    m.createNode.mockResolvedValue(reply("a1"));
    useViewStore.setState({ tool: "text" });
    render(<CanvasHost />);
    const host = screen.getByTestId("canvas-host");
    host.setPointerCapture = () => {};
    host.releasePointerCapture = () => {};
    host.hasPointerCapture = () => false;
    fireEvent.pointerDown(host, { button: 0, clientX: 50, clientY: 60, pointerId: 1 });
    fireEvent.pointerUp(host, { button: 0, clientX: 50, clientY: 60, pointerId: 1 });
    await waitFor(() => expect(screen.getByTestId("text-editor")).toBeTruthy());
    expect(m.createNode).toHaveBeenCalledWith("text", 22.5, 26.5, 0, 0, null);
    expect(document.activeElement).toBe(editor());
    expect(useViewStore.getState().editingText?.created).toBe(true);
  });

  it("double-click on a text node and Enter with it selected re-open the editor", async () => {
    m.selectAt.mockResolvedValue(reply(["a1"]));
    m.getTextEditInfo.mockResolvedValue(reply(info({ string: "hello" })));
    render(<CanvasHost />);
    fireEvent.doubleClick(screen.getByTestId("canvas-host"), { button: 0, clientX: 30, clientY: 30 });
    await waitFor(() => expect(editor().value).toBe("hello"));
    fireEvent.blur(editor());
    await waitFor(() => expect(screen.queryByTestId("text-editor")).toBeNull());

    act(() => useViewStore.setState({ selection: ["a1"] }));
    fireEvent.keyDown(window, { key: "Enter" });
    await waitFor(() => expect(editor().value).toBe("hello"));
  });

  it("canvas shortcuts do not fire while typing in the editor", async () => {
    useViewStore.setState({ selection: ["a1"] });
    render(<CanvasHost />);
    await act(() => openTextEditor("a1"));
    fireEvent.keyDown(editor(), { key: "Backspace" });
    fireEvent.keyDown(editor(), { key: "r" });
    expect(useViewStore.getState().tool).toBe("select");
    expect(useViewStore.getState().selection).toEqual(["a1"]);
  });
});
