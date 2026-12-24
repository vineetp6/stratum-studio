import type { ReactNode } from "react";
import { useViewStore, type LeftTab } from "./viewStore";

const svg = (children: ReactNode) => (
  <svg width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
    {children}
  </svg>
);

const ICONS: Record<LeftTab, ReactNode> = {
  layers: svg(
    <>
      <path d="M12 3 3 8l9 5 9-5-9-5Z" />
      <path d="m3 12 9 5 9-5" />
      <path d="m3 16 9 5 9-5" />
    </>,
  ),
  assets: svg(
    <>
      <circle cx="12" cy="12" r="9" />
      <path d="M12 8v8M8 12h8" />
    </>,
  ),
  tools: svg(
    <>
      <rect x="3" y="7" width="18" height="13" rx="2" />
      <path d="M9 7V5a1 1 0 0 1 1-1h4a1 1 0 0 1 1 1v2" />
      <path d="M3 13h18" />
    </>,
  ),
  variables: svg(
    <>
      <path d="M12 2.5 20 7v10l-8 4.5L4 17V7l8-4.5Z" />
      <circle cx="12" cy="12" r="1.8" fill="currentColor" />
    </>,
  ),
};

const ITEMS: { id: LeftTab; label: string; key: string; divider?: boolean }[] = [
  { id: "layers", label: "Layers", key: "Alt+1" },
  { id: "assets", label: "Assets", key: "Alt+2" },
  { id: "tools", label: "Tools", key: "Alt+3" },
  { id: "variables", label: "Variables", key: "Alt+4", divider: true },
];

/** Narrow icon rail at the far left; picks which section the left panel shows. */
export function LeftRail() {
  const leftTab = useViewStore((s) => s.leftTab);
  const setLeftTab = useViewStore((s) => s.setLeftTab);
  return (
    <nav aria-label="Left sidebar sections" className="flex w-16 shrink-0 flex-col items-center gap-1 border-r border-neutral-700 py-2 text-[11px]">
      {ITEMS.map((it) => (
        <div key={it.id} className="flex w-full flex-col items-center gap-1">
          {it.divider && <div role="separator" className="my-1 h-px w-8 bg-neutral-700" />}
          <button
            type="button"
            aria-label={it.label}
            aria-pressed={leftTab === it.id}
            title={`${it.label} (${it.key})`}
            onClick={() => setLeftTab(it.id)}
            className={`flex w-12 flex-col items-center gap-0.5 rounded-lg px-1 py-1.5 transition-colors ${
              leftTab === it.id ? "bg-neutral-700 text-neutral-50" : "text-neutral-400 hover:bg-neutral-800 hover:text-neutral-200"
            }`}
          >
            {ICONS[it.id]}
            <span>{it.label}</span>
          </button>
        </div>
      ))}
    </nav>
  );
}
