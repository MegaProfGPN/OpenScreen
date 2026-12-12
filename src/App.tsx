import { useEffect, useMemo, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { PipMiniMonitor } from "@/components/PipMiniMonitor";
import { TablerIcon } from "@/components/TablerIcon";
import { Kbd } from "@/components/ui/kbd";
import {
  SegmentedControl,
  type SegmentedControlOption,
} from "@/components/ui/segmented-control";
import { Switch } from "@/components/ui/switch";
import {
  buildRuleForDetectedApp,
  findAllMatchingRulesForApp,
  findMatchingRuleForApp,
  isTauriRuntime,
  keyboardEventToShortcut,
  openscreenBridge,
} from "@/lib/openscreen-bridge";
import { cn } from "@/lib/utils";
import type {
  DetectedApp,
  EngineSnapshot,
  PreviewFrame,
  RedactionMode,
} from "@/types/openscreen";

const VIEW_OPTIONS: SegmentedControlOption[] = [
  { value: "audience", label: "Audience" },
  { value: "me", label: "My screen" },
];

const MODES: { value: RedactionMode; label: string }[] = [
  { value: "blur", label: "Blur" },
  { value: "cover", label: "Cover" },
  { value: "hide", label: "Hide" },
];

function shortcutKeysList(shortcut: string): string[] {
  return shortcut
    .split("+")
    .map((part) => part.trim())
    .filter(Boolean);
}

function appIdentityKey(app: DetectedApp): string {
  const proc = app.processName.toLowerCase().replace(/\.root\.exe$/i, ".exe");
  if (
    proc === "applicationframehost.exe" ||
    app.iconKey === "whatsapp" ||
    app.iconKey === "discord"
  ) {
    return `app:${app.displayName.toLowerCase()}`;
  }
  return `proc:${proc}`;
}

function deduplicateApps(apps: DetectedApp[]): DetectedApp[] {
  const map = new Map<string, DetectedApp>();
  for (const app of apps) {
    const key = appIdentityKey(app);
    const existing = map.get(key);
    if (!existing || (existing.isMinimized && !app.isMinimized)) {
      map.set(key, app);
    }
  }
  return Array.from(map.values()).sort((a, b) => {
    if (a.isMinimized !== b.isMinimized) {
      return a.isMinimized ? 1 : -1;
    }
    return a.displayName.localeCompare(b.displayName);
  });
}

export function App() {
  const [snapshot, setSnapshot] = useState<EngineSnapshot | null>(null);
  const [audienceView, setAudienceView] = useState(true);
  const [liveFrame, setLiveFrame] = useState<PreviewFrame | null>(null);
  const [refreshingApps, setRefreshingApps] = useState(false);
  const [recordingFreezeKey, setRecordingFreezeKey] = useState(false);
  const [freezeError, setFreezeError] = useState<string | null>(null);
  const lastModeByAppRef = useRef<Record<string, RedactionMode>>({});

  const refreshSnapshot = async () => {
    const next = await openscreenBridge.getSnapshot();
    setSnapshot(next);
  };

  useEffect(() => {
    let active = true;
    openscreenBridge.getSnapshot().then((data) => {
      if (active) setSnapshot(data);
    });

    const unlistenPromises = [
      openscreenBridge.onPanicChanged((enabled) => {
        setSnapshot((prev) =>
          prev ? { ...prev, panicBlackout: enabled } : prev
        );
      }),
      openscreenBridge.onBypassChanged((enabled) => {
        setSnapshot((prev) =>
          prev ? { ...prev, captureBypassEnabled: enabled } : prev
        );
      }),
      openscreenBridge.onFreezeChanged((frozen) => {
        setSnapshot((prev) =>
          prev ? { ...prev, screenFrozen: frozen } : prev
        );
      }),
      openscreenBridge.onStateChanged(() => {
        openscreenBridge.getSnapshot().then((data) => {
          if (active) setSnapshot(data);
        });
      }),
    ];

    return () => {
      active = false;
      unlistenPromises.forEach((p) => p.then((unlisten) => unlisten()));
    };
  }, []);

  // Poll open desktop applications & live FPS every 1s
  useEffect(() => {
    const id = window.setInterval(() => {
      openscreenBridge
        .getSnapshot()
        .then((next) => setSnapshot(next))
        .catch(() => {});
    }, 1000);
    return () => window.clearInterval(id);
  }, []);

  // Self-paced ~30 FPS live studio monitor loop while visible (zero IPC pileup, pauses when hidden)
  useEffect(() => {
    if (!isTauriRuntime()) {
      return;
    }

    let cancelled = false;
    let timerId: number | undefined;

    const scheduleNext = (delayMs: number) => {
      if (cancelled) return;
      timerId = window.setTimeout(() => void tick(), delayMs);
    };

    const tick = async () => {
      if (cancelled) return;
      if (document.visibilityState !== "visible") {
        scheduleNext(300);
        return;
      }
      const started = performance.now();
      try {
        const frame = await openscreenBridge.captureSafeFrame(audienceView, 560);
        if (!cancelled && frame) {
          setLiveFrame(frame);
        }
      } catch {
        // Ignore transient capture errors
      }
      const targetMs = snapshot?.screenFrozen && audienceView ? 950 : 33;
      const elapsed = performance.now() - started;
      scheduleNext(Math.max(4, targetMs - elapsed));
    };

    const onVisibility = () => {
      if (document.visibilityState === "visible") {
        if (timerId !== undefined) window.clearTimeout(timerId);
        void tick();
      }
    };

    void tick();
    document.addEventListener("visibilitychange", onVisibility);
    return () => {
      cancelled = true;
      if (timerId !== undefined) window.clearTimeout(timerId);
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [audienceView, snapshot?.screenFrozen]);

  // Live keyboard listener while recording a custom Freeze keybind
  useEffect(() => {
    if (!recordingFreezeKey) return;

    void openscreenBridge.setFreezeRecording(true);

    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();

      if (e.key === "Escape") {
        setRecordingFreezeKey(false);
        setFreezeError(null);
        return;
      }

      const candidate = keyboardEventToShortcut(e);
      if (!candidate) return;

      openscreenBridge
        .setFreezeShortcut(candidate)
        .then((canonical) => {
          setSnapshot((prev) =>
            prev ? { ...prev, freezeShortcut: canonical } : prev
          );
          setFreezeError(null);
          setRecordingFreezeKey(false);
        })
        .catch((err) => {
          const msg =
            err instanceof Error
              ? err.message
              : typeof err === "string"
                ? err
                : "Could not bind that key";
          setFreezeError(msg);
          setRecordingFreezeKey(false);
        });
    };

    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
      void openscreenBridge.setFreezeRecording(false);
    };
  }, [recordingFreezeKey]);

  const runningApps = useMemo(
    () => deduplicateApps(snapshot?.detectedApps ?? []),
    [snapshot?.detectedApps]
  );

  const activeRunningCount = useMemo(() => {
    if (!snapshot) return 0;
    return runningApps.filter((app) =>
      Boolean(findMatchingRuleForApp(app, snapshot.rules)?.enabled)
    ).length;
  }, [runningApps, snapshot]);

  const handleToggleLive = async (next: boolean) => {
    const applied = await openscreenBridge.setLive(next);
    setSnapshot((prev) =>
      prev
        ? {
            ...prev,
            live: applied,
            screenFrozen: applied ? prev.screenFrozen : false,
          }
        : prev
    );
  };

  const handleToggleAppProtection = async (app: DetectedApp, enabled: boolean) => {
    if (!snapshot) return;
    const key = appIdentityKey(app);
    const matchingRules = findAllMatchingRulesForApp(app, snapshot.rules);
    const existing = matchingRules[0];

    if (!enabled) {
      if (matchingRules.length > 0) {
        lastModeByAppRef.current[key] = matchingRules[0].mode;
        let rules = snapshot.rules;
        for (const r of matchingRules) {
          rules = await openscreenBridge.toggleRule(r.id);
        }
        setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
      }
      return;
    }

    const mode = existing?.mode ?? lastModeByAppRef.current[key] ?? "blur";
    if (existing) {
      const rules = await openscreenBridge.setRuleMode(existing.id, mode);
      setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
    } else {
      const newRule = buildRuleForDetectedApp(app, mode);
      const rules = await openscreenBridge.upsertRule(newRule);
      setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
    }
  };

  const handleSelectAppMode = async (app: DetectedApp, mode: RedactionMode) => {
    if (!snapshot) return;
    const key = appIdentityKey(app);
    lastModeByAppRef.current[key] = mode;
    const existing = findMatchingRuleForApp(app, snapshot.rules);

    if (existing) {
      const rules = await openscreenBridge.setRuleMode(existing.id, mode);
      setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
    } else {
      const newRule = buildRuleForDetectedApp(app, mode);
      const rules = await openscreenBridge.upsertRule(newRule);
      setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
    }
  };

  const handleRefreshApps = async () => {
    setRefreshingApps(true);
    try {
      await refreshSnapshot();
    } finally {
      window.setTimeout(() => setRefreshingApps(false), 200);
    }
  };

  const handleToggleFreezeEnabled = async (next: boolean) => {
    try {
      const armed = await openscreenBridge.setFreezeEnabled(next);
      setFreezeError(null);
      setSnapshot((prev) =>
        prev
          ? {
              ...prev,
              freezeEnabled: armed,
              screenFrozen: armed ? prev.screenFrozen : false,
            }
          : prev
      );
    } catch (err) {
      setFreezeError(
        err instanceof Error
          ? err.message
          : typeof err === "string"
            ? err
            : "Could not register shortcut"
      );
    }
  };

  const handleToggleBypass = async (next: boolean) => {
    const applied = await openscreenBridge.setCaptureBypass(next);
    setSnapshot((prev) =>
      prev ? { ...prev, captureBypassEnabled: applied } : prev
    );
  };

  const handleTogglePanic = async (next: boolean) => {
    const applied = await openscreenBridge.setPanicBlackout(next);
    setSnapshot((prev) => (prev ? { ...prev, panicBlackout: applied } : prev));
  };

  const handleFocusSafeScreen = async () => {
    const open = await openscreenBridge.openSafeScreen();
    setSnapshot((prev) =>
      prev ? { ...prev, safeScreenOpen: open, safeScreenMinimized: false } : prev
    );
  };

  const handleToggleAlwaysOnTop = async () => {
    if (!snapshot) return;
    const applied = await openscreenBridge.setAlwaysOnTop(!snapshot.alwaysOnTop);
    setSnapshot((prev) => (prev ? { ...prev, alwaysOnTop: applied } : prev));
  };

  const handleMinimize = async () => {
    await openscreenBridge.minimizeMainWindow();
  };

  const handleClose = async () => {
    if (isTauriRuntime()) {
      await getCurrentWindow().close();
    }
  };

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

  const effectiveLatencyMs = Math.round(
    liveFrame?.latencyMs ?? snapshot.latencyMs
  );

  const headerMeta =
    statusTone === "blackout"
      ? "Blackout"
      : statusTone === "frozen"
        ? "Frozen"
        : !snapshot.live
          ? "Pass-through"
          : `${Math.round(snapshot.fps)} fps · ${effectiveLatencyMs} ms`;

  const footerText =
    statusTone === "blackout"
      ? "Blackout active · Audience output hidden"
      : statusTone === "frozen"
        ? "Screen frozen · Taskbar clock stays live"
        : !snapshot.live
          ? "Pass-through · Sharing plain Screen 1"
          : snapshot.safeScreenOpen
            ? "Taskbar icons hidden for Hide mode · Kept visible for Blur & Cover"
            : "Safe Screen closed · Reopen mirror to stream";

  const autoHideEngaged =
    snapshot.live &&
    !snapshot.captureBypassEnabled &&
    snapshot.rules.some((r) => r.enabled);

  return (
    <div className="fixed inset-0 flex flex-col overflow-hidden bg-canvas text-foreground select-none">
      {/* Studio Header (52px) */}
      <header
        data-tauri-drag-region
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
              checked={snapshot.live}
              onCheckedChange={handleToggleLive}
              aria-label="Toggle live protection"
            />
          </div>

          <div className="flex items-center gap-0.5">
            <button
              type="button"
              onClick={handleToggleAlwaysOnTop}
              aria-label={snapshot.alwaysOnTop ? "Unpin window" : "Pin window"}
              title={snapshot.alwaysOnTop ? "Pinned on top" : "Pin on top"}
              className={cn(
                "flex size-7 items-center justify-center rounded-[7px] transition-colors duration-fast",
                snapshot.alwaysOnTop
                  ? "bg-foreground/[0.08] text-foreground"
                  : "text-muted-foreground hover:bg-foreground/[0.06] hover:text-foreground"
              )}
            >
              <TablerIcon
                name={snapshot.alwaysOnTop ? "pin" : "pinOff"}
                size={15}
              />
            </button>

            <button
              type="button"
              onClick={handleMinimize}
              aria-label="Minimize window"
              className="flex size-7 items-center justify-center rounded-[7px] text-muted-foreground transition-colors duration-fast hover:bg-foreground/[0.06] hover:text-foreground"
            >
              <TablerIcon name="minus" size={15} />
            </button>

            <button
              type="button"
              onClick={handleClose}
              aria-label="Hide OpenScreen to tray"
              title="Hide to System Tray (Pass-Through Screen 1 — keeps Discord stream live)"
              className="flex size-7 items-center justify-center rounded-[7px] text-muted-foreground transition-colors duration-fast hover:bg-destructive-soft hover:text-destructive-soft-foreground"
            >
              <TablerIcon name="close" size={15} />
            </button>
          </div>
        </div>
      </header>

      {/* Broadcast Studio 2-Pane Body (56% Monitor + Controls | 44% Open Applications) */}
      <main className="grid min-h-0 flex-1 grid-cols-[minmax(0,1.28fr)_minmax(0,1fr)] divide-x divide-border overflow-hidden">
        {/* Left Studio Pane: Large Live Monitor + 3 Spacious Control Cards */}
        <section className="flex min-h-0 flex-col justify-between gap-4 bg-background/55 p-5">
          <div className="flex min-h-0 flex-col gap-3">
            <div className="flex items-center justify-between gap-3">
              <SegmentedControl
                size="sm"
                options={VIEW_OPTIONS}
                value={audienceView ? "audience" : "me"}
                onValueChange={(v) => setAudienceView(v === "audience")}
              />
              <span className="truncate text-xs text-muted-foreground">
                Safe Screen · Discord / OBS
              </span>
            </div>

            <PipMiniMonitor
              live={snapshot.live}
              panicBlackout={snapshot.panicBlackout}
              screenFrozen={snapshot.screenFrozen}
              audienceView={audienceView}
              liveFrame={liveFrame}
            />
          </div>

          {/* 3-Up Spacious Safety Control Cards */}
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
                  onCheckedChange={(checked) =>
                    void handleToggleFreezeEnabled(checked)
                  }
                  aria-label="Enable Freeze screen shortcut"
                />
              </div>

              <div className="space-y-1.5">
                <div className="flex items-center gap-1.5">
                  <span className="truncate text-xs font-medium text-foreground">
                    Freeze screen
                  </span>
                  {snapshot.freezeEnabled && (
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
                    onClick={() => {
                      setFreezeError(null);
                      setRecordingFreezeKey((v) => !v);
                    }}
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
                  onCheckedChange={(checked) => void handleToggleBypass(checked)}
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
                  <Kbd keys={["Ctrl", "Shift", "B"]} size="sm" />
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
                  onCheckedChange={(checked) => void handleTogglePanic(checked)}
                  aria-label="Toggle Panic blackout"
                />
              </div>

              <div className="space-y-1.5">
                <div className="truncate text-xs font-medium text-foreground">
                  Panic blackout
                </div>
                <div>
                  <Kbd keys={["Ctrl", "Shift", "P"]} size="sm" />
                </div>
              </div>
            </div>
          </div>
        </section>

        {/* Right Pane: Spacious Open Applications Card List */}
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

            <button
              type="button"
              onClick={handleRefreshApps}
              aria-label="Refresh applications"
              className="flex items-center gap-1 rounded-[6px] px-2 py-1 text-xs text-muted-foreground transition-colors duration-fast hover:bg-foreground/[0.06] hover:text-foreground"
            >
              <TablerIcon
                name="refresh"
                size={14}
                className={cn(refreshingApps && "animate-spin")}
              />
              <span>Refresh</span>
            </button>
          </div>

          {runningApps.length === 0 ? (
            <div className="flex flex-1 items-center justify-center rounded-[10px] border border-border bg-surface px-4 text-center text-xs text-muted-foreground">
              No open application windows detected
            </div>
          ) : (
            <div className="openscreen-scroll min-h-0 flex-1 space-y-2 overflow-y-auto overflow-x-hidden pr-1">
              {runningApps.map((app) => {
                const rule = findMatchingRuleForApp(app, snapshot.rules);
                const isProtected = Boolean(rule?.enabled);
                const activeMode: RedactionMode =
                  rule?.mode ??
                  lastModeByAppRef.current[appIdentityKey(app)] ??
                  "blur";
                const rawTitle = app.windowTitle?.trim() || app.processName;
                const subtitle = app.isMinimized
                  ? `Minimized · ${rawTitle}`
                  : rawTitle;

                return (
                  <div
                    key={appIdentityKey(app)}
                    className={cn(
                      "space-y-2 rounded-[10px] border px-3.5 py-2.5 transition-colors duration-fast",
                      isProtected
                        ? "border-foreground/[0.13] bg-surface"
                        : "border-border bg-surface/65 hover:bg-surface"
                    )}
                  >
                    <div className="flex items-center justify-between gap-3">
                      <div className="flex min-w-0 flex-1 items-center gap-2.5">
                        <TablerIcon
                          name={app.iconKey}
                          size={16}
                          className={cn(
                            "shrink-0 transition-colors duration-fast",
                            isProtected
                              ? "text-foreground"
                              : "text-muted-foreground"
                          )}
                        />
                        <div className="min-w-0 flex-1">
                          <div className="truncate text-[13px] font-medium text-foreground">
                            {app.displayName}
                          </div>
                          <div className="truncate text-[11px] text-muted-foreground">
                            {subtitle}
                          </div>
                        </div>
                      </div>

                      <Switch
                        size="sm"
                        checked={isProtected}
                        onCheckedChange={(checked) =>
                          void handleToggleAppProtection(app, checked)
                        }
                        aria-label={`Protect ${app.displayName}`}
                      />
                    </div>

                    {isProtected && (
                      <div className="flex items-center justify-between gap-2 border-t border-border pt-2">
                        <span className="text-[11px] text-muted-foreground">
                          Audience effect
                        </span>
                        <div
                          role="group"
                          aria-label={`${app.displayName} mode`}
                          className="flex items-center rounded-[7px] border border-border bg-background p-0.5"
                        >
                          {MODES.map((m) => {
                            const selected = activeMode === m.value;
                            return (
                              <button
                                key={m.value}
                                type="button"
                                onClick={() =>
                                  void handleSelectAppMode(app, m.value)
                                }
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
      </main>

      {/* Quiet Footer Bar (38px) */}
      <footer className="flex h-[38px] shrink-0 items-center justify-between gap-3 border-t border-border bg-background px-5 text-xs text-muted-foreground">
        <span className="truncate">{footerText}</span>
        <button
          type="button"
          onClick={handleFocusSafeScreen}
          className="inline-flex shrink-0 items-center gap-1.5 rounded-[6px] px-2 py-1 text-xs text-secondary-foreground transition-colors duration-fast hover:bg-foreground/[0.06] hover:text-foreground"
        >
          <span>{snapshot.safeScreenOpen ? "Show mirror" : "Reopen mirror"}</span>
          <TablerIcon name="dualScreen" size={14} />
        </button>
      </footer>
    </div>
  );
}

export default App;
