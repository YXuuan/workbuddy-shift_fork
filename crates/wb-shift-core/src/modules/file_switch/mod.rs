//! 切号包含切换文件：按账号隔离本机文件 / 目录（移动隔离 + 可选切换时备份）。
//!
//! 与 `settings_sync` 的区别：设置同步是「源账号逐键合并到目标账号目录里的
//! `preferences.json`」；本模块是「本机绝对路径上的整份文件或整个目录，按账号隔离，
//! 同一时刻只有当前账号的内容在原路径，其余账号的内容在隔离目录」。两者互不复用。
//!
//! 口径（用户确认）：
//! - 所有路径统一用**移动隔离**（不是复制快照）：切走把原路径整体移到隔离区，切回再整体移回；
//! - 每行可开 `backupOnSwitch`：切走前先把当前内容复制一份到备份区（回滚点），默认关闭；
//! - 隔离根 `~/.workbuddy-account-isolation`，备份根 `~/.workbuddy-shift/backups/file-switch`；
//!   两者都保留**从盘符开始的完整路径结构**（如 `C/Users/me/.workbuddy/app`），便于手工替换；
//! - 目标账号无隔离数据时，原路径保持空（不删、不报错）；
//! - 目录以整个路径为单位移动（同盘 rename，跨盘复制+删除），不是顶层文件级；
//! - 每个路径独立处理，失败不阻断切号；每次执行写一条 `trigger: auto|manual` 历史。

mod apply;
#[cfg(test)]
mod tests;

pub use apply::{capture_now, cleanup_backups_now, switch_on_switch};

use crate::modules::account;
use crate::modules::config::{atomic_write, home_dir, now_ms, store_dir};
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};

const CONFIG_FILE: &str = "file_switch_config.json";
const STATE_FILE: &str = "file_switch_state.json";
pub(super) const ISOLATION_DIR: &str = ".workbuddy-account-isolation";
pub(super) const BACKUP_DIR: &str = "file-switch";
pub const STATE_HISTORY_LIMIT: usize = 20;

/// 单条受控路径。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileSwitchPath {
    pub path: String,
    pub enabled: bool,
    /// 切换时是否先把当前内容复制一份到备份区（回滚点）。默认 false。
    pub backup_on_switch: bool,
    /// 该路径备份的保留天数：默认 30，0 = 永不删除。
    pub backup_retention_days: u32,
}

impl FileSwitchPath {
    pub fn new(path: String) -> Self {
        Self { path, enabled: true, backup_on_switch: false, backup_retention_days: 30 }
    }
}

/// 配置：总开关 + 路径列表。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileSwitchConfig {
    pub enabled: bool,
    pub paths: Vec<FileSwitchPath>,
}

impl Default for FileSwitchConfig {
    fn default() -> Self {
        Self { enabled: false, paths: Vec::new() }
    }
}

/// 可注入 home/store 根的上下文，便于测试。
#[derive(Clone, Debug)]
pub struct FileSwitchContext {
    pub accounts: Vec<Value>,
    pub store_root: PathBuf,
    pub home: PathBuf,
}

impl FileSwitchContext {
    pub fn production() -> Self {
        Self {
            accounts: account::load_accounts(),
            store_root: store_dir(),
            home: home_dir(),
        }
    }

    pub fn isolation_root(&self) -> PathBuf {
        self.home.join(ISOLATION_DIR)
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
            items.iter().filter_map(|item| {
                let path = item.get("path")?.as_str()?.trim().to_string();
                if path.is_empty() { return None; }
                let retention = item.get("backupRetentionDays")
                    .and_then(Value::as_u64)
                    .map(|value| value.min(u32::MAX as u64) as u32)
                    .unwrap_or(30);
                Some(FileSwitchPath {
                    path,
                    enabled: item.get("enabled").and_then(Value::as_bool).unwrap_or(true),
                    backup_on_switch: item.get("backupOnSwitch").and_then(Value::as_bool).unwrap_or(false),
                    backup_retention_days: retention,
                })
            }).collect()
        })
        .unwrap_or_default();
    FileSwitchConfig { enabled, paths }
}

pub fn save_config(store_root: &Path, config: &FileSwitchConfig) -> Result<FileSwitchConfig, String> {
    let mut clean = config.clone();
    clean.paths.retain(|item| !item.path.trim().is_empty());
    let payload = json!({
        "enabled": clean.enabled,
        "paths": clean.paths.iter().map(|item| json!({
            "path": item.path,
            "enabled": item.enabled,
            "backupOnSwitch": item.backup_on_switch,
            "backupRetentionDays": item.backup_retention_days,
        })).collect::<Vec<_>>(),
        "updatedAt": now_ms(),
    });
    let text = serde_json::to_string_pretty(&payload).map_err(|error| error.to_string())?;
    atomic_write(&store_root.join(CONFIG_FILE), &text)
        .map_err(|error| format!("保存切号文件配置失败：{error}"))?;
    Ok(clean)
}

/// 规范化并校验路径：绝对路径；禁止本工具自身数据目录、隔离根及其子路径。
pub fn normalize_path(raw: &str, ctx: &FileSwitchContext) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() { return Err("文件路径不能为空".to_string()); }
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
    // 拒绝与自身数据 / 隔离根重叠的路径（含其自身）
    for forbidden in [&ctx.store_root, &ctx.isolation_root()] {
        let f = normalize_for_compare(&forbidden.to_string_lossy());
        let with_slash = format!("{f}\\");
        let with_fslash = format!("{f}/");
        if normalized == f
            || normalized.starts_with(&with_slash)
            || normalized.starts_with(&with_fslash)
        {
            return Err("不能把 WorkBuddy Shift 自身数据目录或隔离根目录列为切换路径（会造成自循环）".to_string());
        }
    }
    Ok(normalized)
}

fn normalize_for_compare(raw: &str) -> String {
    let trimmed = raw.trim();
    if cfg!(windows) { trimmed.replace('/', "\\").to_lowercase() } else { trimmed.to_string() }
}

/// 把绝对路径转成「从盘符 / 根开始的相对结构」。
///
/// - `C:\Users\me\app` → `C/Users/me/app`
/// - `\\server\share\x` → `server/share/x`
/// - `/home/me/app` → `home/me/app`
///
/// 用作隔离区 / 备份区内的子路径，保留完整结构，便于用户按原路径手工替换。
pub fn path_layout(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() { return Err("路径不能为空".to_string()); }
    if !Path::new(trimmed).is_absolute() {
        return Err(format!("必须是绝对路径：{trimmed}"));
    }
    let mut parts: Vec<String> = Vec::new();
    for component in Path::new(trimmed).components() {
        match component {
            Component::Prefix(prefix) => {
                let text = prefix.as_os_str().to_string_lossy();
                // Windows 盘符 `C:` → `C`；UNC `\\server\share` → `server/share`
                let cleaned = text.trim_matches(&['\\', '/', ':'][..]);
                for piece in cleaned.split(['\\', '/']) {
                    if !piece.is_empty() { parts.push(piece.to_string()); }
                }
            }
            Component::RootDir => {}
            Component::Normal(part) => parts.push(part.to_string_lossy().to_string()),
            Component::CurDir => {}
            Component::ParentDir => return Err("路径不能包含 ..".to_string()),
        }
    }
    if parts.is_empty() { return Err(format!("路径没有有效组件：{trimmed}")); }
    Ok(parts.join("/"))
}

/// 设置页状态：配置 + 每条路径的现状 + 最近一次结果。
pub fn status(ctx: &FileSwitchContext) -> Value {
    let config = load_config(&ctx.store_root);
    let paths: Vec<Value> = config.paths.iter().map(|item| {
        let normalized = normalize_path(&item.path, ctx).unwrap_or_else(|_| item.path.trim().to_string());
        let file = Path::new(&normalized);
        let layout = path_layout(&normalized).unwrap_or_default();
        let isolated = ctx.accounts.iter().filter_map(|account| {
            let uid = account_uid(account);
            if uid.is_empty() { return None; }
            let target = ctx.isolation_root().join(&uid).join(&layout);
            if !target.exists() { return None; }
            Some(json!({
                "uid": uid,
                "label": account::account_display_name(account),
                "bytes": path_size(&target),
            }))
        }).collect::<Vec<_>>();
        let backup_count = ctx.accounts.iter().map(|account| {
            let uid = account_uid(account);
            let root = ctx.backup_root().join(&uid);
            if !root.is_dir() { return 0usize; }
            std::fs::read_dir(&root).map(|entries| {
                entries.flatten().filter(|e| e.path().join(&layout).exists()).count()
            }).unwrap_or(0)
        }).sum::<usize>();
        json!({
            "path": item.path,
            "normalizedPath": normalized,
            "layout": layout,
            "enabled": item.enabled,
            "backupOnSwitch": item.backup_on_switch,
            "exists": file.exists(),
            "kind": if file.is_dir() { "directory" } else if file.is_file() { "file" } else { "absent" },
            "bytes": path_size(file),
            "isolated": isolated,
            "backupCount": backup_count,
        })
    }).collect();
    json!({
        "config": {
            "enabled": config.enabled,
            "paths": config.paths.iter().map(|item| json!({
                "path": item.path,
                "enabled": item.enabled,
                "backupOnSwitch": item.backup_on_switch,
            })).collect::<Vec<_>>(),
        },
        "paths": paths,
        "lastResult": read_history(&ctx.store_root).into_iter().next().unwrap_or(Value::Null),
        "isolationRoot": ctx.isolation_root().to_string_lossy(),
        "backupRoot": ctx.backup_root().to_string_lossy(),
    })
}

fn path_size(path: &Path) -> u64 {
    if path.is_file() {
        return std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    }
    if !path.is_dir() { return 0; }
    let mut total = 0u64;
    if let Ok(entries) = std::fs::read_dir(path) {
        for entry in entries.flatten() {
            total += path_size(&entry.path());
        }
    }
    total
}

pub(super) fn account_uid(account: &Value) -> String {
    account.get("uid").and_then(Value::as_str).unwrap_or_default().trim().to_string()
}

pub(super) fn account_label(ctx: &FileSwitchContext, uid: &str) -> Value {
    ctx.accounts.iter().find(|account| account_uid(account) == uid)
        .map(account::account_display_name).map(Value::String).unwrap_or(Value::Null)
}

pub(super) fn read_json(path: &Path) -> Option<Value> {
    std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok())
}

pub(super) fn read_history(store_root: &Path) -> Vec<Value> {
    let Ok(text) = std::fs::read_to_string(store_root.join(STATE_FILE)) else { return Vec::new(); };
    let Ok(value) = serde_json::from_str::<Value>(&text) else { return Vec::new(); };
    value.get("history").and_then(Value::as_array).cloned().unwrap_or_default()
}

pub(super) fn push_state(store_root: &Path, entry: &Value) {
    let mut entries = read_history(store_root);
    entries.insert(0, entry.clone());
    entries.truncate(STATE_HISTORY_LIMIT);
    let payload = json!({ "version": 3, "history": entries });
    if let Ok(text) = serde_json::to_string_pretty(&payload) {
        let _ = atomic_write(&store_root.join(STATE_FILE), &text);
    }
}

pub(super) fn validate_uid(uid: &str) -> Result<String, String> {
    let trimmed = uid.trim();
    if trimmed.is_empty() { return Err("缺少账号 uid".to_string()); }
    if trimmed.len() > 128
        || !trimmed.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_') {
        return Err(format!("账号 uid 含非法字符或过长：{trimmed}"));
    }
    Ok(trimmed.to_string())
}
