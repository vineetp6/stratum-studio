// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useViewStore } from "./viewStore";

const m = vi.hoisted(() => ({
  renderFramePng: vi.fn(),
  playerHotspots: vi.fn(),
  getPrototype: vi.fn(),
  openUrl: vi.fn(),
  never: { listen: () => Promise.resolve(() => {}) },
}));

vi.mock("./bindings", () => ({
  commands: {
    renderFramePng: m.renderFramePng,
    playerHotspots: m.playerHotspots,
    getPrototype: m.getPrototype,
    openUrl: m.openUrl,
  },
  events: { sceneChanged: m.never },
}));

import { PrototypePlayer } from "./PrototypePlayer";

const ok = <T,>(data: T) => ({ status: "ok", data });
const instant = { kind: { type: "instant" }, duration_ms: 0, easing: "linear" };
const ix = (trigger: object, action: object, transition: object = instant) => ({ id: "i", trigger, action, transition });
const spot = (id: string, interactions: object[]) => ({ id, x: 10, y: 10, w: 50, h: 50, interactions });
const frame = (name: string, hotspots: object[] = []) => ({ name, w: 200, h: 200, hotspots, anchors: [] as { id: string; x: number; y: number }[] });

let frames: Record<string, ReturnType<typeof frame>> = {};

const open = (start = "A") => {
  useViewStore.setState({ player: { start, flowName: "Main" } });
  return render(<PrototypePlayer />);
};
const shown = () => screen.getByTestId("player-frame").textContent;
const spotEl = (c: HTMLElement, id: string) => c.querySelector(`[data-node="${id}"]`) as HTMLElement;

beforeEach(() => {
  URL.createObjectURL = vi.fn(() => "blob:x");
  URL.revokeObjectURL = vi.fn();
  m.renderFramePng.mockReset().mockResolvedValue(ok(new ArrayBuffer(4)));
  m.playerHotspots.mockReset().mockImplementation(async (id: string) => ok(frames[id]));
  m.getPrototype.mockReset().mockResolvedValue(ok({ flows: [], device: null, background: "#222222" }));
  m.openUrl.mockReset().mockResolvedValue(ok(null));
  frames = {
    A: frame("Home", [
      spot("toB", [ix({ type: "onClick" }, { type: "navigate", target: "B" })]),
    ]),
    B: frame("Details", [spot("goBack", [ix({ type: "onClick" }, { type: "back" })])]),
  };
});
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  useViewStore.setState({ player: null });
});

describe("PrototypePlayer", () => {
  it("renders nothing when closed", () => {
    const { container } = render(<PrototypePlayer />);
    expect(container.firstChild).toBeNull();
  });

  it("shows the start frame and flow name, with the prototype background", async () => {
    const { container } = open();
    await waitFor(() => expect(shown()).toBe("Home"));
    expect(screen.getByTestId("player-flow").textContent).toBe("Main");
    await waitFor(() => expect((container.firstChild as HTMLElement).style.background).toContain("34, 34, 34"));
  });

  it("navigates on click, goes back with the action and with Backspace, restarts with R", async () => {
    const { container } = open();
    await waitFor(() => expect(shown()).toBe("Home"));
    fireEvent.click(spotEl(container, "toB"));
    await waitFor(() => expect(shown()).toBe("Details"));
    fireEvent.click(spotEl(container, "goBack"));
    await waitFor(() => expect(shown()).toBe("Home"));

    fireEvent.click(spotEl(container, "toB"));
    await waitFor(() => expect(shown()).toBe("Details"));
    fireEvent.keyDown(window, { key: "Backspace" });
    await waitFor(() => expect(shown()).toBe("Home"));

    fireEvent.click(spotEl(container, "toB"));
    await waitFor(() => expect(shown()).toBe("Details"));
    fireEvent.keyDown(window, { key: "r" });
    await waitFor(() => expect(shown()).toBe("Home"));
    // Restart cleared the history, so Back has nowhere to go.
    fireEvent.keyDown(window, { key: "Backspace" });
    expect(shown()).toBe("Home");
  });

  it("exits on Escape and on the Close button", async () => {
    open();
    await waitFor(() => expect(shown()).toBe("Home"));
    fireEvent.keyDown(window, { key: "Escape" });
    expect(useViewStore.getState().player).toBeNull();
    cleanup();

    open();
    await waitFor(() => expect(shown()).toBe("Home"));
    fireEvent.click(screen.getByText("Close"));
    expect(useViewStore.getState().player).toBeNull();
  });

  it("runs after-delay interactions when the frame is shown", async () => {
    frames.A = frame("Home", [spot("t", [ix({ type: "afterDelay", ms: 500 }, { type: "navigate", target: "B" })])]);
    vi.useFakeTimers();
    open();
    const flush = () => act(async () => void (await vi.advanceTimersByTimeAsync(0)));
    await flush();
    expect(shown()).toBe("Home");
    await act(async () => void (await vi.advanceTimersByTimeAsync(499)));
    expect(shown()).toBe("Home");
    await act(async () => void (await vi.advanceTimersByTimeAsync(2)));
    expect(shown()).toBe("Details");
  });

  it("cancels the after-delay timer when the frame is left", async () => {
    frames.A = frame("Home", [
      spot("toB", [ix({ type: "onClick" }, { type: "navigate", target: "B" })]),
      spot("t", [ix({ type: "afterDelay", ms: 500 }, { type: "navigate", target: "A" })]),
    ]);
    frames.B = frame("Details");
    vi.useFakeTimers();
    const { container } = open();
    await act(async () => void (await vi.advanceTimersByTimeAsync(0)));
    fireEvent.click(spotEl(container, "toB"));
    await act(async () => void (await vi.advanceTimersByTimeAsync(0)));
    expect(shown()).toBe("Details");
    await act(async () => void (await vi.advanceTimersByTimeAsync(2000)));
    expect(shown()).toBe("Details");
  });

  it("navigates on hover and returns when the pointer leaves the hotspot", async () => {
    frames.A = frame("Home", [spot("h", [ix({ type: "onHover" }, { type: "navigate", target: "B" })])]);
    frames.B = frame("Hovered");
    const { container } = open();
    await waitFor(() => expect(shown()).toBe("Home"));
    fireEvent.mouseEnter(spotEl(container, "h"));
    await waitFor(() => expect(shown()).toBe("Hovered"));
    const layer = container.querySelector('[data-layer="in"]') as HTMLElement;
    fireEvent.mouseMove(layer, { clientX: 30, clientY: 30 });
    expect(shown()).toBe("Hovered");
    fireEvent.mouseMove(layer, { clientX: 150, clientY: 150 });
    await waitFor(() => expect(shown()).toBe("Home"));
  });

  it("navigates while pressing and returns on release", async () => {
    frames.A = frame("Home", [spot("p", [ix({ type: "whilePressing" }, { type: "navigate", target: "B" })])]);
    frames.B = frame("Pressed");
    const { container } = open();
    await waitFor(() => expect(shown()).toBe("Home"));
    fireEvent.pointerDown(spotEl(container, "p"));
    await waitFor(() => expect(shown()).toBe("Pressed"));
    fireEvent.pointerUp(window);
    await waitFor(() => expect(shown()).toBe("Home"));
  });

  it("shows both frames during a transition, then only the new one", async () => {
    const dissolve = { kind: { type: "dissolve" }, duration_ms: 60, easing: "easeInOut" };
    frames.A = frame("Home", [spot("toB", [ix({ type: "onClick" }, { type: "navigate", target: "B" }, dissolve)])]);
    const { container } = open();
    await waitFor(() => expect(shown()).toBe("Home"));
    fireEvent.click(spotEl(container, "toB"));
    await waitFor(() => expect(container.querySelectorAll("[data-layer]").length).toBe(2));
    const incoming = container.querySelector('[data-layer="in"]') as HTMLElement;
    expect(incoming.style.transition).toContain("cubic-bezier(0.42, 0, 0.58, 1)");
    await waitFor(() => expect(container.querySelectorAll("[data-layer]").length).toBe(1));
    expect(shown()).toBe("Details");
  });

  it("opens links through the backend", async () => {
    frames.A = frame("Home", [spot("u", [ix({ type: "onClick" }, { type: "openUrl", url: "https://example.com" })])]);
    const { container } = open();
    await waitFor(() => expect(shown()).toBe("Home"));
    fireEvent.click(spotEl(container, "u"));
    expect(m.openUrl).toHaveBeenCalledWith("https://example.com");
  });

  it("scrolls the frame to the target node", async () => {
    frames.A = {
      ...frame("Home", [spot("s", [ix({ type: "onClick" }, { type: "scrollTo", target: "T" })])]),
      anchors: [{ id: "T", x: 0, y: 120 }],
    };
    const { container } = open();
    await waitFor(() => expect(shown()).toBe("Home"));
    fireEvent.click(spotEl(container, "s"));
    expect((container.querySelector('[data-layer="in"]') as HTMLElement).scrollTop).toBe(120);
  });

  it("shows the render error, such as a missing GPU", async () => {
    m.renderFramePng.mockResolvedValue({ status: "error", error: { type: "Failed", message: "GPU unavailable: none" } });
    open();
    expect((await screen.findByRole("alert")).textContent).toContain("GPU unavailable");
  });
});
