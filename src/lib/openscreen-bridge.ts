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
  panicShortcutRegistered: false,
  bypassShortcutRegistered: false,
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
    const normalized: CoverStyle = style === "paused" ? "solid" : style;
    if (isTauriRuntime()) {
      return invoke<CoverStyle>("set_cover_style", { style: normalized });
    }
    mockState.coverStyle = normalized;
    return normalized;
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
        return { ...r, allowlisted: true };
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
    const next = { ...rule };
    if (rule.category === "app") {
      const previous = mockState.rules[idx];
      if (mockState.strategy === "allowlist") {
        next.enabled = previous?.enabled ?? true;
        next.mode = previous?.mode ?? "hide";
      } else {
        next.allowlisted = previous?.allowlisted ?? false;
      }
    }
    if (idx >= 0) mockState.rules[idx] = next;
    else mockState.rules.push(next);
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

function appRuleId(stem: string): string {
  const key = stem.trim().toLowerCase();
  if (/^[a-z0-9]+$/.test(key)) return "app-" + key;
  const bytes = new TextEncoder().encode(key);
  return "app-~" + Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

export function showLiveRuleStatus(
  state: Pick<EngineSnapshot, "live" | "panicBlackout" | "screenFrozen" | "safeScreenOpen">
): boolean {
  return state.live && !state.panicBlackout && !state.screenFrozen && state.safeScreenOpen;
}

/**
 * Computes crisp DPI-aware preview width for the Studio canvas (`960-1280px` compact,
 * `1600-1920px` expanded/maximized) so text and icons stay sharp instead of blurry.
 */
export function computePreviewWidth(
  isExpanded: boolean,
  isMaximized: boolean,
  devicePixelRatio = 1
): number {
  const dpr = Math.min(Math.max(devicePixelRatio || 1, 1), 2);
  if (isExpanded && isMaximized) return 1920;
  if (isExpanded || isMaximized) {
    return Math.min(1920, Math.max(1600, Math.round(1280 * dpr)));
  }
  return Math.min(1280, Math.max(960, Math.round(640 * dpr)));
}

export function isUnresolvedHost(app: DetectedApp): boolean {
  const process = app.processName.trim().toLowerCase();
  return (
    process === "unknown.exe" ||
    process === "" ||
    (process === "applicationframehost.exe" &&
      app.displayName.toLowerCase() === "applicationframehost")
  );
}

export function normalizeTitle(title: string): string {
  return title.replace(/\u200B/g, "").replace(/[\s\u0085]+/gu, " ").trim();
}

function slugifyId(input: string): string {
  const lower = input.trim().toLowerCase();
  let slug = "";
  let prevDash = false;
  let hadNonAscii = false;
  for (const ch of lower) {
    if (/^[a-z0-9]$/.test(ch)) {
      slug += ch;
      prevDash = false;
    } else {
      if ((ch.codePointAt(0) ?? 0) > 0x7f) {
        hadNonAscii = true;
      }
      if (!prevDash && slug.length > 0) {
        slug += "-";
        prevDash = true;
      }
    }
  }
  const trimmed = slug.replace(/^-+|-+$/g, "");
  if (!trimmed) return `u-${fnv1a32(lower)}`;
  return hadNonAscii ? `${trimmed}-${fnv1a32(lower)}` : trimmed;
}

export function processMatchesKeyword(procLower: string, kwLower: string): boolean {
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
  switch (stem) {
    case "chrome":
      return "Chrome";
    case "msedge":
      return "Edge";
    case "brave":
      return "Brave";
    case "firefox":
      return "Firefox";
    case "opera":
      return "Opera";
    case "vivaldi":
      return "Vivaldi";
    case "arc":
      return "Arc";
    case "zen":
      return "Zen";
    case "waterfox":
      return "Waterfox";
    case "librewolf":
      return "LibreWolf";
    case "floorp":
      return "Floorp";
    case "chromium":
      return "Chromium";
    case "thorium":
      return "Thorium";
    case "yandex":
      return "Yandex";
    case "whale":
      return "Whale";
    case "iexplore":
      return "Internet Explorer";
    default:
      return "Browser";
  }
}

function classifyNonUwpProcessName(stem: string, rawStem: string, fallbackDisplay: string): {
  name: string;
  iconKey: string;
} {
  if (stem === "whatsapp" || stem.startsWith("whatsapp.")) return { name: "WhatsApp", iconKey: "whatsapp" };
  if (stem === "discord" || stem.startsWith("discord.") || stem === "discordcanary" || stem === "discordptb") {
    return { name: "Discord", iconKey: "discord" };
  }
  if (stem === "telegram" || stem.startsWith("telegram.")) return { name: "Telegram", iconKey: "telegram" };
  if (stem === "zoom" || stem === "cpthost") return { name: "Zoom", iconKey: "zoom" };
  if (stem === "code" || stem === "cursor" || stem === "windowsterminal" || stem.startsWith("code-") || stem.startsWith("code.")) {
    return { name: "VS Code", iconKey: "code" };
  }
  const source = rawStem || stem;
  const chars = Array.from(source);
  const friendly = chars.length > 0
    ? chars[0].toUpperCase() + chars.slice(1).join("")
    : fallbackDisplay || "Application";
  return { name: friendly, iconKey: "appWindow" };
}

export function buildRuleForDetectedApp(
  app: DetectedApp,
  mode: RedactionMode,
  options?: { enabled?: boolean; allowlisted?: boolean }
): ProtectionRule {
  const procTrimmed = app.processName.trim();
  const procLower = procTrimmed.toLowerCase();
  const browser = isBrowserApp(app);
  const isUwpHost = !browser && procLower === "applicationframehost.exe";
  const rawStemCased = procTrimmed.replace(/\.root\.exe$/i, "").replace(/\.exe$/i, "");
  const rawStem = rawStemCased.toLowerCase();
  const isZoomProc = !browser && (rawStem === "zoom" || rawStem === "cpthost");
  const stem = isZoomProc ? "zoom" : rawStem;
  const isExplicitMultiApp =
    !browser &&
    (isZoomProc ||
      stem === "whatsapp" ||
      stem === "discord" ||
      stem === "telegram" ||
      stem === "zoom" ||
      (isUwpHost &&
        ["whatsapp", "discord", "telegram", "zoom"].includes(
          app.iconKey.toLowerCase()
        )));
  const nonUwpClassified = classifyNonUwpProcessName(stem, rawStemCased, app.displayName);
  const displayName = browser
    ? canonicalBrowserName(procLower)
    : isUwpHost
      ? app.displayName
      : nonUwpClassified.name;
  const iconKey = browser
    ? "chrome"
    : isUwpHost
      ? app.iconKey
      : nonUwpClassified.iconKey;
  const titleKw = (isUwpHost ? displayName : stem).trim().toLowerCase();
  const id = isUwpHost && !isExplicitMultiApp
    ? "uwp-" + appRuleId(titleKw)
    : appRuleId(isUwpHost ? titleKw : stem || titleKw);

  // Generic UWP apps (e.g. Settings, Calculator, Photos) stay scoped to
  // `applicationframehost` with `matchAny: false` so they never match browser tabs.
  return {
    id,
    name: displayName,
    shortName: displayName,
    sourceLabel: app.processName,
    matchProcess: isUwpHost && isExplicitMultiApp ? titleKw : stem || null,
    matchTitleContains: isUwpHost || isExplicitMultiApp ? titleKw || null : null,
    matchAny: isExplicitMultiApp,
    category: "app",
    iconKey,
    enabled: options?.enabled ?? true,
    allowlisted: options?.allowlisted ?? false,
    mode,
    pinned: false,
  };
}

const BROWSER_PROCESS_STEMS = new Set([
  "chrome",
  "msedge",
  "brave",
  "firefox",
  "opera",
  "vivaldi",
  "arc",
  "zen",
  "waterfox",
  "librewolf",
  "floorp",
  "chromium",
  "thorium",
  "yandex",
  "whale",
  "iexplore",
]);

export function isBrowserApp(app: DetectedApp): boolean {
  const stem = app.processName.trim().toLowerCase().replace(/\.exe$/i, "");
  return BROWSER_PROCESS_STEMS.has(stem);
}

const BROWSER_NAMES_PATTERN =
  "(?:google chrome|chrome|brave|microsoft edge|edge|mozilla firefox|firefox|opera|vivaldi|arc|zen(?: browser)?|waterfox|librewolf|floorp|chromium|thorium|yandex(?: browser)?|whale|internet explorer)";

const PRIVATE_MODE_PATTERN =
  "(?:\\s*\\((?:incognito|inprivate|private(?:\\s+browsing)?|profile\\s+\\d+)\\)|\\s*[-–—]\\s*(?:incognito|inprivate|private(?:\\s+browsing)?)|\\s+private\\s+browsing)";

const PROFILE_OR_MODE_PATTERN =
  "(?:work|personal|guest|inprivate|incognito|private(?:\\s+browsing)?|profile\\s+\\d+)";

const TRAILING_MORE_PAGES_END_RE = /\s+and\s+\d+\s+more\s+pages?\s*$/i;
const TRAILING_PROFILE_END_RE = new RegExp(
  `\\s*[-–—]\\s*${PROFILE_OR_MODE_PATTERN}\\s*$`,
  "i"
);
const SINGLE_MODE_END_RE = new RegExp(
  `(?:${PRIVATE_MODE_PATTERN}|\\s+and\\s+\\d+\\s+more\\s+pages?)$`,
  "i"
);
const BROWSER_END_RE = new RegExp(
  `\\s*[-–—]\\s*(${BROWSER_NAMES_PATTERN})(?:\\s+and\\s+\\d+\\s+more\\s+pages?)?(?:${PRIVATE_MODE_PATTERN})?(?:\\s+and\\s+\\d+\\s+more\\s+pages?)?\\s*$`,
  "i"
);

const BARE_BROWSER_NAME_RE = new RegExp(
  `^${BROWSER_NAMES_PATTERN}(?:${PRIVATE_MODE_PATTERN})?(?:\\s+and\\s+\\d+\\s+more\\s+pages?)?$`,
  "i"
);

const FULL_BROWSER_NAME_RE =
  /^(?:google chrome|microsoft edge|mozilla firefox|zen browser|yandex browser|internet explorer)$/i;

const GENERIC_TAB_SEGMENT_RE =
  /^(?:new tab|new incognito tab|new inprivate tab|new private tab|private browsing|inprivate|incognito|private|guest|untitled|about:blank|work|personal|profile \d+)$/i;

function stripModeSuffix(seg: string): string {
  let out = seg;
  while (SINGLE_MODE_END_RE.test(out)) {
    out = out.replace(SINGLE_MODE_END_RE, "").trimEnd();
  }
  return out;
}

export function extractTabKeyword(windowTitle: string): string | null {
  // Collapse whitespace first so suffix regexes run in O(n) with zero backtracking spikes.
  const normalized = normalizeTitle(windowTitle);
  if (normalized.length < 2) return null;

  let hostBrowser = "";
  let cleaned = normalized;
  const endMatch = normalized.match(BROWSER_END_RE);
  if (endMatch) {
    hostBrowser = endMatch[1].toLowerCase();
    cleaned = normalized.slice(0, endMatch.index).trim();
    cleaned = cleaned.replace(TRAILING_PROFILE_END_RE, "").trim();
    cleaned = cleaned.replace(TRAILING_MORE_PAGES_END_RE, "").trim();
  }
  cleaned = cleaned.replace(/^\(\d+\)\s*/, "").trim();

  // Only treat a bare browser word inside the body as browser chrome if it matches the host
  // browser (so e.g. `"Edge - Google Chrome"` keeps `"Edge"` while `"Edge (Profile 2) - Microsoft Edge"`
  // strips `"Edge (Profile 2)"`).
  const isHostBrowserSegment = (seg: string): boolean => {
    const s = seg.toLowerCase();
    const base = stripModeSuffix(s);
    if (
      FULL_BROWSER_NAME_RE.test(base) ||
      GENERIC_TAB_SEGMENT_RE.test(s) ||
      GENERIC_TAB_SEGMENT_RE.test(base)
    ) {
      return true;
    }
    if (hostBrowser && BARE_BROWSER_NAME_RE.test(s)) {
      return hostBrowser.includes(base);
    }
    return false;
  };

  if (
    cleaned.length < 2 ||
    (!hostBrowser && BARE_BROWSER_NAME_RE.test(cleaned)) ||
    GENERIC_TAB_SEGMENT_RE.test(cleaned) ||
    isHostBrowserSegment(cleaned)
  ) {
    return null;
  }

  // Prefer recognizable site/app suffix after " - " or " | " (e.g. "Lofi - YouTube" -> "YouTube")
  const segments = cleaned
    .split(/\s+[-–—|]\s+/)
    .map((s) => s.trim())
    .filter((s) => s.length >= 2 && !isHostBrowserSegment(s));
  if (segments.length === 0) return null;
  const candidate =
    segments.length >= 2 ? segments[segments.length - 1] : segments[0];
  if (
    GENERIC_TAB_SEGMENT_RE.test(candidate) ||
    isHostBrowserSegment(candidate)
  ) {
    return null;
  }
  return Array.from(candidate).slice(0, 28).join("");
}

export function buildTabRule(
  keyword: string,
  mode: RedactionMode = "blur"
): ProtectionRule {
  const label = normalizeTitle(keyword);
  const normalized = label.toLowerCase();
  const slug = slugifyId(normalized);
  return {
    id: `tab-${slug}-${fnv1a32(normalized)}`,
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
  const procLower = app.processName.trim().toLowerCase();
  const titleLower = normalizeTitle(app.windowTitle).toLowerCase();
  const browser = isBrowserApp(app);

  const procKw = r.matchProcess?.trim().toLowerCase() || "";
  const titleKw = normalizeTitle(r.matchTitleContains ?? "").toLowerCase();

  if (r.category === "tab" && !procKw && !browser) {
    return false;
  }

  const pMatch = procKw ? processMatchesKeyword(procLower, procKw) : null;
  const tMatch = titleKw ? titleLower.includes(titleKw) : null;

  if (pMatch !== null && tMatch !== null) {
    if (r.matchAny) {
      const allowTitleFallback =
        r.category !== "app" ||
        procLower === "applicationframehost.exe" ||
        browser;
      return pMatch || (allowTitleFallback && tMatch);
    }
    return pMatch && tMatch;
  }
  if (pMatch !== null) return pMatch;
  if (tMatch !== null) {
    return (
      tMatch &&
      (r.category !== "app" || browser || procLower === "applicationframehost.exe")
    );
  }
  return false;
}

function canGrantVisibility(app: DetectedApp, rule: ProtectionRule): boolean {
  const proc = app.processName.trim().toLowerCase();
  if (proc !== "applicationframehost.exe") {
    const stem = proc.replace(/\.exe$/, "").replace(/\.root$/, "");
    return rule.matchProcess === (stem === "cpthost" ? "zoom" : stem);
  }
  return (
    !isUnresolvedHost(app) &&
    rule.matchTitleContains === normalizeTitle(app.displayName).toLowerCase()
  );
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
  if (app.isMinimized || app.rect.width <= 0 || app.rect.height <= 0) {
    return null;
  }
  if (isUnresolvedHost(app)) return "hide";
  // A tab rule can redact an allowed browser, never weaken Show only.
  if (strategy === "allowlist") {
    const allowed = rules.some(
      (r) =>
        Boolean(r.allowlisted) &&
        r.category === "app" &&
        canGrantVisibility(app, r) &&
        matchesRuleIdentityBackend(app, r)
    );
    if (!allowed) return "hide";
  }

  const tabRule = rules.find(
    (r) =>
      r.enabled &&
      r.category === "tab" &&
      matchesRuleIdentityBackend(app, r)
  );
  if (tabRule) {
    return tabRule.mode;
  }

  if (strategy === "allowlist") return null;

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
  rules: ProtectionRule[],
  isAllowlist = false
): ProtectionRule[] {
  const procLower = app.processName.trim().toLowerCase();
  const browser = isBrowserApp(app);

  if (isUnresolvedHost(app)) return [];
  const scored: { rule: ProtectionRule; pMatch: boolean; index: number }[] = [];
  for (let index = 0; index < rules.length; index += 1) {
    const r = rules[index];
    if (r.category !== "app") continue;
    if (
      (isAllowlist || (!r.enabled && procLower !== "applicationframehost.exe")) &&
      !canGrantVisibility(app, r)
    ) {
      continue;
    }
    const procKw = r.matchProcess?.trim().toLowerCase() || "";
    const pMatch = Boolean(procKw) && processMatchesKeyword(procLower, procKw);
    // A browser row controls the browser, not another app's title fallback.
    if (browser && !pMatch) continue;
    if (matchesRuleIdentityBackend(app, r)) {
      scored.push({ rule: r, pMatch: pMatch === true, index });
    }
  }

  scored.sort((a, b) => {
    const isActive = (r: ProtectionRule) =>
      isAllowlist ? Boolean(r.allowlisted) : r.enabled;
    const score = (item: { rule: ProtectionRule; pMatch: boolean }) =>
      (item.pMatch ? 20 : 0) +
      (isActive(item.rule) ? 10 : 0) +
      (item.rule.matchProcess && item.rule.matchTitleContains
        ? 4
        : item.rule.matchTitleContains
          ? 3
          : 1);
    const diff = score(b) - score(a);
    return diff !== 0 ? diff : a.index - b.index;
  });

  return scored.map((s) => s.rule);
}

export function findMatchingRuleForApp(
  app: DetectedApp,
  rules: ProtectionRule[],
  isAllowlist = false
): ProtectionRule | undefined {
  return findAllMatchingRulesForApp(app, rules, isAllowlist)[0];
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
