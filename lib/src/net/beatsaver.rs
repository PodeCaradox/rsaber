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
