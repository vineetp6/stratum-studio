import { commands } from "./bindings";
import { safe } from "./safe";
import { useViewStore } from "./viewStore";

/** Canvas size from the view store, with the fallback used before the first measurement. */
function canvasSize() {
  const { w, h } = useViewStore.getState().canvasSize;
  return { w: w || 1280, h: h || 800 };
}

/** Zooms by `factor` around the canvas centre. */
export function zoomByFactor(factor: number) {
  const { canvasSize: c, zoomAt } = useViewStore.getState();
  zoomAt(c.w / 2, c.h / 2, factor);
}

/** Sets an absolute zoom (1 = 100%) around the canvas centre. */
export function zoomToPercent(percent: number) {
  const current = useViewStore.getState().viewport.zoom;
  if (current > 0) zoomByFactor(percent / 100 / current);
}

export async function zoomToFit() {
  const { w, h } = canvasSize();
  const v = await safe(commands.zoomToFit(w, h));
  if (v) useViewStore.getState().setViewport(v);
}
