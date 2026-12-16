//! 文件切换口径测试：全部在工作区 `.workbuddy_temp/test-fixtures` 下造数。

use super::*;
use serde_json::json;

struct Fixture {
    base: PathBuf,
    ctx: FileSwitchContext,
    live: PathBuf,
}

impl Fixture {
    fn new(name: &str, enabled: bool) -> Self {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        let base = workspace
            .join(".workbuddy_temp")
            .join("test-fixtures")
            .join(format!("file-switch-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).expect("建 fixture 根");
        let store = base.join(".workbuddy-shift");
        std::fs::create_dir_all(&store).expect("建 store");
        let live = base.join("app-config.json");
        std::fs::write(&live, "init").expect("建 live 文件");
        let ctx = FileSwitchContext {
            accounts: vec![
                json!({ "id": "a1", "uid": "uid-a", "email": "a@example.com", "variant": "cn" }),
                json!({ "id": "b1", "uid": "uid-b", "email": "b@example.com", "variant": "cn" }),
            ],
            store_root: store,
        };
        let config = FileSwitchConfig {
            enabled,
            paths: vec![FileSwitchPath {
                path: live.to_string_lossy().to_string(),
                enabled: true,
            }],
        };
        save_config(&ctx.store_root, &config).expect("保存配置");
        Self { base, ctx, live }
    }

    fn write_live(&self, text: &str) {
        std::fs::write(&self.live, text).expect("写 live 文件");
    }

    fn read_live(&self) -> Option<String> {
        std::fs::read_to_string(&self.live).ok()
    }

    fn snapshot(&self, uid: &str) -> PathBuf {
        let normalized = normalize_path(&self.live.to_string_lossy(), &self.ctx.store_root)
            .expect("规范化路径");
        self.ctx
            .backup_root()
            .join(uid)
            .join(path_hash(&normalized))
            .join("current.bin")
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

#[test]
fn config_roundtrip_and_defaults() {
    let fixture = Fixture::new("config", false);
    let loaded = load_config(&fixture.ctx.store_root);
    assert!(!loaded.enabled);
    assert_eq!(loaded.paths.len(), 1);
    assert_eq!(loaded.paths[0].path, fixture.live.to_string_lossy());
    assert!(loaded.paths[0].enabled);

    let next = FileSwitchConfig {
        enabled: true,
        paths: vec![
            FileSwitchPath { path: String::new(), enabled: true },
            FileSwitchPath { path: "/tmp/a.json".to_string(), enabled: false },
        ],
    };
    let saved = save_config(&fixture.ctx.store_root, &next).expect("保存");
    assert_eq!(saved.paths.len(), 1, "空路径必须被丢弃");
    assert_eq!(load_config(&fixture.ctx.store_root), saved);
}

#[test]
fn normalize_path_rejects_relative_and_store() {
    let fixture = Fixture::new("normalize", false);
    assert!(normalize_path("  ", &fixture.ctx.store_root).is_err());
    assert!(normalize_path("relative.json", &fixture.ctx.store_root).is_err());
    let inside = fixture.ctx.store_root.join("backups").join("x.json");
    assert!(normalize_path(&inside.to_string_lossy(), &fixture.ctx.store_root).is_err());
    let normalized = normalize_path(&fixture.live.to_string_lossy(), &fixture.ctx.store_root)
        .expect("绝对路径应通过");
    assert_eq!(path_hash(&normalized).len(), 64);
    assert_eq!(
        path_hash(&normalized),
        path_hash(&normalized),
        "hash 必须稳定"
    );
}

#[test]
fn capture_then_switch_restores_target_snapshot() {
    let fixture = Fixture::new("roundtrip", true);
    fixture.write_live("A");
    let first = capture_now(&fixture.ctx, "uid-a");
    assert_eq!(first["status"], "synced");
    assert_eq!(std::fs::read(fixture.snapshot("uid-a")).unwrap().as_slice(), b"A");

    fixture.write_live("B");
    let second = capture_now(&fixture.ctx, "uid-b");
    assert_eq!(second["status"], "synced");
    assert_eq!(std::fs::read(fixture.snapshot("uid-b")).unwrap().as_slice(), b"B");

    // 切到 B：先保存 A 现场 X，再把 B 的快照 B 写回 live。
    fixture.write_live("X");
    let switched = switch_on_switch(&fixture.ctx, "uid-a", "uid-b", true);
    assert_eq!(switched["status"], "synced");
    assert_eq!(fixture.read_live().as_deref(), Some("B"));
    assert_eq!(std::fs::read(fixture.snapshot("uid-a")).unwrap().as_slice(), b"X");

    // 切回 A：B 现场就是 B（一致），恢复 A 的快照 X。
    let back = switch_on_switch(&fixture.ctx, "uid-b", "uid-a", true);
    assert_eq!(back["status"], "synced");
    assert_eq!(fixture.read_live().as_deref(), Some("X"));
    assert!(
        read_history(&fixture.ctx.store_root).len() >= 4,
        "每次执行都留痕"
    );
}

#[test]
fn target_without_snapshot_deletes_live_after_backup() {
    let fixture = Fixture::new("no-snapshot", true);
    fixture.write_live("A");
    capture_now(&fixture.ctx, "uid-a");
    fixture.write_live("当前现场");

    let switched = switch_on_switch(&fixture.ctx, "uid-a", "uid-b", true);
    assert_eq!(switched["status"], "synced");
    let report = &switched["paths"][0]["restore"];
    assert_eq!(report["status"], "removed");
    assert!(!fixture.live.exists(), "目标无快照时删除文件");
    let backup = PathBuf::from(report["backup"].as_str().unwrap());
    assert_eq!(std::fs::read(backup.join(format!("{}.bin", path_hash(
        &normalize_path(&fixture.live.to_string_lossy(), &fixture.ctx.store_root).unwrap()
    )))).unwrap().as_slice(), b"当前现场");
}

#[test]
fn corrupt_snapshot_does_not_touch_live() {
    let fixture = Fixture::new("corrupt", true);
    fixture.write_live("A");
    capture_now(&fixture.ctx, "uid-a");

    let normalized = normalize_path(&fixture.live.to_string_lossy(), &fixture.ctx.store_root)
        .expect("规范化");
    let hash = path_hash(&normalized);
    let b_dir = fixture.ctx.backup_root().join("uid-b").join(&hash);
    std::fs::create_dir_all(&b_dir).expect("建 B 快照目录");
    std::fs::write(b_dir.join("current.bin"), "损坏内容").expect("写快照");
    std::fs::write(
        b_dir.join("meta.json"),
        serde_json::to_string(&json!({ "contentHash": "deadbeef" })).unwrap(),
    )
    .expect("写假清单");
    fixture.write_live("保持不动");

    let switched = switch_on_switch(&fixture.ctx, "uid-a", "uid-b", true);
    let restore = &switched["paths"][0]["restore"];
    assert_eq!(restore["status"], "failed");
    assert_eq!(fixture.read_live().as_deref(), Some("保持不动"));
}

#[test]
fn history_keeps_previous_snapshot() {
    let fixture = Fixture::new("history", true);
    fixture.write_live("v1");
    capture_now(&fixture.ctx, "uid-a");
    fixture.write_live("v2");
    capture_now(&fixture.ctx, "uid-a");

    assert_eq!(std::fs::read(fixture.snapshot("uid-a")).unwrap().as_slice(), b"v2");
    let normalized = normalize_path(&fixture.live.to_string_lossy(), &fixture.ctx.store_root)
        .expect("规范化");
    let history_dir = fixture
        .ctx
        .backup_root()
        .join("uid-a")
        .join(path_hash(&normalized))
        .join("history");
    let entries: Vec<_> = std::fs::read_dir(&history_dir)
        .expect("history 目录应存在")
        .flatten()
        .collect();
    assert!(!entries.is_empty(), "上一份快照必须被保留");
    assert!(
        entries.iter().any(|entry| {
            entry.path().extension().and_then(|ext| ext.to_str()) == Some("bin")
                && std::fs::read(entry.path()).map(|bytes| bytes.as_slice() == b"v1").unwrap_or(false)
        }),
        "history 里应能找到 v1"
    );
}

#[test]
fn per_file_failure_does_not_block_other_files() {
    let fixture = Fixture::new("partial", true);
    let missing = fixture.base.join("不存在的文件.json");
    let mut config = load_config(&fixture.ctx.store_root);
    config.paths.push(FileSwitchPath {
        path: missing.to_string_lossy().to_string(),
        enabled: true,
    });
    save_config(&fixture.ctx.store_root, &config).expect("保存");
    fixture.write_live("A");
    capture_now(&fixture.ctx, "uid-a");
    fixture.write_live("ok");
    capture_now(&fixture.ctx, "uid-b");
    fixture.write_live("restore-me");

    let switched = switch_on_switch(&fixture.ctx, "uid-a", "uid-b", true);
    let reports = switched["paths"].as_array().expect("报告数组");
    assert_eq!(reports.len(), 2);
    let missing_report = reports
        .iter()
        .find(|item| item["path"].as_str() == Some(missing.to_string_lossy().as_ref()))
        .expect("缺失文件的报告");
    assert_eq!(missing_report["status"], "skipped");
    assert_eq!(fixture.read_live().as_deref(), Some("ok"), "正常文件仍被还原");
}

#[test]
fn disabled_config_writes_no_history() {
    let fixture = Fixture::new("disabled", false);
    let result = switch_on_switch(&fixture.ctx, "uid-a", "uid-b", true);
    assert_eq!(result["status"], "disabled");
    assert!(read_history(&fixture.ctx.store_root).is_empty());
}
