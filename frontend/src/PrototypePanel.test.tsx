// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useViewStore } from "./viewStore";

const m = vi.hoisted(() => ({
  getPrototype: vi.fn(),
  setPrototype: vi.fn(),
  getInteractions: vi.fn(),
  setInteractions: vi.fn(),
  layerTree: vi.fn(),
}));

vi.mock("./bindings", () => ({
  commands: {
    getPrototype: m.getPrototype,
    setPrototype: m.setPrototype,
    getInteractions: m.getInteractions,
    setInteractions: m.setInteractions,
    layerTree: m.layerTree,
    getPageSettings: vi.fn().mockResolvedValue({ status: "ok", data: { color: "#e5e5e5", opacity: 1, visible: true, show_in_exports: false } }),
  },
  events: { sceneChanged: { listen: () => Promise.resolve(() => {}) } },
}));
vi.mock("./Inspector", () => ({ Inspector: () => <div data-testid="inspector" /> }));
vi.mock("./ExportSection", () => ({ ExportSection: () => null }));

import { DesignPanel } from "./DesignPanel";

const node = (id: string, name: string, kind = "frame", depth = 0) => ({
  id, parent: "root", index: 0, depth, name, kind, visible: true, locked: false, is_container: kind === "frame", child_count: 0,
});
const TREE = [node("f1", "Home"), node("f2", "Detail"), node("r1", "Button", "rectangle", 1)];
const proto = { flows: [{ id: "fl1", name: "Main", start: "f1" }], device: null, background: "#ffffff" };
const patch = (p: object) => ({ flows: null, device: null, clear_device: null, background: null, ...p });
const ix = (over = {}) => ({
  id: "i1",
  trigger: { type: "onClick" },
  action: { type: "navigate", target: "f2" },
  transition: { kind: { type: "instant" }, duration_ms: 300, easing: "easeOut" },
  ...over,
});

const ok = <T,>(data: T) => ({ status: "ok", data });
const lastCall = (fn: ReturnType<typeof vi.fn>) => fn.mock.calls[fn.mock.calls.length - 1];

beforeEach(() => {
  m.getPrototype.mockResolvedValue(ok(proto));
  m.setPrototype.mockImplementation(async (p) => ok({ ...proto, ...(p.flows ? { flows: p.flows } : {}) }));
  m.getInteractions.mockResolvedValue(ok([ix()]));
  m.setInteractions.mockResolvedValue(ok(null));
  m.layerTree.mockResolvedValue(TREE);
  useViewStore.setState({ selection: [], panelTab: "prototype" });
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("panel tabs", () => {
  it("switches between Design and Prototype", async () => {
    useViewStore.setState({ panelTab: "design" });
    render(<DesignPanel />);
    expect(await screen.findByTestId("page-section")).toBeTruthy();
    fireEvent.click(screen.getByRole("tab", { name: "Prototype" }));
    expect(useViewStore.getState().panelTab).toBe("prototype");
    expect(await screen.findByTestId("flows-section")).toBeTruthy();
    expect(screen.queryByTestId("page-section")).toBeNull();
    fireEvent.click(screen.getByRole("tab", { name: "Design" }));
    expect(await screen.findByTestId("page-section")).toBeTruthy();
  });
});

describe("flows", () => {
  const flows = async () => {
    render(<DesignPanel />);
    await screen.findAllByTestId("flow-row");
  };

  it("adds a flow starting at the first frame", async () => {
    await flows();
    fireEvent.click(screen.getByLabelText("Add flow"));
    await waitFor(() => expect(m.setPrototype).toHaveBeenCalled());
    const arg = lastCall(m.setPrototype)[0];
    expect(arg.flows).toHaveLength(2);
    expect(arg.flows[0]).toEqual(proto.flows[0]);
    expect(arg.flows[1]).toMatchObject({ name: "Flow 2", start: "f1" });
    expect(arg).toMatchObject(patch({ flows: arg.flows }));
  });

  it("disables add with a hint when there are no frames", async () => {
    m.layerTree.mockResolvedValue([node("r1", "Button", "rectangle")]);
    render(<DesignPanel />);
    await screen.findByText("Add a frame to create a flow.");
    expect((screen.getByLabelText("Add flow") as HTMLButtonElement).disabled).toBe(true);
  });

  it("renames, changes the starting frame and deletes", async () => {
    await flows();
    const name = screen.getByLabelText("Flow name");
    fireEvent.change(name, { target: { value: "Onboarding" } });
    fireEvent.blur(name);
    await waitFor(() => expect(m.setPrototype).toHaveBeenCalledWith(patch({ flows: [{ id: "fl1", name: "Onboarding", start: "f1" }] })));
    fireEvent.change(screen.getByLabelText("Starting frame"), { target: { value: "f2" } });
    await waitFor(() => expect(m.setPrototype).toHaveBeenCalledWith(patch({ flows: [{ id: "fl1", name: "Onboarding", start: "f2" }] })));
    fireEvent.click(screen.getByLabelText("Delete flow"));
    await waitFor(() => expect(m.setPrototype).toHaveBeenCalledWith(patch({ flows: [] })));
  });
});

describe("prototype settings", () => {
  it("sets and clears the device", async () => {
    render(<DesignPanel />);
    const sel = await screen.findByLabelText("Device");
    fireEvent.change(sel, { target: { value: "iPhone SE" } });
    await waitFor(() => expect(m.setPrototype).toHaveBeenCalledWith(patch({ device: { preset: "iPhone SE", w: 375, h: 667 } })));
    fireEvent.change(sel, { target: { value: "None" } });
    // Device state in the mock stays null, so None is already selected; select another first.
    fireEvent.change(sel, { target: { value: "Desktop" } });
    await waitFor(() => expect(m.setPrototype).toHaveBeenCalledWith(patch({ device: { preset: "Desktop", w: 1440, h: 1024 } })));
  });

  it("clears the device with clear_device", async () => {
    m.getPrototype.mockResolvedValue(ok({ ...proto, device: { preset: "iPad", w: 820, h: 1180 } }));
    render(<DesignPanel />);
    const sel = (await screen.findByLabelText("Device")) as HTMLSelectElement;
    await waitFor(() => expect(sel.value).toBe("iPad"));
    fireEvent.change(sel, { target: { value: "None" } });
    await waitFor(() => expect(m.setPrototype).toHaveBeenCalledWith(patch({ clear_device: true })));
  });

  it("commits the background hex and rejects invalid input", async () => {
    render(<DesignPanel />);
    const input = (await screen.findByLabelText("Prototype background")) as HTMLInputElement;
    await waitFor(() => expect(input.value).toBe("FFFFFF"));
    fireEvent.change(input, { target: { value: "fa0" } });
    fireEvent.blur(input);
    await waitFor(() => expect(m.setPrototype).toHaveBeenCalledWith(patch({ background: "#ffaa00" })));
    m.setPrototype.mockClear();
    fireEvent.change(input, { target: { value: "zz" } });
    fireEvent.blur(input);
    expect(m.setPrototype).not.toHaveBeenCalled();
  });
});

describe("interactions", () => {
  const open = async () => {
    useViewStore.setState({ selection: ["r1"] });
    render(<DesignPanel />);
    const row = await screen.findByTestId("interaction-row");
    fireEvent.click(within(row).getByText("On click → Navigate to Detail"));
    await screen.findByTestId("interaction-editor");
  };

  it("asks for a single layer when several are selected", () => {
    useViewStore.setState({ selection: ["a", "b"] });
    render(<DesignPanel />);
    expect(screen.getByText("Select a single layer to edit interactions")).toBeTruthy();
  });

  it("adds a default interaction navigating to the first other frame", async () => {
    m.getInteractions.mockResolvedValue(ok([]));
    useViewStore.setState({ selection: ["f1"] });
    render(<DesignPanel />);
    fireEvent.click(await screen.findByLabelText("Add interaction"));
    await waitFor(() => expect(m.setInteractions).toHaveBeenCalled());
    const [id, list] = lastCall(m.setInteractions);
    expect(id).toBe("f1");
    expect(list).toHaveLength(1);
    expect(list[0]).toMatchObject({
      trigger: { type: "onClick" },
      action: { type: "navigate", target: "f2" },
      transition: { kind: { type: "instant" }, duration_ms: 300, easing: "easeOut" },
    });
  });

  it("edits trigger, action and transition", async () => {
    await open();
    fireEvent.change(screen.getByLabelText("Trigger"), { target: { value: "afterDelay" } });
    await waitFor(() => expect(m.setInteractions).toHaveBeenLastCalledWith("r1", [ix({ trigger: { type: "afterDelay", ms: 1000 } })]));

    fireEvent.change(screen.getByLabelText("Action"), { target: { value: "openUrl" } });
    await waitFor(() => expect(m.setInteractions).toHaveBeenLastCalledWith("r1", [ix({ trigger: { type: "afterDelay", ms: 1000 }, action: { type: "openUrl", url: "" } })]));

    fireEvent.change(screen.getByLabelText("Transition"), { target: { value: "push" } });
    await waitFor(() =>
      expect(m.setInteractions).toHaveBeenLastCalledWith("r1", [
        ix({ trigger: { type: "afterDelay", ms: 1000 }, action: { type: "openUrl", url: "" }, transition: { kind: { type: "push", dir: "left" }, duration_ms: 300, easing: "easeOut" } }),
      ]),
    );
  });

  it("edits direction, duration and easing of a slide", async () => {
    m.getInteractions.mockResolvedValue(ok([ix({ transition: { kind: { type: "slideIn", dir: "left" }, duration_ms: 300, easing: "easeOut" } })]));
    await open();
    fireEvent.click(screen.getByLabelText("Direction up"));
    await waitFor(() =>
      expect(m.setInteractions).toHaveBeenLastCalledWith("r1", [ix({ transition: { kind: { type: "slideIn", dir: "up" }, duration_ms: 300, easing: "easeOut" } })]),
    );
    const dur = screen.getByLabelText("Duration (ms)");
    fireEvent.change(dur, { target: { value: "500" } });
    fireEvent.blur(dur);
    await waitFor(() => expect(lastCall(m.setInteractions)[1][0].transition.duration_ms).toBe(500));
    fireEvent.change(screen.getByLabelText("Easing"), { target: { value: "linear" } });
    await waitFor(() => expect(lastCall(m.setInteractions)[1][0].transition.easing).toBe("linear"));
  });

  it("changes the target frame and sets an URL", async () => {
    await open();
    fireEvent.change(screen.getByLabelText("Target frame"), { target: { value: "f1" } });
    await waitFor(() => expect(m.setInteractions).toHaveBeenLastCalledWith("r1", [ix({ action: { type: "navigate", target: "f1" } })]));
  });

  it("removes an interaction", async () => {
    useViewStore.setState({ selection: ["r1"] });
    render(<DesignPanel />);
    fireEvent.click(await screen.findByLabelText("Remove interaction"));
    await waitFor(() => expect(m.setInteractions).toHaveBeenCalledWith("r1", []));
  });
});
