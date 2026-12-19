import { create } from "zustand";
import type { Result } from "./bindings";

interface ErrorState {
  message: string | null;
  report: (message: string) => void;
  dismiss: () => void;
}

/** The latest failed command, shown by `ErrorToast`. */
export const useErrorStore = create<ErrorState>((set) => ({
  message: null,
  report: (message) => set({ message }),
  dismiss: () => set({ message: null }),
}));

/** Text for a rejected command or a thrown IPC error. */
export function describeError(e: unknown): string {
  if (typeof e === "string") return e;
  if (e && typeof e === "object" && "message" in e && typeof (e as { message: unknown }).message === "string") {
    return (e as { message: string }).message;
  }
  return "Unknown error";
}

/** Await a command. Failures are shown in the UI and resolve to undefined so the UI stays usable. */
export async function safe<T>(p: Promise<Result<T, unknown>>): Promise<T | undefined> {
  try {
    const r = await p;
    if (r.status === "ok") return r.data;
    useErrorStore.getState().report(describeError(r.error));
  } catch (e) {
    useErrorStore.getState().report(describeError(e));
  }
  return undefined;
}
