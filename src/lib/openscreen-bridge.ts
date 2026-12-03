import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  DetectedApp,
  EngineSnapshot,
  PreviewFrame,
  ProtectionRule,
  RedactionMode,
  ShareMode,
} from "@/types/openscreen";

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && Boolean(window.__TAURI_INTERNALS__);
}

const DEFAULT_RULES: ProtectionRule[] = [
  {
    id: "whatsapp",
    name: "WhatsApp",
    shortName: "WhatsApp",
    sourceLabel: "App & Web",
    matchProcess: "whatsapp",
    matchTitleContains: "whatsapp",
    matchAny: true,
    category: "app",
    iconKey: "whatsapp",
    enabled: true,
    mode: "blur",
    pinned: true,
  },
  {
    id: "youtube",
    name: "YouTube",
    shortName: "YouTube",
    sourceLabel: "Browser tab",
    matchProcess: null,
    matchTitleContains: "youtube",
    matchAny: false,
    category: "tab",
    iconKey: "youtube",
    enabled: true,
    mode: "cover",
    pinned: true,
  },
  {
    id: "discord",
    name: "Discord",
    shortName: "Discord",
    sourceLabel: "App & Web",
    matchProcess: "discord",
    matchTitleContains: "discord",
    matchAny: true,
    category: "app",
    iconKey: "discord",
    enabled: true,
    mode: "hide",
    pinned: true,
  },
  {
    id: "toasts",
    name: "Notifications",
    shortName: "Toasts",
    sourceLabel: "Windows Shell",
    matchProcess: "shellexperiencehost",
    matchTitleContains: "notification",
    matchAny: true,
    category: "system",
    iconKey: "bellOff",
    enabled: true,
    mode: "cover",
    pinned: true,
  },
  {
    id: "apikeys",
    name: "API keys & tokens",
    shortName: "API keys",
    sourceLabel: "Local OCR · Regex",
    matchProcess: null,
    matchTitleContains: null,
    category: "ocr",
    iconKey: "key",
    enabled: true,
    mode: "blur",
    pinned: false,
  },
  {
    id: "balances",
    name: "Currency balances",
    shortName: "Balances",
    sourceLabel: "Local OCR · Regex",
    matchProcess: null,
    matchTitleContains: null,
    category: "ocr",
    iconKey: "clockShield",
    enabled: false,
    mode: "blur",
    pinned: false,
  },
];

const MOCK_DETECTED_APPS: DetectedApp[] = [
  {
    hwnd: 1001,
    pid: 14820,
    processName: "WhatsApp.exe",
    displayName: "WhatsApp",
    windowTitle: "WhatsApp",
    rect: { x: 1180, y: 90, width: 680, height: 480 },
    isMinimized: false,
    iconKey: "whatsapp",
  },
  {
    hwnd: 1002,
    pid: 9312,
    processName: "chrome.exe",
    displayName: "YouTube",
    windowTitle: "Lofi Hip Hop Radio - YouTube - Google Chrome",
    rect: { x: 1180, y: 590, width: 680, height: 420 },
    isMinimized: false,
    iconKey: "youtube",
  },
  {
    hwnd: 1003,
    pid: 11204,
    processName: "Discord.exe",
    displayName: "Discord",
    windowTitle: "#team-dev - Discord",
    rect: { x: 120, y: 620, width: 520, height: 340 },
    isMinimized: false,
    iconKey: "discord",
  },
  {
    hwnd: 1004,
    pid: 6240,
    processName: "Code.exe",
    displayName: "VS Code",
    windowTitle: ".env.local - OpenScreen - Visual Studio Code",
    rect: { x: 60, y: 60, width: 1080, height: 920 },
    isMinimized: false,
    iconKey: "code",
  },
  {
    hwnd: 1005,
    pid: 18440,
    processName: "Telegram.exe",
    displayName: "Telegram",
    windowTitle: "Telegram Desktop (3 unread)",
    rect: { x: 840, y: 200, width: 460, height: 640 },
    isMinimized: false,
    iconKey: "appWindow",
  },
  {
    hwnd: 1006,
    pid: 7420,
    processName: "Spotify.exe",
    displayName: "Spotify",
    windowTitle: "Spotify Free",
    rect: { x: 220, y: 180, width: 920, height: 620 },
    isMinimized: true,
    iconKey: "appWindow",
  },
];

const mockState: EngineSnapshot = {
  live: true,
  shareMode: "safe_screen",
  panicBlackout: false,
  freezeEnabled: false,
  screenFrozen: false,
  freezeShortcut: "Ctrl+Shift+F",
  captureBypassEnabled: true,
  alwaysOnTop: true,
  safeScreenOpen: false,
  safeScreenMinimized: false,
  safeScreenRenderer: "stopped",
  fps: 12,
  ocrLatencyMs: 4.2,
  rules: DEFAULT_RULES.map((r) => ({ ...r })),
  detectedApps: MOCK_DETECTED_APPS.map((a) => ({ ...a })),
};

export const openscreenBridge = {
  async getSnapshot(): Promise<EngineSnapshot> {
    if (isTauriRuntime()) {
      return invoke<EngineSnapshot>("get_snapshot");
    }
    return {
      ...mockState,
      rules: mockState.rules.map((r) => ({ ...r })),
      detectedApps: mockState.detectedApps.map((a) => ({ ...a })),
    };
  },

  async listDetectedApps(): Promise<DetectedApp[]> {
    if (isTauriRuntime()) {
      return invoke<DetectedApp[]>("list_detected_apps");
    }
    return mockState.detectedApps.map((a) => ({ ...a }));
  },

  async setShareMode(mode: ShareMode): Promise<ShareMode> {
    if (isTauriRuntime()) {
      return invoke<ShareMode>("set_share_mode", { mode });
    }
    mockState.shareMode = mode;
    if (mode === "entire_screen") {
      mockState.safeScreenOpen = false;
    }
    return mode;
  },

  async setCaptureBypass(enabled: boolean): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>("set_capture_bypass", { enabled });
    }
    mockState.captureBypassEnabled = enabled;
    return enabled;
  },

  async setFreezeEnabled(enabled: boolean): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>("set_freeze_enabled", { enabled });
    }
    mockState.freezeEnabled = enabled;
    if (!enabled) mockState.screenFrozen = false;
    return enabled;
  },

  async setFreezeRecording(recording: boolean): Promise<void> {
    if (isTauriRuntime()) {
      await invoke("set_freeze_recording", { recording });
    }
  },

  async setScreenFreeze(frozen: boolean): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>("set_screen_freeze", { frozen });
    }
    mockState.screenFrozen = frozen;
    return frozen;
  },

  async setFreezeShortcut(shortcut: string): Promise<string> {
    if (isTauriRuntime()) {
      return invoke<string>("set_freeze_shortcut", { shortcut });
    }
    mockState.freezeShortcut = shortcut;
    return shortcut;
  },

  async setAlwaysOnTop(enabled: boolean): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>("set_always_on_top", { enabled });
    }
    mockState.alwaysOnTop = enabled;
    return enabled;
  },

  async minimizeMainWindow(): Promise<void> {
    if (isTauriRuntime()) {
      await invoke("minimize_main_window");
    }
  },

  async setLive(live: boolean): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>("set_live", { live });
    }
    mockState.live = live;
    mockState.fps = live ? 12 : 0;
    return live;
  },

  async setPanicBlackout(enabled: boolean): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>("set_panic_blackout", { enabled });
    }
    mockState.panicBlackout = enabled;
    return enabled;
  },

  async toggleRule(id: string): Promise<ProtectionRule[]> {
    if (isTauriRuntime()) {
      return invoke<ProtectionRule[]>("toggle_rule", { id });
    }
    mockState.rules = mockState.rules.map((r) =>
      r.id === id ? { ...r, enabled: !r.enabled } : r
    );
    return mockState.rules.map((r) => ({ ...r }));
  },

  async setRuleMode(id: string, mode: RedactionMode): Promise<ProtectionRule[]> {
    if (isTauriRuntime()) {
      return invoke<ProtectionRule[]>("set_rule_mode", { id, mode });
    }
    mockState.rules = mockState.rules.map((r) =>
      r.id === id ? { ...r, mode, enabled: true } : r
    );
    return mockState.rules.map((r) => ({ ...r }));
  },

  async upsertRule(rule: ProtectionRule): Promise<ProtectionRule[]> {
    if (isTauriRuntime()) {
      return invoke<ProtectionRule[]>("upsert_rule", { rule });
    }
    const idx = mockState.rules.findIndex((r) => r.id === rule.id);
    if (idx >= 0) {
      mockState.rules[idx] = { ...rule };
    } else {
      mockState.rules.push({ ...rule });
    }
    return mockState.rules.map((r) => ({ ...r }));
  },

  async captureSafeFrame(
    audienceView: boolean,
    maxWidth = 960
  ): Promise<PreviewFrame | null> {
    if (isTauriRuntime()) {
      return invoke<PreviewFrame | null>("capture_safe_frame", {
        audienceView,
        maxWidth,
      });
    }
    return null;
  },

  async openSafeScreen(): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>("open_safe_screen");
    }
    mockState.safeScreenOpen = true;
    window.open(
      `${window.location.origin}${window.location.pathname}?window=safe-screen`,
      "openscreen-safe-screen",
      "width=1024,height=640"
    );
    return true;
  },

  async closeSafeScreen(): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>("close_safe_screen");
    }
    mockState.safeScreenOpen = false;
    return false;
  },

  async onPanicChanged(cb: (enabled: boolean) => void): Promise<() => void> {
    if (isTauriRuntime()) {
      const unlisten = await listen<boolean>(
        "openscreen://panic-changed",
        (event) => cb(event.payload)
      );
      return unlisten;
    }
    return () => {};
  },

  async onBypassChanged(cb: (enabled: boolean) => void): Promise<() => void> {
    if (isTauriRuntime()) {
      const unlisten = await listen<boolean>(
        "openscreen://bypass-changed",
        (event) => cb(event.payload)
      );
      return unlisten;
    }
    return () => {};
  },

  async onFreezeChanged(cb: (frozen: boolean) => void): Promise<() => void> {
    if (isTauriRuntime()) {
      const unlisten = await listen<boolean>(
        "openscreen://freeze-changed",
        (event) => cb(event.payload)
      );
      return unlisten;
    }
    return () => {};
  },

  async getMcpConfigJson(): Promise<string> {
    if (isTauriRuntime()) {
      return invoke<string>("get_mcp_config_json");
    }
    return JSON.stringify(
      {
        mcpServers: {
          openscreen: {
            command: "C:/Program Files/OpenScreen/openscreen.exe",
            args: ["--mcp"],
          },
        },
      },
      null,
      2
    );
  },

  async onStateChanged(cb: () => void): Promise<() => void> {
    if (isTauriRuntime()) {
      const unlisten = await listen("openscreen://state-changed", () => cb());
      return unlisten;
    }
    return () => {};
  },
};

export function isBrowserProcess(processName: string): boolean {
  const lower = processName.toLowerCase();
  return (
    lower.includes("chrome") ||
    lower.includes("msedge") ||
    lower.includes("brave") ||
    lower.includes("firefox") ||
    lower.includes("opera") ||
    lower.includes("vivaldi") ||
    lower.includes("arc")
  );
}

export function cleanBrowserTabTitle(windowTitle: string): string {
  return windowTitle
    .replace(
      /\s*[-—]\s*(Google Chrome|Microsoft\u200B?\s*Edge|Brave|Mozilla Firefox|Opera|Vivaldi|Arc).*$/i,
      ""
    )
    .trim();
}

export function findMatchingRuleForApp(
  app: DetectedApp,
  rules: ProtectionRule[]
): ProtectionRule | undefined {
  const procLower = app.processName.toLowerCase();
  const titleLower = app.windowTitle.toLowerCase();

  const candidates = rules.filter((r) => {
    if (r.category === "ocr") return false;
    const pMatch = r.matchProcess
      ? procLower.includes(r.matchProcess.toLowerCase())
      : null;
    const tMatch = r.matchTitleContains
      ? titleLower.includes(r.matchTitleContains.toLowerCase())
      : null;
    if (pMatch !== null && tMatch !== null) {
      return r.matchAny ? pMatch || tMatch : pMatch && tMatch;
    }
    if (pMatch !== null) return pMatch;
    if (tMatch !== null) return tMatch;
    return false;
  });

  // Prefer enabled rules and specific (process+title or title) rules over broad process-only rules
  candidates.sort((a, b) => {
    const score = (r: ProtectionRule) =>
      (r.enabled ? 10 : 0) +
      (r.matchProcess && r.matchTitleContains ? 4 : r.matchTitleContains ? 3 : 1);
    return score(b) - score(a);
  });

  return candidates[0];
}

const MODIFIER_ONLY_KEYS = new Set(["Control", "Shift", "Alt", "Meta", "OS"]);

/**
 * Converts a live browser/WebView `KeyboardEvent` into a canonical shortcut string
 * accepted by `set_freeze_shortcut` (e.g. `"Ctrl+Shift+F"`, `"Alt+F9"`, `"F8"`, `"Numpad0"`).
 * Returns `null` if only a modifier key was pressed.
 */
export function keyboardEventToShortcut(e: KeyboardEvent): string | null {
  if (MODIFIER_ONLY_KEYS.has(e.key)) {
    return null;
  }

  let mainKey = "";
  if (e.code.startsWith("Key") && e.code.length === 4) {
    mainKey = e.code.slice(3).toUpperCase();
  } else if (e.code.startsWith("Digit") && e.code.length === 6) {
    mainKey = e.code.slice(5);
  } else if (/^F([1-9]|1[0-2])$/.test(e.code)) {
    mainKey = e.code;
  } else if (e.code.startsWith("Numpad")) {
    mainKey = e.code;
  } else {
    const codeMap: Record<string, string> = {
      Space: "Space",
      Tab: "Tab",
      Enter: "Enter",
      Backquote: "Backquote",
      Minus: "Minus",
      Equal: "Equal",
      BracketLeft: "BracketLeft",
      BracketRight: "BracketRight",
      Backslash: "Backslash",
      Semicolon: "Semicolon",
      Quote: "Quote",
      Comma: "Comma",
      Period: "Period",
      Slash: "Slash",
      Insert: "Insert",
      Delete: "Delete",
      Home: "Home",
      End: "End",
      PageUp: "PageUp",
      PageDown: "PageDown",
      Pause: "Pause",
      ScrollLock: "ScrollLock",
      ArrowUp: "Up",
      ArrowDown: "Down",
      ArrowLeft: "Left",
      ArrowRight: "Right",
    };
    mainKey = codeMap[e.code] ?? "";
  }

  if (!mainKey) {
    return null;
  }

  const parts: string[] = [];
  if (e.ctrlKey) parts.push("Ctrl");
  if (e.altKey) parts.push("Alt");
  if (e.shiftKey) parts.push("Shift");
  if (e.metaKey) parts.push("Super");
  parts.push(mainKey);

  return parts.join("+");
}
