import { useState } from "react";
import { TablerIcon } from "@/components/TablerIcon";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { findMatchingRuleForApp } from "@/lib/openscreen-bridge";
import { cn } from "@/lib/utils";
import type { DetectedApp, ProtectionRule, RedactionMode } from "@/types/openscreen";

interface DetectedAppsDrawerProps {
  detectedApps: DetectedApp[];
  rules: ProtectionRule[];
  refreshing: boolean;
  onRefresh: () => void;
  onProtectApp: (app: DetectedApp, mode: RedactionMode) => void;
  onToggleRule: (ruleId: string) => void;
}

const MODES: RedactionMode[] = ["blur", "cover", "hide"];

export function DetectedAppsDrawer({
  detectedApps,
  rules,
  refreshing,
  onRefresh,
  onProtectApp,
  onToggleRule,
}: DetectedAppsDrawerProps) {
  const [open, setOpen] = useState(false);

  const visibleCount = detectedApps.filter((a) => !a.isMinimized).length;

  return (
    <div className="rounded-[12px] bg-surface shadow-raised overflow-hidden">
      {/* Compact Expandable Trigger Header */}
      <div className="flex items-center justify-between px-3 py-2.5">
        <button
          type="button"
          onClick={() => setOpen((prev) => !prev)}
          className="flex flex-1 items-center gap-2 text-left text-xs font-medium text-foreground focus-visible:outline-none"
        >
          <TablerIcon
            name="appWindow"
            size={15}
            className="text-muted-foreground shrink-0"
          />
          <span>Detected apps on device</span>
          <Badge variant="soft" tone="neutral" size="sm" radius="sm">
            {detectedApps.length}
          </Badge>
          <span className="text-[11px] font-normal text-muted-foreground tabular-nums">
            {visibleCount} visible
          </span>
        </button>

        <div className="flex items-center gap-1">
          <Button
            variant="ghost"
            size="icon-sm"
            radius="sm"
            aria-label="Refresh detected apps"
            onClick={onRefresh}
            className={cn(refreshing && "animate-spin")}
          >
            <TablerIcon name="refresh" size={14} />
          </Button>
          <Button
            variant="ghost"
            size="icon-sm"
            radius="sm"
            aria-label={open ? "Collapse detected apps" : "Expand detected apps"}
            onClick={() => setOpen((prev) => !prev)}
          >
            <TablerIcon
              name="chevronDown"
              size={14}
              className={cn(
                "transition-transform duration-fast",
                open && "rotate-180"
              )}
            />
          </Button>
        </div>
      </div>

      {/* Expandable List */}
      {open && (
        <div className="border-t border-foreground/10 bg-foreground/[0.02] divide-y divide-foreground/8 max-h-[212px] overflow-y-auto">
          {detectedApps.length === 0 ? (
            <div className="px-3 py-4 text-center text-xs text-muted-foreground">
              No active desktop windows detected
            </div>
          ) : (
            detectedApps.map((app) => {
              const matchedRule = findMatchingRuleForApp(app, rules);
              const isProtected = Boolean(matchedRule?.enabled);

              return (
                <div
                  key={`${app.hwnd}-${app.pid}`}
                  className="flex items-center justify-between gap-2 px-3 py-2 hover:bg-foreground/[0.04] transition-colors duration-fast"
                >
                  <div className="flex min-w-0 items-center gap-2.5">
                    <span className="flex size-7 shrink-0 items-center justify-center rounded-[7px] bg-foreground/5 text-muted-foreground">
                      <TablerIcon name={app.iconKey} size={15} />
                    </span>
                    <div className="min-w-0">
                      <div className="flex items-center gap-1.5">
                        <span className="truncate text-xs font-medium text-foreground">
                          {app.displayName}
                        </span>
                        {app.isMinimized && (
                          <span className="text-[10px] text-muted-foreground">
                            Minimized
                          </span>
                        )}
                      </div>
                      <p className="truncate text-[11px] text-muted-foreground">
                        {app.windowTitle}
                      </p>
                    </div>
                  </div>

                  {/* Mode / Toggle Controls */}
                  <div className="flex shrink-0 items-center gap-1">
                    {MODES.map((mode) => {
                      const active = isProtected && matchedRule?.mode === mode;
                      return (
                        <button
                          key={mode}
                          type="button"
                          onClick={() => {
                            if (active && matchedRule) {
                              onToggleRule(matchedRule.id);
                            } else {
                              onProtectApp(app, mode);
                            }
                          }}
                          className={cn(
                            "h-6 rounded-[6px] px-1.5 text-[11px] capitalize transition-colors duration-fast active:scale-[0.97]",
                            active
                              ? "bg-primary text-primary-foreground font-medium"
                              : "bg-foreground/5 text-muted-foreground hover:text-foreground hover:bg-foreground/10"
                          )}
                        >
                          {mode}
                        </button>
                      );
                    })}
                  </div>
                </div>
              );
            })
          )}
        </div>
      )}
    </div>
  );
}
