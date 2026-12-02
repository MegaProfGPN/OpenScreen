import { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { DetectedAppsDrawer } from "@/components/DetectedAppsDrawer";
import { PipMiniMonitor } from "@/components/PipMiniMonitor";
import { SafeScreenWindow } from "@/components/SafeScreenWindow";
import { TablerIcon } from "@/components/TablerIcon";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Kbd } from "@/components/ui/kbd";
import {
  SegmentedControl,
  type SegmentedControlOption,
} from "@/components/ui/segmented-control";
import { Switch } from "@/components/ui/switch";
import {
  findMatchingRuleForApp,
  isTauriRuntime,
  openscreenBridge,
} from "@/lib/openscreen-bridge";
import { cn } from "@/lib/utils";
import type {
  DetectedApp,
  EngineSnapshot,
  PreviewFrame,
  ProtectionRule,
  RedactionMode,
} from "@/types/openscreen";

const VIEW_OPTIONS: SegmentedControlOption[] = [
  { value: "audience", label: "Audience" },
  { value: "me", label: "My screen" },
];

function nextMode(mode: RedactionMode): RedactionMode {
  if (mode === "blur") return "cover";
  if (mode === "cover") return "hide";
  return "blur";
}

function modeLabel(mode: RedactionMode): string {
  if (mode === "hide") return "Hide";
  if (mode === "cover") return "Cover";
  return "Blur";
}

function FlyoutApp() {
  const [snapshot, setSnapshot] = useState<EngineSnapshot | null>(null);
  const [audienceView, setAudienceView] = useState(true);
  const [liveFrame, setLiveFrame] = useState<PreviewFrame | null>(null);
  const [refreshingApps, setRefreshingApps] = useState(false);
  const [mcpCopied, setMcpCopied] = useState(false);

  useEffect(() => {
    let cancelled = false;
    void openscreenBridge.getSnapshot().then((data) => {
      if (!cancelled) {
        setSnapshot(data);
      }
    });
    return () => {
      cancelled = true;
    };
  }, []);

  // Listen to global shortcuts (Ctrl+Shift+P, Ctrl+Shift+B) and live MCP bridge state updates
  useEffect(() => {
    let cleanupPanic = () => {};
    let cleanupBypass = () => {};
    let cleanupState = () => {};

    openscreenBridge.onPanicChanged((enabled) => {
      setSnapshot((prev) => (prev ? { ...prev, panicBlackout: enabled } : prev));
    }).then((unlisten) => {
      cleanupPanic = unlisten;
    });

    openscreenBridge.onBypassChanged((enabled) => {
      setSnapshot((prev) =>
        prev ? { ...prev, captureBypassEnabled: enabled } : prev
      );
    }).then((unlisten) => {
      cleanupBypass = unlisten;
    });

    openscreenBridge.onStateChanged(() => {
      void openscreenBridge.getSnapshot().then((data) => setSnapshot(data));
    }).then((unlisten) => {
      cleanupState = unlisten;
    });

    const onKeyDown = (e: KeyboardEvent) => {
      if (e.ctrlKey && e.shiftKey && e.key.toLowerCase() === "p") {
        e.preventDefault();
        setSnapshot((prev) => {
          if (!prev) return prev;
          const next = !prev.panicBlackout;
          void openscreenBridge.setPanicBlackout(next);
          return { ...prev, panicBlackout: next };
        });
      } else if (e.ctrlKey && e.shiftKey && e.key.toLowerCase() === "b") {
        e.preventDefault();
        setSnapshot((prev) => {
          if (!prev) return prev;
          const next = !prev.captureBypassEnabled;
          void openscreenBridge.setCaptureBypass(next);
          return { ...prev, captureBypassEnabled: next };
        });
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => {
      cleanupPanic();
      cleanupBypass();
      cleanupState();
      window.removeEventListener("keydown", onKeyDown);
    };
  }, []);

  // Poll native PIP frames & detected apps when running inside Tauri v2
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let mounted = true;

    const frameTimer = window.setInterval(async () => {
      const frame = await openscreenBridge.captureSafeFrame(audienceView, 640);
      if (mounted && frame) {
        setLiveFrame(frame);
        setSnapshot((prev) =>
          prev ? { ...prev, ocrLatencyMs: frame.latencyMs } : prev
        );
      }
    }, 280);

    const appTimer = window.setInterval(async () => {
      const apps = await openscreenBridge.listDetectedApps();
      if (mounted) {
        setSnapshot((prev) => (prev ? { ...prev, detectedApps: apps } : prev));
      }
    }, 3000);

    return () => {
      mounted = false;
      window.clearInterval(frameTimer);
      window.clearInterval(appTimer);
    };
  }, [audienceView]);

  const handleToggleLive = async () => {
    if (!snapshot) return;
    const next = await openscreenBridge.setLive(!snapshot.live);
    setSnapshot((prev) =>
      prev ? { ...prev, live: next, fps: next ? 60 : 0 } : prev
    );
  };

  const handleToggleBypass = async (enabled: boolean) => {
    const applied = await openscreenBridge.setCaptureBypass(enabled);
    setSnapshot((prev) =>
      prev ? { ...prev, captureBypassEnabled: applied } : prev
    );
  };

  const handleTogglePanic = async () => {
    if (!snapshot) return;
    const next = await openscreenBridge.setPanicBlackout(!snapshot.panicBlackout);
    setSnapshot((prev) => (prev ? { ...prev, panicBlackout: next } : prev));
  };

  const handleToggleRule = async (id: string) => {
    const rules = await openscreenBridge.toggleRule(id);
    setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
  };

  const handleCycleMode = async (rule: ProtectionRule) => {
    const mode = nextMode(rule.mode);
    const rules = await openscreenBridge.setRuleMode(rule.id, mode);
    setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
  };

  const handleProtectDetectedApp = async (
    app: DetectedApp,
    mode: RedactionMode
  ) => {
    if (!snapshot) return;
    const existing = findMatchingRuleForApp(app, snapshot.rules);
    if (existing) {
      const rules = await openscreenBridge.setRuleMode(existing.id, mode);
      setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
      return;
    }

    const slug = app.processName
      .toLowerCase()
      .replace(/\.exe$/i, "")
      .replace(/[^a-z0-9]+/g, "-");

    const newRule: ProtectionRule = {
      id: `app-${slug || app.pid}`,
      name: app.displayName,
      shortName: app.displayName,
      sourceLabel: app.processName,
      matchProcess: app.processName.replace(/\.exe$/i, ""),
      matchTitleContains: null,
      category: "app",
      iconKey: app.iconKey,
      enabled: true,
      mode,
      pinned: false,
    };

    const rules = await openscreenBridge.upsertRule(newRule);
    setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
  };

  const handleRefreshApps = async () => {
    setRefreshingApps(true);
    try {
      const apps = await openscreenBridge.listDetectedApps();
      setSnapshot((prev) => (prev ? { ...prev, detectedApps: apps } : prev));
    } finally {
      window.setTimeout(() => setRefreshingApps(false), 300);
    }
  };

  const handleToggleSafeScreen = async () => {
    if (!snapshot) return;
    if (snapshot.safeScreenOpen) {
      const open = await openscreenBridge.closeSafeScreen();
      setSnapshot((prev) => (prev ? { ...prev, safeScreenOpen: open } : prev));
    } else {
      const open = await openscreenBridge.openSafeScreen();
      setSnapshot((prev) => (prev ? { ...prev, safeScreenOpen: open } : prev));
    }
  };

  const handleCopyMcpConfig = async () => {
    const config = await openscreenBridge.getMcpConfigJson();
    await navigator.clipboard.writeText(config);
    setMcpCopied(true);
    window.setTimeout(() => setMcpCopied(false), 1800);
  };

  const handleCloseApp = async () => {
    if (isTauriRuntime()) {
      await getCurrentWindow().close();
    }
  };

  if (!snapshot) {
    return (
      <div className="flex min-h-screen items-center justify-center bg-canvas text-xs text-muted-foreground">
        Starting OpenScreen
      </div>
    );
  }

  const quickTiles = snapshot.rules.filter((r) => r.pinned).slice(0, 4);
  const ocrRules = snapshot.rules.filter((r) => r.category === "ocr");
  const activeCount = snapshot.rules.filter((r) => r.enabled).length;
  const nativeMode = isTauriRuntime();

  return (
    <div
      className={cn(
        "min-h-screen w-full bg-canvas text-foreground flex items-center justify-center",
        !nativeMode && "p-4 sm:p-6"
      )}
    >
      {/* C05 PIP Mini-Monitor Flyout Shell (~440px) */}
      <div
        className={cn(
          "w-full bg-background text-foreground flex flex-col overflow-hidden",
          nativeMode
            ? "min-h-screen"
            : "max-w-[444px] rounded-[18px] shadow-floating border border-foreground/10"
        )}
      >
        {/* Custom Draggable Titlebar */}
        <header
          data-tauri-drag-region
          className="flex h-10 shrink-0 items-center justify-between border-b border-foreground/10 bg-canvas px-3.5 select-none"
        >
          <div
            data-tauri-drag-region
            className="flex items-center gap-2 text-[13px] font-medium text-foreground"
          >
            <TablerIcon name="dualScreen" size={16} className="text-muted-foreground" />
            <span>OpenScreen</span>
            {!nativeMode && (
              <span className="text-[11px] font-normal text-muted-foreground">
                Web preview
              </span>
            )}
          </div>

          <div className="flex items-center gap-1.5">
            <button
              type="button"
              onClick={handleToggleLive}
              className="focus-visible:outline-none"
              title="Toggle Safe Screen privacy engine"
            >
              <Badge
                tone={snapshot.live ? "success" : "neutral"}
                variant="soft"
                size="sm"
                radius="md"
                dot
              >
                <span className="tabular-nums">
                  {snapshot.live ? `Live · ${Math.round(snapshot.fps)} fps` : "Standby"}
                </span>
              </Badge>
            </button>

            {nativeMode && (
              <Button
                variant="ghost"
                size="icon-sm"
                radius="sm"
                aria-label="Close OpenScreen"
                onClick={handleCloseApp}
                className="size-7 text-muted-foreground"
              >
                <TablerIcon name="close" size={14} />
              </Button>
            )}
          </div>
        </header>

        {/* Scrollable Flyout Body */}
        <main className="flex-1 space-y-3 p-3.5 overflow-y-auto">
          {/* Bypass Share Screen & Record ON/OFF Control */}
          <div className="flex items-center justify-between gap-2.5 rounded-[12px] bg-surface px-3 py-2.5 shadow-raised">
            <div className="flex min-w-0 items-center gap-2.5">
              <span
                className={cn(
                  "flex size-8 shrink-0 items-center justify-center rounded-[8px] transition-colors duration-fast",
                  snapshot.captureBypassEnabled
                    ? "bg-brand-soft text-brand-soft-foreground"
                    : "bg-foreground/5 text-muted-foreground"
                )}
              >
                <TablerIcon
                  name={snapshot.captureBypassEnabled ? "shieldLock" : "eye"}
                  size={16}
                />
              </span>
              <div className="min-w-0">
                <div className="flex items-center gap-1.5">
                  <span className="truncate text-xs font-medium text-foreground leading-tight">
                    Bypass share screen &amp; record
                  </span>
                  <Badge
                    tone={snapshot.captureBypassEnabled ? "brand" : "neutral"}
                    variant="soft"
                    size="sm"
                    radius="sm"
                  >
                    {snapshot.captureBypassEnabled ? "ON" : "OFF"}
                  </Badge>
                </div>
                <div className="mt-0.5 flex items-center gap-1.5 text-[11px] text-muted-foreground leading-tight">
                  <span className="truncate">
                    {snapshot.captureBypassEnabled
                      ? "Only you see OpenScreen in Zoom and OBS"
                      : "Visible in screen sharing and recording"}
                  </span>
                  <Kbd variant="soft" size="sm" keys={["ctrl", "shift", "b"]} />
                </div>
              </div>
            </div>
            <Switch
              aria-label="Toggle bypass share screen and record"
              size="md"
              tone="brand"
              checked={snapshot.captureBypassEnabled}
              onCheckedChange={handleToggleBypass}
            />
          </div>

          {/* C05 PIP Mini-Monitor Header */}
          <section className="space-y-2 rounded-[14px] bg-surface p-3 shadow-raised">
            <div className="flex items-center justify-between gap-2">
              <SegmentedControl
                aria-label="Monitor perspective"
                size="sm"
                radius="md"
                options={VIEW_OPTIONS}
                value={audienceView ? "audience" : "me"}
                onValueChange={(v) => setAudienceView(v === "audience")}
              />
              <Button
                variant={snapshot.safeScreenOpen ? "soft" : "outline"}
                tone={snapshot.safeScreenOpen ? "success" : "neutral"}
                size="sm"
                radius="md"
                leftIcon={<TablerIcon name="desktop" size={14} />}
                onClick={handleToggleSafeScreen}
              >
                {snapshot.safeScreenOpen ? "Mirror open" : "Safe Screen"}
              </Button>
            </div>

            <PipMiniMonitor
              rules={snapshot.rules}
              live={snapshot.live}
              panicBlackout={snapshot.panicBlackout}
              audienceView={audienceView}
              liveFrame={liveFrame}
            />

            <div className="flex items-center justify-between text-[11px] text-muted-foreground px-0.5 tabular-nums">
              <span>
                {activeCount} of {snapshot.rules.length} shields active
              </span>
              <span>OCR {snapshot.ocrLatencyMs.toFixed(1)} ms · Local</span>
            </div>
          </section>

          {/* 2x2 Quick App Shield Tiles (#09 Core) */}
          <section className="grid grid-cols-2 gap-2">
            {quickTiles.map((rule) => (
              <div
                key={rule.id}
                role="button"
                tabIndex={0}
                onClick={() => handleToggleRule(rule.id)}
                onKeyDown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    void handleToggleRule(rule.id);
                  }
                }}
                className={cn(
                  "flex cursor-pointer flex-col justify-between gap-2.5 rounded-[12px] p-3 text-left transition-[background-color,opacity,transform] duration-fast ease-smooth active:scale-[0.98] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring",
                  rule.enabled
                    ? "bg-surface shadow-raised opacity-100"
                    : "bg-foreground/[0.04] border border-foreground/8 opacity-65 hover:opacity-85"
                )}
              >
                <div className="flex items-center justify-between gap-2">
                  <span className="flex size-7 items-center justify-center rounded-[7px] bg-foreground/5 text-foreground">
                    <TablerIcon name={rule.iconKey} size={15} />
                  </span>
                  <button
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      void handleCycleMode(rule);
                    }}
                    title="Cycle Blur, Cover, or Hide"
                    className={cn(
                      "rounded-[6px] px-2 py-0.5 text-[11px] font-medium transition-colors duration-fast",
                      rule.enabled
                        ? "bg-foreground/10 text-foreground hover:bg-foreground/15"
                        : "bg-foreground/5 text-muted-foreground"
                    )}
                  >
                    {rule.enabled ? modeLabel(rule.mode) : "Off"}
                  </button>
                </div>

                <div>
                  <div className="flex items-center justify-between gap-1.5">
                    <span className="truncate text-xs font-medium text-foreground">
                      {rule.shortName}
                    </span>
                    <span
                      className={cn(
                        "size-1.5 shrink-0 rounded-full",
                        rule.enabled ? "bg-brand" : "bg-foreground/20"
                      )}
                    />
                  </div>
                  <p className="mt-0.5 truncate text-[11px] text-muted-foreground">
                    {rule.sourceLabel}
                  </p>
                </div>
              </div>
            ))}
          </section>

          {/* Expandable Detected Apps on Device */}
          <DetectedAppsDrawer
            detectedApps={snapshot.detectedApps}
            rules={snapshot.rules}
            refreshing={refreshingApps}
            onRefresh={handleRefreshApps}
            onProtectApp={handleProtectDetectedApp}
            onToggleRule={handleToggleRule}
          />

          {/* Local OCR Secret Switches */}
          <section className="divide-y divide-foreground/10 overflow-hidden rounded-[12px] bg-surface shadow-raised">
            {ocrRules.map((rule) => (
              <div
                key={rule.id}
                className="flex items-center justify-between gap-2 px-3 py-2.5"
              >
                <div className="flex items-center gap-2.5 min-w-0">
                  <TablerIcon
                    name={rule.iconKey}
                    size={15}
                    className="shrink-0 text-muted-foreground"
                  />
                  <span className="truncate text-xs text-foreground">
                    {rule.name}
                  </span>
                </div>
                <Switch
                  aria-label={rule.name}
                  size="sm"
                  tone="neutral"
                  checked={rule.enabled}
                  onCheckedChange={() => void handleToggleRule(rule.id)}
                />
              </div>
            ))}
          </section>

          {/* Built-in Antigravity MCP Server Row */}
          <section className="flex items-center justify-between gap-2 rounded-[12px] bg-surface px-3 py-2 shadow-raised">
            <div className="flex min-w-0 items-center gap-2.5">
              <span className="flex size-7 shrink-0 items-center justify-center rounded-[7px] bg-foreground/5 text-muted-foreground">
                <TablerIcon name="plug" size={15} />
              </span>
              <div className="min-w-0">
                <div className="text-xs font-medium text-foreground leading-tight">
                  Antigravity MCP server
                </div>
                <div className="font-mono text-[11px] text-muted-foreground leading-tight mt-0.5 truncate">
                  --mcp · 127.0.0.1:17420/mcp
                </div>
              </div>
            </div>
            <Button
              variant="soft"
              tone={mcpCopied ? "success" : "neutral"}
              size="sm"
              radius="md"
              leftIcon={<TablerIcon name={mcpCopied ? "check" : "plug"} size={14} />}
              onClick={handleCopyMcpConfig}
            >
              {mcpCopied ? "Copied" : "Copy MCP"}
            </Button>
          </section>
        </main>

        {/* Bottom Master Blackout Footer */}
        <footer className="flex shrink-0 items-center gap-2 border-t border-foreground/10 bg-canvas px-3.5 py-3">
          <Button
            variant="solid"
            tone={snapshot.panicBlackout ? "danger" : "neutral"}
            size="md"
            radius="md"
            fullWidth
            leftIcon={<TablerIcon name="eyeOff" size={16} />}
            onClick={handleTogglePanic}
          >
            {snapshot.panicBlackout ? "Uncover Safe Screen" : "Instant blackout"}
          </Button>
          <div className="shrink-0">
            <Kbd variant="soft" size="md" keys={["ctrl", "shift", "p"]} />
          </div>
        </footer>
      </div>
    </div>
  );
}

export default function App() {
  const isSafeScreenWindow =
    typeof window !== "undefined" &&
    new URLSearchParams(window.location.search).get("window") === "safe-screen";

  return isSafeScreenWindow ? <SafeScreenWindow /> : <FlyoutApp />;
}
