// Search for new maps on BeatSaver with filters, like the BetterSongSearch mod of Beat Saber:
// the filters BeatSaver supports are sent with the search (/search/text/{page}, see
// https://api.beatsaver.com/docs/swagger.json), the others (already downloaded maps, NJS,
// difficulty, characteristic, AI maps) are applied here. A page of the results is filled from
// several pages of BeatSaver, if the filters remove maps.

use std::collections::HashSet;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use reqwest::Client;
use serde::{Deserialize, Serialize};

use crate::net::{BeatSaverSong, BsApiError, LocalSong, PAGE_SIZE, Request, api_get};
use crate::net::beatsaver::{API, parse_search_response};
use crate::songdef::SongDifficulty;

// Filters of the BeatSaver search (stored in the settings). 0 means "no limit" for the ranges.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BsFilter {
    pub existing: u32, // 0: all maps, 1: hide downloaded maps, 2: only downloaded maps.
    pub leaderboard: u32, // 0: all, 1: ranked (ScoreSaber or BeatLeader), 2: ScoreSaber, 3: BeatLeader.
    pub curated: bool,
    pub verified: bool, // Only verified mappers.
    pub hide_ai: bool, // Hide maps of automappers and maps with declared AI content.
    pub min_nps: f32,
    pub max_nps: f32,
    pub min_njs: f32,
    pub max_njs: f32,
    pub min_bpm: f32,
    pub max_bpm: f32,
    pub min_duration: u32, // [s]
    pub max_duration: u32,
    pub difficulty: i32, // -1: any, else SongDifficulty index (Easy 0 .. ExpertPlus 4).
    pub characteristic: String, // "" any, else the serialized name, e.g. "Standard".
    pub min_rating: u32, // [%] of the BeatSaver score.
    pub min_votes: u32, // Up and down votes.
    pub uploaded_days: u32, // Only maps uploaded in the last days (0: any time).
    pub tag: String, // BeatSaver tag ("" any), e.g. "tech" or "pop".
}

impl Default for BsFilter {
    fn default() -> Self {
        Self {
            existing: 0,
            leaderboard: 0,
            curated: false,
            verified: false,
            hide_ai: true, // Like BeatSaver's search (automapper maps are excluded unless asked for).
            min_nps: 0.0,
            max_nps: 0.0,
            min_njs: 0.0,
            max_njs: 0.0,
            min_bpm: 0.0,
            max_bpm: 0.0,
            min_duration: 0,
            max_duration: 0,
            difficulty: -1,
            characteristic: String::new(),
            min_rating: 0,
            min_votes: 0,
            uploaded_days: 0,
            tag: String::new(),
        }
    }
}

// Rows of the filter panel: label and the choices (value, text). The order is the one of the
// panel.
pub const FILTER_EXISTING: &[(u32, &str)] = &[(0, "Alle zeigen"), (1, "Ausblenden"), (2, "Nur vorhandene")];
pub const FILTER_LEADERBOARD: &[(u32, &str)] = &[(0, "Alle"), (1, "Ranked"), (2, "ScoreSaber"), (3, "BeatLeader")];
pub const FILTER_MIN_NPS: &[(f32, &str)] = &[(0.0, "Egal"), (1.0, "1"), (2.0, "2"), (3.0, "3"), (4.0, "4"), (5.0, "5"), (6.0, "6"), (7.0, "7"), (8.0, "8"), (10.0, "10")];
pub const FILTER_MAX_NPS: &[(f32, &str)] = &[(0.0, "Egal"), (2.0, "2"), (3.0, "3"), (4.0, "4"), (5.0, "5"), (6.0, "6"), (7.0, "7"), (8.0, "8"), (10.0, "10"), (12.0, "12"), (15.0, "15")];
pub const FILTER_MIN_NJS: &[(f32, &str)] = &[(0.0, "Egal"), (8.0, "8"), (10.0, "10"), (12.0, "12"), (14.0, "14"), (16.0, "16"), (18.0, "18"), (20.0, "20")];
pub const FILTER_MAX_NJS: &[(f32, &str)] = &[(0.0, "Egal"), (10.0, "10"), (12.0, "12"), (14.0, "14"), (16.0, "16"), (18.0, "18"), (20.0, "20"), (22.0, "22"), (25.0, "25")];
pub const FILTER_MIN_BPM: &[(f32, &str)] = &[(0.0, "Egal"), (80.0, "80"), (100.0, "100"), (120.0, "120"), (140.0, "140"), (160.0, "160"), (180.0, "180"), (200.0, "200"), (250.0, "250")];
pub const FILTER_MAX_BPM: &[(f32, &str)] = &[(0.0, "Egal"), (100.0, "100"), (120.0, "120"), (140.0, "140"), (160.0, "160"), (180.0, "180"), (200.0, "200"), (250.0, "250"), (300.0, "300")];
pub const FILTER_MIN_DURATION: &[(u32, &str)] = &[(0, "Egal"), (60, "1:00"), (90, "1:30"), (120, "2:00"), (150, "2:30"), (180, "3:00"), (240, "4:00"), (300, "5:00")];
pub const FILTER_MAX_DURATION: &[(u32, &str)] = &[(0, "Egal"), (90, "1:30"), (120, "2:00"), (150, "2:30"), (180, "3:00"), (240, "4:00"), (300, "5:00"), (420, "7:00"), (600, "10:00")];
pub const FILTER_DIFFICULTY: &[(i32, &str)] = &[(-1, "Alle"), (0, "Einfach"), (1, "Normal"), (2, "Schwer"), (3, "Experte"), (4, "Experte+")];
pub const FILTER_CHARACTERISTIC: &[(&str, &str)] = &[("", "Alle"), ("Standard", "Standard"), ("OneSaber", "Ein Schwert"), ("NoArrows", "Keine Pfeile"), ("90Degree", "90 Grad"), ("360Degree", "360 Grad"), ("Lightshow", "Lightshow"), ("Lawless", "Lawless"), ("Legacy", "Legacy")];
pub const FILTER_MIN_RATING: &[(u32, &str)] = &[(0, "Egal"), (50, "50 %"), (60, "60 %"), (70, "70 %"), (80, "80 %"), (90, "90 %")];
pub const FILTER_MIN_VOTES: &[(u32, &str)] = &[(0, "Egal"), (10, "10"), (25, "25"), (50, "50"), (100, "100"), (250, "250"), (500, "500"), (1000, "1000")];
pub const FILTER_UPLOADED: &[(u32, &str)] = &[(0, "Immer"), (7, "Letzte Woche"), (30, "Letzter Monat"), (90, "Letzte 3 Monate"), (365, "Letztes Jahr"), (730, "Letzte 2 Jahre")];
pub const FILTER_TAG: &[(&str, &str)] = &[
    ("", "Alle"),
    ("accuracy", "Accuracy"), ("balanced", "Balanced"), ("challenge", "Challenge"), ("dance-style", "Dance"), ("fitness", "Fitness"), ("speed", "Speed"), ("tech", "Tech"),
    ("alternative", "Alternative"), ("anime", "Anime"), ("electronic", "Electronic"), ("dubstep", "Dubstep"), ("drum-and-bass", "Drum and Bass"), ("hip-hop-rap", "Hip-Hop"), ("house", "House"),
    ("j-pop", "J-Pop"), ("k-pop", "K-Pop"), ("metal", "Metal"), ("nightcore", "Nightcore"), ("pop", "Pop"), ("rock", "Rock"), ("speedcore", "Speedcore"),
    ("video-game-soundtrack", "Videospiel"), ("tv-movie-soundtrack", "Film und TV"), ("vocaloid", "Vocaloid"),
];
pub const FILTER_ONOFF: &[(bool, &str)] = &[(false, "Aus"), (true, "An")];

// Index of a value in the choices of a row (the first one if not found).
pub fn choice_index<T: PartialEq>(choices: &[(T, &str)], value: &T) -> usize {
    choices.iter().position(|(choice, _)| choice == value).unwrap_or(0)
}

// Rows of the filter panel (label, choice texts, selected index), in the order of BsFilter::set_row().
pub fn filter_rows(filter: &BsFilter) -> Vec<(&'static str, Vec<&'static str>, usize)> {
    fn texts<T>(choices: &[(T, &'static str)]) -> Vec<&'static str> {
        choices.iter().map(|(_, text)| *text).collect()
    }

    vec![
        ("Vorhandene Songs", texts(FILTER_EXISTING), choice_index(FILTER_EXISTING, &filter.existing)),
        ("Rangliste", texts(FILTER_LEADERBOARD), choice_index(FILTER_LEADERBOARD, &filter.leaderboard)),
        ("Kuratiert", texts(FILTER_ONOFF), choice_index(FILTER_ONOFF, &filter.curated)),
        ("Verifizierte Mapper", texts(FILTER_ONOFF), choice_index(FILTER_ONOFF, &filter.verified)),
        ("KI-Maps ausblenden", texts(FILTER_ONOFF), choice_index(FILTER_ONOFF, &filter.hide_ai)),
        ("Schwierigkeit", texts(FILTER_DIFFICULTY), choice_index(FILTER_DIFFICULTY, &filter.difficulty)),
        ("Charakteristik", texts(FILTER_CHARACTERISTIC), choice_index(FILTER_CHARACTERISTIC, &filter.characteristic.as_str())),
        ("Min. NPS", texts(FILTER_MIN_NPS), choice_index(FILTER_MIN_NPS, &filter.min_nps)),
        ("Max. NPS", texts(FILTER_MAX_NPS), choice_index(FILTER_MAX_NPS, &filter.max_nps)),
        ("Min. NJS", texts(FILTER_MIN_NJS), choice_index(FILTER_MIN_NJS, &filter.min_njs)),
        ("Max. NJS", texts(FILTER_MAX_NJS), choice_index(FILTER_MAX_NJS, &filter.max_njs)),
        ("Min. BPM", texts(FILTER_MIN_BPM), choice_index(FILTER_MIN_BPM, &filter.min_bpm)),
        ("Max. BPM", texts(FILTER_MAX_BPM), choice_index(FILTER_MAX_BPM, &filter.max_bpm)),
        ("Min. Länge", texts(FILTER_MIN_DURATION), choice_index(FILTER_MIN_DURATION, &filter.min_duration)),
        ("Max. Länge", texts(FILTER_MAX_DURATION), choice_index(FILTER_MAX_DURATION, &filter.max_duration)),
        ("Min. Bewertung", texts(FILTER_MIN_RATING), choice_index(FILTER_MIN_RATING, &filter.min_rating)),
        ("Min. Stimmen", texts(FILTER_MIN_VOTES), choice_index(FILTER_MIN_VOTES, &filter.min_votes)),
        ("Hochgeladen", texts(FILTER_UPLOADED), choice_index(FILTER_UPLOADED, &filter.uploaded_days)),
        ("Stil / Genre", texts(FILTER_TAG), choice_index(FILTER_TAG, &filter.tag.as_str())),
    ]
}

impl BsFilter {
    // Sets the value of a row of the panel (see filter_rows()) to a choice.
    pub fn set_row(&mut self, row: usize, choice: usize) {
        fn pick<T: Clone>(choices: &[(T, &str)], choice: usize) -> T {
            choices[choice.min(choices.len() - 1)].0.clone()
        }

        match row {
            0 => self.existing = pick(FILTER_EXISTING, choice),
            1 => self.leaderboard = pick(FILTER_LEADERBOARD, choice),
            2 => self.curated = pick(FILTER_ONOFF, choice),
            3 => self.verified = pick(FILTER_ONOFF, choice),
            4 => self.hide_ai = pick(FILTER_ONOFF, choice),
            5 => self.difficulty = pick(FILTER_DIFFICULTY, choice),
            6 => self.characteristic = pick(FILTER_CHARACTERISTIC, choice).to_string(),
            7 => self.min_nps = pick(FILTER_MIN_NPS, choice),
            8 => self.max_nps = pick(FILTER_MAX_NPS, choice),
            9 => self.min_njs = pick(FILTER_MIN_NJS, choice),
            10 => self.max_njs = pick(FILTER_MAX_NJS, choice),
            11 => self.min_bpm = pick(FILTER_MIN_BPM, choice),
            12 => self.max_bpm = pick(FILTER_MAX_BPM, choice),
            13 => self.min_duration = pick(FILTER_MIN_DURATION, choice),
            14 => self.max_duration = pick(FILTER_MAX_DURATION, choice),
            15 => self.min_rating = pick(FILTER_MIN_RATING, choice),
            16 => self.min_votes = pick(FILTER_MIN_VOTES, choice),
            17 => self.uploaded_days = pick(FILTER_UPLOADED, choice),
            18 => self.tag = pick(FILTER_TAG, choice).to_string(),
            _ => (),
        }
    }

    // Short description of the active filters (like Beat Saber's filter text of the search).
    pub fn describe(&self) -> String {
        let defaults = filter_rows(&BsFilter::default());
        filter_rows(self).iter().zip(defaults.iter())
            .filter(|(row, default)| row.2 != default.2)
            .map(|(row, _)| format!("{}: {}", row.0, row.1[row.2]))
            .collect::<Vec<_>>()
            .join(", ")
    }

    // Query parameters of BeatSaver's search for the filters it supports
    // (https://api.beatsaver.com/docs/swagger.json, /search/text/{page}).
    pub fn query_params(&self, now_secs: u64) -> Vec<(&'static str, String)> {
        let mut params = Vec::new();

        match self.leaderboard {
            1 => params.push(("leaderboard", "Ranked".to_string())),
            2 => params.push(("leaderboard", "ScoreSaber".to_string())),
            3 => params.push(("leaderboard", "BeatLeader".to_string())),
            _ => (),
        }
        if self.curated {
            params.push(("curated", "true".to_string()));
        }
        if self.verified {
            params.push(("verified", "true".to_string()));
        }
        params.push(("automapper", if self.hide_ai { "false" } else { "true" }.to_string()));

        let range_f = |params: &mut Vec<(&'static str, String)>, (min_name, max_name): (&'static str, &'static str), min: f32, max: f32| {
            if min > 0.0 {
                params.push((min_name, format!("{}", min)));
            }
            if max > 0.0 {
                params.push((max_name, format!("{}", max)));
            }
        };
        range_f(&mut params, ("minNps", "maxNps"), self.min_nps, self.max_nps);
        range_f(&mut params, ("minBpm", "maxBpm"), self.min_bpm, self.max_bpm);

        if self.min_duration > 0 {
            params.push(("minDuration", self.min_duration.to_string()));
        }
        if self.max_duration > 0 {
            params.push(("maxDuration", self.max_duration.to_string()));
        }
        if self.min_rating > 0 {
            params.push(("minRating", format!("{}", self.min_rating as f32 / 100.0)));
        }
        if self.min_votes > 0 {
            params.push(("minVotes", self.min_votes.to_string()));
        }
        if self.uploaded_days > 0 {
            params.push(("from", format_date_time(now_secs.saturating_sub(self.uploaded_days as u64 * 86400))));
        }
        if !self.tag.is_empty() {
            params.push(("tags", self.tag.clone()));
        }

        params
    }

    // Filters applied to the results (all filters again, also the ones of the query, since not
    // every one of them is applied by BeatSaver in the same way).
    pub fn matches(&self, song: &BeatSaverSong, owned: &OwnedMaps, now_secs: u64) -> bool {
        let Some(version) = song.get_published_version() else {
            return false;
        };

        let is_owned = owned.contains(song.get_key(), version.get_hash());
        match self.existing {
            1 if is_owned => return false,
            2 if !is_owned => return false,
            _ => (),
        }

        let ranked = match self.leaderboard {
            1 => song.is_ranked() || song.is_bl_ranked(),
            2 => song.is_ranked(),
            3 => song.is_bl_ranked(),
            _ => true,
        };
        if !ranked {
            return false;
        }
        if self.curated && !song.is_curated() {
            return false;
        }
        if self.verified && !song.get_uploader().is_verified_mapper() {
            return false;
        }
        if self.hide_ai && song.is_ai() {
            return false;
        }

        let metadata = song.get_metadata();
        let bpm = metadata.get_bpm();
        if (self.min_bpm > 0.0 && bpm < self.min_bpm) || (self.max_bpm > 0.0 && bpm > self.max_bpm) {
            return false;
        }
        let duration = metadata.get_duration().max(0) as u32;
        if (self.min_duration > 0 && duration < self.min_duration) || (self.max_duration > 0 && duration > self.max_duration) {
            return false;
        }

        let stats = song.get_stats();
        if self.min_rating > 0 && stats.get_score() * 100.0 < self.min_rating as f32 {
            return false;
        }
        let (upvotes, downvotes) = stats.get_votes();
        if self.min_votes > 0 && upvotes + downvotes < self.min_votes {
            return false;
        }

        if self.uploaded_days > 0 && let Some(uploaded_days) = parse_date_days(song.get_uploaded()) {
            let from_days = (now_secs / 86400) as i64 - self.uploaded_days as i64;
            if uploaded_days < from_days {
                return false;
            }
        }

        if !self.tag.is_empty() && !song.get_tags().iter().any(|tag| tag.eq_ignore_ascii_case(&self.tag)) {
            return false;
        }

        // Filters of a difficulty: one difficulty must match all of them (like BetterSongSearch).
        version.get_variants().iter().any(|variant| {
            (self.characteristic.is_empty() || variant.get_characteristic().eq_ignore_ascii_case(&self.characteristic))
                && (self.difficulty < 0 || difficulty_index(variant.get_difficulty()) == self.difficulty)
                && (self.min_njs <= 0.0 || variant.get_njs() >= self.min_njs)
                && (self.max_njs <= 0.0 || variant.get_njs() <= self.max_njs)
                && (self.min_nps <= 0.0 || variant.get_nps() >= self.min_nps)
                && (self.max_nps <= 0.0 || variant.get_nps() <= self.max_nps)
        })
    }
}

fn difficulty_index(difficulty: SongDifficulty) -> i32 {
    match difficulty {
        SongDifficulty::Easy => 0,
        SongDifficulty::Normal => 1,
        SongDifficulty::Hard => 2,
        SongDifficulty::Expert => 3,
        SongDifficulty::ExpertPlus => 4,
    }
}

// Maps in the maps folder (keys and hashes, lowercase), to hide or mark the downloaded maps.
#[derive(Clone, Default, Debug)]
pub struct OwnedMaps {
    keys: HashSet<String>,
    hashes: HashSet<String>,
}

impl OwnedMaps {
    pub fn new<K: IntoIterator<Item = String>, H: IntoIterator<Item = String>>(keys: K, hashes: H) -> Self {
        Self {
            keys: keys.into_iter().map(|key| key.to_lowercase()).filter(|key| !key.is_empty()).collect(),
            hashes: hashes.into_iter().map(|hash| hash.to_lowercase()).filter(|hash| !hash.is_empty()).collect(),
        }
    }

    // Keys of the local maps (from the folder/file names) and the hashes of the ones without key
    // (computed from their files, cached). The music packs (imported from Beat Saber) are not on
    // BeatSaver.
    pub fn scan() -> Self {
        let local_songs = LocalSong::scan("");
        let keys: Vec<String> = local_songs.iter().filter_map(|song| song.get_key_opt().map(|key| key.to_string())).collect();
        let hashes: Vec<String> = local_songs.iter()
            .filter(|song| song.get_key_opt().is_none() && song.get_pack_opt().is_none())
            .filter_map(|song| song.get_hash_opt())
            .collect();
        Self::new(keys, hashes)
    }

    pub fn contains(&self, key: &str, hash: &str) -> bool {
        (!key.is_empty() && self.keys.contains(&key.to_lowercase())) || (!hash.is_empty() && self.hashes.contains(&hash.to_lowercase()))
    }
}

// Search with filters: fetches pages of BeatSaver from start_page until a page of results is
// full (or MAX_API_PAGES were fetched or there are no more results).
pub struct BeatSaverFilteredSearchRequest {
    query: String,
    order: String,
    ascending: bool,
    filter: BsFilter,
    start_page: u32,
}

pub const MAX_API_PAGES: u32 = 5;

// Time budget for filling a page of results from several BeatSaver pages.
pub const FILL_BUDGET: Duration = Duration::from_secs(3);

impl BeatSaverFilteredSearchRequest {
    pub fn new(query: &str, order: &str, ascending: bool, filter: BsFilter, start_page: u32) -> Self {
        Self {
            query: query.to_string(),
            order: order.to_string(),
            ascending,
            filter,
            start_page,
        }
    }
}

pub struct BeatSaverFilteredSearchResponse {
    pub songs: Vec<BeatSaverSong>,
    pub next_page: u32, // First page of BeatSaver for the next page of the results.
    pub exhausted: bool, // No more results on BeatSaver.
    pub owned: OwnedMaps,
}

impl Request for BeatSaverFilteredSearchRequest {
    type Response = BeatSaverFilteredSearchResponse;
    type Error = BsApiError;

    async fn exec(self, client: Client) -> Result<Self::Response, Self::Error> {
        let owned = tokio::task::spawn_blocking(OwnedMaps::scan).await.unwrap_or_default();
        let now_secs = now_secs();

        let mut query = vec![
            ("q", self.query.clone()),
            ("order", self.order.clone()),
            ("ascending", if self.ascending { "true" } else { "false" }.to_string()),
            ("pageSize", PAGE_SIZE.to_string()),
        ];
        query.extend(self.filter.query_params(now_secs));

        let mut songs = Vec::new();
        let mut page = self.start_page;
        let mut exhausted = false;
        let start = Instant::now();

        for api_page in 0..MAX_API_PAGES {
            let mut url = API.join(&format!("search/text/{}", page)).expect("Invalid url");
            url.query_pairs_mut().extend_pairs(query.iter().map(|(key, value)| (*key, value.as_str())));

            let response = match api_get(&client, url).await {
                Ok(response) => response,
                // Rate limit after the first page: show what was found, the next page continues.
                Err(BsApiError::RateLimited(_)) if !songs.is_empty() => break,
                Err(e) => return Err(e),
            };
            let response = parse_search_response(response.ok_body()?)?;

            let docs = response.into_songs();
            let len = docs.len();
            songs.extend(docs.into_iter().filter(|song| self.filter.matches(song, &owned, now_secs)));
            page += 1;

            if (len as u32) < PAGE_SIZE {
                exhausted = true;
                break;
            }
            if songs.len() >= PAGE_SIZE as usize {
                break;
            }
            // Fill limit: after FILL_BUDGET the found maps are shown (the next page continues
            // at the following BeatSaver page), so a filter matching few maps doesn't flood the
            // API.
            if api_page + 1 < MAX_API_PAGES && start.elapsed() >= FILL_BUDGET && !songs.is_empty() {
                break;
            }
        }

        Ok(BeatSaverFilteredSearchResponse {
            songs,
            next_page: page,
            exhausted,
            owned,
        })
    }
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |duration| duration.as_secs())
}

// Days since 1970-01-01 of a civil date (proleptic Gregorian calendar).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

// ISO 8601 date-time (UTC) of BeatSaver's query, e.g. "2026-12-16T00:00:00Z".
fn format_date_time(secs: u64) -> String {
    let (y, m, d) = civil_from_days((secs / 86400) as i64);
    let rem = secs % 86400;
    format!("{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z", y, m, d, rem / 3600, rem / 60 % 60, rem % 60)
}

// Days since 1970-01-01 of a date-time of BeatSaver (only the date is used).
fn parse_date_days(s: &str) -> Option<i64> {
    let date = s.get(..10)?;
    let mut parts = date.split('-');
    let y = parts.next()?.parse().ok()?;
    let m = parts.next()?.parse().ok()?;
    let d = parts.next()?.parse().ok()?;
    Some(days_from_civil(y, m, d))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(json: &str) -> BeatSaverSong {
        serde_json::from_str(json).expect("Invalid test map")
    }

    // A map like BeatSaver returns it (shortened).
    fn sample(key: &str, hash: &str, extra: &str, diffs: &str) -> BeatSaverSong {
        song(&format!(r#"{{
            "id": "{key}", "name": "Song {key}",
            "uploader": {{"name": "mapper", "verifiedMapper": false}},
            "metadata": {{"bpm": 128.0, "duration": 180, "songName": "Song", "songAuthorName": "Artist", "levelAuthorName": "mapper"}},
            "stats": {{"score": 0.85, "upvotes": 40, "downvotes": 5, "downloads": 1000, "plays": 0}},
            "uploaded": "2026-12-01T10:00:00.000Z",
            "tags": ["tech", "electronic"],
            {extra}
            "versions": [{{
                "hash": "{hash}", "state": "Published",
                "coverURL": "https://cdn.beatsaver.com/{hash}.jpg",
                "previewURL": "https://cdn.beatsaver.com/{hash}.mp3",
                "downloadURL": "https://cdn.beatsaver.com/{hash}.zip",
                "diffs": [{diffs}]
            }}]
        }}"#))
    }

    const DIFFS: &str = r#"{"characteristic": "Standard", "difficulty": "Expert", "notes": 800, "nps": 5.5, "njs": 18.0},
        {"characteristic": "Standard", "difficulty": "Hard", "notes": 500, "nps": 3.5, "njs": 14.0}"#;

    // 2026-12-16 00:00:00 UTC.
    const NOW: u64 = 1797379200;

    #[test]
    fn test_dates() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(civil_from_days(days_from_civil(2026, 12, 16)), (2026, 12, 16));
        assert_eq!(civil_from_days(days_from_civil(2024, 2, 29)), (2024, 2, 29));
        assert_eq!(format_date_time(NOW), "2026-12-16T00:00:00Z");
        assert_eq!(format_date_time(NOW - 30 * 86400 + 3661), "2026-11-16T01:01:01Z");
        assert_eq!(parse_date_days("2026-12-01T10:00:00.000Z"), Some(days_from_civil(2026, 12, 1)));
        assert_eq!(parse_date_days("bad"), None);
    }

    #[test]
    fn test_owned() {
        let owned = OwnedMaps::new(["1A2B".to_string()], ["ABCDEF".to_string()]);
        assert!(owned.contains("1a2b", ""));
        assert!(owned.contains("", "abcdef"));
        assert!(owned.contains("ffff", "ABCDEF"));
        assert!(!owned.contains("ffff", "0000"));
        assert!(!owned.contains("", ""));

        // Hide or show only the downloaded maps (by key or by hash).
        let map = sample("1a2b", "0011", "", DIFFS);
        let other = sample("ffff", "abcdef", "", DIFFS);
        let new = sample("3c4d", "2233", "", DIFFS);
        let hide = BsFilter { existing: 1, ..Default::default() };
        let only = BsFilter { existing: 2, ..Default::default() };
        assert!(!hide.matches(&map, &owned, NOW));
        assert!(!hide.matches(&other, &owned, NOW));
        assert!(hide.matches(&new, &owned, NOW));
        assert!(only.matches(&map, &owned, NOW));
        assert!(!only.matches(&new, &owned, NOW));
        assert!(BsFilter::default().matches(&map, &owned, NOW));
    }

    #[test]
    fn test_client_filters() {
        let owned = OwnedMaps::default();
        let map = sample("1a2b", "0011", "", DIFFS);

        // One difficulty has to match all difficulty filters.
        assert!(BsFilter { difficulty: 3, min_njs: 16.0, ..Default::default() }.matches(&map, &owned, NOW));
        assert!(!BsFilter { difficulty: 2, min_njs: 16.0, ..Default::default() }.matches(&map, &owned, NOW));
        assert!(BsFilter { max_nps: 4.0, ..Default::default() }.matches(&map, &owned, NOW)); // Hard.
        assert!(!BsFilter { difficulty: 4, ..Default::default() }.matches(&map, &owned, NOW));
        assert!(!BsFilter { characteristic: "OneSaber".to_string(), ..Default::default() }.matches(&map, &owned, NOW));
        assert!(BsFilter { characteristic: "Standard".to_string(), ..Default::default() }.matches(&map, &owned, NOW));

        // Map values.
        assert!(!BsFilter { min_bpm: 140.0, ..Default::default() }.matches(&map, &owned, NOW));
        assert!(BsFilter { min_duration: 120, max_duration: 240, ..Default::default() }.matches(&map, &owned, NOW));
        assert!(!BsFilter { max_duration: 150, ..Default::default() }.matches(&map, &owned, NOW));
        assert!(BsFilter { min_rating: 80, min_votes: 25, ..Default::default() }.matches(&map, &owned, NOW));
        assert!(!BsFilter { min_rating: 90, ..Default::default() }.matches(&map, &owned, NOW));
        assert!(!BsFilter { min_votes: 50, ..Default::default() }.matches(&map, &owned, NOW));
        assert!(BsFilter { uploaded_days: 30, ..Default::default() }.matches(&map, &owned, NOW));
        assert!(!BsFilter { uploaded_days: 7, ..Default::default() }.matches(&map, &owned, NOW));
        assert!(BsFilter { tag: "tech".to_string(), ..Default::default() }.matches(&map, &owned, NOW));
        assert!(!BsFilter { tag: "pop".to_string(), ..Default::default() }.matches(&map, &owned, NOW));
        assert!(!BsFilter { curated: true, ..Default::default() }.matches(&map, &owned, NOW));
        assert!(!BsFilter { verified: true, ..Default::default() }.matches(&map, &owned, NOW));

        // AI maps (automapper or declared AI content) are hidden by default.
        let ai = sample("5e6f", "4455", r#""automapper": true,"#, DIFFS);
        let declared = sample("5e6f", "4455", r#""declaredAi": "Uploader","#, DIFFS);
        let none = sample("5e6f", "4455", r#""declaredAi": "None", "curator": {"name": "c"},"#, DIFFS);
        assert!(!BsFilter::default().matches(&ai, &owned, NOW));
        assert!(!BsFilter::default().matches(&declared, &owned, NOW));
        assert!(BsFilter::default().matches(&none, &owned, NOW));
        assert!(BsFilter { hide_ai: false, ..Default::default() }.matches(&ai, &owned, NOW));
        assert!(BsFilter { curated: true, ..Default::default() }.matches(&none, &owned, NOW));
    }

    #[test]
    fn test_query_params() {
        let params = BsFilter::default().query_params(NOW);
        assert_eq!(params, vec![("automapper", "false".to_string())]);

        let filter = BsFilter { leaderboard: 3, curated: true, min_nps: 4.0, max_bpm: 200.0, min_duration: 60, min_rating: 70, min_votes: 10, uploaded_days: 30, tag: "tech".to_string(), ..Default::default() };
        let params = filter.query_params(NOW);
        let get = |name: &str| params.iter().find(|(param, _)| *param == name).map(|(_, value)| value.clone());
        assert_eq!(get("leaderboard").as_deref(), Some("BeatLeader"));
        assert_eq!(get("curated").as_deref(), Some("true"));
        assert_eq!(get("minNps").as_deref(), Some("4"));
        assert_eq!(get("maxBpm").as_deref(), Some("200"));
        assert_eq!(get("minDuration").as_deref(), Some("60"));
        assert_eq!(get("minRating").as_deref(), Some("0.7"));
        assert_eq!(get("minVotes").as_deref(), Some("10"));
        assert_eq!(get("from").as_deref(), Some("2026-11-16T00:00:00Z"));
        assert_eq!(get("tags").as_deref(), Some("tech"));
        assert_eq!(get("maxNps"), None);
    }

    #[test]
    fn test_rows() {
        let mut filter = BsFilter::default();
        assert_eq!(filter.describe(), "");

        let rows = filter_rows(&filter);
        for (row, (_, choices, _)) in rows.iter().enumerate() {
            // Every choice of every row can be set and is shown again.
            for choice in 0..choices.len() {
                let mut test = BsFilter::default();
                test.set_row(row, choice);
                assert_eq!(filter_rows(&test)[row].2, choice, "row {} choice {}", row, choice);
            }
        }

        filter.set_row(0, 1);
        filter.set_row(5, 4);
        assert_eq!(filter.existing, 1);
        assert_eq!(filter.difficulty, 3);
        assert_eq!(filter.describe(), "Vorhandene Songs: Ausblenden, Schwierigkeit: Experte");
    }
}
