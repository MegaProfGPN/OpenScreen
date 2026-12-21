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
  isUnresolvedHost,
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

const COVER_STYLE_ORDER: CoverStyle[] = ["solid", "frosted"];

export const COVER_STYLE_LABEL: Record<CoverStyle, string> = {
  solid: "Black",
  paused: "Black",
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
  if (isUnresolvedHost(app)) return `host:${app.hwnd}`;
  const stem = proc.replace(/\.exe$/i, "");
  if (
    proc === "applicationframehost.exe" ||
    stem === "cpthost" ||
    stem === "zoom" ||
    stem === "whatsapp" ||
    stem === "discord" ||
    stem === "telegram"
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
  const hasSnapshotRef = useRef(false);
  const initialInFlightRef = useRef(true);
  const pendingFlagsRef = useRef<{
    panicBlackout?: { value: boolean; seq: number };
    captureBypassEnabled?: { value: boolean; seq: number };
    screenFrozen?: { value: boolean; seq: number };
  }>({});
  const flagSeqRef = useRef(0);
  const applySnapshotWithPendingFlags = useCallback(
    (data: EngineSnapshot, reqFlagSeq: number) => {
      const merged: EngineSnapshot = { ...data };
      const pending = pendingFlagsRef.current;
      if (pending.panicBlackout) {
        if (pending.panicBlackout.seq > reqFlagSeq) {
          merged.panicBlackout = pending.panicBlackout.value;
        } else {
          delete pending.panicBlackout;
        }
      }
      if (pending.captureBypassEnabled) {
        if (pending.captureBypassEnabled.seq > reqFlagSeq) {
          merged.captureBypassEnabled = pending.captureBypassEnabled.value;
        } else {
          delete pending.captureBypassEnabled;
        }
      }
      if (pending.screenFrozen) {
        if (pending.screenFrozen.seq > reqFlagSeq) {
          merged.screenFrozen = pending.screenFrozen.value;
        } else {
          delete pending.screenFrozen;
        }
      }
      hasSnapshotRef.current = true;
      setSnapshot(merged);
    },
    []
  );
  const pollInFlightRef = useRef(false);
  const togglingAppsRef = useRef<Set<string>>(new Set());
  const pendingActionRef = useRef<Set<string>>(new Set());
  const recordingSyncRef = useRef<Promise<void>>(Promise.resolve());
  const refreshTimeoutRef = useRef<number | undefined>(undefined);

  useEffect(() => {
    return () => {
      if (refreshTimeoutRef.current !== undefined) {
        window.clearTimeout(refreshTimeoutRef.current);
      }
    };
  }, []);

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
    const reqFlagSeq = flagSeqRef.current;
    try {
      const next = await openscreenBridge.getSnapshot();
      if (snapshotEpochRef.current === epoch) {
        applySnapshotWithPendingFlags(next, reqFlagSeq);
      }
    } catch {
      // Ignore transient IPC refresh failures
    }
  }, [applySnapshotWithPendingFlags]);

  useEffect(() => {
    let active = true;
    initialInFlightRef.current = true;
    const initialEpoch = ++snapshotEpochRef.current;
    const initialFlagSeq = flagSeqRef.current;
    openscreenBridge
      .getSnapshot()
      .then((data) => {
        if (active && snapshotEpochRef.current === initialEpoch) {
          applySnapshotWithPendingFlags(data, initialFlagSeq);
        }
      })
      .catch(() => {})
      .finally(() => {
        if (active) {
          initialInFlightRef.current = false;
        }
      });

    const unlistenPromises = [
      openscreenBridge.onPanicChanged((enabled) => {
        if (!active) return;
        const seq = ++flagSeqRef.current;
        pendingFlagsRef.current.panicBlackout = { value: enabled, seq };
        if (hasSnapshotRef.current) {
          snapshotEpochRef.current += 1;
        }
        setSnapshot((prev) =>
          prev ? { ...prev, panicBlackout: enabled } : prev
        );
      }),
      openscreenBridge.onBypassChanged((enabled) => {
        if (!active) return;
        const seq = ++flagSeqRef.current;
        pendingFlagsRef.current.captureBypassEnabled = { value: enabled, seq };
        if (hasSnapshotRef.current) {
          snapshotEpochRef.current += 1;
        }
        setSnapshot((prev) =>
          prev ? { ...prev, captureBypassEnabled: enabled } : prev
        );
      }),
      openscreenBridge.onFreezeChanged((frozen) => {
        if (!active) return;
        const seq = ++flagSeqRef.current;
        pendingFlagsRef.current.screenFrozen = { value: frozen, seq };
        if (hasSnapshotRef.current) {
          snapshotEpochRef.current += 1;
        }
        setSnapshot((prev) =>
          prev ? { ...prev, screenFrozen: frozen } : prev
        );
      }),
      openscreenBridge.onStateChanged(() => {
        if (!active) return;
        const epoch = ++snapshotEpochRef.current;
        const reqFlagSeq = flagSeqRef.current;
        openscreenBridge
          .getSnapshot()
          .then((data) => {
            if (active && snapshotEpochRef.current === epoch) {
              applySnapshotWithPendingFlags(data, reqFlagSeq);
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
  }, [applySnapshotWithPendingFlags]);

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
      if (
        document.visibilityState !== "visible" ||
        pollInFlightRef.current ||
        initialInFlightRef.current
      )
        return;
      pollInFlightRef.current = true;
      const epoch = snapshotEpochRef.current;
      const reqFlagSeq = flagSeqRef.current;
      openscreenBridge
        .getSnapshot()
        .then((next) => {
          if (active && snapshotEpochRef.current === epoch) {
            applySnapshotWithPendingFlags(next, reqFlagSeq);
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
  }, [applySnapshotWithPendingFlags]);

  useEffect(() => {
    if (!recordingFreezeKey) return;

    let cancelled = false;
    let submitting = false;
    // Serialize `setFreezeRecording(true/false)` through a promise chain so rapid toggles or
    // React StrictMode double-mounts can never deliver `false` before `true` on the IPC pool.
    const enqueueRecordingSync = (next: boolean) => {
      recordingSyncRef.current = recordingSyncRef.current
        .then(() => openscreenBridge.setFreezeRecording(next))
        .catch(() => {});
    };
    enqueueRecordingSync(true);

    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();

      if (e.repeat || submitting || cancelled) return;

      if (e.key === "Escape") {
        setRecordingFreezeKey(false);
        setFreezeError(null);
        return;
      }

      const candidate = keyboardEventToShortcut(e);
      if (!candidate) return;

      submitting = true;
      const myEpoch = ++snapshotEpochRef.current;
      openscreenBridge
        .setFreezeShortcut(candidate)
        .then((canonical) => {
          if (cancelled) return;
          if (snapshotEpochRef.current === myEpoch) {
            setSnapshot((prev) =>
              prev ? { ...prev, freezeShortcut: canonical } : prev
            );
          }
          setFreezeError(null);
          setRecordingFreezeKey(false);
        })
        .catch((err) => {
          if (cancelled) return;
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
      if (!submitting) {
        setRecordingFreezeKey(false);
      }
    };
    const onVisibilityChange = () => {
      if (document.visibilityState !== "visible" && !submitting) {
        setRecordingFreezeKey(false);
      }
    };

    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("blur", cancelRecording);
    document.addEventListener("visibilitychange", onVisibilityChange);
    return () => {
      cancelled = true;
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("blur", cancelRecording);
      document.removeEventListener("visibilitychange", onVisibilityChange);
      enqueueRecordingSync(false);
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
      const matches = findAllMatchingRulesForApp(
        app,
        snapshot.rules,
        isAllowlist
      );
      return isAllowlist
        ? matches.some((r) => Boolean(r.allowlisted))
        : matches.some((r) => r.enabled);
    }).length;
  }, [runningApps, snapshot]);

  const tabRules = useMemo(
    () =>
      (snapshot?.rules ?? []).filter((r) => r.category === "tab" && r.enabled),
    [snapshot?.rules]
  );

  const handleToggleLive = async (next: boolean) => {
    const epoch = ++snapshotEpochRef.current;
    try {
      const applied = await openscreenBridge.setLive(next);
      if (snapshotEpochRef.current === epoch) {
        if (!applied) {
          delete pendingFlagsRef.current.screenFrozen;
          flagSeqRef.current += 1;
        }
        setSnapshot((prev) =>
          prev
            ? {
                ...prev,
                live: applied,
                screenFrozen: applied ? prev.screenFrozen : false,
              }
            : prev
        );
      }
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
    const epoch = ++snapshotEpochRef.current;

    try {
      const isAllowlist = snapshot.strategy === "allowlist";
      const matchingRules = findAllMatchingRulesForApp(
        app,
        snapshot.rules,
        isAllowlist
      );
      const existing = matchingRules[0];

      if (!enabled) {
        const activeMatches = matchingRules.filter((r) =>
          isAllowlist ? Boolean(r.allowlisted) : r.enabled
        );
        if (activeMatches.length > 0) {
          const remembered = activeMatches[0].mode;
          setLastModeByApp((prev) => ({ ...prev, [key]: remembered }));
          for (const r of activeMatches) {
            const rules = await openscreenBridge.toggleRule(r.id);
            if (snapshotEpochRef.current === epoch) {
              setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
            }
          }
        }
        return;
      }

      const mode = existing?.mode ?? lastModeByApp[key] ?? "blur";
      if (existing) {
        const rules = await openscreenBridge.setRuleMode(existing.id, mode);
        if (snapshotEpochRef.current === epoch) {
          setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
        }
      } else {
        const newRule = buildRuleForDetectedApp(
          app,
          mode,
          isAllowlist
            ? { enabled: true, allowlisted: true }
            : { enabled: true, allowlisted: false }
        );
        const rules = await openscreenBridge.upsertRule(newRule);
        if (snapshotEpochRef.current === epoch) {
          setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
        }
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
    const epoch = ++snapshotEpochRef.current;
    try {
      const isAllowlist = snapshot.strategy === "allowlist";
      const existing = findMatchingRuleForApp(app, snapshot.rules, isAllowlist);
      if (existing) {
        const rules = await openscreenBridge.setRuleMode(existing.id, mode);
        if (snapshotEpochRef.current === epoch) {
          setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
        }
      } else {
        const newRule = buildRuleForDetectedApp(
          app,
          mode,
          isAllowlist
            ? { enabled: true, allowlisted: true }
            : { enabled: true, allowlisted: false }
        );
        const rules = await openscreenBridge.upsertRule(newRule);
        if (snapshotEpochRef.current === epoch) {
          setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
        }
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
      if (refreshTimeoutRef.current !== undefined) {
        window.clearTimeout(refreshTimeoutRef.current);
      }
      refreshTimeoutRef.current = window.setTimeout(() => {
        refreshTimeoutRef.current = undefined;
        setRefreshingApps(false);
      }, 200);
    }
  };

  const handleToggleFreezeEnabled = async (next: boolean) => {
    const epoch = ++snapshotEpochRef.current;
    try {
      const armed = await openscreenBridge.setFreezeEnabled(next);
      setFreezeError(null);
      if (snapshotEpochRef.current === epoch) {
        if (!armed) {
          delete pendingFlagsRef.current.screenFrozen;
          flagSeqRef.current += 1;
        }
        setSnapshot((prev) =>
          prev
            ? {
                ...prev,
                freezeEnabled: armed,
                screenFrozen: armed ? prev.screenFrozen : false,
              }
            : prev
        );
      }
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
    const epoch = ++snapshotEpochRef.current;
    try {
      const applied = await openscreenBridge.setCaptureBypass(next);
      if (snapshotEpochRef.current === epoch) {
        delete pendingFlagsRef.current.captureBypassEnabled;
        flagSeqRef.current += 1;
        setSnapshot((prev) =>
          prev ? { ...prev, captureBypassEnabled: applied } : prev
        );
      }
    } catch {
      // Ignore transient IPC error
    }
  };

  const handleTogglePanic = async (next: boolean) => {
    const epoch = ++snapshotEpochRef.current;
    try {
      const applied = await openscreenBridge.setPanicBlackout(next);
      if (snapshotEpochRef.current === epoch) {
        delete pendingFlagsRef.current.panicBlackout;
        flagSeqRef.current += 1;
        setSnapshot((prev) =>
          prev ? { ...prev, panicBlackout: applied } : prev
        );
      }
    } catch {
      // Ignore transient IPC error
    }
  };

  const handleSetStrategy = async (strategy: ProtectionStrategy) => {
    const epoch = ++snapshotEpochRef.current;
    try {
      const applied = await openscreenBridge.setStrategy(strategy);
      if (snapshotEpochRef.current === epoch) {
        setSnapshot((prev) => (prev ? { ...prev, strategy: applied } : prev));
      }
    } catch {
      // Ignore transient IPC error
    }
  };

  const handleCycleCoverStyle = async () => {
    if (!snapshot || pendingActionRef.current.has("coverStyle")) return;
    pendingActionRef.current.add("coverStyle");
    const epoch = ++snapshotEpochRef.current;
    try {
      const normalizedCurrent: CoverStyle =
        snapshot.coverStyle === "paused" ? "solid" : snapshot.coverStyle;
      const idx = COVER_STYLE_ORDER.indexOf(normalizedCurrent);
      const next = COVER_STYLE_ORDER[(idx + 1) % COVER_STYLE_ORDER.length];
      const applied = await openscreenBridge.setCoverStyle(next);
      if (snapshotEpochRef.current === epoch) {
        setSnapshot((prev) => (prev ? { ...prev, coverStyle: applied } : prev));
      }
    } catch {
      // Ignore transient IPC error
    } finally {
      pendingActionRef.current.delete("coverStyle");
    }
  };

  const handleToggleHideNotifications = async () => {
    if (!snapshot || pendingActionRef.current.has("hideNotifications")) return;
    pendingActionRef.current.add("hideNotifications");
    const epoch = ++snapshotEpochRef.current;
    try {
      const applied = await openscreenBridge.setHideNotifications(
        !snapshot.hideNotifications
      );
      if (snapshotEpochRef.current === epoch) {
        setSnapshot((prev) =>
          prev ? { ...prev, hideNotifications: applied } : prev
        );
      }
    } catch {
      // Ignore transient IPC error
    } finally {
      pendingActionRef.current.delete("hideNotifications");
    }
  };

  const handleProtectBrowserTab = async (app: DetectedApp) => {
    const keyword = extractTabKeyword(app.windowTitle);
    if (!keyword) return;
    const actionKey = `tab:${keyword.toLowerCase()}`;
    if (pendingActionRef.current.has(actionKey)) return;
    pendingActionRef.current.add(actionKey);
    const epoch = ++snapshotEpochRef.current;
    try {
      const rule = buildTabRule(keyword, "blur");
      const rules = await openscreenBridge.upsertRule(rule);
      if (snapshotEpochRef.current === epoch) {
        setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
      }
    } catch {
      // Ignore transient IPC error
    } finally {
      pendingActionRef.current.delete(actionKey);
    }
  };

  const handleCycleTabRuleMode = async (rule: ProtectionRule) => {
    const actionKey = `tabMode:${rule.id}`;
    if (pendingActionRef.current.has(actionKey)) return;
    pendingActionRef.current.add(actionKey);
    const epoch = ++snapshotEpochRef.current;
    try {
      const order: RedactionMode[] = ["blur", "cover", "hide"];
      const next = order[(order.indexOf(rule.mode) + 1) % order.length];
      const rules = await openscreenBridge.setRuleMode(rule.id, next);
      if (snapshotEpochRef.current === epoch) {
        setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
      }
    } catch {
      // Ignore transient IPC error
    } finally {
      pendingActionRef.current.delete(actionKey);
    }
  };

  const handleRemoveTabRule = async (id: string) => {
    const epoch = ++snapshotEpochRef.current;
    try {
      const rules = await openscreenBridge.toggleRule(id);
      if (snapshotEpochRef.current === epoch) {
        setSnapshot((prev) => (prev ? { ...prev, rules } : prev));
      }
    } catch {
      // Ignore transient IPC error
    }
  };

  const handleFocusSafeScreen = async () => {
    const epoch = ++snapshotEpochRef.current;
    try {
      const open = await openscreenBridge.openSafeScreen();
      if (snapshotEpochRef.current === epoch) {
        setSnapshot((prev) =>
          prev
            ? { ...prev, safeScreenOpen: open, safeScreenMinimized: false }
            : prev
        );
      }
    } catch {
      // Ignore transient IPC error
    }
  };

  const handleToggleAlwaysOnTop = async () => {
    if (!snapshot || pendingActionRef.current.has("alwaysOnTop")) return;
    pendingActionRef.current.add("alwaysOnTop");
    const epoch = ++snapshotEpochRef.current;
    try {
      const applied = await openscreenBridge.setAlwaysOnTop(
        !snapshot.alwaysOnTop
      );
      if (snapshotEpochRef.current === epoch) {
        setSnapshot((prev) => (prev ? { ...prev, alwaysOnTop: applied } : prev));
      }
    } catch {
      // Ignore transient IPC error
    } finally {
      pendingActionRef.current.delete("alwaysOnTop");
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
