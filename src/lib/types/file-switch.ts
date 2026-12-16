/** 「切号包含切换文件」契约类型：本机整文件按账号存快照。 */

export interface FileSwitchPathConfig {
  path: string;
  enabled: boolean;
}

export interface FileSwitchConfigView {
  enabled: boolean;
  paths: FileSwitchPathConfig[];
}

export interface FileSwitchSnapshot {
  uid: string;
  label: string | null;
  savedAt: number | null;
  bytes: number;
  contentHash: string | null;
}

export interface FileSwitchPathStatus {
  path: string;
  normalizedPath: string;
  enabled: boolean;
  exists: boolean;
  bytes: number;
  hash: string;
  snapshots: FileSwitchSnapshot[];
}

export interface FileSwitchResultPath {
  path: string;
  normalizedPath?: string;
  hash?: string;
  status: "synced" | "unchanged" | "skipped" | "failed" | "partial";
  reason?: string | null;
  capture?: Record<string, unknown>;
  restore?: Record<string, unknown>;
}

export interface FileSwitchLastResult {
  at: number;
  trigger: "auto" | "manual";
  status: string;
  reason?: string | null;
  note?: string | null;
  restarted?: boolean | null;
  source?: { uid: string; label: string | null } | null;
  targetUid?: string | null;
  targetLabel?: string | null;
  paths: FileSwitchResultPath[];
  counts?: Record<string, number>;
}

export interface FileSwitchStatus {
  config: FileSwitchConfigView;
  paths: FileSwitchPathStatus[];
  lastResult: FileSwitchLastResult | null;
  backupRoot: string;
}

export interface FileSwitchCaptureResult {
  status: string;
  uid: string;
  label: string | null;
  paths: FileSwitchResultPath[];
  at: number;
}
