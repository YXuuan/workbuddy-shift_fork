//! file-switch 域的 HTTP handler：状态 / 配置 / 立即保存快照。

use axum::extract::rejection::JsonRejection;
use axum::http::StatusCode;
use axum::response::Response;
use axum::Json;

use crate::api::*;
use wb_shift_core::modules::auth_file;
use wb_shift_core::modules::file_switch::{
    self, FileSwitchConfig, FileSwitchContext, FileSwitchPath,
};
use wb_shift_core::modules::variant::WbVariant;

/// GET /api/file-switch —— 配置 + 每个路径的现状 + 最近一次结果。
pub(crate) async fn api_file_switch_status() -> Response {
    let result = tokio::task::spawn_blocking(|| file_switch::status(&FileSwitchContext::production())).await;
    match result {
        Ok(value) => json_ok(value),
        Err(error) => json_err(error.to_string(), StatusCode::INTERNAL_SERVER_ERROR),
    }
}

/// POST /api/file-switch/config —— 保存总开关与路径列表。
pub(crate) async fn api_save_file_switch_config(
    payload: Result<Json<FileSwitchConfigRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(payload) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    let result = tokio::task::spawn_blocking(move || {
        let store = wb_shift_core::modules::config::store_dir();
        let current = file_switch::load_config(&store);
        let next = FileSwitchConfig {
            enabled: request.enabled.unwrap_or(current.enabled),
            paths: match request.paths {
                Some(items) => items
                    .into_iter()
                    .filter_map(|item| {
                        let path = item.path.trim().to_string();
                        if path.is_empty() {
                            return None;
                        }
                        Some(FileSwitchPath {
                            path,
                            enabled: item.enabled.unwrap_or(true),
                            backup_on_switch: item.backup_on_switch.unwrap_or(false),
                            backup_retention_days: item.backup_retention_days.unwrap_or(30),
                        })
                    })
                    .collect(),
                None => current.paths,
            },
        };
        let saved = file_switch::save_config(&store, &next)?;
        Ok::<_, String>(serde_json::json!({
            "enabled": saved.enabled,
            "paths": saved.paths.iter().map(|item| serde_json::json!({
                "path": item.path,
                "enabled": item.enabled,
                "backupOnSwitch": item.backup_on_switch,
                "backupRetentionDays": item.backup_retention_days,
            })).collect::<Vec<_>>(),
        }))
    })
    .await;
    match result {
        Ok(Ok(value)) => json_ok(value),
        Ok(Err(error)) => json_err(error, StatusCode::BAD_REQUEST),
        Err(error) => json_err(error.to_string(), StatusCode::INTERNAL_SERVER_ERROR),
    }
}

/// POST /api/file-switch/snapshot —— 立即保存当前文件内容到指定账号。
pub(crate) async fn api_save_file_switch_snapshot(
    payload: Result<Json<FileSwitchSnapshotRequest>, JsonRejection>,
) -> Response {
    let request = match parse_body(payload) {
        Ok(request) => request,
        Err(rejection) => return invalid_body(rejection),
    };
    let result = tokio::task::spawn_blocking(move || {
        let uid = request
            .uid
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(current_uid);
        file_switch::capture_now(&FileSwitchContext::production(), &uid)
    })
    .await;
    match result {
        Ok(value) => json_ok(value),
        Err(error) => json_err(error.to_string(), StatusCode::INTERNAL_SERVER_ERROR),
    }
}

/// POST /api/file-switch/cleanup —— 手动清理过期备份。
pub(crate) async fn api_cleanup_file_switch_backups() -> Response {
    let result = tokio::task::spawn_blocking(|| {
        file_switch::cleanup_backups_now(&FileSwitchContext::production())
    })
    .await;
    match result {
        Ok(value) => json_ok(value),
        Err(error) => json_err(error.to_string(), StatusCode::INTERNAL_SERVER_ERROR),
    }
}

fn current_uid() -> String {
    auth_file::read_auth_file(WbVariant::Cn)
        .and_then(|auth| {
            auth.get("account")
                .and_then(|account| account.get("uid"))
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_default()
}
