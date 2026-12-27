// For format description, see:
// - https://bsmg.wiki/mapping/map-format.html
// - https://github.com/Kylemc1413/SongCore/blob/master/README.md
// - https://heck.aeroluna.dev/items/objects
// Regarding parsing:
// - There are lot of maps with invalid (e.g. negative, out of range)
//   values. To be able to load these maps, we have to use i32 type
//   in raw structs (see e.g. Beatmap_V2_Note->x, y).
// - The parsed structs contains more appropriate type
//   (see e.g. Note->x, y).
// - The parser methods (e.g. parse_note) are invoked for each
//   version separately (instead of making these checks in Note struct).
//   This is to handle different field encodings in the future.
// TODO: use &refs in #[derive(Deserialize)] structs instead of owned types
// TODO: provide strict mode to validate maps
// TODO: check for plugin (e.g. noodle) requirements in Info.dat?
#![expect(non_camel_case_types)]

use std::fmt::{Formatter, Result as fmt_Result};
use std::io::Read;
use std::ops::Range;
use std::result::{Result as result_Result};
use std::sync::Arc;

use cgmath::{Deg, Quaternion, Rotation3};
use serde::{Deserialize, Deserializer};
use serde::de::{DeserializeOwned, Error as de_Error, Visitor};
use serde_json::{Error as json_Error, Value};

use crate::asset::{AssetError, AssetManagerRc};
use crate::lightbox::EventBoxGroup;
use crate::render::model::Color;
use crate::songdef::SongDifficulty;

cfg_select! {
    feature = "test" => {
        use crate::songdef::CHAR_STANDARD;
        const TEST_NUM: usize = 100;
    },
    _ => {},
}

type Result<T> = result_Result<T, Error>;

#[derive(Debug)]
pub enum Error {
    Asset(AssetError),
    Parse(json_Error),
    Build(String),
}

impl From<AssetError> for Error {
    fn from(value: AssetError) -> Self {
        Error::Asset(value)
    }
}

impl From<json_Error> for Error {
    fn from(value: json_Error) -> Self {
        Error::Parse(value)
    }
}

// SongInfo

pub struct SongInfo {
    asset_mgr: AssetManagerRc,
    author: String,
    title: String,
    song_filename: String,
    bpm_selector: BPMSelector,
    song_time_offset: f32, // [s], v2 Info "_songTimeOffset", see get_bpm_info()
    loudness_opt: Option<f32>, // [LUFS] Integrated loudness of the song (v4 Info: audio.lufs), see get_music_gain()
    official: bool, // Imported Beat Saber song (Info: customData.rsaber.pack), not a custom level
    color_schemes: Box<[ColorScheme]>,
    beatmap_infos: Box<[BeatmapInfo]>,
}

// Music volume [dB] like Beat Saber's loudness normalization: loud songs are turned down, quiet
// songs are not amplified. Beat Saber: music volume [dB] = min(0, -11 - loudness) - 2, with a
// default loudness of -6 LUFS if the map doesn't provide it (v2 maps, lufs = 0).
pub fn music_volume_for_loudness(loudness_opt: Option<f32>) -> f32 {
    const DEFAULT_LOUDNESS: f32 = -6.0; // [LUFS]
    const TARGET: f32 = -11.0; // [LUFS]
    const OFFSET: f32 = -2.0; // [dB]

    let loudness = loudness_opt.unwrap_or(DEFAULT_LOUDNESS);
    (TARGET - loudness).min(0.0) + OFFSET
}

impl SongInfo {
    pub fn load(asset_mgr: AssetManagerRc) -> Result<Self> {
        // From https://docs.rs/serde_json/latest/serde_json/fn.from_reader.html :
        // Note that counter to intuition, this function is usually slower than reading a file completely into memory and then applying from_str or from_slice on it.

        let asset_file = asset_mgr.open("/Info.dat")?;
        let buf = asset_file.read_str()?;
        let value = parse_json(&buf)?;

        let version = get_version(&value)?;
        let official = value.pointer("/customData/rsaber/pack").is_some();

        let song_info = match version_major(version) {
            Some(2) => {
                let info: SongInfo_V2 = serde_json::from_value(value)?;
                info.build(asset_mgr)
            },
            Some(4) => {
                let info: SongInfo_V4 = serde_json::from_value(value)?;
                info.build(asset_mgr)
            },
            _ => Err(Error::Build(format!("Unsupported info version: {}", version)))
        }?;

        Ok(Self { official, ..song_info })
    }

    // True for the imported songs of Beat Saber (levels which are not custom levels there).
    pub fn is_official(&self) -> bool {
        self.official
    }

    #[cfg(feature = "test")]
    pub fn test(asset_mgr: AssetManagerRc) -> Self {
        let beatmap_info = BeatmapInfo::test(Arc::clone(&asset_mgr));

        Self {
            asset_mgr,
            author: "author".to_string(),
            title: "title".to_string(),
            song_filename: "song_filename".to_string(),
            bpm_selector: BPMSelector::Fixed(1.0),
            song_time_offset: 0.0,
            loudness_opt: None,
            official: false,
            color_schemes: Box::from([]),
            beatmap_infos: Box::from([beatmap_info]),
        }
    }

    #[expect(clippy::too_many_arguments)]
    fn new(asset_mgr: AssetManagerRc, author: String, title: String, sub_title: String, song_filename: String, bpm_selector: BPMSelector, color_schemes: Vec<ColorScheme>, beatmap_infos: Vec<BeatmapInfo>) -> Self {
        let space = if sub_title.is_empty() {
            ""
        } else {
            " "
        };

        Self {
            asset_mgr,
            author,
            title: format!("{}{}{}", title, space, sub_title),
            song_filename: format!("/{}", song_filename),
            bpm_selector,
            song_time_offset: 0.0,
            loudness_opt: None,
            official: false,
            color_schemes: color_schemes.into_boxed_slice(),
            beatmap_infos: beatmap_infos.into_boxed_slice(),
        }
    }

    pub fn get_author(&self) -> &str {
        &self.author
    }

    pub fn get_title(&self) -> &str {
        &self.title
    }

    // Volume factor of the song, like Beat Saber's loudness normalization: loud songs are turned
    // down, quiet songs are not amplified. Beat Saber: music volume [dB] = min(0, -11 - loudness) - 2,
    // with a default loudness of -6 LUFS if the map doesn't provide it (v2 maps, lufs = 0).
    pub fn get_music_gain(&self) -> f32 {
        10.0f32.powf(self.get_music_volume() / 20.0)
    }

    // The same as music volume [dB] (Beat Saber: loudness correction of the level, also used for
    // the song preview in the level selection).
    pub fn get_music_volume(&self) -> f32 {
        music_volume_for_loudness(self.loudness_opt)
    }

    pub fn get_loudness_opt(&self) -> Option<f32> {
        self.loudness_opt
    }

    pub fn get_song_filename(&self) -> &str {
        &self.song_filename
    }

    pub fn get_bpm_info(&self) -> Result<BPMInfo> {
        let timing = match &self.bpm_selector {
            BPMSelector::Fixed(bpm) => BPMTiming::Fixed(*bpm),
            BPMSelector::Mapped(filename) => BPMTiming::Mapped(BPMMap::load(Arc::clone(&self.asset_mgr), filename)?),
        };

        // Beat Saber plays the map song_time_offset later than the audio (AudioTimeSyncController:
        // map time = audio time - offset), so all times of the map are shifted by it.

        Ok(BPMInfo {
            timing,
            song_time_offset: if self.song_time_offset.is_finite() { self.song_time_offset } else { 0.0 },
        })
    }

    pub fn get_color_scheme(&self, index: u32) -> Option<&ColorScheme> {
        self.color_schemes.get(index as usize)
    }

    pub fn get_beatmap_infos(&self) -> &[BeatmapInfo] {
        &self.beatmap_infos
    }
}

enum BPMSelector {
    Fixed(f32),
    Mapped(String),
}

pub struct BPMInfo {
    timing: BPMTiming,
    song_time_offset: f32, // [s], see SongInfo::get_bpm_info()
}

enum BPMTiming {
    Fixed(f32),
    Mapped(BPMMap),
}

impl BPMInfo {
    // BPM changes of the beatmap (v2: events with type 100, v3: bpmEvents), like Beat Saber's
    // BpmTimeProcessor. Maps with AudioData (v4) have the BPM changes in the BPM map.
    pub fn with_bpm_events(mut self, bpm_events: &[(f32, f32)]) -> Self {
        if let BPMTiming::Fixed(bpm) = self.timing && !bpm_events.is_empty() {
            self.timing = BPMTiming::Mapped(BPMMap::from_bpm_events(bpm, bpm_events));
        }

        self
    }

    pub fn get_ts(&self, bpm_pos: f32) -> Option<f32> {
        let ts_opt = match &self.timing {
            BPMTiming::Fixed(bpm) => {
                Some(60.0 / bpm * bpm_pos)
            },
            BPMTiming::Mapped(bpm_map) => {
                bpm_map.get_ts(bpm_pos)
            },
        };

        ts_opt.map(|ts| ts + self.song_time_offset)
    }

    // Length of a beat [s] with the BPM of the last change (BpmController.oneBeatDuration).
    pub fn one_beat_duration(&self, bpm_pos: f32) -> f32 {
        match &self.timing {
            BPMTiming::Fixed(bpm) => 60.0 / bpm,
            BPMTiming::Mapped(bpm_map) => bpm_map.one_beat_duration(bpm_pos).unwrap_or(0.5),
        }
    }
}

pub struct ColorScheme {
    color_l: Color, // TODO: rename to note_l
    color_r: Color, // TODO: rename to note_r
    obstacle: Color,
    env_colors: EnvColors,
    override_notes: bool, // v4: false = note/saber/obstacle colors of the environment are used
}

// Light colors of the environment, if specified by the map.
#[derive(Clone, Copy, Default)]
pub struct EnvColors {
    pub env0_opt: Option<Color>, // Left (red) lights
    pub env1_opt: Option<Color>, // Right (blue) lights
    pub envw_opt: Option<Color>, // White lights
    pub env0_boost_opt: Option<Color>,
    pub env1_boost_opt: Option<Color>,
}

impl ColorScheme {
    fn new(color_l: Color, color_r: Color, obstacle: Color) -> Self {
        Self {
            color_l,
            color_r,
            obstacle,
            env_colors: EnvColors::default(),
            override_notes: true,
        }
    }

    // Beat Saber v4 colorSchemes: "overrideNotes": false keeps the colors of the notes, sabers
    // and obstacles from the default scheme (e.g. of the environment).
    pub fn overrides_notes(&self) -> bool {
        self.override_notes
    }

    // This scheme with the note/obstacle colors of another scheme.
    pub fn with_notes_of(&self, other: &ColorScheme) -> ColorScheme {
        ColorScheme {
            color_l: other.color_l,
            color_r: other.color_r,
            obstacle: other.obstacle,
            env_colors: self.env_colors,
            override_notes: true,
        }
    }

    pub fn from_colors(color_l: Color, color_r: Color, obstacle: Color) -> Self {
        Self::new(color_l, color_r, obstacle)
    }

    pub fn with_env_colors(mut self, env_colors: EnvColors) -> Self {
        self.env_colors = env_colors;
        self
    }

    pub fn get_env_colors(&self) -> &EnvColors {
        &self.env_colors
    }

    pub fn get_color_l(&self) -> &Color {
        &self.color_l
    }

    pub fn get_color_r(&self) -> &Color {
        &self.color_r
    }

    pub fn get_obstacle(&self) -> &Color {
        &self.obstacle
    }
}

impl Default for ColorScheme {
    fn default() -> Self {
        // See https://bsmg.wiki/mapping/lighting-defaults.html#_1-19-0-colors .
        // TODO: Default colors are depending on the environment.
        
        let color_l = Color::from_srgb_float(0.7843137, 0.07843138, 0.07843138);
        let color_r = Color::from_srgb_float(0.1568627, 0.5568627, 0.8235294);
        let obstacle = Color::from_srgb_float(1.0, 0.1882353, 0.1882353);

        ColorScheme::new(color_l, color_r, obstacle)
    }
}

pub struct BeatmapInfo {
    asset_mgr: AssetManagerRc,
    characteristic: String,
    difficulty: SongDifficulty,
    color_scheme_index_opt: Option<u32>,
    def_color_scheme: ColorScheme,
    filename: String,
    notejump_speed: f32, // [m/s]
    notejump_bpm_offset: f32, // [bpm]
    env_removal: Box<[String]>,
    environment_name: String,
    custom_colors: bool,
    lightshow_filename_opt: Option<String>,
    #[cfg(feature = "test")]
    test: bool,
}

// Beat Saber (BeatmapDifficultyMethods): a map without a positive note jump speed uses the default
// speed of the difficulty.
fn default_notejump_speed(difficulty: SongDifficulty) -> f32 {
    match difficulty {
        SongDifficulty::Expert => 12.0,
        SongDifficulty::ExpertPlus => 16.0,
        _ => 10.0,
    }
}

impl BeatmapInfo {
    #[expect(clippy::too_many_arguments)]
    fn new(asset_mgr: AssetManagerRc, characteristic: String, difficulty: SongDifficulty, mut color_scheme_index_opt: Option<i32>, def_color_scheme: ColorScheme, filename: String, notejump_speed: f32, notejump_bpm_offset: f32, env_removal: Vec<String>) -> Self {
        Self {
            asset_mgr,
            characteristic,
            difficulty,
            color_scheme_index_opt: color_scheme_index_opt.take_if(|color_scheme_index| *color_scheme_index >= 0).map(|color_scheme_index| color_scheme_index.try_into().unwrap()), // color_scheme_index can be negative, which is the same as not specified.
            def_color_scheme,
            filename,
            notejump_speed: if notejump_speed > 0.0 { notejump_speed } else { default_notejump_speed(difficulty) },
            notejump_bpm_offset: if notejump_bpm_offset.is_finite() { notejump_bpm_offset } else { 0.0 },
            env_removal: env_removal.into_boxed_slice(),
            environment_name: String::new(),
            custom_colors: false,
            lightshow_filename_opt: None,
            #[cfg(feature = "test")]
            test: false,
        }
    }

    #[cfg(feature = "test")]
    fn test(asset_mgr: AssetManagerRc) -> Self {
        Self {
            asset_mgr,
            characteristic: CHAR_STANDARD.to_string(),
            difficulty: SongDifficulty::Easy,
            color_scheme_index_opt: None,
            def_color_scheme: ColorScheme::default(),
            filename: "filename".to_string(),
            notejump_speed: 1.0,
            notejump_bpm_offset: 0.0,
            env_removal: Box::from([]),
            environment_name: String::new(),
            custom_colors: false,
            lightshow_filename_opt: None,
            test: true,
        }
    }

    pub fn load(&self) -> Result<Beatmap> {
        #[cfg(feature = "test")]
        if self.test {
            return Beatmap::test();
        }

        let beatmap = Beatmap::load(Arc::clone(&self.asset_mgr), &self.filename)?;

        // Beatmap v4: light events are stored in a separate lightshow file.

        if let Some(lightshow_filename) = &self.lightshow_filename_opt && lightshow_filename != &self.filename && let Ok((events, boost_events, event_box_groups, keywords, waypoints)) = load_lightshow_v4(Arc::clone(&self.asset_mgr), lightshow_filename) {
            return Ok(beatmap.with_events(events, boost_events).with_event_box_groups(event_box_groups).with_keywords(keywords).with_waypoints(waypoints));
        }

        Ok(beatmap)
    }

    // Name of the environment (e.g. "InterscopeEnvironment"), empty if unknown.
    pub fn get_environment_name(&self) -> &str {
        &self.environment_name
    }

    // True, if the map defines its own colors (custom data).
    pub fn has_custom_colors(&self) -> bool {
        self.custom_colors
    }

    pub fn get_characteristic(&self) -> &str {
        &self.characteristic
    }

    pub fn get_difficulty(&self) -> SongDifficulty {
        self.difficulty
    }

    pub fn get_color_scheme_index_opt(&self) -> Option<u32> {
        self.color_scheme_index_opt
    }

    pub fn get_def_color_scheme(&self) -> &ColorScheme {
        &self.def_color_scheme
    }

    pub fn get_notejump_speed(&self) -> f32 {
        self.notejump_speed
    }

    pub fn get_notejump_bpm_offset(&self) -> f32 {
        self.notejump_bpm_offset
    }

    pub fn get_env_removal(&self) -> &[String] {
        &self.env_removal
    }

    #[expect(dead_code, reason = "Used by tools/mapcheck.")]
    pub fn get_filename(&self) -> &str {
        &self.filename
    }
}

#[derive(Deserialize)]
struct SongInfo_V2 {
    #[serde(rename = "_songAuthorName", default)]
    author: String,
    #[serde(rename = "_songName", default)]
    title: String,
    #[serde(rename = "_songSubName", default)]
    sub_title: String,

    #[serde(rename = "_songFilename")]
    song_filename: String,
    #[serde(rename = "_beatsPerMinute")]
    bpm: f32, // TODO: validate > 0
    #[serde(rename = "_songTimeOffset", default)]
    song_time_offset: f32, // [s]

    #[serde(rename = "_colorSchemes")]
    color_schemes_opt: Option<Vec<SongInfo_V2_ColorScheme>>,

    #[serde(rename = "_environmentName", default)]
    environment_name: String,
    #[serde(rename = "_environmentNames", default)]
    environment_names: Vec<String>,

    #[serde(rename = "_difficultyBeatmapSets")]
    beatmap_info_sets: Vec<SongInfo_V2_BeatmapInfoSet>,
}

impl SongInfo_V2 {
    fn build(self, asset_mgr: AssetManagerRc) -> Result<SongInfo> {
        let mut color_schemes = Vec::new();
        if let Some(raw_color_schemes) = self.color_schemes_opt {
            for raw_color_scheme in raw_color_schemes {
                let inner = raw_color_scheme.inner;
                let color_l = inner.color_l;
                let color_r = inner.color_r;
                let obstacle = inner.obstacle;
                let mut color_scheme = ColorScheme::new(Color::from_srgb_float(color_l.r, color_l.g, color_l.b), Color::from_srgb_float(color_r.r, color_r.g, color_r.b), Color::from_srgb_float(obstacle.r, obstacle.g, obstacle.b));
                color_scheme.env_colors = EnvColors {
                    env0_opt: inner.env0_opt.map(|c| c.to_color()),
                    env1_opt: inner.env1_opt.map(|c| c.to_color()),
                    envw_opt: inner.envw_opt.map(|c| c.to_color()),
                    env0_boost_opt: inner.env0_boost_opt.map(|c| c.to_color()),
                    env1_boost_opt: inner.env1_boost_opt.map(|c| c.to_color()),
                };
                color_schemes.push(color_scheme);
            }
        }

        let mut beatmap_infos = Vec::new();
        for raw_beatmap_info_set in self.beatmap_info_sets {
            let characteristic = raw_beatmap_info_set.characteristic;

            for raw_beatmap_info in lenient_vec(raw_beatmap_info_set.beatmap_infos) {
                let mut def_color_scheme = ColorScheme::default();
                let mut env_removal_opt = None;
                let mut custom_colors = false;

                if let Some(custom_data) = raw_beatmap_info.custom_data_opt.0 {
                    if let Some(color) = custom_data.color_l_opt {
                        def_color_scheme.color_l = Color::from_srgb_float(color.r, color.g, color.b);
                        custom_colors = true;
                    }
                    
                    if let Some(color) = custom_data.color_r_opt {
                        def_color_scheme.color_r = Color::from_srgb_float(color.r, color.g, color.b);
                        custom_colors = true;
                    }

                    if let Some(color) = custom_data.obstacle_opt {
                        def_color_scheme.obstacle = Color::from_srgb_float(color.r, color.g, color.b);
                        custom_colors = true;
                    }

                    def_color_scheme.env_colors = EnvColors {
                        env0_opt: custom_data.env_color_l_opt.map(|c| c.to_color()),
                        env1_opt: custom_data.env_color_r_opt.map(|c| c.to_color()),
                        envw_opt: custom_data.env_color_w_opt.map(|c| c.to_color()),
                        env0_boost_opt: custom_data.env_color_l_boost_opt.map(|c| c.to_color()),
                        env1_boost_opt: custom_data.env_color_r_boost_opt.map(|c| c.to_color()),
                    };

                    custom_colors |= def_color_scheme.env_colors.env0_opt.is_some() || def_color_scheme.env_colors.env1_opt.is_some();

                    env_removal_opt = custom_data.env_removal_opt;
                }

                let env_removal = env_removal_opt.unwrap_or_default();

                let mut beatmap_info = BeatmapInfo::new(Arc::clone(&asset_mgr), characteristic.clone(), raw_beatmap_info.difficulty, raw_beatmap_info.color_scheme_index_opt, def_color_scheme, raw_beatmap_info.filename, raw_beatmap_info.notejump_speed, raw_beatmap_info.notejump_bpm_offset, env_removal);

                beatmap_info.environment_name = raw_beatmap_info.environment_name_index_opt
                    .and_then(|index| usize::try_from(index).ok())
                    .and_then(|index| self.environment_names.get(index).cloned())
                    .unwrap_or_else(|| self.environment_name.clone());
                beatmap_info.custom_colors = custom_colors;

                beatmap_infos.push(beatmap_info);
            }
        }

        let mut song_info = SongInfo::new(asset_mgr, self.author, self.title, self.sub_title, self.song_filename, BPMSelector::Fixed(self.bpm), color_schemes, beatmap_infos);
        song_info.song_time_offset = self.song_time_offset;

        Ok(song_info)
    }
}

#[derive(Deserialize)]
struct SongInfo_V2_ColorScheme {
    #[serde(rename = "colorScheme")]
    inner: SongInfo_V2_ColorScheme_Inner,
}

#[derive(Deserialize)]
struct SongInfo_V2_ColorScheme_Inner {
    #[serde(rename = "saberAColor")]
    color_l: FloatColor,
    #[serde(rename = "saberBColor")]
    color_r: FloatColor,
    #[serde(rename = "obstaclesColor")]
    obstacle: FloatColor,
    #[serde(rename = "environmentColor0")]
    env0_opt: Option<FloatColor>,
    #[serde(rename = "environmentColor1")]
    env1_opt: Option<FloatColor>,
    #[serde(rename = "environmentColorW")]
    envw_opt: Option<FloatColor>,
    #[serde(rename = "environmentColor0Boost")]
    env0_boost_opt: Option<FloatColor>,
    #[serde(rename = "environmentColor1Boost")]
    env1_boost_opt: Option<FloatColor>,
}

#[derive(Deserialize)]
struct SongInfo_V2_BeatmapInfoSet {
    #[serde(rename = "_beatmapCharacteristicName")]
    characteristic: String,
    #[serde(rename = "_difficultyBeatmaps")]
    beatmap_infos: Vec<Lenient<SongInfo_V2_BeatmapInfo>>,
}

#[derive(Deserialize)]
struct SongInfo_V2_BeatmapInfo {
    #[serde(rename = "_difficulty")]
    difficulty: SongDifficulty,
    #[serde(rename = "_beatmapColorSchemeIdx")]
    color_scheme_index_opt: Option<i32>,
    #[serde(rename = "_beatmapFilename")]
    filename: String,
    #[serde(rename = "_noteJumpMovementSpeed", default)]
    notejump_speed: f32,
    #[serde(rename = "_noteJumpStartBeatOffset", default)]
    notejump_bpm_offset: f32,
    #[serde(rename = "_environmentNameIdx")]
    environment_name_index_opt: Option<i32>,
    #[serde(rename = "_customData", default)]
    custom_data_opt: Lenient<SongInfo_V2_BeatmapInfo_CustomData>, // Mod data: ignored if invalid
}

#[derive(Deserialize)]
struct SongInfo_V2_BeatmapInfo_CustomData {
    #[serde(rename = "_colorLeft")]
    color_l_opt: Option<FloatColor>,
    #[serde(rename = "_colorRight")]
    color_r_opt: Option<FloatColor>,
    #[serde(rename = "_obstacleColor")]
    obstacle_opt: Option<FloatColor>,
    #[serde(rename = "_envColorLeft")]
    env_color_l_opt: Option<FloatColor>,
    #[serde(rename = "_envColorRight")]
    env_color_r_opt: Option<FloatColor>,
    #[serde(rename = "_envColorWhite")]
    env_color_w_opt: Option<FloatColor>,
    #[serde(rename = "_envColorLeftBoost")]
    env_color_l_boost_opt: Option<FloatColor>,
    #[serde(rename = "_envColorRightBoost")]
    env_color_r_boost_opt: Option<FloatColor>,
    #[serde(rename = "_environmentRemoval")]
    env_removal_opt: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct SongInfo_V4 {
    song: SongInfo_V4_Song,
    audio: SongInfo_V4_Audio,
    #[serde(rename = "colorSchemes")]
    color_schemes_opt: Option<Vec<SongInfo_V4_ColorScheme>>,
    #[serde(rename = "environmentNames", default)]
    environment_names: Vec<String>,
    #[serde(rename = "difficultyBeatmaps")]
    beatmap_infos: Vec<Lenient<SongInfo_V4_BeatmapInfo>>,
}

impl SongInfo_V4 {
    fn build(self, asset_mgr: AssetManagerRc) -> Result<SongInfo> {
        let bpm_selector = if let Some(filename) = self.audio.bpmmap_filename_opt {
            BPMSelector::Mapped(filename)
        } else if let Some(bpm) = self.audio.bpm_opt {
            BPMSelector::Fixed(bpm)
        } else {
            return Err(Error::Build("Either bpm or audioDataFilename is required".to_string()));
        };

        let mut color_schemes = Vec::new();
        if let Some(raw_color_schemes) = self.color_schemes_opt {
            for raw_color_scheme in raw_color_schemes {
                let mut color_scheme = ColorScheme::new(raw_color_scheme.color_l, raw_color_scheme.color_r, raw_color_scheme.obstacle);
                color_scheme.env_colors = EnvColors {
                    env0_opt: raw_color_scheme.env0_opt,
                    env1_opt: raw_color_scheme.env1_opt,
                    envw_opt: raw_color_scheme.envw_opt,
                    env0_boost_opt: raw_color_scheme.env0_boost_opt,
                    env1_boost_opt: raw_color_scheme.env1_boost_opt,
                };

                // Beat Saber: without override, the colors of the environment are used.
                if !raw_color_scheme.override_lights {
                    color_scheme.env_colors = EnvColors::default();
                }
                color_scheme.override_notes = raw_color_scheme.override_notes;

                color_schemes.push(color_scheme);
            }
        }

        let mut beatmap_infos = Vec::new();
        for raw_beatmap_info in lenient_vec(self.beatmap_infos) {
            let mut beatmap_info = BeatmapInfo::new(Arc::clone(&asset_mgr), raw_beatmap_info.characteristic, raw_beatmap_info.difficulty, raw_beatmap_info.color_scheme_index_opt, ColorScheme::default(), raw_beatmap_info.filename, raw_beatmap_info.notejump_speed, raw_beatmap_info.notejump_bpm_offset, Vec::new());

            beatmap_info.environment_name = usize::try_from(raw_beatmap_info.environment_name_index).ok()
                .and_then(|index| self.environment_names.get(index).cloned())
                .unwrap_or_default();
            beatmap_info.lightshow_filename_opt = raw_beatmap_info.lightshow_filename_opt;

            beatmap_infos.push(beatmap_info);
        }

        let mut song_info = SongInfo::new(asset_mgr, self.song.author, self.song.title, self.song.sub_title, self.audio.song_filename, bpm_selector, color_schemes, beatmap_infos);
        song_info.loudness_opt = self.audio.lufs_opt.filter(|lufs| lufs.is_finite() && *lufs != 0.0);

        Ok(song_info)
    }
}

#[derive(Deserialize)]
struct SongInfo_V4_Song {
    #[serde(default)]
    author: String,
    #[serde(default)]
    title: String,
    #[serde(rename = "subTitle", default)]
    sub_title: String,
}

#[derive(Deserialize)]
struct SongInfo_V4_Audio {
    #[serde(rename = "songFilename")]
    song_filename: String,
    #[serde(rename = "bpm")]
    bpm_opt: Option<f32>, // TODO: validate > 0
    #[serde(rename = "audioDataFilename")]
    bpmmap_filename_opt: Option<String>,
    #[serde(rename = "lufs", default)]
    lufs_opt: Option<f32>, // 0: unknown
}

#[derive(Deserialize)]
struct SongInfo_V4_ColorScheme {
    #[serde(rename = "saberAColor")]
    color_l: Color,
    #[serde(rename = "saberBColor")]
    color_r: Color,
    #[serde(rename = "obstaclesColor")]
    obstacle: Color,
    #[serde(rename = "environmentColor0")]
    env0_opt: Option<Color>,
    #[serde(rename = "environmentColor1")]
    env1_opt: Option<Color>,
    #[serde(rename = "environmentColorW")]
    envw_opt: Option<Color>,
    #[serde(rename = "environmentColor0Boost")]
    env0_boost_opt: Option<Color>,
    #[serde(rename = "environmentColor1Boost")]
    env1_boost_opt: Option<Color>,
    #[serde(rename = "overrideNotes", default = "default_true")]
    override_notes: bool,
    #[serde(rename = "overrideLights", default = "default_true")]
    override_lights: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Deserialize)]
struct SongInfo_V4_BeatmapInfo {
    characteristic: String,
    difficulty: SongDifficulty,
    #[serde(rename = "beatmapColorSchemeIdx")]
    color_scheme_index_opt: Option<i32>,
    #[serde(rename = "beatmapDataFilename")]
    filename: String,
    #[serde(rename = "noteJumpMovementSpeed", default)]
    notejump_speed: f32,
    #[serde(rename = "noteJumpStartBeatOffset", default)]
    notejump_bpm_offset: f32,
    #[serde(rename = "environmentNameIdx", default)]
    environment_name_index: i32,
    #[serde(rename = "lightshowDataFilename")]
    lightshow_filename_opt: Option<String>,
}

// BPMMap

pub struct BPMMap {
    ranges: Box<[BPMRange]>,
}

impl BPMMap {
    fn load<S: AsRef<str>>(asset_mgr: AssetManagerRc, filename: S) -> Result<Self> {
        let buf = read_dat(&asset_mgr, filename.as_ref())?;
        let value = parse_json(&buf)?;

        let version = get_version(&value)?;

        match version_major(version) {
            Some(2) => {
                let bpmmap: BPMMap_V2 = serde_json::from_value(value)?;
                Ok(bpmmap.build())
            },
            Some(4) => {
                let bpmmap: BPMMap_V4 = serde_json::from_value(value)?;
                Ok(bpmmap.build())
            },
            _ => Err(Error::Build(format!("Unsupported bpmmap version: {}", version)))
        }
    }

    fn new(mut ranges: Vec<BPMRange>) -> Self {
        // Ranges without duration can't be mapped (division by zero).
        ranges.retain(|range| range.bpm.end > range.bpm.start && range.ts.end > range.ts.start);
        ranges.sort_unstable_by(|range1, range2| range1.bpm.start.total_cmp(&range2.bpm.start));

        Self {
            ranges: ranges.into_boxed_slice(),
        }
    }

    // BPM changes: (beat, bpm), the BPM before the first change is start_bpm (Beat Saber:
    // BpmTimeProcessor, a change at beat 0 replaces start_bpm).
    fn from_bpm_events(start_bpm: f32, bpm_events: &[(f32, f32)]) -> Self {
        let mut events: Vec<_> = bpm_events.iter().copied().filter(|(beat, bpm)| beat.is_finite() && *beat >= 0.0 && bpm.is_finite() && *bpm > 0.0).collect();
        events.sort_by(|(beat1, _), (beat2, _)| beat1.total_cmp(beat2));

        let mut regions: Vec<(f32, f32, f32)> = vec![(0.0, 0.0, start_bpm)]; // (ts, beat, bpm)
        for (beat, bpm) in events {
            let (ts0, beat0, bpm0) = *regions.last().unwrap();
            if beat == beat0 {
                regions.pop();
                regions.push((ts0, beat0, bpm));
            } else {
                regions.push((ts0 + (beat - beat0) / bpm0 * 60.0, beat, bpm));
            }
        }

        // Ranges: each region ends where the next one starts, the last one after one beat (it is
        // extrapolated, see get_ts()).

        let ranges = Vec::from_iter(regions.iter().enumerate().map(|(index, (ts, beat, bpm))| {
            let (ts_end, beat_end) = regions.get(index + 1).map_or((ts + 60.0 / bpm, beat + 1.0), |(ts, beat, _)| (*ts, *beat));
            BPMRange::new(*ts..ts_end, *beat..beat_end)
        }));

        Self::new(ranges)
    }

    // Like Beat Saber (BpmTimeProcessor): beats before the first and after the last range are
    // extrapolated with the BPM of that range.
    fn get_ts(&self, bpm: f32) -> Option<f32> {
        let index = self.ranges.partition_point(|range| range.bpm.start <= bpm).max(1) - 1; // Last range, where range.bpm.start <= bpm (or the first)
        let range = self.ranges.get(index)?;

        Some((bpm - range.bpm.start) / (range.bpm.end - range.bpm.start) * (range.ts.end - range.ts.start) + range.ts.start) // Map bpm to timestamp
    }

    fn one_beat_duration(&self, bpm_pos: f32) -> Option<f32> {
        let index = self.ranges.partition_point(|range| range.bpm.start <= bpm_pos).max(1) - 1;
        let range = self.ranges.get(index)?;

        Some((range.ts.end - range.ts.start) / (range.bpm.end - range.bpm.start))
    }
}

struct BPMRange {
    ts: Range<f32>,
    bpm: Range<f32>,
}

impl BPMRange {
    fn new(ts: Range<f32>, bpm: Range<f32>) -> Self {
        Self {
            ts,
            bpm,
        }
    }
}

#[derive(Deserialize)]
struct BPMMap_V2 {
    #[serde(rename = "_songFrequency")]
    sample_rate: u32,
    #[serde(rename = "_regions")]
    ranges: Vec<BPMMap_V2_Range>,
}

impl BPMMap_V2 {
    fn build(self) -> BPMMap {
        let ranges = Vec::from_iter(self.ranges.into_iter().map(|range| BPMRange::new(range.start_sample_pos as f32 / self.sample_rate as f32..range.end_sample_pos as f32 / self.sample_rate as f32, range.start_bpm..range.end_bpm)));
        BPMMap::new(ranges)
    }
}

#[derive(Deserialize)]
struct BPMMap_V2_Range { // TODO: impl validity checks
    #[serde(rename = "_startSampleIndex")]
    start_sample_pos: u32,
    #[serde(rename = "_endSampleIndex")]
    end_sample_pos: u32,
    #[serde(rename = "_startBeat")]
    start_bpm: f32,
    #[serde(rename = "_endBeat")]
    end_bpm: f32,
}

#[derive(Deserialize)]
struct BPMMap_V4 {
    #[serde(rename = "songFrequency")]
    sample_rate: u32,
    #[serde(rename = "bpmData")]
    ranges: Vec<BPMMap_V4_Range>,
}

impl BPMMap_V4 {
    fn build(self) -> BPMMap {
        let ranges = Vec::from_iter(self.ranges.into_iter().map(|range| BPMRange::new(range.start_sample_pos as f32 / self.sample_rate as f32..range.end_sample_pos as f32 / self.sample_rate as f32, range.start_bpm..range.end_bpm)));
        BPMMap::new(ranges)
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct BPMMap_V4_Range { // TODO: impl validity checks
    #[serde(rename = "si")]
    start_sample_pos: u32,
    #[serde(rename = "ei")]
    end_sample_pos: u32,
    #[serde(rename = "sb")]
    start_bpm: f32,
    #[serde(rename = "eb")]
    end_bpm: f32,
}

// Beatmap

pub struct Beatmap {
    notes: Box<[Note]>,
    obstacles: Box<[Obstacle]>,
    bombs: Box<[Bomb]>,
    chains: Box<[Chain]>,
    sliders: Box<[Slider]>,
    events: Box<[LightEvent]>,
    boost_events: Box<[BoostEvent]>,
    event_box_groups: Vec<EventBoxGroup>,
    bpm_events: Vec<(f32, f32)>, // BPM changes: (beat, bpm), see BPMInfo::with_bpm_events()
    njs_events: Vec<NjsEvent>,
    rotation_events: Vec<RotationEvent>, // Only parsed (90/360 degree modes are not implemented yet).
    keywords: Vec<String>, // Special event keywords, see parse_keywords().
    waypoints: Vec<Waypoint>,
}

// Waypoint (Beat Saber: WaypointData), the characters of the BTS environment move along them. Only
// read from v4 lightshows (all levels with these characters).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Waypoint {
    pub bpm_pos: f32,
    pub x: f32, // Line
    pub y: f32, // Layer
    pub offset_dir: i32, // OffsetDirection: 0 up, 1 down, 2 left, 3 right (others: none)
}

impl Waypoint {
    fn mirrored(self) -> Self {
        Self {
            x: 3.0 - self.x,
            offset_dir: match self.offset_dir {
                2 => 3,
                3 => 2,
                4 => 5,
                5 => 4,
                6 => 7,
                7 => 6,
                other => other,
            },
            ..self
        }
    }
}

// Special event keywords of the map (Beat Saber: BeatmapData.AddSpecialBasicBeatmapEventKeyword,
// read by IsBasicEventSpecialKeywordEnabled, e.g. for GameObjectKeywordSwitchEffect): the keywords
// of basicEventTypesWithKeywords (v3 and v4 lightshow: {"d": [{"k": keyword, "e": [types]}]}) or
// of _specialEventsKeywordFilters (v2: {"_keywords": [{"_keyword": keyword, ...}]}).
fn parse_keywords(value: &Value, list_key: &str, keyword_key: &str) -> Vec<String> {
    let mut keywords: Vec<String> = Vec::new();
    for keyword in json_array(value, list_key).iter().filter_map(|entry| entry.get(keyword_key)?.as_str()) {
        if !keywords.iter().any(|known| known == keyword) {
            keywords.push(keyword.to_string());
        }
    }
    keywords
}

// Spawn rotation event of 90 and 360 degree maps (Beat Saber: SpawnRotationBeatmapEventData).
// v2: events of type 14 (early) and 15 (late), the value is an index into
// RotationTimeProcessor._spawnRotations (-60, -45, -30, -15, 15, 30, 45, 60), other values are 0.
// v3: rotationEvents (b, e: 0 early / 1 late, r: rotation). v4: spawnRotations (b, i) with
// spawnRotationsData (t: 0 early / 1 late, r: rotation).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RotationEvent {
    pub bpm_pos: f32,
    pub early: bool, // Applies to the objects at the same time (otherwise after them).
    pub rotation: f32, // [deg]
}

const SPAWN_ROTATIONS: [f32; 8] = [-60.0, -45.0, -30.0, -15.0, 15.0, 30.0, 45.0, 60.0];

// RotationTimeProcessor.SpawnRotationForEventValue.
fn spawn_rotation_for_event_value(value: i32) -> f32 {
    if (0..SPAWN_ROTATIONS.len() as i32).contains(&value) { SPAWN_ROTATIONS[value as usize] } else { 0.0 }
}

fn parse_v2_rotation_events(raw_events: &[Value]) -> Vec<RotationEvent> {
    let mut events: Vec<RotationEvent> = raw_events.iter().filter_map(|raw_event| {
        let event_type = json_i32_or_0(raw_event, "_type");
        if event_type != 14 && event_type != 15 {
            return None;
        }
        Some(RotationEvent { bpm_pos: json_f32(raw_event, "_time")?, early: event_type == 14, rotation: spawn_rotation_for_event_value(json_i32_or_0(raw_event, "_value")) })
    }).collect();
    events.sort_by(|a, b| a.bpm_pos.total_cmp(&b.bpm_pos));
    events
}

fn parse_v3_rotation_events(raw_events: &[Value]) -> Vec<RotationEvent> {
    let mut events: Vec<RotationEvent> = raw_events.iter().map(|raw_event| RotationEvent {
        bpm_pos: json_f32(raw_event, "b").unwrap_or(0.0),
        early: json_i32_or_0(raw_event, "e") == 0,
        rotation: json_f32(raw_event, "r").unwrap_or(0.0),
    }).collect();
    events.sort_by(|a, b| a.bpm_pos.total_cmp(&b.bpm_pos));
    events
}

fn parse_v4_rotation_events(raw_events: &[Value], raw_datas: &[Value]) -> Vec<RotationEvent> {
    let mut events: Vec<RotationEvent> = raw_events.iter().filter_map(|raw_event| {
        let data = raw_datas.get(json_i32_or_0(raw_event, "i").max(0) as usize)?;
        Some(RotationEvent { bpm_pos: json_f32(raw_event, "b").unwrap_or(0.0), early: json_i32_or_0(data, "t") == 0, rotation: json_f32(data, "r").unwrap_or(0.0) })
    }).collect();
    events.sort_by(|a, b| a.bpm_pos.total_cmp(&b.bpm_pos));
    events
}

// Change of the note jump speed (v4.1: njsEvents).
#[derive(Clone, Copy)]
pub struct NjsEvent {
    pub bpm_pos: f32,
    pub relative_njs: f32, // Added to the note jump speed of the map.
    pub ease_type: i32, // Beat Saber EaseType (0: none), transition from the previous event
    pub use_previous: bool, // The value of the previous event is used.
}

// Note jump speed changes over time (Beat Saber: VariableMovementDataProvider,
// NoteJumpSpeedEventDataProcessor).
pub struct NjsTimeline {
    events: Box<[(f32, f32, i32)]>, // (ts, relative NJS, ease type), sorted
}

impl NjsTimeline {
    // beat_to_ts: maps beats to song time.
    pub fn new(njs_events: &[NjsEvent], beat_to_ts: &dyn Fn(f32) -> Option<f32>) -> Self {
        let mut events: Vec<_> = njs_events.iter().filter_map(|event| beat_to_ts(event.bpm_pos).map(|ts| (ts, *event))).collect();
        events.sort_by(|(ts1, _), (ts2, _)| ts1.total_cmp(ts2));

        // Events with use_previous have the value of the previous event.

        let mut prev_opt: Option<f32> = None;
        let events = Box::from_iter(events.into_iter().map(|(ts, event)| {
            let value = if event.use_previous && let Some(prev) = prev_opt { prev } else { event.relative_njs };
            prev_opt = Some(value);
            (ts, value, event.ease_type)
        }));

        Self {
            events,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.events.is_empty()
    }

    // Lowest relative note jump speed of the map (0 without slower events), Beat Saber spawns the
    // objects early enough for it (VariableMovementDataProvider.Init).
    // Events after the last object don't count, an eased change towards them up to its time
    // (BeatmapObjectSpawnControllerHelpers.GetMinRelativeNoteJumpSpeedUntilLastBeatmapObject).
    pub fn min_relative(&self, last_object_ts: f32) -> f32 {
        let count = self.events.partition_point(|(ts, _, _)| *ts <= last_object_ts);
        let min = self.events[..count].iter().map(|(_, value, _)| *value).fold(0.0, f32::min);

        if count > 0 { min.min(self.get(last_object_ts)) } else { min }
    }

    // Relative note jump speed at the song time: the value of the last event, eased to the
    // next event, if it has an ease type.
    pub fn get(&self, ts: f32) -> f32 {
        let index = self.events.partition_point(|(event_ts, _, _)| *event_ts <= ts);
        if index == 0 {
            return 0.0;
        }

        let (ts0, value0, _) = self.events[index - 1];

        match self.events.get(index) {
            Some((ts1, value1, ease_type)) if *ease_type != 0 => {
                let t = if *ts1 > ts0 { ((ts - ts0) / (ts1 - ts0)).clamp(0.0, 1.0) } else { 1.0 };
                value0 + (value1 - value0) * crate::ease::ease(t, *ease_type)
            },
            _ => value0,
        }
    }
}

// Basic beatmap event (lights, laser speeds, ring rotation, ...).
#[derive(Clone, Copy)]
pub struct LightEvent {
    pub bpm_pos: f32,
    pub event_type: i32,
    pub value: i32,
    pub float_value: f32,
}

// Color boost event.
#[derive(Clone, Copy)]
pub struct BoostEvent {
    pub bpm_pos: f32,
    pub on: bool,
}

impl Beatmap {
    // Beat Saber modifiers which remove objects (BeatmapDataZenModeTransform: all objects,
    // BeatmapDataObstaclesAndBombsTransform: obstacles and/or bombs).
    pub fn with_modifiers(mut self, no_bombs: bool, no_obstacles: bool, zen: bool) -> Self {
        if zen {
            self.notes = Box::new([]);
            self.chains = Box::new([]);
            self.sliders = Box::new([]);
        }

        if zen || no_bombs {
            self.bombs = Box::new([]);
        }

        if zen || no_obstacles {
            self.obstacles = Box::new([]);
        }

        self
    }

    // Beat Saber: BeatmapDataObstaclesMergingTransform. Walls of the same position and size, which
    // follow each other with a gap of less than 0.5 s, are one wall, if no other object of the
    // lane (note, bomb, ends of arcs and chains) lies between them.
    pub fn with_merged_obstacles(mut self, get_ts: &dyn Fn(f32) -> Option<f32>) -> Self {
        const LINES: usize = 4;
        const MAX_GAP: f32 = 0.5; // [s]

        let line = |x: f32| (x >= 0.0 && x < LINES as f32).then_some(x as usize);

        // Same time: in the order of the lists of the map (notes, bombs, walls, arcs, chains).
        let mut items: Vec<(f32, u8, usize)> = Vec::new();
        let mut add = |bpm_pos: f32, kind: u8, index: usize| {
            if let Some(ts) = get_ts(bpm_pos) {
                items.push((ts, kind, index));
            }
        };

        self.notes.iter().enumerate().for_each(|(index, note)| add(note.bpm_pos, 0, index));
        self.bombs.iter().enumerate().for_each(|(index, bomb)| add(bomb.bpm_pos, 1, index));
        self.obstacles.iter().enumerate().for_each(|(index, obstacle)| add(obstacle.bpm_pos, 2, index));
        self.sliders.iter().enumerate().for_each(|(index, slider)| add(slider.bpm_pos, 3, index));
        self.chains.iter().enumerate().for_each(|(index, chain)| add(chain.bpm_pos, 4, index));
        items.sort_by(|(ts1, kind1, _), (ts2, kind2, _)| ts1.total_cmp(ts2).then(kind1.cmp(kind2)));

        let mut prev: [Option<usize>; LINES] = [None; LINES];
        let mut merged = vec![false; self.obstacles.len()];

        for (ts, kind, index) in items {
            let lines = match kind {
                0 => [line(self.notes[index].x), None],
                1 => [line(self.bombs[index].x), None],
                2 => [None, None],
                3 => [line(self.sliders[index].x), line(self.sliders[index].tail_x)],
                _ => [line(self.chains[index].x), line(self.chains[index].tail_x)],
            };

            for line in lines.into_iter().flatten() {
                prev[line] = None;
            }

            if kind != 2 {
                continue;
            }

            let obstacle = &self.obstacles[index];
            let (Some(line), ObstacleDepth::Duration(beats)) = (line(obstacle.x), obstacle.depth) else {
                continue;
            };

            let end_beat = obstacle.bpm_pos + beats;

            if let Some(prev_index) = prev[line] {
                let first = &self.obstacles[prev_index];
                let first_end = match first.depth {
                    ObstacleDepth::Duration(beats) => get_ts(first.bpm_pos + beats),
                    ObstacleDepth::Scale(_) => None,
                };
                let same = first.height == obstacle.height && first.width == obstacle.width && first.x == obstacle.x && first.y == obstacle.y;

                if same && first_end.is_some_and(|first_end| ts - first_end < MAX_GAP) {
                    // The end is the one of the second wall, also if the first one was longer.
                    let depth = ObstacleDepth::Duration(end_beat - first.bpm_pos);
                    self.obstacles[prev_index].depth = depth;
                    merged[index] = true;
                    continue;
                }
            }

            prev[line] = Some(index);
        }

        self.obstacles = self.obstacles.into_iter().zip(merged).filter_map(|(obstacle, merged)| (!merged).then_some(obstacle)).collect();
        self
    }

    // Beat Saber "Linkshänder" (BeatmapDataMirrorTransform): the map is mirrored left/right,
    // the colors (saber types) are swapped.
    pub fn mirrored(mut self) -> Self {
        fn mirror_dir(dir: NoteCutDir) -> NoteCutDir {
            match dir {
                NoteCutDir::Left => NoteCutDir::Right,
                NoteCutDir::Right => NoteCutDir::Left,
                NoteCutDir::UpLeft => NoteCutDir::UpRight,
                NoteCutDir::UpRight => NoteCutDir::UpLeft,
                NoteCutDir::DownLeft => NoteCutDir::DownRight,
                NoteCutDir::DownRight => NoteCutDir::DownLeft,
                other => other,
            }
        }

        fn mirror_type(note_type: NoteType) -> NoteType {
            match note_type {
                NoteType::Left => NoteType::Right,
                NoteType::Right => NoteType::Left,
            }
        }

        for note in self.notes.iter_mut() {
            note.x = 3.0 - note.x;
            note.note_type = mirror_type(note.note_type);
            note.cut_dir = mirror_dir(note.cut_dir);
            note.angle_offset = -note.angle_offset;
        }

        for bomb in self.bombs.iter_mut() {
            bomb.x = 3.0 - bomb.x;
        }

        for obstacle in self.obstacles.iter_mut() {
            obstacle.x = 4.0 - obstacle.x - obstacle.width;
        }

        for chain in self.chains.iter_mut() {
            chain.x = 3.0 - chain.x;
            chain.tail_x = 3.0 - chain.tail_x;
            chain.note_type = mirror_type(chain.note_type);
            chain.cut_dir = mirror_dir(chain.cut_dir);
        }

        for slider in self.sliders.iter_mut() {
            slider.x = 3.0 - slider.x;
            slider.tail_x = 3.0 - slider.tail_x;
            slider.note_type = mirror_type(slider.note_type);
            slider.cut_dir = mirror_dir(slider.cut_dir);
            slider.angle_offset = -slider.angle_offset;
            slider.tail_cut_dir = mirror_dir(slider.tail_cut_dir);
            slider.tail_angle_offset = -slider.tail_angle_offset;
            slider.mid_anchor = match slider.mid_anchor {
                SliderMidAnchor::Clockwise => SliderMidAnchor::CounterClockwise,
                SliderMidAnchor::CounterClockwise => SliderMidAnchor::Clockwise,
                other => other,
            };
        }

        for waypoint in self.waypoints.iter_mut() {
            *waypoint = waypoint.mirrored();
        }

        self
    }

    fn load<S: AsRef<str>>(asset_mgr: AssetManagerRc, filename: S) -> Result<Self> {
        let buf = read_dat(&asset_mgr, filename.as_ref())?;
        let value = parse_json(&buf)?;

        // Like Beat Saber: all minor versions of a major version are loaded, beatmaps without
        // version (very old maps) are v2.

        let version = match get_version(&value) {
            Ok(version) => version.to_string(),
            Err(_) if value.get("_notes").is_some() => "2.0.0".to_string(),
            Err(e) => return Err(e),
        };

        match version_major(&version) {
            Some(1 | 2) => {
                let beatmap: Beatmap_V2 = serde_json::from_value(value)?;
                beatmap.build()
            },
            Some(3) => {
                let beatmap: Beatmap_V3 = serde_json::from_value(value)?;
                beatmap.build()
            },
            Some(4) => {
                let beatmap: Beatmap_V4 = serde_json::from_value(value)?;
                beatmap.build()
            },
            _ => Err(Error::Build(format!("Unsupported beatmap version: {}", version)))
        }
    }

    #[cfg(feature = "test")]
    fn test() -> Result<Self> {
        let mut cut_dir_it = [
            NoteCutDir::Up,
            NoteCutDir::Down,
            NoteCutDir::Left,
            NoteCutDir::Right,
            NoteCutDir::UpLeft,
            NoteCutDir::UpRight,
            NoteCutDir::DownLeft,
            NoteCutDir::DownRight,
            NoteCutDir::Any,
        ].into_iter().cycle();

        let mut notes = Vec::new();

        for i in 0..TEST_NUM {
            let note = Note::new(i as f32, 0.0, 1.0, NoteType::Right, cut_dir_it.next().unwrap(), None, None, None);
            notes.push(note);
        }

        let mut obstacles = Vec::new();

        for i in 0..TEST_NUM {
            let obstacle = Obstacle::new(i as f32, -2.0, 1.0, 2.0, 2.0, ObstacleDepth::Scale(4.0), false, None, None, None, None);
            obstacles.push(obstacle);
        }

        let mut bombs = Vec::new();

        for i in 0..TEST_NUM {
            let bomb = Bomb::new(i as f32, 1.0, 1.0);
            bombs.push(bomb);
        }
        
        Ok(Self {
            notes: notes.into_boxed_slice(),
            obstacles: obstacles.into_boxed_slice(),
            bombs: bombs.into_boxed_slice(),
            chains: Box::from([]),
            sliders: Box::from([]),
            events: Box::from([]),
            boost_events: Box::from([]),
            event_box_groups: Vec::new(),
            bpm_events: Vec::new(),
            njs_events: Vec::new(),
        })
    }

    fn new(notes: Vec<Note>, obstacles: Vec<Obstacle>, bombs: Vec<Bomb>) -> Self {
        Self {
            notes: notes.into_boxed_slice(),
            obstacles: obstacles.into_boxed_slice(),
            bombs: bombs.into_boxed_slice(),
            chains: Box::from([]),
            sliders: Box::from([]),
            events: Box::from([]),
            boost_events: Box::from([]),
            event_box_groups: Vec::new(),
            bpm_events: Vec::new(),
            njs_events: Vec::new(),
            rotation_events: Vec::new(),
            keywords: Vec::new(),
            waypoints: Vec::new(),
        }
    }

    fn with_waypoints(mut self, waypoints: Vec<Waypoint>) -> Self {
        self.waypoints = waypoints;
        self
    }

    // Sorted by time.
    pub fn get_waypoints(&self) -> &[Waypoint] {
        &self.waypoints
    }

    fn with_keywords(mut self, keywords: Vec<String>) -> Self {
        self.keywords = keywords;
        self
    }

    // Special event keywords of the map, see parse_keywords().
    pub fn get_keywords(&self) -> &[String] {
        &self.keywords
    }

    fn with_rotation_events(mut self, rotation_events: Vec<RotationEvent>) -> Self {
        self.rotation_events = rotation_events;
        self
    }

    // Spawn rotations of 90 and 360 degree maps (not used yet).
    #[allow(dead_code)]
    pub fn get_rotation_events(&self) -> &[RotationEvent] {
        &self.rotation_events
    }

    fn with_bpm_events(mut self, bpm_events: Vec<(f32, f32)>) -> Self {
        self.bpm_events = bpm_events;
        self
    }

    fn with_njs_events(mut self, njs_events: Vec<NjsEvent>) -> Self {
        self.njs_events = njs_events;
        self
    }

    // BPM changes of the beatmap: (beat, bpm), see BPMInfo::with_bpm_events().
    pub fn get_bpm_events(&self) -> &[(f32, f32)] {
        &self.bpm_events
    }

    // Note jump speed changes, see NjsTimeline.
    pub fn get_njs_events(&self) -> &[NjsEvent] {
        &self.njs_events
    }

    fn with_chains_and_sliders(mut self, chains: Vec<Chain>, sliders: Vec<Slider>) -> Self {
        self.chains = chains.into_boxed_slice();
        self.sliders = sliders.into_boxed_slice();
        self
    }

    fn with_events(mut self, events: Vec<LightEvent>, boost_events: Vec<BoostEvent>) -> Self {
        self.events = events.into_boxed_slice();
        self.boost_events = boost_events.into_boxed_slice();
        self
    }

    fn with_event_box_groups(mut self, event_box_groups: Vec<EventBoxGroup>) -> Self {
        self.event_box_groups = event_box_groups;
        self
    }

    // Event boxes for the light groups of the environment ("v3 lights").
    pub fn get_event_box_groups(&self) -> &[EventBoxGroup] {
        &self.event_box_groups
    }

    pub fn get_events(&self) -> &[LightEvent] {
        &self.events
    }

    pub fn get_boost_events(&self) -> &[BoostEvent] {
        &self.boost_events
    }

    pub fn get_notes(&self) -> &[Note] {
        &self.notes
    }

    pub fn get_obstacles(&self) -> &[Obstacle] {
        &self.obstacles
    }

    pub fn get_bombs(&self) -> &[Bomb] {
        &self.bombs
    }

    // Chains (Beat Saber: burst sliders), since map version 3.
    pub fn get_chains(&self) -> &[Chain] {
        &self.chains
    }

    // Arcs (Beat Saber: sliders), since map version 3.
    pub fn get_sliders(&self) -> &[Slider] {
        &self.sliders
    }
}

pub struct Note {
    bpm_pos: f32,
    x: f32,
    y: f32,
    note_type: NoteType,
    cut_dir: NoteCutDir,
    angle_offset: f32, // [deg], Beat Saber: cutDirectionAngleOffset (added to the rotation angle of the cut direction)
    color_opt: Option<Color>,
    notejump_speed_opt: Option<f32>,
    notejump_bpm_offset_opt: Option<f32>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum NoteType {
    Left,
    Right,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub enum NoteCutDir {
    #[default]
    Up,
    Down,
    Left,
    Right,
    UpLeft,
    UpRight,
    DownLeft,
    DownRight,
    Any,
}

impl Note {
    #[expect(clippy::too_many_arguments)]
    fn new(bpm_pos: f32, x: f32, y: f32, note_type: NoteType, cut_dir: NoteCutDir, color_opt: Option<Color>, notejump_speed_opt: Option<f32>, notejump_bpm_offset_opt: Option<f32>) -> Self {
        Self {
            bpm_pos,
            x,
            y,
            note_type,
            cut_dir,
            angle_offset: 0.0,
            color_opt,
            notejump_speed_opt,
            notejump_bpm_offset_opt,
        }
    }

    fn with_angle_offset(mut self, angle_offset: f32) -> Self {
        self.angle_offset = if angle_offset.is_finite() { angle_offset } else { 0.0 };
        self
    }

    pub fn get_bpm_pos(&self) -> f32 {
        self.bpm_pos
    }

    pub fn get_x(&self) -> f32 {
        self.x
    }

    pub fn get_y(&self) -> f32 {
        self.y
    }

    pub fn get_note_type(&self) -> NoteType {
        self.note_type
    }

    pub fn get_cut_dir(&self) -> NoteCutDir {
        self.cut_dir
    }

    // Counterclockwise rotation of the cut direction [deg] (Beat Saber: cutDirectionAngleOffset).
    pub fn get_angle_offset(&self) -> f32 {
        self.angle_offset
    }

    pub fn get_color_opt(&self) -> Option<&Color> {
        self.color_opt.as_ref()
    }

    pub fn get_notejump_speed_opt(&self) -> Option<f32> {
        self.notejump_speed_opt
    }

    pub fn get_notejump_bpm_offset_opt(&self) -> Option<f32> {
        self.notejump_bpm_offset_opt
    }
}

// Chain (Beat Saber: burst slider): the head is a color note at the same position, the links
// (slices) follow on a curve to the tail. Positions are grid coordinates like Note::x/y.
pub struct Chain {
    pub bpm_pos: f32,
    pub x: f32,
    pub y: f32,
    pub note_type: NoteType,
    pub cut_dir: NoteCutDir,
    pub tail_bpm_pos: f32,
    pub tail_x: f32,
    pub tail_y: f32,
    pub slice_count: u32, // Including the head.
    pub squish: f32,
}

// Arc (Beat Saber: slider): a glowing ribbon from the head to the tail, usually starting and
// ending at color notes. Positions are grid coordinates like Note::x/y.
pub struct Slider {
    pub bpm_pos: f32,
    pub x: f32,
    pub y: f32,
    pub note_type: NoteType,
    pub cut_dir: NoteCutDir,
    pub angle_offset: f32, // [deg]
    pub mult: f32, // Length multiplier of the control point at the head.
    pub tail_bpm_pos: f32,
    pub tail_x: f32,
    pub tail_y: f32,
    pub tail_cut_dir: NoteCutDir,
    pub tail_angle_offset: f32, // [deg]
    pub tail_mult: f32,
    pub mid_anchor: SliderMidAnchor,
}

// Beat Saber: SliderMidAnchorMode.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum SliderMidAnchor {
    Straight,
    Clockwise,
    CounterClockwise,
}

pub struct Obstacle {
    bpm_pos: f32,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    depth: ObstacleDepth,
    fast: bool,
    rot_opt: Option<Quaternion<f32>>,
    color_opt: Option<Color>,
    notejump_speed_opt: Option<f32>,
    notejump_bpm_offset_opt: Option<f32>,
    custom_geometry: bool, // Position or scale of custom data (noodle).
}

#[derive(Clone, Copy)]
pub enum ObstacleDepth {
    Duration(f32),
    Scale(f32),
}

impl Obstacle {
    #[expect(clippy::too_many_arguments)]
    fn new(bpm_pos: f32, x: f32, y: f32, width: f32, height: f32, depth: ObstacleDepth, fast: bool, rot_opt: Option<Quaternion<f32>>, color_opt: Option<Color>, notejump_speed_opt: Option<f32>, notejump_bpm_offset_opt: Option<f32>) -> Self {
        Self {
            bpm_pos,
            x,
            y,
            width,
            height,
            depth,
            fast,
            rot_opt,
            color_opt,
            notejump_speed_opt,
            notejump_bpm_offset_opt,
            custom_geometry: false,
        }
    }

    fn with_custom_geometry(mut self, custom_geometry: bool) -> Self {
        self.custom_geometry = custom_geometry;
        self
    }

    pub fn get_bpm_pos(&self) -> f32 {
        self.bpm_pos
    }

    pub fn get_x(&self) -> f32 {
        self.x
    }

    pub fn get_y(&self) -> f32 {
        self.y
    }

    // True, if the position or scale is set by custom data (noodle), then Beat Saber's limits of
    // the wall position and height don't apply.
    pub fn has_custom_geometry(&self) -> bool {
        self.custom_geometry
    }

    pub fn get_width(&self) -> f32 {
        self.width
    }

    pub fn get_height(&self) -> f32 {
        self.height
    }

    pub fn get_depth(&self) -> ObstacleDepth {
        self.depth
    }

    pub fn get_fast(&self) -> bool {
        self.fast
    }

    pub fn get_rot_opt(&self) -> Option<&Quaternion<f32>> {
        self.rot_opt.as_ref()
    }

    pub fn get_color_opt(&self) -> Option<&Color> {
        self.color_opt.as_ref()
    }

    pub fn get_notejump_speed_opt(&self) -> Option<f32> {
        self.notejump_speed_opt
    }

    pub fn get_notejump_bpm_offset_opt(&self) -> Option<f32> {
        self.notejump_bpm_offset_opt
    }
}

pub struct Bomb {
    bpm_pos: f32,
    x: f32,
    y: f32,
}

impl Bomb {
    fn new(bpm_pos: f32, x: f32, y: f32) -> Self {
        Self {
            bpm_pos,
            x,
            y,
        }
    }

    pub fn get_bpm_pos(&self) -> f32 {
        self.bpm_pos
    }

    pub fn get_x(&self) -> f32 {
        self.x
    }

    pub fn get_y(&self) -> f32 {
        self.y
    }
}

#[derive(Deserialize)]
struct Beatmap_V2 {
    #[serde(rename = "_version", default)]
    version: String, // Empty for very old beatmaps.
    #[serde(rename = "_notes", default)]
    notes: Vec<Lenient<Beatmap_V2_Note>>,
    #[serde(rename = "_obstacles", default)]
    obstacles: Vec<Lenient<Beatmap_V2_Obstacle>>,
    #[serde(rename = "_events", default)]
    events: Vec<Value>, // Parsed leniently, see parse_events().
    #[serde(rename = "_sliders", default)]
    sliders: Vec<Value>, // v2.6 arcs, see parse_v2_sliders().
    #[serde(rename = "_specialEventsKeywordFilters", default)]
    special_keywords: Value, // See parse_keywords().
}

impl Beatmap_V2 {
    fn build(self) -> Result<Beatmap> {
        let mut notes = Vec::new();
        let mut obstacles = Vec::new();
        let mut bombs = Vec::new();

        for raw_note in lenient_vec(self.notes) {
            if raw_note.note_type != 3 {
                let (x, y, note_type) = match parse_note(raw_note.x, raw_note.y, raw_note.note_type) {
                    Ok(r) => r,
                    Err(_) => continue, 
                };

                let mut color_opt = None;
                let mut notejump_speed_opt = None;
                let mut notejump_bpm_offset_opt = None;

                if let Some(custom_data) = raw_note.custom_data_opt.0 {
                    color_opt = match parse_noodle_color(custom_data.color_opt.as_deref()) {
                        Ok(color_opt) => color_opt,
                        Err(_) => continue,
                    };

                    notejump_speed_opt = custom_data.notejump_speed_opt;
                    notejump_bpm_offset_opt = custom_data.notejump_bpm_offset_opt;
                }

                let note = Note::new(raw_note.bpm_pos, x, y, note_type, raw_note.cut_dir, color_opt, notejump_speed_opt, notejump_bpm_offset_opt);
                notes.push(note);
            } else {
                let (x, y) = match parse_bomb(raw_note.x, raw_note.y) {
                    Ok(r) => r,
                    Err(_) => continue, 
                };

                let bomb = Bomb::new(raw_note.bpm_pos, x, y);
                bombs.push(bomb);
            }
        }

        for raw_obstacle in lenient_vec(self.obstacles) {
            let (mut raw_y, mut raw_height) = (raw_obstacle.y_opt, raw_obstacle.height_opt);

            if let Some(obstacle_type) = raw_obstacle.obstacle_type_opt {
                // See https://bsmg.wiki/mapping/map-format/beatmap.html#obstacles-type .

                match obstacle_type { 
                    0 => (raw_y, raw_height) = (Some(0), Some(5)), // Full-height wall
                    1 => (raw_y, raw_height) = (Some(2), Some(3)), // Crouch wall
                    2 => (), // Free wall
                    _ => continue, 
                }
            }

            let (Some(raw_y), Some(raw_height)) = (raw_y, raw_height) else {
                continue; // Obstacle without type, y or height.
            };

            let (mut x, mut y, mut width, mut height) = match parse_obstacle(raw_obstacle.x, raw_y, raw_obstacle.width, raw_height) {
                Ok(r) => r,
                Err(_) => continue, 
            };

            let (bpm_pos, duration, fast) = convert_duration(raw_obstacle.bpm_pos, raw_obstacle.duration);

            let mut depth = ObstacleDepth::Duration(duration);
            let mut rot_opt = None;
            let mut color_opt = None;
            let mut notejump_speed_opt = None;
            let mut notejump_bpm_offset_opt = None;
            let mut custom_geometry = false;

            if let Some(custom_data) = raw_obstacle.custom_data_opt.0 {
                match parse_noodle_pos(custom_data.pos_opt.as_deref()) {
                    Ok(pos_opt) => if let Some(pos) = pos_opt {
                        (x, y) = (pos.0, pos.1);
                        custom_geometry = true;
                    },
                    Err(_) => continue,
                }

                match parse_noodle_scale(custom_data.scale_opt.as_deref()) {
                    Ok(scale_opt) => if let Some(scale) = scale_opt {
                        custom_geometry = true;

                        let scale_depth_opt;
                        (width, height, scale_depth_opt) = (scale.0, scale.1, scale.2);
                        
                        if let Some(scale_depth) = scale_depth_opt {
                            depth = ObstacleDepth::Scale(scale_depth);
                        }
                    },
                    Err(_) => continue,
                }

                rot_opt = match parse_noodle_rot(custom_data.rot_opt.as_deref()) {
                    Ok(rot_opt) => rot_opt,
                    Err(_) => continue,
                };

                color_opt = match parse_noodle_color(custom_data.color_opt.as_deref()) {
                    Ok(color_opt) => color_opt,
                    Err(_) => continue,
                };

                notejump_speed_opt = custom_data.notejump_speed_opt;
                notejump_bpm_offset_opt = custom_data.notejump_bpm_offset_opt;
            }

            let obstacle = Obstacle::new(bpm_pos, x, y, width, height, depth, fast, rot_opt, color_opt, notejump_speed_opt, notejump_bpm_offset_opt).with_custom_geometry(custom_geometry);
            obstacles.push(obstacle);
        }

        let (mut events, boost_events) = parse_events(&self.events, ("_time", "_type", "_value", "_floatValue"));

        // Beat Saber (ConvertBeatmapSaveDataPreV2_5_0Inline): before v2.5.0, the events had no
        // float value (1) and type 10 was a BPM change.

        let pre_v2_5 = version_before(&self.version, 2, 5);
        if pre_v2_5 {
            events.retain(|event| event.event_type != 10);
            events.iter_mut().for_each(|event| event.float_value = 1.0);
        }

        let bpm_events = parse_bpm_events_v2(&self.events, pre_v2_5);

        let sliders = parse_v2_sliders(&self.sliders, &notes);

        let rotation_events = parse_v2_rotation_events(&self.events);
        let keywords = parse_keywords(&self.special_keywords, "_keywords", "_keyword");

        Ok(Beatmap::new(notes, obstacles, bombs).with_events(events, boost_events).with_bpm_events(bpm_events).with_chains_and_sliders(Vec::new(), sliders).with_rotation_events(rotation_events).with_keywords(keywords))
    }
}

// Like Beat Saber, missing fields have their default value.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Beatmap_V2_Note { 
    #[serde(rename = "_time")]
    bpm_pos: f32,
    #[serde(rename = "_lineIndex", deserialize_with = "de_int")]
    x: i32,
    #[serde(rename = "_lineLayer", deserialize_with = "de_int")]
    y: i32,
    #[serde(rename = "_type", deserialize_with = "de_int")]
    note_type: i32,
    #[serde(rename = "_cutDirection")]
    cut_dir: NoteCutDir,
    #[serde(rename = "_customData", default)]
    custom_data_opt: Lenient<Beatmap_V2_Note_CustomData>, // Mod data: ignored if invalid
}

#[derive(Deserialize)]
struct Beatmap_V2_Note_CustomData {
    #[serde(rename = "_color")]
    color_opt: Option<Vec<f32>>,
    #[serde(rename = "_noteJumpMovementSpeed")]
    notejump_speed_opt: Option<f32>,
    #[serde(rename = "_noteJumpStartBeatOffset")]
    notejump_bpm_offset_opt: Option<f32>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Beatmap_V2_Obstacle { 
    #[serde(rename = "_time")]
    bpm_pos: f32,
    #[serde(rename = "_lineIndex", deserialize_with = "de_int")]
    x: i32,
    #[serde(rename = "_lineLayer", deserialize_with = "de_int_opt")]
    y_opt: Option<i32>,
    #[serde(rename = "_duration")]
    duration: f32,
    #[serde(rename = "_width", deserialize_with = "de_int")]
    width: i32,
    #[serde(rename = "_height", deserialize_with = "de_int_opt")]
    height_opt: Option<i32>,
    #[serde(rename = "_type", deserialize_with = "de_int_opt")]
    obstacle_type_opt: Option<i32>,
    #[serde(rename = "_customData", default)]
    custom_data_opt: Lenient<Beatmap_V2_Obstacle_CustomData>, // Mod data: ignored if invalid
}

#[derive(Deserialize)]
struct Beatmap_V2_Obstacle_CustomData {
    #[serde(rename = "_color")]
    color_opt: Option<Vec<f32>>,
    #[serde(rename = "_noteJumpMovementSpeed")]
    notejump_speed_opt: Option<f32>,
    #[serde(rename = "_noteJumpStartBeatOffset")]
    notejump_bpm_offset_opt: Option<f32>,
    #[serde(rename = "_scale")]
    scale_opt: Option<Vec<f32>>,
    #[serde(rename = "_localRotation")]
    rot_opt: Option<Vec<f32>>,
    #[serde(rename = "_position")]
    pos_opt: Option<Vec<f32>>,
}

#[derive(Deserialize)]
struct Beatmap_V3 {
    #[serde(rename = "colorNotes", default)]
    notes: Vec<Lenient<Beatmap_V3_Note>>,
    #[serde(rename = "obstacles", default)]
    obstacles: Vec<Lenient<Beatmap_V3_Obstacle>>,
    #[serde(rename = "bombNotes", default)]
    bombs: Vec<Lenient<Beatmap_V3_Bomb>>,
    #[serde(rename = "burstSliders", default)]
    chains: Vec<Value>, // Parsed leniently, see parse_v3_chains().
    #[serde(rename = "sliders", default)]
    sliders: Vec<Value>, // Parsed leniently, see parse_v3_sliders().
    #[serde(rename = "basicBeatmapEvents", default)]
    events: Vec<Value>, // Parsed leniently, see parse_events().
    #[serde(rename = "colorBoostBeatmapEvents", default)]
    boost_events: Vec<Value>,
    #[serde(rename = "bpmEvents", default)]
    bpm_events: Vec<Value>,
    // Event boxes (parsed leniently, see lightbox::parse_v3()).
    #[serde(rename = "lightColorEventBoxGroups", default)]
    color_box_groups: Value,
    #[serde(rename = "lightRotationEventBoxGroups", default)]
    rotation_box_groups: Value,
    #[serde(rename = "lightTranslationEventBoxGroups", default)]
    translation_box_groups: Value,
    #[serde(rename = "vfxEventBoxGroups", default)]
    vfx_box_groups: Value,
    #[serde(rename = "_fxEventsCollection", default)]
    fx_events: Value,
    #[serde(rename = "rotationEvents", default)]
    rotation_events: Vec<Value>, // Spawn rotations (90/360 degrees), see parse_v3_rotation_events().
    #[serde(rename = "basicEventTypesWithKeywords", default)]
    keywords: Value, // See parse_keywords().
}

impl Beatmap_V3 {
    fn build(self) -> Result<Beatmap> {
        let mut notes = Vec::new();
        let mut obstacles = Vec::new();
        let mut bombs = Vec::new();

        for raw_note in lenient_vec(self.notes) {
            let (x, y, note_type) = match parse_note(raw_note.x, raw_note.y, raw_note.note_type) {
                Ok(r) => r,
                Err(_) => continue, 
            };

            let mut color_opt = None;
            let mut notejump_speed_opt = None;
            let mut notejump_bpm_offset_opt = None;

            if let Some(custom_data) = raw_note.custom_data_opt.0 {
                color_opt = match parse_noodle_color(custom_data.color_opt.as_deref()) {
                    Ok(color_opt) => color_opt,
                    Err(_) => continue,
                };

                notejump_speed_opt = custom_data.notejump_speed_opt;
                notejump_bpm_offset_opt = custom_data.notejump_bpm_offset_opt;
            }

            let note = Note::new(raw_note.bpm_pos, x, y, note_type, raw_note.cut_dir, color_opt, notejump_speed_opt, notejump_bpm_offset_opt).with_angle_offset(raw_note.angle_offset);
            notes.push(note);
        }

        for raw_obstacle in lenient_vec(self.obstacles) {
            let (mut x, mut y, mut width, mut height) = match parse_obstacle(raw_obstacle.x, raw_obstacle.y, raw_obstacle.width, raw_obstacle.height) {
                Ok(r) => r,
                Err(_) => continue,
            };

            let (bpm_pos, duration, fast) = convert_duration(raw_obstacle.bpm_pos, raw_obstacle.duration);

            let mut depth = ObstacleDepth::Duration(duration);
            let mut rot_opt = None;
            let mut color_opt = None;
            let mut notejump_speed_opt = None;
            let mut notejump_bpm_offset_opt = None;
            let mut custom_geometry = false;

            if let Some(custom_data) = raw_obstacle.custom_data_opt.0 {
                match parse_noodle_pos(custom_data.pos_opt.as_deref()) {
                    Ok(pos_opt) => if let Some(pos) = pos_opt {
                        (x, y) = (pos.0, pos.1);
                        custom_geometry = true;
                    },
                    Err(_) => continue,
                }

                match parse_noodle_scale(custom_data.scale_opt.as_deref()) {
                    Ok(scale_opt) => if let Some(scale) = scale_opt {
                        custom_geometry = true;

                        let scale_depth_opt;
                        (width, height, scale_depth_opt) = (scale.0, scale.1, scale.2);

                        if let Some(scale_depth) = scale_depth_opt {
                            depth = ObstacleDepth::Scale(scale_depth);
                        }
                    },
                    Err(_) => continue,
                }

                rot_opt = match parse_noodle_rot(custom_data.rot_opt.as_deref()) {
                    Ok(rot_opt) => rot_opt,
                    Err(_) => continue,
                };

                color_opt = match parse_noodle_color(custom_data.color_opt.as_deref()) {
                    Ok(color_opt) => color_opt,
                    Err(_) => continue,
                };

                notejump_speed_opt = custom_data.notejump_speed_opt;
                notejump_bpm_offset_opt = custom_data.notejump_bpm_offset_opt;
            }

            let obstacle = Obstacle::new(bpm_pos, x, y, width, height, depth, fast, rot_opt, color_opt, notejump_speed_opt, notejump_bpm_offset_opt).with_custom_geometry(custom_geometry);
            obstacles.push(obstacle);
        }

        for raw_bomb in lenient_vec(self.bombs) {
            let (x, y) = match parse_bomb(raw_bomb.x, raw_bomb.y) {
                Ok(r) => r,
                Err(_) => continue, 
            };

            let bomb = Bomb::new(raw_bomb.bpm_pos, x, y);
            bombs.push(bomb);
        }

        let (events, mut boost_events) = parse_events(&self.events, ("b", "et", "i", "f"));
        boost_events.extend(parse_boost_events(&self.boost_events, "b", "o"));
        boost_events.sort_by(|event1, event2| event1.bpm_pos.total_cmp(&event2.bpm_pos));

        let bpm_events = self.bpm_events.iter().filter_map(|raw_event| Some((json_f32(raw_event, "b").unwrap_or(0.0), json_f32(raw_event, "m")?))).collect();

        let chains = parse_v3_chains(&self.chains);
        let sliders = parse_v3_sliders(&self.sliders, &notes);

        let box_value = serde_json::json!({
            "lightColorEventBoxGroups": self.color_box_groups,
            "lightRotationEventBoxGroups": self.rotation_box_groups,
            "lightTranslationEventBoxGroups": self.translation_box_groups,
            "vfxEventBoxGroups": self.vfx_box_groups,
            "_fxEventsCollection": self.fx_events,
        });
        let event_box_groups = crate::lightbox::parse_v3(&box_value);

        let rotation_events = parse_v3_rotation_events(&self.rotation_events);
        let keywords = parse_keywords(&self.keywords, "d", "k");

        Ok(Beatmap::new(notes, obstacles, bombs).with_events(events, boost_events).with_bpm_events(bpm_events).with_chains_and_sliders(chains, sliders).with_event_box_groups(event_box_groups).with_rotation_events(rotation_events).with_keywords(keywords))
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Beatmap_V3_Note { 
    #[serde(rename = "b")]
    bpm_pos: f32,
    #[serde(deserialize_with = "de_int")]
    x: i32,
    #[serde(deserialize_with = "de_int")]
    y: i32,
    #[serde(rename = "c", deserialize_with = "de_int")]
    note_type: i32,
    #[serde(rename = "d")]
    cut_dir: NoteCutDir,
    #[serde(rename = "a")]
    angle_offset: f32,
    #[serde(rename = "customData", default)]
    custom_data_opt: Lenient<Beatmap_V3_Note_CustomData>, // Mod data: ignored if invalid
}

#[derive(Deserialize)]
struct Beatmap_V3_Note_CustomData {
    #[serde(rename = "color")]
    color_opt: Option<Vec<f32>>,
    #[serde(rename = "noteJumpMovementSpeed")]
    notejump_speed_opt: Option<f32>,
    #[serde(rename = "noteJumpStartBeatOffset")]
    notejump_bpm_offset_opt: Option<f32>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Beatmap_V3_Obstacle { 
    #[serde(rename = "b")]
    bpm_pos: f32,
    #[serde(deserialize_with = "de_int")]
    x: i32,
    #[serde(deserialize_with = "de_int")]
    y: i32,
    #[serde(rename = "d")]
    duration: f32,
    #[serde(rename = "w", deserialize_with = "de_int")]
    width: i32,
    #[serde(rename = "h", deserialize_with = "de_int")]
    height: i32,
    #[serde(rename = "customData", default)]
    custom_data_opt: Lenient<Beatmap_V3_Obstacle_CustomData>, // Mod data: ignored if invalid
}

#[derive(Deserialize)]
struct Beatmap_V3_Obstacle_CustomData {
    #[serde(rename = "color")]
    color_opt: Option<Vec<f32>>,
    #[serde(rename = "noteJumpMovementSpeed")]
    notejump_speed_opt: Option<f32>,
    #[serde(rename = "noteJumpStartBeatOffset")]
    notejump_bpm_offset_opt: Option<f32>,
    #[serde(rename = "scale")]
    scale_opt: Option<Vec<f32>>,
    #[serde(rename = "localRotation")]
    rot_opt: Option<Vec<f32>>,
    #[serde(rename = "position")]
    pos_opt: Option<Vec<f32>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Beatmap_V3_Bomb {
    #[serde(rename = "b")]
    bpm_pos: f32,
    #[serde(deserialize_with = "de_int")]
    x: i32,
    #[serde(deserialize_with = "de_int")]
    y: i32,
}

// For V4, there is no CustomJSONData support, see https://github.com/Aeroluna/CustomJSONData/issues/15 .

// Beat Saber omits fields with default values (e.g. "i": 0, "x": 0, "b": 0), so all
// fields have defaults.

#[derive(Deserialize)]
#[serde(default)]
#[derive(Default)]
struct Beatmap_V4 {
    #[serde(rename = "colorNotes")]
    notes: Vec<Lenient<Beatmap_V4_Note>>,
    #[serde(rename = "colorNotesData")]
    note_datas: Vec<Lenient<Beatmap_V4_NoteData>>,
    #[serde(rename = "obstacles")]
    obstacles: Vec<Lenient<Beatmap_V4_Obstacle>>,
    #[serde(rename = "obstaclesData")]
    obstacle_datas: Vec<Lenient<Beatmap_V4_ObstacleData>>,
    #[serde(rename = "bombNotes")]
    bombs: Vec<Lenient<Beatmap_V4_Bomb>>,
    #[serde(rename = "bombNotesData")]
    bomb_datas: Vec<Lenient<Beatmap_V4_BombData>>,
    #[serde(rename = "njsEvents")]
    njs_events: Vec<Lenient<Beatmap_V4_Note>>, // Same fields: beat, index
    #[serde(rename = "njsEventData")]
    njs_event_datas: Vec<Lenient<Beatmap_V4_NjsEventData>>,
    #[serde(rename = "chains", default)]
    chains: Vec<Value>, // Parsed leniently, see parse_v4_chains().
    #[serde(rename = "chainsData", default)]
    chain_datas: Vec<Value>,
    #[serde(rename = "arcs", default)]
    sliders: Vec<Value>, // Parsed leniently, see parse_v4_sliders().
    #[serde(rename = "arcsData", default)]
    slider_datas: Vec<Value>,
    #[serde(rename = "spawnRotations", default)]
    spawn_rotations: Vec<Value>, // Spawn rotations (90/360 degrees), see parse_v4_rotation_events().
    #[serde(rename = "spawnRotationsData", default)]
    spawn_rotation_datas: Vec<Value>,
}

// Element of a data array of a v4 beatmap (None: missing or invalid).
fn v4_data<T>(datas: &[Lenient<T>], index: u32) -> Option<&T> {
    datas.get(index as usize).and_then(|data| data.0.as_ref())
}

impl Beatmap_V4 {
    fn build(self) -> Result<Beatmap> {
        let mut notes = Vec::new();
        let mut obstacles = Vec::new();
        let mut bombs = Vec::new();

        for raw_note in lenient_vec(self.notes) {
            if let Some(raw_note_data) = v4_data(&self.note_datas, raw_note.data_index) { 
                let (x, y, note_type) = match parse_note(raw_note_data.x, raw_note_data.y, raw_note_data.note_type) {
                    Ok(r) => r,
                    Err(_) => continue,
                };

                let note = Note::new(raw_note.bpm_pos, x, y, note_type, raw_note_data.cut_dir, None, None, None).with_angle_offset(raw_note_data.angle_offset);
                notes.push(note);
            }
        }

        let chains = parse_v4_chains(&self.chains, &self.chain_datas, &self.note_datas);
        let sliders = parse_v4_sliders(&self.sliders, &self.slider_datas, &self.note_datas, &notes);

        for raw_obstacle in lenient_vec(self.obstacles) {
            if let Some(raw_obstacle_data) = v4_data(&self.obstacle_datas, raw_obstacle.data_index) { 
                let (x, y, width, height) = match parse_obstacle(raw_obstacle_data.x, raw_obstacle_data.y, raw_obstacle_data.width, raw_obstacle_data.height) {
                    Ok(r) => r,
                    Err(_) => continue, 
                };

                let obstacle = Obstacle::new(raw_obstacle.bpm_pos, x, y, width, height, ObstacleDepth::Duration(raw_obstacle_data.duration), false, None, None, None, None);
                obstacles.push(obstacle);
            }
        }

        for raw_bomb in lenient_vec(self.bombs) {
            if let Some(raw_bomb_data) = v4_data(&self.bomb_datas, raw_bomb.data_index) { 
                let (x, y) = match parse_bomb(raw_bomb_data.x, raw_bomb_data.y) {
                    Ok(r) => r,
                    Err(_) => continue, 
                };

                let bomb = Bomb::new(raw_bomb.bpm_pos, x, y);
                bombs.push(bomb);
            }
        }

        // Note jump speed changes (v4.1).

        let njs_events = lenient_vec(self.njs_events).filter_map(|raw_event| {
            let data = v4_data(&self.njs_event_datas, raw_event.data_index)?;

            Some(NjsEvent {
                bpm_pos: raw_event.bpm_pos,
                relative_njs: data.relative_njs,
                ease_type: crate::lightbox::convert_ease_type(data.ease_type),
                use_previous: data.use_previous == 1,
            })
        }).collect();

        let rotation_events = parse_v4_rotation_events(&self.spawn_rotations, &self.spawn_rotation_datas);

        Ok(Beatmap::new(notes, obstacles, bombs).with_njs_events(njs_events).with_chains_and_sliders(chains, sliders).with_rotation_events(rotation_events))
    }
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Beatmap_V4_Note {
    #[serde(rename = "b")]
    bpm_pos: f32,
    #[serde(rename = "i")]
    data_index: u32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Beatmap_V4_NoteData { 
    #[serde(deserialize_with = "de_int")]
    x: i32,
    #[serde(deserialize_with = "de_int")]
    y: i32,
    #[serde(rename = "c", deserialize_with = "de_int")]
    note_type: i32,
    #[serde(rename = "d")]
    cut_dir: NoteCutDir,
    #[serde(rename = "a")]
    angle_offset: f32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Beatmap_V4_NjsEventData {
    #[serde(rename = "p", deserialize_with = "de_int")]
    use_previous: i32,
    #[serde(rename = "e", deserialize_with = "de_int")]
    ease_type: i32, // Beatmap file ease type, see lightbox::convert_ease_type()
    #[serde(rename = "d")]
    relative_njs: f32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Beatmap_V4_Obstacle { 
    #[serde(rename = "b")]
    bpm_pos: f32,
    #[serde(rename = "i")]
    data_index: u32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Beatmap_V4_ObstacleData { 
    #[serde(deserialize_with = "de_int")]
    x: i32,
    #[serde(deserialize_with = "de_int")]
    y: i32,
    #[serde(rename = "d")]
    duration: f32,
    #[serde(rename = "w", deserialize_with = "de_int")]
    width: i32,
    #[serde(rename = "h", deserialize_with = "de_int")]
    height: i32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Beatmap_V4_Bomb {
    #[serde(rename = "b")]
    bpm_pos: f32,
    #[serde(rename = "i")]
    data_index: u32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Beatmap_V4_BombData {
    #[serde(deserialize_with = "de_int")]
    x: i32,
    #[serde(deserialize_with = "de_int")]
    y: i32,
}

// FloatColor

#[derive(Deserialize)]
struct FloatColor { // TODO: validate: 0 <= value <= 1
    r: f32,
    g: f32,
    b: f32,
}

impl FloatColor {
    fn to_color(&self) -> Color {
        Color::from_srgb_float(self.r, self.g, self.b)
    }
}

// Color

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> result_Result<Self, D::Error> {
        deserializer.deserialize_str(ColorVisitor)
    }
}

struct ColorVisitor;

impl<'de> Visitor<'de> for ColorVisitor {
    type Value = Color;

    fn expecting(&self, formatter: &mut Formatter) -> fmt_Result {
        formatter.write_str("valid color")
    }

    fn visit_str<E: de_Error>(self, v: &str) -> result_Result<Self::Value, E> {
        let raw_color = u32::from_str_radix(v, 16).map_err(|_| E::custom("invalid color"))?; // TODO: validate: leading +, number of digits, etc.
        Ok(Color::from_srgb_byte((raw_color >> 24) as u8, (raw_color >> 16) as u8, (raw_color >> 8) as u8))
    } 
}

// NoteCutDir

// Like Beat Saber, unknown cut directions (e.g. of mods) have no direction: they can be cut in
// any direction (NoteCutDirectionExtensions.Direction).
impl<'de> Deserialize<'de> for NoteCutDir {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> result_Result<Self, D::Error> {
        deserializer.deserialize_any(NoteCutDirVisitor)
    }
}

struct NoteCutDirVisitor;

impl<'de> Visitor<'de> for NoteCutDirVisitor {
    type Value = NoteCutDir;

    fn expecting(&self, formatter: &mut Formatter) -> fmt_Result {
        formatter.write_str("cut direction")
    }

    fn visit_u64<E: de_Error>(self, v: u64) -> result_Result<Self::Value, E> {
        Ok(match v {
            0 => NoteCutDir::Up,
            1 => NoteCutDir::Down,
            2 => NoteCutDir::Left,
            3 => NoteCutDir::Right,
            4 => NoteCutDir::UpLeft,
            5 => NoteCutDir::UpRight,
            6 => NoteCutDir::DownLeft,
            7 => NoteCutDir::DownRight,
            _ => NoteCutDir::Any,
        })
    }

    fn visit_i64<E: de_Error>(self, v: i64) -> result_Result<Self::Value, E> {
        self.visit_u64(u64::try_from(v).unwrap_or(u64::MAX))
    }

    fn visit_f64<E: de_Error>(self, v: f64) -> result_Result<Self::Value, E> {
        if v.is_finite() && v >= 0.0 && v.fract() == 0.0 {
            self.visit_u64(v as u64)
        } else {
            Ok(NoteCutDir::Any)
        }
    }
}

// Events (lights). They are parsed leniently, invalid events are skipped, so
// a broken lightshow doesn't prevent playing a map.

fn json_f32(value: &Value, key: &str) -> Option<f32> {
    value.get(key)?.as_f64().map(|v| v as f32)
}

fn json_bool(value: &Value, key: &str) -> Option<bool> {
    match value.get(key)? {
        Value::Bool(v) => Some(*v),
        v => v.as_f64().map(|v| v != 0.0),
    }
}

// True if the version string (e.g. "2.0.0") is lower than major.minor. An empty or invalid
// version counts as very old.
fn version_before(version: &str, major: u32, minor: u32) -> bool {
    let mut parts = version.trim().split('.').map(|part| part.trim().parse::<u32>().ok());
    match (parts.next().flatten(), parts.next().flatten().or(Some(0))) {
        (Some(v_major), Some(v_minor)) => (v_major, v_minor) < (major, minor),
        _ => true,
    }
}

fn json_array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(|v| v.as_array()).map(|v| v.as_slice()).unwrap_or(&[])
}

// BPM changes of v2 beatmaps: events with type 100, the BPM is the float value (Beat Saber:
// BpmTimeProcessor). Before v2.5.0 (Beat Saber: ConvertBeatmapSaveDataPreV2_5_0Inline), type 10
// is a BPM change too and a value other than 0 is the BPM. Returns (beat, bpm).
fn parse_bpm_events_v2(raw_events: &[Value], pre_v2_5: bool) -> Vec<(f32, f32)> {
    raw_events.iter().filter_map(|raw_event| {
        let event_type = json_f32(raw_event, "_type")? as i32;
        if !(event_type == 100 || pre_v2_5 && event_type == 10) {
            return None;
        }

        let value = json_f32(raw_event, "_value").unwrap_or(0.0) as i32;
        let bpm = if pre_v2_5 && value != 0 { value as f32 } else { json_f32(raw_event, "_floatValue")? };

        Some((json_f32(raw_event, "_time").unwrap_or(0.0), bpm))
    }).collect()
}

// Chains and arcs are parsed leniently like the events: Beat Saber omits fields with default
// values (0), invalid entries are skipped.

fn json_i32_or_0(value: &Value, key: &str) -> i32 {
    value.get(key).and_then(|v| v.as_f64()).filter(|v| v.is_finite()).map_or(0, |v| v as i32)
}

fn json_f32_or(value: &Value, key: &str, default: f32) -> f32 {
    json_f32(value, key).filter(|v| v.is_finite()).unwrap_or(default)
}

fn parse_cut_dir(raw: i32) -> Option<NoteCutDir> {
    match raw {
        0 => Some(NoteCutDir::Up),
        1 => Some(NoteCutDir::Down),
        2 => Some(NoteCutDir::Left),
        3 => Some(NoteCutDir::Right),
        4 => Some(NoteCutDir::UpLeft),
        5 => Some(NoteCutDir::UpRight),
        6 => Some(NoteCutDir::DownLeft),
        7 => Some(NoteCutDir::DownRight),
        8 => Some(NoteCutDir::Any),
        _ => Some(NoteCutDir::Any), // Like the color notes.
    }
}

fn parse_mid_anchor(raw: i32) -> SliderMidAnchor {
    match raw {
        1 => SliderMidAnchor::Clockwise,
        2 => SliderMidAnchor::CounterClockwise,
        _ => SliderMidAnchor::Straight,
    }
}

fn parse_tail_pos(raw_x: i32, raw_y: i32) -> Option<(f32, f32)> {
    Some(convert_pos(raw_x, raw_y)) // Outside of the grid like the color notes.
}

// Angle offset of an arc end: the one of the note at the position, of any color, 0 for notes
// without direction (Beat Saber: NoteData.GetCutDirectionAngleOffsetForSlider, the maps have none for
// the arcs).
fn find_angle_offset(notes: &[Note], bpm_pos: f32, x: f32, y: f32) -> f32 {
    notes.iter()
        .rfind(|note| (note.bpm_pos - bpm_pos).abs() < 1.0e-3 && note.x == x && note.y == y)
        .map_or(0.0, |note| if note.cut_dir == NoteCutDir::Any { 0.0 } else { note.angle_offset })
}

const MAX_CHAIN_SLICES: i32 = 256;

// Map version 3: burstSliders (b, x, y, c, d, tb, tx, ty, sc, s).
fn parse_v3_chains(raw_chains: &[Value]) -> Vec<Chain> {
    raw_chains.iter().filter(|raw| raw.is_object()).filter_map(|raw| {
        let bpm_pos = json_f32_or(raw, "b", 0.0);
        let tail_bpm_pos = json_f32_or(raw, "tb", 0.0);
        let (x, y, note_type) = parse_note(json_i32_or_0(raw, "x"), json_i32_or_0(raw, "y"), json_i32_or_0(raw, "c")).ok()?;
        let cut_dir = parse_cut_dir(json_i32_or_0(raw, "d"))?;
        let (tail_x, tail_y) = parse_tail_pos(json_i32_or_0(raw, "tx"), json_i32_or_0(raw, "ty"))?;

        (tail_bpm_pos >= bpm_pos).then(|| Chain {
            bpm_pos,
            x,
            y,
            note_type,
            cut_dir,
            tail_bpm_pos,
            tail_x,
            tail_y,
            slice_count: json_i32_or_0(raw, "sc").clamp(0, MAX_CHAIN_SLICES) as u32,
            squish: json_f32_or(raw, "s", 1.0),
        })
    }).collect()
}

// Map version 3: sliders (b, c, x, y, d, mu, tb, tx, ty, tc, tmu, m).
// Map version 2.6: arcs ("_sliders"), same fields as in v3 with other names.
fn parse_v2_sliders(raw_sliders: &[Value], notes: &[Note]) -> Vec<Slider> {
    const KEYS: [(&str, &str); 12] = [
        ("_colorType", "c"), ("_headTime", "b"), ("_headLineIndex", "x"), ("_headLineLayer", "y"),
        ("_headControlPointLengthMultiplier", "mu"), ("_headCutDirection", "d"), ("_tailTime", "tb"),
        ("_tailLineIndex", "tx"), ("_tailLineLayer", "ty"), ("_tailControlPointLengthMultiplier", "tmu"),
        ("_tailCutDirection", "tc"), ("_sliderMidAnchorMode", "m"),
    ];

    let converted: Vec<Value> = raw_sliders.iter().filter_map(|raw| {
        let raw = raw.as_object()?;
        Some(Value::Object(KEYS.iter().filter_map(|(v2, v3)| Some((v3.to_string(), raw.get(*v2)?.clone()))).collect()))
    }).collect();

    parse_v3_sliders(&converted, notes)
}

fn parse_v3_sliders(raw_sliders: &[Value], notes: &[Note]) -> Vec<Slider> {
    raw_sliders.iter().filter(|raw| raw.is_object()).filter_map(|raw| {
        let bpm_pos = json_f32_or(raw, "b", 0.0);
        let tail_bpm_pos = json_f32_or(raw, "tb", 0.0);
        let (x, y, note_type) = parse_note(json_i32_or_0(raw, "x"), json_i32_or_0(raw, "y"), json_i32_or_0(raw, "c")).ok()?;
        let cut_dir = parse_cut_dir(json_i32_or_0(raw, "d"))?;
        let (tail_x, tail_y) = parse_tail_pos(json_i32_or_0(raw, "tx"), json_i32_or_0(raw, "ty"))?;
        let tail_cut_dir = parse_cut_dir(json_i32_or_0(raw, "tc"))?;

        (tail_bpm_pos >= bpm_pos).then(|| Slider {
            bpm_pos,
            x,
            y,
            note_type,
            cut_dir,
            angle_offset: find_angle_offset(notes, bpm_pos, x, y),
            mult: json_f32_or(raw, "mu", 0.0),
            tail_bpm_pos,
            tail_x,
            tail_y,
            tail_cut_dir,
            tail_angle_offset: find_angle_offset(notes, tail_bpm_pos, tail_x, tail_y),
            tail_mult: json_f32_or(raw, "tmu", 0.0),
            mid_anchor: parse_mid_anchor(json_i32_or_0(raw, "m")),
        })
    }).collect()
}

// Map version 4: chains (hb, tb, i: index of the head in colorNotesData, ci: index in
// chainsData) and chainsData (tx, ty, c: slice count, s: squish).
fn parse_v4_chains(raw_chains: &[Value], raw_chain_datas: &[Value], note_datas: &[Lenient<Beatmap_V4_NoteData>]) -> Vec<Chain> {
    let null = Value::Null; // Missing data: default values.

    raw_chains.iter().filter(|raw| raw.is_object()).filter_map(|raw| {
        let bpm_pos = json_f32_or(raw, "hb", 0.0);
        let tail_bpm_pos = json_f32_or(raw, "tb", 0.0);
        let head = v4_data(note_datas, u32::try_from(json_i32_or_0(raw, "i")).ok()?)?;
        let data = usize::try_from(json_i32_or_0(raw, "ci")).ok().and_then(|index| raw_chain_datas.get(index)).unwrap_or(&null);

        let (x, y, note_type) = parse_note(head.x, head.y, head.note_type).ok()?;
        let (tail_x, tail_y) = parse_tail_pos(json_i32_or_0(data, "tx"), json_i32_or_0(data, "ty"))?;

        (tail_bpm_pos >= bpm_pos).then(|| Chain {
            bpm_pos,
            x,
            y,
            note_type,
            cut_dir: head.cut_dir,
            tail_bpm_pos,
            tail_x,
            tail_y,
            slice_count: json_i32_or_0(data, "c").clamp(0, MAX_CHAIN_SLICES) as u32,
            squish: json_f32_or(data, "s", 1.0),
        })
    }).collect()
}

// Map version 4: arcs (hb, tb, hi/ti: index of the head/tail in colorNotesData, ai: index in
// arcsData) and arcsData (m, tm: control point multipliers, a: mid anchor mode).
fn parse_v4_sliders(raw_sliders: &[Value], raw_slider_datas: &[Value], note_datas: &[Lenient<Beatmap_V4_NoteData>], notes: &[Note]) -> Vec<Slider> {
    let null = Value::Null; // Missing data: default values.

    raw_sliders.iter().filter(|raw| raw.is_object()).filter_map(|raw| {
        let bpm_pos = json_f32_or(raw, "hb", 0.0);
        let tail_bpm_pos = json_f32_or(raw, "tb", 0.0);
        let head = v4_data(note_datas, u32::try_from(json_i32_or_0(raw, "hi")).ok()?)?;
        let tail = v4_data(note_datas, u32::try_from(json_i32_or_0(raw, "ti")).ok()?)?;
        let data = usize::try_from(json_i32_or_0(raw, "ai")).ok().and_then(|index| raw_slider_datas.get(index)).unwrap_or(&null);

        let (x, y, note_type) = parse_note(head.x, head.y, head.note_type).ok()?;
        let (tail_x, tail_y) = parse_tail_pos(tail.x, tail.y)?;

        (tail_bpm_pos >= bpm_pos).then(|| Slider {
            bpm_pos,
            x,
            y,
            note_type,
            cut_dir: head.cut_dir,
            angle_offset: find_angle_offset(notes, bpm_pos, x, y),
            mult: json_f32_or(data, "m", 0.0),
            tail_bpm_pos,
            tail_x,
            tail_y,
            tail_cut_dir: tail.cut_dir,
            tail_angle_offset: find_angle_offset(notes, tail_bpm_pos, tail_x, tail_y),
            tail_mult: json_f32_or(data, "tm", 0.0),
            mid_anchor: parse_mid_anchor(json_i32_or_0(data, "a")),
        })
    }).collect()
}

// Light events with event type 5 are color boost events.
fn parse_events(raw_events: &[Value], keys: (&str, &str, &str, &str)) -> (Vec<LightEvent>, Vec<BoostEvent>) {
    let (time_key, type_key, value_key, float_key) = keys;

    let mut events = Vec::new();
    let mut boost_events = Vec::new();

    for raw_event in raw_events {
        let (Some(bpm_pos), Some(event_type)) = (json_f32(raw_event, time_key), json_f32(raw_event, type_key)) else {
            continue;
        };

        let event_type = event_type as i32;
        let value = json_f32(raw_event, value_key).unwrap_or(0.0) as i32;

        if event_type == 5 {
            boost_events.push(BoostEvent {
                bpm_pos,
                on: value == 1,
            });
        } else {
            events.push(LightEvent {
                bpm_pos,
                event_type,
                value,
                float_value: json_f32(raw_event, float_key).unwrap_or(1.0),
            });
        }
    }

    events.sort_by(|event1, event2| event1.bpm_pos.total_cmp(&event2.bpm_pos));
    boost_events.sort_by(|event1, event2| event1.bpm_pos.total_cmp(&event2.bpm_pos));

    (events, boost_events)
}

fn parse_boost_events(raw_events: &[Value], time_key: &str, on_key: &str) -> Vec<BoostEvent> {
    raw_events.iter().filter_map(|raw_event| {
        Some(BoostEvent {
            bpm_pos: json_f32(raw_event, time_key)?,
            on: json_bool(raw_event, on_key).unwrap_or(false),
        })
    }).collect()
}

// Reads a beatmap/lightshow/audio data file. Beat Saber stores some beatmaps of its own levels
// gzip compressed (e.g. the Legacy characteristic), these are decompressed.
fn read_dat(asset_mgr: &AssetManagerRc, filename: &str) -> Result<String> {
    let mut buf = Vec::new();
    asset_mgr.open(&format!("/{}", filename))?.read()?.read_to_end(&mut buf).map_err(|_| AssetError::Decode)?;

    if buf.starts_with(&[0x1f, 0x8b]) {
        let mut decoded = Vec::new();
        flate2::read::GzDecoder::new(buf.as_slice()).read_to_end(&mut decoded).map_err(|_| AssetError::Decode)?;
        buf = decoded;
    }

    Ok(String::from_utf8(buf).map_err(|_| AssetError::Decode)?)
}

// Beatmap v4 lightshow file.
fn load_lightshow_v4(asset_mgr: AssetManagerRc, filename: &str) -> Result<(Vec<LightEvent>, Vec<BoostEvent>, Vec<EventBoxGroup>, Vec<String>, Vec<Waypoint>)> {
    let buf = read_dat(&asset_mgr, filename)?;
    let value = parse_json(&buf)?;

    let mut events = Vec::new();
    let mut boost_events = Vec::new();

    let datas = json_array(&value, "basicEventsData");

    for raw_event in json_array(&value, "basicEvents") {
        let bpm_pos = json_f32(raw_event, "b").unwrap_or(0.0); // Beat Saber omits default values.

        let Some(data) = datas.get(json_f32(raw_event, "i").unwrap_or(0.0) as usize) else {
            continue;
        };

        let event_type = json_f32(data, "t").unwrap_or(0.0) as i32;
        let event_value = json_f32(data, "i").unwrap_or(0.0) as i32;

        if event_type == 5 {
            boost_events.push(BoostEvent {
                bpm_pos,
                on: event_value == 1,
            });
        } else {
            events.push(LightEvent {
                bpm_pos,
                event_type,
                value: event_value,
                float_value: json_f32(data, "f").unwrap_or(1.0),
            });
        }
    }

    let boost_datas = json_array(&value, "colorBoostEventsData");

    for raw_event in json_array(&value, "colorBoostEvents") {
        let bpm_pos = json_f32(raw_event, "b").unwrap_or(0.0);

        if let Some(data) = boost_datas.get(json_f32(raw_event, "i").unwrap_or(0.0) as usize) {
            boost_events.push(BoostEvent {
                bpm_pos,
                on: json_bool(data, "b").unwrap_or(false),
            });
        }
    }

    events.sort_by(|event1, event2| event1.bpm_pos.total_cmp(&event2.bpm_pos));
    boost_events.sort_by(|event1, event2| event1.bpm_pos.total_cmp(&event2.bpm_pos));

    let keywords = value.get("basicEventTypesWithKeywords").map_or(Vec::new(), |keywords| parse_keywords(keywords, "d", "k"));
    Ok((events, boost_events, crate::lightbox::parse_v4(&value), keywords, parse_waypoints_v4(&value)))
}

// waypoints: {b: beat, i: index into waypointsData}, waypointsData: {x, y, o}.
fn parse_waypoints_v4(value: &Value) -> Vec<Waypoint> {
    let datas = json_array(value, "waypointsData");
    let mut waypoints: Vec<Waypoint> = json_array(value, "waypoints").iter().filter_map(|raw| {
        let data = datas.get(json_f32(raw, "i").unwrap_or(0.0) as usize)?;
        Some(Waypoint {
            bpm_pos: json_f32(raw, "b").unwrap_or(0.0), // Beat Saber omits default values.
            x: json_f32(data, "x").unwrap_or(0.0),
            y: json_f32(data, "y").unwrap_or(0.0),
            offset_dir: json_f32(data, "o").unwrap_or(0.0) as i32,
        })
    }).collect();
    waypoints.sort_by(|a, b| a.bpm_pos.total_cmp(&b.bpm_pos));
    waypoints
}

fn get_version(top_value: &Value) -> Result<&str> {
    if let Value::Object(top) = top_value {
        for key in ["_version", "version"] {
            if let Some(version_value) = top.get(key) {
                if let Value::String(version) = version_value {
                    return Ok(version);
                } else {
                    return Err(Error::Build("Version should be a string".to_string()));
                }
            }
        }

        Err(Error::Build("Version not found".to_string()))
    } else {
        Err(Error::Build("Object expected at top-level".to_string()))
    }
}

// Major version of a version string (e.g. 3 for "3.3.0").
fn version_major(version: &str) -> Option<u32> {
    version.split('.').next()?.trim().parse().ok()
}

// Map files can start with a UTF-8 byte order mark, which Beat Saber ignores.
fn parse_json(buf: &str) -> result_Result<Value, json_Error> {
    serde_json::from_str(buf.strip_prefix('\u{feff}').unwrap_or(buf))
}

// Element of an array of a map file, which is skipped if it can't be parsed (None), so a single
// broken element doesn't prevent loading the map.
struct Lenient<T>(Option<T>);

impl<T> Default for Lenient<T> {
    fn default() -> Self {
        Lenient(None)
    }
}

impl<'de, T: DeserializeOwned> Deserialize<'de> for Lenient<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> result_Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        Ok(Lenient(serde_json::from_value(value).ok()))
    }
}

fn lenient_vec<T>(elements: Vec<Lenient<T>>) -> impl Iterator<Item = T> {
    elements.into_iter().filter_map(|element| element.0)
}

// Integer field, which is sometimes written as float (e.g. 1.0) by map editors.
fn de_int<'de, D: Deserializer<'de>>(deserializer: D) -> result_Result<i32, D::Error> {
    let value = Value::deserialize(deserializer)?;
    value.as_f64().filter(|v| v.is_finite()).map(|v| v.round() as i32).ok_or_else(|| D::Error::custom("number expected"))
}

fn de_int_opt<'de, D: Deserializer<'de>>(deserializer: D) -> result_Result<Option<i32>, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(value.as_f64().filter(|v| v.is_finite()).map(|v| v.round() as i32))
}

// Positions outside the 4x3 grid are valid (Beat Saber: the positions of the lines and layers are
// linear, see BeatmapObjectSpawnMovementData), e.g. walls above the grid (layer 3, 4).

fn parse_note(raw_x: i32, raw_y: i32, raw_note_type: i32) -> Result<(f32, f32, NoteType)> {
    let note_type = match raw_note_type {
        0 => NoteType::Left,
        1 => NoteType::Right,
        _ => return Err(Error::Build("Note type is invalid".to_string())),
    };

    let (x, y) = convert_pos(raw_x, raw_y);

    Ok((x, y, note_type))
}

fn parse_obstacle(raw_x: i32, raw_y: i32, raw_width: i32, raw_height: i32) -> Result<(f32, f32, f32, f32)> {
    // Wallmaps usually have width = 0, so skip these check for now. TODO
    //if !(raw_width > 0 && raw_height > 0) {
    //    return Err(Error::Build("Either obstacle width or height invalid".to_string()));
    //}
    //
    //if !((0..=4).contains(&(raw_x + raw_width)) && (0..=5).contains(&(raw_y + raw_height))) {
    //    return Err(Error::Build("Obstacle dimensions are invalid".to_string()));
    //}

    let (x, y) = convert_pos(raw_x, raw_y);

    Ok((x, y, raw_width as f32, raw_height as f32))
}

fn parse_bomb(raw_x: i32, raw_y: i32) -> Result<(f32, f32)> {
    let (x, y) = convert_pos(raw_x, raw_y);

    Ok((x, y))
}

fn convert_pos(raw_x: i32, raw_y: i32) -> (f32, f32) {
    // Convert raw_x, raw_y to grid coordinate system:
    //
    //               y
    //               ^
    //               |
    //               1
    //               |        
    //         +--+  |  +--+     +--+
    //         |  |  |  |  |     |  |  
    //         +--+  |  +--+     +--+
    //               |         
    // <-- -1 ------ 0 ------ 1 -------> x
    //
    // x, y: left-bottom coordinate
    // width, height: number of grids taken

    (raw_x as f32 - 2.0, raw_y as f32)
}

fn convert_duration(raw_bpm_pos: f32, raw_duration: f32) -> (f32, f32, bool) {
    let mut bpm_pos = raw_bpm_pos;
    let mut duration = raw_duration;
    let mut fast = false;

    if duration < 0.0 {
        bpm_pos += duration;
        duration = -duration;
        fast = true;
    }

    (bpm_pos, duration, fast)
}

// TODO: replace parse_noodle_* methods with custom deserializer?

fn parse_noodle_color(values_opt: Option<&[f32]>) -> Result<Option<Color>> {
    // TODO: alpha is discarded at the moment

    match values_opt {
        Some(values) => {
            if values.len() < 3 {
                return Ok(None); // Modded data (not used by vanilla Beat Saber): ignored if malformed.
            }

            Ok(Some(Color::from_srgb_float(values[0], values[1], values[2])))
        },
        None => Ok(None),
    }
}

fn parse_noodle_scale(values_opt: Option<&[f32]>) -> Result<Option<(f32, f32, Option<f32>)>> {
    match values_opt {
        Some(values) => {
            if values.len() < 2 {
                return Ok(None); // Modded data (not used by vanilla Beat Saber): ignored if malformed.
            }

            Ok(Some((values[0], values[1], values.get(2).copied())))
        },
        None => Ok(None),
    }
}

fn parse_noodle_rot(values_opt: Option<&[f32]>) -> Result<Option<Quaternion<f32>>> {
    match values_opt {
        Some(values) => {
            if values.len() < 3 {
                return Ok(None); // Modded data (not used by vanilla Beat Saber): ignored if malformed.
            }

            // Implementation notes:
            // - Noodle is using Quaternion.Euler to do rotation (see https://github.com/Aeroluna/NoodleExtensions/blob/53a21b669fb40d93930561f07737545e68636d79/NoodleExtensions/NoodleObjectData.cs#L88).
            // - Unity (left-handed) coordinate system is mapped to our (right-handed) coordinate system.
            // - From Unity manual: "Euler angle rotations perform three separate rotations around the three axes. Unity
            //   performs these rotations sequentially around the z-axis first, followed by the x-axis, and finally the y-axis.
            //   This method is called extrinsic rotation; the original coordinate system doesn't change while the rotations occur."
            //   (see https://docs.unity3d.com/6000.7/Documentation/Manual/class-Quaternion.html).

            let rot = Quaternion::from_angle_z(Deg(-values[1])) * Quaternion::from_angle_x(Deg(-values[0])) * Quaternion::from_angle_y(Deg(-values[2]));
            Ok(Some(rot))
        },
        None => Ok(None),
    }
}

fn parse_noodle_pos(values_opt: Option<&[f32]>) -> Result<Option<(f32, f32)>> {
    match values_opt {
        Some(values) => {
            if values.len() < 2 {
                return Ok(None); // Modded data (not used by vanilla Beat Saber): ignored if malformed.
            }

            Ok(Some((values[0], values[1])))
        },
        None => Ok(None),
    }
}

#[cfg(test)]
mod keyword_tests {
    use super::parse_keywords;
    use serde_json::json;

    #[test]
    fn keywords() {
        let v3 = json!({"d": [{"k": "Abra-abracadabra", "e": [40]}, {"k": "B", "e": []}, {"k": "B", "e": [1]}]});
        assert_eq!(parse_keywords(&v3, "d", "k"), vec!["Abra-abracadabra".to_string(), "B".to_string()]);
        let v2 = json!({"_keywords": [{"_keyword": "X", "_specialEvents": [40]}]});
        assert_eq!(parse_keywords(&v2, "_keywords", "_keyword"), vec!["X".to_string()]);
        assert!(parse_keywords(&serde_json::Value::Null, "d", "k").is_empty());
    }
}

#[cfg(test)]
mod rotation_event_tests {
    use super::*;

    #[test]
    fn v2_rotation_events_like_beat_saber() {
        let raw: Vec<Value> = serde_json::from_str(r#"[
            {"_time": 4.0, "_type": 15, "_value": 7},
            {"_time": 2.0, "_type": 14, "_value": 0},
            {"_time": 3.0, "_type": 14, "_value": 9},
            {"_time": 1.0, "_type": 1, "_value": 3}
        ]"#).unwrap();
        let events = parse_v2_rotation_events(&raw);
        assert_eq!(events, vec![
            RotationEvent { bpm_pos: 2.0, early: true, rotation: -60.0 },
            RotationEvent { bpm_pos: 3.0, early: true, rotation: 0.0 }, // Out of the table.
            RotationEvent { bpm_pos: 4.0, early: false, rotation: 60.0 },
        ]);
    }

    #[test]
    fn v3_and_v4_rotation_events() {
        let raw: Vec<Value> = serde_json::from_str(r#"[{"b": 8.0, "e": 1, "r": 15.0}, {"b": 2.0, "e": 0, "r": -30.0}]"#).unwrap();
        assert_eq!(parse_v3_rotation_events(&raw), vec![
            RotationEvent { bpm_pos: 2.0, early: true, rotation: -30.0 },
            RotationEvent { bpm_pos: 8.0, early: false, rotation: 15.0 },
        ]);

        let raw: Vec<Value> = serde_json::from_str(r#"[{"b": 1.0, "i": 1}, {"b": 2.0, "i": 5}]"#).unwrap();
        let datas: Vec<Value> = serde_json::from_str(r#"[{"t": 0, "r": 45.0}, {"t": 1, "r": -15.0}]"#).unwrap();
        assert_eq!(parse_v4_rotation_events(&raw, &datas), vec![RotationEvent { bpm_pos: 1.0, early: false, rotation: -15.0 }]);
    }
}

#[cfg(test)]
mod note_rule_tests {
    use super::*;

    #[test]
    fn min_relative_njs_until_the_last_object() {
        let timeline = NjsTimeline { events: Box::from([(10.0, -2.0, 0), (20.0, -8.0, 1), (30.0, -9.0, 0)]) };
        // After all events, in the eased change (half way from -2 to -8), before the first event.
        assert_eq!(timeline.min_relative(40.0), -9.0);
        assert!((timeline.min_relative(15.0) - -5.0).abs() < 1.0e-5);
        assert_eq!(timeline.min_relative(5.0), 0.0);
    }

    // BeatmapDataObstaclesMergingTransform: 120 BPM, one beat = 0.5 s, a gap of 1 beat is too long.
    #[test]
    fn obstacles_merged_like_beat_saber() {
        let wall = |beat: f32, x: f32, width: f32, beats: f32| Obstacle::new(beat, x, 0.0, width, 5.0, ObstacleDepth::Duration(beats), false, None, None, None, None);
        let merge = |obstacles: Vec<Obstacle>, notes: Vec<Note>, bombs: Vec<Bomb>| {
            let beatmap = Beatmap::new(notes, obstacles, bombs).with_merged_obstacles(&|beat| Some(beat * 0.5));
            beatmap.obstacles.iter().map(|obstacle| match obstacle.depth {
                ObstacleDepth::Duration(beats) => (obstacle.bpm_pos, beats),
                ObstacleDepth::Scale(_) => unreachable!(),
            }).collect::<Vec<_>>()
        };

        // A row of three walls is one, the wall after a gap of 0.5 s is a new one.
        assert_eq!(merge(vec![wall(0.0, 1.0, 1.0, 1.0), wall(1.5, 1.0, 1.0, 1.0), wall(3.0, 1.0, 1.0, 0.5), wall(4.5, 1.0, 1.0, 1.0)], Vec::new(), Vec::new()), [(0.0, 3.5), (4.5, 1.0)]);
        // Other lane or width.
        assert_eq!(merge(vec![wall(0.0, 0.0, 1.0, 1.0), wall(1.0, 1.0, 1.0, 1.0), wall(1.0, 0.0, 2.0, 1.0)], Vec::new(), Vec::new()).len(), 3);
        // A bomb in the lane between them, a note in another lane.
        assert_eq!(merge(vec![wall(0.0, 0.0, 1.0, 1.0), wall(2.0, 0.0, 1.0, 1.0)], Vec::new(), vec![Bomb::new(1.5, 0.0, 0.0)]).len(), 2);
        let note = Note::new(1.5, 1.0, 0.0, NoteType::Left, NoteCutDir::Up, None, None, None);
        assert_eq!(merge(vec![wall(0.0, 0.0, 1.0, 1.0), wall(1.5, 0.0, 1.0, 1.0)], vec![note], Vec::new()), [(0.0, 2.5)]);
    }

    #[test]
    fn beat_duration_of_the_last_bpm_change() {
        let bpm_info = BPMInfo { timing: BPMTiming::Mapped(BPMMap::from_bpm_events(120.0, &[(8.0, 60.0)])), song_time_offset: 0.0 };
        assert!((bpm_info.one_beat_duration(7.5) - 0.5).abs() < 1.0e-6);
        assert!((bpm_info.one_beat_duration(8.0) - 1.0).abs() < 1.0e-6);
        assert!((bpm_info.one_beat_duration(100.0) - 1.0).abs() < 1.0e-6);
    }

    #[test]
    fn arc_angle_offset_of_the_note() {
        let note = |cut_dir: NoteCutDir| Note::new(4.0, 0.0, 1.0, NoteType::Left, cut_dir, None, None, None).with_angle_offset(20.0);
        assert_eq!(find_angle_offset(&[note(NoteCutDir::Up)], 4.0, 0.0, 1.0), 20.0);
        assert_eq!(find_angle_offset(&[note(NoteCutDir::Any)], 4.0, 0.0, 1.0), 0.0);
        assert_eq!(find_angle_offset(&[note(NoteCutDir::Up)], 5.0, 0.0, 1.0), 0.0);
    }
}

#[cfg(test)]
mod waypoint_tests {
    use super::*;

    #[test]
    fn waypoints_of_a_lightshow() {
        let value = serde_json::json!({
            "waypoints": [{"b": 7.0, "i": 1}, {"b": 2.5}, {"b": 9.0, "i": 7}],
            "waypointsData": [{"x": 1, "o": 2}, {"x": 3, "y": 1, "o": 9}],
        });
        let waypoints = parse_waypoints_v4(&value);
        assert_eq!(waypoints, vec![Waypoint { bpm_pos: 2.5, x: 1.0, y: 0.0, offset_dir: 2 }, Waypoint { bpm_pos: 7.0, x: 3.0, y: 1.0, offset_dir: 9 }]);
        assert_eq!(waypoints[0].mirrored(), Waypoint { bpm_pos: 2.5, x: 2.0, y: 0.0, offset_dir: 3 });
        assert!(parse_waypoints_v4(&serde_json::json!({})).is_empty());
    }
}
