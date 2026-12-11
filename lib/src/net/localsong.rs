// Local songs: maps which are loaded from disk instead of beatsaver.com. Supported are zip
// files (as downloaded from beatsaver.com) and unzipped map folders (e.g. from Beat Saber's
// CustomLevels). They are searched in these directories:
// - RSABER_MAPS: list of directories (separated like PATH), replaces the defaults below.
// - <directory of the executable>/maps
// - Linux: $XDG_DATA_HOME/rsaber/maps (default: ~/.local/share/rsaber/maps)
// - Windows: %APPDATA%\rsaber\maps
// Local songs are referenced by file URLs, so the song selection can treat them the same way
// as the songs from beatsaver.com (see SongZipRequest).

use std::env;
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{self, Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::SystemTime;

use hashbrown::{HashMap, HashSet};
use image::ImageError as image_Error;
use reqwest::Client;
use serde_json::{Error as json_Error, Value};
use url::Url;
use zip::ZipArchive;
use zip::result::ZipError;

use crate::APP_NAME;
use crate::asset::{AssetError, AssetFileBox, AssetManagerRc};
use crate::net::{ImageResponse, Request};
use crate::net::image::decode_image;
use crate::net::songzip::{AssetManager, Content};
use crate::songdef::{CHAR_STANDARD, SongDifficulty};
use crate::songinfo::{Error as SongInfoError, SongInfo};

const ENV_MAPS: &str = "RSABER_MAPS";
const MAPS_DIR: &str = "maps";
const INFO_FILENAME: &str = "info.dat"; // Lowercase, see MapSource.
const ZIP_EXTENSION: &str = "zip";

static CACHE: LazyLock<Mutex<HashMap<PathBuf, CacheEntry>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static HASH_CACHE: LazyLock<Mutex<HashMap<PathBuf, (SystemTime, Option<String>)>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
const PLAYLISTS_DIR: &str = "playlists";

#[derive(Clone)]
pub struct LocalSong {
    url: Url,
    name: String,
    title: String, // With sub title.
    author: String,
    level_author: String,
    bpm_opt: Option<f32>,
    duration_opt: Option<f32>, // [s]
    cover_filename_opt: Option<String>,
    difficulties: Box<[SongDifficulty]>, // Standard characteristic, sorted.
    pack_opt: Option<LocalPack>,
    key_opt: Option<String>, // BeatSaver key from the filename (like Beat Saber's CustomLevels: "key (song - mapper)").
}

// Music pack of a song (e.g. the imported Beat Saber DLC, see tools/bs_env_import).
#[derive(Clone)]
pub struct LocalPack {
    pub id: String,
    pub name: String,
    pub order: i64,
    pub index: i64, // Position of the song in the pack (song order of Beat Saber).
    pub cover_filename_opt: Option<String>,
}

impl LocalSong {
    pub fn scan(query: &str) -> Vec<Self> {
        // Implementation notes:
        // - Only Info.dat is read from the maps and the results are cached (until the
        //   modification time changes), so it is fast enough to be called on every search.
        // - Maps which can't be loaded are ignored.
        // - All terms of the query have to match (case-insensitive).

        let terms: Box<[String]> = query.split_whitespace().map(str::to_lowercase).collect();

        let mut songs = Vec::new();
        let mut seen_dirs = HashSet::new();
        let mut cache = CACHE.lock().unwrap();

        for dir in get_dirs() {
            if !seen_dirs.insert(dir.clone()) {
                continue;
            }

            let Ok(entries) = fs::read_dir(&dir) else {
                continue; // Directory doesn't exist.
            };

            for entry in entries.flatten() {
                let path = entry.path();

                let Ok(modified) = fs::metadata(&path).and_then(|metadata| metadata.modified()) else {
                    continue;
                };

                let cached_opt = cache.get(&path).filter(|cache_entry| cache_entry.modified == modified).map(|cache_entry| cache_entry.song_opt.clone());

                let song_opt = match cached_opt {
                    Some(song_opt) => song_opt,
                    None => {
                        let song_opt = Self::load(&path).ok();
                        cache.insert(path, CacheEntry {
                            modified,
                            song_opt: song_opt.clone(),
                        });

                        song_opt
                    },
                };

                if let Some(song) = song_opt && song.matches(&terms) {
                    songs.push(song);
                }
            }
        }

        songs.sort_by_cached_key(|song| song.name.to_lowercase());
        songs
    }

    pub fn get_url(&self) -> &Url {
        // File URL of the zip file or the folder.

        &self.url
    }

    pub fn get_name(&self) -> &str {
        &self.name
    }

    pub fn get_level_author(&self) -> &str {
        &self.level_author
    }

    pub fn get_title(&self) -> &str {
        &self.title
    }

    pub fn get_author(&self) -> &str {
        &self.author
    }

    pub fn get_bpm_opt(&self) -> Option<f32> {
        self.bpm_opt
    }

    pub fn get_duration_opt(&self) -> Option<f32> {
        // Only v4 maps contain the duration.

        self.duration_opt
    }

    pub fn get_cover_filename_opt(&self) -> Option<&str> {
        self.cover_filename_opt.as_deref()
    }

    pub fn get_difficulties(&self) -> &[SongDifficulty] {
        &self.difficulties
    }

    pub fn get_pack_opt(&self) -> Option<&LocalPack> {
        self.pack_opt.as_ref()
    }

    pub fn get_key_opt(&self) -> Option<&str> {
        self.key_opt.as_deref()
    }

    // BeatSaver hash of the map (SHA-1 of Info.dat and the difficulty files, lowercase hex),
    // cached until the map changes.
    pub fn get_hash_opt(&self) -> Option<String> {
        let path = get_path(&self.url).ok()?;
        let modified = fs::metadata(&path).and_then(|metadata| metadata.modified()).ok()?;

        let mut cache = HASH_CACHE.lock().unwrap();

        if let Some((cached_modified, hash_opt)) = cache.get(&path) && *cached_modified == modified {
            return hash_opt.clone();
        }

        let hash_opt = compute_hash(&path).ok();
        cache.insert(path, (modified, hash_opt.clone()));
        hash_opt
    }

    // Deletes the map (zip file or folder). Music packs (imported from Beat Saber) can't be deleted.
    pub fn delete(&self) -> Result<(), LocalSongError> {
        if self.pack_opt.is_some() {
            return Err(LocalSongError::InvalidPath);
        }

        let path = get_path(&self.url)?;

        if path.is_dir() {
            fs::remove_dir_all(&path)?;
        } else {
            fs::remove_file(&path)?;
        }

        CACHE.lock().unwrap().remove(&path);
        HASH_CACHE.lock().unwrap().remove(&path);

        Ok(())
    }

    // Song of a file URL (e.g. of a level of the list).
    pub fn find(url: &Url) -> Option<Self> {
        Self::scan("").into_iter().find(|local_song| local_song.get_url() == url)
    }

    fn load(path: &Path) -> Result<Self, LocalSongError> {
        let url = Url::from_file_path(path).map_err(|_| LocalSongError::InvalidPath)?;
        let info = MapSource::open(path)?.read(INFO_FILENAME)?;

        // Let SongInfo parse Info.dat, so only songs which can be played are listed.

        let song_info = SongInfo::load(create_info_asset_mgr(&info))?;

        let mut difficulties: Vec<_> = song_info.get_beatmap_infos().iter()
            .filter(|beatmap_info| beatmap_info.get_characteristic() == CHAR_STANDARD)
            .map(|beatmap_info| beatmap_info.get_difficulty())
            .collect();
        difficulties.sort_unstable();
        difficulties.dedup();

        let title = song_info.get_title();
        let author = song_info.get_author();
        let name = if author.is_empty() { title.to_string() } else { format!("{} - {}", title, author) };

        // Information which is only needed for the song list is taken from Info.dat directly
        // (v2: "_" prefixed keys, v4: camelCase keys). A UTF-8 byte order mark is skipped (like
        // SongInfo does).

        let value: Value = serde_json::from_slice(info.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&info))?;

        let level_author = match get_str(&value, "/_levelAuthorName") {
            Some(level_author) => level_author.to_string(),
            None => get_v4_mappers(&value),
        };

        let bpm_opt = get_f32(&value, "/_beatsPerMinute").or_else(|| get_f32(&value, "/audio/bpm")).filter(|bpm| *bpm > 0.0);
        let duration_opt = get_f32(&value, "/audio/songDuration").filter(|duration| *duration > 0.0); // Some maps have 0.

        let cover_filename_opt = get_str(&value, "/_coverImageFilename")
            .or_else(|| get_str(&value, "/coverImageFilename"))
            .filter(|cover_filename| !cover_filename.is_empty())
            .map(str::to_string);

        // Music pack (Info.dat customData, written by the DLC import).

        let pack_opt = value.pointer("/customData/rsaber/pack").and_then(|pack| {
            let id = pack.get("id")?.as_str()?.to_string();

            Some(LocalPack {
                name: pack.get("name").and_then(Value::as_str).unwrap_or(&id).to_string(),
                order: pack.get("order").and_then(Value::as_i64).unwrap_or(0),
                index: pack.get("index").and_then(Value::as_i64).unwrap_or(i64::MAX),
                cover_filename_opt: pack.get("coverImageFilename").and_then(Value::as_str).filter(|cover_filename| !cover_filename.is_empty()).map(str::to_string),
                id,
            })
        });

        Ok(Self {
            url,
            name,
            title: title.to_string(),
            author: author.to_string(),
            level_author,
            bpm_opt,
            duration_opt,
            cover_filename_opt,
            difficulties: difficulties.into_boxed_slice(),
            pack_opt,
            key_opt: get_key_from_path(path),
        })
    }

    fn matches(&self, terms: &[String]) -> bool {
        let text = format!("{} {}", self.name, self.level_author).to_lowercase();
        terms.iter().all(|term| text.contains(term.as_str()))
    }
}

struct CacheEntry {
    modified: SystemTime,
    song_opt: Option<LocalSong>, // None: not a (supported) map.
}

pub struct LocalSongAudioRequest {
    url: Url,
}

impl LocalSongAudioRequest {
    pub fn new(url: Url) -> Self {
        Self {
            url,
        }
    }
}

// Part of the song played as preview in the level selection (Beat Saber: previewStartTime,
// previewDuration of Info.dat), (start, duration) [s].
pub type PreviewSegment = (f32, f32);

// Audio of a song preview: the audio file, the part to play and the music volume [dB] (Beat
// Saber: loudness correction of the level).
pub type PreviewAudio = (AssetFileBox, Option<PreviewSegment>, f32);

impl Request for LocalSongAudioRequest {
    type Response = PreviewAudio;
    type Error = LocalSongError;

    async fn exec(self, _client: Client) -> Result<Self::Response, Self::Error> {
        // Load the audio file of a local song (e.g. for preview).

        let path = get_path(&self.url)?;
        let asset_mgr = load_map(&path)?;
        let song_info = SongInfo::load(Arc::clone(&asset_mgr))?;

        let segment_opt = MapSource::open(&path).ok()
            .and_then(|mut source| source.read(INFO_FILENAME).ok())
            .and_then(|info| serde_json::from_slice::<Value>(info.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&info)).ok())
            .and_then(|value| {
                let start = get_f32(&value, "/_previewStartTime").or_else(|| get_f32(&value, "/audio/previewStartTime"))?;
                let duration = get_f32(&value, "/_previewDuration").or_else(|| get_f32(&value, "/audio/previewDuration"))?;
                (start >= 0.0 && duration > 0.0).then_some((start, duration))
            });

        Ok((asset_mgr.open(song_info.get_song_filename())?, segment_opt, song_info.get_music_volume()))
    }
}

// Stats of the difficulties of a local song (like the level details of Beat Saber):
// (characteristic, difficulty, notes, obstacles, bombs).
pub struct LocalSongStatsRequest {
    url: Url,
}

impl LocalSongStatsRequest {
    pub fn new(url: Url) -> Self {
        Self {
            url,
        }
    }
}

impl Request for LocalSongStatsRequest {
    type Response = Vec<(String, SongDifficulty, usize, usize, usize)>;
    type Error = LocalSongError;

    async fn exec(self, _client: Client) -> Result<Self::Response, Self::Error> {
        let asset_mgr = load_map(&get_path(&self.url)?)?;
        let song_info = SongInfo::load(asset_mgr)?;

        Ok(song_info.get_beatmap_infos().iter()
            .filter_map(|beatmap_info| beatmap_info.load().ok().map(|beatmap| (beatmap_info.get_characteristic().to_string(), beatmap_info.get_difficulty(), beatmap.get_notes().len(), beatmap.get_obstacles().len(), beatmap.get_bombs().len())))
            .collect())
    }
}

pub struct LocalCoverRequest {
    url: Url,
    cover_filename: String,
}

impl LocalCoverRequest {
    pub fn new(url: Url, cover_filename: String) -> Self {
        Self {
            url,
            cover_filename,
        }
    }
}

impl Request for LocalCoverRequest {
    type Response = ImageResponse;
    type Error = LocalSongError;

    async fn exec(self, _client: Client) -> Result<Self::Response, Self::Error> {
        let buf = MapSource::open(&get_path(&self.url)?)?.read(&self.cover_filename)?;

        Ok(decode_image(buf)?)
    }
}

#[expect(unused)]
#[derive(Debug)]
pub enum LocalSongError {
    InvalidPath,
    NotFound,
    Io(io::Error),
    Zip(ZipError),
    Json(json_Error),
    Song(SongInfoError),
    Asset(AssetError),
    Image(image_Error),
}

impl From<io::Error> for LocalSongError {
    fn from(value: io::Error) -> Self {
        LocalSongError::Io(value)
    }
}

impl From<ZipError> for LocalSongError {
    fn from(value: ZipError) -> Self {
        LocalSongError::Zip(value)
    }
}

impl From<json_Error> for LocalSongError {
    fn from(value: json_Error) -> Self {
        LocalSongError::Json(value)
    }
}

impl From<SongInfoError> for LocalSongError {
    fn from(value: SongInfoError) -> Self {
        LocalSongError::Song(value)
    }
}

impl From<AssetError> for LocalSongError {
    fn from(value: AssetError) -> Self {
        LocalSongError::Asset(value)
    }
}

impl From<image_Error> for LocalSongError {
    fn from(value: image_Error) -> Self {
        LocalSongError::Image(value)
    }
}

// BeatSaver key of a map from its filename: "1a2b (Song - Mapper).zip", "1a2b.zip" or a folder.
fn get_key_from_path(path: &Path) -> Option<String> {
    let filename = path.file_name()?.to_str()?;
    let stem = if path.is_dir() { filename } else { filename.rsplit_once('.').map_or(filename, |(stem, _)| stem) };
    let key = stem.split_once(" (").map_or(stem, |(key, _)| key).trim();

    (!key.is_empty() && key.len() <= 8 && key.chars().all(|c| c.is_ascii_hexdigit())).then(|| key.to_lowercase())
}

// Hash like BeatSaver: SHA-1 of Info.dat followed by the difficulty files in the order of Info.dat.
fn compute_hash(path: &Path) -> Result<String, LocalSongError> {
    let mut source = MapSource::open(path)?;
    let info = source.read(INFO_FILENAME)?;
    let value: Value = serde_json::from_slice(info.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&info))?;

    let mut filenames: Vec<String> = Vec::new();

    if let Some(sets) = value.get("_difficultyBeatmapSets").and_then(Value::as_array) {
        // v2
        for set in sets {
            for beatmap in set.get("_difficultyBeatmaps").and_then(Value::as_array).into_iter().flatten() {
                if let Some(filename) = beatmap.get("_beatmapFilename").and_then(Value::as_str) {
                    filenames.push(filename.to_string());
                }
            }
        }
    } else if let Some(beatmaps) = value.get("difficultyBeatmaps").and_then(Value::as_array) {
        // v4 (beatmap and lightshow files).
        for beatmap in beatmaps {
            for key in ["beatmapDataFilename", "lightshowDataFilename"] {
                if let Some(filename) = beatmap.get(key).and_then(Value::as_str) && !filenames.iter().any(|other| other == filename) {
                    filenames.push(filename.to_string());
                }
            }
        }
    }

    let mut data = info;
    for filename in filenames {
        data.extend(source.read(&filename)?);
    }

    Ok(super::playlist::sha1_hex(&data))
}

// Folder for downloaded maps: the first maps folder which exists (otherwise the first one,
// created).
pub(crate) fn get_download_dir() -> Option<PathBuf> {
    let dirs = get_dirs();
    let dir = dirs.iter().find(|dir| dir.is_dir()).or_else(|| dirs.first())?.clone();

    fs::create_dir_all(&dir).ok()?;
    Some(dir)
}

// Folder of the playlists (.bplist like the PlaylistManager mod of Beat Saber): next to the
// maps folder for downloads.
pub(crate) fn get_playlists_dir() -> Option<PathBuf> {
    let dirs = get_dirs();
    let dir = dirs.iter().find(|dir| dir.is_dir()).or_else(|| dirs.first())?;

    Some(dir.parent().map_or_else(|| dir.join(PLAYLISTS_DIR), |parent| parent.join(PLAYLISTS_DIR)))
}

pub(super) fn get_path(url: &Url) -> Result<PathBuf, LocalSongError> {
    url.to_file_path().map_err(|_| LocalSongError::InvalidPath)
}

pub(super) fn load_map(path: &Path) -> Result<AssetManagerRc, LocalSongError> {
    // Load all files of the map into memory, like SongZipRequest does.

    let content = MapSource::open(path)?.read_all()?;
    Ok(Arc::new(AssetManager::new(content)))
}

enum MapSource {
    Zip(ZipArchive<File>, HashMap<String, String>), // Lowercase filename -> name of the zip entry.
    Dir(HashMap<String, PathBuf>), // Lowercase filename -> path.
}

impl MapSource {
    fn open(path: &Path) -> Result<Self, LocalSongError> {
        if path.is_dir() {
            // Unzipped map: the files are expected to be directly in the folder.

            let mut paths = HashMap::new();

            for entry in fs::read_dir(path)?.flatten() {
                let entry_path = entry.path();

                if entry_path.is_file() && let Some(filename) = entry_path.file_name().and_then(|filename| filename.to_str()) {
                    let key = filename.to_lowercase();
                    paths.insert(key, entry_path);
                }
            }

            Ok(Self::Dir(paths))
        } else if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case(ZIP_EXTENSION)) {
            let zip = ZipArchive::new(File::open(path)?)?;

            let mut entry_names = Vec::new();
            for entry_name in zip.file_names() {
                entry_names.push(entry_name?.to_string());
            }

            // Maps are usually zipped without a folder, but tolerate a single top-level folder:
            // use the folder of Info.dat as root.

            let prefix = entry_names.iter()
                .filter_map(|entry_name| get_info_prefix(entry_name))
                .min_by_key(|prefix| prefix.len())
                .unwrap_or("")
                .to_string();

            let mut names = HashMap::new();

            for entry_name in entry_names {
                if let Some(filename) = entry_name.strip_prefix(prefix.as_str()) && !filename.is_empty() && !filename.ends_with('/') {
                    let key = filename.to_lowercase();
                    names.insert(key, entry_name);
                }
            }

            Ok(Self::Zip(zip, names))
        } else {
            Err(LocalSongError::NotFound) // Not a map.
        }
    }

    fn read(&mut self, filename: &str) -> Result<Vec<u8>, LocalSongError> {
        let key = filename.trim_start_matches('/').to_lowercase();

        match self {
            Self::Zip(zip, names) => {
                let entry_name = names.get(&key).ok_or(LocalSongError::NotFound)?;
                let mut file = zip.by_name(entry_name)?;

                let mut buf = Vec::new();
                file.read_to_end(&mut buf)?;

                Ok(buf)
            },
            Self::Dir(paths) => {
                let path = paths.get(&key).ok_or(LocalSongError::NotFound)?;

                Ok(fs::read(path)?)
            },
        }
    }

    fn read_all(mut self) -> Result<Content, LocalSongError> {
        let filenames: Vec<String> = match &self {
            Self::Zip(_, names) => names.keys().cloned().collect(),
            Self::Dir(paths) => paths.keys().cloned().collect(),
        };

        let mut content = Content::new();

        for filename in filenames {
            let buf = self.read(&filename)?;
            content.insert(format!("/{}", filename), Arc::from(buf));
        }

        Ok(content)
    }
}

fn get_dirs() -> Vec<PathBuf> {
    let dirs: Vec<PathBuf> = match env::var_os(ENV_MAPS) {
        Some(value) if !value.is_empty() => env::split_paths(&value).collect(),
        _ => {
            let mut dirs = Vec::new();

            // Next to the executable, e.g. for a portable installation (like on Steam Frame).

            if let Ok(exe) = env::current_exe() && let Some(exe_dir) = exe.parent() {
                dirs.push(exe_dir.join(MAPS_DIR));
            }

            if let Some(data_dir) = get_data_dir() {
                dirs.push(data_dir.join(APP_NAME).join(MAPS_DIR));
            }

            dirs
        },
    };

    // File URLs need absolute paths.

    dirs.into_iter().filter_map(|dir| path::absolute(dir).ok()).collect()
}

#[cfg(target_os = "windows")]
fn get_data_dir() -> Option<PathBuf> {
    env::var_os("APPDATA").filter(|dir| !dir.is_empty()).map(PathBuf::from)
}

#[cfg(not(target_os = "windows"))]
fn get_data_dir() -> Option<PathBuf> {
    // See https://specifications.freedesktop.org/basedir-spec/latest/ .

    match env::var_os("XDG_DATA_HOME") {
        Some(dir) if !dir.is_empty() => Some(PathBuf::from(dir)),
        _ => env::var_os("HOME").filter(|dir| !dir.is_empty()).map(|dir| PathBuf::from(dir).join(".local").join("share")),
    }
}

fn get_info_prefix(entry_name: &str) -> Option<&str> {
    // If the zip entry is Info.dat, then return its folder prefix (e.g. "" or "folder/").

    let split = entry_name.len().checked_sub(INFO_FILENAME.len())?;
    let prefix = entry_name.get(..split)?;
    let filename = entry_name.get(split..)?;

    (filename.eq_ignore_ascii_case(INFO_FILENAME) && (prefix.is_empty() || prefix.ends_with('/'))).then_some(prefix)
}

fn create_info_asset_mgr(info: &[u8]) -> AssetManagerRc {
    let mut content = Content::new();
    content.insert(format!("/{}", INFO_FILENAME), Arc::from(info));

    Arc::new(AssetManager::new(content))
}

fn get_str<'a>(value: &'a Value, pointer: &str) -> Option<&'a str> {
    value.pointer(pointer).and_then(Value::as_str)
}

fn get_f32(value: &Value, pointer: &str) -> Option<f32> {
    value.pointer(pointer).and_then(Value::as_f64).map(|value| value as f32)
}

fn get_v4_mappers(value: &Value) -> String {
    let mut mappers: Vec<&str> = Vec::new();

    for beatmap in value.pointer("/difficultyBeatmaps").and_then(Value::as_array).into_iter().flatten() {
        for mapper in beatmap.pointer("/beatmapAuthors/mappers").and_then(Value::as_array).into_iter().flatten() {
            if let Some(mapper) = mapper.as_str() && !mappers.contains(&mapper) {
                mappers.push(mapper);
            }
        }
    }

    mappers.join(", ")
}
