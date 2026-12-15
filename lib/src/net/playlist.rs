// Playlists like the PlaylistManager mod of Beat Saber: .bplist files (JSON) in the playlists
// folder, so they can be exchanged with the PC tools (e.g. BeatSaver, ModAssistant,
// PlaylistManager). Unknown fields are kept when a playlist is saved.

use std::fs;
use std::io::{self, Cursor};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::net::ImageResponse;
use crate::net::image::decode_image;
use crate::net::localsong;

const EXTENSIONS: &[&str] = &["bplist", "json"];
const ID_PREFIX: &str = "playlist:";
const AUTHOR: &str = "rsaber";
const COVER_SIZE: u32 = 256;

pub struct Playlist {
    path: PathBuf,
    value: Value,
}

// Song of a playlist: BeatSaver key and/or hash (at least one of them).
#[derive(Clone)]
pub struct PlaylistSong {
    pub key_opt: Option<String>,
    pub hash_opt: Option<String>,
    pub song_name: String,
    pub level_author_name: String,
}

impl PlaylistSong {
    pub fn matches(&self, key_opt: Option<&str>, hash_opt: Option<&str>) -> bool {
        let eq = |a: &Option<String>, b: Option<&str>| match (a, b) {
            (Some(a), Some(b)) => !a.is_empty() && a.eq_ignore_ascii_case(b),
            _ => false,
        };

        eq(&self.key_opt, key_opt) || eq(&self.hash_opt, hash_opt)
    }

    fn from_value(value: &Value) -> Option<Self> {
        let get = |key: &str| value.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);

        // Hash from the level id, if there is no hash field ("custom_level_<HASH>").
        let hash_opt = get("hash").or_else(|| get("levelid").and_then(|level_id| level_id.strip_prefix("custom_level_").map(str::to_string)));
        let key_opt = get("key").map(|key| key.to_lowercase());

        if key_opt.is_none() && hash_opt.is_none() {
            return None; // E.g. an OST/DLC level (only levelid), not supported in playlists for now.
        }

        Some(Self {
            key_opt,
            hash_opt,
            song_name: get("songName").or_else(|| get("name")).unwrap_or_default(),
            level_author_name: get("levelAuthorName").unwrap_or_default(),
        })
    }

    fn to_value(&self) -> Value {
        let mut map = Map::new();

        if let Some(key) = &self.key_opt {
            map.insert("key".to_string(), json!(key));
        }
        if let Some(hash) = &self.hash_opt {
            map.insert("hash".to_string(), json!(hash.to_lowercase()));
            map.insert("levelid".to_string(), json!(format!("custom_level_{}", hash.to_uppercase())));
        }
        map.insert("songName".to_string(), json!(self.song_name));
        map.insert("levelAuthorName".to_string(), json!(self.level_author_name));

        Value::Object(map)
    }
}

impl Playlist {
    // All playlists, sorted by title.
    pub fn list() -> Vec<Self> {
        let Some(dir) = localsong::get_playlists_dir() else {
            return Vec::new();
        };

        let Ok(entries) = fs::read_dir(&dir) else {
            return Vec::new();
        };

        let mut playlists: Vec<Self> = entries.flatten()
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|extension| extension.to_str()).is_some_and(|extension| EXTENSIONS.iter().any(|other| extension.eq_ignore_ascii_case(other))))
            .filter_map(|path| Self::load(&path))
            .collect();

        playlists.sort_by_cached_key(|playlist| playlist.get_title().to_lowercase());
        playlists
    }

    pub fn find(id: &str) -> Option<Self> {
        let filename = id.strip_prefix(ID_PREFIX)?;
        let path = localsong::get_playlists_dir()?.join(filename);

        Self::load(&path)
    }

    pub fn is_id(id: &str) -> bool {
        id.starts_with(ID_PREFIX)
    }

    fn load(path: &Path) -> Option<Self> {
        let buf = fs::read(path).ok()?;
        let value: Value = serde_json::from_slice(buf.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&buf)).ok()?;

        value.is_object().then(|| Self {
            path: path.to_path_buf(),
            value,
        })
    }

    // New (empty) playlist with a unique filename.
    pub fn create(title: &str) -> Option<Self> {
        let dir = localsong::get_playlists_dir()?;
        fs::create_dir_all(&dir).ok()?;

        let base: String = title.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
        let base = if base.trim_matches('_').is_empty() { "playlist".to_string() } else { base };

        let path = (0..1000).map(|index| {
            if index == 0 { dir.join(format!("{}.bplist", base)) } else { dir.join(format!("{}_{}.bplist", base, index)) }
        }).find(|path| !path.exists())?;

        let playlist = Self {
            path,
            value: json!({
                "playlistTitle": title,
                "playlistAuthor": AUTHOR,
                "playlistDescription": "",
                "songs": [],
                "image": "",
            }),
        };

        playlist.save().ok()?;
        Some(playlist)
    }

    // Playlist of BeatSaver (the .bplist of playlists/id/{id}/download): saved in the playlists
    // folder, a playlist with the same customData.syncURL (imported before) is replaced, so the
    // import updates it like the sync of the PlaylistManager mod.
    pub fn import(value: Value) -> Option<Self> {
        if !value.is_object() {
            return None;
        }

        let sync_url_opt = sync_url(&value);

        let existing_opt = sync_url_opt.and_then(|sync_url| Self::list().into_iter().find(|playlist| playlist.get_sync_url() == Some(sync_url)));

        let playlist = match existing_opt {
            Some(existing) => Self {
                path: existing.path,
                value,
            },
            None => {
                let title = value.get("playlistTitle").and_then(Value::as_str).filter(|title| !title.trim().is_empty()).unwrap_or("BeatSaver").to_string();
                let mut playlist = Self::create(&title)?;
                playlist.value = value;
                playlist
            },
        };

        playlist.save().ok()?;
        Some(playlist)
    }

    pub fn get_sync_url(&self) -> Option<&str> {
        sync_url(&self.value)
    }

    // Title for a new playlist ("Playlist 1", "Playlist 2", ...).
    pub fn new_title() -> String {
        let titles: Vec<String> = Self::list().iter().map(|playlist| playlist.get_title()).collect();

        (1..).map(|index| format!("Playlist {}", index)).find(|title| !titles.contains(title)).unwrap()
    }

    pub fn get_id(&self) -> String {
        format!("{}{}", ID_PREFIX, self.path.file_name().and_then(|filename| filename.to_str()).unwrap_or_default())
    }

    pub fn get_title(&self) -> String {
        self.value.get("playlistTitle").and_then(Value::as_str).filter(|title| !title.trim().is_empty()).map(str::to_string)
            .unwrap_or_else(|| self.path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default().to_string())
    }

    pub fn set_title(&mut self, title: &str) {
        self.value["playlistTitle"] = json!(title);
    }

    // Cover (PNG/JPEG), base64 with or without data URL prefix.
    pub fn get_image_data(&self) -> Option<Vec<u8>> {
        let image = self.value.get("image").and_then(Value::as_str)?;
        let image = image.split_once("base64,").map_or(image, |(_, data)| data);

        base64_decode(image).filter(|data| !data.is_empty())
    }

    pub fn set_image_png(&mut self, png: &[u8]) {
        self.value["image"] = json!(format!("data:image/png;base64,{}", base64_encode(png)));
    }

    pub fn get_songs(&self) -> Vec<PlaylistSong> {
        self.value.get("songs").and_then(Value::as_array).into_iter().flatten().filter_map(PlaylistSong::from_value).collect()
    }

    pub fn contains(&self, key_opt: Option<&str>, hash_opt: Option<&str>) -> bool {
        self.get_songs().iter().any(|song| song.matches(key_opt, hash_opt))
    }

    // Adds the song (at the end), if it's not in the playlist yet.
    pub fn add_song(&mut self, song: &PlaylistSong) -> bool {
        if self.contains(song.key_opt.as_deref(), song.hash_opt.as_deref()) {
            return false;
        }

        if !self.value.get("songs").is_some_and(Value::is_array) {
            self.value["songs"] = json!([]);
        }

        self.value["songs"].as_array_mut().unwrap().push(song.to_value());
        true
    }

    pub fn remove_song(&mut self, key_opt: Option<&str>, hash_opt: Option<&str>) -> bool {
        let Some(songs) = self.value.get_mut("songs").and_then(Value::as_array_mut) else {
            return false;
        };

        let len = songs.len();
        songs.retain(|value| !PlaylistSong::from_value(value).is_some_and(|song| song.matches(key_opt, hash_opt)));
        songs.len() != len
    }

    pub fn save(&self) -> io::Result<()> {
        let buf = serde_json::to_vec_pretty(&self.value).map_err(io::Error::other)?;
        let tmp_path = self.path.with_extension("tmp");

        fs::write(&tmp_path, buf)?;
        fs::rename(&tmp_path, &self.path)
    }

    pub fn delete(self) -> io::Result<()> {
        fs::remove_file(&self.path)
    }
}

// Url the playlist was downloaded from (PlaylistManager: customData.syncURL).
fn sync_url(value: &Value) -> Option<&str> {
    value.get("customData").and_then(|custom_data| custom_data.get("syncURL")).and_then(Value::as_str).map(str::trim).filter(|url| !url.is_empty())
}

// Cover of a playlist: decoded for the UI.
pub fn decode_playlist_cover(data: &[u8]) -> Option<ImageResponse> {
    decode_image(data).ok()
}

// Cover of a playlist from an image of the UI (RGBA): scaled down and encoded as PNG.
pub fn encode_playlist_cover(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let img = ::image::RgbaImage::from_raw(width, height, rgba.to_vec())?;
    let img = if width > COVER_SIZE || height > COVER_SIZE { ::image::imageops::thumbnail(&img, COVER_SIZE, COVER_SIZE) } else { img };

    let mut buf = Cursor::new(Vec::new());
    ::image::DynamicImage::ImageRgba8(img).write_to(&mut buf, ::image::ImageFormat::Png).ok()?;

    Some(buf.into_inner())
}

// Base64 (standard alphabet, with padding). The base64 crate is not a direct dependency.

const BASE64_CHARS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_encode(data: &[u8]) -> String {
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);

    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);

        for index in 0..4 {
            if index <= chunk.len() {
                s.push(BASE64_CHARS[((n >> (18 - 6 * index)) & 0x3f) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }

    s
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let mut data = Vec::with_capacity(s.len() * 3 / 4);
    let mut n: u32 = 0;
    let mut bits = 0;

    for c in s.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };

        n = (n << 6) | u32::from(value);
        bits += 6;

        if bits >= 8 {
            bits -= 8;
            data.push((n >> bits) as u8);
            n &= (1 << bits) - 1;
        }
    }

    Some(data)
}

// SHA-1 (for the BeatSaver hash of local maps). The sha1 crate is not a direct dependency.
pub(super) fn sha1_hex(data: &[u8]) -> String {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];

    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for block in msg.chunks(64) {
        let mut w = [0u32; 80];

        for (index, word) in block.chunks(4).enumerate() {
            w[index] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for index in 16..80 {
            w[index] = (w[index - 3] ^ w[index - 8] ^ w[index - 14] ^ w[index - 16]).rotate_left(1);
        }

        let [mut a, mut b, mut c, mut d, mut e] = h;

        for (index, word) in w.iter().enumerate() {
            let (f, k) = match index {
                0..=19 => ((b & c) | (!b & d), 0x5A827999),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                _ => (b ^ c ^ d, 0xCA62C1D6),
            };

            let temp = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(*word);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        for (value, add) in h.iter_mut().zip([a, b, c, d, e]) {
            *value = value.wrapping_add(add);
        }
    }

    h.iter().map(|value| format!("{:08x}", value)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sync_url() {
        let value = json!({"playlistTitle": "A", "songs": [], "customData": {"syncURL": " https://api.beatsaver.com/playlists/id/1/download "}});
        assert_eq!(sync_url(&value), Some("https://api.beatsaver.com/playlists/id/1/download"));
        assert_eq!(sync_url(&json!({"customData": {"syncURL": ""}})), None);
        assert_eq!(sync_url(&json!({"songs": []})), None);
    }

    #[test]
    fn test_sha1() {
        assert_eq!(sha1_hex(b""), "da39a3ee5e6b4b0d3255bfef95601890afd80709");
        assert_eq!(sha1_hex(b"abc"), "a9993e364706816aba3e25717850c26c9cd0d89d");
        assert_eq!(sha1_hex(&[b'a'; 1000]), "291e9a6c66994949b57ba5e650361e98fc36b1ba");
    }

    #[test]
    fn test_base64() {
        for data in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar"] {
            assert_eq!(base64_decode(&base64_encode(data)).unwrap(), data);
        }
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
    }
}
