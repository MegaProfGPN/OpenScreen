import { PipMiniMonitor } from "@/components/PipMiniMonitor";
import { TablerIcon } from "@/components/TablerIcon";
import { Kbd } from "@/components/ui/kbd";
import {
  SegmentedControl,
  type SegmentedControlOption,
} from "@/components/ui/segmented-control";
import { Switch } from "@/components/ui/switch";
import { shortcutKeysList } from "@/hooks/use-openscreen-state";
import { cn } from "@/lib/utils";
import type { EngineSnapshot } from "@/types/openscreen";

const VIEW_OPTIONS: SegmentedControlOption[] = [
  { value: "audience", label: "Audience" },
  { value: "me", label: "My screen" },
];

interface MonitorPanelProps {
  snapshot: EngineSnapshot;
  audienceView: boolean;
  onAudienceViewChange: (audience: boolean) => void;
  isMaximized: boolean;
  previewExpanded: boolean;
  onTogglePreviewExpand: () => void;
  autoHideEngaged: boolean;
  recordingFreezeKey: boolean;
  freezeError: string | null;
  onToggleFreezeRecording: () => void;
  onToggleFreezeEnabled: (checked: boolean) => void;
  onToggleBypass: (checked: boolean) => void;
  onTogglePanic: (checked: boolean) => void;
}

export function MonitorPanel({
  snapshot,
  audienceView,
  onAudienceViewChange,
  isMaximized,
  previewExpanded,
  onTogglePreviewExpand,
  autoHideEngaged,
  recordingFreezeKey,
  freezeError,
  onToggleFreezeRecording,
  onToggleFreezeEnabled,
  onToggleBypass,
  onTogglePanic,
}: MonitorPanelProps) {
  return (
    <section
      className={cn(
        "flex min-h-0 flex-col justify-between bg-background/55",
        previewExpanded ? "gap-3 p-3.5" : "gap-4 p-5"
      )}
    >
      <div className="flex min-h-0 flex-1 flex-col gap-3">
        <div className="flex items-center justify-between gap-3">
          <SegmentedControl
            size="sm"
            options={VIEW_OPTIONS}
            value={audienceView ? "audience" : "me"}
            onValueChange={(v) => onAudienceViewChange(v === "audience")}
          />
          <span className="truncate text-xs text-muted-foreground">
            Safe Screen · Discord / Zoom / OBS
          </span>
        </div>

        <PipMiniMonitor
          live={snapshot.live}
          panicBlackout={snapshot.panicBlackout}
          screenFrozen={snapshot.screenFrozen}
          audienceView={audienceView}
          isMaximized={isMaximized}
          isExpanded={previewExpanded}
          onToggleExpand={onTogglePreviewExpand}
        />
      </div>

      {!previewExpanded && (
        <div className="grid shrink-0 grid-cols-3 gap-2.5">
          {/* Freeze screen */}
          <div className="flex flex-col justify-between gap-2.5 rounded-[10px] border border-border bg-surface p-3">
            <div className="flex items-center justify-between gap-2">
              <TablerIcon
                name="snowflake"
                size={16}
                className={cn(
                  "shrink-0",
                  snapshot.screenFrozen
                    ? "text-warning-soft-foreground"
                    : "text-muted-foreground"
                )}
              />
              <Switch
                size="sm"
                checked={snapshot.freezeEnabled}
                onCheckedChange={onToggleFreezeEnabled}
                aria-label="Enable Freeze screen shortcut"
              />
            </div>

            <div className="space-y-1.5">
              <div className="flex items-center gap-1.5">
                <span className="truncate text-xs font-medium text-foreground">
                  Freeze screen
                </span>
                {(snapshot.freezeEnabled || snapshot.screenFrozen) && (
                  <span
                    className={cn(
                      "shrink-0 text-[11px]",
                      snapshot.screenFrozen
                        ? "text-warning-soft-foreground"
                        : "text-success-soft-foreground"
                    )}
                  >
                    {snapshot.screenFrozen ? "Frozen" : "Armed"}
                  </span>
                )}
              </div>

              <div className="flex items-center gap-1.5">
                <button
                  type="button"
                  onClick={onToggleFreezeRecording}
                  title="Click to record custom Freeze shortcut"
                  className={cn(
                    "inline-flex items-center rounded-[5px] transition-colors duration-fast",
                    recordingFreezeKey
                      ? "border border-foreground/25 bg-card px-1.5 py-0.5 text-[10px] text-foreground"
                      : "hover:opacity-80"
                  )}
                >
                  {recordingFreezeKey ? (
                    <span>Press keys · Esc</span>
                  ) : (
                    <Kbd
                      keys={shortcutKeysList(snapshot.freezeShortcut)}
                      size="sm"
                    />
                  )}
                </button>
              </div>

              {freezeError && (
                <p className="truncate text-[10px] text-destructive-soft-foreground">
                  {freezeError}
                </p>
              )}
            </div>
          </div>

          {/* Hide OpenScreen */}
          <div className="flex flex-col justify-between gap-2.5 rounded-[10px] border border-border bg-surface p-3">
            <div className="flex items-center justify-between gap-2">
              <TablerIcon
                name="eyeOff"
                size={16}
                className={cn(
                  "shrink-0",
                  snapshot.captureBypassEnabled || autoHideEngaged
                    ? "text-success-soft-foreground"
                    : "text-muted-foreground"
                )}
              />
              <Switch
                size="sm"
                checked={snapshot.captureBypassEnabled}
                onCheckedChange={onToggleBypass}
                aria-label="Hide OpenScreen from capture"
              />
            </div>

            <div className="space-y-1.5">
              <div className="flex items-center gap-1.5">
                <span className="truncate text-xs font-medium text-foreground">
                  Hide OpenScreen
                </span>
                {autoHideEngaged && (
                  <span className="shrink-0 text-[11px] text-success-soft-foreground">
                    Auto
                  </span>
                )}
              </div>
              <div>
                {snapshot.bypassShortcutRegistered ? (
                  <Kbd keys={["Ctrl", "Shift", "B"]} size="sm" />
                ) : (
                  <span role="status" className="text-[11px] text-destructive-soft-foreground"
                    title="Ctrl+Shift+B could not be registered. Use the switch above.">
                    Shortcut unavailable
                  </span>
                )}
              </div>
            </div>
          </div>

          {/* Panic blackout */}
          <div
            className={cn(
              "flex flex-col justify-between gap-2.5 rounded-[10px] border p-3 transition-colors duration-fast",
              snapshot.panicBlackout
                ? "border-destructive-soft-foreground/40 bg-destructive-soft"
                : "border-border bg-surface"
            )}
          >
            <div className="flex items-center justify-between gap-2">
              <TablerIcon
                name="shieldLock"
                size={16}
                className={cn(
                  "shrink-0",
                  snapshot.panicBlackout
                    ? "text-destructive-soft-foreground"
                    : "text-muted-foreground"
                )}
              />
              <Switch
                size="sm"
                checked={snapshot.panicBlackout}
                onCheckedChange={onTogglePanic}
                aria-label="Toggle Panic blackout"
              />
            </div>

            <div className="space-y-1.5">
              <div className="truncate text-xs font-medium text-foreground">
                Panic blackout
              </div>
              <div>
                {snapshot.panicShortcutRegistered ? (
                  <Kbd keys={["Ctrl", "Shift", "P"]} size="sm" />
                ) : (
                  <span role="status" className="text-[11px] text-destructive-soft-foreground"
                    title="Ctrl+Shift+P could not be registered. Use the switch above.">
                    Shortcut unavailable
                  </span>
                )}
              </div>
            </div>
          </div>
        </div>
      )}
    </section>
  );
}
