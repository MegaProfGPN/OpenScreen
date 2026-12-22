export type RedactionMode = "blur" | "cover" | "hide";

export type ProtectionStrategy = "blacklist" | "allowlist";

export type CoverStyle = "solid" | "frosted" | "paused";

export type RuleCategory = "app" | "tab" | "system" | "ocr";

export interface WindowRect {
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface DetectedApp {
  hwnd: number;
  pid: number;
  processName: string;
  displayName: string;
  windowTitle: string;
  rect: WindowRect;
  isMinimized: boolean;
  iconKey: string;
  isSemiTransparent?: boolean;
}

export interface ProtectionRule {
  id: string;
  name: string;
  shortName: string;
  sourceLabel: string;
  matchProcess: string | null;
  matchTitleContains: string | null;
  matchAny?: boolean;
  category: RuleCategory;
  iconKey: string;
  enabled: boolean;
  allowlisted?: boolean;
  mode: RedactionMode;
  pinned: boolean;
}

export interface EngineSnapshot {
  live: boolean;
  panicBlackout: boolean;
  panicShortcutRegistered: boolean;
  bypassShortcutRegistered: boolean;
  freezeEnabled: boolean;
  screenFrozen: boolean;
  freezeShortcut: string;
  captureBypassEnabled: boolean;
  alwaysOnTop: boolean;
  strategy: ProtectionStrategy;
  coverStyle: CoverStyle;
  hideNotifications: boolean;
  safeScreenOpen: boolean;
  safeScreenMinimized: boolean;
  safeScreenRenderer?: string;
  fps: number;
  latencyMs: number;
  persistError?: string | null;
  rules: ProtectionRule[];
  detectedApps: DetectedApp[];
}

export interface PreviewFrame {
  dataUrl: string;
  width: number;
  height: number;
  maskedRegions: number;
  latencyMs: number;
}
