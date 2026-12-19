import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import type {
  CoverStyle,
  DetectedApp,
  EngineSnapshot,
  PreviewFrame,
  ProtectionRule,
  ProtectionStrategy,
  RedactionMode,
} from "@/types/openscreen";

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && Boolean(window.__TAURI_INTERNALS__);
}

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
    pid: 11204,
    processName: "Discord.exe",
    displayName: "Discord",
    windowTitle: "#team-dev - Discord",
    rect: { x: 120, y: 620, width: 520, height: 340 },
    isMinimized: false,
    iconKey: "discord",
  },
  {
    hwnd: 1003,
    pid: 9312,
    processName: "chrome.exe",
    displayName: "Chrome",
    windowTitle: "Lofi Hip Hop Radio - YouTube - Google Chrome",
    rect: { x: 1180, y: 590, width: 680, height: 420 },
    isMinimized: false,
    iconKey: "chrome",
  },
  {
    hwnd: 1004,
    pid: 6240,
    processName: "Code.exe",
    displayName: "VS Code",
    windowTitle: "App.tsx - OpenScreen - Visual Studio Code",
    rect: { x: 60, y: 60, width: 1080, height: 920 },
    isMinimized: false,
    iconKey: "code",
  },
];

const mockState: EngineSnapshot = {
  live: true,
  panicBlackout: false,
  freezeEnabled: false,
  screenFrozen: false,
  freezeShortcut: "Ctrl+Shift+F",
  captureBypassEnabled: true,
  alwaysOnTop: true,
  strategy: "blacklist",
  coverStyle: "solid",
  hideNotifications: true,
  safeScreenOpen: true,
  safeScreenMinimized: false,
  safeScreenRenderer: "d3d11-flip-hw",
  fps: 16,
  latencyMs: 14.2,
  rules: [],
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

  async toggleMaximizeMainWindow(): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>("toggle_maximize_main_window");
    }
    return false;
  },

  async isMainWindowMaximized(): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>("is_main_window_maximized");
    }
    return false;
  },

  async setLive(live: boolean): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>("set_live", { live });
    }
    mockState.live = live;
    mockState.fps = live ? 16 : 0;
    if (!live) {
      mockState.screenFrozen = false;
    }
    return live;
  },

  async setPanicBlackout(enabled: boolean): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>("set_panic_blackout", { enabled });
    }
    mockState.panicBlackout = enabled;
    return enabled;
  },

  async setStrategy(strategy: ProtectionStrategy): Promise<ProtectionStrategy> {
    if (isTauriRuntime()) {
      return invoke<ProtectionStrategy>("set_strategy", { strategy });
    }
    mockState.strategy = strategy;
    return strategy;
  },

  async setCoverStyle(style: CoverStyle): Promise<CoverStyle> {
    if (isTauriRuntime()) {
      return invoke<CoverStyle>("set_cover_style", { style });
    }
    mockState.coverStyle = style;
    return style;
  },

  async setHideNotifications(enabled: boolean): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>("set_hide_notifications", { enabled });
    }
    mockState.hideNotifications = enabled;
    return enabled;
  },

  async toggleRule(id: string): Promise<ProtectionRule[]> {
    if (isTauriRuntime()) {
      return invoke<ProtectionRule[]>("toggle_rule", { id });
    }
    mockState.rules = mockState.rules.flatMap((r) => {
      if (r.id !== id) return [r];
      if (mockState.strategy === "allowlist" && r.category === "app") {
        return [{ ...r, allowlisted: !r.allowlisted }];
      }
      const nextEnabled = !r.enabled;
      if (!nextEnabled && r.category === "tab") return [];
      return [{ ...r, enabled: nextEnabled }];
    });
    return mockState.rules.map((r) => ({ ...r }));
  },

  async setRuleMode(id: string, mode: RedactionMode): Promise<ProtectionRule[]> {
    if (isTauriRuntime()) {
      return invoke<ProtectionRule[]>("set_rule_mode", { id, mode });
    }
    mockState.rules = mockState.rules.map((r) => {
      if (r.id !== id) return r;
      if (mockState.strategy === "allowlist" && r.category === "app") {
        return { ...r, mode, allowlisted: true };
      }
      return { ...r, mode, enabled: true };
    });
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

  async captureSafeFrameBinary(
    audienceView: boolean,
    maxWidth = 640,
    lastSeq = 0
  ): Promise<
    | { unchanged: true }
    | {
        unchanged: false;
        maskedRegions: number;
        latencyMs: number;
        seq: number;
        jpeg: Uint8Array<ArrayBuffer>;
      }
    | null
  > {
    if (!isTauriRuntime()) return null;
    const raw = await invoke<ArrayBuffer | ArrayBufferView | number[]>(
      "capture_safe_frame_binary",
      {
        audienceView,
        maxWidth,
        lastSeq: lastSeq > 0 ? lastSeq : null,
      }
    );
    if (!raw) return null;
    const bytes: Uint8Array<ArrayBuffer> | null =
      raw instanceof ArrayBuffer
        ? new Uint8Array(raw)
        : ArrayBuffer.isView(raw)
          ? new Uint8Array(raw.buffer as ArrayBuffer, raw.byteOffset, raw.byteLength)
          : Array.isArray(raw)
            ? new Uint8Array(raw)
            : null;
    if (!bytes) return null;
    if (bytes.byteLength === 0) return { unchanged: true };
    if (bytes.byteLength <= 12) return null;
    const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
    const maskedRegions = view.getUint32(0, true);
    const latencyMs = view.getUint32(4, true) / 10;
    const seq = view.getUint32(8, true);
    const jpeg = bytes.subarray(12);
    return { unchanged: false, maskedRegions, latencyMs, seq, jpeg };
  },

  async openSafeScreen(): Promise<boolean> {
    if (isTauriRuntime()) {
      return invoke<boolean>("open_safe_screen");
    }
    mockState.safeScreenOpen = true;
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
      return listen<boolean>("openscreen://panic-changed", (e) => cb(e.payload));
    }
    return () => {};
  },

  async onBypassChanged(cb: (enabled: boolean) => void): Promise<() => void> {
    if (isTauriRuntime()) {
      return listen<boolean>("openscreen://bypass-changed", (e) => cb(e.payload));
    }
    return () => {};
  },

  async onFreezeChanged(cb: (frozen: boolean) => void): Promise<() => void> {
    if (isTauriRuntime()) {
      return listen<boolean>("openscreen://freeze-changed", (e) => cb(e.payload));
    }
    return () => {};
  },

  async onStateChanged(cb: () => void): Promise<() => void> {
    if (isTauriRuntime()) {
      return listen("openscreen://state-changed", () => cb());
    }
    return () => {};
  },
};

function fnv1a32(input: string): string {
  let hash = 0x811c9dc5;
  const bytes = new TextEncoder().encode(input);
  for (const b of bytes) {
    hash ^= b;
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0");
}

function slugifyId(input: string): string {
  const trimmed = input.trim();
  const slug = trimmed
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, "-")
    .replace(/^-+|-+$/g, "");
  return slug || `u-${fnv1a32(trimmed)}`;
}

function processMatchesKeyword(procLower: string, kwLower: string): boolean {
  const stripSuffixes = (s: string) =>
    s
      .trim()
      .replace(/\.exe$/i, "")
      .replace(/\.root$/i, "");
  const stem = stripSuffixes(procLower);
  const kw = stripSuffixes(kwLower);
  if (!stem || !kw) return false;
  if (kw === "zoom") {
    return (
      stem === "zoom" ||
      stem === "cpthost" ||
      stem.startsWith("zoom.") ||
      stem.startsWith("zoom_") ||
      stem.startsWith("zoom-")
    );
  }
  return (
    stem === kw ||
    stem.startsWith(`${kw}.`) ||
    stem.startsWith(`${kw}_`) ||
    stem.startsWith(`${kw}-`) ||
    stem.startsWith(`${kw} `)
  );
}

export function canonicalBrowserName(procLower: string): string {
  const stem = procLower.trim().replace(/\.exe$/i, "");
  if (stem === "chrome") return "Chrome";
  if (stem === "msedge") return "Edge";
  if (stem === "brave") return "Brave";
  if (stem === "firefox") return "Firefox";
  if (stem === "opera") return "Opera";
  if (stem === "vivaldi") return "Vivaldi";
  return "Browser";
}

export function buildRuleForDetectedApp(
  app: DetectedApp,
  mode: RedactionMode,
  options?: { enabled?: boolean; allowlisted?: boolean }
): ProtectionRule {
  const procLower = app.processName.toLowerCase();
  const browser = isBrowserApp(app);
  const isUwpHost = !browser && procLower === "applicationframehost.exe";
  const isRootProc = !browser && procLower.endsWith(".root.exe");
  const rawStem = procLower.replace(/\.root\.exe$/i, "").replace(/\.exe$/i, "");
  const isZoomProc = !browser && (rawStem === "zoom" || rawStem === "cpthost");
  const stem = isZoomProc ? "zoom" : rawStem;
  const isMultiProcessApp =
    !browser &&
    (isUwpHost ||
      isRootProc ||
      isZoomProc ||
      stem === "whatsapp" ||
      stem === "discord" ||
      stem === "telegram" ||
      stem === "zoom");
  const displayName = browser ? canonicalBrowserName(procLower) : app.displayName;
  const slug = slugifyId(isUwpHost ? displayName : stem);
  const titleKw = displayName.trim().toLowerCase();

  return {
    id: `app-${slug}`,
    name: displayName,
    shortName: displayName,
    sourceLabel: app.processName,
    matchProcess: isUwpHost ? (titleKw || null) : stem,
    matchTitleContains: isMultiProcessApp ? titleKw || stem : null,
    matchAny: isMultiProcessApp,
    category: "app",
    iconKey: browser ? "chrome" : app.iconKey,
    enabled: options?.enabled ?? true,
    allowlisted: options?.allowlisted ?? false,
    mode,
    pinned: false,
  };
}

const BROWSER_PROCESS_STEMS = new Set([
  "chrome",
  "brave",
  "msedge",
  "firefox",
  "opera",
  "vivaldi",
]);

export function isBrowserApp(app: DetectedApp): boolean {
  const stem = app.processName.trim().toLowerCase().replace(/\.exe$/i, "");
  return BROWSER_PROCESS_STEMS.has(stem);
}

const BROWSER_SUFFIX_RE =
  /\s*[-–—]\s*(google chrome|brave|microsoft edge|mozilla firefox|opera|vivaldi)\s*$/i;

export function extractTabKeyword(windowTitle: string): string | null {
  const cleaned = windowTitle
    .replace(BROWSER_SUFFIX_RE, "")
    .replace(/^\(\d+\)\s*/, "")
    .trim();
  if (cleaned.length < 2) return null;

  // Prefer recognizable site/app suffix after " - " or " | " (e.g. "Lofi - YouTube" -> "YouTube")
  const segments = cleaned
    .split(/\s+[-–—|]\s+/)
    .map((s) => s.trim())
    .filter((s) => s.length >= 2);
  const candidate =
    segments.length >= 2 ? segments[segments.length - 1] : cleaned;
  if (/^(new tab|untitled|about:blank)$/i.test(candidate)) return null;
  return candidate.slice(0, 28);
}

function fnv1a32Hex(input: string): string {
  let hash = 0x811c9dc5;
  for (let i = 0; i < input.length; i += 1) {
    hash ^= input.charCodeAt(i);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, "0");
}

export function buildTabRule(
  keyword: string,
  mode: RedactionMode = "blur"
): ProtectionRule {
  const label = keyword.trim();
  const normalized = label.toLowerCase();
  const slug = slugifyId(label);
  return {
    id: `tab-${slug}-${fnv1a32Hex(normalized)}`,
    name: label,
    shortName: label,
    sourceLabel: "Browser tab",
    matchProcess: null,
    matchTitleContains: normalized,
    matchAny: false,
    category: "tab",
    iconKey: normalized.includes("youtube") ? "youtube" : "chrome",
    enabled: true,
    allowlisted: false,
    mode,
    pinned: false,
  };
}

function matchesRuleIdentityBackend(app: DetectedApp, r: ProtectionRule): boolean {
  const procLower = app.processName.toLowerCase();
  const titleLower = app.windowTitle.toLowerCase();
  const browser = isBrowserApp(app);

  if (r.category === "tab" && !r.matchProcess && !browser) {
    return false;
  }

  const pMatch = r.matchProcess
    ? processMatchesKeyword(procLower, r.matchProcess.toLowerCase())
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
}

/**
 * Mirrors backend `resolve_effective_redaction_mode` so UI badges on browser rows
 * always agree with the actual Safe Screen output (including Tab rules & web-tab title matches).
 */
export function resolveEffectiveAudienceModeForApp(
  app: DetectedApp,
  rules: ProtectionRule[],
  strategy: ProtectionStrategy
): RedactionMode | null {
  const tabRule = rules.find(
    (r) =>
      r.enabled &&
      r.category === "tab" &&
      matchesRuleIdentityBackend(app, r)
  );
  if (tabRule) {
    return tabRule.mode;
  }

  if (strategy === "allowlist") {
    const allowed = rules.some(
      (r) =>
        Boolean(r.allowlisted) &&
        r.category === "app" &&
        matchesRuleIdentityBackend(app, r)
    );
    return allowed ? null : "hide";
  }

  const appRule = rules.find(
    (r) =>
      r.enabled &&
      r.category === "app" &&
      matchesRuleIdentityBackend(app, r)
  );
  return appRule ? appRule.mode : null;
}

export function findAllMatchingRulesForApp(
  app: DetectedApp,
  rules: ProtectionRule[]
): ProtectionRule[] {
  const procLower = app.processName.toLowerCase();
  const titleLower = app.windowTitle.toLowerCase();
  const browser = isBrowserApp(app);

  const scored: { rule: ProtectionRule; pMatch: boolean }[] = [];
  for (const r of rules) {
    if (r.category !== "app") continue;
    const pMatch = r.matchProcess
      ? processMatchesKeyword(procLower, r.matchProcess.toLowerCase())
      : null;
    // Prevent web-tab title matches (e.g. WhatsApp Web / Discord Web / Zoom Web) from
    // hijacking a browser's own app row in the UI.
    if (browser && pMatch !== true) continue;

    const tMatch = r.matchTitleContains
      ? titleLower.includes(r.matchTitleContains.toLowerCase())
      : null;

    let matched = false;
    if (pMatch !== null && tMatch !== null) {
      matched = r.matchAny ? pMatch || tMatch : pMatch && tMatch;
    } else if (pMatch !== null) {
      matched = pMatch;
    } else if (tMatch !== null) {
      matched = tMatch;
    }
    if (matched) {
      scored.push({ rule: r, pMatch: pMatch === true });
    }
  }

  scored.sort((a, b) => {
    const score = (item: { rule: ProtectionRule; pMatch: boolean }) =>
      (item.pMatch ? 20 : 0) +
      (item.rule.enabled ? 10 : 0) +
      (item.rule.matchProcess && item.rule.matchTitleContains
        ? 4
        : item.rule.matchTitleContains
          ? 3
          : 1);
    return score(b) - score(a);
  });

  return scored.map((s) => s.rule);
}

export function findMatchingRuleForApp(
  app: DetectedApp,
  rules: ProtectionRule[]
): ProtectionRule | undefined {
  return findAllMatchingRulesForApp(app, rules)[0];
}

const MODIFIER_ONLY_KEYS = new Set(["Control", "Shift", "Alt", "Meta", "OS"]);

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
