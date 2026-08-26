use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const MAP_FILE: &str = ".sha-map.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MapEntry {
    pub new: String,
    pub original: String,
    pub hash: String,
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
        let data =
            std::fs::read_to_string(&path).map_err(|e| format!("读取映射表 {} 失败：{e}", path.display()))?;
        let map: ShaMap = serde_json::from_str(&data)
            .map_err(|e| format!("解析映射表 {} 失败：{e}", path.display()))?;
        Ok(Some(map))
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        let path = Self::map_path(dir);
        let data = serde_json::to_string_pretty(self)
            .map_err(|e| format!("序列化映射表失败：{e}"))?;
        std::fs::write(&path, data).map_err(|e| format!("写入映射表 {} 失败：{e}", path.display()))
    }

    }