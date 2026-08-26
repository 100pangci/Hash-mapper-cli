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
    assert!(
        text.contains("重命名") && text.contains("restore"),
        "--help 应含中文说明"
    );

    let sub = Command::new(bin())
        .arg("rename")
        .arg("--help")
        .output()
        .unwrap();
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
    assert!(
        out.contains("report.pdf") && out.contains("笔记.txt"),
        "映射表缺条目：{out}"
    );

    let (ok, out, _) = run(&dir, &["check"]);
    assert!(ok, "check 失败：{out}");
    assert!(out.contains("校验通过"), "check 输出异常：{out}");

    let (ok, out, _) = run(&dir, &["restore"]);
    assert!(ok, "restore 失败：{out}");
    assert_eq!(
        names(&dir),
        vec!["report.pdf".to_string(), "笔记.txt".to_string()]
    );
    assert!(
        !dir.join(".sha-map.json").exists(),
        "还原后映射文件应被删除"
    );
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
    assert!(
        out.contains("--force") || err.contains("--force"),
        "应提示使用 --force：{out}{err}"
    );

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
    assert_eq!(
        names(&dir_a),
        names(&dir_b),
        "name 依据下同名文件（内容不同）应得相同哈希名"
    );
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

#[test]
fn recursive_roundtrip_at_arbitrary_depth() {
    let dir = temp_dir("deep");
    fs::create_dir_all(dir.join("l1/l2/l3")).unwrap();
    fs::write(dir.join("root.txt"), "0").unwrap();
    fs::write(dir.join("l1/a.txt"), "1").unwrap();
    fs::write(dir.join("l1/l2/b.txt"), "2").unwrap();
    fs::write(dir.join("l1/l2/l3/c.txt"), "3").unwrap();

    let (ok, out, _) = run(&dir, &["rename", "--length", "12", "--recursive"]);
    assert!(ok, "rename 失败：{out}");
    for m in [
        ".sha-map.json",
        "l1/.sha-map.json",
        "l1/l2/.sha-map.json",
        "l1/l2/l3/.sha-map.json",
    ] {
        assert!(dir.join(m).exists(), "缺少映射表：{m}");
    }
    assert!(!dir.join("l1/l2/l3/c.txt").exists(), "深层文件未改名");

    let (ok, out, _) = run(&dir, &["map", "--recursive"]);
    assert!(ok, "map 失败：{out}");
    for orig in ["root.txt", "a.txt", "b.txt", "c.txt"] {
        assert!(out.contains(orig), "递归 map 应包含深层条目 {orig}：{out}");
    }

    let (ok, out, _) = run(&dir, &["check", "--recursive"]);
    assert!(ok, "check 失败：{out}");
    assert_eq!(
        out.matches('✓').count(),
        4,
        "递归 check 应覆盖 4 层文件：{out}"
    );

    let (ok, out, _) = run(&dir, &["restore", "--recursive"]);
    assert!(ok, "restore 失败：{out}");
    for f in [
        dir.join("root.txt"),
        dir.join("l1/a.txt"),
        dir.join("l1/l2/b.txt"),
        dir.join("l1/l2/l3/c.txt"),
    ] {
        assert!(f.exists(), "深层文件应被还原：{}", f.display());
    }
    assert!(
        !dir.join("l1/l2/l3/.sha-map.json").exists(),
        "还原后深层映射表应被删除"
    );
}

#[test]
fn corrupt_map_length_fails_gracefully_not_panic() {
    let dir = temp_dir("badlen");
    fs::write(dir.join("h.txt"), "x").unwrap();
    let (ok, _, _) = run(&dir, &["rename", "--length", "8"]);
    assert!(ok);

    // 篡改映射表：保留真实条目，仅把前缀长度改成非法值
    let path = dir.join(".sha-map.json");
    let mut map: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    map["length"] = serde_json::json!(100);
    fs::write(&path, serde_json::to_string(&map).unwrap()).unwrap();

    let (ok, out, err) = run(&dir, &["rename", "--force"]);
    assert!(!ok, "损坏的长度应导致失败：{out}");
    assert!(!err.contains("panicked"), "不应 panic：{out}{err}");
    assert!(
        out.contains("前缀长度无效") || err.contains("前缀长度无效"),
        "应给出可读错误：{out}{err}"
    );

    // check / restore 不依赖前缀长度，应不受影响地工作
    let (ok, _, _) = run(&dir, &["restore"]);
    assert!(ok);
}

#[test]
fn target_occupied_by_untracked_file_gets_suffix() {
    // 先在一个目录里拿到 data.txt（name 依据）的哈希名
    let dir_a = temp_dir("occ-a");
    fs::write(dir_a.join("data.txt"), "payload").unwrap();
    let (ok, out, _) = run(&dir_a, &["rename", "--length", "8", "--basis", "name"]);
    assert!(ok, "rename 失败：{out}");
    let map: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir_a.join(".sha-map.json")).unwrap()).unwrap();
    let hashed = map["entries"][0]["new"].as_str().unwrap().to_string();
    assert!(hashed.ends_with(".txt") && hashed.len() == 12);

    // 另一个目录：无关文件恰好占用了这个哈希名（用 exclude 让它保持原样不被改名）
    let dir_b = temp_dir("occ-b");
    fs::write(dir_b.join(&hashed), "我是无关占用者").unwrap();
    fs::write(dir_b.join("data.txt"), "payload").unwrap();

    let (ok, out, _) = run(
        &dir_b,
        &[
            "rename",
            "--length",
            "8",
            "--basis",
            "name",
            "--exclude",
            &hashed,
        ],
    );
    assert!(ok, "目标名被占用时应改用后缀而不是失败：{out}");

    let occupier = dir_b.join(&hashed);
    assert_eq!(
        fs::read_to_string(&occupier).unwrap(),
        "我是无关占用者",
        "绝不覆盖已有文件"
    );

    let suffixed = format!("{}-2.txt", &hashed[..8]);
    assert!(
        dir_b.join(&suffixed).exists(),
        "应生成带 -2 后缀的目标名：{suffixed}"
    );

    // 还原应正常回到 data.txt，且不碰占用者
    let (ok, out, _) = run(&dir_b, &["restore"]);
    assert!(ok, "restore 失败：{out}");
    assert!(dir_b.join("data.txt").exists());
    assert_eq!(fs::read_to_string(&occupier).unwrap(), "我是无关占用者");
}

#[test]
fn force_merges_keeps_existing_basis_and_length_and_warns() {
    let dir = temp_dir("mergewarn");
    fs::write(dir.join("first.txt"), "one").unwrap();
    let (ok, _, _) = run(&dir, &["rename", "--length", "8"]);
    assert!(ok);

    // 新增第二个文件后用不同参数 --force 合并
    fs::write(dir.join("second.txt"), "two").unwrap();
    let (ok, out, _) = run(&dir, &["rename", "--length", "32", "--force"]);
    assert!(ok, "合并失败：{out}");
    assert!(
        out.contains("沿用"),
        "显式传参被忽略时应提示沿用旧配置：{out}"
    );

    // 合并后的映射表仍是 4 个条目、长度仍为 8
    let map: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.join(".sha-map.json")).unwrap()).unwrap();
    assert_eq!(map["length"], 8, "应沿用旧长度");
    assert_eq!(
        map["entries"].as_array().unwrap().len(),
        2,
        "应包含新旧两个条目"
    );
    for e in map["entries"].as_array().unwrap() {
        let n = e["new"].as_str().unwrap();
        let dot = n.rfind('.').unwrap_or(n.len());
        assert_eq!(dot, 8, "新旧条目都应使用旧长度 8：{n}");
    }

    let (ok, _, _) = run(&dir, &["restore"]);
    assert!(ok);
}

#[test]
fn exclude_accepts_paths_for_files_and_directories() {
    let dir = temp_dir("excpath");
    fs::create_dir_all(dir.join("测试子目录")).unwrap();
    fs::create_dir_all(dir.join("keepdir")).unwrap();
    fs::write(dir.join("测试子目录/1.txt"), "one").unwrap();
    fs::write(dir.join("测试子目录/2.txt"), "two").unwrap();
    fs::write(dir.join("keepdir/k.txt"), "k").unwrap();
    fs::write(dir.join("top.txt"), "t").unwrap();

    // 1) 绝对路径：排除子目录内的单个文件
    let excl = dir.join("测试子目录/1.txt").to_string_lossy().into_owned();
    let (ok, out, _) = run(&dir, &["rename", "-r", "-l", "8", "--exclude", &excl]);
    assert!(ok, "rename 失败：{out}");
    assert!(
        dir.join("测试子目录/1.txt").exists(),
        "按路径排除的文件不应改名"
    );
    assert!(
        !dir.join("测试子目录/2.txt").exists(),
        "同目录未排除的文件应改名"
    );
    assert!(
        !dir.join("top.txt").exists() && !dir.join("keepdir/k.txt").exists(),
        "其余文件照常改名"
    );

    let (ok, _, _) = run(&dir, &["restore", "-r"]);
    assert!(ok, "还原失败");
    assert!(dir.join("测试子目录/2.txt").exists() && dir.join("top.txt").exists());

    // 2) 相对根目录的写法：排除整个子树
    let (ok, out, _) = run(
        &dir,
        &["rename", "-r", "-l", "8", "--exclude", "测试子目录"],
    );
    assert!(ok, "rename 失败：{out}");
    assert!(
        out.contains("跳过（已排除）目录"),
        "剪枝目录应有提示：{out}"
    );
    assert!(
        dir.join("测试子目录/1.txt").exists() && dir.join("测试子目录/2.txt").exists(),
        "被排除子树内文件应全部保持原名"
    );
    assert!(!dir.join("keepdir/k.txt").exists(), "未排除目录照常处理");

    let (ok, _, _) = run(&dir, &["restore", "-r"]);
    assert!(ok);
    assert_eq!(
        names(&dir),
        vec![
            "keepdir".to_string(),
            "top.txt".to_string(),
            "测试子目录".to_string()
        ]
    );
}

#[test]
fn exclude_path_that_does_not_exist_warns_and_continues() {
    let dir = temp_dir("excbad");
    fs::write(dir.join("a.txt"), "x").unwrap();
    let (ok, out, _) = run(&dir, &["rename", "-l", "8", "--exclude", "不存在/path.txt"]);
    assert!(ok, "无效的路径型排除项不应导致整体失败：{out}");
    assert!(
        out.contains("警告") && out.contains("不存在/path.txt"),
        "应对疑似拼错的路径给出警告：{out}"
    );
}

#[test]
fn exclude_supports_braces_and_wildcards() {
    let dir = temp_dir("excglob");
    fs::create_dir_all(dir.join("sub")).unwrap();
    for f in ["1.txt", "2.txt", "3.log", "报告A.pdf"] {
        fs::write(dir.join(f), "x").unwrap();
    }
    fs::write(dir.join("sub/1.txt"), "s1").unwrap();
    fs::write(dir.join("sub/keep.bak"), "kb").unwrap();

    // 参数直接以字面量传给二进制（不经过 shell 展开），验证工具自身的解析
    let (ok, out, _) = run(
        &dir,
        &[
            "rename",
            "-r",
            "-l",
            "8",
            "--exclude",
            "{1.txt,2.txt}", // 花括号：裸文件名，所有层级生效
            "--exclude",
            "*.log", // 无分隔符通配：按文件名匹配任意层级
            "--exclude",
            "报告?.pdf", // 单字符通配
            "--exclude",
            "sub/*", // 相对根目录的通配路径
        ],
    );
    assert!(ok, "rename 失败：{out}");
    assert_eq!(
        out.match_indices("跳过（已排除）").count(),
        6,
        "根目录 4 个 + 子目录 2 个都应被排除：{out}"
    );
    assert!(dir.join("1.txt").exists(), "花括号候选 1.txt 不应改名");
    assert!(dir.join("2.txt").exists(), "花括号候选 2.txt 不应改名");
    assert!(dir.join("3.log").exists(), "通配 *.log 不应改名");
    assert!(dir.join("报告A.pdf").exists(), "通配 报告?.pdf 不应改名");
    assert!(dir.join("sub/1.txt").exists(), "花括号在子目录同样生效");
    assert!(
        dir.join("sub/keep.bak").exists(),
        "sub/* 应覆盖整个子目录内容"
    );
    assert_eq!(
        names(&dir),
        vec![
            "1.txt".to_string(),
            "2.txt".to_string(),
            "3.log".to_string(),
            "sub".to_string(),
            "报告A.pdf".to_string()
        ],
        "不应有任何文件被改名"
    );

    // 全部排除时映射表为空表；restore 后一切原样
    let (ok, _, _) = run(&dir, &["restore", "-r"]);
    assert!(ok);
    assert!(dir.join("sub/keep.bak").exists());
}

#[test]
fn exclude_wildcard_anchored_to_current_dir_with_dot_slash() {
    // ./ 开头的通配锚定到当前工作目录，而非目标根目录
    let parent = temp_dir("excdot");
    let dir = parent.join("root");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("a.tmp"), "a").unwrap();
    fs::write(parent.join("b.tmp"), "b").unwrap();

    let out = Command::new(bin())
        .current_dir(&parent)
        .args(["rename", "root", "-l", "8", "--exclude", "./root/*.tmp"])
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "rename 失败：{stdout}");
    assert!(
        dir.join("a.tmp").exists(),
        "./root/*.tmp 应排除 root 下的 tmp 文件：{stdout}"
    );
    assert!(parent.join("b.tmp").exists());

    let _ = fs::remove_dir_all(&parent);
}

// 非 UTF-8 文件名的构造依赖字节级 OsStr API；且 APFS（macOS）等文件系统
// 会直接拒绝创建非法字节序列的文件名，故仅在 Linux 上运行
#[cfg(target_os = "linux")]
#[test]
fn non_utf8_filename_is_skipped_safely() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;

    let dir = temp_dir("nonutf8");
    fs::write(dir.join("normal.txt"), "n").unwrap();
    let bad = OsStr::from_bytes(b"bad-\xFF\xFE-name.txt");
    fs::write(dir.join(bad), "b").unwrap();

    let (ok, out, _) = run(&dir, &["rename", "--length", "8"]);
    assert!(ok, "遇到非 UTF-8 文件名不应整体失败：{out}");
    assert!(out.contains("UTF-8"), "应提示跳过非 UTF-8 文件名：{out}");
    assert!(dir.join(bad).exists(), "非 UTF-8 文件应原样保留");
    assert!(dir.join(".sha-map.json").exists());

    // 只有 normal.txt 被改名并记录
    let map: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.join(".sha-map.json")).unwrap()).unwrap();
    assert_eq!(map["entries"].as_array().unwrap().len(), 1);

    let (ok, _, _) = run(&dir, &["restore"]);
    assert!(ok);
    assert!(dir.join(bad).exists(), "还原不应影响非 UTF-8 文件");
}
// ---------------------------------------------------------------------------
// 健壮性回归测试
// ---------------------------------------------------------------------------

fn sha256_hex(data: &[u8]) -> String {
    use ring::digest;
    hex::encode(digest::digest(&digest::SHA256, data))
}

/// both 依据：哈希 = SHA256(原始文件名字节 + 内容字节)
fn both_hash(name: &str, content: &str) -> String {
    let mut buf = name.as_bytes().to_vec();
    buf.extend_from_slice(content.as_bytes());
    sha256_hex(&buf)
}

fn write_map(dir: &Path, entries: &str, length: usize) {
    fs::write(
        dir.join(".sha-map.json"),
        format!(r#"{{"version":1,"basis":"both","length":{length},"entries":[{entries}]}}"#),
    )
    .unwrap();
}

#[test]
fn lock_blocks_second_instance() {
    let dir = temp_dir("lock");
    fs::write(dir.join("a.txt"), "x").unwrap();
    // 预先放置一个锁文件，模拟另一实例正在运行
    fs::write(dir.join(".sha-map.lock"), "999999").unwrap();

    let (ok, out, err) = run(&dir, &["rename", "-l", "8"]);
    assert!(!ok, "持锁时应拒绝执行：{out}");
    let combined = format!("{out}{err}");
    assert!(combined.contains("占用"), "应提示目录被占用：{combined}");
    assert!(dir.join("a.txt").exists(), "被锁时不应有任何改动");

    // 锁释放后恢复正常
    fs::remove_file(dir.join(".sha-map.lock")).unwrap();
    let (ok, _, _) = run(&dir, &["rename", "-l", "8"]);
    assert!(ok);
}

#[test]
fn pending_plan_recovers_after_interrupt() {
    let content = "重要数据";

    // 场景 A：计划已落盘且改名已执行（new 存在）→ 应提交并完成还原
    let dir = temp_dir("pend-a");
    fs::write(dir.join("abcd1234.txt"), content).unwrap();
    let hash = both_hash("原始文件.txt", content);
    write_map(
        &dir,
        &format!(
            r#"{{"new":"abcd1234.txt","original":"原始文件.txt","hash":"{hash}","pending":true}}"#
        ),
        8,
    );

    let (ok, out, _) = run(&dir, &["restore"]);
    assert!(ok, "恢复中断计划失败：{out}");
    assert!(
        out.contains("实际已改名完成"),
        "应提示提交已完成的计划：{out}"
    );
    assert!(dir.join("原始文件.txt").exists(), "文件应被还原回原名");
    assert!(
        !dir.join(".sha-map.json").exists(),
        "全部收敛后映射表应删除"
    );

    // 场景 B：计划已落盘但改名尚未执行（original 存在）→ 条目安全丢弃
    let dir = temp_dir("pend-b");
    fs::write(dir.join("还没改名.txt"), content).unwrap();
    let hash = both_hash("还没改名.txt", content);
    write_map(
        &dir,
        &format!(
            r#"{{"new":"1234abcd.txt","original":"还没改名.txt","hash":"{hash}","pending":true}}"#
        ),
        8,
    );

    let (ok, out, _) = run(&dir, &["restore"]);
    assert!(ok, "恢复中断计划失败：{out}");
    assert!(out.contains("尚未改名"), "应提示丢弃未执行的计划：{out}");
    assert!(dir.join("还没改名.txt").exists(), "文件不应被动过");
    assert!(!dir.join(".sha-map.json").exists(), "清空后映射表应删除");
}

#[test]
fn tampered_map_paths_are_blocked() {
    // 目录结构：trav/sub 是受管目录，trav/outside.txt 是外部文件
    let root = temp_dir("trav");
    let sub = root.join("sub");
    fs::create_dir_all(&sub).unwrap();
    fs::write(sub.join("inside.txt"), "i").unwrap();
    fs::write(root.join("outside.txt"), "o").unwrap();

    let hash = both_hash("inside.txt", "i");
    // new 指向受管目录之外：企图把外部文件卷入还原（../ 从 sub 逃逸到 trav）
    let e1 = format!(r#"{{"new":"../outside.txt","original":"inside.txt","hash":"{hash}"}}"#);
    // original 指向外部：企图把内部文件搬出去
    let e2 = format!(r#"{{"new":"inside2.txt","original":"../outside.txt","hash":"{hash}"}}"#);
    write_map(&sub, &format!("{e1},{e2}"), 8);

    let out = Command::new(bin())
        .args(["restore"])
        .arg(&sub)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert_eq!(
        out.status.code(),
        Some(3),
        "越界条目应导致部分失败退出码 3：{stdout}"
    );
    assert_eq!(
        stdout.matches("越界").count(),
        2,
        "两条越界条目都应被拦截：{stdout}"
    );

    // 文件纹丝没动，映射表保留待人工处理
    assert!(sub.join("inside.txt").exists());
    assert!(root.join("outside.txt").exists());
    assert!(!root.join("inside2.txt").exists(), "不得把文件搬出受管目录");
    assert!(sub.join(".sha-map.json").exists());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn stale_and_duplicate_entries_converge_on_force() {
    let dir = temp_dir("zombie");

    // 正常 rename 一个文件
    fs::write(dir.join("a.txt"), "A").unwrap();
    let (ok, _, _) = run(&dir, &["rename", "-l", "8"]);
    assert!(ok);
    let map: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(dir.join(".sha-map.json")).unwrap()).unwrap();
    let hashed = map["entries"][0]["new"].as_str().unwrap().to_string();

    // 制造僵尸 + 重复状态：
    //   - ghost.txt 条目的哈希文件不存在 → 失效条目
    //   - 复制一份哈希文件并登记同 original 条目 → 重复条目
    fs::copy(
        dir.join(&hashed),
        dir.join(format!("{}-2.txt", &hashed[..8])),
    )
    .unwrap();
    let hash = both_hash("a.txt", "A");
    let dup = format!(
        r#"{{"new":"{}-2.txt","original":"a.txt","hash":"{hash}"}}"#,
        &hashed[..8]
    );
    let ghost = r#"{"new":"deadbeef00.txt","original":"ghost.txt","hash":"00"}"#;
    let map_path = dir.join(".sha-map.json");
    let mut map: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&map_path).unwrap()).unwrap();
    {
        let arr = map["entries"].as_array_mut().unwrap();
        arr.push(serde_json::from_str::<serde_json::Value>(&dup).unwrap());
        arr.push(serde_json::from_str::<serde_json::Value>(ghost).unwrap());
    }
    fs::write(&map_path, serde_json::to_string(&map).unwrap()).unwrap();

    // 不加 force 依旧拦截；force 合并时清理失效 + 去重
    let (ok, _, _) = run(&dir, &["rename", "-l", "8"]);
    assert!(!ok);

    fs::write(dir.join("b.txt"), "B").unwrap();
    let (ok, out, _) = run(&dir, &["rename", "-l", "8", "--force"]);
    assert!(ok, "force 合并失败：{out}");
    assert!(out.contains("清理失效条目"), "应清理失效条目：{out}");
    assert!(out.contains("去重"), "应去重重复条目：{out}");

    // restore 必须完全收敛（此前僵尸表会让 restore 永远跳过、表永不删除）
    let (ok, out, _) = run(&dir, &["restore"]);
    assert!(ok, "收敛后 restore 应完全成功：{out}");
    assert!(!dir.join(".sha-map.json").exists(), "收敛后映射表应删除");
    assert!(dir.join("a.txt").exists() && dir.join("b.txt").exists());
}

#[test]
// Windows 的只读位不阻止读取，chmod 000 语义仅适用于 unix
#[cfg(unix)]
fn exit_code_is_3_on_partial_failure() {
    let dir = temp_dir("exit3");
    fs::write(dir.join("good.txt"), "g").unwrap();
    fs::write(dir.join("bad.txt"), "b").unwrap();

    // 无读权限的文件会导致哈希计算失败
    let bad = dir.join("bad.txt");
    let mut perms = fs::metadata(&bad).unwrap().permissions();
    use std::os::unix::fs::PermissionsExt;
    perms.set_mode(0o000);
    fs::set_permissions(&bad, perms).unwrap();

    let out = Command::new(bin())
        .args(["rename", "-l", "8"])
        .arg(&dir)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "部分失败应以退出码 3 结束");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("失败 1"), "汇总应包含失败计数：{stdout}");

    // 恢复权限后 force 补收，回到完全成功
    let mut perms = fs::metadata(&bad).unwrap().permissions();
    perms.set_mode(0o644);
    fs::set_permissions(&bad, perms).unwrap();
    let out = Command::new(bin())
        .args(["rename", "-l", "8", "--force"])
        .arg(&dir)
        .output()
        .unwrap();
    assert_eq!(
        out.status.code(),
        Some(0),
        "补收后应成功：{}",
        String::from_utf8_lossy(&out.stdout)
    );
}

#[test]
fn brace_explosion_is_capped() {
    let dir = temp_dir("boom");
    fs::write(dir.join("a.txt"), "x").unwrap();
    let pat = "{0,1}".repeat(13); // 2^13 = 8192 > 上限 4096

    let start = std::time::Instant::now();
    let (ok, out, _) = run(&dir, &["rename", "-l", "8", "--dry-run", "--exclude", &pat]);
    let elapsed = start.elapsed();
    assert!(ok, "截断后应正常完成而不是卡死：{out}");
    assert!(
        elapsed.as_secs() < 10,
        "组合爆炸应在有限时间内结束：{elapsed:?}"
    );
    assert!(out.contains("截断"), "应提示展开被截断：{out}");
}

#[test]
fn self_target_filename_needs_no_rename() {
    // 构造「文件名 == 自己哈希前缀」的固定点：3 位十六进制词干 XXX，
    // 使 SHA256("XXX.ext") 以 XXX 开头。每个独立 (词干, 扩展名) 命中概率 1/4096，
    // 256 个扩展名 × 4096 词干共 2^20 个独立候选，未命中概率约 e^-256（可忽略）
    let mut found: Option<String> = None;
    'outer: for s in 0..4096u32 {
        let stem = format!("{s:03x}");
        for i in 0..256u32 {
            let name = format!("{stem}.t{i:03}");
            if sha256_hex(name.as_bytes()).starts_with(&stem) {
                found = Some(name);
                break 'outer;
            }
        }
    }
    let name = found.expect("海量候选中必然存在固定点");

    let dir = temp_dir("selftarget");
    fs::write(dir.join(&name), "x").unwrap();

    let (ok, out, _) = run(&dir, &["rename", "-l", "3", "--basis", "name"]);
    assert!(ok, "rename 失败：{out}");
    assert!(
        out.contains("已是目标名"),
        "应识别无需改名的自目标文件：{out}"
    );
    assert!(dir.join(&name).exists());
    assert!(
        !dir.join(".sha-map.json").exists(),
        "无任何改名的空计划不应生成映射文件"
    );
}

#[test]
fn dry_run_targets_match_actual_run() {
    // 竞争场景：字面量文件 cafe.txt 占住目标名，但本批次会先把它改名腾位，
    // 后续 zzz.txt 应直接使用 cafe.txt 而不是加 -2 后缀；dry-run 必须给出相同预测
    let mut payload_name = None;
    for i in 0..1_000_000u32 {
        let c = format!("data{i}");
        if sha256_hex(c.as_bytes()).starts_with("cafe") {
            payload_name = Some(c);
            break;
        }
    }
    let payload = payload_name.expect("应找到内容哈希以 cafe 开头的数据");

    let dir = temp_dir("parity");
    fs::write(dir.join("cafe.txt"), "占位").unwrap();
    fs::write(dir.join("zzz.txt"), &payload).unwrap();

    let (ok, dry_out, _) = run(
        &dir,
        &["rename", "-l", "4", "--basis", "content", "--dry-run"],
    );
    assert!(ok, "dry-run 失败：{dry_out}");
    let (ok, real_out, _) = run(&dir, &["rename", "-l", "4", "--basis", "content"]);
    assert!(ok, "实际执行失败：{real_out}");

    let arrows = |s: &str| -> Vec<String> {
        s.lines()
            .filter(|l| l.contains(" → "))
            .map(|l| l.trim().to_string())
            .collect()
    };
    assert_eq!(
        arrows(&dry_out),
        arrows(&real_out),
        "dry-run 与实际执行的目标名必须一致"
    );
    assert!(
        arrows(&real_out)
            .iter()
            .any(|l| l.starts_with("zzz.txt → cafe.txt")),
        "zzz.txt 应接管腾出的 cafe.txt：{real_out}"
    );
}

#[test]
#[cfg(unix)]
fn symlinks_are_counted_and_untouched() {
    use std::os::unix::fs::symlink;

    let dir = temp_dir("symlink");
    fs::write(dir.join("real.txt"), "r").unwrap();
    fs::create_dir_all(dir.join("sub")).unwrap();
    fs::write(dir.join("sub/deep.txt"), "d").unwrap();
    symlink(dir.join("real.txt"), dir.join("file_link")).unwrap();
    symlink(dir.join("sub"), dir.join("dir_link")).unwrap();

    let (ok, out, _) = run(&dir, &["rename", "-r", "-l", "8"]);
    assert!(ok, "rename 失败：{out}");
    assert!(
        out.contains("跳过符号链接文件 1 个"),
        "文件符号链接应计数提示：{out}"
    );

    let meta = fs::symlink_metadata(dir.join("file_link")).unwrap();
    assert!(meta.file_type().is_symlink(), "符号链接不应被改名");
    let meta = fs::symlink_metadata(dir.join("dir_link")).unwrap();
    assert!(
        meta.file_type().is_symlink(),
        "目录符号链接不应被跟随或改名"
    );
    assert!(fs::read_link(dir.join("dir_link")).is_ok());
}

#[test]
fn unsupported_map_version_rejected() {
    let dir = temp_dir("ver");
    fs::write(dir.join("a.txt"), "x").unwrap();
    fs::write(
        dir.join(".sha-map.json"),
        r#"{"version":99,"basis":"both","length":8,"entries":[]}"#,
    )
    .unwrap();

    let cmds: &[&[&str]] = &[&["restore"], &["check"], &["map"], &["rename", "--force"]];
    for cmd in cmds {
        let (ok, out, err) = run(&dir, cmd);
        assert!(!ok, "不支持的版本应报错：{cmd:?}");
        if cmd.first().is_some_and(|c| *c == "rename") {
            continue; // rename 在版本检查前还有目录级校验，不细究提示文案
        }
        let combined = format!("{out}{err}");
        assert!(
            combined.contains("版本"),
            "{cmd:?} 应明确提示版本问题：{combined}"
        );
    }
}

#[test]
fn clear_removes_stale_tmp_file() {
    let dir = temp_dir("tmpclr");
    fs::write(dir.join("a.txt"), "x").unwrap();
    let (ok, _, _) = run(&dir, &["rename", "-l", "8"]);
    assert!(ok);
    fs::write(dir.join(".sha-map.json.tmp"), "崩溃残留").unwrap();

    let (ok, _, _) = run(&dir, &["clear"]);
    assert!(ok);
    assert!(!dir.join(".sha-map.json").exists());
    assert!(
        !dir.join(".sha-map.json.tmp").exists(),
        "clear 应顺带清理残留临时文件"
    );
}
