import { useErrorStore } from "./safe";

/** Shows the latest failed command until dismissed. */
export function ErrorToast() {
  const message = useErrorStore((s) => s.message);
  const dismiss = useErrorStore((s) => s.dismiss);
  if (!message) return null;
  return (
    <div
      role="alert"
      data-testid="error-toast"
      className="absolute bottom-3 right-3 z-10 flex max-w-sm items-start gap-2 rounded bg-red-900 px-3 py-2 text-sm text-red-50"
      onPointerDown={(e) => e.stopPropagation()}
    >
      <span className="flex-1">{message}</span>
      <button aria-label="Dismiss error" onClick={dismiss}>
        ×
      </button>
    </div>
  );
}
