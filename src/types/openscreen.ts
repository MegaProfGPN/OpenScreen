export type RedactionMode = "blur" | "cover" | "hide";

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
  category: RuleCategory;
  iconKey: string;
  enabled: boolean;
  mode: RedactionMode;
  pinned: boolean;
}

export interface EngineSnapshot {
  live: boolean;
  panicBlackout: boolean;
  captureBypassEnabled: boolean;
  safeScreenOpen: boolean;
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
