/** 「切号包含切换文件」契约类型：本机路径按账号移动隔离 + 可选切换时备份。 */

export interface FileSwitchPathConfig {
  path: string;
  enabled: boolean;
  /** 切换时是否先备份当前内容 */
  backupOnSwitch: boolean;
  /** 备份保留天数，0 = 永不删除 */
  backupRetentionDays: number;
}

export interface FileSwitchConfigView {
  enabled: boolean;
  paths: FileSwitchPathConfig[];
}

/** 某账号隔离区里该路径的一份数据 */
export interface FileSwitchIsolated {
  uid: string;
  label: string | null;
  bytes: number;
}

export interface FileSwitchPathStatus {
  path: string;
  normalizedPath: string;
  /** 从盘符开始的相对结构，如 C/Users/me/.workbuddy/app */
  layout: string;
  enabled: boolean;
  backupOnSwitch: boolean;
  backupRetentionDays: number;
  exists: boolean;
  kind: "file" | "directory" | "absent";
  bytes: number;
  isolated: FileSwitchIsolated[];
  backupCount: number;
}

export interface FileSwitchResultPath {
  path: string;
  normalizedPath?: string;
  layout?: string;
  status: "synced" | "moved" | "restored" | "unchanged" | "skipped" | "failed" | "partial";
  reason?: string | null;
  backupOnSwitch?: boolean;
  backupRetentionDays?: number;
  moveOut?: Record<string, unknown>;
  moveIn?: Record<string, unknown>;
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
  isolationRoot: string;
  backupRoot: string;
}

export interface FileSwitchCaptureResult {
  status: string;
  uid: string;
  label: string | null;
  paths: FileSwitchResultPath[];
  at: number;
}
