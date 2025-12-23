use std::{
    collections::HashMap,
    fs,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SurfnetEntry {
    pub surfnet_id: u16,
    pub rpc_port: u16,
    pub ws_port: u16,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RegistryFile {
    pub version: u32,
    pub surfnets: Vec<SurfnetEntry>,
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Resolve the registry file path.
///
/// Priority:
/// - `$SURFPOOL_SUPERVISOR_STATE_PATH`
/// - `$HOME/.surfpool/supervisor/surfnets.json`
/// - `./.surfpool/supervisor/surfnets.json`
pub fn default_registry_path() -> PathBuf {
    if let Ok(p) = std::env::var("SURFPOOL_SUPERVISOR_STATE_PATH") {
        return PathBuf::from(p);
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home)
            .join(".surfpool")
            .join("supervisor")
            .join("surfnets.json");
    }
    PathBuf::from(".surfpool")
        .join("supervisor")
        .join("surfnets.json")
}

pub fn load_registry(path: &Path) -> RegistryFile {
    let Ok(data) = fs::read_to_string(path) else {
        return RegistryFile {
            version: 1,
            surfnets: vec![],
        };
    };
    serde_json::from_str(&data).unwrap_or(RegistryFile {
        version: 1,
        surfnets: vec![],
    })
}

pub fn save_registry(path: &Path, registry: &RegistryFile) -> Result<(), String> {
    let dir = path.parent().unwrap_or(Path::new("."));
    fs::create_dir_all(dir).map_err(|e| format!("Failed to create registry dir {dir:?}: {e}"))?;
    let data = serde_json::to_string_pretty(registry)
        .map_err(|e| format!("Failed to encode registry: {e}"))?;
    fs::write(path, data).map_err(|e| format!("Failed to write registry {path:?}: {e}"))?;
    Ok(())
}

pub fn map_to_registry(entries: &HashMap<u16, SurfnetEntry>) -> RegistryFile {
    let mut surfnets: Vec<SurfnetEntry> = entries.values().cloned().collect();
    surfnets.sort_by_key(|e| e.surfnet_id);
    RegistryFile { version: 1, surfnets }
}


