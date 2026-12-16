import type {
  FileSwitchCaptureResult,
  FileSwitchConfigView,
  FileSwitchPathConfig,
  FileSwitchStatus,
} from "../types";
import { call } from "./core";

/** 配置 + 每个受控路径的现状 + 最近一次结果。 */
export function getFileSwitchStatus(): Promise<FileSwitchStatus> {
  return call("get_file_switch_status");
}

/** 保存总开关与路径列表；未传字段保持原值。 */
export function saveFileSwitchConfig(patch: {
  enabled?: boolean;
  paths?: FileSwitchPathConfig[];
}): Promise<FileSwitchConfigView> {
  return call("save_file_switch_config", patch);
}

/** 立即把当前文件内容保存到指定账号（缺省取当前登录账号）。 */
export function saveFileSwitchSnapshotNow(uid?: string): Promise<FileSwitchCaptureResult> {
  return call("save_file_switch_snapshot_now", uid ? { uid } : {});
}
