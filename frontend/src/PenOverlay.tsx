import type { PathSegment } from "./bindings";
import { worldToScreenX, worldToScreenY } from "./geometry";
import { addPoint, isNearFirst, toSegments } from "./pen";
import { useViewStore } from "./viewStore";

const BLUE = "#0d99ff";
const SQ = 6;

/** Screen-space preview of the path being drawn with the Pen tool. */
export function PenOverlay() {
  const viewport = useViewStore((s) => s.viewport);
  const pen = useViewStore((s) => s.pen);
  const hover = useViewStore((s) => s.penHover);
  if (!pen || pen.points.length === 0) return null;

  const sx = (x: number) => worldToScreenX(viewport, x);
  const sy = (y: number) => worldToScreenY(viewport, y);
  const d = (segs: PathSegment[]) =>
    segs
      .map((s) => {
        if (s.type === "MoveTo") return `M${sx(s.x)} ${sy(s.y)}`;
        if (s.type === "LineTo") return `L${sx(s.x)} ${sy(s.y)}`;
        if (s.type === "CubicTo") return `C${sx(s.x1)} ${sy(s.y1)} ${sx(s.x2)} ${sy(s.y2)} ${sx(s.x)} ${sy(s.y)}`;
        return "Z";
      })
      .join(" ");

  const pts = pen.points;
  const last = pts[pts.length - 1];
  const closing = hover !== null && isNearFirst(pen, hover.x, hover.y, viewport.zoom);
  // The rubber band is the segment from the last point to the pointer, honouring the last point's handle.
  const rubber = hover && !closing ? toSegments(addPoint({ points: [last] }, hover.x, hover.y), false) : null;

  return (
    <svg data-testid="pen-overlay" className="pointer-events-none absolute inset-0 h-full w-full">
      <path d={d(toSegments(pen, false))} fill="none" stroke={BLUE} strokeWidth={1.5} />
      {rubber && <path d={d(rubber)} fill="none" stroke={BLUE} strokeWidth={1.5} strokeDasharray="4 3" />}
      {closing && (
        <path d={d(toSegments({ points: [last, pts[0]] }, false))} fill="none" stroke={BLUE} strokeWidth={1.5} strokeDasharray="4 3" />
      )}
      {pts.map((p, i) =>
        p.handle ? (
          <g key={`h${i}`} data-testid="pen-handle">
            {[1, -1].map((k) => (
              <g key={k}>
                <line x1={sx(p.x)} y1={sy(p.y)} x2={sx(p.x + k * p.handle!.dx)} y2={sy(p.y + k * p.handle!.dy)} stroke={BLUE} strokeWidth={1} />
                <circle cx={sx(p.x + k * p.handle!.dx)} cy={sy(p.y + k * p.handle!.dy)} r={3} fill="white" stroke={BLUE} />
              </g>
            ))}
          </g>
        ) : null,
      )}
      {pts.map((p, i) => (
        <rect
          key={i}
          data-testid={i === 0 && closing ? "pen-anchor-close" : "pen-anchor"}
          x={sx(p.x) - SQ / 2}
          y={sy(p.y) - SQ / 2}
          width={SQ}
          height={SQ}
          fill={i === 0 && closing ? BLUE : "white"}
          stroke={BLUE}
        />
      ))}
    </svg>
  );
}
