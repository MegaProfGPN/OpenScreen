import { TablerIcon } from "@/components/TablerIcon";
import { Switch } from "@/components/ui/switch";
import { cn } from "@/lib/utils";

interface StudioHeaderProps {
  statusDotClass: string;
  headerMeta: string;
  live: boolean;
  alwaysOnTop: boolean;
  isMaximized: boolean;
  onToggleLive: (next: boolean) => void;
  onToggleAlwaysOnTop: () => void;
  onMinimize: () => void;
  onToggleMaximize: () => void;
  onClose: () => void;
}

export function StudioHeader({
  statusDotClass,
  headerMeta,
  live,
  alwaysOnTop,
  isMaximized,
  onToggleLive,
  onToggleAlwaysOnTop,
  onMinimize,
  onToggleMaximize,
  onClose,
}: StudioHeaderProps) {
  return (
    <header
      data-tauri-drag-region
      onDoubleClick={(e) => {
        if ((e.target as HTMLElement).closest("button")) return;
        onToggleMaximize();
      }}
      className="flex h-[52px] shrink-0 items-center justify-between gap-3 border-b border-border px-5"
    >
      <div
        data-tauri-drag-region
        className="flex min-w-0 items-center gap-2.5"
      >
        <span
          className={cn("size-2 shrink-0 rounded-full", statusDotClass)}
          aria-hidden="true"
        />
        <span
          data-tauri-drag-region
          className="text-sm font-medium text-foreground"
        >
          OpenScreen
        </span>
        <span className="font-mono text-xs text-muted-foreground tabular-nums">
          {headerMeta}
        </span>
      </div>

      <div className="flex items-center gap-3">
        <div className="flex items-center gap-2 text-xs text-secondary-foreground">
          <span>Protection</span>
          <Switch
            size="sm"
            checked={live}
            onCheckedChange={onToggleLive}
            aria-label="Toggle live protection"
          />
        </div>

        <div className="flex items-center gap-0.5">
          <button
            type="button"
            onClick={onToggleAlwaysOnTop}
            aria-label={alwaysOnTop ? "Unpin window" : "Pin window"}
            title={alwaysOnTop ? "Pinned on top" : "Pin on top"}
            className={cn(
              "flex size-7 items-center justify-center rounded-[7px] transition-colors duration-fast",
              alwaysOnTop
                ? "bg-foreground/[0.08] text-foreground"
                : "text-muted-foreground hover:bg-foreground/[0.06] hover:text-foreground"
            )}
          >
            <TablerIcon name={alwaysOnTop ? "pin" : "pinOff"} size={15} />
          </button>

          <button
            type="button"
            onClick={onMinimize}
            aria-label="Minimize window"
            title="Minimize window"
            className="flex size-7 items-center justify-center rounded-[7px] text-secondary-foreground transition-colors duration-fast hover:bg-foreground/[0.06] hover:text-foreground"
          >
            <TablerIcon name="minus" size={14} stroke={2} />
          </button>

          <button
            type="button"
            onClick={onToggleMaximize}
            aria-label={isMaximized ? "Restore window" : "Expand window"}
            title={isMaximized ? "Restore window" : "Expand window"}
            className="flex size-7 items-center justify-center rounded-[7px] text-secondary-foreground transition-colors duration-fast hover:bg-foreground/[0.06] hover:text-foreground"
          >
            <TablerIcon
              name={isMaximized ? "windowRestore" : "windowMaximize"}
              size={14}
              stroke={2}
            />
          </button>

          <button
            type="button"
            onClick={onClose}
            aria-label="Hide OpenScreen to tray"
            title="Hide to System Tray (Pass-Through Screen 1 — keeps Discord stream live)"
            className="flex size-7 items-center justify-center rounded-[7px] text-secondary-foreground transition-colors duration-fast hover:bg-destructive-soft hover:text-destructive-soft-foreground"
          >
            <TablerIcon name="close" size={14} stroke={2} />
          </button>
        </div>
      </div>
    </header>
  );
}
