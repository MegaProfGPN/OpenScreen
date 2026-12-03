import { TablerIcon } from "@/components/TablerIcon";
import { cn } from "@/lib/utils";
import type { PreviewFrame, ProtectionRule } from "@/types/openscreen";

interface PipMiniMonitorProps {
  rules: ProtectionRule[];
  live: boolean;
  panicBlackout: boolean;
  screenFrozen?: boolean;
  audienceView: boolean;
  liveFrame: PreviewFrame | null;
  fullBleed?: boolean;
}

export function PipMiniMonitor({
  rules,
  live,
  panicBlackout,
  screenFrozen = false,
  audienceView,
  liveFrame,
  fullBleed = false,
}: PipMiniMonitorProps) {
  const showMask = live && audienceView;
  const isFrozenView = Boolean(screenFrozen && audienceView && !panicBlackout);

  // When running natively in Tauri v2 and a real captured desktop frame is available, render it directly.
  if (liveFrame?.dataUrl) {
    return (
      <div
        className={cn(
          "relative overflow-hidden border border-foreground/10 bg-background select-none",
          fullBleed ? "h-full w-full rounded-none border-0" : "aspect-[16/9] w-full rounded-[12px]"
        )}
      >
        <img
          src={liveFrame.dataUrl}
          alt={audienceView ? "Audience Safe Screen output" : "Local display preview"}
          className="h-full w-full object-contain bg-background"
          draggable={false}
        />
        {!fullBleed && (
          <div className="pointer-events-none absolute top-2 left-2 flex items-center gap-1.5 rounded-[6px] bg-background/80 px-2 py-0.5 text-[11px] text-foreground backdrop-blur-xs border border-foreground/10">
            <span
              className={cn(
                "size-1.5 rounded-full",
                isFrozenView
                  ? "bg-brand"
                  : live
                    ? "bg-success-soft-foreground"
                    : "bg-muted-foreground"
              )}
            />
            <span className="tabular-nums">
              {isFrozenView
                ? "Frozen · cursor locked"
                : `${audienceView ? "Audience" : "My screen"} · ${liveFrame.maskedRegions} masked`}
            </span>
          </div>
        )}
      </div>
    );
  }

  // Interactive simulated Safe Screen desktop monitor (used in Web preview or before first native frame)
  const getRule = (id: string) => rules.find((r) => r.id === id);
  const wa = getRule("whatsapp");
  const yt = getRule("youtube");
  const dc = getRule("discord");
  const toast = getRule("toasts");
  const keys = getRule("apikeys");
  const bal = getRule("balances");

  const extraProtected = rules.filter(
    (r) =>
      r.enabled &&
      r.category !== "ocr" &&
      !["whatsapp", "youtube", "discord", "toasts"].includes(r.id)
  );

  function maskState(rule?: ProtectionRule) {
    if (!showMask || !rule?.enabled) return "clear" as const;
    return rule.mode;
  }

  const waMode = maskState(wa);
  const ytMode = maskState(yt);
  const dcMode = maskState(dc);
  const toastMode = maskState(toast);

  return (
    <div
      className={cn(
        "relative overflow-hidden border border-foreground/10 bg-background preview-grid-bg select-none",
        fullBleed ? "h-full w-full p-6" : "w-full rounded-[12px] p-2.5"
      )}
    >
      {/* Full Panic Blackout Layer */}
      {showMask && panicBlackout && (
        <div className="absolute inset-0 z-20 flex flex-col items-center justify-center bg-canvas px-4 text-center">
          <div className="mb-2 flex size-9 items-center justify-center rounded-[10px] bg-foreground/5 border border-foreground/10 text-foreground">
            <TablerIcon name="eyeOff" size={16} />
          </div>
          <p className="text-[13px] font-medium text-foreground">Safe Screen blacked out</p>
          <p className="mt-0.5 text-xs text-muted-foreground">
            Press Ctrl + Shift + P to resume audience feed
          </p>
        </div>
      )}

      <div
        className={cn(
          "grid grid-cols-12 gap-2",
          fullBleed ? "h-full min-h-[420px]" : "min-h-[138px]"
        )}
      >
        {/* Left: VS Code (.env.local) + Discord overlay */}
        <div className="col-span-7 flex flex-col justify-between rounded-[8px] border border-foreground/10 bg-card p-2">
          <div>
            <div className="mb-1.5 flex items-center justify-between border-b border-foreground/10 pb-1 text-[11px] text-muted-foreground">
              <span className="flex items-center gap-1.5 text-foreground/90 truncate">
                <TablerIcon name="code" size={14} className="shrink-0 text-muted-foreground" />
                <span className="truncate">.env.local — VS Code</span>
              </span>
              {fullBleed && <span className="font-mono text-[10px]">UTF-8</span>}
            </div>
            <div className="space-y-1 font-mono text-[11px] leading-snug">
              <div className="flex flex-wrap items-center gap-1 text-muted-foreground">
                <span>API_KEY=</span>
                <span
                  className={cn(
                    "rounded-[4px] px-1 transition-[filter] duration-fast",
                    showMask && keys?.enabled
                      ? "bg-foreground/10 text-foreground blur-[4.5px]"
                      : "text-success-soft-foreground"
                  )}
                >
                  sk-live-9f8a4c21
                </span>
              </div>
              <div className="flex flex-wrap items-center gap-1 text-muted-foreground">
                <span>BAL=</span>
                <span
                  className={cn(
                    "rounded-[4px] px-1 transition-[filter] duration-fast",
                    showMask && bal?.enabled
                      ? "bg-foreground/10 text-foreground blur-[4.5px]"
                      : "text-warning-soft-foreground"
                  )}
                >
                  Rp 42.850.000
                </span>
              </div>
            </div>
          </div>

          {dcMode === "hide" ? (
            <div className="mt-2 flex items-center justify-between border-t border-foreground/8 pt-1.5 text-[10px] text-muted-foreground">
              <span>Discord hidden</span>
              <span className="text-success-soft-foreground">Code clear</span>
            </div>
          ) : (
            <div className="relative mt-2 overflow-hidden rounded-[7px] border border-foreground/10 bg-surface p-1.5">
              <div className={cn(dcMode === "blur" && "blur-[6px]", dcMode === "cover" && "opacity-0")}>
                <div className="flex items-center gap-1.5 text-[11px] text-foreground">
                  <TablerIcon name="discord" size={13} className="text-muted-foreground" />
                  <span>Discord · #team-dev</span>
                </div>
                {fullBleed && (
                  <p className="mt-0.5 truncate text-[10px] text-muted-foreground">
                    Raka: Keep the prod key hidden on stream
                  </p>
                )}
              </div>
              {dcMode === "blur" && (
                <div className="absolute inset-0 flex items-center justify-center bg-background/25">
                  <span className="flex items-center gap-1 rounded-[5px] border border-foreground/10 bg-background/85 px-1.5 py-0.5 text-[10px] text-foreground">
                    <TablerIcon name="blur" size={12} />
                    Blurred
                  </span>
                </div>
              )}
              {dcMode === "cover" && (
                <div className="absolute inset-0 flex items-center justify-center gap-1 bg-canvas text-[10px] text-muted-foreground">
                  <TablerIcon name="eyeOff" size={12} />
                  <span>Hidden</span>
                </div>
              )}
            </div>
          )}
        </div>

        {/* Right: WhatsApp + YouTube */}
        <div className="col-span-5 flex flex-col gap-2">
          {/* WhatsApp */}
          {waMode === "hide" ? (
            <div className="flex flex-1 items-center justify-center rounded-[8px] border border-dashed border-foreground/10 p-1.5 text-center text-[10px] text-muted-foreground">
              WhatsApp hidden
            </div>
          ) : (
            <div className="relative flex-1 overflow-hidden rounded-[8px] border border-foreground/10 bg-card p-2">
              <div className={cn(waMode === "blur" && "blur-[7px]", waMode === "cover" && "opacity-0")}>
                <div className="mb-0.5 flex items-center justify-between text-[11px] text-foreground">
                  <span className="flex items-center gap-1">
                    <TablerIcon name="whatsapp" size={13} className="text-muted-foreground" />
                    <span>WhatsApp</span>
                  </span>
                  <span className="text-[10px] text-muted-foreground tabular-nums">22:05</span>
                </div>
                <p className="truncate text-[10px] text-muted-foreground">
                  Mom: Transfer sent to BCA
                </p>
              </div>
              {waMode === "blur" && (
                <div className="absolute inset-0 flex items-center justify-center bg-background/20">
                  <span className="flex items-center gap-1 rounded-[5px] border border-foreground/10 bg-background/85 px-1.5 py-0.5 text-[10px] text-foreground">
                    <TablerIcon name="blur" size={12} />
                    Blurred
                  </span>
                </div>
              )}
              {waMode === "cover" && (
                <div className="absolute inset-0 flex flex-col items-center justify-center bg-canvas px-2 text-center">
                  <TablerIcon name="eyeOff" size={13} className="text-muted-foreground" />
                  <span className="mt-0.5 text-[10px] font-medium text-foreground">Hidden</span>
                </div>
              )}
            </div>
          )}

          {/* YouTube */}
          {ytMode === "hide" ? (
            <div className="flex flex-1 items-center justify-center rounded-[8px] border border-dashed border-foreground/10 p-1.5 text-center text-[10px] text-muted-foreground">
              YouTube hidden
            </div>
          ) : (
            <div className="relative flex-1 overflow-hidden rounded-[8px] border border-foreground/10 bg-card p-2">
              <div className={cn(ytMode === "blur" && "blur-[7px]", ytMode === "cover" && "opacity-0")}>
                <div className="mb-0.5 flex items-center gap-1 text-[11px] text-foreground">
                  <TablerIcon name="youtube" size={13} className="text-muted-foreground" />
                  <span className="truncate">YouTube</span>
                </div>
                <p className="truncate text-[10px] text-muted-foreground tabular-nums">
                  Lofi Beats · 14:22
                </p>
              </div>
              {ytMode === "blur" && (
                <div className="absolute inset-0 flex items-center justify-center bg-background/20">
                  <span className="flex items-center gap-1 rounded-[5px] border border-foreground/10 bg-background/85 px-1.5 py-0.5 text-[10px] text-foreground">
                    <TablerIcon name="blur" size={12} />
                    Blurred
                  </span>
                </div>
              )}
              {ytMode === "cover" && (
                <div className="absolute inset-0 flex flex-col items-center justify-center bg-canvas px-2 text-center">
                  <TablerIcon name="eyeOff" size={13} className="text-muted-foreground" />
                  <span className="mt-0.5 text-[10px] font-medium text-foreground">Hidden</span>
                </div>
              )}
            </div>
          )}
        </div>
      </div>

      {/* Extra Detected Apps Protected Pill */}
      {showMask && extraProtected.length > 0 && (
        <div className="mt-2 flex flex-wrap items-center gap-1.5">
          {extraProtected.map((r) => (
            <span
              key={r.id}
              className="inline-flex items-center gap-1 rounded-[5px] border border-foreground/10 bg-surface px-1.5 py-0.5 text-[10px] text-muted-foreground"
            >
              <TablerIcon name={r.iconKey} size={11} />
              <span>
                {r.shortName}: {r.mode}
              </span>
            </span>
          ))}
        </div>
      )}

      {/* Windows Toast Mock */}
      {toastMode === "clear" ? (
        <div className="absolute right-2 bottom-2 rounded-[7px] border border-foreground/15 bg-popover px-2 py-1 text-[10px] text-popover-foreground shadow-raised">
          <div className="font-medium">Bank OTP · 884210</div>
        </div>
      ) : (
        <div className="absolute right-2 bottom-2 flex items-center gap-1 rounded-[7px] border border-foreground/10 bg-canvas/95 px-2 py-0.5 text-[10px] text-muted-foreground">
          <TablerIcon name="bellOff" size={11} />
          <span>Toast muted</span>
        </div>
      )}
    </div>
  );
}
