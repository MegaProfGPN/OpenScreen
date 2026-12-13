import { TablerIcon } from "@/components/TablerIcon";
import { Spinner } from "@/components/ui/spinner";
import { cn } from "@/lib/utils";
import type { PreviewFrame } from "@/types/openscreen";

interface PipMiniMonitorProps {
  live: boolean;
  panicBlackout: boolean;
  screenFrozen?: boolean;
  audienceView: boolean;
  liveFrame: PreviewFrame | null;
}

export function PipMiniMonitor({
  live,
  panicBlackout,
  screenFrozen = false,
  audienceView,
  liveFrame,
}: PipMiniMonitorProps) {
  const isFrozenView = Boolean(screenFrozen && audienceView && !panicBlackout);

  if (liveFrame?.dataUrl) {
    return (
      <div className="relative flex min-h-0 w-full flex-1 items-center justify-center overflow-hidden rounded-[10px] border border-foreground/10 bg-background select-none">
        <img
          src={liveFrame.dataUrl}
          alt={audienceView ? "Audience Safe Screen output" : "Local display"}
          className="h-full w-full bg-background object-contain"
          draggable={false}
        />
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
                : `${audienceView ? "Audience" : "My screen"} · ${liveFrame.maskedRegions} protected`}
          </span>
        </div>
      </div>
    );
  }

  return (
    <div className="relative flex min-h-0 w-full flex-1 flex-col items-center justify-center gap-2 overflow-hidden rounded-[10px] border border-foreground/10 bg-background px-4 text-center select-none">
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
  );
}
