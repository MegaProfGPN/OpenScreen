import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  buildRuleForDetectedApp,
  buildTabRule,
  extractTabKeyword,
  findAllMatchingRulesForApp,
  findMatchingRuleForApp,
  isBrowserApp,
  isTauriRuntime,
  keyboardEventToShortcut,
  openscreenBridge,
} from "@/lib/openscreen-bridge";
import type {
  CoverStyle,
  DetectedApp,
  EngineSnapshot,
  ProtectionRule,
  ProtectionStrategy,
  RedactionMode,
} from "@/types/openscreen";

const COVER_STYLE_ORDER: CoverStyle[] = ["solid", "paused", "frosted"];

export const COVER_STYLE_LABEL: Record<CoverStyle, string> = {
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

export function shortcutKeysList(shortcut: string): string[] {
  const normalized = shortcut.replace(/Numpad\+/gi, "NumpadAdd");
  return normalized
    .split("+")
    .map((part) => part.trim())
    .filter(Boolean)
    .map((part) => SHORTCUT_KEY_DISPLAY[part] ?? part);
}

export function appIdentityKey(app: DetectedApp): string {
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

export function useOpenScreenState() {
  const [snapshot, setSnapshot] = useState<EngineSnapshot | null>(null);
  const [audienceView, setAudienceView] = useState(true);
  const [refreshingApps, setRefreshingApps] = useState(false);
  const [recordingFreezeKey, setRecordingFreezeKey] = useState(false);
  const [freezeError, setFreezeError] = useState<string | null>(null);
  const [isMaximized, setIsMaximized] = useState(false);
  const [previewExpanded, setPreviewExpanded] = useState(false);
  const [lastModeByApp, setLastModeByApp] = useState<
    Record<string, RedactionMode>
  >({});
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

  useEffect(() => {
    let active = true;
    const id = window.setInterval(() => {
      if (document.visibilityState !== "visible" || pollInFlightRef.current)
        return;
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
    const isAllowlist = snapshot.strategy === "allowlist";
    return runningApps.filter((app) => {
      const rule = findMatchingRuleForApp(app, snapshot.rules);
      return isAllowlist ? Boolean(rule?.allowlisted) : Boolean(rule?.enabled);
    }).length;
  }, [runningApps, snapshot]);

  const tabRules = useMemo(
    () =>
      (snapshot?.rules ?? []).filter((r) => r.category === "tab" && r.enabled),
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

  const handleToggleAppProtection = async (
    app: DetectedApp,
    enabled: boolean
  ) => {
    if (!snapshot) return;
    const key = appIdentityKey(app);
    if (togglingAppsRef.current.has(key)) return;
    togglingAppsRef.current.add(key);
    snapshotEpochRef.current += 1;

    try {
      const isAllowlist = snapshot.strategy === "allowlist";
      const matchingRules = findAllMatchingRulesForApp(app, snapshot.rules);
      const existing = matchingRules[0];

      if (!enabled) {
        const activeMatches = matchingRules.filter((r) =>
          isAllowlist ? Boolean(r.allowlisted) : r.enabled
        );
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
        const newRule = buildRuleForDetectedApp(
          app,
          mode,
          isAllowlist
            ? { enabled: false, allowlisted: true }
            : { enabled: true, allowlisted: false }
        );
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
      setSnapshot((prev) =>
        prev ? { ...prev, panicBlackout: applied } : prev
      );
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
        prev
          ? { ...prev, safeScreenOpen: open, safeScreenMinimized: false }
          : prev
      );
    } catch {
      // Ignore transient IPC error
    }
  };

  const handleToggleAlwaysOnTop = async () => {
    if (!snapshot) return;
    snapshotEpochRef.current += 1;
    try {
      const applied = await openscreenBridge.setAlwaysOnTop(
        !snapshot.alwaysOnTop
      );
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

  return {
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
  };
}
