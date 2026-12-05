// Beat Saber environments, imported from the user's own Beat Saber installation
// with tools/bs_env_import (bring your own assets: no environment data is part of
// this repository).

use std::env;
use std::fs;
use std::path::{self, PathBuf};

use crate::APP_NAME;

mod lightshow;
pub use lightshow::EnvPalette;

mod pack;
pub use pack::{PackColors, PackData, load_pack};

mod runtime;
pub use runtime::EnvRuntime;

const ENV_ENVS: &str = "RSABER_ENVS";
const ENVS_DIR: &str = "environments";
pub const PACK_FILE: &str = "env.json";

pub fn get_dirs() -> Vec<PathBuf> {
    let dirs: Vec<PathBuf> = match env::var_os(ENV_ENVS) {
        Some(value) if !value.is_empty() => env::split_paths(&value).collect(),
        _ => {
            let mut dirs = Vec::new();

            if let Ok(exe) = env::current_exe() && let Some(exe_dir) = exe.parent() {
                dirs.push(exe_dir.join(ENVS_DIR));
            }

            if let Some(data_dir) = get_data_dir() {
                dirs.push(data_dir.join(APP_NAME).join(ENVS_DIR));
            }

            dirs
        },
    };

    dirs.into_iter().filter_map(|dir| path::absolute(dir).ok()).collect()
}

#[cfg(target_os = "windows")]
fn get_data_dir() -> Option<PathBuf> {
    env::var_os("APPDATA").filter(|dir| !dir.is_empty()).map(PathBuf::from)
}

#[cfg(not(target_os = "windows"))]
fn get_data_dir() -> Option<PathBuf> {
    match env::var_os("XDG_DATA_HOME") {
        Some(dir) if !dir.is_empty() => Some(PathBuf::from(dir)),
        _ => env::var_os("HOME").filter(|dir| !dir.is_empty()).map(|dir| PathBuf::from(dir).join(".local").join("share")),
    }
}

// Returns (name, directory) of all imported environment packs.
pub fn list_packs() -> Vec<(String, PathBuf)> {
    let mut packs: Vec<(String, PathBuf)> = Vec::new();

    for dir in get_dirs() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };

        for entry in entries.flatten() {
            let path = entry.path();
            if path.join(PACK_FILE).is_file() && let Some(name) = path.file_name().and_then(|name| name.to_str()) && !packs.iter().any(|(pack_name, _)| pack_name.eq_ignore_ascii_case(name)) {
                packs.push((name.to_string(), path));
            }
        }
    }

    packs.sort_by(|(name1, _), (name2, _)| name1.cmp(name2));
    packs
}

pub fn find_pack(name: &str) -> Option<PathBuf> {
    list_packs().into_iter().find(|(pack_name, _)| pack_name.eq_ignore_ascii_case(name)).map(|(_, path)| path)
}

pub fn get_env_info() -> String {
    let packs = list_packs();

    if packs.is_empty() {
        "Keine Beat-Saber-Umgebung importiert.".to_string()
    } else {
        let names: Vec<_> = packs.iter().map(|(name, _)| name.trim_end_matches("Environment")).collect();
        format!("Importierte Umgebungen: {}", names.join(", "))
    }
}

// Loads the imported environment with the given name (e.g. "InterscopeEnvironment").
pub fn load(name: &str) -> Option<PackData> {
    if name.is_empty() {
        return None;
    }

    let dir = find_pack(name)?;
    load_pack(&dir).ok()
}

// Directory with the imported Beat Saber hit sounds (see tools/bs_env_import).
pub fn find_sounds_dir() -> Option<PathBuf> {
    get_dirs().into_iter().map(|dir| dir.join("sounds")).find(|dir| dir.join("HitShortLeft1.wav").is_file())
}
