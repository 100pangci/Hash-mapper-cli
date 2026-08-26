use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

pub const MAP_FILE: &str = ".sha-map.json";
pub const LOCK_FILE: &str = ".sha-map.lock";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MapEntry {
    pub new: String,
    pub original: String,
    pub hash: String,
    /// 事务标记：true 表示「计划已落盘但改名尚未全部完成」。
    /// 中断后由 resolve_pending 恢复；正常完成的条目不写该字段（保持 JSON 与旧版一致）。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pending: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ShaMap {
    pub version: u32,
    pub basis: String,
    pub length: usize,
    pub entries: Vec<MapEntry>,
}

impl ShaMap {
    pub fn new(basis: &str, length: usize) -> Self {
        ShaMap {
            version: 1,
            basis: basis.to_string(),
            length,
            entries: Vec::new(),
        }
    }

    pub fn map_path(dir: &Path) -> PathBuf {
        dir.join(MAP_FILE)
    }

    pub fn load(dir: &Path) -> Result<Option<ShaMap>, String> {
        let path = Self::map_path(dir);
        if !path.exists() {
            return Ok(None);
        }
        let data = std::fs::read_to_string(&path)
            .map_err(|e| format!("读取映射表 {} 失败：{e}", path.display()))?;
        let map: ShaMap = serde_json::from_str(&data)
            .map_err(|e| format!("解析映射表 {} 失败：{e}\n可用 `hash-mapper clear` 删除后重建（将丢失原名对应关系）。", path.display()))?;
        if map.version != 1 {
            return Err(format!(
                "映射表 {} 的版本不受支持（version={}，当前支持 1）。\n请升级工具，或先 restore/clear 后重新生成。",
                path.display(),
                map.version
            ));
        }
        Ok(Some(map))
    }

    /// 原子写入：先写临时文件并 fsync，再 rename 替换，最后 fsync 目录。
    /// 任一步骤中断都不会损坏已有映射表。
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let path = Self::map_path(dir);
        let tmp_path = dir.join(format!("{MAP_FILE}.tmp"));
        let data =
            serde_json::to_string_pretty(self).map_err(|e| format!("序列化映射表失败：{e}"))?;
        if let Err(e) = write_and_sync(&tmp_path, &data) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(format!("写入临时映射表 {} 失败：{e}", tmp_path.display()));
        }
        if let Err(e) = std::fs::rename(&tmp_path, &path) {
            let _ = std::fs::remove_file(&tmp_path);
            return Err(format!("替换映射表 {} 失败：{e}", path.display()));
        }
        // 让 rename 本身也落盘（尽力而为，部分平台不支持目录 fsync）
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
        Ok(())
    }
}

fn write_and_sync(path: &Path, data: &str) -> std::io::Result<()> {
    let mut f = std::fs::File::create(path)?;
    f.write_all(data.as_bytes())?;
    f.sync_all()
}

/// 目录级排他锁：防止两个实例同时修改同一目录导致映射表互相覆盖（数据丢失）。
/// 持有期间以 Drop 自动释放；崩溃残留的锁文件需手动删除（错误信息中有指引）。
pub struct DirLock {
    path: PathBuf,
}

impl DirLock {
    pub fn acquire(dir: &Path) -> Result<DirLock, String> {
        let path = dir.join(LOCK_FILE);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                let _ = writeln!(f, "{}", std::process::id());
                let _ = f.sync_all();
                Ok(DirLock { path })
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                let pid = std::fs::read_to_string(&path).unwrap_or_default();
                Err(format!(
                    "目录 {} 已被另一个 hash-mapper 实例占用（{}，pid={}）。\n若确认没有实例在运行（例如上次被 kill -9），请删除该文件后重试。",
                    dir.display(),
                    LOCK_FILE,
                    pid.trim()
                ))
            }
            Err(e) => Err(format!("创建锁文件 {} 失败：{e}", path.display())),
        }
    }

    /// 清理崩溃残留的临时映射表。仅在持有锁时调用才是安全的。
    pub fn sweep_stale_tmp(dir: &Path) {
        let _ = std::fs::remove_file(dir.join(format!("{MAP_FILE}.tmp")));
    }
}

impl Drop for DirLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}
