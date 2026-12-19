// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { ErrorToast } from "./ErrorToast";
import { safe, useErrorStore } from "./safe";

beforeEach(() => useErrorStore.getState().dismiss());
afterEach(cleanup);

describe("safe", () => {
  it("returns data and reports nothing on success", async () => {
    expect(await safe(Promise.resolve({ status: "ok" as const, data: 5 }))).toBe(5);
    expect(useErrorStore.getState().message).toBeNull();
  });

  it("reports a rejected command", async () => {
    const r = await safe(
      Promise.resolve({ status: "error" as const, error: { type: "Failed", message: "no document is open" } }),
    );
    expect(r).toBeUndefined();
    expect(useErrorStore.getState().message).toBe("no document is open");
  });

  it("reports a thrown IPC error", async () => {
    await safe(Promise.reject(new Error("ipc down")));
    expect(useErrorStore.getState().message).toBe("ipc down");
  });
});

describe("ErrorToast", () => {
  it("shows the message and can be dismissed", () => {
    useErrorStore.getState().report("boom");
    render(<ErrorToast />);
    expect(screen.getByTestId("error-toast").textContent).toContain("boom");
    fireEvent.click(screen.getByLabelText("Dismiss error"));
    expect(screen.queryByTestId("error-toast")).toBeNull();
  });
});
