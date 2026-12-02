import { useEffect, useState } from "react";
import { PipMiniMonitor } from "@/components/PipMiniMonitor";
import { TablerIcon } from "@/components/TablerIcon";
import { Badge } from "@/components/ui/badge";
import { isTauriRuntime, openscreenBridge } from "@/lib/openscreen-bridge";
import type { EngineSnapshot, PreviewFrame } from "@/types/openscreen";

export function SafeScreenWindow() {
  const [snapshot, setSnapshot] = useState<EngineSnapshot | null>(null);
  const [frame, setFrame] = useState<PreviewFrame | null>(null);

  useEffect(() => {
    let active = true;

    async function sync() {
      const snap = await openscreenBridge.getSnapshot();
      if (!active) return;
      setSnapshot(snap);

      if (isTauriRuntime()) {
        const nextFrame = await openscreenBridge.captureSafeFrame(true, 1280);
        if (active && nextFrame) {
          setFrame(nextFrame);
        }
      }
    }

    sync();
    const timer = window.setInterval(sync, isTauriRuntime() ? 180 : 800);
    return () => {
      active = false;
      window.clearInterval(timer);
    };
  }, []);

  if (!snapshot) {
    return (
      <div className="flex h-screen w-screen items-center justify-center bg-canvas text-xs text-muted-foreground">
        Initializing Safe Screen output
      </div>
    );
  }

  return (
    <div className="flex h-screen w-screen flex-col bg-canvas text-foreground">
      {/* Slim Shareable Header */}
      <div className="flex h-9 shrink-0 items-center justify-between border-b border-foreground/10 bg-background px-3.5 text-xs">
        <div className="flex items-center gap-2">
          <TablerIcon name="dualScreen" size={15} className="text-muted-foreground" />
          <span className="font-medium text-foreground">OpenScreen Safe Screen</span>
          <span className="text-muted-foreground">
            Share this window in Zoom, Discord, Google Meet, or OBS
          </span>
        </div>
        <Badge tone={snapshot.live ? "success" : "neutral"} size="sm" dot>
          {snapshot.live ? "Protected feed" : "Paused"}
        </Badge>
      </div>

      {/* Full-bleed Audience Feed */}
      <div className="flex-1 overflow-hidden">
        <PipMiniMonitor
          rules={snapshot.rules}
          live={snapshot.live}
          panicBlackout={snapshot.panicBlackout}
          audienceView={true}
          liveFrame={frame}
          fullBleed
        />
      </div>
    </div>
  );
}
