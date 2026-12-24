import { CanvasHost } from "./CanvasHost";
import { GpuBanner } from "./GpuBanner";
import { DesignPanel } from "./DesignPanel";
import { AssetsPanel } from "./AssetsPanel";
import { LayersPanel } from "./LayersPanel";
import { LeftRail } from "./LeftRail";
import { ToolsPanel } from "./ToolsPanel";
import { VariablesPanel } from "./VariablesPanel";
import { useViewStore } from "./viewStore";
import { PrototypePlayer } from "./PrototypePlayer";

export default function App() {
  const leftTab = useViewStore((s) => s.leftTab);
  return (
    <div className="flex h-screen flex-col bg-neutral-900 text-neutral-100">
      <GpuBanner />
      <div className="flex min-h-0 flex-1">
        <LeftRail />
        <aside className={`flex ${leftTab === "variables" ? "w-[480px] min-w-[480px]" : "w-60"} min-h-0 flex-col border-r border-neutral-700 text-sm`}>
          {leftTab === "layers" && (
            <>
              <div className="p-3 pb-1">Layers</div>
              <div className="min-h-0 flex-1">
                <LayersPanel />
              </div>
            </>
          )}
          {leftTab === "assets" && <AssetsPanel />}
          {leftTab === "tools" && <ToolsPanel />}
          {leftTab === "variables" && <VariablesPanel />}
        </aside>
        <main className="flex-1">
          <CanvasHost />
        </main>
        <aside className="w-72 border-l border-neutral-700 text-sm">
          <DesignPanel />
        </aside>
      </div>
      <PrototypePlayer />
    </div>
  );
}
