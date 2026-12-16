//! 切号包含切换文件（本地文件按账号存取）。
//!
//! 与 `settings_sync` 的区别：设置同步是「源账号逐键合并到目标账号目录里的
//! `preferences.json`」；本模块是「本机绝对路径上的**整份文件**按账号各存一份快照，
//! 切走时保存、切回时还原」。两者互不复用，也不碰同一批文件。
//!
//! 口径：
//! - 配置存 `<store>/file_switch_config.json`：`enabled` + 逐路径 `enabled`；
//! - 快照存 `<store>/backups/file-switch/<uid>/<sha256(规范化路径)>/current.bin` +
//!   `meta.json`，被覆盖的旧快照移入同目录 `history/`，可回滚；
//! - 切号时先保存源账号快照，再还原目标账号快照；目标账号无快照时**先备份现场到
//!   `conflicts/` 再删除该文件**（用户确认的口径），备份失败则零删除；
//! - 所有切号都执行（用户确认的口径），未重启客户端时在报告里提示「运行中的客户端
//!   可能把文件内容改回」；
//! - 每个文件独立处理，失败不阻断切号；每次执行写一条 `trigger: auto|manual` 历史。

mod apply;
#[cfg(test)]
mod tests;

pub use apply::{capture_now, switch_on_switch};

use crate::modules::account;
use crate::modules::config::{atomic_write, now_ms, store_dir};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

const CONFIG_FILE: &str = "file_switch_config.json";
const STATE_FILE: &str = "file_switch_state.json";
pub(super) const BACKUP_DIR: &str = "file-switch";
/// 与 `settings_sync` 的状态历史同上限。
pub const STATE_HISTORY_LIMIT: usize = 20;

/// 单条受控文件路径。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileSwitchPath {
    pub path: String,
    pub enabled: bool,
}

/// 配置：总开关 + 逐路径开关。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileSwitchConfig {
    pub enabled: bool,
    pub paths: Vec<FileSwitchPath>,
}

impl Default for FileSwitchConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            paths: Vec::new(),
        }
    }
}

/// 可注入 store 根的上下文，便于测试。
#[derive(Clone, Debug)]
pub struct FileSwitchContext {
    pub accounts: Vec<Value>,
    pub store_root: PathBuf,
}

impl FileSwitchContext {
    pub fn production() -> Self {
        Self {
            accounts: account::load_accounts(),
            store_root: store_dir(),
        }
    }

    pub fn backup_root(&self) -> PathBuf {
        self.store_root.join("backups").join(BACKUP_DIR)
    }
}

pub fn load_config(store_root: &Path) -> FileSwitchConfig {
    let Ok(text) = std::fs::read_to_string(store_root.join(CONFIG_FILE)) else {
        return FileSwitchConfig::default();
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return FileSwitchConfig::default();
    };
    let enabled = value.get("enabled").and_then(Value::as_bool).unwrap_or(false);
    let paths = value
        .get("paths")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let path = item.get("path")?.as_str()?.trim().to_string();
                    if path.is_empty() {
                        return None;
                    }
                    let path_enabled = item
                        .get("enabled")
                        .and_then(Value::as_bool)
                        .unwrap_or(true);
                    Some(FileSwitchPath {
                        path,
                        enabled: path_enabled,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    FileSwitchConfig { enabled, paths }
}

pub fn save_config(
    store_root: &Path,
    config: &FileSwitchConfig,
) -> Result<FileSwitchConfig, String> {
    let mut clean = config.clone();
    clean.paths = clean.paths.into_iter().filter(|item| !item.path.trim().is_empty()).collect();
    let payload = json!({
        "enabled": clean.enabled,
        "paths": clean.paths.iter().map(|item| json!({
            "path": item.path,
            "enabled": item.enabled,
        })).collect::<Vec<_>>(),
        "updatedAt": now_ms(),
    });
    let text = serde_json::to_string_pretty(&payload).map_err(|error| error.to_string())?;
    atomic_write(&store_root.join(CONFIG_FILE), &text)
        .map_err(|error| format!("保存切号文件配置失败：{error}"))?;
    Ok(clean)
}

/// 规范化路径：去空白、绝对路径、Windows 下统一斜杠并整体小写（路径大小写不敏感）；
/// 禁止把应用自己的 store 目录配置成被切换文件，避免快照自循环。
pub fn normalize_path(raw: &str, store_root: &Path) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("文件路径不能为空".to_string());
    }
    let normalized = if cfg!(windows) {
        let slashed = trimmed.replace('/', "\\");
        if !Path::new(&slashed).is_absolute() {
            return Err(format!("必须是绝对路径：{trimmed}"));
        }
        slashed.to_lowercase()
    } else {
        if !Path::new(trimmed).is_absolute() {
            return Err(format!("必须是绝对路径：{trimmed}"));
        }
        trimmed.to_string()
    };
    let store = normalize_for_compare(&store_root.to_string_lossy());
    if normalized.starts_with(&store) {
        return Err("不能把 WorkBuddy Shift 自己的数据目录列为切换文件（会造成快照自循环）".to_string());
    }
    Ok(normalized)
}

fn normalize_for_compare(raw: &str) -> String {
    let trimmed = raw.trim();
    if cfg!(windows) {
        trimmed.replace('/', "\\").to_lowercase()
    } else {
        trimmed.to_string()
    }
}

/// 稳定持久化身份：`sha256(规范化路径)` 的完整小写 hex。
pub fn path_hash(normalized: &str) -> String {
    let digest = Sha256::digest(normalized.as_bytes());
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// 设置页状态：配置 + 每个路径的现状与各账号快照摘要 + 最近一次执行结果。
pub fn status(ctx: &FileSwitchContext) -> Value {
    let config = load_config(&ctx.store_root);
    let paths: Vec<Value> = config
        .paths
        .iter()
        .map(|item| {
            let normalized = normalize_path(&item.path, &ctx.store_root)
                .unwrap_or_else(|_| item.path.trim().to_string());
            let file = Path::new(&normalized);
            let hash = path_hash(&normalized);
            let snapshots = ctx
                .accounts
                .iter()
                .filter_map(|account| {
                    let uid = account_uid(account);
                    if uid.is_empty() {
                        return None;
                    }
                    let dir = ctx.backup_root().join(&uid).join(&hash);
                    let current = dir.join("current.bin");
                    if !current.is_file() {
                        return None;
                    }
                    let meta = read_json(&dir.join("meta.json"));
                    let bytes = std::fs::metadata(&current).map(|m| m.len()).unwrap_or(0);
                    Some(json!({
                        "uid": uid,
                        "label": account::account_display_name(account),
                        "savedAt": meta.as_ref().and_then(|v| v.get("savedAt")).cloned().unwrap_or(Value::Null),
                        "bytes": bytes,
                        "contentHash": meta.as_ref().and_then(|v| v.get("contentHash")).cloned().unwrap_or(Value::Null),
                    }))
                })
                .collect::<Vec<_>>();
            json!({
                "path": item.path,
                "normalizedPath": normalized,
                "enabled": item.enabled,
                "exists": file.is_file(),
                "bytes": std::fs::metadata(file).map(|m| m.len()).unwrap_or(0),
                "hash": hash,
                "snapshots": snapshots,
            })
        })
        .collect();
    json!({
        "config": {
            "enabled": config.enabled,
            "paths": config.paths.iter().map(|item| json!({
                "path": item.path,
                "enabled": item.enabled,
            })).collect::<Vec<_>>(),
        },
        "paths": paths,
        "lastResult": read_history(&ctx.store_root).into_iter().next().unwrap_or(Value::Null),
        "backupRoot": ctx.backup_root().to_string_lossy(),
    })
}

pub(super) fn account_uid(account: &Value) -> String {
    account
        .get("uid")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string()
}

pub(super) fn account_label(ctx: &FileSwitchContext, uid: &str) -> Value {
    ctx.accounts
        .iter()
        .find(|account| account_uid(account) == uid)
        .map(account::account_display_name)
        .map(Value::String)
        .unwrap_or(Value::Null)
}

pub(super) fn read_json(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<Value>(&text).ok()
}

pub(super) fn read_history(store_root: &Path) -> Vec<Value> {
    let Ok(text) = std::fs::read_to_string(store_root.join(STATE_FILE)) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return Vec::new();
    };
    value
        .get("history")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

pub(super) fn push_state(store_root: &Path, entry: &Value) {
    let mut entries = read_history(store_root);
    entries.insert(0, entry.clone());
    entries.truncate(STATE_HISTORY_LIMIT);
    let payload = json!({ "version": 2, "history": entries });
    if let Ok(text) = serde_json::to_string_pretty(&payload) {
        let _ = atomic_write(&store_root.join(STATE_FILE), &text);
    }
}

pub(super) fn bytes_hash(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// uid 白名单：只允许字母 / 数字 / `-` / `_`，挡 `../` 与绝对路径。
pub(super) fn validate_uid(uid: &str) -> Result<String, String> {
    let trimmed = uid.trim();
    if trimmed.is_empty() {
        return Err("缺少账号 uid".to_string());
    }
    if trimmed.len() > 128
        || !trimmed
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
    {
        return Err(format!("账号 uid 含非法字符或过长：{trimmed}"));
    }
    Ok(trimmed.to_string())
}
