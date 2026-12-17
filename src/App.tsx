import { useCallback, useEffect, useMemo, useRef, useState } from "react";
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
  buildTabRule,
  canonicalBrowserName,
  extractTabKeyword,
  findAllMatchingRulesForApp,
  findMatchingRuleForApp,
  isBrowserApp,
  isTauriRuntime,
  keyboardEventToShortcut,
  openscreenBridge,
} from "@/lib/openscreen-bridge";
import { cn } from "@/lib/utils";
import type {
  CoverStyle,
  DetectedApp,
  EngineSnapshot,
  ProtectionRule,
  ProtectionStrategy,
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

const COVER_STYLE_ORDER: CoverStyle[] = ["solid", "paused", "frosted"];
const COVER_STYLE_LABEL: Record<CoverStyle, string> = {
  solid: "Black",
  paused: "Paused",
  frosted: "Frosted",
};

const SHORTCUT_KEY_DISPLAY: Record<string, string> = {
  NumpadAdd: "Num+",
  NumpadSubtract: "Num-",
  NumpadMultiply: "Num*",
  NumpadDivide: "Num/",
  NumpadDecimal: "Num.",
  NumpadEnter: "NumEnter",
};

function shortcutKeysList(shortcut: string): string[] {
  const normalized = shortcut.replace(/Numpad\+/gi, "NumpadAdd");
  return normalized
    .split("+")
    .map((part) => part.trim())
    .filter(Boolean)
    .map((part) => SHORTCUT_KEY_DISPLAY[part] ?? part);
}

function appIdentityKey(app: DetectedApp): string {
  const proc = app.processName.toLowerCase().replace(/\.root\.exe$/i, ".exe");
  if (isBrowserApp(app)) {
    return `proc:${proc}`;
  }
  const stem = proc.replace(/\.exe$/i, "");
  if (
    proc === "applicationframehost.exe" ||
    stem === "cpthost" ||
    stem === "zoom" ||
    stem === "whatsapp" ||
    stem === "discord"
  ) {
    return `app:${stem === "cpthost" ? "zoom" : stem === "applicationframehost" ? app.displayName.toLowerCase() : stem}`;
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
  const [refreshingApps, setRefreshingApps] = useState(false);
  const [recordingFreezeKey, setRecordingFreezeKey] = useState(false);
  const [freezeError, setFreezeError] = useState<string | null>(null);
  const [isMaximized, setIsMaximized] = useState(false);
  const [previewExpanded, setPreviewExpanded] = useState(false);
  const [lastModeByApp, setLastModeByApp] = useState<Record<string, RedactionMode>>({});
  const snapshotEpochRef = useRef(0);
  const pollInFlightRef = useRef(false);
  const togglingAppsRef = useRef<Set<string>>(new Set());

  const handleTogglePreviewExpand = useCallback(() => {
    setRecordingFreezeKey(false);
    setPreviewExpanded((prev) => !prev);
  }, []);

  useEffect(() => {
    if (!previewExpanded || recordingFreezeKey) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setPreviewExpanded(false);
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [previewExpanded, recordingFreezeKey]);

  const refreshSnapshot = useCallback(async () => {
    const epoch = ++snapshotEpochRef.current;
    try {
      const next = await openscreenBridge.getSnapshot();
      if (snapshotEpochRef.current === epoch) {
        setSnapshot(next);
      }
    } catch {
      // Ignore transient IPC refresh failures
    }
  }, []);

  useEffect(() => {
    let active = true;
    const initialEpoch = ++snapshotEpochRef.current;
    openscreenBridge
      .getSnapshot()
      .then((data) => {
        if (active && snapshotEpochRef.current === initialEpoch) {
          setSnapshot(data);
        }
      })
      .catch(() => {});

    const unlistenPromises = [
      openscreenBridge.onPanicChanged((enabled) => {
        snapshotEpochRef.current += 1;
        setSnapshot((prev) =>
          prev ? { ...prev, panicBlackout: enabled } : prev
        );
      }),
      openscreenBridge.onBypassChanged((enabled) => {
        snapshotEpochRef.current += 1;
        setSnapshot((prev) =>
          prev ? { ...prev, captureBypassEnabled: enabled } : prev
        );
      }),
      openscreenBridge.onFreezeChanged((frozen) => {
        snapshotEpochRef.current += 1;
        setSnapshot((prev) =>
          prev ? { ...prev, screenFrozen: frozen } : prev
        );
      }),
      openscreenBridge.onStateChanged(() => {
        const epoch = ++snapshotEpochRef.current;
        openscreenBridge
          .getSnapshot()
          .then((data) => {
            if (active && snapshotEpochRef.current === epoch) {
              setSnapshot(data);
            }
          })
          .catch(() => {});
      }),
    ];

    return () => {
      active = false;
      unlistenPromises.forEach((p) =>
        p.then((unlisten) => unlisten()).catch(() => {})
      );
    };
  }, []);

  // Track window maximize/restore state (button click, double-click header, Win+Up/Down)
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let active = true;
    const syncMax = () => {
      openscreenBridge
        .isMainWindowMaximized()
        .then((v) => {
          if (active) setIsMaximized(v);
        })
        .catch(() => {});
    };
    syncMax();
    const unlistenPromise = getCurrentWindow().onResized(() => {
      syncMax();
    });
    return () => {
      active = false;
      unlistenPromise.then((u) => u()).catch(() => {});
    };
  }, []);

  // Poll open desktop applications & live FPS every 1.2s (paused while hidden/minimized)
  useEffect(() => {
    let active = true;
    const id = window.setInterval(() => {
      if (document.visibilityState !== "visible" || pollInFlightRef.current) return;
      pollInFlightRef.current = true;
      const epoch = snapshotEpochRef.current;
      openscreenBridge
        .getSnapshot()
        .then((next) => {
          if (active && snapshotEpochRef.current === epoch) {
            setSnapshot(next);
          }
        })
        .catch(() => {})
        .finally(() => {
          pollInFlightRef.current = false;
        });
    }, 1200);
    return () => {
      active = false;
      window.clearInterval(id);
    };
  }, []);

  // Live keyboard listener while recording a custom Freeze keybind
  useEffect(() => {
    if (!recordingFreezeKey) return;

    let submitting = false;
    void openscreenBridge.setFreezeRecording(true).catch(() => {});

    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();

      if (e.repeat || submitting) return;

      if (e.key === "Escape") {
        setRecordingFreezeKey(false);
        setFreezeError(null);
        return;
      }

      const candidate = keyboardEventToShortcut(e);
      if (!candidate) return;

      submitting = true;
      snapshotEpochRef.current += 1;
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
        })
        .finally(() => {
          submitting = false;
        });
    };

    const cancelRecording = () => {
      setRecordingFreezeKey(false);
    };
    const onVisibilityChange = () => {
      if (document.visibilityState !== "visible") {
        setRecordingFreezeKey(false);
      }
    };

    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("blur", cancelRecording);
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("blur", cancelRecording);
      document.removeEventListener("visibilitychange", onVisibilityChange);
      void openscreenBridge.setFreezeRecording(false).catch(() => {});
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

  const tabRules = useMemo(
    () => (snapshot?.rules ?? []).filter((r) => r.category === "tab" && r.enabled),
    [snapshot?.rules]
  );

  const handleToggleLive = async (next: boolean) => {
    snapshotEpochRef.current += 1;
    try {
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
    } catch {
      // Ignore transient IPC error
    }
  };

  const handleToggleAppProtection = async (app: DetectedApp, enabled: boolean) => {
    if (!snapshot) return;
    const key = appIdentityKey(app);
    if (togglingAppsRef.current.has(key)) return;
    togglingAppsRef.current.add(key);
    snapshotEpochRef.current += 1;

    try {
      const matchingRules = findAllMatchingRulesForApp(app, snapshot.rules);
      const existing = matchingRules[0];

      if (!enabled) {
        const activeMatches = matchingRules.filter((r) => r.enabled);
        if (activeMatches.length > 0) {
          const remembered = activeMatches[0].mode;
          setLastModeByApp((prev) => ({ ...prev, [key]: remembered }));
          let rules = snapshot.rules;
          for (const r of activeMatches) {
            rules = await openscreenBridge.toggleRule(r.id);
          }
          setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
        }
        return;
      }

      const mode = existing?.mode ?? lastModeByApp[key] ?? "blur";
      if (existing) {
        const rules = await openscreenBridge.setRuleMode(existing.id, mode);
        setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
      } else {
        const newRule = buildRuleForDetectedApp(app, mode);
        const rules = await openscreenBridge.upsertRule(newRule);
        setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
      }
    } catch {
      // Ignore transient IPC error
    } finally {
      togglingAppsRef.current.delete(key);
    }
  };

  const handleSelectAppMode = async (app: DetectedApp, mode: RedactionMode) => {
    if (!snapshot) return;
    const key = appIdentityKey(app);
    if (togglingAppsRef.current.has(key)) return;
    togglingAppsRef.current.add(key);
    setLastModeByApp((prev) => ({ ...prev, [key]: mode }));
    snapshotEpochRef.current += 1;
    try {
      const existing = findMatchingRuleForApp(app, snapshot.rules);
      if (existing) {
        const rules = await openscreenBridge.setRuleMode(existing.id, mode);
        setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
      } else {
        const newRule = buildRuleForDetectedApp(app, mode);
        const rules = await openscreenBridge.upsertRule(newRule);
        setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
      }
    } catch {
      // Ignore transient IPC error
    } finally {
      togglingAppsRef.current.delete(key);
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
    snapshotEpochRef.current += 1;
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
    snapshotEpochRef.current += 1;
    try {
      const applied = await openscreenBridge.setCaptureBypass(next);
      setSnapshot((prev) =>
        prev ? { ...prev, captureBypassEnabled: applied } : prev
      );
    } catch {
      // Ignore transient IPC error
    }
  };

  const handleTogglePanic = async (next: boolean) => {
    snapshotEpochRef.current += 1;
    try {
      const applied = await openscreenBridge.setPanicBlackout(next);
      setSnapshot((prev) => (prev ? { ...prev, panicBlackout: applied } : prev));
    } catch {
      // Ignore transient IPC error
    }
  };

  const handleSetStrategy = async (strategy: ProtectionStrategy) => {
    snapshotEpochRef.current += 1;
    try {
      const applied = await openscreenBridge.setStrategy(strategy);
      setSnapshot((prev) => (prev ? { ...prev, strategy: applied } : prev));
    } catch {
      // Ignore transient IPC error
    }
  };

  const handleCycleCoverStyle = async () => {
    if (!snapshot) return;
    snapshotEpochRef.current += 1;
    try {
      const idx = COVER_STYLE_ORDER.indexOf(snapshot.coverStyle);
      const next = COVER_STYLE_ORDER[(idx + 1) % COVER_STYLE_ORDER.length];
      const applied = await openscreenBridge.setCoverStyle(next);
      setSnapshot((prev) => (prev ? { ...prev, coverStyle: applied } : prev));
    } catch {
      // Ignore transient IPC error
    }
  };

  const handleToggleHideNotifications = async () => {
    if (!snapshot) return;
    snapshotEpochRef.current += 1;
    try {
      const applied = await openscreenBridge.setHideNotifications(
        !snapshot.hideNotifications
      );
      setSnapshot((prev) =>
        prev ? { ...prev, hideNotifications: applied } : prev
      );
    } catch {
      // Ignore transient IPC error
    }
  };

  const handleProtectBrowserTab = async (app: DetectedApp) => {
    const keyword = extractTabKeyword(app.windowTitle);
    if (!keyword) return;
    snapshotEpochRef.current += 1;
    try {
      const rule = buildTabRule(keyword, "blur");
      const rules = await openscreenBridge.upsertRule(rule);
      setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
    } catch {
      // Ignore transient IPC error
    }
  };

  const handleCycleTabRuleMode = async (rule: ProtectionRule) => {
    snapshotEpochRef.current += 1;
    try {
      const order: RedactionMode[] = ["blur", "cover", "hide"];
      const next = order[(order.indexOf(rule.mode) + 1) % order.length];
      const rules = await openscreenBridge.setRuleMode(rule.id, next);
      setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
    } catch {
      // Ignore transient IPC error
    }
  };

  const handleRemoveTabRule = async (id: string) => {
    snapshotEpochRef.current += 1;
    try {
      const rules = await openscreenBridge.toggleRule(id);
      setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
    } catch {
      // Ignore transient IPC error
    }
  };

  const handleFocusSafeScreen = async () => {
    snapshotEpochRef.current += 1;
    try {
      const open = await openscreenBridge.openSafeScreen();
      setSnapshot((prev) =>
        prev ? { ...prev, safeScreenOpen: open, safeScreenMinimized: false } : prev
      );
    } catch {
      // Ignore transient IPC error
    }
  };

  const handleToggleAlwaysOnTop = async () => {
    if (!snapshot) return;
    snapshotEpochRef.current += 1;
    try {
      const applied = await openscreenBridge.setAlwaysOnTop(!snapshot.alwaysOnTop);
      setSnapshot((prev) => (prev ? { ...prev, alwaysOnTop: applied } : prev));
    } catch {
      // Ignore transient IPC error
    }
  };

  const handleMinimize = async () => {
    try {
      await openscreenBridge.minimizeMainWindow();
    } catch {
      // Ignore transient IPC error
    }
  };

  const handleToggleMaximize = async () => {
    try {
      const next = await openscreenBridge.toggleMaximizeMainWindow();
      setIsMaximized(next);
    } catch {
      // Ignore transient IPC error
    }
  };

  const handleClose = async () => {
    if (isTauriRuntime()) {
      try {
        await getCurrentWindow().close();
      } catch {
        // Ignore transient IPC error
      }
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

  const effectiveLatencyMs = Math.round(snapshot.latencyMs);

  const headerMeta =
    statusTone === "blackout"
      ? "Blackout"
      : statusTone === "frozen"
        ? "Frozen"
        : !snapshot.live
          ? "Pass-through"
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
      {/* Studio Header (52px) */}
      <header
        data-tauri-drag-region
        onDoubleClick={(e) => {
          if ((e.target as HTMLElement).closest("button")) return;
          void handleToggleMaximize();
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
              title="Minimize window"
              className="flex size-7 items-center justify-center rounded-[7px] text-muted-foreground transition-colors duration-fast hover:bg-foreground/[0.06] hover:text-foreground"
            >
              <TablerIcon name="minus" size={15} />
            </button>

            <button
              type="button"
              onClick={() => void handleToggleMaximize()}
              aria-label={isMaximized ? "Restore window" : "Expand window"}
              title={isMaximized ? "Restore window" : "Expand window"}
              className="flex size-7 items-center justify-center rounded-[7px] text-muted-foreground transition-colors duration-fast hover:bg-foreground/[0.06] hover:text-foreground"
            >
              <TablerIcon name={isMaximized ? "restore" : "expand"} size={15} />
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
      <main
        className={cn(
          "grid min-h-0 flex-1 overflow-hidden",
          previewExpanded
            ? "grid-cols-1"
            : "grid-cols-[minmax(0,1.28fr)_minmax(0,1fr)] divide-x divide-border"
        )}
      >
        {/* Left Studio Pane: Large Live Monitor + 3 Spacious Control Cards */}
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
                onValueChange={(v) => setAudienceView(v === "audience")}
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
              onToggleExpand={handleTogglePreviewExpand}
            />
          </div>

          {/* 3-Up Spacious Safety Control Cards */}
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
          )}
        </section>

        {/* Right Pane: Spacious Open Applications Card List */}
        {!previewExpanded && (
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
              {/* Quiet 1-click Strategy Switch: Hide selected (Blacklist) | Show only (Allowlist) */}
              <div
                role="group"
                aria-label="Protection mode"
                className="flex items-center rounded-[7px] border border-border bg-background p-0.5"
              >
                <button
                  type="button"
                  onClick={() => void handleSetStrategy("blacklist")}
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
                  onClick={() => void handleSetStrategy("allowlist")}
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
                onClick={handleRefreshApps}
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

          {/* Active Per-Tab Browser Shield Chips (shown only when tab rules exist) */}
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
                    onClick={() => void handleCycleTabRuleMode(tr)}
                    title="Click to cycle tab mode (Blur / Cover / Hide)"
                    className="rounded-[4px] bg-card px-1.5 py-0.5 text-[10px] capitalize text-secondary-foreground hover:text-foreground"
                  >
                    {tr.mode}
                  </button>
                  <button
                    type="button"
                    onClick={() => void handleRemoveTabRule(tr.id)}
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
                const rule = findMatchingRuleForApp(app, snapshot.rules);
                const isSelected = Boolean(rule?.enabled);
                const activeMode: RedactionMode =
                  rule?.mode ??
                  lastModeByApp[appIdentityKey(app)] ??
                  "blur";
                const rawTitle = app.windowTitle?.trim() || app.processName;
                const subtitle = app.isMinimized
                  ? `Minimized · ${rawTitle}`
                  : rawTitle;
                const browser = isBrowserApp(app);
                const rowDisplayName = browser
                  ? canonicalBrowserName(app.processName.toLowerCase())
                  : app.displayName;
                const rowIconKey = browser ? "chrome" : app.iconKey;
                const tabKeyword = browser
                  ? extractTabKeyword(app.windowTitle)
                  : null;
                const tabAlreadyProtected =
                  tabKeyword !== null &&
                  tabRules.some(
                    (tr) =>
                      tr.matchTitleContains?.toLowerCase() ===
                      tabKeyword.toLowerCase()
                  );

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
                            {isAllowlist && (
                              <span
                                className={cn(
                                  "shrink-0 text-[10px]",
                                  isSelected
                                    ? "text-success-soft-foreground"
                                    : "text-muted-foreground"
                                )}
                              >
                                {isSelected ? "Visible" : "Hidden"}
                              </span>
                            )}
                          </div>
                          <div className="truncate text-[11px] text-muted-foreground">
                            {subtitle}
                          </div>
                        </div>
                      </div>

                      <div className="flex shrink-0 items-center gap-2">
                        {tabKeyword && !tabAlreadyProtected && (!isSelected || isAllowlist) && (
                          <button
                            type="button"
                            onClick={() => void handleProtectBrowserTab(app)}
                            title={`Protect only "${tabKeyword}" tab`}
                            className="rounded-[6px] border border-border bg-background px-1.5 py-0.5 text-[10px] font-medium text-secondary-foreground transition-colors duration-fast hover:bg-card hover:text-foreground"
                          >
                            + Tab
                          </button>
                        )}

                        <Switch
                          size="sm"
                          checked={isSelected}
                          onCheckedChange={(checked) =>
                            void handleToggleAppProtection(app, checked)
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
        )}
      </main>

      {/* Quiet Footer Bar (38px) */}
      <footer className="flex h-[38px] shrink-0 items-center justify-between gap-3 border-t border-border bg-background px-5 text-xs text-muted-foreground">
        <span className="truncate">{footerText}</span>
        <div className="flex shrink-0 items-center gap-1.5">
          <button
            type="button"
            onClick={() => void handleToggleHideNotifications()}
            title="Auto-hide incoming Windows toast notifications on audience screen"
            className={cn(
              "inline-flex items-center gap-1 rounded-[6px] px-2 py-1 text-[11px] transition-colors duration-fast hover:bg-foreground/[0.06]",
              snapshot.hideNotifications
                ? "text-success-soft-foreground"
                : "text-muted-foreground hover:text-foreground"
            )}
          >
            <TablerIcon name="bellOff" size={13} />
            <span>Toasts {snapshot.hideNotifications ? "Shield" : "Off"}</span>
          </button>

          <button
            type="button"
            onClick={() => void handleCycleCoverStyle()}
            title="Cycle Cover style: Black / Paused / Frosted"
            className="rounded-[6px] px-2 py-1 text-[11px] text-secondary-foreground transition-colors duration-fast hover:bg-foreground/[0.06] hover:text-foreground"
          >
            Cover: {COVER_STYLE_LABEL[snapshot.coverStyle]}
          </button>

          <button
            type="button"
            onClick={handleFocusSafeScreen}
            className="inline-flex shrink-0 items-center gap-1.5 rounded-[6px] px-2 py-1 text-xs text-secondary-foreground transition-colors duration-fast hover:bg-foreground/[0.06] hover:text-foreground"
          >
            <span>{snapshot.safeScreenOpen ? "Show mirror" : "Reopen mirror"}</span>
            <TablerIcon name="dualScreen" size={14} />
          </button>
        </div>
      </footer>
    </div>
  );
}

export default App;
