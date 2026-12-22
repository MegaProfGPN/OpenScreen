import { memo, useEffect, useRef, useState } from "react";
import { TablerIcon } from "@/components/TablerIcon";
import { Spinner } from "@/components/ui/spinner";
import { computePreviewWidth, isTauriRuntime, openscreenBridge } from "@/lib/openscreen-bridge";
import { cn } from "@/lib/utils";

interface PipMiniMonitorProps {
  live: boolean;
  panicBlackout: boolean;
  screenFrozen?: boolean;
  audienceView: boolean;
  isMaximized?: boolean;
  isExpanded?: boolean;
  onToggleExpand?: () => void;
}

/**
 * Isolated zero-leak studio monitor rendered directly onto an HTML5 `<canvas>` from raw binary
 * JPEG IPC bytes via `createImageBitmap(blob)` + immediate `bitmap.close()`.
 * - Never triggers root `App` re-renders.
 * - Zero Chromium `data:image/jpeg;base64` MemoryCache bloat (keeps WebView2 RAM flat).
 * - Smooth 60 FPS when focused (10 FPS unfocused, 0 FPS minimized/hidden) with `lastSeq`
 *   zero-byte short-circuiting so static desktops use ~0% CPU.
 */
export const PipMiniMonitor = memo(function PipMiniMonitor({
  live,
  panicBlackout,
  screenFrozen = false,
  audienceView,
  isMaximized = false,
  isExpanded = false,
  onToggleExpand,
}: PipMiniMonitorProps) {
  const canvasRef = useRef<HTMLCanvasElement | null>(null);
  const [paintedFrame, setPaintedFrame] = useState<{
    audienceView: boolean;
    panicBlackout: boolean;
  } | null>(null);
  const [maskedRegions, setMaskedRegions] = useState(0);
  const isFrozenView = Boolean(
    live && screenFrozen && audienceView && !panicBlackout
  );
  const effectiveBlackout = audienceView && panicBlackout;
  const showFrame = Boolean(
    paintedFrame &&
      paintedFrame.audienceView === audienceView &&
      paintedFrame.panicBlackout === effectiveBlackout
  );

  // Immediately clear the canvas and hide stale frames when switching between Audience and
  // My screen so old frames never flash beneath the new label.
  useEffect(() => {
    setPaintedFrame(null);
    setMaskedRegions(0);
    const canvas = canvasRef.current;
    if (canvas) {
      const ctx = canvas.getContext("2d", { alpha: false });
      if (ctx) {
        ctx.fillStyle = "#000000";
        ctx.fillRect(0, 0, canvas.width, canvas.height);
      }
    }
  }, [audienceView]);

  // Clear the Audience canvas immediately when Panic Blackout flips, without disturbing
  // the local `My screen` preview (which is never blacked out).
  useEffect(() => {
    if (!audienceView) return;
    setPaintedFrame(null);
    setMaskedRegions(0);
    const canvas = canvasRef.current;
    if (canvas) {
      const ctx = canvas.getContext("2d", { alpha: false });
      if (ctx) {
        ctx.fillStyle = "#000000";
        ctx.fillRect(0, 0, canvas.width, canvas.height);
      }
    }
  }, [panicBlackout, audienceView]);

  useEffect(() => {
    if (!isTauriRuntime()) return;

    let cancelled = false;
    let timerId: number | undefined;
    let rafId: number | undefined;
    let inFlight = false;
    let pendingWake = false;
    let windowFocused = document.hasFocus();
    let gotFirstFrame = false;
    let lastSeq = 0;

    const previewWidth = computePreviewWidth(
      isExpanded,
      isMaximized,
      window.devicePixelRatio || 1
    );

    const clearScheduled = () => {
      if (timerId !== undefined) {
        window.clearTimeout(timerId);
        timerId = undefined;
      }
      if (rafId !== undefined) {
        window.cancelAnimationFrame(rafId);
        rafId = undefined;
      }
    };

    const scheduleNext = (delayMs: number) => {
      if (cancelled) return;
      clearScheduled();
      if (delayMs <= 0 && windowFocused && !(screenFrozen && audienceView)) {
        rafId = window.requestAnimationFrame(() => {
          rafId = undefined;
          void tick();
        });
      } else {
        timerId = window.setTimeout(() => {
          timerId = undefined;
          void tick();
        }, Math.max(1, delayMs));
      }
    };

    const tick = async () => {
      if (cancelled || inFlight) return;
      if (document.visibilityState !== "visible") {
        scheduleNext(400);
        return;
      }

      inFlight = true;
      let nullCtxBackoff = false;
      const started = performance.now();
      try {
        const packet = await openscreenBridge.captureSafeFrameBinary(
          audienceView,
          previewWidth,
          lastSeq
        );
        if (!cancelled && packet && !packet.unchanged && packet.jpeg.byteLength > 0) {
          const blob = new Blob([packet.jpeg], { type: "image/jpeg" });
          const bitmap = await createImageBitmap(blob);
          try {
            const canvas = canvasRef.current;
            if (!cancelled && canvas) {
              const ctx = canvas.getContext("2d", { alpha: false });
              if (ctx) {
                if (canvas.width !== bitmap.width || canvas.height !== bitmap.height) {
                  canvas.width = bitmap.width;
                  canvas.height = bitmap.height;
                }
                ctx.imageSmoothingEnabled = true;
                ctx.imageSmoothingQuality = "high";
                ctx.drawImage(bitmap, 0, 0);
                lastSeq = packet.seq;
                gotFirstFrame = true;
                setPaintedFrame((prev) =>
                  prev &&
                  prev.audienceView === audienceView &&
                  prev.panicBlackout === effectiveBlackout
                    ? prev
                    : { audienceView, panicBlackout: effectiveBlackout }
                );
                setMaskedRegions((prev) =>
                  prev === packet.maskedRegions ? prev : packet.maskedRegions
                );
              } else {
                nullCtxBackoff = true;
              }
            }
          } finally {
            // Always release decoded image memory immediately so WebView2 never bloats!
            bitmap.close();
          }
        }
      } catch {
        // Ignore transient decode/IPC errors
      } finally {
        inFlight = false;
      }

      if (cancelled) return;
      if (pendingWake) {
        pendingWake = false;
        scheduleNext(0);
        return;
      }

      // Native vblank-locked rAF (60-120 FPS) when focused, smooth 30 FPS when unfocused,
      // and 1 FPS when frozen so both compact and expanded views stay fluid and crisp.
      if (nullCtxBackoff) {
        scheduleNext(1000);
        return;
      }
      if (screenFrozen && audienceView) {
        scheduleNext(950);
        return;
      }
      if (windowFocused) {
        scheduleNext(0);
        return;
      }
      const targetMs = !gotFirstFrame ? 16 : 33;
      const elapsed = performance.now() - started;
      scheduleNext(Math.max(1, targetMs - elapsed));
    };

    const wakeNow = () => {
      if (document.visibilityState === "visible") {
        if (inFlight) {
          pendingWake = true;
          return;
        }
        clearScheduled();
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
      clearScheduled();
      document.removeEventListener("visibilitychange", wakeNow);
      window.removeEventListener("focus", onFocus);
      window.removeEventListener("blur", onBlur);
    };
  }, [audienceView, screenFrozen, effectiveBlackout, live, isMaximized, isExpanded]);

  return (
    <div
      onDoubleClick={onToggleExpand}
      className="group relative flex min-h-0 w-full flex-1 flex-col items-center justify-center overflow-hidden rounded-[10px] border border-foreground/10 bg-background select-none"
    >
      <canvas
        ref={canvasRef}
        aria-label={audienceView ? "Audience Safe Screen output" : "Local display"}
        className={cn(
          "h-full w-full bg-background object-contain",
          !showFrame && "hidden"
        )}
      />

      {showFrame ? (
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
                : !audienceView
                  ? "My screen"
                  : !live
                    ? "Pass-through"
                    : `Audience · ${maskedRegions} protected`}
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

      {onToggleExpand && (
        <button
          type="button"
          onClick={(e) => {
            e.stopPropagation();
            onToggleExpand();
          }}
          aria-label={isExpanded ? "Shrink preview" : "Expand preview"}
          title={
            isExpanded
              ? "Shrink preview (Esc)"
              : "Expand preview (Double-click)"
          }
          className={cn(
            "absolute right-2.5 bottom-2.5 flex size-8 items-center justify-center rounded-[8px] border border-foreground/15 bg-background/80 text-foreground/90 shadow-sm backdrop-blur-xs transition-all duration-fast hover:scale-105 hover:bg-background hover:text-foreground",
            !isExpanded && "opacity-85 group-hover:opacity-100"
          )}
        >
          <TablerIcon name={isExpanded ? "restore" : "expand"} size={17} stroke={2} />
        </button>
      )}
    </div>
  );
});
