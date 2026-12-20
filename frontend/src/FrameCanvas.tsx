import { useEffect, useRef } from "react";
import { commands, events } from "./bindings";
import { useViewStore } from "./viewStore";

export interface DecodedFrame {
  width: number;
  height: number;
  data: Uint8ClampedArray<ArrayBuffer>;
}

/** Decodes the `take_frame` body: little-endian u32 width and height, then RGBA8 rows. */
export function decodeFrame(buf: ArrayBuffer): DecodedFrame | null {
  if (buf.byteLength < 8) return null;
  const view = new DataView(buf);
  const width = view.getUint32(0, true);
  const height = view.getUint32(4, true);
  if (width === 0 || height === 0 || buf.byteLength !== 8 + width * height * 4) return null;
  return { width, height, data: new Uint8ClampedArray(buf, 8, width * height * 4) };
}

/** Paints a frame at 1:1 device pixels, resizing the canvas bitmap to match. */
export function paintFrame(canvas: HTMLCanvasElement, frame: DecodedFrame) {
  if (canvas.width !== frame.width) canvas.width = frame.width;
  if (canvas.height !== frame.height) canvas.height = frame.height;
  canvas.getContext("2d")?.putImageData(new ImageData(frame.data, frame.width, frame.height), 0, 0);
}

/**
 * Shows the rendered frames behind the overlay and reports the host size and device pixel
 * ratio to Rust, which resizes the render target and redraws.
 */
export function FrameCanvas({ host }: { host: React.RefObject<HTMLElement | null> }) {
  const canvas = useRef<HTMLCanvasElement>(null);

  useEffect(() => {
    const el = host.current;
    if (!el) return;
    let raf = 0;
    const report = () => {
      cancelAnimationFrame(raf);
      raf = requestAnimationFrame(() => {
        const r = el.getBoundingClientRect();
        if (r.width > 0 && r.height > 0) {
          useViewStore.getState().setCanvasSize(r.width, r.height);
          void commands.setCanvasSize(r.width, r.height, window.devicePixelRatio || 1).catch(() => {});
        }
      });
    };
    const ro = new ResizeObserver(report);
    ro.observe(el);
    window.addEventListener("resize", report); // also fires when devicePixelRatio changes
    report();
    return () => {
      cancelAnimationFrame(raf);
      ro.disconnect();
      window.removeEventListener("resize", report);
    };
  }, [host]);

  useEffect(() => {
    let off: (() => void) | undefined;
    let cancelled = false;
    let fetching = false;
    let again = false;
    // Fetch the newest frame; frames that arrive meanwhile are coalesced into one more fetch.
    const fetchFrame = async () => {
      if (fetching) {
        again = true;
        return;
      }
      fetching = true;
      try {
        do {
          again = false;
          const body = (await commands.takeFrame()) as unknown as ArrayBuffer;
          const frame = body instanceof ArrayBuffer ? decodeFrame(body) : null;
          if (frame && canvas.current && !cancelled) paintFrame(canvas.current, frame);
        } while (again && !cancelled);
      } catch {
        // A failed fetch only skips this frame; the next frame-ready retries.
      } finally {
        fetching = false;
      }
    };
    events.frameReady
      .listen(() => void fetchFrame())
      .then((u) => (cancelled ? u() : (off = u)))
      .catch(() => {});
    void fetchFrame(); // a frame may have been rendered before we were listening
    return () => {
      cancelled = true;
      off?.();
    };
  }, []);

  return (
    <canvas
      ref={canvas}
      data-testid="frame-canvas"
      className="pointer-events-none absolute inset-0 h-full w-full"
    />
  );
}
