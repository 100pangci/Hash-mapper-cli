use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_hash-mapper")
}

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hm-e2e-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(dir: &Path, args: &[&str]) -> (bool, String, String) {
    let out = Command::new(bin()).args(args).arg(dir).output().unwrap();
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn help_and_version_work() {
    let out = Command::new(bin()).arg("--help").output().unwrap();
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(text.contains("重命名") && text.contains("restore"), "--help 应含中文说明");

    let sub = Command::new(bin()).arg("rename").arg("--help").output().unwrap();
    assert!(sub.status.success());
    assert!(String::from_utf8_lossy(&sub.stdout).contains("哈希依据"));

    let v = Command::new(bin()).arg("--version").output().unwrap();
    assert!(v.status.success());
    assert!(String::from_utf8_lossy(&v.stdout).contains("hash-mapper"));
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.'))
        .collect();
    v.sort();
    v
}

#[test]
fn rename_map_check_restore_roundtrip() {
    let dir = temp_dir("roundtrip");
    fs::write(dir.join("report.pdf"), "hello pdf").unwrap();
    fs::write(dir.join("笔记.txt"), "hello txt").unwrap();

    let (ok, out, _) = run(&dir, &["rename", "--length", "8"]);
    assert!(ok, "rename 失败：{out}");
    let after = names(&dir);
    assert_eq!(after.len(), 2);
    for n in &after {
        assert!(n.ends_with(".pdf") || n.ends_with(".txt"), "意外后缀：{n}");
        assert_eq!(n.len(), 12, "前缀长度不符：{n}");
    }
    assert!(dir.join(".sha-map.json").exists());

    let (ok, out, _) = run(&dir, &["map"]);
    assert!(ok, "map 失败：{out}");
    assert!(out.contains("report.pdf") && out.contains("笔记.txt"), "映射表缺条目：{out}");

    let (ok, out, _) = run(&dir, &["check"]);
    assert!(ok, "check 失败：{out}");
    assert!(out.contains("校验通过"), "check 输出异常：{out}");

    let (ok, out, _) = run(&dir, &["restore"]);
    assert!(ok, "restore 失败：{out}");
    assert_eq!(names(&dir), vec!["report.pdf".to_string(), "笔记.txt".to_string()]);
    assert!(!dir.join(".sha-map.json").exists(), "还原后映射文件应被删除");
}

#[test]
fn content_collision_gets_suffix_and_restores() {
    let dir = temp_dir("collision");
    fs::write(dir.join("a.txt"), "相同内容").unwrap();
    fs::write(dir.join("b.txt"), "相同内容").unwrap();

    let (ok, out, _) = run(&dir, &["rename", "--length", "8", "--basis", "content"]);
    assert!(ok, "rename 失败：{out}");
    let after = names(&dir);
    assert_eq!(after.len(), 2);
    assert!(
        after.iter().any(|n| n.contains("-2.txt")),
        "相同内容的文件应产生 -2 后缀：{after:?}"
    );

    let (ok, out, _) = run(&dir, &["restore"]);
    assert!(ok, "restore 失败：{out}");
    assert_eq!(names(&dir), vec!["a.txt".to_string(), "b.txt".to_string()]);
    assert!(!dir.join(".sha-map.json").exists());
}

#[test]
fn refuses_re_rename_without_force() {
    let dir = temp_dir("force");
    fs::write(dir.join("a.txt"), "x").unwrap();
    let (ok, _, _) = run(&dir, &["rename", "--length", "8"]);
    assert!(ok);
    let (ok, out, err) = run(&dir, &["rename", "--length", "16"]);
    assert!(!ok, "已有映射时应拒绝重新 rename：{out}");
    assert!(out.contains("--force") || err.contains("--force"), "应提示使用 --force：{out}{err}");

    let (ok, out, _) = run(&dir, &["rename", "--length", "8", "--force"]);
    assert!(ok, "加 --force 应成功：{out}");
}

#[test]
fn dry_run_changes_nothing() {
    let dir = temp_dir("dryrun");
    fs::write(dir.join("a.txt"), "x").unwrap();
    let (ok, _, _) = run(&dir, &["rename", "--length", "8", "--dry-run"]);
    assert!(ok);
    assert_eq!(names(&dir), vec!["a.txt".to_string()]);
    assert!(!dir.join(".sha-map.json").exists());
}

#[test]
fn name_basis_same_name_same_hash_across_dirs() {
    let dir_a = temp_dir("nba");
    let dir_b = temp_dir("nbb");
    fs::write(dir_a.join("data.bin"), "aaa").unwrap();
    fs::write(dir_b.join("data.bin"), "zzz").unwrap();
    let (ok, _, _) = run(&dir_a, &["rename", "--length", "8", "--basis", "name"]);
    assert!(ok);
    let (ok, _, _) = run(&dir_b, &["rename", "--length", "8", "--basis", "name"]);
    assert!(ok);
    assert_eq!(names(&dir_a), names(&dir_b), "name 依据下同名文件（内容不同）应得相同哈希名");
}

#[test]
fn clear_removes_map_keeps_names() {
    let dir = temp_dir("clear");
    fs::write(dir.join("a.txt"), "x").unwrap();
    let (ok, _, _) = run(&dir, &["rename", "--length", "8"]);
    assert!(ok);
    let hashed = names(&dir);
    let (ok, _, _) = run(&dir, &["clear"]);
    assert!(ok);
    assert!(!dir.join(".sha-map.json").exists());
    assert_eq!(names(&dir), hashed, "clear 不应改动文件名");
}

#[test]
fn exclude_keeps_named_files_untouched() {
    let dir = temp_dir("exclude");
    fs::write(dir.join("keep.me"), "keep me").unwrap();
    fs::write(dir.join("rename_me.bin"), "rename me").unwrap();

    let (ok, out, _) = run(&dir, &["rename", "--length", "16", "--exclude", "keep.me"]);
    assert!(ok, "rename 失败：{out}");
    assert!(dir.join("keep.me").exists(), "排除的文件不应被改名");
    assert!(!dir.join("rename_me.bin").exists(), "未排除的文件应被改名");

    let (ok, out, _) = run(&dir, &["map"]);
    assert!(ok, "map 失败：{out}");
    assert!(!out.contains("keep.me"), "映射表不应包含排除的文件：{out}");
    assert!(out.contains("rename_me.bin"), "映射表应包含改名文件：{out}");

    // 还原后：rename_me.bin 原名回来，keep.me 始终未动
    let (ok, out, _) = run(&dir, &["restore"]);
    assert!(ok, "restore 失败：{out}");
    assert!(dir.join("keep.me").exists());
    assert!(dir.join("rename_me.bin").exists());
}

#[test]
fn recursive_processes_subdirs() {
    let dir = temp_dir("recursive");
    fs::create_dir_all(dir.join("子目录")).unwrap();
    fs::write(dir.join("root.txt"), "root").unwrap();
    fs::write(dir.join("子目录/inner.txt"), "inner").unwrap();

    let (ok, out, _) = run(&dir, &["rename", "--length", "16", "--recursive"]);
    assert!(ok, "rename 失败：{out}");
    assert!(!dir.join("root.txt").exists(), "顶层文件未改名");
    assert!(!dir.join("子目录/inner.txt").exists(), "子目录文件未改名");
    assert!(dir.join(".sha-map.json").exists());
    assert!(dir.join("子目录/.sha-map.json").exists());

    let (ok, _, _) = run(&dir, &["restore", "--recursive"]);
    assert!(ok);
    assert!(dir.join("root.txt").exists());
    assert!(dir.join("子目录/inner.txt").exists());
    assert!(!dir.join("子目录/.sha-map.json").exists());
}