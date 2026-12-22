import { CanvasHost } from "./CanvasHost";
import { GpuBanner } from "./GpuBanner";
import { DesignPanel } from "./DesignPanel";
import { LayersPanel } from "./LayersPanel";
import { PrototypePlayer } from "./PrototypePlayer";

export default function App() {
  return (
    <div className="flex h-screen flex-col bg-neutral-900 text-neutral-100">
      <GpuBanner />
      <div className="flex min-h-0 flex-1">
        <aside className="flex w-60 min-h-0 flex-col border-r border-neutral-700 text-sm">
          <div className="p-3 pb-1">Layers</div>
          <div className="min-h-0 flex-1">
            <LayersPanel />
          </div>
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
