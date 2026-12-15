// See https://api.beatsaver.com/docs/index.html for API description.
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

use reqwest::{Client, Error as reqwest_Error};
use serde::Deserialize;
use serde_json::Value;
use url::Url;

use crate::asset::AssetManagerRc;
use crate::net::{LocalSongError, Request};
use crate::net::localsong;
use crate::songdef::SongDifficulty;

static API: LazyLock<Url> = LazyLock::new(|| Url::parse("https://beatsaver.com/api/").expect("Invalid url"));

pub struct BeatSaverSearchRequest {
    query: String,
    order: String,
    ascending: bool,
    page: u32,
    ranked_only: bool,
    min_nps: Option<f32>,
    max_nps: Option<f32>,
    min_duration: Option<u32>, // [s]
    max_duration: Option<u32>,
}

impl BeatSaverSearchRequest {
    pub fn new<S: AsRef<str>>(query: S, order: S, ascending: bool) -> Self { // TODO: separate type parameters for query, order.
        Self {
            query: query.as_ref().to_string(),
            order: order.as_ref().to_string(),
            ascending,
            page: 0,
            ranked_only: false,
            min_nps: None,
            max_nps: None,
            min_duration: None,
            max_duration: None,
        }
    }

    // Page of the results (0: first page).
    pub fn with_page(mut self, page: u32) -> Self {
        self.page = page;
        self
    }

    // Filters of the BeatSaver browser: only ranked maps, notes per second, duration.
    pub fn with_filters(mut self, ranked_only: bool, (min_nps, max_nps): (Option<f32>, Option<f32>), (min_duration, max_duration): (Option<u32>, Option<u32>)) -> Self {
        self.ranked_only = ranked_only;
        self.min_nps = min_nps;
        self.max_nps = max_nps;
        self.min_duration = min_duration;
        self.max_duration = max_duration;
        self
    }
}

impl Request for BeatSaverSearchRequest {
    type Response = BeatSaverSearchResponse;
    type Error = reqwest_Error;

    async fn exec(self, client: Client) -> Result<Self::Response, Self::Error> {
        let url = API.join(&format!("search/text/{}", self.page)).expect("Invalid url");

        let mut query = vec![
            ("q", self.query.clone()),
            ("order", self.order.clone()),
            ("ascending", if self.ascending { "true" } else { "false" }.to_string()),
            ("pageSize", PAGE_SIZE.to_string()),
        ];

        if self.ranked_only {
            query.push(("leaderboard", "Ranked".to_string()));
            query.push(("ranked", "true".to_string())); // Older API versions.
        }
        if let Some(min_nps) = self.min_nps {
            query.push(("minNps", format!("{}", min_nps)));
        }
        if let Some(max_nps) = self.max_nps {
            query.push(("maxNps", format!("{}", max_nps)));
        }
        if let Some(min_duration) = self.min_duration {
            query.push(("minDuration", min_duration.to_string()));
        }
        if let Some(max_duration) = self.max_duration {
            query.push(("maxDuration", max_duration.to_string()));
        }

        client.get(url)
            .query(&query)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
    }
}

// Results per page of the search.
pub const PAGE_SIZE: u32 = 40;

#[derive(Deserialize)]
pub struct BeatSaverSearchResponse {
    docs: Vec<BeatSaverSong>,
}

impl BeatSaverSearchResponse {
    pub fn get_songs(&self) -> &[BeatSaverSong] {
        &self.docs
    }
}

#[derive(Deserialize)]
pub struct BeatSaverSong {
    #[serde(default)]
    id: String, // Key, e.g. "1a2b"
    name: String,
    uploader: BeatSaverSongUploader,
    metadata: BeatSaverSongMetadata,
    stats: BeatSaverSongStats,
    versions: Vec<BeatSaverSongVersion>,
    #[serde(default)]
    ranked: bool,
    #[serde(default)]
    curator: Option<Value>,
}

impl BeatSaverSong {
    pub fn get_key(&self) -> &str {
        &self.id
    }

    pub fn is_ranked(&self) -> bool {
        self.ranked
    }

    pub fn is_curated(&self) -> bool {
        self.curator.as_ref().is_some_and(|curator| !curator.is_null())
    }

    pub fn get_name(&self) -> &str {
        &self.name
    }

    pub fn get_uploader(&self) -> &BeatSaverSongUploader {
        &self.uploader
    }

    pub fn get_metadata(&self) -> &BeatSaverSongMetadata {
        &self.metadata
    }

    pub fn get_stats(&self) -> &BeatSaverSongStats {
        &self.stats
    }

    pub fn get_published_version(&self) -> Option<&BeatSaverSongVersion> {
        self.versions.iter().find(|version| version.get_state() == "Published")
    }
}

#[derive(Deserialize)]
pub struct BeatSaverSongUploader {
    name: String,
}

impl BeatSaverSongUploader {
    pub fn get_name(&self) -> &str {
        &self.name
    }
}

#[derive(Deserialize)]
pub struct BeatSaverSongMetadata {
    bpm: f32, // TODO: validate > 0
    duration: i32, // TODO: validate > 0
    #[serde(rename = "songName", default)]
    song_name: String,
    #[serde(rename = "songSubName", default)]
    song_sub_name: String,
    #[serde(rename = "songAuthorName", default)]
    song_author_name: String,
    #[serde(rename = "levelAuthorName", default)]
    level_author_name: String,
}

impl BeatSaverSongMetadata {
    pub fn get_song_name(&self) -> &str {
        &self.song_name
    }

    pub fn get_song_sub_name(&self) -> &str {
        &self.song_sub_name
    }

    pub fn get_song_author_name(&self) -> &str {
        &self.song_author_name
    }

    pub fn get_level_author_name(&self) -> &str {
        &self.level_author_name
    }

    pub fn get_bpm(&self) -> f32 {
        self.bpm
    }

    pub fn get_duration(&self) -> i32 {
        self.duration
    }
}

#[derive(Deserialize)]
pub struct BeatSaverSongStats {
    score: f32, // TODO: validate >= 0
    #[serde(default)]
    upvotes: u32,
    #[serde(default)]
    downvotes: u32,
}

impl BeatSaverSongStats {
    pub fn get_score(&self) -> f32 {
        self.score
    }

    pub fn get_votes(&self) -> (u32, u32) {
        (self.upvotes, self.downvotes)
    }
}

#[derive(Deserialize)]
pub struct BeatSaverSongVersion {
    #[serde(default)]
    hash: String,
    state: String,
    #[serde(rename = "coverURL")]
    cover_url: Url,
    #[serde(rename = "previewURL")]
    preview_url: Url,
    #[serde(rename = "downloadURL")]
    download_url: Url,
    #[serde(rename = "diffs")]
    variants: Vec<BeatSaverSongVariant>,
}

impl BeatSaverSongVersion {
    pub fn get_hash(&self) -> &str {
        &self.hash
    }

    pub fn get_state(&self) -> &str {
        &self.state
    }

    pub fn get_cover_url(&self) -> &Url {
        &self.cover_url
    }

    pub fn get_preview_url(&self) -> &Url {
        &self.preview_url
    }

    pub fn get_download_url(&self) -> &Url {
        &self.download_url
    }

    pub fn get_variants(&self) -> &[BeatSaverSongVariant] {
        &self.variants
    }
}

#[derive(Deserialize)]
pub struct BeatSaverSongVariant {
    characteristic: String,
    difficulty: SongDifficulty,
    #[serde(default)]
    notes: u32,
    #[serde(default)]
    bombs: u32,
    #[serde(default)]
    obstacles: u32,
    #[serde(default)]
    nps: f32,
}

impl BeatSaverSongVariant {
    // Stats like in the level details of Beat Saber: (notes, obstacles, bombs, notes per second).
    pub fn get_stats(&self) -> (u32, u32, u32, f32) {
        (self.notes, self.obstacles, self.bombs, self.nps)
    }

    pub fn get_characteristic(&self) -> &str {
        &self.characteristic
    }

    pub fn get_difficulty(&self) -> SongDifficulty {
        self.difficulty
    }
}

// Maps by key and by hash (e.g. the songs of a playlist which are not downloaded yet). BeatSaver
// returns a single map for one id and an object (id -> map) for several ids (at most 50).
pub struct BeatSaverMapsRequest {
    keys: Vec<String>,
    hashes: Vec<String>,
}

impl BeatSaverMapsRequest {
    pub fn new(keys: Vec<String>, hashes: Vec<String>) -> Self {
        Self {
            keys,
            hashes,
        }
    }
}

impl Request for BeatSaverMapsRequest {
    type Response = Vec<BeatSaverSong>;
    type Error = reqwest_Error;

    async fn exec(self, client: Client) -> Result<Self::Response, Self::Error> {
        let mut songs = Vec::new();

        for (kind, ids) in [("ids", &self.keys), ("hash", &self.hashes)] {
            for chunk in ids.chunks(50) {
                let path = format!("maps/{}/{}", kind, chunk.join(","));
                let url = API.join(&path).expect("Invalid url");

                let response = client.get(url).send().await?;
                if response.status() == reqwest::StatusCode::NOT_FOUND {
                    continue; // Single map which is not on BeatSaver (anymore).
                }

                let value: Value = response.error_for_status()?.json().await?;

                if value.get("id").is_some() {
                    songs.extend(serde_json::from_value::<BeatSaverSong>(value).ok());
                } else if let Value::Object(map) = value {
                    songs.extend(map.into_iter().filter_map(|(_, value)| serde_json::from_value::<BeatSaverSong>(value).ok()));
                }
            }
        }

        Ok(songs)
    }
}

// Download of a map into the maps folder (like Beat Saber's CustomLevels: "key (song - mapper)"),
// with progress (0..1). The map is loaded afterwards, so it can be played right away.
pub struct BeatSaverDownloadRequest {
    url: Url,
    filename: String,
    progress_func: Arc<dyn Fn(f32) + Send + Sync>,
}

impl BeatSaverDownloadRequest {
    pub fn new(url: Url, filename: String, progress_func: Arc<dyn Fn(f32) + Send + Sync>) -> Self {
        Self {
            url,
            filename,
            progress_func,
        }
    }
}

#[expect(unused)]
#[derive(Debug)]
pub enum BeatSaverDownloadError {
    Fetch(reqwest_Error),
    Io(std::io::Error),
    Local(LocalSongError),
    NoMapsDir,
}

impl From<reqwest_Error> for BeatSaverDownloadError {
    fn from(value: reqwest_Error) -> Self {
        BeatSaverDownloadError::Fetch(value)
    }
}

impl From<std::io::Error> for BeatSaverDownloadError {
    fn from(value: std::io::Error) -> Self {
        BeatSaverDownloadError::Io(value)
    }
}

impl From<LocalSongError> for BeatSaverDownloadError {
    fn from(value: LocalSongError) -> Self {
        BeatSaverDownloadError::Local(value)
    }
}

impl Request for BeatSaverDownloadRequest {
    type Response = (PathBuf, AssetManagerRc);
    type Error = BeatSaverDownloadError;

    async fn exec(self, client: Client) -> Result<Self::Response, Self::Error> {
        let dir = localsong::get_download_dir().ok_or(BeatSaverDownloadError::NoMapsDir)?;
        let path = dir.join(&self.filename);
        let tmp_path = dir.join(format!("{}.part", self.filename));

        let mut response = client.get(self.url)
            .send()
            .await?
            .error_for_status()?;

        let total = response.content_length().unwrap_or(0);
        let mut file = fs::File::create(&tmp_path)?;
        let mut done: u64 = 0;
        let mut last_progress = -1.0;

        (self.progress_func)(0.0);

        while let Some(chunk) = response.chunk().await? {
            file.write_all(&chunk)?;
            done += chunk.len() as u64;

            if total > 0 {
                let progress = (done as f32 / total as f32).min(1.0);
                if progress - last_progress >= 0.02 {
                    last_progress = progress;
                    (self.progress_func)(progress);
                }
            }
        }

        file.flush()?;
        drop(file);
        fs::rename(&tmp_path, &path)?;

        (self.progress_func)(1.0);

        let asset_mgr = localsong::load_map(&path)?;
        Ok((path, asset_mgr))
    }
}

// Playlists of a BeatSaver user (like the playlists on beatsaver.com/profile/<id>#playlists):
// the user is looked up by name (GET users/name/{name}), then the page of their playlists
// (GET playlists/user/{userId}/{page}).
pub struct BeatSaverUserPlaylistsRequest {
    user_name: String,
    page: u32,
}

impl BeatSaverUserPlaylistsRequest {
    pub fn new<S: AsRef<str>>(user_name: S, page: u32) -> Self {
        Self {
            user_name: user_name.as_ref().trim().to_string(),
            page,
        }
    }
}

#[derive(Debug)]
pub enum BeatSaverPlaylistError {
    Fetch(reqwest_Error),
    UserNotFound,
    NotFound,
    Invalid,
}

impl From<reqwest_Error> for BeatSaverPlaylistError {
    fn from(value: reqwest_Error) -> Self {
        BeatSaverPlaylistError::Fetch(value)
    }
}

impl std::fmt::Display for BeatSaverPlaylistError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BeatSaverPlaylistError::Fetch(e) => write!(f, "Netzwerkfehler: {}", e),
            BeatSaverPlaylistError::UserNotFound => write!(f, "Benutzer nicht gefunden"),
            BeatSaverPlaylistError::NotFound => write!(f, "Playlist nicht gefunden"),
            BeatSaverPlaylistError::Invalid => write!(f, "Ungültige Antwort von BeatSaver"),
        }
    }
}

pub struct BeatSaverUserPlaylistsResponse {
    pub user: BeatSaverUser,
    pub playlists: Vec<BeatSaverPlaylist>,
}

impl Request for BeatSaverUserPlaylistsRequest {
    type Response = BeatSaverUserPlaylistsResponse;
    type Error = BeatSaverPlaylistError;

    async fn exec(self, client: Client) -> Result<Self::Response, Self::Error> {
        if self.user_name.is_empty() {
            return Err(BeatSaverPlaylistError::UserNotFound);
        }

        let mut url = API.clone();
        url.path_segments_mut().map_err(|_| BeatSaverPlaylistError::Invalid)?.pop_if_empty().extend(["users", "name", self.user_name.as_str()]);

        let response = client.get(url).send().await?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(BeatSaverPlaylistError::UserNotFound);
        }
        let user: BeatSaverUser = parse_user(&response.error_for_status()?.text().await?).ok_or(BeatSaverPlaylistError::UserNotFound)?;

        let url = API.join(&format!("playlists/user/{}/{}", user.id, self.page)).expect("Invalid url");
        let text = client.get(url).send().await?.error_for_status()?.text().await?;
        let playlists = parse_playlists(&text).ok_or(BeatSaverPlaylistError::Invalid)?;

        Ok(BeatSaverUserPlaylistsResponse {
            user,
            playlists,
        })
    }
}

// Page of the maps of a playlist (GET playlists/id/{id}/{page}): the playlist and its maps in
// their order.
pub struct BeatSaverPlaylistRequest {
    id: u64,
    page: u32,
}

impl BeatSaverPlaylistRequest {
    pub fn new(id: u64, page: u32) -> Self {
        Self {
            id,
            page,
        }
    }
}

pub struct BeatSaverPlaylistPage {
    pub playlist: BeatSaverPlaylist,
    pub maps: Vec<BeatSaverSong>,
}

impl Request for BeatSaverPlaylistRequest {
    type Response = BeatSaverPlaylistPage;
    type Error = BeatSaverPlaylistError;

    async fn exec(self, client: Client) -> Result<Self::Response, Self::Error> {
        let url = API.join(&format!("playlists/id/{}/{}", self.id, self.page)).expect("Invalid url");

        let response = client.get(url).send().await?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(BeatSaverPlaylistError::NotFound);
        }

        parse_playlist_page(&response.error_for_status()?.text().await?).ok_or(BeatSaverPlaylistError::Invalid)
    }
}

// The playlist as .bplist of BeatSaver (GET playlists/id/{id}/download, with the cover and
// customData.syncURL like the PlaylistManager mod expects).
pub struct BeatSaverPlaylistFileRequest {
    url: Url,
}

impl BeatSaverPlaylistFileRequest {
    pub fn new(playlist: &BeatSaverPlaylist) -> Self {
        let url = playlist.download_url.clone()
            .unwrap_or_else(|| API.join(&format!("playlists/id/{}/download", playlist.id)).expect("Invalid url"));

        Self {
            url,
        }
    }
}

impl Request for BeatSaverPlaylistFileRequest {
    type Response = Value;
    type Error = BeatSaverPlaylistError;

    async fn exec(self, client: Client) -> Result<Self::Response, Self::Error> {
        let response = client.get(self.url).send().await?;
        if response.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(BeatSaverPlaylistError::NotFound);
        }

        let buf = response.error_for_status()?.bytes().await?;
        serde_json::from_slice::<Value>(buf.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&buf)).ok()
            .filter(|value| value.get("songs").is_some_and(Value::is_array))
            .ok_or(BeatSaverPlaylistError::Invalid)
    }
}

// Results per page of the playlists of a user and of the maps of a playlist (BeatSaver: 20 and
// 100, the "more" arrow is shown for a full page).
pub const PLAYLISTS_PAGE_SIZE: usize = 20;
pub const PLAYLIST_MAPS_PAGE_SIZE: usize = 100;

#[derive(Clone, Debug, Deserialize)]
pub struct BeatSaverUser {
    pub id: u64,
    #[serde(default)]
    pub name: String,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct BeatSaverPlaylistStats {
    #[serde(rename = "totalMaps", default)]
    pub total_maps: u32,
    #[serde(rename = "mapperCount", default)]
    pub mapper_count: u32,
    #[serde(rename = "totalDuration", default)]
    pub total_duration: u64, // [s]
}

#[derive(Clone, Debug, Deserialize)]
pub struct BeatSaverPlaylist {
    #[serde(rename = "playlistId")]
    pub id: u64,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(rename = "playlistImage", default)]
    pub image_url: Option<Url>,
    #[serde(rename = "playlistImage512", default)]
    pub image512_url: Option<Url>,
    #[serde(default)]
    pub owner: Option<BeatSaverUser>,
    #[serde(default)]
    pub curator: Option<BeatSaverUser>,
    #[serde(default)]
    pub stats: Option<BeatSaverPlaylistStats>,
    #[serde(rename = "downloadURL", default)]
    pub download_url: Option<Url>,
    #[serde(rename = "type", default)]
    pub kind: String, // Public, Private, System, Search
}

impl BeatSaverPlaylist {
    pub fn get_total_maps(&self) -> u32 {
        self.stats.as_ref().map_or(0, |stats| stats.total_maps)
    }

    // Cover for the list: the small image (the 512 one as fallback).
    pub fn get_cover_url(&self) -> Option<&Url> {
        self.image_url.as_ref().or(self.image512_url.as_ref())
    }
}

fn parse_user(text: &str) -> Option<BeatSaverUser> {
    serde_json::from_str(text).ok()
}

// Playlists of a page: {"docs": [...]} (unparsable entries are skipped).
fn parse_playlists(text: &str) -> Option<Vec<BeatSaverPlaylist>> {
    let value: Value = serde_json::from_str(text).ok()?;
    let docs = value.get("docs")?.as_array()?;

    Some(docs.iter().filter_map(|doc| serde_json::from_value::<BeatSaverPlaylist>(doc.clone()).ok()).collect())
}

// {"playlist": {...}, "maps": [{"map": {...}, "order": 1.0}, ...]}, maps sorted by their order.
fn parse_playlist_page(text: &str) -> Option<BeatSaverPlaylistPage> {
    let value: Value = serde_json::from_str(text).ok()?;
    let playlist = serde_json::from_value::<BeatSaverPlaylist>(value.get("playlist")?.clone()).ok()?;

    let mut maps: Vec<(f64, BeatSaverSong)> = value.get("maps").and_then(Value::as_array).into_iter().flatten()
        .filter_map(|entry| {
            let song = serde_json::from_value::<BeatSaverSong>(entry.get("map")?.clone()).ok()?;
            Some((entry.get("order").and_then(Value::as_f64).unwrap_or(f64::MAX), song))
        })
        .collect();
    maps.sort_by(|a, b| a.0.total_cmp(&b.0));

    Some(BeatSaverPlaylistPage {
        playlist,
        maps: maps.into_iter().map(|(_, song)| song).collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const USER: &str = include_str!("testdata/beatsaver_user.json");
    const PLAYLISTS: &str = include_str!("testdata/beatsaver_playlists.json");
    const PLAYLIST_PAGE: &str = include_str!("testdata/beatsaver_playlist_page.json");

    #[test]
    fn user() {
        let user = parse_user(USER).unwrap();
        assert_eq!(user.id, 4284201);
        assert_eq!(user.name, "Tester");
    }

    #[test]
    fn playlists() {
        let playlists = parse_playlists(PLAYLISTS).unwrap();
        assert_eq!(playlists.len(), 2); // The broken third entry is skipped.

        let playlist = &playlists[0];
        assert_eq!(playlist.id, 12345);
        assert_eq!(playlist.name, "Favorite Bangers");
        assert_eq!(playlist.get_total_maps(), 42);
        assert_eq!(playlist.owner.as_ref().unwrap().name, "Tester");
        assert_eq!(playlist.get_cover_url().unwrap().as_str(), "https://cdn.beatsaver.com/playlist/12345.jpg");
        assert_eq!(playlist.download_url.as_ref().unwrap().as_str(), "https://api.beatsaver.com/playlists/id/12345/download");
        assert_eq!(playlist.kind, "Public");

        // Minimal entry: no stats, no images, no download url.
        let playlist = &playlists[1];
        assert_eq!(playlist.id, 678);
        assert_eq!(playlist.get_total_maps(), 0);
        assert!(playlist.get_cover_url().is_none());
        assert_eq!(BeatSaverPlaylistFileRequest::new(playlist).url.as_str(), "https://beatsaver.com/api/playlists/id/678/download");
    }

    #[test]
    fn playlist_page() {
        let page = parse_playlist_page(PLAYLIST_PAGE).unwrap();
        assert_eq!(page.playlist.id, 12345);

        // Sorted by their order (not the order of the response).
        let keys: Vec<&str> = page.maps.iter().map(|song| song.get_key()).collect();
        assert_eq!(keys, ["1a2b", "3c4d"]);
        assert_eq!(page.maps[0].get_published_version().unwrap().get_hash(), "abcdef0123456789abcdef0123456789abcdef01");
    }

    #[test]
    fn broken_responses() {
        assert!(parse_user("{}").is_none());
        assert!(parse_playlists("[]").is_none());
        assert!(parse_playlist_page("{\"maps\": []}").is_none());
    }
}
