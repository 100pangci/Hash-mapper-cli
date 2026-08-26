use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use globset::{Glob, GlobBuilder, GlobSet, GlobSetBuilder};
use rayon::prelude::*;

use crate::hash::{HashBasis, compute_hash, compute_hash_reader};
use crate::map::{MapEntry, ShaMap};

/// 单个 --exclude 参数花括号展开的候选上限，防止组合爆炸卡死进程
const BRACE_EXPAND_CAP: usize = 4096;

#[derive(Debug, Default)]
pub struct RenameResult {
    pub renamed: usize,
    pub skipped: usize,
    pub failed: usize,
    pub collisions: usize,
    /// 子目录级错误数（不中断整体，但计入非零退出码）
    pub soft_errors: usize,
}

#[derive(Debug, Default)]
pub struct RestoreResult {
    pub restored: usize,
    /// 已无需处理而清除的冗余条目（文件本就在原名/已消失），属正常收敛
    pub cleaned: usize,
    pub skipped: usize,
    pub failed: usize,
    pub soft_errors: usize,
}

#[derive(Debug, Default)]
pub struct CheckResult {
    pub ok: usize,
    pub missing: usize,
    pub mismatch: usize,
    pub unreadable: usize,
    pub soft_errors: usize,
}

/// `rename` 子命令的选项
pub struct RenameOptions<'a> {
    pub basis: HashBasis,
    pub length: usize,
    pub dry_run: bool,
    pub force: bool,
    /// 用户是否显式传了 -b/-l：--force 合并时若与现有映射表不一致则提示沿用旧值
    pub flags_explicit: bool,
    /// 原始 --exclude 参数（文件名或路径，尚未解析）
    pub exclude: &'a [String],
}

/// `restore` 子命令的选项
pub struct RestoreOptions {
    /// 跳过内容哈希校验直接还原（默认会先校验，不符则跳过以保护被篡改的文件）
    pub skip_verify: bool,
}

// ---------------------------------------------------------------------------
// 排除规则
// ---------------------------------------------------------------------------

/// 解析后的排除规则。每个 `--exclude` 参数会先做花括号展开（`{a,b}`，shell 风格、
/// 支持嵌套），再按以下方式匹配：
/// - 裸文件名：精确匹配任意层级的文件名
/// - 含通配符（`*` `?` `[...]`）且无分隔符：按文件名匹配任意层级
/// - 精确路径（绝对 / 相对当前目录 / 相对目标目录）：命中该文件；指向目录时整树排除
/// - 含分隔符的通配路径：`./`/`../`/绝对写法锚定到当前目录，其余锚定到目标根目录
struct ExcludeRules {
    /// 裸文件名精确匹配
    names: Vec<String>,
    /// 已规范化的绝对路径（文件或目录），候选路径落在其下即命中
    paths: Vec<PathBuf>,
    /// 无分隔符的通配模式：匹配文件名
    name_globs: GlobSet,
    /// 有分隔符的通配模式：构建期已锚定为绝对模式，匹配规范化全路径
    path_globs: GlobSet,
    /// 无法解析的参数（疑似拼写错误或无效模式，需警告）
    unresolved: Vec<String>,
}

impl ExcludeRules {
    fn build(raw: &[String], root: &Path) -> Self {
        let mut names = Vec::new();
        let mut paths = Vec::new();
        let mut unresolved = Vec::new();
        let mut name_globs = GlobSetBuilder::new();
        let mut path_globs = GlobSetBuilder::new();
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let root_canon = fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());

        for arg in raw {
            let (tokens, truncated) = expand_braces_capped(arg, BRACE_EXPAND_CAP);
            if truncated {
                println!("  警告：排除项花括号展开超过 {BRACE_EXPAND_CAP} 项，已截断：{arg}");
            }
            for e in tokens {
                if e.is_empty() {
                    continue;
                }
                names.push(e.clone());
                let p = Path::new(&e);
                let has_sep =
                    p.is_absolute() || e.contains('/') || e.contains(std::path::MAIN_SEPARATOR);
                let has_glob = e.contains('*') || e.contains('?') || e.contains('[');

                if !has_glob {
                    // 精确名 / 具体路径：解析顺序为当前工作目录 → 目标根目录
                    let cand = if p.is_absolute() {
                        p.to_path_buf()
                    } else {
                        cwd.join(p)
                    };
                    let mut resolved = fs::canonicalize(&cand).ok();
                    if resolved.is_none() && !p.is_absolute() {
                        resolved = fs::canonicalize(root_canon.join(p)).ok();
                    }
                    match resolved {
                        Some(c) => {
                            if !paths.contains(&c) {
                                paths.push(c);
                            }
                        }
                        None => {
                            if has_sep {
                                unresolved.push(e);
                            }
                        }
                    }
                    continue;
                }

                if !has_sep {
                    // 通配文件名：如 *.tmp、报告?.pdf
                    match Glob::new(&sanitize_braces(&e)) {
                        Ok(g) => {
                            name_globs.add(g);
                        }
                        Err(_) => unresolved.push(e),
                    }
                    continue;
                }

                // 含分隔符的通配路径：锚定后整体匹配规范化全路径
                match anchor_glob(&e, &cwd, &root_canon) {
                    Some(abs_pat)
                        if let Ok(g) = GlobBuilder::new(&sanitize_braces(&abs_pat))
                            .literal_separator(true)
                            .build() =>
                    {
                        path_globs.add(g);
                    }
                    _ => unresolved.push(e),
                }
            }
        }

        ExcludeRules {
            names,
            paths,
            name_globs: name_globs.build().unwrap_or_else(|_| GlobSet::empty()),
            path_globs: path_globs.build().unwrap_or_else(|_| GlobSet::empty()),
            unresolved,
        }
    }

    /// 候选文件是否命中排除规则
    fn matches_file(&self, name_str: &str, file_canon: &Path) -> bool {
        self.names.iter().any(|n| n == name_str)
            || self.paths.iter().any(|p| file_canon.starts_with(p))
            || self.name_globs.is_match(name_str)
            || self.path_globs.is_match(file_canon)
    }

    /// 该目录（含其子树）是否被某条目录型排除路径覆盖
    fn prunes_dir(&self, dir: &Path) -> bool {
        let Ok(c) = fs::canonicalize(dir) else {
            return false;
        };
        self.paths.iter().any(|p| c.starts_with(p))
    }
}

/// shell 风格花括号展开（带上限）：把 `{a,b}` 展开成多个候选，支持嵌套与混排；
/// 不含顶层逗号的 `{...}` 保持字面量不动（避免误伤普通带花括号的文件名）。
/// 返回 (候选列表, 是否因超上限被截断)。
fn expand_braces_capped(s: &str, cap: usize) -> (Vec<String>, bool) {
    let mut out = Vec::new();
    let truncated = expand_inner(s, &mut out, cap, 0);
    if truncated && out.len() > cap {
        out.truncate(cap);
    }
    (out, truncated)
}

/// 嵌套深度上限：真实场景远用不到，防御性限制避免病态输入
const BRACE_DEPTH_CAP: usize = 128;

fn expand_inner(s: &str, out: &mut Vec<String>, cap: usize, depth: usize) -> bool {
    let Some((open, close)) = find_brace_group(s) else {
        out.push(s.to_string());
        return out.len() > cap;
    };
    if depth >= BRACE_DEPTH_CAP {
        // 深度超限：整段按字面量收尾
        out.push(s.to_string());
        return out.len() > cap;
    }
    let (pre, inner, post) = (&s[..open], &s[open + 1..close], &s[close + 1..]);
    let parts = split_top_commas(inner);
    if parts.len() == 1 {
        // 不可展开：这一段当字面量，只继续处理剩余部分（post 严格变短，必然终止）
        let head = &s[..close + 1];
        let mut sub_out = Vec::new();
        let truncated = expand_inner(post, &mut sub_out, cap.saturating_sub(out.len()), depth);
        for rest in sub_out {
            out.push(format!("{head}{rest}"));
        }
        return truncated || out.len() > cap;
    }
    for part in parts {
        let candidate = format!("{pre}{part}{post}");
        if expand_inner(&candidate, out, cap, depth + 1) {
            return true;
        }
    }
    false
}

#[cfg(test)]
fn expand_braces(s: &str) -> Vec<String> {
    expand_braces_capped(s, usize::MAX).0
}

/// 找第一对完整花括号（字节索引，开括号与闭括号）
fn find_brace_group(s: &str) -> Option<(usize, usize)> {
    let open = s.find('{')?;
    let mut depth = 0usize;
    for (i, ch) in s[open..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some((open, open + i));
                }
            }
            _ => {}
        }
    }
    None
}

/// 按顶层逗号切分（忽略嵌套花括号内的逗号）
fn split_top_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (i, ch) in s.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&s[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}

/// 把模式中残留的花括号转成字符类，避免被 globset 当作其它语法
fn sanitize_braces(pat: &str) -> String {
    if pat.contains('{') || pat.contains('}') {
        pat.replace('{', "[{]").replace('}', "[}]")
    } else {
        pat.to_string()
    }
}

/// 把含分隔符的通配模式锚定为「绝对模式」：
/// 绝对或 `./`/`../` 开头的相对当前目录解析，其余相对目标根目录解析；
/// 通配符之前的具体前缀做 canonicalize，从而正确处理 `..` 与软链接。
fn anchor_glob(pat: &str, cwd: &Path, root: &Path) -> Option<String> {
    let meta_idx = pat.find(['*', '?', '['])?;
    let cut = pat[..meta_idx].rfind(['/']).map_or(0, |i| i + 1);
    let (dir_part, tail) = pat.split_at(cut);
    let bp = Path::new(dir_part);

    let base_abs: PathBuf = if dir_part.is_empty() {
        root.to_path_buf()
    } else if bp.is_absolute() {
        bp.to_path_buf()
    } else if dir_part.starts_with("./") || dir_part.starts_with("../") {
        cwd.join(bp)
    } else {
        root.join(bp)
    };

    let base_canon = fs::canonicalize(&base_abs).ok()?;
    Some(format!("{}/{}", base_canon.display(), tail))
}

// ---------------------------------------------------------------------------
// 目录扫描
// ---------------------------------------------------------------------------

fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

#[derive(Default)]
struct DirScan {
    /// 可见普通文件的文件名（已排序）
    files: Vec<PathBuf>,
    /// 被跳过的指向文件的符号链接数量
    file_symlinks: usize,
}

fn scan_dir(dir: &Path) -> Result<DirScan, String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("读取目录 {} 失败：{e}", dir.display()))?;
    let mut scan = DirScan::default();
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                println!("  警告：读取目录项失败，已跳过：{e}");
                continue;
            }
        };
        let name = entry.file_name();
        if is_hidden(&name.to_string_lossy()) {
            continue;
        }
        match fs::symlink_metadata(entry.path()) {
            Ok(meta) if meta.is_file() => scan.files.push(entry.file_name().into()),
            Ok(meta) if meta.file_type().is_symlink() => {
                // 目录符号链接不跟进（防环）也不计入；文件符号链接（含悬空）计数提示
                match fs::metadata(entry.path()) {
                    Ok(m) if m.is_dir() => {}
                    _ => scan.file_symlinks += 1,
                }
            }
            Ok(_) => {}
            Err(e) => println!(
                "  警告：获取 {} 信息失败，已跳过：{e}",
                entry.path().display()
            ),
        }
    }
    scan.files.sort();
    Ok(scan)
}

fn collect_dirs(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("读取目录 {} 失败：{e}", dir.display()))?;
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                println!("  警告：读取目录项失败，已跳过：{e}");
                continue;
            }
        };
        let name = entry.file_name();
        if is_hidden(&name.to_string_lossy()) {
            continue;
        }
        match fs::symlink_metadata(entry.path()) {
            // 符号链接目录不跟进（防止环），也不计入结果
            Ok(meta) if meta.is_dir() => dirs.push(entry.file_name().into()),
            Ok(_) => {}
            Err(e) => println!(
                "  警告：获取 {} 信息失败，已跳过：{e}",
                entry.path().display()
            ),
        }
    }
    dirs.sort();
    Ok(dirs)
}

fn split_name(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(i) => (&name[..i], &name[i..]),
        None => (name, ""),
    }
}

/// p 规范化后必须仍位于 dir_canon 内，否则视为映射表被篡改
fn contained(dir_canon: &Path, p: &Path) -> bool {
    match fs::canonicalize(p) {
        Ok(c) => c.starts_with(dir_canon),
        Err(_) => false,
    }
}

/// 计划条目的存在性检查（带防穿越）：返回 (new 是否存在且在目录内, original 是否存在且在目录内)
///
/// 任一路径存在但越出目录即视为篡改。
fn probe_paths(
    dir: &Path,
    dir_canon: &Path,
    entry_new: &str,
    entry_original: &str,
) -> (bool, bool, bool) {
    let new_path = dir.join(entry_new);
    let orig_path = dir.join(entry_original);
    let new_exists = new_path.try_exists().unwrap_or(false);
    let orig_exists = orig_path.try_exists().unwrap_or(false);

    if (new_exists && !contained(dir_canon, &new_path))
        || (orig_exists && !contained(dir_canon, &orig_path))
    {
        return (false, false, true);
    }
    (new_exists, orig_exists, false)
}

/// 处理上次执行中断遗留的 pending 计划条目：
/// - new 存在、original 不存在 → 改名实际已完成，提交该条目
/// - original 存在、new 不存在 → 尚未执行，安全丢弃计划
/// - 两者都在 / 都不在 → 提示后保留或丢弃，交由常规流程处理
///
/// 返回是否有改动。
fn resolve_pending(map: &mut ShaMap, dir: &Path, dir_canon: &Path) -> bool {
    let mut changed = false;
    let mut i = 0;
    while i < map.entries.len() {
        if !map.entries[i].pending {
            i += 1;
            continue;
        }
        let (new_exists, orig_exists, tampered) = probe_paths(
            dir,
            dir_canon,
            &map.entries[i].new,
            &map.entries[i].original,
        );
        let original = map.entries[i].original.clone();
        let new = map.entries[i].new.clone();

        if tampered {
            println!("  警告：中断计划的条目 {original} 指向目录之外（疑似篡改），已丢弃");
            map.entries.remove(i);
            changed = true;
            continue; // 移除后不前进
        }

        match (new_exists, orig_exists) {
            (true, false) => {
                map.entries[i].pending = false;
                println!("  恢复中断的计划：{original} 实际已改名完成，提交条目");
                changed = true;
            }
            (false, true) => {
                println!("  恢复中断的计划：{original} 尚未改名，丢弃计划条目");
                map.entries.remove(i);
                changed = true;
                continue;
            }
            (true, true) => {
                map.entries[i].pending = false;
                println!("  警告：{new} 与 {original} 同时存在（中断残留），保留条目待人工确认");
                changed = true;
            }
            (false, false) => {
                println!("  恢复中断的计划：{original} 两端均已不存在，丢弃条目");
                map.entries.remove(i);
                changed = true;
                continue;
            }
        }
        i += 1;
    }
    changed
}

/// --force 合并前的映射表自检：
/// 1. 清理失效条目（当前哈希名文件已不存在）
/// 2. 同一 original 只保留第一条有效条目，其余去重
///
/// 避免僵尸条目无限累积导致 restore 永远无法收敛删表。
fn prune_entries(map: &mut ShaMap, dir: &Path, dir_canon: &Path) -> usize {
    let mut removed = 0;
    let mut i = 0;
    while i < map.entries.len() {
        let new_path = dir.join(&map.entries[i].new);
        let exists = new_path.try_exists().unwrap_or(false)
            && (!new_path
                .symlink_metadata()
                .map(|m| m.file_type().is_symlink())
                .unwrap_or(false)
                || contained(dir_canon, &new_path));
        if !exists {
            let original = map.entries[i].original.clone();
            let new = map.entries[i].new.clone();
            println!("  清理失效条目：{original}（{new} 不存在）");
            map.entries.remove(i);
            removed += 1;
            continue;
        }
        i += 1;
    }

    let mut seen_originals: HashSet<String> = HashSet::new();
    let mut kept: Vec<MapEntry> = Vec::with_capacity(map.entries.len());
    let before_dedupe = map.entries.len();
    for entry in map.entries.drain(..) {
        if !seen_originals.insert(entry.original.clone()) {
            println!("  去重：{} 的重复条目 {} 已移除", entry.original, entry.new);
            continue;
        }
        kept.push(entry);
    }
    removed += before_dedupe - kept.len();
    map.entries = kept;
    removed
}

// ---------------------------------------------------------------------------
// rename
// ---------------------------------------------------------------------------

struct Assignment {
    original: String,
    target: String,
    hash_hex: String,
}

fn rename_one_dir(
    dir: &Path,
    opts: &RenameOptions,
    rules: &ExcludeRules,
) -> Result<RenameResult, String> {
    let RenameOptions {
        basis,
        length,
        dry_run,
        force,
        flags_explicit,
        exclude: _,
    } = *opts;
    let mut result = RenameResult::default();
    let dir_canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());

    let existing = ShaMap::load(dir)?;
    let has_entries = existing
        .as_ref()
        .map(|m| !m.entries.is_empty())
        .unwrap_or(false);
    if has_entries && !force {
        return Err(format!(
            "目录 {} 已有映射表（{} 个条目）。如确需重新生成请加 --force（将合并保留现有映射）。\n建议先执行 `hash-mapper restore {}` 还原原名。",
            dir.display(),
            existing.as_ref().map(|m| m.entries.len()).unwrap_or(0),
            dir.display()
        ));
    }

    let mut map = if let Some(mut m) = existing {
        // 无论条目是否为空，只要表存在就沿用其配置，避免静默重置用户的既有约定
        let b = HashBasis::parse(&m.basis)?;
        let l = m.length;
        if !(1..=64).contains(&l) {
            return Err(format!(
                "映射表前缀长度无效：{l}（应为 1..=64）。映射表可能已损坏，请先 restore 或 clear。"
            ));
        }
        if flags_explicit && (b != basis || l != length) {
            println!(
                "  注意：已有映射表，沿用其哈希依据 {} 与前缀长度 {l}，本次忽略 -b/-l 参数",
                b.as_str()
            );
        }
        // 先消化上次中断遗留的计划，再清理失效/重复条目（仅 --force 合并时）
        let mut changed = resolve_pending(&mut m, dir, &dir_canon);
        if has_entries && force && prune_entries(&mut m, dir, &dir_canon) > 0 {
            changed = true;
        }
        if changed && !dry_run {
            m.save(dir)?;
        }
        m
    } else {
        ShaMap::new(basis.as_str(), length)
    };
    let basis_eff = HashBasis::parse(&map.basis)?;
    let length_eff = map.length;

    let used: BTreeSet<String> = map.entries.iter().map(|e| e.new.clone()).collect();

    // 第一步：提出所有候选文件（隐藏 / 符号链接 / 已映射 / 已排除 / 非 UTF-8 名的跳过）
    let scan = scan_dir(dir)?;
    if scan.file_symlinks > 0 {
        println!("  跳过符号链接文件 {} 个（不参与改名）", scan.file_symlinks);
        result.skipped += scan.file_symlinks;
    }
    let mut candidates: Vec<(String, PathBuf)> = Vec::new();
    for fname in scan.files {
        let Some(name_str) = fname.to_str() else {
            println!("  跳过：文件名不是有效 UTF-8：{}", fname.to_string_lossy());
            result.skipped += 1;
            continue;
        };

        if used.contains(name_str) {
            result.skipped += 1;
            continue;
        }
        if rules.matches_file(name_str, &dir_canon.join(&fname)) {
            println!("  跳过（已排除）{}", dir.join(&fname).display());
            result.skipped += 1;
            continue;
        }
        candidates.push((name_str.to_string(), dir.join(&fname)));
    }

    // 第二步：并行计算全部哈希（basis=name 时无需读文件内容；其余流式分块读取，避免大文件占满内存）
    enum HashOutcome {
        Done(String),
        Failed(String),
    }
    let hashes: Vec<(String, HashOutcome)> = candidates
        .par_iter()
        .map(|(name, path)| {
            if basis_eff != HashBasis::Name {
                let outcome = match fs::File::open(path) {
                    Ok(mut f) => match compute_hash_reader(basis_eff, name.as_bytes(), &mut f) {
                        Ok(h) => HashOutcome::Done(hex::encode(h)),
                        Err(e) => HashOutcome::Failed(format!("{} 读取失败：{e}", path.display())),
                    },
                    Err(e) => HashOutcome::Failed(format!("{} 打开失败：{e}", path.display())),
                };
                return (name.clone(), outcome);
            }
            (
                name.clone(),
                HashOutcome::Done(hex::encode(compute_hash(basis_eff, name.as_bytes(), &[]))),
            )
        })
        .collect();

    // 第三步：顺序分配目标名（确定性顺序）。占用判断同时考虑：
    //   - 已映射条目名（used）
    //   - 磁盘现有文件，但本批次稍后会腾出的源名不算占用
    // 这使 dry-run 预览与实际执行的目标名完全一致。
    let mut plan: Vec<Assignment> = Vec::new();
    {
        let mut freed: HashSet<String> = HashSet::new();
        let mut assigned: HashSet<String> = HashSet::new();
        for (name_str, outcome) in hashes {
            let hash_hex = match outcome {
                HashOutcome::Done(h) => h,
                HashOutcome::Failed(e) => {
                    result.failed += 1;
                    println!("  跳过：{e}");
                    continue;
                }
            };
            let (_, ext) = split_name(&name_str);
            let prefix = &hash_hex[..length_eff];
            let base = format!("{prefix}{ext}");

            if base == name_str {
                // 文件名恰好已是自己的哈希目标名：无需任何操作，也不产生条目
                println!("  {name_str} 已是目标名，无需改名");
                result.skipped += 1;
                freed.insert(name_str.clone());
                continue;
            }

            let mut target = base.clone();
            let mut n = 2;
            loop {
                let taken_by_map = used.contains(&target) || assigned.contains(&target);
                let disk_occupied =
                    !freed.contains(&target) && fs::symlink_metadata(dir.join(&target)).is_ok();
                if !taken_by_map && !disk_occupied {
                    break;
                }
                target = format!("{prefix}-{n}{ext}");
                n += 1;
            }
            if target != base {
                result.collisions += 1;
            }

            println!("  {name_str} → {target}");
            freed.insert(name_str.clone());
            assigned.insert(target.clone());
            plan.push(Assignment {
                original: name_str,
                target,
                hash_hex,
            });
        }
    }

    if plan.is_empty() {
        // 无候选或全部被跳过；配置与恢复相关的变更已在前面按需保存
        return Ok(result);
    }

    // 第四步（事务）：先把完整计划落盘（pending 标记），再逐个执行改名；
    // 中途断电/Ctrl-C 时可凭 pending 条目在下次命令中自动恢复，原名永不丢失。
    if !dry_run {
        for a in &plan {
            map.entries.push(MapEntry {
                new: a.target.clone(),
                original: a.original.clone(),
                hash: a.hash_hex.clone(),
                pending: true,
            });
        }
        map.save(dir)?;
    }

    // 第五步：执行改名
    let mut failed_names: HashSet<String> = HashSet::new();
    for a in &plan {
        if !dry_run && let Err(e) = fs::rename(dir.join(&a.original), dir.join(&a.target)) {
            result.failed += 1;
            failed_names.insert(a.original.clone());
            println!("  失败：{e}");
            continue;
        }
        result.renamed += 1;
    }

    // 第六步：提交最终映射表（剔除失败的，去掉 pending 标记）
    if !dry_run {
        if !failed_names.is_empty() {
            map.entries
                .retain(|e| !(e.pending && failed_names.contains(&e.original)));
        }
        for e in map.entries.iter_mut() {
            e.pending = false;
        }
        map.save(dir)?;
    }

    Ok(result)
}

pub fn rename_dir(
    dir: &Path,
    opts: &RenameOptions,
    recursive: bool,
) -> Result<RenameResult, String> {
    if !(1..=64).contains(&opts.length) {
        return Err(format!(
            "哈希前缀长度必须在 1..=64 之间，收到 {}",
            opts.length
        ));
    }
    if !dir.is_dir() {
        return Err(format!("目录 {} 不存在或不是目录", dir.display()));
    }
    let lock = crate::map::DirLock::acquire(dir)?;
    crate::map::DirLock::sweep_stale_tmp(dir);

    // 排除规则只在入口解析一次（含对无效路径的警告），递归时复用
    let rules = ExcludeRules::build(opts.exclude, dir);
    for u in &rules.unresolved {
        println!("  警告：排除项无效或无法解析：{u}");
    }
    let result = rename_inner(dir, opts, &rules, recursive);
    drop(lock);
    result
}

fn rename_inner(
    dir: &Path,
    opts: &RenameOptions,
    rules: &ExcludeRules,
    recursive: bool,
) -> Result<RenameResult, String> {
    println!("目录：{}", dir.display());
    let mut result = rename_one_dir(dir, opts, rules)?;

    if recursive {
        for sub in collect_dirs(dir)? {
            let sub_path = dir.join(&sub);
            if rules.prunes_dir(&sub_path) {
                println!("  跳过（已排除）目录 {}", sub_path.display());
                continue;
            }
            match rename_inner(&sub_path, opts, rules, true) {
                Ok(r) => {
                    result.renamed += r.renamed;
                    result.skipped += r.skipped;
                    result.failed += r.failed;
                    result.collisions += r.collisions;
                    result.soft_errors += r.soft_errors;
                }
                Err(e) => {
                    println!("  错误：子目录 {} 处理失败：{e}", sub_path.display());
                    result.soft_errors += 1;
                }
            }
        }
    }

    Ok(result)
}

// ---------------------------------------------------------------------------
// restore
// ---------------------------------------------------------------------------

fn restore_one_dir(dir: &Path, opts: &RestoreOptions) -> Result<RestoreResult, String> {
    let mut result = RestoreResult::default();
    let dir_canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());

    let mut map = match ShaMap::load(dir)? {
        Some(m) => m,
        None => {
            println!("  无映射表，无需还原：{}", dir.display());
            return Ok(result);
        }
    };
    let basis = HashBasis::parse(&map.basis)?;

    // 先消化上次中断遗留的计划（可能补完或回退改名），并持久化恢复结果
    let changed = resolve_pending(&mut map, dir, &dir_canon);
    if changed {
        map.save(dir)?;
    }

    let mut all_ok = true;
    let mut changed = changed;
    let mut i = 0;
    while i < map.entries.len() {
        let entry = &map.entries[i];
        let (new_exists, orig_exists, tampered) =
            probe_paths(dir, &dir_canon, &entry.new, &entry.original);

        if tampered {
            println!(
                "  跳过 {}：映射条目路径越界（疑似被篡改），未做任何改动",
                entry.original
            );
            result.skipped += 1;
            all_ok = false;
            i += 1;
            continue;
        }

        if !new_exists {
            // 文件要么已在原名（此前被手动还原），要么已彻底消失；
            // 两种情况条目都失去了意义，清掉才能让映射表收敛删除
            if orig_exists {
                println!("  清理条目 {}：文件已在原名，无需还原", entry.original);
            } else {
                println!(
                    "  清理条目 {}：当前文件 {} 与原文件均已不存在",
                    entry.original, entry.new
                );
            }
            map.entries.remove(i);
            changed = true;
            result.cleaned += 1;
            continue;
        }

        if orig_exists {
            println!("  跳过 {}：还原目标 {} 已存在", entry.new, entry.original);
            result.skipped += 1;
            all_ok = false;
            i += 1;
            continue;
        }

        // 还原前校验内容哈希，防止把被篡改过的文件伪装成原样还回去
        if !opts.skip_verify && basis != HashBasis::Name {
            let verified = fs::File::open(dir.join(&entry.new))
                .and_then(|mut f| compute_hash_reader(basis, entry.original.as_bytes(), &mut f));
            let verified = verified.map(|h| hex::encode(h) == entry.hash);
            match verified {
                Ok(true) => {}
                Ok(false) => {
                    println!(
                        "  跳过 {}：内容与映射表不符（可能已被修改）。确认无误后可用 --force 跳过校验强制还原",
                        entry.new
                    );
                    result.skipped += 1;
                    all_ok = false;
                    i += 1;
                    continue;
                }
                Err(e) => {
                    println!("  跳过 {}：读取失败 {e}", entry.new);
                    result.skipped += 1;
                    all_ok = false;
                    i += 1;
                    continue;
                }
            }
        }

        println!("  {} → {}", entry.new, entry.original);
        match fs::rename(dir.join(&entry.new), dir.join(&entry.original)) {
            Ok(()) => {
                map.entries.remove(i);
                changed = true;
                result.restored += 1;
                continue;
            }
            Err(e) => {
                println!("  失败：{e}");
                result.failed += 1;
                all_ok = false;
                i += 1;
            }
        }
    }

    if all_ok {
        // 全部收敛成功：更新后的空表直接删除
        let _ = fs::remove_file(ShaMap::map_path(dir));
    } else if changed {
        // 部分完成也要持久化进度（已清理/已解决的条目不再反复报）
        map.save(dir)?;
    }

    Ok(result)
}

pub fn restore_dir(
    dir: &Path,
    opts: &RestoreOptions,
    recursive: bool,
) -> Result<RestoreResult, String> {
    if !dir.is_dir() {
        return Err(format!("目录 {} 不存在或不是目录", dir.display()));
    }
    let _lock = crate::map::DirLock::acquire(dir)?;
    crate::map::DirLock::sweep_stale_tmp(dir);
    restore_inner(dir, opts, recursive)
}

fn restore_inner(
    dir: &Path,
    opts: &RestoreOptions,
    recursive: bool,
) -> Result<RestoreResult, String> {
    println!("目录：{}", dir.display());
    let mut result = restore_one_dir(dir, opts)?;

    if recursive {
        for sub in collect_dirs(dir)? {
            let sub_path = dir.join(&sub);
            match restore_inner(&sub_path, opts, true) {
                Ok(r) => {
                    result.restored += r.restored;
                    result.cleaned += r.cleaned;
                    result.skipped += r.skipped;
                    result.failed += r.failed;
                    result.soft_errors += r.soft_errors;
                }
                Err(e) => {
                    println!("  错误：子目录 {} 处理失败：{e}", sub_path.display());
                    result.soft_errors += 1;
                }
            }
        }
    }

    Ok(result)
}

// ---------------------------------------------------------------------------
// check
// ---------------------------------------------------------------------------

fn check_one_dir(dir: &Path) -> Result<CheckResult, String> {
    let mut result = CheckResult::default();
    let dir_canon = fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());

    let map = match ShaMap::load(dir)? {
        Some(m) => m,
        None => {
            println!("  无映射表：{}", dir.display());
            return Ok(result);
        }
    };
    let basis = HashBasis::parse(&map.basis)?;

    for entry in &map.entries {
        let tag = if entry.pending {
            "（计划未完成）"
        } else {
            ""
        };
        let (new_exists, _, tampered) = probe_paths(dir, &dir_canon, &entry.new, &entry.original);
        if tampered {
            println!("  ✗ {}{tag}：映射条目路径越界（疑似被篡改）", entry.new);
            result.mismatch += 1;
            continue;
        }

        // pending 条目优先核对已存在的那个名字（两端都在时先看 new）
        let check_path = if new_exists {
            dir.join(&entry.new)
        } else {
            let p = dir.join(&entry.original);
            if !p.try_exists().unwrap_or(false) {
                println!("  ✗ {}{tag}：文件不存在", entry.new);
                result.missing += 1;
                continue;
            }
            p
        };

        let computed = fs::File::open(&check_path)
            .and_then(|mut f| compute_hash_reader(basis, entry.original.as_bytes(), &mut f));
        match computed {
            Ok(h) if hex::encode(h) == entry.hash => {
                println!("  ✓ {} {tag}", entry.new);
                result.ok += 1;
            }
            Ok(_) => {
                println!(
                    "  ✗ {}{tag}：哈希与映射表不一致（内容可能已被修改）",
                    entry.new
                );
                result.mismatch += 1;
            }
            Err(e) => {
                println!("  ✗ {}：读取失败 {e}", entry.new);
                result.unreadable += 1;
            }
        }
    }

    Ok(result)
}

pub fn check_dir(dir: &Path, recursive: bool) -> Result<CheckResult, String> {
    if !dir.is_dir() {
        return Err(format!("目录 {} 不存在或不是目录", dir.display()));
    }

    check_inner(dir, recursive)
}

fn check_inner(dir: &Path, recursive: bool) -> Result<CheckResult, String> {
    println!("目录：{}", dir.display());
    let mut result = check_one_dir(dir)?;

    if recursive {
        for sub in collect_dirs(dir)? {
            let sub_path = dir.join(&sub);
            match check_inner(&sub_path, true) {
                Ok(r) => {
                    result.ok += r.ok;
                    result.missing += r.missing;
                    result.mismatch += r.mismatch;
                    result.unreadable += r.unreadable;
                    result.soft_errors += r.soft_errors;
                }
                Err(e) => {
                    println!("  错误：子目录 {} 处理失败：{e}", sub_path.display());
                    result.soft_errors += 1;
                }
            }
        }
    }

    Ok(result)
}

// ---------------------------------------------------------------------------
// map / clear
// ---------------------------------------------------------------------------

fn print_map_one_dir(dir: &Path, need_header: bool) -> Result<(), String> {
    let map = match ShaMap::load(dir)? {
        Some(m) => m,
        None => {
            println!("  无映射表：{}", dir.display());
            return Ok(());
        }
    };

    if need_header {
        println!("目录：{}", dir.display());
        println!(
            "哈希依据：{}　前缀长度：{}　条目数：{}",
            map.basis,
            map.length,
            map.entries.len()
        );
    }
    for entry in &map.entries {
        let tag = if entry.pending {
            "（计划未完成）"
        } else {
            ""
        };
        println!("  {}  ←  {}{tag}", entry.new, entry.original);
    }
    Ok(())
}

/// 打印映射表，返回子目录级错误数
pub fn print_map(dir: &Path, recursive: bool) -> Result<usize, String> {
    if !dir.is_dir() {
        return Err(format!("目录 {} 不存在或不是目录", dir.display()));
    }

    print_map_one_dir(dir, true)?;
    let mut soft_errors = 0usize;

    if recursive {
        for sub in collect_dirs(dir)? {
            let sub_path = dir.join(&sub);
            match print_map(&sub_path, true) {
                Ok(n) => soft_errors += n,
                Err(e) => {
                    println!("  错误：{}：{e}", sub_path.display());
                    soft_errors += 1;
                }
            }
        }
    }

    Ok(soft_errors)
}

/// 删除映射表（含残留临时文件），返回 (删除数, 子目录级错误数)
pub fn clear_dir(dir: &Path, recursive: bool) -> Result<(usize, usize), String> {
    if !dir.is_dir() {
        return Err(format!("目录 {} 不存在或不是目录", dir.display()));
    }
    let _lock = crate::map::DirLock::acquire(dir)?;
    crate::map::DirLock::sweep_stale_tmp(dir);

    let mut removed = 0;
    let path = ShaMap::map_path(dir);
    if path.exists() {
        fs::remove_file(&path).map_err(|e| format!("删除 {} 失败：{e}", path.display()))?;
        println!("  已删除 {}", path.display());
        removed += 1;
    } else {
        println!("  无映射文件：{}", dir.display());
    }

    let mut soft_errors = 0usize;
    if recursive {
        for sub in collect_dirs(dir)? {
            match clear_dir_inner(&dir.join(&sub)) {
                Ok(n) => removed += n,
                Err(e) => {
                    println!("  错误：子目录 {} 处理失败：{e}", dir.join(&sub).display());
                    soft_errors += 1;
                }
            }
        }
    }

    Ok((removed, soft_errors))
}

fn clear_dir_inner(dir: &Path) -> Result<usize, String> {
    let mut removed = 0;
    let path = ShaMap::map_path(dir);
    crate::map::DirLock::sweep_stale_tmp(dir);
    if path.exists() {
        fs::remove_file(&path).map_err(|e| format!("删除 {} 失败：{e}", path.display()))?;
        println!("  已删除 {}", path.display());
        removed += 1;
    } else {
        println!("  无映射文件：{}", dir.display());
    }

    for sub in collect_dirs(dir)? {
        removed += clear_dir_inner(&dir.join(&sub))?;
    }

    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brace_expansion_shell_style() {
        assert_eq!(expand_braces("{1.txt,2.txt}"), ["1.txt", "2.txt"]);
        assert_eq!(expand_braces("a{b,c}d"), ["abd", "acd"]);
        assert_eq!(expand_braces("x{a,{b,c}}y"), ["xay", "xby", "xcy"]);
        // 无逗号的花括号保持字面量（不误伤普通文件名）
        assert_eq!(expand_braces("{abc}.txt"), ["{abc}.txt"]);
        assert_eq!(expand_braces("普通{名}字.txt"), ["普通{名}字.txt"]);
        // 未闭合的花括号保持字面量
        assert_eq!(expand_braces("a{b,c"), ["a{b,c"]);
        // 混合：前缀后缀与嵌套
        assert_eq!(
            expand_braces("pre{s1,s2}/mid{1,2}.txt"),
            [
                "pres1/mid1.txt",
                "pres1/mid2.txt",
                "pres2/mid1.txt",
                "pres2/mid2.txt"
            ]
        );
        // 空候选允许，由调用侧过滤
        assert_eq!(expand_braces("{a,}"), ["a", ""]);
        assert_eq!(expand_braces("no_brace.txt"), ["no_brace.txt"]);
    }

    #[test]
    fn brace_expansion_is_capped() {
        let pat = "{0,1}".repeat(20); // 2^20 ≈ 百万候选
        let (out, truncated) = expand_braces_capped(&pat, 100);
        assert!(truncated);
        assert!(out.len() <= 100);

        let (out, truncated) = expand_braces_capped("{a,b}", 100);
        assert!(!truncated);
        assert_eq!(out.len(), 2);
    }

    #[test]
    fn split_name_keeps_last_extension() {
        assert_eq!(split_name("report.pdf"), ("report", ".pdf"));
        assert_eq!(split_name("archive.tar.gz"), ("archive.tar", ".gz"));
        assert_eq!(split_name("README"), ("README", ""));
        assert_eq!(split_name("version.1.2"), ("version.1", ".2"));
    }

    #[test]
    fn hidden_and_symlinks_reported_in_scan() {
        let dir = std::env::temp_dir().join(format!("hm-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.txt"), "a").unwrap();
        fs::write(dir.join(".hidden"), "h").unwrap();
        fs::create_dir_all(dir.join("sub")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join("a.txt"), dir.join("link.txt")).unwrap();

        let scan = scan_dir(&dir).unwrap();
        let names: Vec<String> = scan
            .files
            .iter()
            .map(|f| f.to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["a.txt".to_string()]);
        assert_eq!(scan.file_symlinks, if cfg!(unix) { 1 } else { 0 });

        let subdirs = collect_dirs(&dir).unwrap();
        assert_eq!(subdirs, vec![PathBuf::from("sub")]);
        let _ = fs::remove_dir_all(&dir);
    }
}
