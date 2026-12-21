import { TablerIcon } from "@/components/TablerIcon";
import { Switch } from "@/components/ui/switch";
import { appIdentityKey } from "@/hooks/use-openscreen-state";
import {
  canonicalBrowserName,
  extractTabKeyword,
  findAllMatchingRulesForApp,
  isBrowserApp,
  isUnresolvedHost,
  normalizeTitle,
  processMatchesKeyword,
  resolveEffectiveAudienceModeForApp,
} from "@/lib/openscreen-bridge";
import { cn } from "@/lib/utils";
import type {
  DetectedApp,
  ProtectionRule,
  ProtectionStrategy,
  RedactionMode,
} from "@/types/openscreen";

const MODES: { value: RedactionMode; label: string }[] = [
  { value: "blur", label: "Blur" },
  { value: "cover", label: "Cover" },
  { value: "hide", label: "Hide" },
];

interface AppRulesListProps {
  runningApps: DetectedApp[];
  activeRunningCount: number;
  rules: ProtectionRule[];
  tabRules: ProtectionRule[];
  lastModeByApp: Record<string, RedactionMode>;
  isAllowlist: boolean;
  rulesLive: boolean;
  refreshingApps: boolean;
  onSetStrategy: (strategy: ProtectionStrategy) => void;
  onRefreshApps: () => void;
  onCycleTabRuleMode: (rule: ProtectionRule) => void;
  onRemoveTabRule: (id: string) => void;
  onProtectBrowserTab: (app: DetectedApp) => void;
  onToggleAppProtection: (app: DetectedApp, checked: boolean) => void;
  onSelectAppMode: (app: DetectedApp, mode: RedactionMode) => void;
}

export function AppRulesList({
  runningApps,
  activeRunningCount,
  rules,
  tabRules,
  lastModeByApp,
  isAllowlist,
  rulesLive,
  refreshingApps,
  onSetStrategy,
  onRefreshApps,
  onCycleTabRuleMode,
  onRemoveTabRule,
  onProtectBrowserTab,
  onToggleAppProtection,
  onSelectAppMode,
}: AppRulesListProps) {
  return (
    <section className="flex min-h-0 flex-col p-5">
      <div className="mb-3 flex shrink-0 items-center justify-between gap-2">
        <div className="flex items-center gap-2">
          <h2 className="text-xs font-medium text-secondary-foreground">
            Open applications
          </h2>
          <span className="font-mono text-xs text-muted-foreground tabular-nums">
            {activeRunningCount}/{runningApps.length}
          </span>
        </div>

        <div className="flex items-center gap-1.5">
          <div
            role="group"
            aria-label="Protection mode"
            className="flex items-center rounded-[7px] border border-border bg-background p-0.5"
          >
            <button
              type="button"
              onClick={() => onSetStrategy("blacklist")}
              className={cn(
                "rounded-[5px] px-2 py-0.5 text-[11px] font-medium transition-colors duration-fast",
                !isAllowlist
                  ? "bg-card text-foreground shadow-[inset_0_1px_0_rgba(255,255,255,0.08)]"
                  : "text-muted-foreground hover:text-foreground"
              )}
              title="Hide, blur, or cover selected applications"
            >
              Hide
            </button>
            <button
              type="button"
              onClick={() => onSetStrategy("allowlist")}
              className={cn(
                "rounded-[5px] px-2 py-0.5 text-[11px] font-medium transition-colors duration-fast",
                isAllowlist
                  ? "bg-card text-foreground shadow-[inset_0_1px_0_rgba(255,255,255,0.08)]"
                  : "text-muted-foreground hover:text-foreground"
              )}
              title="Focus mode: show ONLY selected apps; auto-hide everything else"
            >
              Show only
            </button>
          </div>

          <button
            type="button"
            onClick={onRefreshApps}
            aria-label="Refresh applications"
            title="Refresh applications"
            className="flex size-6 items-center justify-center rounded-[6px] text-muted-foreground transition-colors duration-fast hover:bg-foreground/[0.06] hover:text-foreground"
          >
            <TablerIcon
              name="refresh"
              size={14}
              className={cn(refreshingApps && "animate-spin")}
            />
          </button>
        </div>
      </div>

      {tabRules.length > 0 && (
        <div className="mb-2.5 flex shrink-0 flex-wrap items-center gap-1.5">
          {tabRules.map((tr) => (
            <div
              key={tr.id}
              className="inline-flex items-center gap-1.5 rounded-[7px] border border-border bg-surface px-2 py-1 text-[11px]"
            >
              <span className="max-w-[110px] truncate font-medium text-foreground">
                {tr.name}
              </span>
              <button
                type="button"
                onClick={() => onCycleTabRuleMode(tr)}
                title="Click to cycle tab mode (Blur / Cover / Hide)"
                className="rounded-[4px] bg-card px-1.5 py-0.5 text-[10px] capitalize text-secondary-foreground hover:text-foreground"
              >
                {tr.mode}
              </button>
              <button
                type="button"
                onClick={() => onRemoveTabRule(tr.id)}
                aria-label={`Remove ${tr.name} tab rule`}
                className="text-muted-foreground hover:text-foreground"
              >
                <TablerIcon name="close" size={11} />
              </button>
            </div>
          ))}
        </div>
      )}

      {runningApps.length === 0 ? (
        <div className="flex flex-1 items-center justify-center rounded-[10px] border border-border bg-surface px-4 text-center text-xs text-muted-foreground">
          No open application windows detected
        </div>
      ) : (
        <div className="openscreen-scroll min-h-0 flex-1 space-y-2 overflow-y-auto overflow-x-hidden pr-1">
          {runningApps.map((app) => {
            const matchingRules = findAllMatchingRulesForApp(
              app,
              rules,
              isAllowlist
            );
            const rule = matchingRules[0];
            const isSelected = isAllowlist
              ? matchingRules.some((r) => Boolean(r.allowlisted))
              : matchingRules.some((r) => r.enabled);
            const effectiveAudienceMode = resolveEffectiveAudienceModeForApp(
              app,
              rules,
              isAllowlist ? "allowlist" : "blacklist"
            );
            const activeMode: RedactionMode =
              rule?.mode ?? lastModeByApp[appIdentityKey(app)] ?? "blur";
            const rawTitle = app.windowTitle?.trim() || app.processName;
            const subtitle = app.isMinimized
              ? `Minimized · ${rawTitle}`
              : rawTitle;
            const browser = isBrowserApp(app);
            const unresolved = isUnresolvedHost(app);
            const rowDisplayName = browser
              ? canonicalBrowserName(app.processName.toLowerCase())
              : app.displayName;
            const rowIconKey = browser ? "chrome" : app.iconKey;
            const tabKeyword = browser
              ? extractTabKeyword(app.windowTitle)
              : null;
            const tabAlreadyProtected =
              tabKeyword !== null &&
              tabRules.some((tr) => {
                const kwMatch =
                  normalizeTitle(tr.matchTitleContains ?? "").toLowerCase() ===
                  tabKeyword.trim().toLowerCase();
                if (!kwMatch) return false;
                const procFilter = tr.matchProcess?.trim().toLowerCase();
                return (
                  !procFilter ||
                  processMatchesKeyword(
                    app.processName.trim().toLowerCase(),
                    procFilter
                  )
                );
              });

            return (
              <div
                key={appIdentityKey(app)}
                className={cn(
                  "space-y-2 rounded-[10px] border px-3.5 py-2.5 transition-colors duration-fast",
                  isSelected
                    ? "border-foreground/[0.13] bg-surface"
                    : "border-border bg-surface/65 hover:bg-surface"
                )}
              >
                <div className="flex items-center justify-between gap-2.5">
                  <div className="flex min-w-0 flex-1 items-center gap-2.5">
                    <TablerIcon
                      name={rowIconKey}
                      size={16}
                      className={cn(
                        "shrink-0 transition-colors duration-fast",
                        isSelected
                          ? "text-foreground"
                          : "text-muted-foreground"
                      )}
                    />
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-1.5">
                        <span className="truncate text-[13px] font-medium text-foreground">
                          {rowDisplayName}
                        </span>
                        {!rulesLive ? (
                          <span className="text-[10px] text-muted-foreground">Configured</span>
                        ) : unresolved ? (
                          <span className="text-[10px] text-muted-foreground">Hidden · Unidentified</span>
                        ) : isAllowlist ? (
                          <span
                            className={cn(
                              "shrink-0 text-[10px]",
                              !app.isMinimized &&
                                effectiveAudienceMode === null
                                ? "text-success-soft-foreground"
                                : "text-muted-foreground"
                            )}
                            title={
                              app.isMinimized
                                ? isSelected
                                  ? "Allowed when restored"
                                  : "Hidden when restored"
                                : isSelected && effectiveAudienceMode !== null
                                  ? `Active tab rule overrides visibility (${effectiveAudienceMode})`
                                  : undefined
                            }
                          >
                            {app.isMinimized
                              ? isSelected
                                ? "Allowed"
                                : "Hidden"
                              : effectiveAudienceMode === null
                                ? "Visible"
                                : effectiveAudienceMode === "hide"
                                  ? "Hidden"
                                  : effectiveAudienceMode === "blur"
                                    ? "Blurred"
                                    : "Covered"}
                          </span>
                        ) : (
                          effectiveAudienceMode !== null &&
                          (!isSelected ||
                            effectiveAudienceMode !== activeMode) && (
                            <span
                              className="shrink-0 rounded-[4px] bg-card px-1.5 py-0.5 text-[10px] capitalize text-secondary-foreground"
                              title={`Currently redacted (${effectiveAudienceMode}) by a matching tab or higher-priority rule`}
                            >
                              {effectiveAudienceMode === "hide"
                                ? "Hidden"
                                : effectiveAudienceMode}
                            </span>
                          )
                        )}
                      </div>
                      <div className="truncate text-[11px] text-muted-foreground">
                        {subtitle}
                      </div>
                    </div>
                  </div>

                  <div className="flex shrink-0 items-center gap-2">
                    {tabKeyword &&
                      !tabAlreadyProtected &&
                      (!isSelected || isAllowlist) && (
                        <button
                          type="button"
                          onClick={() => onProtectBrowserTab(app)}
                          title={`Protect only "${tabKeyword}" tab`}
                          className="rounded-[6px] border border-border bg-background px-1.5 py-0.5 text-[10px] font-medium text-secondary-foreground transition-colors duration-fast hover:bg-card hover:text-foreground"
                        >
                          + Tab
                        </button>
                      )}

                    <Switch
                      size="sm"
                      checked={unresolved ? !isAllowlist : isSelected}
                      disabled={unresolved}
                      title={unresolved ? "Hidden until Windows identifies this app" : undefined}
                      onCheckedChange={(checked) =>
                        onToggleAppProtection(app, checked)
                      }
                      aria-label={
                        isAllowlist
                          ? `Allow ${rowDisplayName}`
                          : `Protect ${rowDisplayName}`
                      }
                    />
                  </div>
                </div>

                {!isAllowlist && isSelected && (
                  <div className="flex items-center justify-between gap-2 border-t border-border pt-2">
                    <span className="text-[11px] text-muted-foreground">
                      Audience effect
                    </span>
                    <div
                      role="group"
                      aria-label={`${rowDisplayName} mode`}
                      className="flex items-center rounded-[7px] border border-border bg-background p-0.5"
                    >
                      {MODES.map((m) => {
                        const selected = activeMode === m.value;
                        return (
                          <button
                            key={m.value}
                            type="button"
                            onClick={() => onSelectAppMode(app, m.value)}
                            className={cn(
                              "rounded-[5px] px-2.5 py-1 text-[11px] font-medium transition-colors duration-fast",
                              selected
                                ? "bg-card text-foreground shadow-[inset_0_1px_0_rgba(255,255,255,0.08)]"
                                : "text-muted-foreground hover:text-foreground"
                            )}
                          >
                            {m.label}
                          </button>
                        );
                      })}
                    </div>
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </section>
  );
}
