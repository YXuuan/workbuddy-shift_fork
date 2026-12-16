//! 移动隔离口径测试：全部在工作区 `.workbuddy_temp/test-fixtures` 下造数。

use super::apply::cleanup_backups_now;
use super::*;
use serde_json::json;

struct Fixture {
    base: PathBuf,
    ctx: FileSwitchContext,
    live: PathBuf,
}

impl Fixture {
    fn new(name: &str) -> Self {
        // 用 ancestors() 取规范化的 workspace 根，避免路径里残留 `..`：
        // path_layout() 明确拒绝 ParentDir，fixture 若带 `..` 会让被测逻辑判 skipped。
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .ancestors()
            .nth(2)
            .expect("定位 workspace 根目录")
            .to_path_buf();
        let base = workspace
            .join(".workbuddy_temp")
            .join("test-fixtures")
            .join(format!("file-switch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("建 fixture 根");
        let store = base.join(".workbuddy-shift");
        let home = base.join("home");
        std::fs::create_dir_all(&store).expect("建 store");
        std::fs::create_dir_all(&home).expect("建 home");
        let live = base.join("app");
        std::fs::create_dir_all(&live).expect("建 live 目录");
        std::fs::write(live.join("app-config.json"), "A-config").expect("建 live 文件");
        let ctx = FileSwitchContext {
            accounts: vec![
                json!({ "id": "a1", "uid": "uid-a", "email": "a@example.com", "variant": "cn" }),
                json!({ "id": "b1", "uid": "uid-b", "email": "b@example.com", "variant": "cn" }),
            ],
            store_root: store,
            home,
        };
        Self { base, ctx, live }
    }

    fn set_config(&self, backup: bool, retention: u32) {
        let config = FileSwitchConfig {
            enabled: true,
            paths: vec![FileSwitchPath {
                path: self.live.to_string_lossy().to_string(),
                enabled: true,
                backup_on_switch: backup,
                backup_retention_days: retention,
            }],
        };
        save_config(&self.ctx.store_root, &config).expect("保存配置");
    }

    fn isolated(&self, uid: &str) -> PathBuf {
        let layout = path_layout(&self.live.to_string_lossy()).unwrap();
        self.ctx.isolation_root().join(uid).join(layout)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

#[test]
fn path_layout_keeps_structure_and_rejects_traversal() {
    assert!(path_layout("relative/path").is_err());
    if cfg!(windows) {
        // Windows 的 Path::is_absolute() 不认 Unix 绝对路径，故按平台分别断言。
        assert_eq!(path_layout(r"C:\Users\me\.workbuddy\app").unwrap(), "C/Users/me/.workbuddy/app");
        assert!(path_layout(r"C:\me\..\evil").is_err());
        assert_eq!(path_layout(r"\\server\share\dir").unwrap(), "server/share/dir");
    } else {
        assert_eq!(path_layout("/home/me/.workbuddy/app").unwrap(), "home/me/.workbuddy/app");
        assert!(path_layout("/home/me/../evil").is_err());
    }
}

#[test]
fn config_roundtrip_with_new_fields() {
    let fixture = Fixture::new("config");
    fixture.set_config(true, 7);
    let loaded = load_config(&fixture.ctx.store_root);
    assert!(loaded.enabled);
    assert_eq!(loaded.paths.len(), 1);
    assert!(loaded.paths[0].backup_on_switch);
    assert_eq!(loaded.paths[0].backup_retention_days, 7);
    assert_eq!(load_config(&fixture.ctx.store_root), loaded);
}

#[test]
fn defaults_retention_30_and_backup_off() {
    let fixture = Fixture::new("defaults");
    let loaded = load_config(&fixture.ctx.store_root);
    assert!(!loaded.enabled);
    let path = FileSwitchPath::new(fixture.live.to_string_lossy().to_string());
    assert!(!path.backup_on_switch);
    assert_eq!(path.backup_retention_days, 30);
}

#[test]
fn normalize_rejects_self_and_isolation() {
    let fixture = Fixture::new("normalize");
    assert!(normalize_path("  ", &fixture.ctx).is_err());
    assert!(normalize_path("relative.json", &fixture.ctx).is_err());
    let store_child = fixture.ctx.store_root.join("backups").join("x");
    assert!(normalize_path(&store_child.to_string_lossy(), &fixture.ctx).is_err());
    let iso_child = fixture.ctx.isolation_root().join("uid-a").join("x");
    assert!(normalize_path(&iso_child.to_string_lossy(), &fixture.ctx).is_err());
    assert!(normalize_path(&fixture.live.to_string_lossy(), &fixture.ctx).is_ok());
}

#[test]
fn switch_moves_out_source_and_restores_target() {
    let fixture = Fixture::new("roundtrip");
    fixture.set_config(false, 30);

    // 账号 A：先手动移入隔离区
    let manual = capture_now(&fixture.ctx, "uid-a");
    assert_eq!(manual["status"], "synced");
    assert!(fixture.isolated("uid-a").join("app-config.json").is_file());
    assert!(!fixture.live.join("app-config.json").exists());

    // 账号 B 的内容放到原路径，再移入 B 的隔离区。
    // 注意：上一步移动的是整个 live 目录，原路径已不存在，需先重建目录再写入。
    std::fs::create_dir_all(&fixture.live).unwrap();
    std::fs::write(fixture.live.join("app-config.json"), "B-config").unwrap();
    capture_now(&fixture.ctx, "uid-b");
    assert!(fixture.isolated("uid-b").join("app-config.json").is_file());

    // 从 A 切到 B：B 的内容移回原路径
    let switched = switch_on_switch(&fixture.ctx, "uid-a", "uid-b", true);
    assert_eq!(switched["status"], "synced");
    assert_eq!(std::fs::read_to_string(fixture.live.join("app-config.json")).unwrap(), "B-config");
    assert!(!fixture.isolated("uid-b").join("app-config.json").exists());
}

#[test]
fn switching_to_unknown_account_leaves_path_empty() {
    let fixture = Fixture::new("unknown-account");
    fixture.set_config(false, 30);
    capture_now(&fixture.ctx, "uid-a");
    assert!(!fixture.live.join("app-config.json").exists());

    // uid-b 从没用过：隔离区没有内容 → 原路径保持空，不删不报错
    let switched = switch_on_switch(&fixture.ctx, "uid-a", "uid-b", true);
    assert_eq!(switched["status"], "skipped");
    assert!(!fixture.live.join("app-config.json").exists());
    assert!(fixture.isolated("uid-a").join("app-config.json").is_file());
}

#[test]
fn backup_on_switch_creates_snapshot_with_layout() {
    let fixture = Fixture::new("backup");
    fixture.set_config(true, 30);
    std::fs::write(fixture.live.join("app-config.json"), "A-live").unwrap();
    let switched = switch_on_switch(&fixture.ctx, "uid-a", "uid-b", true);
    assert_eq!(switched["status"], "synced");
    let layout = path_layout(&fixture.live.to_string_lossy()).unwrap();
    let uid_root = fixture.ctx.backup_root().join("uid-a");
    let batch = std::fs::read_dir(&uid_root).unwrap().next().unwrap().unwrap();
    let backup = batch.path().join(&layout).join("app-config.json");
    assert_eq!(std::fs::read_to_string(backup).unwrap(), "A-live");
}

#[test]
fn cleanup_removes_expired_backups() {
    let fixture = Fixture::new("cleanup");
    fixture.set_config(true, 1);
    let layout = path_layout(&fixture.live.to_string_lossy()).unwrap();
    let uid_root = fixture.ctx.backup_root().join("uid-a");
    let old = uid_root.join("20000101-000000").join(&layout);
    std::fs::create_dir_all(&old).unwrap();
    std::fs::write(old.join("app-config.json"), "old").unwrap();
    let removed = cleanup_backups_now(&fixture.ctx);
    assert_eq!(removed["status"], "ok");
    assert!(removed["removed"].as_u64().unwrap() >= 1);
    assert!(!uid_root.join("20000101-000000").exists());
}

#[test]
fn zero_retention_never_deletes() {
    let fixture = Fixture::new("never-delete");
    fixture.set_config(true, 0);
    let layout = path_layout(&fixture.live.to_string_lossy()).unwrap();
    let uid_root = fixture.ctx.backup_root().join("uid-a");
    let old = uid_root.join("20000101-000000").join(&layout);
    std::fs::create_dir_all(&old).unwrap();
    let removed = cleanup_backups_now(&fixture.ctx);
    assert_eq!(removed["removed"].as_u64().unwrap(), 0);
    assert!(old.exists());
}

#[test]
fn directory_moves_whole_tree() {
    let fixture = Fixture::new("directory");
    fixture.set_config(false, 30);
    std::fs::create_dir_all(fixture.live.join("nested")).unwrap();
    std::fs::write(fixture.live.join("nested").join("deep.json"), "deep").unwrap();
    capture_now(&fixture.ctx, "uid-a");
    assert!(fixture.isolated("uid-a").join("nested").join("deep.json").is_file());
    assert!(!fixture.live.join("nested").exists());
}

#[test]
fn per_path_failure_does_not_block() {
    let fixture = Fixture::new("partial");
    fixture.set_config(false, 30);
    let missing = fixture.base.join("不存在的文件.json");
    let mut config = load_config(&fixture.ctx.store_root);
    config.paths.push(FileSwitchPath::new(missing.to_string_lossy().to_string()));
    save_config(&fixture.ctx.store_root, &config).unwrap();
    // 为 B 准备内容
    std::fs::write(fixture.live.join("app-config.json"), "B").unwrap();
    capture_now(&fixture.ctx, "uid-b");
    // A 的原路径为空，切 A→B 仍应把 B 的内容移回
    let switched = switch_on_switch(&fixture.ctx, "uid-a", "uid-b", true);
    let reports = switched["paths"].as_array().unwrap();
    assert_eq!(reports.len(), 2);
    let missing_report = reports.iter()
        .find(|item| item["path"].as_str() == Some(missing.to_string_lossy().as_ref())).unwrap();
    assert_eq!(missing_report["status"], "skipped");
    assert_eq!(std::fs::read_to_string(fixture.live.join("app-config.json")).unwrap(), "B");
}

#[test]
fn disabled_config_writes_no_history() {
    let fixture = Fixture::new("disabled");
    let result = switch_on_switch(&fixture.ctx, "uid-a", "uid-b", true);
    assert_eq!(result["status"], "disabled");
    assert!(read_history(&fixture.ctx.store_root).is_empty());
}
