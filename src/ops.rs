use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use crate::hash::{compute_hash, HashBasis};
use crate::map::{MapEntry, ShaMap};

#[derive(Debug, Default)]
pub struct RenameResult {
    pub renamed: usize,
    pub skipped: usize,
    pub failed: usize,
    pub collisions: usize,
}

fn is_hidden(name: &str) -> bool {
    name.starts_with('.')
}

fn collect_files(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("读取目录 {} 失败：{e}", dir.display()))?;
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("读取目录项失败：{e}"))?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if is_hidden(&name_str) {
            continue;
        }
        let meta =
            fs::symlink_metadata(entry.path()).map_err(|e| format!("获取 {} 信息失败：{e}", entry.path().display()))?;
        if meta.is_file() {
            files.push(entry.file_name().into());
        }
    }
    files.sort();
    Ok(files)
}

fn collect_dirs(dir: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("读取目录 {} 失败：{e}", dir.display()))?;
    let mut dirs = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| format!("读取目录项失败：{e}"))?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if is_hidden(&name_str) {
            continue;
        }
        let meta =
            fs::symlink_metadata(entry.path()).map_err(|e| format!("获取 {} 信息失败：{e}", entry.path().display()))?;
        if meta.is_dir() {
            dirs.push(entry.file_name().into());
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

fn rename_one_dir(
    dir: &Path,
    basis: HashBasis,
    length: usize,
    dry_run: bool,
    force: bool,
    exclude: &[String],
) -> Result<RenameResult, String> {
    let mut result = RenameResult::default();

    let existing = ShaMap::load(dir)?;
    let has_entries = existing.as_ref().map(|m| !m.entries.is_empty()).unwrap_or(false);
    if has_entries && !force {
        return Err(format!(
            "目录 {} 已有映射表（{} 个条目）。如确需重新生成请加 --force（将合并保留现有映射）。\n建议先执行 `hash-mapper restore {}` 还原原名。",
            dir.display(),
            existing.as_ref().map(|m| m.entries.len()).unwrap_or(0),
            dir.display()
        ));
    }

    let (mut map, basis_eff, length_eff) = if has_entries {
        let m = existing.unwrap();
        let b = HashBasis::parse(&m.basis)?;
        let length_eff = m.length;
        (m, b, length_eff)
    } else {
        (ShaMap::new(basis.as_str(), length), basis, length)
    };
    if length_eff < 1 {
        return Err("映射表前缀长度无效".into());
    }

    let mut used: BTreeSet<String> = map.entries.iter().map(|e| e.new.clone()).collect();

    // 第一步：一次性提出所有候选文件（隐藏 / 已映射 / 已排除的跳过）
    let mut candidates: Vec<(String, PathBuf)> = Vec::new();
    for fname in collect_files(dir)? {
        let name_str = fname.to_string_lossy().into_owned();

        if used.contains(&name_str) {
            result.skipped += 1;
            continue;
        }
        if exclude.contains(&name_str) {
            println!("  跳过（已排除）{}", name_str);
            result.skipped += 1;
            continue;
        }
        candidates.push((name_str, dir.join(&fname)));
    }

    // 第二步：并行计算全部哈希（basis=name 时无需读文件内容）
    let hashes: Vec<Result<(String, String), String>> = candidates
        .par_iter()
        .map(|(name, path)| {
            let content = if basis_eff == HashBasis::Name {
                Vec::new()
            } else {
                match fs::read(path) {
                    Ok(c) => c,
                    Err(e) => return Err(format!("{} 读取失败：{e}", path.display())),
                }
            };
            Ok((name.clone(), hex::encode(compute_hash(basis_eff, name.as_bytes(), &content))))
        })
        .collect();

    // 第三步：顺序分配目标名并执行重命名（保持确定性顺序）
    for h in hashes {
        let (name_str, hash_hex) = match h {
            Ok(v) => v,
            Err(e) => {
                result.failed += 1;
                println!("  跳过：{e}");
                continue;
            }
        };

        let (_, ext) = split_name(&name_str);
        let mut target = format!("{}{}", &hash_hex[..length_eff], ext);
        let mut n = 2;
        while used.contains(&target) {
            target = format!("{}-{}{}", &hash_hex[..length_eff], n, ext);
            n += 1;
            result.collisions += 1;
        }

        if fs::symlink_metadata(dir.join(&target)).is_ok() {
            result.failed += 1;
            println!("  跳过 {}：目标名 {} 已存在于磁盘", name_str, target);
            continue;
        }

        println!("  {} → {}", name_str, target);

        if !dry_run
            && let Err(e) = fs::rename(dir.join(&name_str), dir.join(&target)) {
            result.failed += 1;
            println!("  失败：{e}");
            continue;
        }

        map.entries.push(MapEntry {
            new: target.clone(),
            original: name_str,
            hash: hash_hex,
        });
        used.insert(target);
        result.renamed += 1;
    }

    if !dry_run {
        map.save(dir)?;
    }

    Ok(result)
}

pub fn rename_dir(
    dir: &Path,
    basis: HashBasis,
    length: usize,
    dry_run: bool,
    force: bool,
    recursive: bool,
    exclude: &[String],
) -> Result<RenameResult, String> {
    if !(1..=64).contains(&length) {
        return Err(format!("哈希前缀长度必须在 1..=64 之间，收到 {length}"));
    }
    if !dir.is_dir() {
        return Err(format!("目录 {} 不存在或不是目录", dir.display()));
    }

    println!("目录：{}", dir.display());
    let mut result = rename_one_dir(dir, basis, length, dry_run, force, exclude)?;

if recursive {
            for sub in collect_dirs(dir)? {
                let r = rename_dir(&dir.join(&sub), basis, length, dry_run, force, true, exclude)?;
                result.renamed += r.renamed;
                result.skipped += r.skipped;
                result.failed += r.failed;
                result.collisions += r.collisions;
            }
        }

    Ok(result)
}

fn restore_one_dir(dir: &Path) -> Result<(usize, usize, usize), String> {
    let mut restored = 0;
    let mut skipped = 0;
    let mut failed = 0;

    let map = match ShaMap::load(dir)? {
        Some(m) => m,
        None => {
            println!("  无映射表，无需还原：{}", dir.display());
            return Ok((0, 0, 0));
        }
    };

    let mut all_ok = true;
    for entry in &map.entries {
        let new_path = dir.join(&entry.new);
        let orig_path = dir.join(&entry.original);

        let new_exists = new_path.try_exists().unwrap_or(false);
        let orig_exists = orig_path.try_exists().unwrap_or(false);

        if !new_exists {
            println!("  跳过 {}：当前文件 {} 不存在（可能已被手动改名或删除）", entry.original, entry.new);
            skipped += 1;
            all_ok = false;
            continue;
        }
        if orig_exists {
            println!("  跳过 {}：还原目标 {} 已存在", entry.new, entry.original);
            skipped += 1;
            all_ok = false;
            continue;
        }

        println!("  {} → {}", entry.new, entry.original);
        match fs::rename(&new_path, &orig_path) {
            Ok(()) => restored += 1,
            Err(e) => {
                println!("  失败：{e}");
                failed += 1;
                all_ok = false;
            }
        }
    }

    if all_ok {
        let _ = fs::remove_file(ShaMap::map_path(dir));
    }

    Ok((restored, skipped, failed))
}

pub fn restore_dir(dir: &Path, recursive: bool) -> Result<(usize, usize, usize), String> {
    if !dir.is_dir() {
        return Err(format!("目录 {} 不存在或不是目录", dir.display()));
    }

    println!("目录：{}", dir.display());
    let (mut restored, mut skipped, mut failed) = restore_one_dir(dir)?;

    if recursive {
        for sub in collect_dirs(dir)? {
            let r = restore_one_dir(&dir.join(&sub))?;
            restored += r.0;
            skipped += r.1;
            failed += r.2;
        }
    }

    Ok((restored, skipped, failed))
}

fn check_one_dir(dir: &Path) -> Result<(usize, usize, usize), String> {
    let map = ShaMap::load(dir)?;
    let map = match map {
        Some(m) => m,
        None => {
            println!("  无映射表：{}", dir.display());
            return Ok((0, 0, 0));
        }
    };
    let basis = HashBasis::parse(&map.basis)?;

    let mut ok = 0;
    let mut missing = 0;
    let mut mismatch = 0;

    for entry in &map.entries {
        let new_path = dir.join(&entry.new);
        if !new_path.try_exists().unwrap_or(false) {
            println!("  ✗ {}：文件不存在", entry.new);
            missing += 1;
            continue;
        }
        let content = match fs::read(&new_path) {
            Ok(c) => c,
            Err(e) => {
                println!("  ✗ {}：读取失败 {e}", entry.new);
                mismatch += 1;
                continue;
            }
        };
        let hash = compute_hash(basis, entry.original.as_bytes(), &content);
        let hash_hex = hex::encode(hash);
        if hash_hex == entry.hash {
            println!("  ✓ {}", entry.new);
            ok += 1;
        } else {
            println!("  ✗ {}：哈希与映射表不一致（内容可能已被修改）", entry.new);
            mismatch += 1;
        }
    }

    Ok((ok, missing, mismatch))
}

pub fn check_dir(dir: &Path, recursive: bool) -> Result<(usize, usize, usize), String> {
    if !dir.is_dir() {
        return Err(format!("目录 {} 不存在或不是目录", dir.display()));
    }

    println!("目录：{}", dir.display());
    let (mut ok, mut missing, mut mismatch) = check_one_dir(dir)?;

    if recursive {
        for sub in collect_dirs(dir)? {
            let r = check_one_dir(&dir.join(&sub))?;
            ok += r.0;
            missing += r.1;
            mismatch += r.2;
        }
    }

    Ok((ok, missing, mismatch))
}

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
        println!("哈希依据：{}　前缀长度：{}　条目数：{}", map.basis, map.length, map.entries.len());
    }
    for entry in &map.entries {
        println!("  {}  ←  {}", entry.new, entry.original);
    }
    Ok(())
}

pub fn print_map(dir: &Path, recursive: bool) -> Result<(), String> {
    if !dir.is_dir() {
        return Err(format!("目录 {} 不存在或不是目录", dir.display()));
    }

    print_map_one_dir(dir, true)?;

    if recursive {
        for sub in collect_dirs(dir)? {
            print_map_one_dir(&dir.join(&sub), true)?;
        }
    }

    Ok(())
}

pub fn clear_dir(dir: &Path, recursive: bool) -> Result<usize, String> {
    if !dir.is_dir() {
        return Err(format!("目录 {} 不存在或不是目录", dir.display()));
    }

    let mut removed = 0;
    let path = ShaMap::map_path(dir);
    if path.exists() {
        fs::remove_file(&path).map_err(|e| format!("删除 {} 失败：{e}", path.display()))?;
        println!("  已删除 {}", path.display());
        removed += 1;
    } else {
        println!("  无映射文件：{}", dir.display());
    }

    if recursive {
        for sub in collect_dirs(dir)? {
            removed += clear_dir(&dir.join(&sub), true)?;
        }
    }

    Ok(removed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_name_keeps_last_extension() {
        assert_eq!(split_name("report.pdf"), ("report", ".pdf"));
        assert_eq!(split_name("archive.tar.gz"), ("archive.tar", ".gz"));
        assert_eq!(split_name("README"), ("README", ""));
        assert_eq!(split_name("version.1.2"), ("version.1", ".2"));
    }

    #[test]
    fn hidden_files_skipped_in_collect() {
        let dir = std::env::temp_dir().join(format!("hm-test-{}", std::process::id()));
        let _ = fs::create_dir_all(&dir);
        fs::write(dir.join("a.txt"), "a").unwrap();
        fs::write(dir.join(".hidden"), "h").unwrap();
        fs::write(dir.join(".sha-map.json"), "{}").unwrap();
        fs::create_dir_all(dir.join("sub")).unwrap();
        let files = collect_files(&dir).unwrap();
        let names: Vec<String> = files.iter().map(|f| f.to_string_lossy().into_owned()).collect();
        assert_eq!(names, vec!["a.txt".to_string()]);
        let subdirs = collect_dirs(&dir).unwrap();
        assert_eq!(subdirs, vec![PathBuf::from("sub")]);
        let _ = fs::remove_dir_all(&dir);
    }
}