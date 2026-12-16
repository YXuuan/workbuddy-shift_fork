//! 执行：保存源账号快照 → 还原目标账号快照 → 留痕。
//!
//! 三条硬口径：
//! - 按文件独立处理，任一文件失败不阻断切号，结论进报告；
//! - 覆盖 / 删除前一定先备份现场到 `conflicts/`，备份失败则**零覆盖、零删除**；
//! - 每次真正执行（配置开启）都写一条历史，自动 / 手动都留痕。

use super::*;
use crate::modules::config::atomic_write_bytes;
use serde_json::json;
use std::path::{Component, Path, PathBuf};

/// 切号钩子：**所有切号都执行**（用户确认口径）。`restart` 只影响提示文案，不影响执行。
pub fn switch_on_switch(
    ctx: &FileSwitchContext,
    source_uid: &str,
    target_uid: &str,
    restart: bool,
) -> Value {
    let config = load_config(&ctx.store_root);
    if !config.enabled || config.paths.iter().all(|item| !item.enabled) {
        return json!({ "status": "disabled", "reason": "切号文件切换未启用" });
    }
    let source_uid = match validate_uid(source_uid) {
        Ok(uid) => uid,
        Err(error) => return record(ctx, source_uid, target_uid, "skipped", Some(&error), vec![], restart),
    };
    let target_uid = match validate_uid(target_uid) {
        Ok(uid) => uid,
        Err(error) => return record(ctx, &source_uid, target_uid, "skipped", Some(&error), vec![], restart),
    };
    if source_uid == target_uid {
        return record(
            ctx,
            &source_uid,
            &target_uid,
            "skipped",
            Some("源账号与目标账号相同"),
            vec![],
            restart,
        );
    }
    let now = now_ms();
    let stamp = timestamp_id(now);
    let mut reports = Vec::new();
    for item in config.paths.iter().filter(|item| item.enabled) {
        let normalized = match normalize_path(&item.path, &ctx.store_root) {
            Ok(path) => path,
            Err(error) => {
                reports.push(json!({
                    "path": item.path,
                    "status": "skipped",
                    "reason": error,
                    "capture": { "status": "skipped" },
                    "restore": { "status": "skipped" },
                }));
                continue;
            }
        };
        let hash = path_hash(&normalized);
        let capture = capture_one(ctx, &source_uid, &normalized, &hash, &stamp);
        let restore = restore_one(ctx, &target_uid, &normalized, &hash, &stamp);
        let status = combine_status(&capture, &restore);
        reports.push(json!({
            "path": item.path,
            "normalizedPath": normalized,
            "hash": hash,
            "status": status,
            "reason": first_reason(&capture, &restore),
            "capture": capture,
            "restore": restore,
        }));
    }
    record(ctx, &source_uid, &target_uid, overall_status(&reports), None, reports, restart)
}

/// 手动保存当前文件内容到指定账号（设置页「立即保存」按钮）。
pub fn capture_now(ctx: &FileSwitchContext, uid: &str) -> Value {
    let config = load_config(&ctx.store_root);
    let uid = match validate_uid(uid) {
        Ok(uid) => uid,
        Err(error) => return json!({ "status": "failed", "reason": error, "paths": [] }),
    };
    let now = now_ms();
    let stamp = timestamp_id(now);
    let mut reports = Vec::new();
    for item in config.paths.iter().filter(|item| item.enabled) {
        let normalized = match normalize_path(&item.path, &ctx.store_root) {
            Ok(path) => path,
            Err(error) => {
                reports.push(json!({ "path": item.path, "status": "skipped", "reason": error }));
                continue;
            }
        };
        let hash = path_hash(&normalized);
        let report = capture_one(ctx, &uid, &normalized, &hash, &stamp);
        let status = report
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("failed")
            .to_string();
        reports.push(json!({
            "path": item.path,
            "normalizedPath": normalized,
            "hash": hash,
            "status": status,
            "reason": report.get("reason").cloned().unwrap_or(Value::Null),
            "capture": report,
        }));
    }
    let status = overall_status(&reports);
    let entry = json!({
        "at": now,
        "trigger": "manual",
        "status": status,
        "targetUid": uid,
        "restarted": Value::Null,
        "paths": reports,
    });
    push_state(&ctx.store_root, &entry);
    json!({
        "status": status,
        "uid": uid,
        "label": account_label(ctx, &uid),
        "paths": reports,
        "at": now,
    })
}

/// 保存 live 文件到 `uid` 的快照槽。
fn capture_one(
    ctx: &FileSwitchContext,
    uid: &str,
    normalized: &str,
    hash: &str,
    stamp: &str,
) -> Value {
    let file = Path::new(normalized);
    if !file.is_file() {
        return json!({ "status": "skipped", "reason": "文件不存在或不是普通文件", "path": normalized });
    }
    let bytes = match std::fs::read(file) {
        Ok(bytes) => bytes,
        Err(error) => {
            return json!({ "status": "failed", "reason": format!("读取文件失败：{error}"), "path": normalized })
        }
    };
    let content_hash = bytes_hash(&bytes);
    let dir = ctx.backup_root().join(uid).join(hash);
    let current = dir.join("current.bin");
    if let Some(meta) = read_json(&dir.join("meta.json")) {
        let saved_hash = meta.get("contentHash").and_then(Value::as_str).unwrap_or_default();
        if saved_hash == content_hash && current.is_file() {
            return json!({
                "status": "unchanged",
                "path": normalized,
                "contentHash": content_hash,
                "snapshot": current.to_string_lossy(),
            });
        }
    }
    if let Err(error) = archive_current(&dir, stamp) {
        return json!({
            "status": "failed",
            "reason": format!("归档上一份快照失败（未写入新快照）：{error}"),
            "path": normalized,
        });
    }
    if let Err(error) = write_snapshot(&dir, &bytes, &content_hash, normalized, uid) {
        return json!({
            "status": "failed",
            "reason": format!("保存快照失败：{error}"),
            "path": normalized,
        });
    }
    json!({
        "status": "saved",
        "path": normalized,
        "contentHash": content_hash,
        "snapshot": current.to_string_lossy(),
    })
}

/// 从 `uid` 的快照还原到 live 文件；无快照时备份现场后删除文件。
fn restore_one(
    ctx: &FileSwitchContext,
    uid: &str,
    normalized: &str,
    hash: &str,
    stamp: &str,
) -> Value {
    let file = Path::new(normalized);
    let dir = ctx.backup_root().join(uid).join(hash);
    let current = dir.join("current.bin");
    if !current.is_file() {
        if !file.exists() {
            return json!({
                "status": "unchanged",
                "path": normalized,
                "reason": "目标账号无快照且本机文件不存在",
            });
        }
        let bytes = match std::fs::read(file) {
            Ok(bytes) => bytes,
            Err(error) => {
                return json!({ "status": "failed", "path": normalized, "reason": format!("读取现场文件失败（未删除）：{error}") })
            }
        };
        let backup = match backup_conflict(ctx, stamp, hash, normalized, &bytes, uid, "目标账号无快照") {
            Ok(backup) => backup,
            Err(error) => {
                return json!({ "status": "failed", "path": normalized, "reason": format!("备份现场失败（未删除文件）：{error}") })
            }
        };
        if let Err(error) = std::fs::remove_file(file) {
            return json!({
                "status": "failed",
                "path": normalized,
                "reason": format!("删除文件失败（现场已备份到 {}）：{error}", backup.display()),
                "backup": backup.to_string_lossy(),
            });
        }
        return json!({
            "status": "removed",
            "path": normalized,
            "reason": "目标账号无快照，已备份现场并删除该文件",
            "backup": backup.to_string_lossy(),
        });
    }
    let bytes = match std::fs::read(&current) {
        Ok(bytes) => bytes,
        Err(error) => {
            return json!({ "status": "failed", "path": normalized, "reason": format!("读取快照失败（未改动文件）：{error}") })
        }
    };
    let meta = match read_json(&dir.join("meta.json")) {
        Some(meta) => meta,
        None => {
            return json!({ "status": "failed", "path": normalized, "reason": "快照清单缺失，未改动本机文件" })
        }
    };
    let saved_hash = meta.get("contentHash").and_then(Value::as_str).unwrap_or_default();
    if saved_hash != bytes_hash(&bytes) {
        return json!({
            "status": "failed",
            "path": normalized,
            "reason": "快照内容校验失败（哈希不符），未改动本机文件",
        });
    }
    let live = if file.is_file() {
        match std::fs::read(file) {
            Ok(bytes) => Some(bytes),
            Err(error) => {
                return json!({ "status": "failed", "path": normalized, "reason": format!("读取本机文件失败（未覆盖）：{error}") })
            }
        }
    } else {
        None
    };
    if live.as_deref().is_some_and(|bytes| bytes_hash(bytes) == saved_hash) {
        return json!({
            "status": "unchanged",
            "path": normalized,
            "reason": "本机文件已与目标账号快照一致",
            "snapshot": current.to_string_lossy(),
        });
    }
    let backup = if let Some(bytes) = live.as_deref() {
        match backup_conflict(ctx, stamp, hash, normalized, bytes, uid, "恢复前现场") {
            Ok(backup) => Some(backup),
            Err(error) => {
                return json!({ "status": "failed", "path": normalized, "reason": format!("备份现场失败（未覆盖文件）：{error}") })
            }
        }
    } else {
        None
    };
    if let Some(parent) = file.parent() {
        if let Err(error) = std::fs::create_dir_all(parent) {
            return json!({ "status": "failed", "path": normalized, "reason": format!("创建目录失败：{error}") });
        }
    }
    if let Err(error) = atomic_write_bytes(file, &bytes) {
        return json!({
            "status": "failed",
            "path": normalized,
            "reason": format!("写入文件失败（现场已备份）：{error}"),
            "backup": backup.map(|path| path.to_string_lossy().to_string()).unwrap_or_default(),
        });
    }
    json!({
        "status": "restored",
        "path": normalized,
        "contentHash": saved_hash,
        "snapshot": current.to_string_lossy(),
        "backup": backup.map(|path| path.to_string_lossy().to_string()).unwrap_or_default(),
    })
}

/// 把上一份 `current.bin` + `meta.json` 移入 `history/`；任一步失败都返回错误，不写新快照。
fn archive_current(dir: &Path, stamp: &str) -> Result<(), String> {
    let current = dir.join("current.bin");
    if !current.is_file() {
        return Ok(());
    }
    let history = dir.join("history");
    std::fs::create_dir_all(&history).map_err(|error| format!("创建 history 目录失败：{error}"))?;
    let bin = unique_path(&history, stamp, "bin")?;
    std::fs::rename(&current, &bin).map_err(|error| format!("移动旧快照失败：{error}"))?;
    let meta_src = dir.join("meta.json");
    if meta_src.is_file() {
        let meta_dest = bin.with_extension("meta.json");
        std::fs::rename(&meta_src, &meta_dest)
            .map_err(|error| format!("移动旧快照清单失败：{error}"))?;
    }
    Ok(())
}

fn unique_path(parent: &Path, base: &str, ext: &str) -> Result<PathBuf, String> {
    for attempt in 0..8 {
        let name = if attempt == 0 {
            format!("{base}.{ext}")
        } else {
            format!("{base}-{attempt}.{ext}")
        };
        let candidate = parent.join(name);
        match std::fs::OpenOptions::new().create_new(true).write(true).open(&candidate) {
            Ok(file) => {
                drop(file);
                return Ok(candidate);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("创建 {} 失败：{error}", candidate.display())),
        }
    }
    Err(format!("创建历史快照失败：{parent:?} 下连续 8 次撞名"))
}

fn write_snapshot(
    dir: &Path,
    bytes: &[u8],
    content_hash: &str,
    path: &str,
    uid: &str,
) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|error| format!("创建快照目录失败：{error}"))?;
    atomic_write_bytes(&dir.join("current.bin"), bytes)
        .map_err(|error| format!("写入快照失败：{error}"))?;
    let meta = json!({
        "version": 1,
        "path": path,
        "uid": uid,
        "contentHash": content_hash,
        "bytes": bytes.len(),
        "savedAt": now_ms(),
    });
    let text = serde_json::to_string_pretty(&meta).map_err(|error| error.to_string())?;
    atomic_write(&dir.join("meta.json"), &text)
        .map_err(|error| format!("写入快照清单失败：{error}"))?;
    Ok(())
}

/// 覆盖 / 删除前的现场备份：`backups/file-switch/conflicts/<stamp>/<hash>.bin`。
fn backup_conflict(
    ctx: &FileSwitchContext,
    stamp: &str,
    hash: &str,
    path: &str,
    bytes: &[u8],
    uid: &str,
    reason: &str,
) -> Result<PathBuf, String> {
    let root = ctx.backup_root().join("conflicts");
    std::fs::create_dir_all(&root).map_err(|error| format!("创建冲突备份目录失败：{error}"))?;
    let dir = unique_dir(&root, stamp)?;
    atomic_write_bytes(&dir.join(format!("{hash}.bin")), bytes)
        .map_err(|error| format!("备份现场文件失败：{error}"))?;
    let meta = json!({
        "path": path,
        "hash": hash,
        "uid": uid,
        "reason": reason,
        "bytes": bytes.len(),
        "contentHash": bytes_hash(bytes),
        "at": now_ms(),
    });
    let text = serde_json::to_string_pretty(&meta).map_err(|error| error.to_string())?;
    atomic_write(&dir.join("meta.json"), &text)
        .map_err(|error| format!("写入现场备份清单失败：{error}"))?;
    Ok(dir)
}

fn unique_dir(parent: &Path, base: &str) -> Result<PathBuf, String> {
    for attempt in 0..8 {
        let name = if attempt == 0 {
            base.to_string()
        } else {
            format!("{base}-{attempt}")
        };
        let candidate = parent.join(name);
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("创建目录失败：{error}")),
        }
    }
    Err("冲突备份目录连续 8 次撞名，已停止操作".to_string())
}

fn combine_status(capture: &Value, restore: &Value) -> &'static str {
    // 必须映射成静态字面量：直接返回 `as_str()` 的借用会把闭包参数的生命周期
    // 泄漏到返回值，触发 `lifetime may not live long enough`。
    fn status_of(report: &Value) -> &'static str {
        match report.get("status").and_then(Value::as_str) {
            Some("saved") => "saved",
            Some("restored") => "restored",
            Some("removed") => "removed",
            Some("unchanged") => "unchanged",
            Some("skipped") => "skipped",
            Some("failed") => "failed",
            Some("partial") => "partial",
            Some("synced") => "synced",
            _ => "failed",
        }
    }
    let (capture, restore) = (status_of(capture), status_of(restore));
    if capture == "failed" || restore == "failed" {
        return if capture == "saved" || restore == "restored" || restore == "removed" {
            "partial"
        } else {
            "failed"
        };
    }
    if restore == "restored" || restore == "removed" || capture == "saved" {
        "synced"
    } else {
        "unchanged"
    }
}

fn first_reason(capture: &Value, restore: &Value) -> Value {
    for report in [capture, restore] {
        if let Some(reason) = report.get("reason") {
            if !reason.is_null() {
                return reason.clone();
            }
        }
    }
    Value::Null
}

fn overall_status(reports: &[Value]) -> &'static str {
    let has = |wanted: &str| {
        reports
            .iter()
            .any(|item| item.get("status").and_then(Value::as_str) == Some(wanted))
    };
    if has("synced") && has("failed") {
        "partial"
    } else if has("synced") {
        "synced"
    } else if has("failed") {
        "failed"
    } else if has("unchanged") {
        "unchanged"
    } else if reports.is_empty() {
        "skipped"
    } else {
        "skipped"
    }
}

fn record(
    ctx: &FileSwitchContext,
    source_uid: &str,
    target_uid: &str,
    status: &str,
    reason: Option<&str>,
    reports: Vec<Value>,
    restart: bool,
) -> Value {
    let note = if restart {
        None
    } else {
        Some("客户端未重启：运行中的客户端可能把文件内容改回")
    };
    let counts = json!({
        "synced": reports.iter().filter(|item| item.get("status").and_then(Value::as_str) == Some("synced")).count(),
        "unchanged": reports.iter().filter(|item| item.get("status").and_then(Value::as_str) == Some("unchanged")).count(),
        "skipped": reports.iter().filter(|item| item.get("status").and_then(Value::as_str) == Some("skipped")).count(),
        "failed": reports.iter().filter(|item| item.get("status").and_then(Value::as_str) == Some("failed")).count(),
        "partial": reports.iter().filter(|item| item.get("status").and_then(Value::as_str) == Some("partial")).count(),
    });
    let entry = json!({
        "at": now_ms(),
        "trigger": "auto",
        "status": status,
        "reason": reason,
        "note": note,
        "source": { "uid": source_uid, "label": account_label(ctx, source_uid) },
        "targetUid": target_uid,
        "targetLabel": account_label(ctx, target_uid),
        "restarted": restart,
        "paths": reports,
        "counts": counts,
    });
    push_state(&ctx.store_root, &entry);
    json!({
        "status": status,
        "reason": reason,
        "note": note,
        "restarted": restart,
        "paths": reports,
        "counts": counts,
    })
}

/// 秒级时间戳（UTC）：`YYYYMMDD-HHMMSS`，撞名由 `unique_path` / `unique_dir` 加序号。
fn timestamp_id(ms: i64) -> String {
    let secs = ms / 1000;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// 防御性：快照目录名只允许 Normal 组件（路径 hash 是纯 hex，这里守住未来改动）。
#[allow(dead_code)]
fn safe_hex(name: &str) -> bool {
    !name.is_empty()
        && !Path::new(name)
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
}
