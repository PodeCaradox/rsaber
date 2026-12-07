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
use std::ops::Range;
use std::result::{Result as result_Result};
use std::sync::Arc;

use cgmath::{Deg, Quaternion, Rotation3};
use serde::{Deserialize, Deserializer};
use serde::de::{Error as de_Error, Visitor};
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
    color_schemes: Box<[ColorScheme]>,
    beatmap_infos: Box<[BeatmapInfo]>,
}

impl SongInfo {
    pub fn load(asset_mgr: AssetManagerRc) -> Result<Self> {
        // From https://docs.rs/serde_json/latest/serde_json/fn.from_reader.html :
        // Note that counter to intuition, this function is usually slower than reading a file completely into memory and then applying from_str or from_slice on it.

        let asset_file = asset_mgr.open("/Info.dat")?;
        let buf = asset_file.read_str()?;
        let value: Value = serde_json::from_str(&buf)?;

        match get_version(&value)? {
            "2.0.0" | "2.1.0" => {
                let info: SongInfo_V2 = serde_json::from_value(value)?;
                info.build(asset_mgr)
            },
            "4.0.0" | "4.0.1" => {
                let info: SongInfo_V4 = serde_json::from_value(value)?;
                info.build(asset_mgr)
            },
            version => Err(Error::Build(format!("Unsupported info version: {}", version)))
        }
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

    pub fn get_song_filename(&self) -> &str {
        &self.song_filename
    }

    pub fn get_bpm_info(&self) -> Result<BPMInfo> {
        Ok(match &self.bpm_selector {
            BPMSelector::Fixed(bpm) => BPMInfo::Fixed(*bpm),
            BPMSelector::Mapped(filename) => BPMInfo::Mapped(BPMMap::load(Arc::clone(&self.asset_mgr), filename)?),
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

pub enum BPMInfo {
    Fixed(f32),
    Mapped(BPMMap),
}

impl BPMInfo {
    pub fn get_ts(&self, bpm_pos: f32) -> Option<f32> {
        match self {
            BPMInfo::Fixed(bpm) => {
                Some(60.0 / bpm * bpm_pos)
            },
            BPMInfo::Mapped(bpm_map) => {
                bpm_map.get_ts(bpm_pos)
            },
        }
    }
}

pub struct ColorScheme {
    color_l: Color, // TODO: rename to note_l
    color_r: Color, // TODO: rename to note_r
    obstacle: Color,
    env_colors: EnvColors,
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
        }
    }

    pub fn from_colors(color_l: Color, color_r: Color, obstacle: Color) -> Self {
        Self::new(color_l, color_r, obstacle)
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
            notejump_speed,
            notejump_bpm_offset,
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

        if let Some(lightshow_filename) = &self.lightshow_filename_opt && lightshow_filename != &self.filename && let Ok((events, boost_events, event_box_groups)) = load_lightshow_v4(Arc::clone(&self.asset_mgr), lightshow_filename) {
            return Ok(beatmap.with_events(events, boost_events).with_event_box_groups(event_box_groups));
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
}

#[derive(Deserialize)]
struct SongInfo_V2 {
    #[serde(rename = "_songAuthorName")]
    author: String,
    #[serde(rename = "_songName")]
    title: String,
    #[serde(rename = "_songSubName")]
    sub_title: String,

    #[serde(rename = "_songFilename")]
    song_filename: String,
    #[serde(rename = "_beatsPerMinute")]
    bpm: f32, // TODO: validate > 0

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

            for raw_beatmap_info in raw_beatmap_info_set.beatmap_infos {
                let mut def_color_scheme = ColorScheme::default();
                let mut env_removal_opt = None;
                let mut custom_colors = false;

                if let Some(custom_data) = raw_beatmap_info.custom_data_opt {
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

        Ok(SongInfo::new(asset_mgr, self.author, self.title, self.sub_title, self.song_filename, BPMSelector::Fixed(self.bpm), color_schemes, beatmap_infos))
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
    beatmap_infos: Vec<SongInfo_V2_BeatmapInfo>,
}

#[derive(Deserialize)]
struct SongInfo_V2_BeatmapInfo {
    #[serde(rename = "_difficulty")]
    difficulty: SongDifficulty,
    #[serde(rename = "_beatmapColorSchemeIdx")]
    color_scheme_index_opt: Option<i32>,
    #[serde(rename = "_beatmapFilename")]
    filename: String,
    #[serde(rename = "_noteJumpMovementSpeed")]
    notejump_speed: f32,
    #[serde(rename = "_noteJumpStartBeatOffset")]
    notejump_bpm_offset: f32,
    #[serde(rename = "_environmentNameIdx")]
    environment_name_index_opt: Option<i32>,
    #[serde(rename = "_customData")]
    custom_data_opt: Option<SongInfo_V2_BeatmapInfo_CustomData>,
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
    beatmap_infos: Vec<SongInfo_V4_BeatmapInfo>,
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
                color_schemes.push(color_scheme);
            }
        }

        let mut beatmap_infos = Vec::new();
        for raw_beatmap_info in self.beatmap_infos {
            let mut beatmap_info = BeatmapInfo::new(Arc::clone(&asset_mgr), raw_beatmap_info.characteristic, raw_beatmap_info.difficulty, raw_beatmap_info.color_scheme_index_opt, ColorScheme::default(), raw_beatmap_info.filename, raw_beatmap_info.notejump_speed, raw_beatmap_info.notejump_bpm_offset, Vec::new());

            beatmap_info.environment_name = usize::try_from(raw_beatmap_info.environment_name_index).ok()
                .and_then(|index| self.environment_names.get(index).cloned())
                .unwrap_or_default();
            beatmap_info.lightshow_filename_opt = raw_beatmap_info.lightshow_filename_opt;

            beatmap_infos.push(beatmap_info);
        }

        Ok(SongInfo::new(asset_mgr, self.song.author, self.song.title, self.song.sub_title, self.audio.song_filename, bpm_selector, color_schemes, beatmap_infos))
    }
}

#[derive(Deserialize)]
struct SongInfo_V4_Song {
    author: String,
    title: String,
    #[serde(rename = "subTitle")]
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
}

#[derive(Deserialize)]
struct SongInfo_V4_BeatmapInfo {
    characteristic: String,
    difficulty: SongDifficulty,
    #[serde(rename = "beatmapColorSchemeIdx")]
    color_scheme_index_opt: Option<i32>,
    #[serde(rename = "beatmapDataFilename")]
    filename: String,
    #[serde(rename = "noteJumpMovementSpeed")]
    notejump_speed: f32,
    #[serde(rename = "noteJumpStartBeatOffset")]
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
        let asset_file = asset_mgr.open(&format!("/{}", filename.as_ref()))?;
        let buf = asset_file.read_str()?;
        let value: Value = serde_json::from_str(&buf)?;

        match get_version(&value)? {
            "2.0.0" => {
                let bpmmap: BPMMap_V2 = serde_json::from_value(value)?;
                Ok(bpmmap.build())
            },
            "4.0.0" => {
                let bpmmap: BPMMap_V4 = serde_json::from_value(value)?;
                Ok(bpmmap.build())
            },
            version => Err(Error::Build(format!("Unsupported bpmmap version: {}", version)))
        }
    }

    fn new(mut ranges: Vec<BPMRange>) -> Self {
        ranges.sort_unstable_by(|range1, range2| range1.bpm.start.total_cmp(&range2.bpm.start));

        Self {
            ranges: ranges.into_boxed_slice(),
        }
    }

    fn get_ts(&self, bpm: f32) -> Option<f32> {
        let index = self.ranges.partition_point(|range| range.bpm.start <= bpm); // First index, where range.bpm.start > bpm
        if index == 0 {
            return None;
        }

        let range = &self.ranges[index - 1];
        if bpm >= range.bpm.end {
            return None;
        }

        Some((bpm - range.bpm.start) / (range.bpm.end - range.bpm.start) * (range.ts.end - range.ts.start) + range.ts.start) // Map bpm to timestamp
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
    fn load<S: AsRef<str>>(asset_mgr: AssetManagerRc, filename: S) -> Result<Self> {
        let asset_file = asset_mgr.open(&format!("/{}", filename.as_ref()))?;
        let buf = asset_file.read_str()?;
        let value: Value = serde_json::from_str(&buf)?;

        match get_version(&value)? {
            "2.0.0" | "2.2.0" => {
                let beatmap: Beatmap_V2 = serde_json::from_value(value)?;
                beatmap.build()
            },
            "3.0.0" | "3.2.0" | "3.3.0" => {
                let beatmap: Beatmap_V3 = serde_json::from_value(value)?;
                beatmap.build()
            },
            "4.0.0" | "4.1.0" => {
                let beatmap: Beatmap_V4 = serde_json::from_value(value)?;
                beatmap.build()
            },
            version => Err(Error::Build(format!("Unsupported beatmap version: {}", version)))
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
        }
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
    angle_offset: f32,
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

    // Angle offset of the cut direction (since map version 3, "a").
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
    pub angle_offset: f32, // [deg], see Note::get_angle_offset().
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
    #[serde(rename = "_notes")]
    notes: Vec<Beatmap_V2_Note>,
    #[serde(rename = "_obstacles")]
    obstacles: Vec<Beatmap_V2_Obstacle>,
    #[serde(rename = "_events", default)]
    events: Vec<Value>, // Parsed leniently, see parse_events().
}

impl Beatmap_V2 {
    fn build(self) -> Result<Beatmap> {
        let mut notes = Vec::new();
        let mut obstacles = Vec::new();
        let mut bombs = Vec::new();

        for raw_note in self.notes {
            if raw_note.note_type != 3 {
                let (x, y, note_type) = match parse_note(raw_note.x, raw_note.y, raw_note.note_type) {
                    Ok(r) => r,
                    Err(_) => continue, 
                };

                let mut color_opt = None;
                let mut notejump_speed_opt = None;
                let mut notejump_bpm_offset_opt = None;

                if let Some(custom_data) = raw_note.custom_data_opt {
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

        for raw_obstacle in self.obstacles {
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

            let raw_y = raw_y.ok_or(Error::Build("Obstacle y is missing".to_string()))?;
            let raw_height = raw_height.ok_or(Error::Build("Obstacle height is missing".to_string()))?;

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

            if let Some(custom_data) = raw_obstacle.custom_data_opt {
                match parse_noodle_pos(custom_data.pos_opt.as_deref()) {
                    Ok(pos_opt) => if let Some(pos) = pos_opt {
                        (x, y) = (pos.0, pos.1)
                    },
                    Err(_) => continue,
                }

                match parse_noodle_scale(custom_data.scale_opt.as_deref()) {
                    Ok(scale_opt) => if let Some(scale) = scale_opt {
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

            let obstacle = Obstacle::new(bpm_pos, x, y, width, height, depth, fast, rot_opt, color_opt, notejump_speed_opt, notejump_bpm_offset_opt);
            obstacles.push(obstacle);
        }

        let (events, boost_events) = parse_events(&self.events, ("_time", "_type", "_value", "_floatValue"));

        Ok(Beatmap::new(notes, obstacles, bombs).with_events(events, boost_events))
    }
}

#[derive(Deserialize)]
struct Beatmap_V2_Note { 
    #[serde(rename = "_time")]
    bpm_pos: f32,
    #[serde(rename = "_lineIndex")]
    x: i32,
    #[serde(rename = "_lineLayer")]
    y: i32,
    #[serde(rename = "_type")]
    note_type: i32,
    #[serde(rename = "_cutDirection")]
    cut_dir: NoteCutDir,
    #[serde(rename = "_customData")]
    custom_data_opt: Option<Beatmap_V2_Note_CustomData>,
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

#[derive(Deserialize)]
struct Beatmap_V2_Obstacle { 
    #[serde(rename = "_time")]
    bpm_pos: f32,
    #[serde(rename = "_lineIndex")]
    x: i32,
    #[serde(rename = "_lineLayer")]
    y_opt: Option<i32>,
    #[serde(rename = "_duration")]
    duration: f32,
    #[serde(rename = "_width")]
    width: i32,
    #[serde(rename = "_height")]
    height_opt: Option<i32>,
    #[serde(rename = "_type")]
    obstacle_type_opt: Option<i32>,
    #[serde(rename = "_customData")]
    custom_data_opt: Option<Beatmap_V2_Obstacle_CustomData>,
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
    #[serde(rename = "colorNotes")]
    notes: Vec<Beatmap_V3_Note>,
    #[serde(rename = "obstacles")]
    obstacles: Vec<Beatmap_V3_Obstacle>,
    #[serde(rename = "bombNotes")]
    bombs: Vec<Beatmap_V3_Bomb>,
    #[serde(rename = "burstSliders", default)]
    chains: Vec<Value>, // Parsed leniently, see parse_v3_chains().
    #[serde(rename = "sliders", default)]
    sliders: Vec<Value>, // Parsed leniently, see parse_v3_sliders().
    #[serde(rename = "basicBeatmapEvents", default)]
    events: Vec<Value>, // Parsed leniently, see parse_events().
    #[serde(rename = "colorBoostBeatmapEvents", default)]
    boost_events: Vec<Value>,
}

impl Beatmap_V3 {
    fn build(self) -> Result<Beatmap> {
        let mut notes = Vec::new();
        let mut obstacles = Vec::new();
        let mut bombs = Vec::new();

        for raw_note in self.notes {
            let (x, y, note_type) = match parse_note(raw_note.x, raw_note.y, raw_note.note_type) {
                Ok(r) => r,
                Err(_) => continue, 
            };

            let mut color_opt = None;
            let mut notejump_speed_opt = None;
            let mut notejump_bpm_offset_opt = None;

            if let Some(custom_data) = raw_note.custom_data_opt {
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

        for raw_obstacle in self.obstacles {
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

            if let Some(custom_data) = raw_obstacle.custom_data_opt {
                match parse_noodle_pos(custom_data.pos_opt.as_deref()) {
                    Ok(pos_opt) => if let Some(pos) = pos_opt {
                        (x, y) = (pos.0, pos.1)
                    },
                    Err(_) => continue,
                }

                match parse_noodle_scale(custom_data.scale_opt.as_deref()) {
                    Ok(scale_opt) => if let Some(scale) = scale_opt {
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

            let obstacle = Obstacle::new(bpm_pos, x, y, width, height, depth, fast, rot_opt, color_opt, notejump_speed_opt, notejump_bpm_offset_opt);
            obstacles.push(obstacle);
        }

        for raw_bomb in self.bombs {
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

        let chains = parse_v3_chains(&self.chains, &notes);
        let sliders = parse_v3_sliders(&self.sliders, &notes);

        Ok(Beatmap::new(notes, obstacles, bombs).with_events(events, boost_events).with_chains_and_sliders(chains, sliders))
    }
}

#[derive(Deserialize)]
struct Beatmap_V3_Note { 
    #[serde(rename = "b")]
    bpm_pos: f32,
    x: i32,
    y: i32,
    #[serde(rename = "c")]
    note_type: i32,
    #[serde(rename = "d")]
    cut_dir: NoteCutDir,
    #[serde(rename = "a", default)]
    angle_offset: f32,
    #[serde(rename = "customData")]
    custom_data_opt: Option<Beatmap_V3_Note_CustomData>,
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

#[derive(Deserialize)]
struct Beatmap_V3_Obstacle { 
    #[serde(rename = "b")]
    bpm_pos: f32,
    x: i32,
    y: i32,
    #[serde(rename = "d")]
    duration: f32,
    #[serde(rename = "w")]
    width: i32,
    #[serde(rename = "h")]
    height: i32,
    #[serde(rename = "customData")]
    custom_data_opt: Option<Beatmap_V3_Obstacle_CustomData>,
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

#[derive(Deserialize)]
struct Beatmap_V3_Bomb {
    #[serde(rename = "b")]
    bpm_pos: f32,
    x: i32,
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
    notes: Vec<Beatmap_V4_Note>,
    #[serde(rename = "colorNotesData")]
    note_datas: Vec<Beatmap_V4_NoteData>,
    #[serde(rename = "obstacles")]
    obstacles: Vec<Beatmap_V4_Obstacle>,
    #[serde(rename = "obstaclesData")]
    obstacle_datas: Vec<Beatmap_V4_ObstacleData>,
    #[serde(rename = "bombNotes")]
    bombs: Vec<Beatmap_V4_Bomb>,
    #[serde(rename = "bombNotesData")]
    bomb_datas: Vec<Beatmap_V4_BombData>,
    #[serde(rename = "chains")]
    chains: Vec<Value>, // Parsed leniently, see parse_v4_chains().
    #[serde(rename = "chainsData")]
    chain_datas: Vec<Value>,
    #[serde(rename = "arcs")]
    sliders: Vec<Value>, // Parsed leniently, see parse_v4_sliders().
    #[serde(rename = "arcsData")]
    slider_datas: Vec<Value>,
}

impl Beatmap_V4 {
    fn build(self) -> Result<Beatmap> {
        let mut notes = Vec::new();
        let mut obstacles = Vec::new();
        let mut bombs = Vec::new();

        for raw_note in &self.notes {
            if let Some(raw_note_data) = self.note_datas.get(raw_note.data_index as usize) {
                let (x, y, note_type) = match parse_note(raw_note_data.x, raw_note_data.y, raw_note_data.note_type) {
                    Ok(r) => r,
                    Err(_) => continue,
                };

                let note = Note::new(raw_note.bpm_pos, x, y, note_type, raw_note_data.cut_dir, None, None, None).with_angle_offset(raw_note_data.angle_offset);
                notes.push(note);
            }
        }

        let chains = parse_v4_chains(&self.chains, &self.chain_datas, &self.note_datas);
        let sliders = parse_v4_sliders(&self.sliders, &self.slider_datas, &self.note_datas);

        for raw_obstacle in self.obstacles {
            if let Some(raw_obstacle_data) = self.obstacle_datas.get(raw_obstacle.data_index as usize) { 
                let (x, y, width, height) = match parse_obstacle(raw_obstacle_data.x, raw_obstacle_data.y, raw_obstacle_data.width, raw_obstacle_data.height) {
                    Ok(r) => r,
                    Err(_) => continue, 
                };

                let obstacle = Obstacle::new(raw_obstacle.bpm_pos, x, y, width, height, ObstacleDepth::Duration(raw_obstacle_data.duration), false, None, None, None, None);
                obstacles.push(obstacle);
            }
        }

        for raw_bomb in self.bombs {
            if let Some(raw_bomb_data) = self.bomb_datas.get(raw_bomb.data_index as usize)  { 
                let (x, y) = match parse_bomb(raw_bomb_data.x, raw_bomb_data.y) {
                    Ok(r) => r,
                    Err(_) => continue, 
                };

                let bomb = Bomb::new(raw_bomb.bpm_pos, x, y);
                bombs.push(bomb);
            }
        }

        Ok(Beatmap::new(notes, obstacles, bombs).with_chains_and_sliders(chains, sliders))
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
    x: i32,
    y: i32,
    #[serde(rename = "c")]
    note_type: i32,
    #[serde(rename = "d")]
    cut_dir: NoteCutDir,
    #[serde(rename = "a")]
    angle_offset: f32,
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
    x: i32,
    y: i32,
    #[serde(rename = "d")]
    duration: f32,
    #[serde(rename = "w")]
    width: i32,
    #[serde(rename = "h")]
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
    x: i32,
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

impl<'de> Deserialize<'de> for NoteCutDir {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> result_Result<Self, D::Error> {
        deserializer.deserialize_u64(NoteCutDirVisitor)
    }
}

struct NoteCutDirVisitor;

impl<'de> Visitor<'de> for NoteCutDirVisitor { // TODO: ignore note if NoteCutDir is not parseable?
    type Value = NoteCutDir;

    fn expecting(&self, formatter: &mut Formatter) -> fmt_Result {
        formatter.write_str("valid cut direction")
    }

    fn visit_u64<E: de_Error>(self, v: u64) -> result_Result<Self::Value, E> {
        match v {
            0 => Ok(NoteCutDir::Up),
            1 => Ok(NoteCutDir::Down),
            2 => Ok(NoteCutDir::Left),
            3 => Ok(NoteCutDir::Right),
            4 => Ok(NoteCutDir::UpLeft),
            5 => Ok(NoteCutDir::UpRight),
            6 => Ok(NoteCutDir::DownLeft),
            7 => Ok(NoteCutDir::DownRight),
            8 => Ok(NoteCutDir::Any),
            _ => Err(E::custom("invalid cut direction")),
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

fn json_array<'a>(value: &'a Value, key: &str) -> &'a [Value] {
    value.get(key).and_then(|v| v.as_array()).map(|v| v.as_slice()).unwrap_or(&[])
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
        _ => None,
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
    ((0..=3).contains(&raw_x) && (0..=2).contains(&raw_y)).then(|| convert_pos(raw_x, raw_y))
}

// Angle offset of the color note at the position (map version 3 has none for chains and arcs,
// they are attached to the color notes).
fn find_angle_offset(notes: &[Note], bpm_pos: f32, x: f32, y: f32, note_type: NoteType) -> f32 {
    notes.iter()
        .find(|note| (note.bpm_pos - bpm_pos).abs() < 1.0e-3 && note.x == x && note.y == y && note.note_type == note_type)
        .map_or(0.0, |note| note.angle_offset)
}

const MAX_CHAIN_SLICES: i32 = 256;

// Map version 3: burstSliders (b, x, y, c, d, tb, tx, ty, sc, s).
fn parse_v3_chains(raw_chains: &[Value], notes: &[Note]) -> Vec<Chain> {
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
            angle_offset: find_angle_offset(notes, bpm_pos, x, y, note_type),
            tail_bpm_pos,
            tail_x,
            tail_y,
            slice_count: json_i32_or_0(raw, "sc").clamp(0, MAX_CHAIN_SLICES) as u32,
            squish: json_f32_or(raw, "s", 1.0),
        })
    }).collect()
}

// Map version 3: sliders (b, c, x, y, d, mu, tb, tx, ty, tc, tmu, m).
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
            angle_offset: find_angle_offset(notes, bpm_pos, x, y, note_type),
            mult: json_f32_or(raw, "mu", 0.0),
            tail_bpm_pos,
            tail_x,
            tail_y,
            tail_cut_dir,
            tail_angle_offset: find_angle_offset(notes, tail_bpm_pos, tail_x, tail_y, note_type),
            tail_mult: json_f32_or(raw, "tmu", 0.0),
            mid_anchor: parse_mid_anchor(json_i32_or_0(raw, "m")),
        })
    }).collect()
}

// Map version 4: chains (hb, tb, i: index of the head in colorNotesData, ci: index in
// chainsData) and chainsData (tx, ty, c: slice count, s: squish).
fn parse_v4_chains(raw_chains: &[Value], raw_chain_datas: &[Value], note_datas: &[Beatmap_V4_NoteData]) -> Vec<Chain> {
    let null = Value::Null; // Missing data: default values.

    raw_chains.iter().filter(|raw| raw.is_object()).filter_map(|raw| {
        let bpm_pos = json_f32_or(raw, "hb", 0.0);
        let tail_bpm_pos = json_f32_or(raw, "tb", 0.0);
        let head = note_datas.get(usize::try_from(json_i32_or_0(raw, "i")).ok()?)?;
        let data = usize::try_from(json_i32_or_0(raw, "ci")).ok().and_then(|index| raw_chain_datas.get(index)).unwrap_or(&null);

        let (x, y, note_type) = parse_note(head.x, head.y, head.note_type).ok()?;
        let (tail_x, tail_y) = parse_tail_pos(json_i32_or_0(data, "tx"), json_i32_or_0(data, "ty"))?;

        (tail_bpm_pos >= bpm_pos).then(|| Chain {
            bpm_pos,
            x,
            y,
            note_type,
            cut_dir: head.cut_dir,
            angle_offset: if head.angle_offset.is_finite() { head.angle_offset } else { 0.0 },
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
fn parse_v4_sliders(raw_sliders: &[Value], raw_slider_datas: &[Value], note_datas: &[Beatmap_V4_NoteData]) -> Vec<Slider> {
    let null = Value::Null; // Missing data: default values.

    raw_sliders.iter().filter(|raw| raw.is_object()).filter_map(|raw| {
        let bpm_pos = json_f32_or(raw, "hb", 0.0);
        let tail_bpm_pos = json_f32_or(raw, "tb", 0.0);
        let head = note_datas.get(usize::try_from(json_i32_or_0(raw, "hi")).ok()?)?;
        let tail = note_datas.get(usize::try_from(json_i32_or_0(raw, "ti")).ok()?)?;
        let data = usize::try_from(json_i32_or_0(raw, "ai")).ok().and_then(|index| raw_slider_datas.get(index)).unwrap_or(&null);

        let (x, y, note_type) = parse_note(head.x, head.y, head.note_type).ok()?;
        let (tail_x, tail_y) = parse_tail_pos(tail.x, tail.y)?;
        let finite_or_0 = |v: f32| if v.is_finite() { v } else { 0.0 };

        (tail_bpm_pos >= bpm_pos).then(|| Slider {
            bpm_pos,
            x,
            y,
            note_type,
            cut_dir: head.cut_dir,
            angle_offset: finite_or_0(head.angle_offset),
            mult: json_f32_or(data, "m", 0.0),
            tail_bpm_pos,
            tail_x,
            tail_y,
            tail_cut_dir: tail.cut_dir,
            tail_angle_offset: finite_or_0(tail.angle_offset),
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

// Beatmap v4 lightshow file.
fn load_lightshow_v4(asset_mgr: AssetManagerRc, filename: &str) -> Result<(Vec<LightEvent>, Vec<BoostEvent>, Vec<EventBoxGroup>)> {
    let asset_file = asset_mgr.open(&format!("/{}", filename))?;
    let buf = asset_file.read_str()?;
    let value: Value = serde_json::from_str(&buf)?;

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

    Ok((events, boost_events, crate::lightbox::parse_v4(&value)))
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

fn parse_note(raw_x: i32, raw_y: i32, raw_note_type: i32) -> Result<(f32, f32, NoteType)> {
    if !((0..=3).contains(&raw_x) && (0..=2).contains(&raw_y)) {
        return Err(Error::Build("Either note x or y invalid".to_string()));
    }

    let note_type = match raw_note_type {
        0 => NoteType::Left,
        1 => NoteType::Right,
        _ => return Err(Error::Build("Note type is invalid".to_string())),
    };

    let (x, y) = convert_pos(raw_x, raw_y);

    Ok((x, y, note_type))
}

fn parse_obstacle(raw_x: i32, raw_y: i32, raw_width: i32, raw_height: i32) -> Result<(f32, f32, f32, f32)> {
    if !((0..=3).contains(&raw_x) && (0..=2).contains(&raw_y)) {
        return Err(Error::Build("Either obstacle x or y invalid".to_string()));
    }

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
    if !((0..=3).contains(&raw_x) && (0..=2).contains(&raw_y)) {
        return Err(Error::Build("Either bomb x or y invalid".to_string()));
    }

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
                return Err(Error::Build("Color requires at least 3 (rgb) components".to_string()));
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
                return Err(Error::Build("Scale requires at least 2 (xy) components".to_string()));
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
                return Err(Error::Build("Rotation requires at least 3 (xyz) components".to_string()));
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
                return Err(Error::Build("Position requires at least 2 (xy) components".to_string()));
            }

            Ok(Some((values[0], values[1])))
        },
        None => Ok(None),
    }
}
