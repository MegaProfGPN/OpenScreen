import { TablerIcon } from "@/components/TablerIcon";
import { COVER_STYLE_LABEL } from "@/hooks/use-openscreen-state";
import { cn } from "@/lib/utils";
import type { CoverStyle } from "@/types/openscreen";

interface StudioFooterProps {
  footerText: string;
  hideNotifications: boolean;
  coverStyle: CoverStyle;
  safeScreenOpen: boolean;
  onToggleHideNotifications: () => void;
  onCycleCoverStyle: () => void;
  onFocusSafeScreen: () => void;
}

export function StudioFooter({
  footerText,
  hideNotifications,
  coverStyle,
  safeScreenOpen,
  onToggleHideNotifications,
  onCycleCoverStyle,
  onFocusSafeScreen,
}: StudioFooterProps) {
  return (
    <footer className="flex h-[38px] shrink-0 items-center justify-between gap-3 border-t border-border bg-background px-5 text-xs text-muted-foreground">
      <span className="truncate">{footerText}</span>
      <div className="flex shrink-0 items-center gap-1.5">
        <button
          type="button"
          onClick={onToggleHideNotifications}
          title="Auto-hide incoming Windows toast notifications on audience screen"
          className={cn(
            "inline-flex items-center gap-1 rounded-[6px] px-2 py-1 text-[11px] transition-colors duration-fast hover:bg-foreground/[0.06]",
            hideNotifications
              ? "text-success-soft-foreground"
              : "text-muted-foreground hover:text-foreground"
          )}
        >
          <TablerIcon name="bellOff" size={13} />
          <span>Toasts {hideNotifications ? "Shield" : "Off"}</span>
        </button>

        <button
          type="button"
          onClick={onCycleCoverStyle}
          title="Cycle Cover style: Black / Paused / Frosted"
          className="rounded-[6px] px-2 py-1 text-[11px] text-secondary-foreground transition-colors duration-fast hover:bg-foreground/[0.06] hover:text-foreground"
        >
          Cover: {COVER_STYLE_LABEL[coverStyle]}
        </button>

        <button
          type="button"
          onClick={onFocusSafeScreen}
          className="inline-flex shrink-0 items-center gap-1.5 rounded-[6px] px-2 py-1 text-xs text-secondary-foreground transition-colors duration-fast hover:bg-foreground/[0.06] hover:text-foreground"
        >
          <TablerIcon name="externalLink" size={13} />
          <span>{safeScreenOpen ? "Safe Screen" : "Open Safe Screen"}</span>
        </button>
      </div>
    </footer>
  );
}
