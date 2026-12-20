import { worldToScreenX, worldToScreenY } from "./geometry";
import { useViewStore } from "./viewStore";

/** Screen-space polyline preview of the freehand stroke being drawn. */
export function PencilOverlay() {
  const viewport = useViewStore((s) => s.viewport);
  const pts = useViewStore((s) => s.pencil);
  const stroke = useViewStore((s) => s.drawStroke);
  if (!pts || pts.length === 0) return null;
  const points = pts.map((p) => `${worldToScreenX(viewport, p.x)},${worldToScreenY(viewport, p.y)}`).join(" ");
  return (
    <svg data-testid="pencil-overlay" className="pointer-events-none absolute inset-0 h-full w-full">
      <polyline
        points={points}
        fill="none"
        stroke={stroke.color}
        strokeWidth={stroke.width * viewport.zoom}
        strokeLinecap="round"
        strokeLinejoin="round"
      />
    </svg>
  );
}
