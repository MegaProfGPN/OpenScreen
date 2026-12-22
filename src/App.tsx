import { AppRulesList } from "@/components/AppRulesList";
import { MonitorPanel } from "@/components/MonitorPanel";
import { StudioFooter } from "@/components/StudioFooter";
import { StudioHeader } from "@/components/StudioHeader";
import { useOpenScreenState } from "@/hooks/use-openscreen-state";
import { showLiveRuleStatus } from "@/lib/openscreen-bridge";
import { cn } from "@/lib/utils";

export function App() {
  const {
    snapshot,
    audienceView,
    setAudienceView,
    refreshingApps,
    recordingFreezeKey,
    setRecordingFreezeKey,
    freezeError,
    setFreezeError,
    isMaximized,
    previewExpanded,
    lastModeByApp,
    runningApps,
    activeRunningCount,
    tabRules,
    handleTogglePreviewExpand,
    handleToggleLive,
    handleToggleAppProtection,
    handleSelectAppMode,
    handleRefreshApps,
    handleToggleFreezeEnabled,
    handleToggleBypass,
    handleTogglePanic,
    handleSetStrategy,
    handleCycleCoverStyle,
    handleToggleHideNotifications,
    handleProtectBrowserTab,
    handleCycleTabRuleMode,
    handleRemoveTabRule,
    handleFocusSafeScreen,
    handleToggleAlwaysOnTop,
    handleMinimize,
    handleToggleMaximize,
    handleClose,
  } = useOpenScreenState();

  if (!snapshot) {
    return (
      <div className="flex h-screen w-full items-center justify-center bg-canvas text-xs text-muted-foreground">
        Starting OpenScreen
      </div>
    );
  }

  const statusTone = snapshot.panicBlackout
    ? "blackout"
    : snapshot.screenFrozen
      ? "frozen"
      : !snapshot.live
        ? "paused"
        : snapshot.safeScreenOpen
          ? "ready"
          : "stopped";

  const statusDotClass =
    statusTone === "blackout"
      ? "bg-destructive-soft-foreground"
      : statusTone === "frozen"
        ? "bg-warning-soft-foreground"
        : statusTone === "ready"
          ? "bg-success-soft-foreground"
          : "bg-muted-foreground";

  const effectiveLatencyMs = Math.round(snapshot.latencyMs);

  const headerMeta =
    statusTone === "blackout"
      ? "Blackout"
      : statusTone === "frozen"
        ? "Frozen"
        : !snapshot.live
          ? "Pass-through"
          : !snapshot.safeScreenOpen
            ? "Safe Screen closed"
            : `${Math.round(snapshot.fps)} fps · ${effectiveLatencyMs} ms`;

  const isAllowlist = snapshot.strategy === "allowlist";

  const footerText =
    statusTone === "blackout"
      ? "Blackout active · Audience output hidden"
      : statusTone === "frozen"
        ? "Screen frozen · Taskbar clock stays live"
        : !snapshot.live
          ? "Pass-through · Sharing plain Screen 1"
          : !snapshot.safeScreenOpen
            ? "Safe Screen closed · Reopen mirror to stream"
            : isAllowlist
              ? "Focus mode · Only selected apps are visible to audience"
              : "Taskbar hidden on Hide · Kept visible on Blur & Cover";

  const autoHideEngaged =
    snapshot.live &&
    !snapshot.captureBypassEnabled &&
    (isAllowlist || snapshot.rules.some((r) => r.enabled));

  return (
    <div className="fixed inset-0 flex flex-col overflow-hidden bg-canvas text-foreground select-none">
      <StudioHeader
        statusDotClass={statusDotClass}
        headerMeta={headerMeta}
        live={snapshot.live}
        alwaysOnTop={snapshot.alwaysOnTop}
        isMaximized={isMaximized}
        onToggleLive={(checked) => void handleToggleLive(checked)}
        onToggleAlwaysOnTop={() => void handleToggleAlwaysOnTop()}
        onMinimize={() => void handleMinimize()}
        onToggleMaximize={() => void handleToggleMaximize()}
        onClose={() => void handleClose()}
      />

      <main
        className={cn(
          "grid min-h-0 flex-1 overflow-hidden",
          previewExpanded
            ? "grid-cols-1"
            : "grid-cols-[minmax(0,1.28fr)_minmax(0,1fr)] divide-x divide-border"
        )}
      >
        <MonitorPanel
          snapshot={snapshot}
          audienceView={audienceView}
          onAudienceViewChange={setAudienceView}
          isMaximized={isMaximized}
          previewExpanded={previewExpanded}
          onTogglePreviewExpand={handleTogglePreviewExpand}
          autoHideEngaged={autoHideEngaged}
          recordingFreezeKey={recordingFreezeKey}
          freezeError={freezeError}
          onToggleFreezeRecording={() => {
            setFreezeError(null);
            setRecordingFreezeKey((v) => !v);
          }}
          onToggleFreezeEnabled={(checked) =>
            void handleToggleFreezeEnabled(checked)
          }
          onToggleBypass={(checked) => void handleToggleBypass(checked)}
          onTogglePanic={(checked) => void handleTogglePanic(checked)}
        />

        {!previewExpanded && (
          <AppRulesList
            runningApps={runningApps}
            activeRunningCount={activeRunningCount}
            rules={snapshot.rules}
            tabRules={tabRules}
            lastModeByApp={lastModeByApp}
            isAllowlist={isAllowlist}
            rulesLive={showLiveRuleStatus(snapshot)}
            refreshingApps={refreshingApps}
            onSetStrategy={(s) => void handleSetStrategy(s)}
            onRefreshApps={() => void handleRefreshApps()}
            onCycleTabRuleMode={(tr) => void handleCycleTabRuleMode(tr)}
            onRemoveTabRule={(id) => void handleRemoveTabRule(id)}
            onProtectBrowserTab={(app) => void handleProtectBrowserTab(app)}
            onToggleAppProtection={(app, checked) =>
              void handleToggleAppProtection(app, checked)
            }
            onSelectAppMode={(app, mode) => void handleSelectAppMode(app, mode)}
          />
        )}
      </main>

      <StudioFooter
        footerText={footerText}
        persistError={snapshot.persistError}
        hideNotifications={snapshot.hideNotifications}
        coverStyle={snapshot.coverStyle}
        safeScreenOpen={snapshot.safeScreenOpen}
        onToggleHideNotifications={() => void handleToggleHideNotifications()}
        onCycleCoverStyle={() => void handleCycleCoverStyle()}
        onFocusSafeScreen={() => void handleFocusSafeScreen()}
      />
    </div>
  );
}

export default App;
