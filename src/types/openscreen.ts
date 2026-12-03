export type RedactionMode = "blur" | "cover" | "hide";

export type ShareMode = "safe_screen" | "entire_screen";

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
  mode: RedactionMode;
  pinned: boolean;
}

export interface EngineSnapshot {
  live: boolean;
  shareMode: ShareMode;
  panicBlackout: boolean;
  freezeEnabled: boolean;
  screenFrozen: boolean;
  freezeShortcut: string;
  captureBypassEnabled: boolean;
  alwaysOnTop: boolean;
  safeScreenOpen: boolean;
  safeScreenMinimized: boolean;
  safeScreenRenderer?: string;
  fps: number;
  ocrLatencyMs: number;
  rules: ProtectionRule[];
  detectedApps: DetectedApp[];
}

export interface PreviewFrame {
  dataUrl: string;
  width: number;
  height: number;
  maskedRegions: number;
  ocrHits: number;
  latencyMs: number;
}
