// Beat Saber environments, imported from the user's own Beat Saber installation
// with tools/bs_env_import (bring your own assets: no environment data is part of
// this repository).

use std::env;
use std::fs;
use std::path::{self, PathBuf};

use crate::APP_NAME;

mod carphys;
mod characters;
pub use characters::CharacterPath;
mod collision;

mod songaudio;
pub use songaudio::{SongAudio, SongAudioAction};
mod evswitch;
mod fire;
mod fogenv;
pub use fogenv::gamma_to_linear;
mod fx;

mod lightgroups;
pub use lightgroups::ease; // Also used for the note jump speed events of the maps.

mod lightning;
mod lightshow;
mod lookup;

mod matlights;
mod meshparticles;
pub use lightshow::EnvPalette;

mod pack;

mod particles;
mod texmesh;
pub use pack::{PackColors, PackData, PackFlicker, PackSparks, load_pack};

mod runtime;
pub use runtime::{EnvLevel, EnvRuntime};

mod video;
pub use video::CoverImage;

const ENV_ENVS: &str = "RSABER_ENVS";
const ENVS_DIR: &str = "environments";
const SABERS_DIR: &str = "sabers"; // Custom sabers (tools/saber_import), in the environments directory.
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

// Pack of Beat Saber's menu environment (see tools/bs_env_import), not a level environment.
pub const MENU_ENV_NAME: &str = "MenuEnvironment";

// Beat Saber's menu environment (DefaultMenuEnvironment: notes lying around, the neon letters of
// the logo, the dust around the head), imported from the own installation.
pub fn load_menu() -> Option<PackData> {
    let dir = get_dirs().into_iter().map(|dir| dir.join(MENU_ENV_NAME)).find(|dir| dir.join(PACK_FILE).is_file())?;
    load_pack(&dir).ok()
}

// Returns (name, directory) of all imported environment packs (not the menu environment).
pub fn list_packs() -> Vec<(String, PathBuf)> {
    let mut packs: Vec<(String, PathBuf)> = Vec::new();

    for dir in get_dirs() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };

        for entry in entries.flatten() {
            let path = entry.path();
            if path.join(PACK_FILE).is_file() && let Some(name) = path.file_name().and_then(|name| name.to_str()) && !name.eq_ignore_ascii_case(MENU_ENV_NAME) && !packs.iter().any(|(pack_name, _)| pack_name.eq_ignore_ascii_case(name)) {
                packs.push((name.to_string(), path));
            }
        }
    }

    packs.sort_by(|(name1, _), (name2, _)| name1.cmp(name2));
    packs
}

// Color schemes of the imported environments (their default colors), like the color scheme
// presets of Beat Saber: (display name, colors). Only the start of env.json is read (the colors
// come before the meshes, see the importer).
pub fn list_color_presets() -> &'static [(String, String, crate::settings::UserColorScheme)] {
    static PRESETS: std::sync::OnceLock<Vec<(String, String, crate::settings::UserColorScheme)>> = std::sync::OnceLock::new();

    PRESETS.get_or_init(|| {
        list_packs().into_iter().filter_map(|(name, path)| {
            let colors = read_pack_colors(&path.join(PACK_FILE))?;
            let display = name.strip_suffix("Environment").unwrap_or(&name).to_string();

            Some((name, display, crate::settings::UserColorScheme {
                saber_a: colors.saber_a,
                saber_b: colors.saber_b,
                env0: colors.env0,
                env1: colors.env1,
                obstacle: colors.obstacle,
                env0_boost: if colors.supports_boost { colors.env0_boost } else { colors.env0 },
                env1_boost: if colors.supports_boost { colors.env1_boost } else { colors.env1 },
            }))
        }).collect()
    })
}

fn read_pack_colors(path: &std::path::Path) -> Option<pack::PackColors> {
    use std::io::Read;

    let mut buf = vec![0u8; 16384];
    let len = fs::File::open(path).ok()?.read(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf[..len]);

    // The object after "colors": (no nested braces inside).
    let start = text.find("\"colors\"")?;
    let open = start + text[start..].find('{')?;
    let close = open + text[open..].find('}')?;
    serde_json::from_str(&text[open..=close]).ok()
}

// Colors of the selected color scheme ("user0".."user3" or the name of an environment).
pub fn resolve_color_scheme(settings: &crate::settings::Settings) -> Option<crate::settings::UserColorScheme> {
    if let Some(index) = settings.color_scheme.strip_prefix("user").and_then(|index| index.parse::<usize>().ok()) {
        return settings.user_color_schemes.get(index).copied();
    }

    list_color_presets().iter().find(|(name, _, _)| name.eq_ignore_ascii_case(&settings.color_scheme)).map(|(_, _, colors)| *colors)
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

// Environments selectable for "Standardumgebungen überschreiben": Beat Saber lists the ones of
// type Normal (EnvironmentsListModel); the 360 environment, the tutorial and the multiplayer
// environment are not among them.
pub fn list_override_environments() -> Vec<String> {
    const NOT_NORMAL: [&str; 3] = ["GlassDesertEnvironment", "TutorialEnvironment", "MultiplayerEnvironment"];

    list_packs().into_iter().map(|(name, _)| name).filter(|name| !NOT_NORMAL.iter().any(|other| other.eq_ignore_ascii_case(name))).collect()
}

// Beat Saber OverrideEnvironmentSettings: the environment selected in UMGEBUNGEN, if "Standardumgebungen
// überschreiben" is on (and the environment is imported).
pub fn override_environment_name(settings: &crate::settings::Settings) -> Option<String> {
    if !settings.override_environments || settings.override_environment.is_empty() {
        return None;
    }

    list_override_environments().into_iter().find(|name| name.eq_ignore_ascii_case(&settings.override_environment))
}

// Environment used by Beat Saber for unknown environment names.
pub const DEFAULT_ENV_NAME: &str = "DefaultEnvironment";

// Loads the imported environment with the given name (e.g. "InterscopeEnvironment").
// Like Beat Saber, falls back to the default environment if it is not available.
pub fn load(name: &str) -> Option<PackData> {
    if !name.is_empty() && let Some(dir) = find_pack(name) && let Ok(pack_data) = load_pack(&dir) {
        return Some(pack_data);
    }

    let dir = find_pack(DEFAULT_ENV_NAME)?;
    load_pack(&dir).ok()
}

// Directory with the imported Beat Saber hit sounds (see tools/bs_env_import).
pub fn find_sounds_dir() -> Option<PathBuf> {
    get_dirs().into_iter().map(|dir| dir.join("sounds")).find(|dir| dir.join("HitShortLeft1.wav").is_file())
}

// Menu music imported from Beat Saber (the default clip "Menu" of the SongPreviewPlayer in the
// main menu scene, see tools/bs_env_import export_menu_music): Ogg Vorbis file and the length of
// the clip [s] (AudioClip.m_Length).
pub fn load_menu_music() -> Option<(std::sync::Arc<[u8]>, f32)> {
    load_sound("Menu")
}

// Sound imported from Beat Saber as Ogg Vorbis with its length (see tools/bs_env_import
// _write_clip_ogg), e.g. "Menu", "LevelCleared" or "Fireworks1": the file and the length of the
// clip [s] (AudioClip.m_Length).
pub fn load_sound(stem: &str) -> Option<(std::sync::Arc<[u8]>, f32)> {
    get_dirs().into_iter().map(|dir| dir.join("sounds")).find_map(|dir| {
        // Ogg Vorbis, short sounds (PCM in Beat Saber) as WAV.
        let data = fs::read(dir.join(format!("{}.ogg", stem))).or_else(|_| fs::read(dir.join(format!("{}.wav", stem)))).ok()?;
        let info: serde_json::Value = serde_json::from_slice(&fs::read(dir.join(format!("{}.json", stem))).ok()?).ok()?;
        let length = info.get("length")?.as_f64()? as f32;
        Some((std::sync::Arc::from(data), length))
    })
}

// Main menu logo imported from Beat Saber (see tools/bs_env_import): RGBA pixels, width, height.
pub fn load_logo() -> Option<(Vec<u8>, u32, u32)> {
    load_ui_png(&PathBuf::from("logo.png"))
}

// The logo with the flickering E off (Beat Saber: FlickeringNeonSign, sprite color black).
pub fn load_logo_e_off() -> Option<(Vec<u8>, u32, u32)> {
    load_ui_png(&PathBuf::from("logo_e_off.png"))
}

// Menu sprite imported from Beat Saber (modifier icons, main menu cards and buttons, see
// tools/bs_env_import UI_SPRITES): RGBA pixels, width, height.
pub fn load_ui_icon(name: &str) -> Option<(Vec<u8>, u32, u32)> {
    load_ui_png(&PathBuf::from("icons").join(format!("{}.png", name)))
}

fn load_ui_png(rel: &std::path::Path) -> Option<(Vec<u8>, u32, u32)> {
    let path = get_dirs().into_iter().map(|dir| dir.join("ui").join(rel)).find(|path| path.is_file())?;
    let img = image::open(path).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    (width > 0 && height > 0).then(|| (img.into_raw(), width, height))
}

// Cover of an imported custom saber (SaberDescriptor.CoverImage, see tools/saber_import):
// RGBA pixels, width, height.
pub fn load_custom_saber_cover(id: &str) -> Option<(Vec<u8>, u32, u32)> {
    if id.is_empty() {
        return None;
    }

    let file = get_dirs().into_iter().map(|dir| dir.join(SABERS_DIR).join(id)).find_map(|dir| crate::render::model::read_custom_saber_cover(&dir))?;
    let img = image::open(file).ok()?.to_rgba8();
    let (width, height) = img.dimensions();
    (width > 0 && height > 0).then(|| (img.into_raw(), width, height))
}

// Custom sabers imported with tools/saber_import (environments/sabers/<id>): (id, name, author),
// sorted by name.
pub fn list_custom_sabers() -> Vec<(String, String, String)> {
    let mut sabers: Vec<(String, String, String)> = Vec::new();

    for dir in get_dirs() {
        let Ok(entries) = fs::read_dir(dir.join(SABERS_DIR)) else {
            continue;
        };

        for entry in entries.flatten() {
            let path = entry.path();
            let Some(id) = path.file_name().and_then(|name| name.to_str()).map(str::to_string) else {
                continue;
            };

            if sabers.iter().any(|(other, _, _)| *other == id) {
                continue; // The first directory wins.
            }

            if let Some((name, author)) = crate::render::model::read_custom_saber_info(&path) {
                sabers.push((id, name, author));
            }
        }
    }

    sabers.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
    sabers
}

// The custom saber selected in the settings, None: the default saber.
pub fn load_custom_saber(id: &str) -> Option<std::rc::Rc<crate::render::model::CustomSaberData>> {
    if id.is_empty() || id.contains(['/', '\\']) || id.starts_with('.') {
        return None;
    }

    let dir = get_dirs().into_iter().map(|dir| dir.join(SABERS_DIR).join(id)).find(|dir| dir.join("saber.json").is_file())?;
    crate::render::model::CustomSaberData::load(&dir).map(std::rc::Rc::new)
}

// Note, bomb and saber models imported from Beat Saber (see tools/bs_env_import).
pub fn load_models() -> Option<std::rc::Rc<crate::render::model::BsModels>> {
    #[derive(serde::Deserialize)]
    struct ModelsFile {
        format: u32,
        vertex_count: u32,
        index_count: u32,
        meshes: std::collections::HashMap<String, ModelMesh>,
    }

    #[derive(serde::Deserialize)]
    struct ModelMesh {
        vertex_start: u32,
        vertex_count: u32,
        index_start: u32,
        index_count: u32,
    }

    let dir = get_dirs().into_iter().map(|dir| dir.join("models")).find(|dir| dir.join("models.json").is_file())?;
    let file: ModelsFile = serde_json::from_str(&fs::read_to_string(dir.join("models.json")).ok()?).ok()?;
    if file.format != pack::PACK_FORMAT {
        return None;
    }

    let bin = fs::read(dir.join("models.bin")).ok()?;
    let vertex_size = file.vertex_count as usize * 24;
    let index_size = file.index_count as usize * 2;
    if bin.len() < vertex_size + index_size {
        return None;
    }

    let vertex_data = bin[..vertex_size].to_vec();
    let index_data = bin[vertex_size..vertex_size + index_size].to_vec();

    let mut meshes = hashbrown::HashMap::new();
    for (name, mesh) in file.meshes {
        let vertex_end = mesh.vertex_start as u64 + mesh.vertex_count as u64;
        let index_end = mesh.index_start as u64 + mesh.index_count as u64;

        if mesh.index_count == 0 || vertex_end > file.vertex_count as u64 || index_end > file.index_count as u64 {
            return None;
        }

        // Validate indexes, so invalid data can't reach the GPU.

        let indexes = &index_data[mesh.index_start as usize * 2..index_end as usize * 2];
        if indexes.chunks_exact(2).any(|index| u16::from_le_bytes([index[0], index[1]]) as u32 >= mesh.vertex_count) {
            return None;
        }

        meshes.insert(name, (mesh.index_start, mesh.index_count, mesh.vertex_start as i32));
    }

    // Reflection cube map of the notes (optional): "RCUB", size, mip count, RGBA8 data.

    let reflection_opt = fs::read(dir.join("notes_reflection.bin")).ok().and_then(|bin| {
        if bin.len() < 12 || &bin[0..4] != b"RCUB" {
            return None;
        }

        let size = u32::from_le_bytes(bin[4..8].try_into().ok()?);
        let mip_count = u32::from_le_bytes(bin[8..12].try_into().ok()?);
        if !(1..=4096).contains(&size) || mip_count == 0 || mip_count > 32 - size.leading_zeros() {
            return None;
        }

        let face_len: usize = (0..mip_count).map(|mip| ((size >> mip).max(1) as usize).pow(2) * 4).sum();
        let data = bin[12..].to_vec();
        (data.len() == face_len * 6).then_some(crate::render::model::CubeData {
            size,
            mip_count,
            data,
        })
    });

    // Glows on the front of the notes (optional): "RTX1", width, height, mip count, R8 data.

    let load_tex = |filename: &str| -> Option<crate::render::model::TexData> {
        let bin = fs::read(dir.join(filename)).ok()?;
        if bin.len() < 16 || &bin[0..4] != b"RTX1" {
            return None;
        }

        let width = u32::from_le_bytes(bin[4..8].try_into().ok()?);
        let height = u32::from_le_bytes(bin[8..12].try_into().ok()?);
        let mip_count = u32::from_le_bytes(bin[12..16].try_into().ok()?);
        if !(1..=4096).contains(&width) || !(1..=4096).contains(&height) || mip_count == 0 || mip_count > 32 - width.max(height).leading_zeros() {
            return None;
        }

        let len: usize = (0..mip_count).map(|mip| (width >> mip).max(1) as usize * (height >> mip).max(1) as usize).sum();
        let data = bin[16..].to_vec();
        (data.len() == len).then_some(crate::render::model::TexData {
            width,
            height,
            mip_count,
            data,
        })
    };

    let mut models = crate::render::model::BsModels::new(vertex_data, index_data, meshes, reflection_opt);
    models.set_note_glows(load_tex("note_arrow_glow.tex"), load_tex("note_circle_glow.tex"));

    // Fake glows of the sabers and the walls (optional).

    for name in crate::render::model::BS_TEXTURES {
        if let Some(tex) = load_tex(&format!("{name}.tex")) {
            models.set_texture(name, tex);
        }
    }

    Some(std::rc::Rc::new(models))
}
