import { useEffect, useState } from "react";
import { commands, events, type GpuUnavailable } from "./bindings";

/** One-line description of a GPU startup failure, naming the backends that were tried. */
export function gpuBannerText(e: GpuUnavailable): string {
  const tried = e.attempted_backends.length ? ` Tried: ${e.attempted_backends.join(", ")}.` : "";
  return `No usable GPU adapter was found, so the canvas cannot render.${tried}`;
}

/** Error banner shown when the renderer could not start. The app stays usable. */
export function GpuBanner() {
  const [error, setError] = useState<GpuUnavailable | null>(null);

  useEffect(() => {
    let off: (() => void) | undefined;
    let cancelled = false;
    events.gpuUnavailable
      .listen((e) => setError(e.payload))
      .then((u) => (cancelled ? u() : (off = u)))
      .catch(() => {});
    // The event may have fired before this listener existed.
    commands
      .gpuStatus()
      .then((s) => !cancelled && s && setError(s))
      .catch(() => {});
    return () => {
      cancelled = true;
      off?.();
    };
  }, []);

  if (!error) return null;
  return (
    <div role="alert" data-testid="gpu-banner" className="bg-red-900 px-3 py-2 text-sm text-red-50">
      {gpuBannerText(error)}
    </div>
  );
}
