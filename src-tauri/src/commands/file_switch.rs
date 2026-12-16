//! 切号包含切换文件：状态 / 配置 / 立即移入隔离区 / 手动清理过期备份。
//!
//! 只做参数解析；路径布局、移动隔离、备份与清理都在
//! `wb_shift_core::modules::file_switch`。

use serde_json::Value;
use wb_shift_core::modules::auth_file;
use wb_shift_core::modules::file_switch::{self, FileSwitchConfig, FileSwitchContext, FileSwitchPath};
use wb_shift_core::modules::variant::WbVariant;

/// GET /api/file-switch —— 配置 + 每个路径的现状 + 最近一次结果。
#[tauri::command]
pub async fn get_file_switch_status() -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(|| {
        file_switch::status(&FileSwitchContext::production())
    })
    .await
    .map_err(|error| error.to_string())
}

/// POST /api/file-switch/config —— 保存总开关与路径列表（未传字段保持原值）。
#[tauri::command(rename_all = "camelCase")]
pub async fn save_file_switch_config(
    enabled: Option<bool>,
    paths: Option<Vec<Value>>,
) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let store = wb_shift_core::modules::config::store_dir();
        let current = file_switch::load_config(&store);
        let next = FileSwitchConfig {
            enabled: enabled.unwrap_or(current.enabled),
            paths: match paths {
                Some(items) => items
                    .iter()
                    .filter_map(|item| {
                        let path = item.get("path")?.as_str()?.trim().to_string();
                        if path.is_empty() {
                            return None;
                        }
                        let enabled = item.get("enabled").and_then(Value::as_bool).unwrap_or(true);
                        let backup_on_switch = item.get("backupOnSwitch").and_then(Value::as_bool).unwrap_or(false);
                        let backup_retention_days = item.get("backupRetentionDays")
                            .and_then(Value::as_u64).map(|v| v.min(u32::MAX as u64) as u32).unwrap_or(30);
                        Some(FileSwitchPath { path, enabled, backup_on_switch, backup_retention_days })
                    })
                    .collect(),
                None => current.paths,
            },
        };
        let saved = file_switch::save_config(&store, &next)?;
        serde_json::to_value(serde_json::json!({
            "enabled": saved.enabled,
            "paths": saved.paths.iter().map(|item| serde_json::json!({
                "path": item.path,
                "enabled": item.enabled,
                "backupOnSwitch": item.backup_on_switch,
                "backupRetentionDays": item.backup_retention_days,
            })).collect::<Vec<_>>(),
        }))
        .map_err(|error| error.to_string())
    })
    .await
    .map_err(|error| error.to_string())?
}

/// POST /api/file-switch/snapshot —— 立即把当前文件内容保存到指定账号（缺省取当前登录账号）。
#[tauri::command(rename_all = "camelCase")]
pub async fn save_file_switch_snapshot_now(uid: Option<String>) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let uid = uid
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(current_uid);
        file_switch::capture_now(&FileSwitchContext::production(), &uid)
    })
    .await
    .map_err(|error| error.to_string())
}

/// POST /api/file-switch/cleanup —— 手动清理过期备份（按每行保留天数）。
#[tauri::command]
pub async fn cleanup_file_switch_backups() -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(|| {
        file_switch::cleanup_backups_now(&FileSwitchContext::production())
    })
    .await
    .map_err(|error| error.to_string())
}

/// 当前登录账号 uid（国内版认证文件）；读不到时返回空串，由 core 报「缺少 uid」。
fn current_uid() -> String {
    auth_file::read_auth_file(WbVariant::Cn)
        .and_then(|auth| {
            auth.get("account")
                .and_then(|account| account.get("uid"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default()
}
