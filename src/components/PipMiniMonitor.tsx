import { memo, useEffect, useRef, useState } from "react";
import { TablerIcon } from "@/components/TablerIcon";
import { Spinner } from "@/components/ui/spinner";
import { isTauriRuntime, openscreenBridge } from "@/lib/openscreen-bridge";
import { cn } from "@/lib/utils";

interface PipMiniMonitorProps {
  live: boolean;
  panicBlackout: boolean;
  screenFrozen?: boolean;
  audienceView: boolean;
  isMaximized?: boolean;
}

/**
 * Isolated zero-leak studio monitor rendered directly onto an HTML5 `<canvas>` from raw binary
 * JPEG IPC bytes via `createImageBitmap(blob)` + immediate `bitmap.close()`.
 * - Never triggers root `App` re-renders.
 * - Zero Chromium `data:image/jpeg;base64` MemoryCache bloat (keeps WebView2 RAM flat).
 * - Focus-aware pacing: 15 FPS when focused, 3 FPS when unfocused, 0 FPS when minimized/hidden.
 */
export const PipMiniMonitor = memo(function PipMiniMonitor({
  live,
  panicBlackout,
  screenFrozen = false,
  audienceView,
  isMaximized = false,
}: PipMiniMonitorProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [hasFrame, setHasFrame] = useState(false);
  const [maskedRegions, setMaskedRegions] = useState(0);
  const isFrozenView = Boolean(screenFrozen && audienceView && !panicBlackout);

  useEffect(() => {
    if (!isTauriRuntime()) return;

    let cancelled = false;
    let timerId: number | undefined;
    let windowFocused = document.hasFocus();

    const scheduleNext = (delayMs: number) => {
      if (cancelled) return;
      timerId = window.setTimeout(() => void tick(), delayMs);
    };

    const tick = async () => {
      if (cancelled) return;
      if (document.visibilityState !== "visible") {
        scheduleNext(400);
        return;
      }

      const started = performance.now();
      try {
        const previewWidth = isMaximized ? 840 : 520;
        const packet = await openscreenBridge.captureSafeFrameBinary(
          audienceView,
          previewWidth
        );
        if (!cancelled && packet && packet.jpeg.byteLength > 0) {
          const blob = new Blob([packet.jpeg], { type: "image/jpeg" });
          const bitmap = await createImageBitmap(blob);
          const canvas = canvasRef.current;
          if (!cancelled && canvas) {
            if (canvas.width !== bitmap.width || canvas.height !== bitmap.height) {
              canvas.width = bitmap.width;
              canvas.height = bitmap.height;
            }
            const ctx = canvas.getContext("2d", { alpha: false });
            if (ctx) {
              ctx.drawImage(bitmap, 0, 0);
            }
            setHasFrame((prev) => (prev ? prev : true));
            setMaskedRegions((prev) =>
              prev === packet.maskedRegions ? prev : packet.maskedRegions
            );
          }
          // Release decoded image memory immediately so WebView2 never bloats!
          bitmap.close();
        }
      } catch {
        // Ignore transient decode/IPC errors
      }

      // Focus-aware cadence: 15 FPS while focused, 3 FPS while unfocused (stops DWM double-comp!)
      const targetMs =
        screenFrozen && audienceView
          ? 950
          : windowFocused
            ? 66
            : 330;
      const elapsed = performance.now() - started;
      scheduleNext(Math.max(16, targetMs - elapsed));
    };

    const wakeNow = () => {
      if (document.visibilityState === "visible") {
        if (timerId !== undefined) window.clearTimeout(timerId);
        void tick();
      }
    };

    const onFocus = () => {
      windowFocused = true;
      wakeNow();
    };
    const onBlur = () => {
      windowFocused = false;
    };

    void tick();
    document.addEventListener("visibilitychange", wakeNow);
    window.addEventListener("focus", onFocus);
    window.addEventListener("blur", onBlur);

    return () => {
      cancelled = true;
      if (timerId !== undefined) window.clearTimeout(timerId);
      document.removeEventListener("visibilitychange", wakeNow);
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("blur", onBlur);
    };
  }, [audienceView, screenFrozen, isMaximized]);

  return (
    <div className="relative flex min-h-0 w-full flex-1 flex-col items-center justify-center overflow-hidden rounded-[10px] border border-foreground/10 bg-background select-none">
      <canvas
        ref={canvasRef}
        aria-label={audienceView ? "Audience Safe Screen output" : "Local display"}
        className={cn(
          "h-full w-full bg-background object-contain",
          !hasFrame && "hidden"
        )}
      />

      {hasFrame ? (
        <div className="pointer-events-none absolute top-2 left-2 flex items-center gap-1.5 rounded-[6px] border border-foreground/10 bg-background/85 px-2 py-0.5 text-[11px] text-foreground backdrop-blur-xs">
          <span
            className={cn(
              "size-1.5 rounded-full",
              panicBlackout && audienceView
                ? "bg-destructive"
                : isFrozenView
                  ? "bg-warning"
                  : live
                    ? "bg-success-soft-foreground"
                    : "bg-muted-foreground"
            )}
          />
          <span className="tabular-nums">
            {panicBlackout && audienceView
              ? "Blackout"
              : isFrozenView
                ? "Frozen · clock live"
                : `${audienceView ? "Audience" : "My screen"} · ${maskedRegions} protected`}
          </span>
        </div>
      ) : (
        <div className="flex flex-col items-center justify-center gap-2 px-4 text-center">
          {panicBlackout && audienceView ? (
            <>
              <TablerIcon name="eyeOff" size={18} className="text-muted-foreground" />
              <p className="text-xs font-medium text-foreground">
                Audience output blacked out
              </p>
            </>
          ) : (
            <>
              <Spinner size="sm" />
              <p className="text-xs text-muted-foreground">
                Capturing {audienceView ? "audience" : "local"} preview
              </p>
            </>
          )}
        </div>
      )}
    </div>
  );
});
