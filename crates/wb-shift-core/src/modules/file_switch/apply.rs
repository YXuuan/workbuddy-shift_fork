//! 执行：移动隔离（切走移出 → 切回移回）+ 可选切换时备份 + 过期清理 + 留痕。
//!
//! 三条硬口径：
//! - 按路径独立处理，任一失败不阻断切号，结论进报告；
//! - 移动以整份文件 / 整个目录为单位；同盘 `rename`（毫秒级），跨盘「复制→校验→删源」；
//! - 目标账号无隔离数据时原路径保持空，不删任何东西；`backupOnSwitch` 只影响切走前是否留备份。

use super::*;
use serde_json::json;
use std::path::Path;

/// 切号钩子：**所有切号都执行**。`restart` 只影响提示文案，不影响执行。
///
/// 每个路径：若开启 backupOnSwitch 先备份当前内容；再把原路径移入源账号隔离区；
/// 最后把目标账号隔离区的内容移回原路径（没有则保持空）。随后清理过期备份。
pub fn switch_on_switch(
    ctx: &FileSwitchContext,
    source_uid: &str,
    target_uid: &str,
    restart: bool,
) -> Value {
    let config = load_config(&ctx.store_root);
    if !config.enabled || config.paths.iter().all(|item| !item.enabled) {
        return json!({ "status": "disabled", "reason": "切号文件隔离未启用" });
    }
    let source_uid = match validate_uid(source_uid) {
        Ok(uid) => uid,
        Err(error) => return record(ctx, source_uid, target_uid, "skipped", Some(&error), vec![], restart, 0),
    };
    let target_uid = match validate_uid(target_uid) {
        Ok(uid) => uid,
        Err(error) => return record(ctx, &source_uid, target_uid, "skipped", Some(&error), vec![], restart, 0),
    };
    if source_uid == target_uid {
        return record(ctx, &source_uid, &target_uid, "skipped",
            Some("源账号与目标账号相同"), vec![], restart, 0);
    }
    let now = now_ms();
    let stamp = timestamp_id(now);
    let mut reports = Vec::new();
    for item in config.paths.iter().filter(|item| item.enabled) {
        let normalized = match normalize_path(&item.path, ctx) {
            Ok(path) => path,
            Err(error) => {
                reports.push(json!({
                    "path": item.path, "status": "skipped", "reason": error,
                    "backupOnSwitch": item.backup_on_switch,
                }));
                continue;
            }
        };
        let layout = match path_layout(&normalized) {
            Ok(layout) => layout,
            Err(error) => {
                reports.push(json!({
                    "path": item.path, "status": "skipped", "reason": error,
                    "backupOnSwitch": item.backup_on_switch,
                }));
                continue;
            }
        };
        let out = move_out(ctx, &source_uid, &normalized, &layout, item.backup_on_switch, &stamp);
        let into = move_in(ctx, &target_uid, &normalized, &layout);
        let status = combine_status(&out, &into);
        reports.push(json!({
            "path": item.path,
            "normalizedPath": normalized,
            "layout": layout,
            "status": status,
            "backupOnSwitch": item.backup_on_switch,
            "backupRetentionDays": item.backup_retention_days,
            "reason": first_reason(&out, &into),
            "moveOut": out,
            "moveIn": into,
        }));
    }
    // 切号时顺带清理过期备份（每行独立保留天数）
    let cleaned = cleanup_expired_backups(ctx, &config, now);
    record(ctx, &source_uid, &target_uid, overall_status(&reports), None, reports, restart, cleaned)
}

/// 手动把当前原路径移入指定账号隔离区（设置页「立即保存」）。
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
        let normalized = match normalize_path(&item.path, ctx) {
            Ok(path) => path,
            Err(error) => {
                reports.push(json!({ "path": item.path, "status": "skipped", "reason": error }));
                continue;
            }
        };
        let layout = match path_layout(&normalized) {
            Ok(layout) => layout,
            Err(error) => {
                reports.push(json!({ "path": item.path, "status": "skipped", "reason": error }));
                continue;
            }
        };
        let report = move_out(ctx, &uid, &normalized, &layout, item.backup_on_switch, &stamp);
        let status = report.get("status").and_then(Value::as_str).unwrap_or("failed").to_string();
        reports.push(json!({
            "path": item.path,
            "normalizedPath": normalized,
            "layout": layout,
            "status": status,
            "backupOnSwitch": item.backup_on_switch,
            "reason": report.get("reason").cloned().unwrap_or(Value::Null),
            "moveOut": report,
        }));
    }
    let status = overall_status(&reports);
    let entry = json!({
        "at": now, "trigger": "manual", "status": status,
        "targetUid": uid, "restarted": Value::Null, "paths": reports,
    });
    push_state(&ctx.store_root, &entry);
    json!({
        "status": status, "uid": uid, "label": account_label(ctx, &uid),
        "paths": reports, "at": now,
    })
}

/// 手动清理过期备份（设置页按钮）。返回删除的备份目录数。
pub fn cleanup_backups_now(ctx: &FileSwitchContext) -> Value {
    let config = load_config(&ctx.store_root);
    let removed = cleanup_expired_backups(ctx, &config, now_ms());
    json!({ "status": "ok", "removed": removed, "at": now_ms() })
}

/// 切走：可选备份 → 把原路径整体移入 `隔离根/<uid>/<layout>`。
fn move_out(
    ctx: &FileSwitchContext,
    uid: &str,
    normalized: &str,
    layout: &str,
    backup: bool,
    stamp: &str,
) -> Value {
    let source = Path::new(normalized);
    if !source.exists() {
        return json!({ "status": "skipped", "reason": "原路径不存在", "path": normalized });
    }
    let target = ctx.isolation_root().join(uid).join(layout);
    if target.exists() {
        return json!({
            "status": "skipped",
            "reason": "该账号隔离区已有同名内容（请先手工确认，避免覆盖）",
            "path": normalized,
            "isolated": target.to_string_lossy(),
        });
    }
    // 可选备份：把当前内容复制到备份区（保留完整结构 + 时间戳批次）
    let backup_path = if backup {
        let dest = ctx.backup_root().join(uid).join(stamp).join(layout);
        match copy_path(source, &dest) {
            Ok(()) => Some(dest.to_string_lossy().to_string()),
            Err(error) => {
                return json!({
                    "status": "failed",
                    "reason": format!("切换时备份失败（未移动任何内容）：{error}"),
                    "path": normalized,
                });
            }
        }
    } else {
        None
    };
    match move_path(source, &target) {
        Ok(action) => json!({
            "status": "moved",
            "path": normalized,
            "isolated": target.to_string_lossy(),
            "action": action,
            "backup": backup_path,
        }),
        Err(error) => json!({
            "status": "failed",
            "reason": format!("移出失败（原路径未改动）：{error}"),
            "path": normalized,
            "backup": backup_path,
        }),
    }
}

/// 切回：把 `隔离根/<uid>/<layout>` 整体移回原路径。无隔离数据时保持空。
fn move_in(ctx: &FileSwitchContext, uid: &str, normalized: &str, layout: &str) -> Value {
    let source = ctx.isolation_root().join(uid).join(layout);
    if !source.exists() {
        return json!({
            "status": "skipped",
            "reason": "目标账号尚无该路径的隔离数据，原路径保持空",
            "path": normalized,
        });
    }
    let target = Path::new(normalized);
    if target.exists() {
        return json!({
            "status": "skipped",
            "reason": "原路径已有内容（可能被客户端重建），未覆盖；请手工确认",
            "path": normalized,
            "isolated": source.to_string_lossy(),
        });
    }
    match move_path(&source, target) {
        Ok(action) => json!({
            "status": "restored",
            "path": normalized,
            "isolated": source.to_string_lossy(),
            "action": action,
        }),
        Err(error) => json!({
            "status": "failed",
            "reason": format!("移回失败（隔离区内容未改动）：{error}"),
            "path": normalized,
        }),
    }
}

/// 移动文件或整个目录：同盘 rename；跨盘则复制→校验→删源。
fn move_path(source: &Path, target: &Path) -> Result<&'static str, String> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("创建目标父目录失败：{error}"))?;
    }
    match std::fs::rename(source, target) {
        Ok(()) => return Ok("rename"),
        Err(error) => {
            // 同盘 rename 失败多为占用/权限，不做复制删除兜底（避免半移动现场）
            if same_root(source, target) {
                return Err(format!("移动失败（可能被占用或权限不足）：{} → {}（{error}）",
                    source.display(), target.display()));
            }
        }
    }
    // 跨盘：复制 → 校验 → 删源
    copy_path(source, target)?;
    if !path_equivalent(source, target) {
        let _ = remove_path(target);
        return Err(format!("跨盘复制校验失败，已回滚：{} → {}", source.display(), target.display()));
    }
    remove_path(source)?;
    Ok("copy-remove")
}

fn same_root(a: &Path, b: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        fn prefix(p: &Path) -> Vec<u16> {
            let root = p.ancestors().last().unwrap_or(p);
            root.as_os_str().encode_wide().collect()
        }
        prefix(a) == prefix(b)
    }
    #[cfg(not(windows))]
    {
        let _ = (a, b);
        true
    }
}

/// 递归复制文件或目录（内容级）。
fn copy_path(source: &Path, target: &Path) -> Result<(), String> {
    let meta = std::fs::symlink_metadata(source)
        .map_err(|error| format!("读取源失败：{error}"))?;
    if meta.is_file() {
        if let Some(parent) = target.parent() {
            std::fs::create_dir_all(parent).map_err(|error| format!("创建父目录失败：{error}"))?;
        }
        std::fs::copy(source, target).map_err(|error| format!("复制文件失败：{error}"))?;
        return Ok(());
    }
    if meta.is_dir() {
        std::fs::create_dir_all(target).map_err(|error| format!("创建目录失败：{error}"))?;
        let entries = std::fs::read_dir(source).map_err(|error| format!("读取目录失败：{error}"))?;
        for entry in entries.flatten() {
            let name = entry.file_name();
            copy_path(&entry.path(), &target.join(name))?;
        }
        return Ok(());
    }
    Err(format!("不支持的文件类型（链接 / 特殊文件）：{}", source.display()))
}

/// 内容等价校验：文件比对字节；目录比对文件数与逐文件大小。
fn path_equivalent(a: &Path, b: &Path) -> bool {
    if a.is_file() && b.is_file() {
        return std::fs::read(a).ok() == std::fs::read(b).ok();
    }
    if a.is_dir() && b.is_dir() {
        let list = |p: &Path| -> Vec<(String, u64)> {
            let mut out = Vec::new();
            fn walk(base: &Path, dir: &Path, out: &mut Vec<(String, u64)>) {
                if let Ok(entries) = std::fs::read_dir(dir) {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        let rel = path.strip_prefix(base).unwrap_or(&path).to_string_lossy().to_string();
                        if path.is_dir() {
                            walk(base, &path, out);
                        } else if let Ok(meta) = std::fs::metadata(&path) {
                            out.push((rel, meta.len()));
                        }
                    }
                }
            }
            walk(p, p, &mut out);
            out.sort();
            out
        };
        return list(a) == list(b);
    }
    false
}

fn remove_path(path: &Path) -> Result<(), String> {
    if path.is_dir() {
        std::fs::remove_dir_all(path).map_err(|error| format!("删除源目录失败：{error}"))
    } else {
        std::fs::remove_file(path).map_err(|error| format!("删除源文件失败：{error}"))
    }
}

/// 清理过期备份：按每行路径的保留天数，删除 `备份根/<uid>/<stamp>/` 中早于阈值的批次目录。
/// 返回删除的批次数。0 天 = 永不删除。批次时间戳从目录名的 `YYYYMMDD-HHMMSS` 解析。
fn cleanup_expired_backups(ctx: &FileSwitchContext, config: &FileSwitchConfig, now: i64) -> usize {
    let mut removed = 0usize;
    let now_secs = now / 1000;
    for uid in ctx.accounts.iter().map(account_uid).filter(|uid| !uid.is_empty()) {
        let root = ctx.backup_root().join(&uid);
        let Ok(entries) = std::fs::read_dir(&root) else { continue; };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() { continue; }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else { continue; };
            let Some(batch_secs) = parse_stamp_secs(name) else { continue; };
            // 该批次里涉及的路径，取其中最小的保留天数判定（任一行要求保留就不删）
            let batch_has_path = config.paths.iter().filter(|item| item.enabled).any(|item| {
                let layout = path_layout(&item.path).unwrap_or_default();
                path.join(&layout).exists()
            });
            if !batch_has_path { continue; }
            let retention_days = config.paths.iter().filter(|item| item.enabled)
                .filter(|item| {
                    let layout = path_layout(&item.path).unwrap_or_default();
                    path.join(&layout).exists()
                })
                .map(|item| item.backup_retention_days)
                .filter(|days| *days > 0)
                .min();
            let Some(days) = retention_days else { continue; }; // 全部 0 = 永不删
            if now_secs.saturating_sub(batch_secs) > (days as i64) * 86_400
                && remove_path(&path).is_ok()
            {
                removed += 1;
            }
        }
    }
    removed
}

fn parse_stamp_secs(stamp: &str) -> Option<i64> {
    if stamp.len() < 15 || !stamp.is_ascii() { return None; }
    let prefix = &stamp[..15];
    let b = prefix.as_bytes();
    if b[8] != b'-' || !b.iter().enumerate().all(|(i, c)| i == 8 || c.is_ascii_digit()) {
        return None;
    }
    let num = |s: usize, e: usize| prefix[s..e].parse::<i64>().ok();
    let (year, month, day) = (num(0,4)?, num(4,6)?, num(6,8)?);
    let (hour, minute, second) = (num(9,11)?, num(11,13)?, num(13,15)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day)
        || hour > 23 || minute > 59 || second > 59 { return None; }
    let days = days_from_civil(year, month, day);
    Some(days * 86_400 + hour * 3600 + minute * 60 + second)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn combine_status(out: &Value, into: &Value) -> &'static str {
    fn status_of(report: &Value) -> &'static str {
        match report.get("status").and_then(Value::as_str) {
            Some("moved") => "moved",
            Some("restored") => "restored",
            Some("unchanged") => "unchanged",
            Some("skipped") => "skipped",
            Some("failed") => "failed",
            _ => "failed",
        }
    }
    let (out, into) = (status_of(out), status_of(into));
    if out == "failed" || into == "failed" {
        return if out == "moved" || into == "restored" { "partial" } else { "failed" };
    }
    // 任一侧真正发生了移动 / 移回，即为同步成功（另一侧可能本来就是空的）。
    if out == "moved" || into == "restored" { return "synced"; }
    // 两侧都无操作（例如目标账号无隔离数据、源路径也不存在）：明确记为 skipped，
    // 而不是 unchanged —— 后者会掩盖「这个路径本次什么都没做」的事实。
    if out == "skipped" && into == "skipped" { return "skipped"; }
    "unchanged"
}

fn first_reason(out: &Value, into: &Value) -> Value {
    for report in [out, into] {
        if let Some(reason) = report.get("reason") {
            if !reason.is_null() { return reason.clone(); }
        }
    }
    Value::Null
}

fn overall_status(reports: &[Value]) -> &'static str {
    let has = |wanted: &str| {
        reports.iter().any(|item| item.get("status").and_then(Value::as_str) == Some(wanted))
    };
    // capture_now 的单路径状态是 moved（手动移入隔离区），switch_on_switch 的是 synced；
    // 两者都表示成功，必须一视同仁，否则「立即移入」会永远显示 skipped。
    let synced = has("synced") || has("moved");
    if synced && has("failed") { "partial" }
    else if synced { "synced" }
    else if has("failed") { "failed" }
    else if has("unchanged") { "unchanged" }
    else { "skipped" }
}

#[allow(clippy::too_many_arguments)]
fn record(
    ctx: &FileSwitchContext,
    source_uid: &str,
    target_uid: &str,
    status: &str,
    reason: Option<&str>,
    reports: Vec<Value>,
    restart: bool,
    cleaned: usize,
) -> Value {
    let note = if restart { None } else {
        Some("客户端未重启：运行中的客户端可能把文件内容改回")
    };
    let count = |wanted: &str| {
        reports.iter().filter(|item| item.get("status").and_then(Value::as_str) == Some(wanted)).count()
    };
    let counts = json!({
        "synced": count("synced"),
        "unchanged": count("unchanged"),
        "skipped": count("skipped"),
        "failed": count("failed"),
        "partial": count("partial"),
        "backupsCleaned": cleaned,
    });
    let entry = json!({
        "at": now_ms(), "trigger": "auto", "status": status,
        "reason": reason, "note": note, "restarted": restart,
        "source": { "uid": source_uid, "label": account_label(ctx, source_uid) },
        "targetUid": target_uid, "targetLabel": account_label(ctx, target_uid),
        "paths": reports, "counts": counts,
    });
    push_state(&ctx.store_root, &entry);
    json!({
        "status": status, "reason": reason, "note": note,
        "restarted": restart, "paths": reports, "counts": counts,
    })
}

/// 秒级时间戳（UTC）：`YYYYMMDD-HHMMSS`。
fn timestamp_id(ms: i64) -> String {
    let secs = ms / 1000;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        rem / 3600, (rem % 3600) / 60, rem % 60)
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
