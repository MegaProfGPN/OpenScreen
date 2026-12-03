import { useEffect, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { DetectedAppsDrawer } from "@/components/DetectedAppsDrawer";
import { PipMiniMonitor } from "@/components/PipMiniMonitor";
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
  cleanBrowserTabTitle,
  findMatchingRuleForApp,
  isBrowserProcess,
  isTauriRuntime,
  keyboardEventToShortcut,
  openscreenBridge,
} from "@/lib/openscreen-bridge";
import { cn } from "@/lib/utils";
import type {
  DetectedApp,
  EngineSnapshot,
  PreviewFrame,
  ProtectionRule,
  RedactionMode,
  ShareMode,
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

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => window.setTimeout(resolve, ms));
}

function shortcutKeysList(shortcut: string): string[] {
  return shortcut
    .split("+")
    .map((part) => part.trim())
    .filter(Boolean);
}

function FlyoutApp() {
  const [snapshot, setSnapshot] = useState<EngineSnapshot | null>(null);
  const [audienceView, setAudienceView] = useState(true);
  const [liveFrame, setLiveFrame] = useState<PreviewFrame | null>(null);
  const [refreshingApps, setRefreshingApps] = useState(false);
  const [mcpCopied, setMcpCopied] = useState(false);
  const [recordingFreezeKey, setRecordingFreezeKey] = useState(false);
  const [shortcutError, setShortcutError] = useState<string | null>(null);
  const [discordMenuOpen, setDiscordMenuOpen] = useState(false);
  const discordMenuRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!discordMenuOpen) return;
    const onPointerDown = (e: MouseEvent) => {
      if (
        discordMenuRef.current &&
        !discordMenuRef.current.contains(e.target as Node)
      ) {
        setDiscordMenuOpen(false);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setDiscordMenuOpen(false);
      }
    };
    window.addEventListener("mousedown", onPointerDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("mousedown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [discordMenuOpen]);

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

  // Listen to global shortcuts and live MCP/window state updates.
  // Browser `keydown` fallback is ONLY attached outside Tauri so shortcuts never double-fire.
  useEffect(() => {
    let cleanupPanic = () => {};
    let cleanupBypass = () => {};
    let cleanupFreeze = () => {};
    let cleanupState = () => {};

    openscreenBridge
      .onPanicChanged((enabled) => {
        setSnapshot((prev) => (prev ? { ...prev, panicBlackout: enabled } : prev));
      })
      .then((unlisten) => {
        cleanupPanic = unlisten;
      });

    openscreenBridge
      .onBypassChanged((enabled) => {
        setSnapshot((prev) =>
          prev ? { ...prev, captureBypassEnabled: enabled } : prev
        );
      })
      .then((unlisten) => {
        cleanupBypass = unlisten;
      });

    openscreenBridge
      .onFreezeChanged((frozen) => {
        setSnapshot((prev) => (prev ? { ...prev, screenFrozen: frozen } : prev));
      })
      .then((unlisten) => {
        cleanupFreeze = unlisten;
      });

    openscreenBridge
      .onStateChanged(() => {
        void openscreenBridge.getSnapshot().then((data) => setSnapshot(data));
      })
      .then((unlisten) => {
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

    if (!isTauriRuntime()) {
      window.addEventListener("keydown", onKeyDown);
    }

    return () => {
      cleanupPanic();
      cleanupBypass();
      cleanupFreeze();
      cleanupState();
      if (!isTauriRuntime()) {
        window.removeEventListener("keydown", onKeyDown);
      }
    };
  }, []);

  // Interactive custom keybind recorder for Freeze Safe Screen + Cursor
  useEffect(() => {
    if (!recordingFreezeKey) return;

    void openscreenBridge.setFreezeRecording(true);

    const handleRecordKey = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();

      if (e.key === "Escape") {
        setRecordingFreezeKey(false);
        setShortcutError(null);
        return;
      }

      const candidate = keyboardEventToShortcut(e);
      if (!candidate) {
        return;
      }

      void openscreenBridge
        .setFreezeShortcut(candidate)
        .then((canonical) => {
          setSnapshot((prev) =>
            prev ? { ...prev, freezeShortcut: canonical } : prev
          );
          setShortcutError(null);
          setRecordingFreezeKey(false);
        })
        .catch((err: unknown) => {
          const msg =
            typeof err === "string"
              ? err
              : err instanceof Error
                ? err.message
                : "Could not register that keybind";
          setShortcutError(msg);
        });
    };

    const handleBlur = () => {
      setRecordingFreezeKey(false);
    };

    window.addEventListener("keydown", handleRecordKey, true);
    window.addEventListener("blur", handleBlur);
    return () => {
      window.removeEventListener("keydown", handleRecordKey, true);
      window.removeEventListener("blur", handleBlur);
      void openscreenBridge.setFreezeRecording(false);
    };
  }, [recordingFreezeKey]);

  // Sequential non-overlapping native PIP capture & detected-app refresh loop
  useEffect(() => {
    if (!isTauriRuntime()) return;
    let mounted = true;

    async function captureLoop() {
      while (mounted) {
        try {
          const frame = await openscreenBridge.captureSafeFrame(audienceView, 640);
          if (mounted && frame) {
            setLiveFrame(frame);
            setSnapshot((prev) =>
              prev ? { ...prev, ocrLatencyMs: frame.latencyMs } : prev
            );
          }
        } catch {
          // Ignore transient capture errors
        }
        await sleep(220);
      }
    }

    async function appsLoop() {
      while (mounted) {
        await sleep(2500);
        if (!mounted) break;
        try {
          const snap = await openscreenBridge.getSnapshot();
          if (mounted) {
            setSnapshot(snap);
          }
        } catch {
          // Ignore transient polling errors
        }
      }
    }

    void captureLoop();
    void appsLoop();

    return () => {
      mounted = false;
    };
  }, [audienceView]);

  const handleToggleLive = async () => {
    if (!snapshot) return;
    const next = await openscreenBridge.setLive(!snapshot.live);
    setSnapshot((prev) =>
      prev ? { ...prev, live: next, fps: next ? prev.fps || 10 : 0 } : prev
    );
  };

  const handleToggleBypass = async (enabled: boolean) => {
    const applied = await openscreenBridge.setCaptureBypass(enabled);
    setSnapshot((prev) =>
      prev ? { ...prev, captureBypassEnabled: applied } : prev
    );
  };

  const handleChangeShareMode = async (mode: ShareMode) => {
    const applied = await openscreenBridge.setShareMode(mode);
    setSnapshot((prev) =>
      prev
        ? {
            ...prev,
            shareMode: applied,
            safeScreenOpen:
              applied === "entire_screen" ? false : prev.safeScreenOpen,
            safeScreenMinimized:
              applied === "entire_screen" ? false : prev.safeScreenMinimized,
          }
        : prev
    );
  };

  const handleToggleFreezeEnabled = async (enabled: boolean) => {
    try {
      const applied = await openscreenBridge.setFreezeEnabled(enabled);
      setShortcutError(null);
      setSnapshot((prev) =>
        prev
          ? {
              ...prev,
              freezeEnabled: applied,
              screenFrozen: applied ? prev.screenFrozen : false,
            }
          : prev
      );
    } catch (err: unknown) {
      const msg =
        typeof err === "string"
          ? err
          : err instanceof Error
            ? err.message
            : "Could not activate Freeze keybind";
      setShortcutError(msg);
    }
  };

  const handleToggleAlwaysOnTop = async () => {
    if (!snapshot) return;
    const next = await openscreenBridge.setAlwaysOnTop(!snapshot.alwaysOnTop);
    setSnapshot((prev) => (prev ? { ...prev, alwaysOnTop: next } : prev));
  };

  const handleMinimizeApp = async () => {
    await openscreenBridge.minimizeMainWindow();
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

    const browser = isBrowserProcess(app.processName);
    const tabTitle = cleanBrowserTabTitle(app.windowTitle);
    const procStem = app.processName.replace(/\.exe$/i, "");

    const rawSlug = (browser && tabTitle ? tabTitle : procStem)
      .toLowerCase()
      .replace(/[^a-z0-9]+/g, "-")
      .replace(/^-+|-+$/g, "")
      .slice(0, 32);

    const newRule: ProtectionRule =
      browser && tabTitle
        ? {
            id: `tab-${rawSlug || app.hwnd}`,
            name: tabTitle.slice(0, 36),
            shortName: tabTitle.slice(0, 20),
            sourceLabel: `${app.displayName} tab`,
            matchProcess: procStem,
            matchTitleContains: tabTitle,
            category: "tab",
            iconKey: app.iconKey,
            enabled: true,
            mode,
            pinned: false,
          }
        : {
            id: `app-${rawSlug || app.pid}`,
            name: app.displayName,
            shortName: app.displayName,
            sourceLabel: app.processName,
            matchProcess: procStem,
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
    if (snapshot.safeScreenOpen && !snapshot.safeScreenMinimized) {
      const open = await openscreenBridge.closeSafeScreen();
      setSnapshot((prev) =>
        prev ? { ...prev, safeScreenOpen: open, safeScreenMinimized: false } : prev
      );
    } else {
      const open = await openscreenBridge.openSafeScreen();
      setSnapshot((prev) =>
        prev ? { ...prev, safeScreenOpen: open, safeScreenMinimized: false } : prev
      );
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
  const displayFps = Math.max(1, Math.round(snapshot.fps));
  const freezeKeyChips = shortcutKeysList(snapshot.freezeShortcut || "Ctrl+Shift+F");

  return (
    <div
      className={cn(
        "min-h-screen w-full bg-canvas text-foreground flex items-center justify-center",
        !nativeMode && "p-4 sm:p-6"
      )}
    >
      {/* C05 PIP Mini-Monitor Flyout Shell (~448px) */}
      <div
        className={cn(
          "w-full bg-background text-foreground flex flex-col overflow-hidden",
          nativeMode
            ? "min-h-screen"
            : "max-w-[448px] rounded-[18px] shadow-floating border border-foreground/10"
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

          <div className="flex items-center gap-1">
            <button
              type="button"
              onClick={handleToggleLive}
              className="mr-1 focus-visible:outline-none"
              title="Toggle privacy engine"
            >
              <Badge
                tone={snapshot.live ? "success" : "neutral"}
                variant="soft"
                size="sm"
                radius="md"
                dot
              >
                <span className="tabular-nums">
                  {snapshot.live ? `Live · ${displayFps} fps` : "Standby"}
                </span>
              </Badge>
            </button>

            <Button
              variant="ghost"
              size="icon-sm"
              radius="sm"
              aria-label={
                snapshot.alwaysOnTop ? "Unpin always on top" : "Pin always on top"
              }
              title={snapshot.alwaysOnTop ? "Pinned on top" : "Pin on top"}
              onClick={handleToggleAlwaysOnTop}
              className={cn(
                "size-7",
                snapshot.alwaysOnTop ? "text-foreground" : "text-muted-foreground"
              )}
            >
              <TablerIcon name={snapshot.alwaysOnTop ? "pin" : "pinOff"} size={14} />
            </Button>

            {nativeMode && (
              <>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  radius="sm"
                  aria-label="Minimize OpenScreen"
                  onClick={handleMinimizeApp}
                  className="size-7 text-muted-foreground"
                >
                  <TablerIcon name="minus" size={14} />
                </Button>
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
              </>
            )}
          </div>
        </header>

        {/* Scrollable Flyout Body */}
        <main className="flex-1 space-y-3 p-3.5 overflow-y-auto">
          {/* Bypass Share Screen & Record + Freeze Controls */}
          <div className="divide-y divide-foreground/10 overflow-hidden rounded-[12px] bg-surface shadow-raised">
            <div className="flex items-center justify-between gap-2.5 px-3 py-2.5">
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
                    <Kbd variant="soft" size="sm" keys={["Ctrl", "Shift", "B"]} />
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

            {/* Freeze Safe Screen + Cursor with Armed Master Switch & Custom Keybind Recorder */}
            <div className="px-3 py-2.5 space-y-2">
              <div className="flex items-center justify-between gap-2.5">
                <div className="flex min-w-0 items-center gap-2.5">
                  <span
                    className={cn(
                      "flex size-8 shrink-0 items-center justify-center rounded-[8px] transition-colors duration-fast",
                      snapshot.screenFrozen
                        ? "bg-brand-soft text-brand-soft-foreground"
                        : snapshot.freezeEnabled
                          ? "bg-success-soft text-success-soft-foreground"
                          : "bg-foreground/5 text-muted-foreground"
                    )}
                  >
                    <TablerIcon name="snowflake" size={16} />
                  </span>
                  <div className="min-w-0">
                    <div className="flex items-center gap-1.5">
                      <span className="truncate text-xs font-medium text-foreground leading-tight">
                        Freeze Safe Screen &amp; cursor
                      </span>
                      <Badge
                        tone={
                          snapshot.screenFrozen
                            ? "brand"
                            : snapshot.freezeEnabled
                              ? "success"
                              : "neutral"
                        }
                        variant="soft"
                        size="sm"
                        radius="sm"
                      >
                        {snapshot.screenFrozen
                          ? "FROZEN"
                          : snapshot.freezeEnabled
                            ? "ARMED"
                            : "OFF"}
                      </Badge>
                    </div>
                    <p className="mt-0.5 truncate text-[11px] text-muted-foreground leading-tight">
                      {snapshot.screenFrozen
                        ? `Frozen · live clock · Press ${snapshot.freezeShortcut} to resume`
                        : snapshot.freezeEnabled
                          ? `Keybind ready · Press ${snapshot.freezeShortcut} to freeze`
                          : "Turn ON to arm custom Freeze keybind"}
                    </p>
                  </div>
                </div>
                <Switch
                  aria-label="Arm Freeze Safe Screen and cursor keybind"
                  size="md"
                  tone="brand"
                  checked={snapshot.freezeEnabled}
                  onCheckedChange={handleToggleFreezeEnabled}
                />
              </div>

              <div className="flex items-center justify-between gap-2 pl-[42px]">
                <span className="flex items-center gap-1.5 text-[11px] text-muted-foreground">
                  <TablerIcon name="keyboard" size={13} />
                  <span>Freeze keybind</span>
                </span>

                <button
                  type="button"
                  onClick={() => {
                    setShortcutError(null);
                    setRecordingFreezeKey((prev) => !prev);
                  }}
                  title="Click and press any key combination to customize"
                  className={cn(
                    "inline-flex items-center gap-1.5 rounded-[7px] px-2 py-1 text-[11px] transition-colors duration-fast focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring",
                    recordingFreezeKey
                      ? "bg-brand-soft text-brand-soft-foreground border border-brand/30"
                      : "bg-foreground/[0.04] hover:bg-foreground/10 border border-foreground/10 text-foreground"
                  )}
                >
                  {recordingFreezeKey ? (
                    <span className="font-medium">Press keys… (Esc)</span>
                  ) : (
                    <>
                      <Kbd variant="soft" size="sm" keys={freezeKeyChips} />
                      <span className="text-[10px] text-muted-foreground">Edit</span>
                    </>
                  )}
                </button>
              </div>

              {shortcutError && (
                <p className="pl-[42px] text-[11px] text-destructive-soft-foreground">
                  {shortcutError}
                </p>
              )}
            </div>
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
              {snapshot.shareMode === "safe_screen" && (
                <Button
                  variant={snapshot.safeScreenOpen ? "soft" : "outline"}
                  tone={
                    snapshot.safeScreenMinimized
                      ? "warning"
                      : snapshot.safeScreenOpen
                        ? "success"
                        : "neutral"
                  }
                  size="sm"
                  radius="md"
                  leftIcon={<TablerIcon name="desktop" size={14} />}
                  onClick={handleToggleSafeScreen}
                  title={
                    snapshot.safeScreenMinimized
                      ? "Safe Screen is minimized — click to restore so Discord keeps updating"
                      : undefined
                  }
                >
                  {snapshot.safeScreenMinimized
                    ? "Restore Safe Screen"
                    : snapshot.safeScreenOpen
                      ? "Mirror open"
                      : "Safe Screen"}
                </Button>
              )}
            </div>

            <PipMiniMonitor
              rules={snapshot.rules}
              live={snapshot.live}
              panicBlackout={snapshot.panicBlackout}
              screenFrozen={snapshot.screenFrozen}
              audienceView={audienceView}
              liveFrame={liveFrame}
            />

            <div className="flex items-center justify-between text-[11px] text-muted-foreground px-0.5 tabular-nums">
              <span>
                {activeCount} of {snapshot.rules.length} shields active
              </span>
              <span>Frame {snapshot.ocrLatencyMs.toFixed(1)} ms · Local</span>
            </div>
          </section>

          {/* 2x2 Quick App Shield Tiles (#09 Core) */}
          <section className="grid grid-cols-2 gap-2">
            {quickTiles.map((rule) => {
              const isDiscord = rule.id === "discord";

              return (
                <div
                  key={rule.id}
                  ref={isDiscord ? discordMenuRef : undefined}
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
                    "relative flex cursor-pointer flex-col justify-between gap-2.5 rounded-[12px] p-3 text-left transition-[background-color,opacity,transform] duration-fast ease-smooth active:scale-[0.98] focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring",
                    rule.enabled
                      ? "bg-surface shadow-raised opacity-100"
                      : "bg-foreground/[0.04] border border-foreground/8 opacity-65 hover:opacity-85",
                    isDiscord && discordMenuOpen && "z-30"
                  )}
                >
                  <div className="flex items-center justify-between gap-1.5">
                    <span className="flex size-7 items-center justify-center rounded-[7px] bg-foreground/5 text-foreground">
                      <TablerIcon name={rule.iconKey} size={15} />
                    </span>
                    <div className="flex items-center gap-1">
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

                      {isDiscord && (
                        <button
                          type="button"
                          aria-label="Discord share settings"
                          aria-expanded={discordMenuOpen}
                          title="Discord settings"
                          onClick={(e) => {
                            e.stopPropagation();
                            setDiscordMenuOpen((prev) => !prev);
                          }}
                          className={cn(
                            "flex size-6 items-center justify-center rounded-[6px] transition-colors duration-fast",
                            discordMenuOpen
                              ? "bg-foreground/15 text-foreground"
                              : "text-muted-foreground hover:bg-foreground/10 hover:text-foreground"
                          )}
                        >
                          <TablerIcon name="dotsVertical" size={14} />
                        </button>
                      )}
                    </div>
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

                  {/* Discord Three-Dots Settings Popover: Entire screen vs Application */}
                  {isDiscord && discordMenuOpen && (
                    <div
                      role="menu"
                      aria-label="Discord share mode"
                      onClick={(e) => e.stopPropagation()}
                      onKeyDown={(e) => e.stopPropagation()}
                      className="absolute top-10 left-0 z-40 w-[216px] rounded-[10px] border border-foreground/12 bg-popover p-1.5 text-popover-foreground shadow-floating"
                    >
                      <div className="px-2 py-1 text-[10px] font-medium text-muted-foreground">
                        Discord settings
                      </div>
                      {(
                        [
                          {
                            value: "entire_screen" as ShareMode,
                            title: "Entire screen",
                            desc: "Share Screen 1 · Direct shield",
                          },
                          {
                            value: "safe_screen" as ShareMode,
                            title: "Application",
                            desc: "Share Safe Screen · Clear to you",
                          },
                        ] as const
                      ).map((opt) => {
                        const selected = snapshot.shareMode === opt.value;
                        return (
                          <button
                            key={opt.value}
                            type="button"
                            role="menuitemradio"
                            aria-checked={selected}
                            onClick={() => {
                              void handleChangeShareMode(opt.value);
                              setDiscordMenuOpen(false);
                            }}
                            className={cn(
                              "flex w-full items-start justify-between gap-2 rounded-[7px] px-2 py-1.5 text-left transition-colors duration-fast",
                              selected
                                ? "bg-foreground/10 text-foreground"
                                : "text-foreground/85 hover:bg-foreground/5"
                            )}
                          >
                            <div className="min-w-0">
                              <div className="text-xs font-medium leading-tight">
                                {opt.title}
                              </div>
                              <div className="mt-0.5 text-[10px] text-muted-foreground leading-tight">
                                {opt.desc}
                              </div>
                            </div>
                            <span className="mt-0.5 flex size-4 shrink-0 items-center justify-center text-brand">
                              {selected && <TablerIcon name="check" size={13} />}
                            </span>
                          </button>
                        );
                      })}
                    </div>
                  )}
                </div>
              );
            })}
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
            <Kbd variant="soft" size="md" keys={["Ctrl", "Shift", "P"]} />
          </div>
        </footer>
      </div>
    </div>
  );
}

export default function App() {
  return <FlyoutApp />;
}
