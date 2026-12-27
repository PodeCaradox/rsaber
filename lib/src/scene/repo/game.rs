use std::cell::{Cell, RefCell};
use std::io::Read;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Instant;

use cgmath::{Deg, InnerSpace, One, Quaternion, Rad, Rotation3, Vector3};

use crate::animcurve;
use crate::asset::{AssetManagerRc, BytesAssetFile};
use crate::audio::{self, BEAT_ALIGN_OFFSET, BeforeCutVolume, NoteSound, SCHEDULE_AHEAD, VOLUME_FALL, VoiceLevel, hit_pitch, stereo_gains, adaptive_sfx_gain, ogg_vorbis_length, AudioEngineRc, AudioLoudness, AudioLoudnessHandle, AudioSpectrum, AudioSpectrumHandle, SpectrogramData, AudioFile, AudioFileHandle, AudioLowPass, AudioLowPassHandle, AudioPitch, AudioPitchHandle, AudioTimestamp, AudioVolume, AudioVolumeHandle, HitSoundBank, HitSoundsHandle, LOWPASS_MUFFLED, LOWPASS_NORMAL};
use crate::net::NetManager;
use crate::output::OutputDeviceRc;
use crate::render::{RenderGraph, RenderGraphBuilder, RenderNodeInOut};
use crate::render::burnmark::{BurnMarkRenderer, BurnMarkShared};
use crate::render::fade::{TRANSITION_LEVEL_FINISHED, TRANSITION_LEVEL_QUIT, TRANSITION_START_LEVEL};
use crate::render::fog::{FogRenderer, FogShared};
use crate::render::model::*;
use crate::scene::{LevelResults, MenuParam, Scene, SceneFactory, SceneInput, SceneManager, ScenePose, create_floor, create_saber, create_stats_window, load_custom_saber};
use crate::songdef::SongDifficulty;
use crate::songinfo::{ColorScheme, NjsTimeline, Note, NoteCutDir, NoteType, ObstacleDepth, Slider, SliderMidAnchor, SongInfo};
use crate::environment::{CharacterPath, CoverImage, EnvLevel, EnvPalette, EnvRuntime, SongAudio, SongAudioAction};
use super::beatfx::{BeatFx, BeatNote};
use super::cutfx::{CUT_COUNTS_LINK, CUT_COUNTS_NOTE, CutFx};
use super::flyingtext::FlyingTexts;
use super::hud::Hud;
use super::gameplay::{BAD_CUT_VOLUME, BOMB_CUT_VOLUME, BOMB_RADIUS, LINK_CUT_RADIUS, NOTE_CUT_RADIUS, cut_order, CutInfo, CutRect, GOOD_CUT_VOLUME, HapticPreset, Rumble, LINK_BIG_BOX, MISSED_TIME_OFFSET, LINK_SMALL_BOX, NoteMods, SABER_LEN, SFX_GAIN, SaberMovement, ScoreDef, Scoring, ArcIntensity, FixedSmoothV3, check_saber_clash, clash_effect_pos, saber_interaction_point, obstacle_counts_for_head, speed_to_volume};
use super::notemove as nm;
use super::pausefx;
use super::saberfx::SaberFx;
use crate::settings::Settings;
use crate::ui::{PauseWindow, PerfHud, ResumeCircleWindow, UILoop, UIManagerRc};
use crate::ui::slintimpl;
use crate::util::StatsRc;

const GRID_SIZE: f32 = 0.6; // [m]
const OBJ_SIZE: f32 = 0.5; // [m]
const OBSTACLE_FLOOR: f32 = 0.1; // [m]
const OBSTACLE_TOP: f32 = 3.1; // [m], Beat Saber: highest top of the walls
const OBSTACLE_WIDTH_FACTOR: f32 = 0.98; // Beat Saber: ObstacleController.Init (_width * 0.98)

const OUTLINE_WIDTH: f32 = 0.05; // Beat Saber: StretchableObstacle._edgeSize

const OBSTACLE_SCALE_MIN: f32 = 0.025;

const BOMB_COLOR: Color = Color([0.1, 0.1, 0.1]);
const BOMB_PHONG_PARAM: PhongParam = PhongParam::new(0.1, 0.2, 0.3, 64.0);

const G: f32 = 9.81; // [m/s2]

// Beat Saber: NoteDebrisSpawner.
const DEBRIS_FROM_CENTER_SPEED: f32 = 4.0; // [m/s]
const DEBRIS_CUT_DIR_MULTIPLIER: f32 = 0.12;
const DEBRIS_MOVE_SPEED_MULTIPLIER: f32 = 0.5;
const DEBRIS_ROTATION: f32 = 4.0; // [rad/s]
const DEBRIS_UP_DOWN_HEIGHT: f32 = 1.3; // [m] Debris of notes cut below fall down, above fly up.

// Beat Saber: SliderMeshController, SliderIntensityEffect, material SliderCrossedStrips.
const ARC_ANCHOR_OFFSET: f32 = 0.225; // [m] Half of the note size (0.45 * 0.5).
const ARC_MID_ANCHOR_OFFSET: f32 = 0.5; // [m]
const ARC_MID_MOD_Z: f32 = 0.15;
const ARC_MID_MOD_Y: f32 = 0.25;
const ARC_MID_MOD_X: f32 = 0.25;
const ARC_WIDTH: f32 = 0.15; // [m]
// Beat Saber: SliderShaderHelper.SetInitialProperties, fade at an end of the arc [m] (with a note
// there / without), only at ends without a connected arc (_FadeoutMode).
const ARC_FADE_WITH_NOTE: f32 = 0.4;
const ARC_FADE_WITHOUT_NOTE: f32 = 1.0;
// Beat Saber: StandardLevelFailedController, results 2 s after the level failed.
const LEVEL_FAILED_DELAY: f32 = 2.0; // [s]

// Beat Saber: BeatmapObjectManager.DissolveAllObjects (1.4 s) when the level failed: notes,
// bombs, chains, arcs and walls dissolve (CutoutAnimateEffect with the _transitionCurve of the
// prefab) while they move on, then they are gone.
const DISSOLVE_DURATION: f32 = 1.4; // [s]
// _transitionCurve of NormalGameNote, BurstSliderNote/HeadNote and Obstacle.
const DISSOLVE_CURVE_NOTE: [animcurve::Key; 3] = [
    animcurve::Key::new(0.0, 0.0, 2.0804591, 2.0804591),
    animcurve::Key::new(0.1484663, 0.30887806, 1.5871192, 1.5871192),
    animcurve::Key::new(1.0, 1.0, 0.81162018, 0.81162018),
];
// _transitionCurve of BombNote and the arcs (linear).
const DISSOLVE_CURVE_LINEAR: [animcurve::Key; 2] = [
    animcurve::Key::new(0.0, 0.0, 1.0, 1.0),
    animcurve::Key::new(1.0, 1.0, 1.0, 1.0),
];

// Cutout of an object at time t [s] after the level failed (CutoutAnimateEffect: Lerp(0, 1,
// curve(t / duration))).
fn dissolve_cutout(curve: &[animcurve::Key], t: f32) -> f32 {
    animcurve::eval(curve, (t / DISSOLVE_DURATION).clamp(0.0, 1.0)).clamp(0.0, 1.0)
}
const PAUSE_UNIT: f32 = 0.02; // [m] Unit of the pause menu canvas (Beat Saber: scale 0.02).

// Beat Saber: GameSongController.LateUpdate, the level ends 0.2 s before the end of the song.
const SONG_END_OFFSET: f32 = 0.2; // [s]

// Beat Saber: SliderHapticFeedbackInteractionEffect.Update, vibration above this intensity.
const ARC_HAPTIC_MIN_INTENSITY: f32 = 0.2;
const ARC_MAX_SEGMENT_LEN: [f32; 2] = [5.0, 15.0]; // [m] Short and medium arcs (see ARC_SEGMENTS).

// Beat Saber: BurstSliderSpawner.
const LINK_TIME_TO_NEXT: f32 = 0.4; // [s]
const LINK_LAST_TIME_TO_NEXT: f32 = 1.0; // [s]

// Pause menu (like in Beat Saber).
const PAUSE_ACTION_NONE: u8 = 0;
const PAUSE_ACTION_CONTINUE: u8 = 1;
const PAUSE_ACTION_RESTART: u8 = 2;
const PAUSE_ACTION_MENU: u8 = 3;
const POINTER_COLOR: Color = Color([0.55, 0.8, 1.0]);

// Beat Saber PracticeViewController: speed slider 0.5 .. 2 in 31 steps (0.05), the song starts 1 s
// before the selected time, the objects before it are removed (GameplayCoreInstaller,
// PracticeSettings.startInAdvanceAndClearNotes).
pub const PRACTICE_SPEED_MIN: f32 = 0.5;
pub const PRACTICE_SPEED_MAX: f32 = 2.0;
pub const PRACTICE_SPEED_STEP: f32 = 0.05;
pub const PRACTICE_START_IN_ADVANCE: f32 = 1.0; // [s]

// GameplayCoreInstaller: (song start time, filter time of the objects) of a practice start.
pub fn practice_start_times(start: f32) -> (f32, f32) {
    ((start - PRACTICE_START_IN_ADVANCE).max(0.0), start)
}

// Position in the audio, where the song starts (Beat Saber: AudioTimeSyncController.SeekTo): with an
// audio latency the audio starts later, so the song time starts at song_start.
fn audio_start_pos(song_start: f32, audio_latency: f32) -> f32 {
    (song_start + audio_latency).max(0.0)
}

// End of the level (Beat Saber: GameSongController.LateUpdate, AudioTimeSyncController.songEndTime):
// 0.2 s before the end of the audio, that is delayed by the audio latency.
fn song_did_finish(song_time: f32, song_length: f32, audio_latency: f32) -> bool {
    song_time >= song_length - audio_latency - SONG_END_OFFSET
}

pub struct GameParam {
    asset_mgr: AssetManagerRc,
    song_info: SongInfo,
    beatmap_info_index: usize, // TODO: usize or smaller?
    practice: bool, // Started with "ÜBEN" in the level selection (Beat Saber: PracticeSettings).
    practice_start: f32, // [s] Song start of the practice (PracticeSettings.startSongTime).
    practice_speed: f32, // Song speed of the practice (PracticeSettings.songSpeedMul, 0.5 .. 2).
    #[cfg(feature = "test")]
    test: bool,
}

impl GameParam {
    pub fn new(asset_mgr: AssetManagerRc, song_info: SongInfo, beatmap_info_index: usize, #[cfg(feature = "test")] test: bool) -> Self {
        Self {
            asset_mgr,
            song_info,
            beatmap_info_index,
            practice: false,
            practice_start: 0.0,
            practice_speed: 1.0,
            #[cfg(feature = "test")]
            test,
        }
    }

    pub fn with_practice(mut self, practice: bool) -> Self {
        self.practice = practice;
        self
    }

    // Restart: the practice settings stay (no change without practice).
    pub fn with_practice_start_speed(self, practice: bool, start: f32, speed: f32) -> Self {
        if practice { self.with_practice_settings(start, speed) } else { self }
    }

    // Beat Saber PracticeViewController: start time and speed of the practice.
    pub fn with_practice_settings(mut self, start: f32, speed: f32) -> Self {
        self.practice = true;
        self.practice_start = start.max(0.0);
        self.practice_speed = speed.clamp(PRACTICE_SPEED_MIN, PRACTICE_SPEED_MAX);
        self
    }
}

impl SceneFactory for GameParam {
    type Scene = Game;
    type Error = String;

    fn load(self, asset_mgr: AssetManagerRc, output_device: OutputDeviceRc, stats: StatsRc, audio_engine: AudioEngineRc, ui_manager: UIManagerRc, _net_manager: &NetManager) -> Result<Self::Scene, Self::Error> {
        Game::new(self, asset_mgr, output_device, stats, audio_engine, ui_manager)
    }
}

pub struct Game {
    ui_loop: UILoop,
    song_asset_mgr: AssetManagerRc,
    beatmap_info_index: usize,
    no_fail: bool,
    auto_restart: bool, // Beat Saber "Bei Fehlschlag automatisch neu starten".
    song_start: f32, // [s] Position in the audio at the start (practice, audio latency).
    practice_start: f32,
    practice_speed: f32,
    practice: bool,
    pause_window: Rc<Window>,
    pause_window_weak: slintimpl::Weak<PauseWindow>,
    resume_window: Rc<Window>, // Circle of the resume animation (pausefx).
    resume_window_weak: slintimpl::Weak<ResumeCircleWindow>,
    pause_action: Arc<AtomicU8>,
    pointer: Rc<Pointer>,
    laser: Rc<TubeLight>,
    cursor: Rc<TubeLight>,
    jump_def: JumpDef,
    cube_infos: Box<[Rc<CubeInfo>]>,
    obstacle_infos: Box<[Rc<ObstacleInfo>]>,
    bomb_infos: Box<[Rc<BombInfo>]>,
    link_infos: Box<[Rc<LinkInfo>]>,
    arc_infos: Box<[Rc<ArcInfo>]>,
    perf_hud_weak: slintimpl::Weak<PerfHud>,
    song_duration: f32,
    song_length_opt: Option<f32>, // [s] Length of the song (Ogg Vorbis).
    audio_latency: f32, // [s] Beat Saber AudioTimeSyncController._audioLatency (settings, read at the start).
    stats: StatsRc,
    song_title: String, // For the results (like in Beat Saber).
    song_author: String,
    difficulty: SongDifficulty,
    saber_l: Rc<Saber>,
    saber_r: Rc<Saber>,
    rg: RenderGraph,
    audio_info_opt: Option<AudioInfo>,
    inner: RefCell<Inner>,
}

// Jump of the objects like in Beat Saber (VariableMovementDataProvider, beat offset mode): the half
// jump duration in beats is fixed by the NJS and the BPM of the map and the jump offset (4 beats,
// halved while the half jump is longer than 18 m), NJS events of the map change the speed of all
// moving objects, slower ones also the duration.
struct JumpDef {
    njs: f32, // [m/s] NJS of the map
    one_beat: f32, // [s] Beat of the map (its BPM at the start)
    offset: f32, // [beats] Jump offset of the map
    hjd_beats: f32,
    njs_timeline: NjsTimeline,
    spawn_ahead: f32, // [s] Objects are spawned this time before their time (for the slowest NJS).
    // Beat Saber "Sprungdauer (Art)" Statisch (noteJumpValueType JumpDuration): fixed half jump
    // duration [s], the NJS events only change the jump distance (VariableMovementDataProvider).
    fixed_hjd: Option<f32>,
}

impl JumpDef {
    // offset: jump offset of the map plus the one of the player ("Noten-Sprung-Offset"),
    // fixed_hjd: half jump duration with "Sprungdauer (Art)" Statisch
    // (BeatmapObjectSpawnControllerHelpers.GetNoteJumpValues, VariableMovementDataProvider.Init).
    fn new(njs: f32, one_beat: f32, offset: f32, fixed_hjd: Option<f32>, njs_timeline: NjsTimeline, last_object_ts: f32) -> Self {
        let njs = njs.max(0.01);
        let hjd_beats = nm::half_jump_duration_in_beats(njs, one_beat, offset);
        let spawn_ahead = match fixed_hjd {
            Some(hjd) => nm::MOVE_DURATION + hjd,
            None => nm::spawn_ahead_time(one_beat, hjd_beats, njs, njs_timeline.min_relative(last_object_ts)),
        };

        Self {
            njs,
            one_beat,
            offset,
            hjd_beats,
            njs_timeline,
            spawn_ahead,
            fixed_hjd,
        }
    }

    // Jump of the moving objects at the song time.
    fn at(&self, ts: f32) -> nm::JumpValues {
        let njs = if self.njs_timeline.is_empty() { self.njs } else { (self.njs + self.njs_timeline.get(ts)).max(0.01) };
        match self.fixed_hjd {
            Some(hjd) => nm::JumpValues::fixed(njs, hjd),
            None => nm::JumpValues::fixed(njs, nm::variable_half_jump_duration(self.one_beat, self.hjd_beats, njs, self.njs)),
        }
    }

    // Objects with their own NJS or offset (custom data of the map) jump on their own.
    fn custom(&self, njs_opt: Option<f32>, offset_opt: Option<f32>) -> Option<nm::JumpValues> {
        if njs_opt.is_none() && offset_opt.is_none() {
            return None;
        }

        if let Some(hjd) = self.fixed_hjd {
            return Some(nm::JumpValues::fixed(njs_opt.unwrap_or(self.njs), hjd));
        }

        Some(nm::JumpValues::new(njs_opt.unwrap_or(self.njs), 60.0 / self.one_beat, offset_opt.unwrap_or(self.offset)))
    }

    fn spawn_ahead(&self, jv_opt: &Option<nm::JumpValues>) -> f32 {
        jv_opt.map_or(self.spawn_ahead, |jv| jv.spawn_ahead_time())
    }
}

// Point of the Beat Saber space (x right, y up, z forward) in the space of the game.
fn bs_to_game(v: nm::V3) -> Vector3<f32> {
    let v = nm::to_game(v);
    Vector3::new(v[0], v[1], v[2])
}

// Rotation of the Beat Saber space in the space of the game.
fn bs_rot_to_game(q: nm::Quat) -> Quaternion<f32> {
    let q = q.to_game();
    Quaternion::new(q[3], q[0], q[1], q[2])
}

// Beat Saber: NoteCutDirection.
fn cut_dir_index(cut_dir: NoteCutDir) -> u8 {
    match cut_dir {
        NoteCutDir::Up => 0,
        NoteCutDir::Down => 1,
        NoteCutDir::Left => 2,
        NoteCutDir::Right => 3,
        NoteCutDir::UpLeft => 4,
        NoteCutDir::UpRight => 5,
        NoteCutDir::DownLeft => 6,
        NoteCutDir::DownRight => 7,
        NoteCutDir::Any => nm::CUT_ANY,
    }
}

// Line of the grid (0..3) of a map x (rsaber: line - 2).
fn line_of(x: f32) -> f32 {
    x + 2.0
}

// Strength of the cheap bloom (added blurred light of the bloom fog prepass).
const BLOOM_INTENSITY: f32 = 0.5;

struct CubeInfo {
    ts: f32,
    chain_head: bool, // Head of a chain (Beat Saber: BurstSliderHeadNote, its own body mesh).
    grid: (f32, f32), // Line and layer of the note in the map (to find the arcs starting at it).
    ts_spawn: f32,
    spawn: nm::NoteSpawn, // Movement like in Beat Saber (NoteFloorMovement, NoteJump).
    jv_opt: Option<nm::JumpValues>, // Own jump (custom data), otherwise the one of the map.
    note_type: NoteType,
    any: bool,
    reduce_debris: bool,
    sound: NoteSound, // Hit sound (NoteCutSoundEffectManager).
    color: Color,
    score_def: ScoreDef, // Chain heads and notes with arcs score differently.
    visual: NoteVisual,
    cube: Rc<Cube>,
}

// Visual modifier of a note (Beat Saber: NoteVisualModifierType, DisappearingArrowControllerBase).
#[derive(Clone, Copy, PartialEq, Eq)]
enum NoteVisual {
    Normal,
    DisappearingArrow,
    Ghost,
}

impl NoteVisual {
    // Transparency of the arrow at the distance to the player [m] (1 visible, 0 gone). The arrow
    // fades between the max. and min. distance: min(0.8 * jump start distance, 14 m) to
    // min(0.5 * jump start distance, 8 m) for disappearing arrows, 10 m to 4 m for ghost notes
    // (DisappearingArrowControllerBase: CalculateMinMaxDistance, _disappearingNormalStart/End,
    // _disappearingGhostStart/End). Only during the jump (noteDidMoveInJumpPhaseEvent).
    fn arrow_transparency(self, dist: f32, jump_start_dist: f32) -> f32 {
        let (start, end) = match self {
            NoteVisual::Normal => return 1.0,
            NoteVisual::DisappearingArrow => (14.0, 8.0),
            NoteVisual::Ghost => (10.0, 4.0),
        };

        if dist > jump_start_dist {
            return 1.0; // Not jumping yet.
        }

        let max_dist = f32::min(jump_start_dist * 0.8, start);
        let min_dist = f32::min(jump_start_dist * 0.5, end);

        ((dist - min_dist) / (max_dist - min_dist).max(1.0e-3)).clamp(0.0, 1.0)
    }
}

// Beat Saber: ColorNoteVisuals.HandleNoteControllerNoteDidPassJumpThreeQuarters, the arrow and the
// dot are hidden after 3/4 of the jump (when the note flies away behind the player).
fn arrow_hidden(audio_ts: f32, note_ts: f32, half_jump: f32) -> bool {
    audio_ts >= note_ts + half_jump * 0.5
}

// Link of a chain (Beat Saber: burst slider element).
struct LinkInfo {
    ts: f32,
    ts_spawn: f32,
    spawn: nm::NoteSpawn, // Jumps with the head, offset in its plane (BurstSliderSpawner).
    note_type: NoteType,
    time_to_prev: f32, // [s] NoteData.timeToPrevColorNote, elongates the big cut box.
    tail_grid_opt: Option<(f32, f32)>, // Last link: grid position of the tail (for arcs starting there).
    visual: NoteVisual,
    reduce_debris: bool,
    time_to_next: f32, // [s] Lifetime of the debris and the cut effects.
    color: Color,
    link: Rc<ChainLink>,
}

// Arc (Beat Saber: slider).
struct ArcInfo {
    head_ts: f32,
    tail_ts: f32,
    ts_spawn: f32,
    rise: f32, // [m] Rise of the head during the jump without the jump offset (like its note).
    saber_index: usize,
    note_type: NoteType,
    has_head_note: bool,
    head_x: f32, // Line and layer of the head in the map (see CubeInfo.grid).
    head_z: f32,
    color: Color,
    half_jump_duration: f32, // [s] At the head (SliderIntensityEffect.Init: long or short arc)
    tail_rise: f32, // [m] Rise of the tail during the jump without the jump offset
    z_len: f32, // [m] Distance from the head to the tail along the track (_SliderZLength)
    points: [[f32; 3]; 7], // Control points in the space of the arc (x, height, distance from the head).
    two_segments: bool,
    segments_index: u16,
    len: f32, // Length of the path [m]
    fade: [f32; 2], // Fade lengths at the head and the tail [m] (0: none)
    random: f32, // Offset of the noise texture
    squeeze_heights: bool, // Heights squeezed above the track lane (see PackSize::squeeze_arc_heights)
    arc: Rc<ArcRibbon>,
}

struct ObstacleInfo {
    ts_start: f32,
    duration: f32, // [s]
    ts_spawn: f32,
    jv_opt: Option<nm::JumpValues>,
    x: f32,
    z: f32,
    offset_y: f32,
    // Normal walls (no custom geometry, no rotation): bottom without the jump offset and
    // height [m], clamped with the jump offset like Beat Saber (GetObstacleSpawnData).
    clamp_opt: Option<(f32, f32)>,
    scale_x: f32,
    top_layer: bool, // Line layer 2 or higher
    color: Color,
    obstacle: Rc<Obstacle>,
}

struct BombInfo {
    ts: f32,
    ts_spawn: f32,
    spawn: nm::NoteSpawn,
    jv_opt: Option<nm::JumpValues>,
    reduce_debris: bool,
    bomb: Rc<Bomb>,
}

// Player of EnvironmentStartEndSongAudioEffect (one AudioSource, SFX like the hit sounds). The
// clips are Ogg Vorbis or, if Beat Saber stores them as PCM, WAV.
enum EnvSongClip {
    File(AudioFileHandle, AudioVolumeHandle),
    Pcm(crate::audio::PcmClipControl),
}

impl EnvSongClip {
    fn pause(&self) {
        match self {
            Self::File(handle, _) => handle.pause(),
            Self::Pcm(control) => control.pause(),
        }
    }

    fn stop(&self) {
        match self {
            Self::File(handle, _) => handle.pause(),
            Self::Pcm(control) => control.stop(),
        }
    }

    fn resume(&self) {
        match self {
            Self::File(handle, _) => {
                if !handle.at_eof() {
                    handle.play();
                }
            },
            Self::Pcm(control) => control.resume(),
        }
    }
}

struct EnvSongAudio {
    state: SongAudio,
    data: [Vec<Arc<[u8]>>; 3],
    audio_engine: AudioEngineRc,
    lowpass: AudioLowPassHandle,
    playing_opt: Option<EnvSongClip>,
}

impl EnvSongAudio {
    fn new(state: SongAudio, data: [Vec<Arc<[u8]>>; 3], audio_engine: &AudioEngineRc, lowpass: &AudioLowPassHandle) -> Self {
        Self {
            state,
            data,
            audio_engine: Rc::clone(audio_engine),
            lowpass: lowpass.clone(),
            playing_opt: None,
        }
    }

    // PlayEffect: volume, clip, time 0, Play (the playing clip stops); Stop.
    fn apply(&mut self, action: SongAudioAction) {
        if let Some(playing) = self.playing_opt.take() {
            playing.stop();
        }

        if let SongAudioAction::Play { list, clip, volume } = action && let Some(data) = self.data[list].get(clip) {
            let settings = Settings::get();
            let gain = volume * SFX_GAIN * settings.sfx_volume / 0.7 * settings.volume;

            self.playing_opt = if data.starts_with(b"RIFF") {
                crate::audio::PcmClip::from_wav(data).map(|clip| {
                    let (play, control) = crate::audio::PcmClipPlay::with_control(clip, 1.0, gain);
                    self.audio_engine.add(AudioLowPass::new(play, &self.lowpass, 1.0));
                    EnvSongClip::Pcm(control)
                })
            } else {
                let (file_input, file_handle) = AudioFile::new(Box::new(BytesAssetFile::new(Arc::clone(data))));
                let (input, volume_handle) = AudioVolume::new(file_input, gain);
                self.audio_engine.add(AudioLowPass::new(input, &self.lowpass, 1.0));
                file_handle.play();
                Some(EnvSongClip::File(file_handle, volume_handle))
            };
        }
    }

    fn pause(&self) {
        if let Some(playing) = &self.playing_opt {
            playing.pause();
        }
    }

    fn resume(&self) {
        if let Some(playing) = &self.playing_opt {
            playing.resume();
        }
    }
}

struct AudioInfo {
    handle: AudioFileHandle,
    speed: f32, // Song speed modifier: song time = played time * speed.
    ts: AudioTimestamp,
    lowpass: AudioLowPassHandle, // Muffled song while the head is in a wall.
    pitch: AudioPitchHandle, // Beat Saber: AudioSource.pitch (AudioPitchGainEffect when the level failed).
    gain: AudioVolumeHandle, // Beat Saber: AudioSource.volume (AudioPitchGainEffect).
    // Beat Saber "Adaptive SFX": momentary loudness of the song (AdaptiveSfxVolume), the last
    // gain given to the hit sounds.
    loudness_opt: Option<AudioLoudnessHandle>,
    sfx_gain: Cell<f32>,
    // Spectrum of the song for the spectrograms of the environment (BasicSpectrogramData).
    spectrum: AudioSpectrumHandle,
}

struct Inner {
    start: bool,
    level_load: Instant, // Beat Saber: Time.timeSinceLevelLoad (SaberActivityCounter).
    // Spectrograms of the environment (BasicSpectrogramData), the time of the last update.
    spectrogram: SpectrogramData,
    spectrogram_instant: Instant,
    env_song_audio_opt: Option<EnvSongAudio>, // EnvironmentStartEndSongAudioEffect
    hand_distance: crate::playerstats::HandDistance,
    stats_recorded: bool, // The level was added to the player statistics.
    #[cfg(feature = "test")]
    start_time: Instant,
    alive_objs: AliveObjs,
    cube_range_end: usize,
    obstacle_range_end: usize,
    bomb_range_end: usize,
    link_range_end: usize,
    arc_range_end: usize,
    prev_audio_ts: f32,
    pause_control: pausefx::PauseControl, // Pause button and state (PauseController).
    paused: bool,
    failed: bool,
    fail_start_opt: Option<Instant>, // Level failed (energy reached zero).
    dissolve_elapsed: f32, // Level failed: time of the last dissolve update [s].
    resume_start_opt: Option<Instant>, // Resume animation after continue (pausefx).
    env_opt: Option<EnvRuntime>,
    saber_fxs: [SaberFx; 2],
    game_stats: GameStats,
    beat_fx: BeatFx,
    hud: Hud,
    move_back_wall_opt: Option<Rc<MoveBackWall>>,
    hud_fps: u32,
}

type AliveObjs = Vec<Box<dyn Obj>>;

// Implementors of the Obj trait are providing the actual object behaviour.
trait Obj {
    fn update(&mut self, audio_ts: f32, ts_diff: f32, scene_input: &SceneInput, game_stats: &mut GameStats) -> UpdateResult;

    // Notes, links and bombs, that can be cut in this frame: position and radius for the order of the
    // cuts (Beat Saber: NoteCutter.Cut, CuttableBySaber.radius).
    fn cut_target(&self) -> Option<(Vector3<f32>, f32)> {
        None
    }

    // Tests the object against the area swept by the blade of a saber (0: left, 1: right).
    fn cut(&mut self, _index: usize, _scene_input: &SceneInput, _game_stats: &mut GameStats) -> UpdateResult {
        UpdateResult::Keep
    }

    // Pause and level failed: the objects are hidden (Beat Saber: BeatmapObjectManager.
    // HideAllBeatmapObjects, DissolveAllObjects), resume shows them again.
    fn set_hidden(&self, hidden: bool);

    // Level failed: the object moves on and dissolves (Beat Saber: IBeatmapObjectController.
    // Dissolve, the song time goes on without the audio: AudioTimeSyncController.forcedNoAudioSync),
    // it can't be cut anymore. t: time since the level failed [s]. By default the object is gone at
    // once.
    fn dissolve(&mut self, _audio_ts: f32, _ts_diff: f32, _scene_input: &SceneInput, _game_stats: &mut GameStats, _t: f32) -> UpdateResult {
        self.set_hidden(true);
        UpdateResult::Remove
    }

    #[cfg(feature = "test")]
    fn get_type(&self) -> ObjType;
}

enum UpdateResult {
    Keep,
    Remove,
    Replace(AliveObjs),
}

impl Game {
    fn new(param: GameParam, asset_mgr: AssetManagerRc, output_device: OutputDeviceRc, stats: StatsRc, audio_engine: AudioEngineRc, ui_manager: UIManagerRc) -> Result<Self, String> {
        // Prepare.

        let mut model_reg = ModelRegistry::new(Arc::clone(&asset_mgr), Rc::clone(&output_device), Rc::clone(&ui_manager));
        let ui_loop = ui_manager.get_ui_loop();

        // Determine color scheme.

        let song_info = param.song_info;
        let settings = Settings::get();

        let beatmap_info = &song_info.get_beatmap_infos()[param.beatmap_info_index];
        let difficulty = beatmap_info.get_difficulty();

        // Imported Beat Saber environment (if available, see tools/bs_env_import).

        let models_opt = if settings.bs_environment {
            crate::environment::load_models()
        } else {
            None
        };

        // Beat Saber "Standardumgebungen überschreiben" (OverrideEnvironmentSettings): the selected
        // environment replaces the one of the map (only for normal environments, like the
        // environment type "Normal" in Beat Saber; maps with v3 light shows of another environment
        // may then show less lights).
        let env_name = match crate::environment::override_environment_name(&settings) {
            Some(name) => name,
            None => beatmap_info.get_environment_name().to_string(),
        };
        let env_overridden = env_name != beatmap_info.get_environment_name();

        let mut pack_data_opt = if settings.bs_environment {
            crate::environment::load(&env_name)
        } else {
            None
        };

        // With an overridden environment Beat Saber doesn't use the colors of the map
        // (GetColorInfo: ResolveColorScheme with allowBeatmapColorScheme = !usingOverrideEnvironment).
        let map_color_scheme_opt = if env_overridden {
            None
        } else if let Some(color_scheme_index) = beatmap_info.get_color_scheme_index_opt() && let Some(color_scheme) = song_info.get_color_scheme(color_scheme_index) { // TODO: provide strict mode
            Some(color_scheme)
        } else {
            None
        };
        let map_custom_colors = !env_overridden && beatmap_info.has_custom_colors();

        // Like in Beat Saber: if the map doesn't have its own colors, then the default colors
        // of the environment are used.

        let env_color_scheme_opt = pack_data_opt.as_ref().filter(|_| settings.env_colors_from_environment && map_color_scheme_opt.is_none() && !map_custom_colors).map(|pack_data| {
            let colors = &pack_data.pack.colors;
            let to_color = |c: &[f32; 3]| Color::from_srgb_float(c[0], c[1], c[2]);

            ColorScheme::from_colors(to_color(&colors.saber_a), to_color(&colors.saber_b), to_color(&colors.obstacle))
        });

        // Beat Saber "Farben überschreiben": the selected color scheme replaces the default colors
        // (of the environment), maps with their own colors keep them.

        let override_color_scheme_opt = (settings.override_colors && map_color_scheme_opt.is_none() && !map_custom_colors).then(|| crate::environment::resolve_color_scheme(&settings)).flatten().map(|colors| {
            let to_color = |c: &[f32; 3]| Color::from_srgb_float(c[0], c[1], c[2]);

            ColorScheme::from_colors(to_color(&colors.saber_a), to_color(&colors.saber_b), to_color(&colors.obstacle)).with_env_colors(crate::songinfo::EnvColors {
                env0_opt: Some(to_color(&colors.env0)),
                env1_opt: Some(to_color(&colors.env1)),
                envw_opt: None,
                env0_boost_opt: Some(to_color(&colors.env0_boost)),
                env1_boost_opt: Some(to_color(&colors.env1_boost)),
            })
        });

        let color_scheme = override_color_scheme_opt.as_ref().or(env_color_scheme_opt.as_ref()).or(map_color_scheme_opt).unwrap_or_else(|| beatmap_info.get_def_color_scheme());

        // v4 color scheme with "overrideNotes": false: only the lights of the map, notes/sabers/
        // obstacles in the colors of the environment (or the default colors).
        let notes_from_env_opt = map_color_scheme_opt.filter(|color_scheme| !color_scheme.overrides_notes()).map(|map_color_scheme| {
            let env_notes_opt = pack_data_opt.as_ref().filter(|_| settings.env_colors_from_environment).map(|pack_data| {
                let colors = &pack_data.pack.colors;
                let to_color = |c: &[f32; 3]| Color::from_srgb_float(c[0], c[1], c[2]);

                ColorScheme::from_colors(to_color(&colors.saber_a), to_color(&colors.saber_b), to_color(&colors.obstacle))
            });

            map_color_scheme.with_notes_of(env_notes_opt.as_ref().unwrap_or_else(|| beatmap_info.get_def_color_scheme()))
        });
        let color_scheme = notes_from_env_opt.as_ref().unwrap_or(color_scheme);

        let color_l = color_scheme.get_color_l();
        let color_r = color_scheme.get_color_r();

        // The objects are sorted by ts_spawn to avoid scanning the full object list during spawn
        // (see update_objs).

        let notejump_speed = beatmap_info.get_notejump_speed();
        let notejump_bpm_offset = beatmap_info.get_notejump_bpm_offset();

        let beatmap = beatmap_info.load().map_err(|e| format!("Unable to load beatmap: {:?}", e))?; // TODO: instead of debug, use display trait for formatting error msg?
        let beatmap = if Settings::get().left_handed { beatmap.mirrored() } else { beatmap }; // Beat Saber "Linkshänder"
        let modifiers = settings.get_modifiers();
        let beatmap = {
            use crate::modifiers::Modifier;
            beatmap.with_modifiers(modifiers.is_on(Modifier::NoBombs), modifiers.is_on(Modifier::NoObstacles), modifiers.is_on(Modifier::ZenMode))
        };
        let bpm_info = song_info.get_bpm_info().map_err(|e| format!("Unable to load bpm info: {:?}", e))?.with_bpm_events(beatmap.get_bpm_events()); // TODO: instead of debug, use display trait for formatting error msg?

        // Beat Saber: BeatmapDataTransformHelper.IsObstaclesMergingNeeded, without the screen
        // displacement effects (rsaber has none) and not for custom levels.
        let beatmap = if song_info.is_official() { beatmap.with_merged_obstacles(&|bpm_pos| bpm_info.get_ts(bpm_pos)) } else { beatmap };

        // Note jump speed changes of the map (v4.1): the speed of each object is the one at its
        // time (Beat Saber changes the speed of the moving objects, see NjsTimeline).

        let njs_timeline = NjsTimeline::new(beatmap.get_njs_events(), &|bpm_pos| bpm_info.get_ts(bpm_pos));

        // Jump like in Beat Saber: the beat of the map is the one at its start (Info: BPM).
        let one_beat = match (bpm_info.get_ts(0.0), bpm_info.get_ts(1.0)) {
            (Some(ts0), Some(ts1)) if ts1 > ts0 => ts1 - ts0,
            _ => 0.5,
        };
        let (fixed_hjd, player_offset) = settings.note_jump_values();
        let last_object_ts = beatmap.get_notes().iter().map(|note| note.get_bpm_pos())
            .chain(beatmap.get_bombs().iter().map(|bomb| bomb.get_bpm_pos()))
            .chain(beatmap.get_obstacles().iter().map(|obstacle| obstacle.get_bpm_pos()))
            .chain(beatmap.get_chains().iter().map(|chain| chain.bpm_pos))
            .chain(beatmap.get_sliders().iter().map(|slider| slider.bpm_pos))
            .filter_map(|bpm_pos| bpm_info.get_ts(bpm_pos)).fold(f32::MIN, f32::max);
        let jump_def = JumpDef::new(notejump_speed, one_beat, notejump_bpm_offset + player_offset, fixed_hjd, njs_timeline, last_object_ts);
        let njs_at = |ts: f32| jump_def.at(ts).njs;

        // Notes and bombs of the same time (Beat Saber: BeatmapObjectsInTimeRowProcessor): the layer
        // they jump from, notes crossing each other, the angle of two notes of the same color.

        let chains = beatmap.get_chains();
        let sliders = beatmap.get_sliders();

        let slider_times: Vec<f32> = chains.iter().flat_map(|chain| [chain.bpm_pos, chain.tail_bpm_pos]).chain(sliders.iter().flat_map(|slider| [slider.bpm_pos, slider.tail_bpm_pos])).filter_map(|bpm_pos| bpm_info.get_ts(bpm_pos)).collect();

        let row_notes: Vec<nm::RowNote> = beatmap.get_notes().iter().map(|note_data| nm::RowNote {
            time: bpm_info.get_ts(note_data.get_bpm_pos()).unwrap_or(f32::NAN),
            line: line_of(note_data.get_x()),
            layer: note_data.get_y(),
            color: match note_data.get_note_type() {
                NoteType::Left => 0,
                NoteType::Right => 1,
            },
            cut: cut_dir_index(note_data.get_cut_dir()),
        }).chain(beatmap.get_bombs().iter().map(|bomb_data| nm::RowNote {
            time: bpm_info.get_ts(bomb_data.get_bpm_pos()).unwrap_or(f32::NAN),
            line: line_of(bomb_data.get_x()),
            layer: bomb_data.get_y(),
            color: -1,
            cut: nm::CUT_NONE,
        })).collect();

        let row_results = nm::process_time_rows(&row_notes, &slider_times);
        let note_count = beatmap.get_notes().len();

        // Notes at the ends of the chains (first) and arcs.

        let row_time = |bpm_pos: f32| bpm_info.get_ts(bpm_pos).unwrap_or(f32::NAN);
        let row_sliders: Vec<nm::RowSlider> = chains.iter().map(|chain| nm::RowSlider {
            chain: true,
            time: row_time(chain.bpm_pos),
            line: line_of(chain.x),
            layer: chain.y,
            tail_time: row_time(chain.tail_bpm_pos),
            tail_line: line_of(chain.tail_x),
            tail_layer: chain.tail_y,
        }).chain(sliders.iter().map(|slider| nm::RowSlider {
            chain: false,
            time: row_time(slider.bpm_pos),
            line: line_of(slider.x),
            layer: slider.y,
            tail_time: row_time(slider.tail_bpm_pos),
            tail_line: line_of(slider.tail_x),
            tail_layer: slider.tail_y,
        })).collect();
        let slider_results = nm::process_sliders(&row_notes[..note_count], &row_results[..note_count], &row_sliders);

        // Setup cubes.
        // TODO: instead of creating model object for each note/obstacle/bomb, calculate the upper
        // limit of visible objects, so we can pool and reuse them -> smaller GPU buffers are needed.

        // The Beat Saber note model is brighter (glossy, saturated colors).

        let body_phong_param = if models_opt.as_ref().is_some_and(|models| models.has("note_body_l")) {
            PhongParam::new(0.35, 0.5, 0.6, 24.0)
        } else {
            PhongParam::new(0.1, 0.3, 0.6, 16.0)
        };
        let symbol_phong_param = PhongParam::new(0.5, 0.3, 0.6, 16.0);

        // Notes with chains and arcs score differently (Beat Saber: NoteData.scoringType).

        // Gameplay modifiers of the notes (Beat Saber: BasicBeatmapObjectManager.ProcessNoteData):
        // with Ghost Notes all notes but the first one are ghosts, with Disappearing Arrows the
        // arrows of all notes disappear. Small Notes scales the notes (notesUniformScale).

        // Practice: the objects before the start time are removed (startFilterTime).
        let (song_start, filter_time) = if param.practice { practice_start_times(param.practice_start) } else { (0.0, f32::NEG_INFINITY) };
        let audio_latency = settings.effective_audio_latency();
        let audio_start = audio_start_pos(song_start, audio_latency);

        // BasicBeatmapObjectManager._firstBasicNoteTime: the first spawned note, bomb or chain.
        let first_note_ts = row_notes.iter().map(|note| note.time).chain(row_sliders.iter().filter(|slider| slider.chain).map(|slider| slider.time))
            .filter(|ts| *ts >= filter_time).fold(f32::INFINITY, f32::min);
        let note_visual_for = |ts: f32| {
            use crate::modifiers::Modifier;

            if modifiers.is_on(Modifier::GhostNotes) && ts != first_note_ts {
                NoteVisual::Ghost
            } else if modifiers.is_on(Modifier::DisappearingArrows) {
                NoteVisual::DisappearingArrow
            } else {
                NoteVisual::Normal
            }
        };
        let notes_scale = modifiers.notes_uniform_scale();

        // Hit sounds and times to the next notes, from all notes of the map.
        let note_sounds = audio::note_sounds(&row_notes[..note_count].iter().map(|note| (note.time, note.color == 1)).collect::<Vec<_>>());

        let mut cube_infos = Box::from_iter(beatmap.get_notes().iter().enumerate().filter_map(|(note_index, note_data)| {
            let bpm_pos = note_data.get_bpm_pos();

            let ts = match bpm_info.get_ts(bpm_pos) {
                Some(ts) => ts,
                None => return None,
            };

            let jv_opt = jump_def.custom(note_data.get_notejump_speed_opt(), note_data.get_notejump_bpm_offset_opt());
            let ts_spawn = ts - jump_def.spawn_ahead(&jv_opt);

            let note_type = note_data.get_note_type();
            let any = note_data.get_cut_dir() == NoteCutDir::Any;
            let symbol = if any { CubeSymbol::Dot } else { CubeSymbol::Arrow };

            let chain_head = chains.iter().any(|chain| note_at_pos(note_data, chain.bpm_pos, chain.x, chain.y));

            // Beat Saber: NoteJump.Init with the values of GetJumpingNoteSpawnData, the rotation is
            // RotationAngle plus cutDirectionAngleOffset (replaced by the time row processing).

            let row = &row_results[note_index];
            let line = line_of(note_data.get_x());
            let angle_offset = row.angle_offset_opt.unwrap_or(note_data.get_angle_offset());

            let spawn = nm::NoteSpawn {
                time: ts,
                start_x: nm::line_x(row.flip_line),
                end_x: nm::line_x(line),
                before_y: nm::line_y(row.before_jump_layer),
                highest_y: nm::highest_jump_y(note_data.get_y()),
                end_rotation: nm::rotation_angle(cut_dir_index(note_data.get_cut_dir())) + angle_offset,
                y_avoidance: nm::NoteSpawn::y_avoidance_for(row.flip_y_side),
                // GameNoteController.Init: only normal notes, not the heads of chains.
                rotate_to_player: !chain_head,
                random_rotation: !chain_head,
            };

            let color = match note_data.get_color_opt() {
                Some(color) => color,
                None => match note_type {
                    NoteType::Left => color_l,
                    NoteType::Right => color_r,
                },
            };

            // Beat Saber: BeatmapObjectsInTimeRowProcessor, a note at the position of a chain head,
            // an arc head or an arc tail at the same time (any color) becomes a chain head
            // (ChangeToBurstSliderHead) or an arc head or tail (MarkAsSliderHead/Tail).
            let arc_head = sliders.iter().any(|slider| note_at_pos(note_data, slider.bpm_pos, slider.x, slider.y));
            let arc_tail = sliders.iter().any(|slider| note_at_pos(note_data, slider.tail_bpm_pos, slider.tail_x, slider.tail_y));
            let score_def = ScoreDef::for_note(chain_head, arc_head, arc_tail);

            let cube_param = CubeParam::new(symbol, color, &body_phong_param, &COLOR_WHITE, &symbol_phong_param).with_models(models_opt.clone()).with_chain_head(chain_head);
            let cube = model_reg.create(cube_param);
            cube.set_scale(OBJ_SIZE * notes_scale);

            let visual = note_visual_for(ts);
            cube.set_hide_body(visual == NoteVisual::Ghost);

            let cube_info = Rc::new(CubeInfo {
                grid: (note_data.get_x(), note_data.get_y()),
                ts,
                chain_head,
                ts_spawn,
                spawn,
                jv_opt,
                note_type,
                any,
                reduce_debris: settings.reduce_debris,
                sound: note_sounds[note_index],
                color: *color,
                score_def,
                visual,
                cube,
            });

            Some(cube_info)
        }));

        cube_infos.sort_unstable_by(|cube_info1, cube_info2| cube_info1.ts_spawn.total_cmp(&cube_info2.ts_spawn));

        let cube_infos: Box<[_]> = cube_infos.into_vec().into_iter().filter(|cube_info| cube_info.ts >= filter_time).collect();

        // Setup chain links (Beat Saber: BurstSliderSpawner.ProcessSliderData): the links lie on a
        // quadratic Bezier curve from the head to the tail, the inner control point at half the
        // distance in the cut direction of the head, squish shortens the curve. The time lerps
        // from the head to the tail, the links point along the curve and are cut in any direction.

        let mut link_infos = Vec::new();

        for (chain_index, chain) in chains.iter().enumerate() {
            let (Some(head_ts), Some(tail_ts)) = (bpm_info.get_ts(chain.bpm_pos), bpm_info.get_ts(chain.tail_bpm_pos)) else {
                continue;
            };

            if chain.slice_count < 2 {
                continue;
            }

            // Head and tail at the top of their jump, the links jump with the head (from its layer
            // before the jump, without flip) and are offset in this plane.

            let head = [nm::line_x(line_of(chain.x)), nm::highest_jump_y(chain.y)];
            let tail = [nm::line_x(line_of(chain.tail_x)), nm::highest_jump_y(chain.tail_y)];
            let head_angle = nm::rotation_angle(cut_dir_index(chain.cut_dir)); // Without the angle offset of the head note.

            let head_before_layer = slider_results[chain_index].head_before_layer;

            let color = match chain.note_type {
                NoteType::Left => color_l,
                NoteType::Right => color_r,
            };

            let links = nm::chain_links(head, tail, head_angle, chain.slice_count, chain.squish);
            let last = links.len();

            for (i, link_def) in links.into_iter().enumerate() {
                let ts = head_ts + (tail_ts - head_ts) * link_def.t;
                let time_to_prev = link_def.t * (tail_ts - head_ts) * 0.5;
                let ts_spawn = ts - jump_def.spawn_ahead(&None);

                let spawn = nm::NoteSpawn {
                    time: ts,
                    start_x: head[0] + link_def.offset[0],
                    end_x: head[0] + link_def.offset[0],
                    before_y: nm::line_y(head_before_layer),
                    highest_y: head[1] + link_def.offset[1],
                    end_rotation: link_def.end_rotation,
                    y_avoidance: 0.0,
                    rotate_to_player: false,
                    random_rotation: false,
                };

                let link_param = ChainLinkParam::new(color, &body_phong_param, &COLOR_WHITE, &symbol_phong_param).with_models(models_opt.clone());
                let link = model_reg.create(link_param);
                link.set_scale(OBJ_SIZE * notes_scale);

                let visual = note_visual_for(head_ts); // The links of the first chain are not ghosts.
                link.set_hide_body(visual == NoteVisual::Ghost);

                link_infos.push(Rc::new(LinkInfo {
                    ts,
                    ts_spawn,
                    spawn,
                    note_type: chain.note_type,
                    time_to_prev,
                    tail_grid_opt: (i + 1 == last).then_some((chain.tail_x, chain.tail_y)),
                    visual,
                    reduce_debris: settings.reduce_debris,
                    time_to_next: if i + 1 == last { LINK_LAST_TIME_TO_NEXT } else { LINK_TIME_TO_NEXT },
                    color: *color,
                    link,
                }));
            }
        }

        link_infos.sort_unstable_by(|link_info1, link_info2| link_info1.ts_spawn.total_cmp(&link_info2.ts_spawn));
        link_infos.retain(|link_info| link_info.ts >= filter_time);
        let link_infos = link_infos.into_boxed_slice();

        // Setup arcs (Beat Saber: SliderMeshController.CreateBezierPathAndMesh).

        // Track lane type of the environment (Beat Saber: _TrackLaneYPosition). Without an
        // imported environment (or an older import) like Beat Saber's default environment (type 1).
        let squeeze_arc_heights = pack_data_opt.as_ref().and_then(|pack_data| pack_data.pack.size).map_or(true, |size| size.squeeze_arc_heights());

        let mut arc_infos = Vec::new();

        for (slider, ends) in sliders.iter().zip(&slider_results[chains.len()..]) {
            let (Some(head_ts), Some(tail_ts)) = (bpm_info.get_ts(slider.bpm_pos), bpm_info.get_ts(slider.tail_bpm_pos)) else {
                continue;
            };

            if tail_ts <= head_ts {
                continue;
            }

            let head_jv = jump_def.at(head_ts);
            let ts_spawn = head_ts - jump_def.spawn_ahead(&None);
            let (head_note, tail_note) = (ends.has_head_note, ends.has_tail_note);
            let (points, two_segments) = calc_arc_points(slider, head_note, (tail_ts - head_ts) * head_jv.njs);

            // Length of the path (_SliderLength).

            let mut len = 0.0;
            let mut prev = arc_path(&points, two_segments, 0.0);

            for i in 1..=32 {
                let p = arc_path(&points, two_segments, i as f32 / 32.0);
                len += ((p[0] - prev[0]).powi(2) + (p[1] - prev[1]).powi(2) + (p[2] - prev[2]).powi(2)).sqrt();
                prev = p;
            }

            // Beat Saber has meshes with more segments for longer arcs (SliderController.Pool.
            // GetLengthFromSliderData: distance along the track).
            let z_len = (tail_ts - head_ts) * head_jv.njs;
            let segments_index = ARC_MAX_SEGMENT_LEN.iter().position(|max_len| z_len < *max_len).unwrap_or(ARC_MAX_SEGMENT_LEN.len()) as u16;

            let (saber_index, color) = match slider.note_type {
                NoteType::Left => (0, color_l),
                NoteType::Right => (1, color_r),
            };


            let arc = model_reg.create(ArcRibbonParam::new().with_models(models_opt.clone()));

            // Ends: no fade, where an arc continues (hasHeadSlider, hasTailSlider), shorter with a note
            // at the end.
            let fade_len = |note: bool| if note { ARC_FADE_WITH_NOTE } else { ARC_FADE_WITHOUT_NOTE };
            let fade = [
                if ends.has_head_slider { 0.0 } else { fade_len(head_note) },
                if ends.has_tail_slider { 0.0 } else { fade_len(tail_note) },
            ];

            // Beat Saber: SliderController.randomValue (offset of the noise), deterministic here.
            let random = ((slider.bpm_pos * 12.9898 + slider.x * 78.233 + slider.y * 37.719).sin() * 43758.547).fract().abs();

            let (head_x, head_z) = (slider.x, slider.y); // Grid position of the head (CubeInfo.grid).

            arc_infos.push(Rc::new(ArcInfo {
                head_ts,
                tail_ts,
                ts_spawn,
                rise: nm::highest_jump_y(slider.y) - nm::line_y(ends.head_before_layer),
                saber_index,
                note_type: slider.note_type,
                has_head_note: head_note,
                head_x,
                head_z,
                color: *color,
                half_jump_duration: head_jv.half_jump_duration,
                tail_rise: nm::highest_jump_y(slider.tail_y) - nm::line_y(ends.tail_before_layer),
                z_len,
                points,
                two_segments,
                segments_index,
                len,
                fade,
                random,
                squeeze_heights: squeeze_arc_heights,
                arc,
            }));
        }

        arc_infos.sort_unstable_by(|arc_info1, arc_info2| arc_info1.ts_spawn.total_cmp(&arc_info2.ts_spawn));
        arc_infos.retain(|arc_info| arc_info.head_ts >= filter_time);
        let arc_infos = arc_infos.into_boxed_slice();

        // Setup obstacles.

        let mut obstacle_infos = Box::from_iter(beatmap.get_obstacles().iter().filter_map(|obstacle_data| {
            let bpm_pos = obstacle_data.get_bpm_pos();

            let ts_start = match bpm_info.get_ts(bpm_pos) {
                Some(ts_start) => ts_start,
                None => return None,
            };

            // Like Beat Saber (ObstacleController): the length is the NJS times the duration, the
            // front arrives at the player at the start time and moves on linearly. Walls with a
            // negative duration (modded maps) are converted to their positive range.

            let jv_opt = jump_def.custom(obstacle_data.get_notejump_speed_opt(), obstacle_data.get_notejump_bpm_offset_opt());
            let in23_out_v = jv_opt.map_or_else(|| njs_at(ts_start), |jv| jv.njs);
            let ts_spawn = ts_start - jump_def.spawn_ahead(&jv_opt);
            let mut duration = 0.0;

            let mut x = (2.0 * obstacle_data.get_x() + obstacle_data.get_width()) * GRID_SIZE / 2.0;
            let mut z = obstacle_data.get_y() * GRID_SIZE + OBSTACLE_FLOOR;

            let mut scale_x = obstacle_data.get_width() * GRID_SIZE;
            let mut scale_y = match obstacle_data.get_depth() {
                ObstacleDepth::Duration(beats) => {
                    let ts_end = match bpm_info.get_ts(bpm_pos + beats) {
                        Some(ts_end) => ts_end,
                        None => return None,
                    };

                    duration = ts_end - ts_start;
                    duration * in23_out_v
                },
                ObstacleDepth::Scale(scale) => {
                    duration = scale * GRID_SIZE / in23_out_v; // Passes the player like a wall of this length.
                    scale * GRID_SIZE
                },
            };
            let mut scale_z = obstacle_data.get_height() * GRID_SIZE;

            // Like Beat Saber (BeatmapObjectSpawnMovementData.GetObstacleSpawnData): walls start
            // at the floor at the lowest and end at OBSTACLE_TOP at the highest (e.g. walls above
            // the grid).

            if !obstacle_data.has_custom_geometry() {
                z = z.max(OBSTACLE_FLOOR);
                scale_z = scale_z.min(OBSTACLE_TOP - z);

                // Beat Saber: ObstacleController.Init, the wall is 2 % narrower than its lines.
                scale_x *= OBSTACLE_WIDTH_FACTOR;
            }

            let clamp_opt = (!obstacle_data.has_custom_geometry() && obstacle_data.get_rot_opt().is_none()).then(|| (obstacle_data.get_y() * GRID_SIZE + OBSTACLE_FLOOR, obstacle_data.get_height() * GRID_SIZE));

            // Make really small objects visible.

            scale_x = scale_x.max(OBSTACLE_SCALE_MIN);
            scale_y = scale_y.max(OBSTACLE_SCALE_MIN);
            scale_z = scale_z.max(OBSTACLE_SCALE_MIN);

            let color = match obstacle_data.get_color_opt() {
                Some(color) => color,
                None => color_scheme.get_obstacle(),
            };

            let obstacle_param = ObstacleParam::new(color, OUTLINE_WIDTH).with_models(models_opt.clone());
            let obstacle = model_reg.create(obstacle_param);

            obstacle.set_scale(scale_x, scale_y, scale_z);

            let rot_one = Quaternion::one();
            let rot = obstacle_data.get_rot_opt().unwrap_or(&rot_one);
            obstacle.set_rot(rot);

            // The object center is at the origin, but according to https://heck.aeroluna.dev/assets/items/frontcenter.png
            // we need to move it to center-front-buttom (p0). The translation needs to
            // be tweaked:
            //
            // p' = ROT * SCALE * (p + p0) + TRANS
            //                               ^^^^^
            // p' = (ROT * SCALE * p) + (ROT * SCALE * p0) + TRANS
            //                          ^^^^^^^^^^^^^^^^^^^^^^^^^^

            let offset = rot * Vector3::new(0.0 * scale_x, 0.5 * scale_y, 0.5 * scale_z);

            x += offset.x;
            z += offset.z;
            let offset_y = offset.y;

            let obstacle_info = Rc::new(ObstacleInfo {
                ts_start,
                duration,
                ts_spawn,
                jv_opt,
                x,
                z,
                offset_y,
                clamp_opt,
                scale_x,
                top_layer: obstacle_data.get_y() >= 2.0,
                color: *color,
                obstacle,
            });

            Some(obstacle_info)
        }));

        obstacle_infos.sort_unstable_by(|obstacle_info1, obstacle_info2| obstacle_info1.ts_spawn.total_cmp(&obstacle_info2.ts_spawn));
        let obstacle_infos: Box<[_]> = obstacle_infos.into_vec().into_iter().filter(|obstacle_info| obstacle_info.ts_start >= filter_time).collect();

        // Setup bombs.

        let mut bomb_infos = Box::from_iter(beatmap.get_bombs().iter().enumerate().filter_map(|(bomb_index, bomb_data)| {
            let bpm_pos = bomb_data.get_bpm_pos();

            let ts = match bpm_info.get_ts(bpm_pos) {
                Some(ts) => ts,
                None => return None,
            };

            let jv_opt = None;
            let ts_spawn = ts - jump_def.spawn_ahead(&jv_opt);

            // Bombs jump like notes, without flip (GetJumpingNoteSpawnData).
            let row = &row_results[note_count + bomb_index];
            let x = nm::line_x(line_of(bomb_data.get_x()));

            let spawn = nm::NoteSpawn {
                time: ts,
                start_x: x,
                end_x: x,
                before_y: nm::line_y(row.before_jump_layer),
                highest_y: nm::highest_jump_y(bomb_data.get_y()),
                end_rotation: 0.0,
                y_avoidance: 0.0,
                rotate_to_player: true,
                random_rotation: true,
            };

            let bomb_param = BombParam::new(&BOMB_COLOR, &BOMB_PHONG_PARAM).with_models(models_opt.clone());
            let bomb = model_reg.create(bomb_param);
            bomb.set_scale(OBJ_SIZE);

            let bomb_info = Rc::new(BombInfo {
                ts,
                ts_spawn,
                spawn,
                jv_opt,
                reduce_debris: settings.reduce_debris,
                bomb,
            });

            Some(bomb_info)
        }));

        bomb_infos.sort_unstable_by(|bomb_info1, bomb_info2| bomb_info1.ts_spawn.total_cmp(&bomb_info2.ts_spawn));
        let bomb_infos: Box<[_]> = bomb_infos.into_vec().into_iter().filter(|bomb_info| bomb_info.ts >= filter_time).collect();

        // Setup HUD like in Beat Saber (see hud.rs).

        // Beat Saber "Kein Text und keine HUDs" and "Erweitertes HUD".
        let hud_settings = Settings::get();
        // (GameplayCoreInstaller: also hidden in Zen Mode).
        let show_huds = !hud_settings.no_texts_and_huds && !modifiers.is_on(crate::modifiers::Modifier::ZenMode);
        let hud = Hud::new(&mut model_reg, &ui_loop, if pack_data_opt.is_some() { &env_name } else { "" }, show_huds, hud_settings.advanced_hud, modifiers.battery_lives());

        // Performance display above the frame rate (see Settings::show_perf).

        // Large enough to be read in screenshots and recordings of the headset (text as large as
        // the song time): 800 x 400 px at 3 mm per px, its bottom edge above the frame rate.
        // 0.003 m per pixel, up to 15 lines (the measured parts of the scene, see the setting
        // "Szene aufgeteilt messen"), the text is aligned at the bottom.
        // Wall which tells the player to move back (Beat Saber: MoveBackWall), with the imported texture.
        let move_back_wall_opt = models_opt.as_ref().and_then(|models| models.get_texture_repeat(MOVE_BACK_TEXTURE, &output_device)).map(|tex| model_reg.create(MoveBackWallParam::new(tex)));

        let perf_hud = model_reg.create(WindowParam::new(1000, 800, || PerfHud::new().unwrap()));
        perf_hud.set_visible(show_huds && hud_settings.show_perf);
        perf_hud.set_scale(3.0, 2.4);
        perf_hud.set_pos(&(hud.perf_pos() + Vector3::new(0.0, 0.0, 1.2)));
        let perf_hud_weak = perf_hud.as_weak::<PerfHud>();


        // Song duration for the HUD, if the length of the song is unknown (until the last object).

        let song_duration = cube_infos.iter().map(|cube_info| cube_info.ts).chain(bomb_infos.iter().map(|bomb_info| bomb_info.ts)).chain(link_infos.iter().map(|link_info| link_info.ts)).fold(0.0_f32, f32::max) + 1.0;

        // Setup floor.
        // TODO: This is not correct, just a quick hack to make wallmaps look good.

        let (div_x, div_y) = if beatmap_info.get_env_removal().is_empty() && pack_data_opt.is_none() {
            (30, 30)
        } else {
            (6, 6)
        };

        // Beat Saber look (environments imported with bloom fog): the environment has its
        // own player platform, no grid floor and stats window.

        let fog_opt = pack_data_opt.as_ref().filter(|pack_data| pack_data.pack.fog.is_some()).map(|_| FogShared::new());

        if let Some(fog) = &fog_opt {
            model_reg.set_fog(Rc::clone(fog));

            // Setting "Spiegel": the floor mirror shows the notes and bombs.
            if settings.mirror && let Some(fake_mirror) = pack_data_opt.as_ref().and_then(|pack_data| pack_data.pack.fake_mirror.as_ref()) {
                model_reg.set_floor_mirror(fake_mirror.to_floor_mirror());
            }

            // Cheap bloom (setting "Bloom"): the blurred lights of the bloom fog prepass are
            // added to the frame.
            if settings.bloom {
                let bloom = model_reg.create(crate::render::model::BloomParam::new());
                bloom.set(BLOOM_INTENSITY);
            }
        } else {
            create_floor(&mut model_reg, div_x, div_y);
            create_stats_window(&mut model_reg, Arc::clone(&stats), ui_loop);
        }

        // Beat Saber: EffectPoolsManualInstaller uses the ShortBeatEffect in environments with a
        // low ceiling (EnvironmentSizeData.ceilingType 1).
        let floor_type = pack_data_opt.as_ref().and_then(|pack_data| pack_data.pack.size).map_or(0, |size| size.floor_type);
        let short_beat_effect = pack_data_opt.as_ref().and_then(|pack_data| pack_data.pack.size).is_some_and(|size| size.ceiling_type == 1);

        // Setup environment and light show.

        // EnvironmentStartEndSongAudioEffect: its clips (players created with the audio below).
        let env_song_clips_opt = pack_data_opt.as_mut().and_then(|pack_data| {
            let clips = std::mem::take(&mut pack_data.song_clips);
            let counts = [clips[0].len(), clips[1].len(), clips[2].len()];
            pack_data.pack.song_audio.as_ref().and_then(|audio| SongAudio::new(audio, counts)).map(|state| (state, clips))
        });

        let mut env_opt = pack_data_opt.map(|pack_data| {
            let palette = EnvPalette::new(&pack_data.pack.colors, color_scheme.get_env_colors()).with_saber_colors(color_l.0, color_r.0);

            let events: Vec<_> = beatmap.get_events().iter().filter_map(|event| {
                bpm_info.get_ts(event.bpm_pos).map(|ts| (ts, event.event_type, event.value, event.float_value))
            }).collect();

            let boost_events: Vec<_> = beatmap.get_boost_events().iter().filter_map(|event| {
                bpm_info.get_ts(event.bpm_pos).map(|ts| (ts, event.on))
            }).collect();

            // The strobes use the beat length of the last BPM change (Beat Saber: BpmController.oneBeatDuration).
            let beat_to_time = |beat: f32| Some((bpm_info.get_ts(beat)?, bpm_info.one_beat_duration(beat)));

            // Characters (BTS): only in the official levels, not in Zen mode (BTSCharacterSpawnEventEffect.Start).
            let character_path_opt = pack_data.pack.characters.as_ref().filter(|_| song_info.is_official() && !modifiers.is_on(crate::modifiers::Modifier::ZenMode)).map(|characters| {
                let jv = jump_def.at(0.0);
                let points = beatmap.get_waypoints().iter().filter_map(|waypoint| {
                    let [x, y] = nm::waypoint_pos(&jv, waypoint.x, waypoint.y, waypoint.offset_dir, characters.z_offset);
                    Some([x, y, bpm_info.get_ts(waypoint.bpm_pos)?])
                }).collect();
                CharacterPath { points, center_z: nm::CENTER_Z, njs: jv.njs, layer_height: nm::LAYER_HEIGHT }
            });

            // Screens (Pyro) without a video.
            let cover_opt = pack_data.pack.video.as_ref().and_then(|_| super::menu::last_level_cover()).map(|cover| CoverImage { width: cover.width(), height: cover.height(), rgba: cover.as_bytes().to_vec() });

            EnvRuntime::new(&mut model_reg, pack_data, &palette, &events, boost_events, beatmap.get_keywords(), beatmap.get_event_box_groups(), &beat_to_time, settings.env_effects_for(difficulty == SongDifficulty::ExpertPlus), fog_opt.clone(), settings.bloom, EnvLevel { character_path_opt, cover_opt })
        });

        // Setup sabers.

        let custom_saber_opt = load_custom_saber();
        let (saber_l, saber_r) = create_saber(&mut model_reg, color_l, color_r, models_opt.clone(), custom_saber_opt.clone());
        let saber_fxs = [SaberFx::new(&mut model_reg, color_l, models_opt.clone(), custom_saber_opt.as_ref().map(|custom| custom.trails[0].as_slice())), SaberFx::new(&mut model_reg, color_r, models_opt.clone(), custom_saber_opt.as_ref().map(|custom| custom.trails[1].as_slice()))];

        // Cut effects and flying texts (like in Beat Saber).

        let burn_marks = BurnMarkShared::new(&output_device);
        let cut_fx = CutFx::new(&mut model_reg, models_opt.as_ref(), &burn_marks, [color_l, color_r]);
        let flying_texts = FlyingTexts::new(&mut model_reg, &ui_loop, floor_type);

        // Pause menu with pointer (like in Beat Saber).

        let pause_action = Arc::new(AtomicU8::new(PAUSE_ACTION_NONE));
        let pause_song_name = song_info.get_title().to_string();
        let pause_author = song_info.get_author().to_string();
        let pause_beatmap_opt = song_info.get_beatmap_infos().get(param.beatmap_info_index);
        let pause_difficulty = pause_beatmap_opt.map_or("", |beatmap_info| difficulty_name(beatmap_info.get_difficulty())).to_string();
        let pause_characteristic = pause_beatmap_opt.map_or("Standard", |beatmap_info| beatmap_info.get_characteristic()).to_string();
        let pause_cover_opt = super::menu::last_level_cover();

        // 100 x 24 units (+ 2 x 2 units, see PauseWindow) at 10 px per unit.
        let pause_window = model_reg.create(WindowParam::new(1020, 260, {
            let pause_action = Arc::clone(&pause_action);

            move || {
                let window = PauseWindow::new().unwrap();
                slintimpl::WindowUtil::set_ui_fx(&window); // Hover haptics and click sounds (Beat Saber: VRInputModule, BasicUIAudioManager).
                window.set_song_name(pause_song_name.into());
                window.set_author(pause_author.into());
                window.set_difficulty(pause_difficulty.into());
                window.set_characteristic(pause_characteristic.into());

                if let Some(cover) = pause_cover_opt {
                    window.set_cover_img(slintimpl::Image::from_rgba8(cover));
                    window.set_has_cover(true);
                }

                window.on_continue_clicked({
                    let pause_action = Arc::clone(&pause_action);
                    move || pause_action.store(PAUSE_ACTION_CONTINUE, Ordering::Relaxed)
                });

                window.on_restart_clicked({
                    let pause_action = Arc::clone(&pause_action);
                    move || pause_action.store(PAUSE_ACTION_RESTART, Ordering::Relaxed)
                });

                window.on_menu_clicked({
                    let pause_action = Arc::clone(&pause_action);
                    move || pause_action.store(PAUSE_ACTION_MENU, Ordering::Relaxed)
                });

                window
            }
        }));

        // Beat Saber: PauseMenu Wrapper/MenuWrapper at (0, 1.3, 2), its Canvas (scale 0.02,
        // CurvedCanvasSettings radius 150 units = 3 m) 0.25 m higher, the MainBar 5 units below
        // the canvas center: the bar's center at 1.45 m, 2 m in front of the player.
        pause_window.set_visible(false);
        pause_window.set_scale(1020.0 * PAUSE_UNIT / 10.0, 260.0 * PAUSE_UNIT / 10.0);
        pause_window.set_curve_radius(150.0 * PAUSE_UNIT);
        pause_window.set_pos(&Vector3::new(0.0, 2.0, 1.45 + 12.0 * PAUSE_UNIT - 13.0 * PAUSE_UNIT));

        // Circle of the resume animation (see pausefx).
        let resume_window = model_reg.create(WindowParam::new(200, 200, || ResumeCircleWindow::new().unwrap()));
        resume_window.set_visible(false);
        resume_window.set_scale(pausefx::RESUME_CIRCLE_SIZE, pausefx::RESUME_CIRCLE_SIZE);
        resume_window.set_pos(&Vector3::from(pausefx::RESUME_CIRCLE_POS));
        let resume_window_weak = resume_window.as_weak::<ResumeCircleWindow>();

        let pause_window_weak = pause_window.as_weak::<PauseWindow>();

        let pointer = model_reg.create(PointerParam::new(&POINTER_COLOR));
        pointer.set_visible(false);

        let laser = model_reg.create(TubeLightParam::new());
        laser.set_visible(false);

        let cursor = model_reg.create(TubeLightParam::new());
        cursor.set_visible(false);

        // Hit sounds (imported from the own Beat Saber installation, see tools/bs_env_import).

        // Beat Saber's low-pass filter (head in a wall) is on the audio listener: it muffles the song
        // and all effects.
        let lowpass = AudioLowPassHandle::new();

        let hit_sounds_opt = crate::environment::find_sounds_dir().and_then(|dir| HitSoundBank::load(&dir)).map(|bank| {
            let settings = Settings::get();
            let (input, handle) = bank.create(settings.sfx_volume / 0.7 * settings.volume); // Beat Saber's default effects volume is 0.7.
            handle.set_timestamp(audio_engine.add(AudioLowPass::new(input, &lowpass, 1.0)));
            (bank, handle)
        });

        // Note spawn flash and beat lines (BeatEffectSpawner, BeatLineManager): all notes, bombs,
        // chain heads and links.
        let beat_notes: Vec<BeatNote> = cube_infos.iter().map(|info| BeatNote {
            time: info.ts,
            spawn_time: info.ts_spawn,
            jv_opt: info.jv_opt,
            start_x: info.spawn.start_x,
            end_x: info.spawn.end_x,
            before_y: info.spawn.before_y,
            color_opt: Some(info.color.0),
            hidden: info.visual == NoteVisual::Ghost,
        }).chain(link_infos.iter().map(|info| BeatNote {
            time: info.ts,
            spawn_time: info.ts_spawn,
            jv_opt: None,
            start_x: info.spawn.start_x,
            end_x: info.spawn.end_x,
            before_y: info.spawn.before_y,
            color_opt: Some(info.color.0),
            hidden: info.visual == NoteVisual::Ghost,
        })).chain(bomb_infos.iter().map(|info| BeatNote {
            time: info.ts,
            spawn_time: info.ts_spawn,
            jv_opt: info.jv_opt,
            start_x: info.spawn.start_x,
            end_x: info.spawn.end_x,
            before_y: info.spawn.before_y,
            color_opt: None,
            hidden: false,
        })).collect();
        // BeatmapCharacteristicExtensions.ContainsRotationEvents.
        let has_rotation_events = matches!(beatmap_info.get_characteristic(), "90Degree" | "360Degree");
        let beat_fx = BeatFx::new(&mut model_reg, beat_notes, settings.hide_note_spawn_effect, short_beat_effect, has_rotation_events);

        // Setup render graph.

        let rgb = RenderGraphBuilder::new(asset_mgr, output_device, Arc::clone(&stats));

        if let Some(fog) = &fog_opt {
            let _fog_renderer: Rc<FogRenderer> = rgb
                .create_node()
                .build_with_param(Rc::clone(fog));
        }

        let _burn_mark_renderer: Rc<BurnMarkRenderer> = rgb
            .create_node()
            .build_with_param(burn_marks);

        let model_renderer: Rc<ModelRenderer> = rgb
            .create_node()
            .build_with_param(model_reg);

        let rg = rgb.build(model_renderer.get_out("out_color"));

        // Setup audio.

        cfg_select! {
            feature = "test" => {
                let test = param.test;
            },
            _ => {
                let test = false;
            },
        }

        // Song speed modifiers (GameplayModifiers.songSpeedMul): the song time runs faster or
        // slower, so the notes move faster or slower in real time (same jump distance).
        // Beat Saber GameplayCoreInstaller: the practice speed replaces the one of the modifiers.
        let song_speed = if param.practice { param.practice_speed } else { modifiers.song_speed() };

        // Length of the song (Beat Saber: AudioClip.length): song progress of the HUD and the end
        // of the level.

        let song_length_opt = if !test {
            param.asset_mgr.open(song_info.get_song_filename()).ok().and_then(|asset_file| {
                let mut data = Vec::new();
                asset_file.read().ok()?.read_to_end(&mut data).ok()?;
                ogg_vorbis_length(&data)
            })
        } else {
            None
        };

        if let Some(env) = env_opt.as_mut() && let Some(song_length) = song_length_opt {
            env.set_song_end(song_length);
        }

        let song_duration = song_length_opt.unwrap_or(song_duration);
        hud.set_song_time(song_start, song_duration);

        let audio_info_opt = if !test {
            let asset_file = param.asset_mgr.open(song_info.get_song_filename()).map_err(|e| format!("Unable to open audio file: {:?}", e))?; // TODO: instead of debug, use display trait for formatting error msg?

            let (input, handle) = AudioFile::new(asset_file);
            // Practice: the song starts at its start time (the skip counts played, stretched time).
            let input = input.with_speed(song_speed).with_start(audio_start / song_speed);
            let (input, loudness) = AudioLoudness::new(input);
            let (input, pitch) = AudioPitch::new(input);
            // Beat Saber: AudioSource.GetSpectrumData of the song (after its pitch, before the mixer).
            let (input, spectrum) = AudioSpectrum::new(input);
            let input = AudioLowPass::new(input, &lowpass, crate::audio::MUSIC_GAIN * Settings::get().volume * song_info.get_music_gain());
            let (input, gain) = AudioVolume::new(input, 1.0);
            let ts = audio_engine.add(input);

            let audio_info = AudioInfo {
                handle,
                speed: song_speed,
                ts,
                lowpass: lowpass.clone(),
                pitch,
                gain,
                loudness_opt: Settings::get().adaptive_sfx.then_some(loudness),
                sfx_gain: Cell::new(1.0),
                spectrum,
            };

            Some(audio_info)
        } else {
            None
        };

        let env_song_audio_opt = if test {
            None
        } else {
            env_song_clips_opt.map(|(state, clips)| EnvSongAudio::new(state, clips, &audio_engine, &lowpass))
        };

        let mut game_stats = GameStats::new(hit_sounds_opt, cut_fx, flying_texts);
        game_stats.scoring.set_modifiers(modifiers.clone());

        // Maximum score of the level for the result rank (notes and chain links, no bombs).
        let level_notes: Vec<(f32, u32)> = cube_infos.iter().map(|cube_info| (cube_info.ts, cube_info.score_def.max())).chain(link_infos.iter().map(|link_info| (link_info.ts, ScoreDef::CHAIN_LINK.max()))).collect();
        game_stats.scoring.set_level_notes(&level_notes);
        game_stats.note_mods = NoteMods {
            scale: modifiers.notes_uniform_scale(),
            pro_mode: modifiers.is_on(crate::modifiers::Modifier::ProMode),
            cut_angle_tolerance: modifiers.cut_angle_tolerance(),
        };
        game_stats.song_speed = song_speed;
        game_stats.song_start = audio_start;
        game_stats.height_walls = obstacle_infos.iter().filter(|obstacle_info| obstacle_info.top_layer).map(|obstacle_info| (obstacle_info.ts_start, obstacle_info.ts_start + obstacle_info.duration)).collect();


        let inner = Inner {
            start: true,
            level_load: Instant::now(),
            spectrogram: SpectrogramData::new(),
            spectrogram_instant: Instant::now(),
            env_song_audio_opt,
            hand_distance: Default::default(),
            stats_recorded: false,
            #[cfg(feature = "test")]
            start_time: Instant::now(),
            alive_objs: Vec::new(),
            cube_range_end: 0,
            obstacle_range_end: 0,
            bomb_range_end: 0,
            link_range_end: 0,
            arc_range_end: 0,
            prev_audio_ts: 0.0, // TODO: is this correct to default it to 0?
            pause_control: pausefx::PauseControl::new(settings.pause_long_press.then_some(crate::settings::PAUSE_LONG_PRESS_DURATION)),
            paused: false,
            failed: false,
            fail_start_opt: None,
            dissolve_elapsed: 0.0,
            resume_start_opt: None,
            env_opt,
            saber_fxs,
            game_stats,
            beat_fx,
            hud,
            move_back_wall_opt,
            hud_fps: 0,
        };
        
        Ok(Self {
            ui_loop: ui_loop.clone(),
            song_asset_mgr: Arc::clone(&param.asset_mgr),
            beatmap_info_index: param.beatmap_info_index,
            // Beat Saber: only No Fail continues at zero energy (noFailOn0Energy), also in the practice.
            no_fail: settings.no_fail,
            auto_restart: settings.auto_restart,
            song_start: audio_start,
            practice_start: param.practice_start,
            practice_speed: param.practice_speed,
            practice: param.practice,
            pause_window,
            pause_window_weak,
            resume_window,
            resume_window_weak,
            pause_action,
            pointer,
            laser,
            cursor,
            jump_def,
            cube_infos,
            obstacle_infos,
            bomb_infos,
            link_infos,
            arc_infos,
            perf_hud_weak,
            song_duration,
            song_length_opt,
            audio_latency,
            stats,
            song_title: song_info.get_title().to_string(),
            song_author: song_info.get_author().to_string(),
            difficulty,
            saber_l,
            saber_r,
            rg,
            audio_info_opt,
            inner: RefCell::new(inner),
        })
    }

    // Level failed: the objects move on and dissolve (Beat Saber: BeatmapObjectManager.
    // DissolveAllObjects), after DISSOLVE_DURATION they are gone. Nothing is cut or scored.
    fn dissolve_objs(&self, inner: &mut Inner, audio_ts: f32, elapsed: f32, scene_input: &SceneInput) {
        let ts_diff = (elapsed - inner.dissolve_elapsed).max(0.0);
        inner.dissolve_elapsed = elapsed;

        let alive_objs = &mut inner.alive_objs;
        let game_stats = &mut inner.game_stats;
        let mut i = 0;

        while i < alive_objs.len() {
            let result = if elapsed < DISSOLVE_DURATION {
                alive_objs[i].dissolve(audio_ts, ts_diff, scene_input, game_stats, elapsed)
            } else {
                // NoteController/ObstacleController/SliderController.DissolveCoroutine: done
                // after the duration (noteDidDissolveEvent, the object is despawned).
                alive_objs[i].set_hidden(true);
                UpdateResult::Remove
            };

            match result {
                UpdateResult::Keep => {
                    i += 1;
                },
                UpdateResult::Remove => {
                    alive_objs.swap_remove(i);
                },
                UpdateResult::Replace(mut new_alive_objs) => {
                    alive_objs.swap_remove(i);
                    alive_objs.append(&mut new_alive_objs);
                },
            }
        }
    }

    fn update_objs(&self, inner: &mut Inner, audio_ts: f32, scene_input: &SceneInput) {
        let alive_objs = &mut inner.alive_objs;

        // Spawn incoming objects. Their jump and height is fixed with the current jump offset
        // (BeatmapObjectSpawnMovementData, GetGravityBase and GetObstacleSpawnData at the spawn).

        let jump_offset_y = inner.game_stats.jump_offset_y;

        let cube_infos = &self.cube_infos;
        let cube_range_end = &mut inner.cube_range_end;

        let obstacle_infos = &self.obstacle_infos;
        let obstacle_range_end = &mut inner.obstacle_range_end;

        let bomb_infos = &self.bomb_infos;
        let bomb_range_end = &mut inner.bomb_range_end;

        if self.audio_info_opt.is_some() {
            // Handle cubes.

            for i in *cube_range_end..cube_infos.len() {
                let cube_info = &cube_infos[i];

                if cube_info.ts_spawn <= audio_ts {
                    let obj = CubeObj::new(Rc::clone(cube_info), jump_offset_y, #[cfg(feature = "test")] false);
                    alive_objs.push(Box::new(obj));
                    inner.game_stats.scoring.note_spawned(cube_info.ts);

                    *cube_range_end = i + 1;
                } else {
                    break;
                }
            }

            // Handle obstacles.

            for i in *obstacle_range_end..obstacle_infos.len() {
                let obstacle_info = &obstacle_infos[i];

                if obstacle_info.ts_spawn <= audio_ts {
                    let obj = ObstacleObj::new(Rc::clone(obstacle_info), jump_offset_y, #[cfg(feature = "test")] false);
                    alive_objs.push(Box::new(obj));

                    *obstacle_range_end = i + 1;
                } else {
                    break;
                }
            }

            // Handle bombs.

            for i in *bomb_range_end..bomb_infos.len() {
                let bomb_info = &bomb_infos[i];

                if bomb_info.ts_spawn <= audio_ts {
                    let obj = BombObj::new(Rc::clone(bomb_info), jump_offset_y, #[cfg(feature = "test")] false);
                    alive_objs.push(Box::new(obj));
                    inner.game_stats.scoring.note_spawned(bomb_info.ts);

                    *bomb_range_end = i + 1;
                } else {
                    break;
                }
            }

            // Handle chain links.

            for i in inner.link_range_end..self.link_infos.len() {
                let link_info = &self.link_infos[i];

                if link_info.ts_spawn <= audio_ts {
                    alive_objs.push(Box::new(LinkObj::new(Rc::clone(link_info), jump_offset_y)));
                    inner.game_stats.scoring.note_spawned(link_info.ts);
                    inner.link_range_end = i + 1;
                } else {
                    break;
                }
            }

            // Handle arcs.

            for i in inner.arc_range_end..self.arc_infos.len() {
                let arc_info = &self.arc_infos[i];

                if arc_info.ts_spawn <= audio_ts {
                    alive_objs.push(Box::new(ArcObj::new(Rc::clone(arc_info), jump_offset_y)));
                    inner.arc_range_end = i + 1;
                } else {
                    break;
                }
            }
        } else {
            #[cfg(feature = "test")]
            {
                let mut count_info = CountInfo {
                    cube: 0,
                    obstacle: 0,
                    bomb: 0,
                };

                for obj in alive_objs.iter() {
                    match obj.get_type() {
                        ObjType::Cube => count_info.cube += 1,
                        ObjType::Obstacle => count_info.obstacle += 1,
                        ObjType::Bomb => count_info.bomb += 1,
                    }
                }

                // Handle cubes.

                if count_info.cube == 0 && *cube_range_end < cube_infos.len() {
                    let cube_info = &cube_infos[*cube_range_end];

                    let obj = CubeObj::new(Rc::clone(cube_info), jump_offset_y, true);
                    alive_objs.push(Box::new(obj));

                    *cube_range_end += 1;
                }

                // Handle obstacles.
                
                if count_info.obstacle == 0 && *obstacle_range_end < obstacle_infos.len() {
                    let obstacle_info = &obstacle_infos[*obstacle_range_end];

                    let obj = ObstacleObj::new(Rc::clone(obstacle_info), jump_offset_y, true);
                    alive_objs.push(Box::new(obj));

                    *obstacle_range_end += 1;
                }

                // Handle bombs.
                
                if count_info.bomb == 0 && *bomb_range_end < bomb_infos.len() {
                    let bomb_info = &bomb_infos[*bomb_range_end];

                    let obj = BombObj::new(Rc::clone(bomb_info), jump_offset_y, true);
                    alive_objs.push(Box::new(obj));

                    *bomb_range_end += 1;
                }
            }
        }

        // Update objects.

        let prev_audio_ts = &mut inner.prev_audio_ts;
        let hud = &mut inner.hud;
        let game_stats = &mut inner.game_stats;

        let ts_diff = audio_ts - *prev_audio_ts;

        game_stats.jv = self.jump_def.at(audio_ts);
        if let Some(head) = scene_input.head_pos_opt {
            game_stats.head = nm::from_game([head.x, head.y, head.z]);
            game_stats.head_pose = (head, scene_input.head_rot_opt.unwrap_or(game_stats.head_pose.1));
        }

        game_stats.song_time = audio_ts;
        game_stats.update_sabers(scene_input);
        let mut i = 0;

        while i < alive_objs.len() {
            let obj = &mut alive_objs[i];

            match obj.update(audio_ts, ts_diff, scene_input, game_stats) {
                UpdateResult::Keep => {
                    i += 1;
                },
                UpdateResult::Remove => {
                    alive_objs.swap_remove(i);
                },
                UpdateResult::Replace(mut new_alive_objs) => {
                    alive_objs.swap_remove(i);
                    alive_objs.append(&mut new_alive_objs);
                },
            }
        }

        // Cuts (Beat Saber: CuttingManager, NoteCutter.Cut): first all notes of the left saber, then
        // the ones of the right one, each in the order of the distance to the previous blade top.

        for index in 0..2 {
            let Some(top) = game_stats.get_cut_rect(index).and(game_stats.movements[index].prev()).map(|sample| sample.top) else {
                continue;
            };

            let mut order: Vec<(f32, usize)> = alive_objs.iter().enumerate().filter_map(|(i, obj)| {
                obj.cut_target().map(|(pos, radius)| (cut_order(&top, &pos, radius), i))
            }).collect();
            order.sort_by(|a, b| a.0.total_cmp(&b.0));

            let mut removed = Vec::new();
            let mut added = AliveObjs::new();

            for (_, i) in order {
                match alive_objs[i].cut(index, scene_input, game_stats) {
                    UpdateResult::Keep => (),
                    UpdateResult::Remove => removed.push(i),
                    UpdateResult::Replace(mut new_alive_objs) => {
                        removed.push(i);
                        added.append(&mut new_alive_objs);
                    },
                }
            }

            removed.sort_unstable();

            for i in removed.into_iter().rev() {
                alive_objs.swap_remove(i);
            }

            alive_objs.append(&mut added);
        }

        // Head in walls (Beat Saber: the song is muffled with a low-pass filter).

        game_stats.update_head_in_obstacles();

        if let Some(audio_info) = &self.audio_info_opt {
            audio_info.lowpass.set_target(if game_stats.is_head_in_obstacle() { LOWPASS_MUFFLED } else { LOWPASS_NORMAL });
        }

        // Score (post swing rating), effects and HUD.

        game_stats.update_effects(audio_ts);

        if game_stats.is_changed() {
            hud.set_values(game_stats.get_scoring(), self.no_fail);
        }

        // Ring of the multiplier (Beat Saber: ScoreMultiplierUIController): empty when the
        // multiplier increases, then it follows the progress (lerp with 4 * dt per frame).

        if let Some(ring) = game_stats.update_multiplier_ring() {
            hud.set_ring(ring);
        }

        hud.update(game_stats.dt);

        // Song time (once per second).

        // Beat Saber: SongProgressUIController, the song time up to the length of the song.
        let second = audio_ts.clamp(0.0, self.song_duration) as u32;
        if second != prev_audio_ts.clamp(0.0, self.song_duration) as u32 {
            hud.set_song_time(audio_ts, self.song_duration);
        }

        *prev_audio_ts = audio_ts;
    }

    // Beat Saber: SoloFreePlayFlowCoordinator.ProcessLevelCompletionResultsAfterLevelDidFinish,
    // PlayerAllOverallStatsData.UpdateSoloFreePlayOverallStatsData (cleared, failed, and quit or
    // restarted from the pause menu).
    fn record_stats(&self, inner: &mut Inner, end_state: crate::playerstats::LevelEndState) {
        if inner.stats_recorded {
            return;
        }
        inner.stats_recorded = true;

        let scoring = inner.game_stats.get_scoring();
        crate::playerstats::update_solo(&crate::playerstats::LevelCompletion {
            end_state,
            good_cuts: scoring.good_cuts,
            bad_cuts: scoring.bad_cuts,
            missed_cuts: scoring.misses,
            modified_score: scoring.get_modified_score(self.no_fail),
            full_combo: scoring.is_full_combo(self.no_fail),
            end_song_time: inner.prev_audio_ts,
            song_speed: inner.game_stats.song_speed,
            hand_distance: inner.hand_distance.total(),
            total_cut_score: 0,
        });
    }

    // Results of the level for the menu (like in Beat Saber).
    fn create_results(&self, inner: &Inner) -> LevelResults {
        let scoring = inner.game_stats.get_scoring();
        let (accuracy, _) = scoring.get_rank(self.no_fail);
        let rank = scoring.get_result_rank(self.no_fail);

        LevelResults {
            cleared: !inner.failed,
            title: self.song_title.clone(),
            artist: self.song_author.clone(),
            difficulty: self.difficulty,
            practice: self.practice,
            practice_start: self.practice_start,
            practice_speed: self.practice_speed,
            score: scoring.get_modified_score(self.no_fail),
            rank,
            good_cuts: scoring.good_cuts,
            notes: scoring.good_cuts + scoring.bad_cuts + scoring.misses,
            max_combo: scoring.max_combo,
            full_combo: scoring.is_full_combo(self.no_fail),
            accuracy,
            bad_cuts: scoring.bad_cuts,
            misses: scoring.misses,
            asset_mgr: Arc::clone(&self.song_asset_mgr),
            beatmap_info_index: self.beatmap_info_index,
        }
    }

    fn pause(&self, scene_mgr: &SceneManager, inner: &mut Inner, failed: bool) {
        inner.paused = true;
        inner.pause_control.paused(inner.level_load.elapsed().as_secs_f32());
        inner.hand_distance.pause();

        // Paused again in the resume animation.
        inner.resume_start_opt = None;
        self.resume_window.set_visible(false);
        inner.failed = failed;

        if let Some(song_audio) = &inner.env_song_audio_opt {
            song_audio.pause();
        }

        if let Some(env) = inner.env_opt.as_mut() {
            env.set_paused(true);
        }

        if let Some(audio_info) = &self.audio_info_opt {
            audio_info.handle.pause();
        }

        inner.game_stats.pause();

        for saber_fx in inner.saber_fxs.iter_mut() {
            saber_fx.update(None);
        }

        // Beat Saber: PauseController.Pause, HideAllBeatmapObjects(true).
        for obj in inner.alive_objs.iter() {
            obj.set_hidden(true);
        }

        self.ui_loop.add_callback({
            let window_weak = self.pause_window_weak.clone();

            move || {
                if let Some(window) = window_weak.upgrade() {
                    window.set_heading(if failed { "LEVEL FEHLGESCHLAGEN" } else { "PAUSE" }.into());
                    window.set_can_continue(!failed);
                }
            }
        });

        // The trigger is still pressed: the pointer clicks only after it was released.

        scene_mgr.get_ui_subr().reset();
        self.pause_window.set_visible(true);
    }

    // Beat Saber: StandardLevelFailedController.LevelFailedCoroutine (FailStopSong, DissolveAllObjects,
    // LevelFailedTextEffect, results after 2 s).
    fn fail(&self, inner: &mut Inner) {
        inner.paused = true;
        inner.failed = true;
        inner.fail_start_opt = Some(Instant::now());

        // EnvironmentStartEndSongAudioEffect.HandleLevelFailed: a failed clip or the clip stops.
        if let Some(song_audio) = inner.env_song_audio_opt.as_mut() {
            let random = inner.prev_audio_ts.to_bits().wrapping_mul(2_654_435_761) >> 8;
            let action = song_audio.state.failed(random);
            song_audio.apply(action);
        }

        // The song isn't stopped at once: AudioPitchGainEffect lowers pitch and volume over 2 s
        // (see update and pausefx::fail_pitch_gain), then the song stops.

        // The sabers and their trails stay (only GamePause disables the sabers).
        inner.game_stats.fail();

        // BeatmapObjectManager.DissolveAllObjects: the objects dissolve (see dissolve_objs), no
        // more are spawned (BeatmapObjectSpawnController.StopSpawning).
        inner.dissolve_elapsed = 0.0;

        // GameSongController.FailStopSong: the lights go off, the events of the map stop.
        let fail_ts = inner.prev_audio_ts;
        if let Some(env) = inner.env_opt.as_mut() {
            env.fail_stop(fail_ts);
        }

        self.ui_loop.add_callback({
            let window_weak = self.pause_window_weak.clone();

            move || {
                if let Some(window) = window_weak.upgrade() {
                    window.set_heading("LEVEL FEHLGESCHLAGEN".into());
                    window.set_can_continue(false);
                    window.set_level_failed(true);
                }
            }
        });

        self.pause_window.set_visible(true);
    }

    // Beat Saber: PauseController.Resume, the objects are shown again (HideAllBeatmapObjects(false)),
    // the menu goes and the resume animation starts (PauseMenuManager.StartResumeAnimation, the
    // pointer is disabled); the game goes on at its end (finish_resume).
    fn resume(&self, scene_mgr: &SceneManager, inner: &mut Inner) {
        self.pause_window.set_visible(false);
        self.laser.set_visible(false);
        self.cursor.set_visible(false);
        scene_mgr.get_ui_subr().reset();

        for obj in inner.alive_objs.iter() {
            obj.set_hidden(false);
        }

        if let Some(env) = inner.env_opt.as_mut() {
            env.set_paused(false);
        }

        inner.resume_start_opt = Some(Instant::now());
        inner.pause_control.resuming(inner.level_load.elapsed().as_secs_f32());
        self.resume_window.set_opacity(0.0);
        self.resume_window.set_visible(true);
    }

    // Beat Saber: PauseController.HandlePauseMenuManagerDidFinishResumeAnimation -> GamePause.Resume
    // (song, sabers, score); the menu controllers go (PauseMenuManager.HandleResumeFromPauseAnimationDidFinish).
    fn finish_resume(&self, inner: &mut Inner) {
        inner.resume_start_opt = None;
        inner.paused = false;
        inner.pause_control.resumed(inner.level_load.elapsed().as_secs_f32());

        if let Some(song_audio) = &inner.env_song_audio_opt {
            song_audio.resume();
        }

        self.resume_window.set_visible(false);
        self.pointer.set_visible(false);
        self.laser.set_visible(false);
        self.cursor.set_visible(false);

        inner.game_stats.resume();

        if let Some(audio_info) = &self.audio_info_opt && !inner.start {
            audio_info.handle.play();
        }
    }

    // Resume animation (pausefx::resume_circle), true at its end.
    fn update_resume(&self, inner: &mut Inner) -> bool {
        let Some(resume_start) = inner.resume_start_opt else {
            return false;
        };

        let elapsed = resume_start.elapsed().as_secs_f32();

        if elapsed >= pausefx::RESUME_DURATION {
            self.finish_resume(inner);
            return true;
        }

        let (alpha, fill) = pausefx::resume_circle(elapsed);
        self.resume_window.set_opacity(alpha);

        self.ui_loop.add_callback({
            let window_weak = self.resume_window_weak.clone();

            move || {
                if let Some(window) = window_weak.upgrade() {
                    window.set_fill(fill);
                }
            }
        });

        false
    }

    fn update_saber(saber: &Saber, pose_opt: &Option<&dyn ScenePose>) {
        if let Some(pose) = pose_opt && pose.get_render() {
            saber.set_visible(SaberVisibility::HandleRay);
            saber.set_pos(pose.get_pos());
            saber.set_rot(pose.get_rot());
        } else {
            saber.set_visible(SaberVisibility::Hidden);
        }
    }
}

impl Scene for Game {
    fn update(&self, scene_mgr: &SceneManager, scene_input: &SceneInput) {
        crate::output::set_gameplay_active(true); // Foveated rendering level (gameplay or menu).

        let inner = &mut *self.inner.borrow_mut();
        let mut done = false;
        let mut results = false; // Show the results in the menu (end of the level, or failed).

        // Pause menu (Beat Saber: menu button, here the X button; the trigger doesn't pause).

        // The buttons of the menu work 0.05 s after the last change (canChangePauseState).
        let now = inner.level_load.elapsed().as_secs_f32();
        let action = self.pause_action.swap(PAUSE_ACTION_NONE, Ordering::Relaxed);
        let action = if inner.failed || inner.pause_control.can_change(now) { action } else { PAUSE_ACTION_NONE };

        match action {
            _ if scene_mgr.in_transition() => (), // The level is left (the scene fades out).
            PAUSE_ACTION_CONTINUE if inner.paused && !inner.failed && inner.resume_start_opt.is_none() => {
                self.resume(scene_mgr, inner);
            },
            PAUSE_ACTION_RESTART => {
                if let Some(audio_info) = &self.audio_info_opt {
                    audio_info.handle.pause();
                }

                let end_state = if inner.failed { crate::playerstats::LevelEndState::Failed } else { crate::playerstats::LevelEndState::Incomplete };
                self.record_stats(inner, end_state);

                match SongInfo::load(Arc::clone(&self.song_asset_mgr)) {
                    Ok(song_info) => {
                        scene_mgr.start_transition(TRANSITION_START_LEVEL, GameParam::new(Arc::clone(&self.song_asset_mgr), song_info, self.beatmap_info_index, #[cfg(feature = "test")] false).with_practice(self.practice).with_practice_start_speed(self.practice, self.practice_start, self.practice_speed));
                    },
                    Err(_) => done = true,
                }
            },
            PAUSE_ACTION_MENU => {
                done = true;
                results = inner.failed;
            },
            _ => (),
        }

        let pause_button = !scene_mgr.in_transition() && [scene_input.pose_l_opt, scene_input.pose_r_opt].into_iter().flatten().any(|pose| pose.get_pause_button());

        // Beat Saber "Pausedrücken-Dauer": Sofort pauses on the press, Lang after the button is held
        // 0.75 s (GameCoreSceneSetup, PauseButtonResponse), also in the resume animation. In the pause
        // menu the button continues.
        let button_action = inner.pause_control.update_button(pause_button, now);
        if !inner.failed {
            match button_action {
                pausefx::MenuButtonAction::Pause => self.pause(scene_mgr, inner, false),
                pausefx::MenuButtonAction::Continue => self.resume(scene_mgr, inner),
                pausefx::MenuButtonAction::None => (),
            }
        }

        // MoveBackWall.Update, also in the pause.
        if let (Some(wall), Some(head)) = (&inner.move_back_wall_opt, scene_input.head_pos_opt) {
            wall.update(nm::from_game([head.x, head.y, head.z])[2]);
        }

        // Beat Saber: PauseController.HandleSystemStateChange, the level pauses when the input
        // focus is lost (system menu, headset taken off).
        if !scene_input.focused && !inner.failed && inner.pause_control.state != pausefx::PauseState::Paused && !scene_mgr.in_transition() {
            self.pause(scene_mgr, inner, false);
        }

        // Level failed (energy reached zero), unless No Fail is enabled (Beat Saber:
        // StandardLevelGameplayManager.HandleGameEnergyDidReach0). StandardLevelFailedController:
        // the song stops, the objects go, "level failed" is shown, after 2 s the results.

        if !inner.paused && !inner.failed && !self.no_fail && inner.game_stats.get_scoring().reached_zero_energy {
            self.fail(inner);
        }

        if let Some(fail_start) = inner.fail_start_opt {
            let elapsed = fail_start.elapsed().as_secs_f32();

            // GameSongController.FailStopSong: AudioPitchGainEffect, then the song stops.
            if let Some(audio_info) = &self.audio_info_opt {
                let (pitch, gain) = pausefx::fail_pitch_gain(elapsed);
                audio_info.pitch.set(pitch);
                audio_info.gain.set(gain);

                if elapsed >= pausefx::FAIL_EFFECT_DURATION {
                    audio_info.handle.pause();
                }
            }

            // The environment goes on (rings), its events stay stopped (EnvRuntime::fail_stop).
            let ts = inner.prev_audio_ts + elapsed;

            // The objects move on and dissolve.
            self.dissolve_objs(inner, ts, elapsed, scene_input);

            // The sabers and the effects go on.
            Self::update_saber(&self.saber_l, &scene_input.pose_l_opt);
            Self::update_saber(&self.saber_r, &scene_input.pose_r_opt);

            for (saber_fx, pose_opt) in inner.saber_fxs.iter_mut().zip([scene_input.pose_l_opt, scene_input.pose_r_opt]) {
                saber_fx.update(pose_opt.filter(|pose| pose.get_render()).map(|pose| (pose.get_pos(), pose.get_rot())));
            }

            let dt = inner.game_stats.update_failed(scene_input);
            inner.beat_fx.update_effects(dt);
            inner.hud.update(dt);

            if let Some(env) = inner.env_opt.as_mut() {
                if let Some(head_pos) = scene_input.head_pos_opt {
                    env.set_camera_pose(head_pos, scene_input.head_rot_opt);
                }
                env.update(ts);
            }

            // StandardLevelFailedController: with "Bei Fehlschlag automatisch neu starten" the level
            // restarts instead of the results (levelEndAction Restart).
            if elapsed >= LEVEL_FAILED_DELAY {
                if self.auto_restart {
                    inner.fail_start_opt = None;
                    self.pause_action.store(PAUSE_ACTION_RESTART, Ordering::Relaxed);
                } else {
                    done = true;
                    results = true;
                }
            }
        }

        self.update_resume(inner);

        // Beat Saber AdaptiveSfxVolume.Update: the volume of the effects follows the average
        // momentary loudness of the song (only sent, when it changed by more than 0.1 dB).
        if let Some(audio_info) = &self.audio_info_opt && let Some(loudness) = &audio_info.loudness_opt && let Some(average) = loudness.average() && let Some((_, hit_sounds)) = &inner.game_stats.hit_sounds_opt {
            let gain = adaptive_sfx_gain(average);
            if (20.0 * (gain / audio_info.sfx_gain.get()).log10()).abs() > 0.1 {
                audio_info.sfx_gain.set(gain);
                hit_sounds.set_gain(gain);
            }
        }

        // Beat Saber BasicSpectrogramData: the spectrum of the song, smoothed with Time.deltaTime
        // (it stands still in the pause, AudioListener.pause), once per frame for the renderers.
        if let Some(audio_info) = &self.audio_info_opt && let Some(env) = inner.env_opt.as_ref() && env.has_spectrograms() {
            let now = Instant::now();
            let dt = if inner.paused { 0.0 } else { now.saturating_duration_since(inner.spectrogram_instant).as_secs_f32() };
            inner.spectrogram_instant = now;
            inner.spectrogram.process(&audio_info.spectrum.spectrum(), dt);
            env.set_spectrogram(&inner.spectrogram.processed);
        }

        if !inner.paused {
            if let Some(audio_info) = &self.audio_info_opt {
                // Start audio on first update.
                // TODO: implement lifecycle methods?

                if inner.start {
                    audio_info.handle.play();
                    inner.start = false;
                }

                // Update cubes.

                // End of the level (Beat Saber: GameSongController.LateUpdate, 0.2 s before the end
                // of the song).

                if !scene_mgr.in_transition() && (audio_info.handle.at_eof() || self.song_length_opt.is_some_and(|length| song_did_finish(inner.prev_audio_ts, length, self.audio_latency))) {
                    done = true;
                    results = true;
                } else if let Some(ts) = audio_info.ts.get_timestamp() {
                    // Advance the audio timestamp to the moment when the frame becomes visible:
                    // - Objects are drawn where they are when the user sees them, in sync with the
                    //   audio and with the (predicted) saber poses used for hit detection.
                    // - It removes the scheduling jitter of this call, which would otherwise show up
                    //   as judder of fast moving objects at high refresh rates.

                    let lead = scene_input.display_instant_opt.map_or(0.0, |display_instant| display_instant.saturating_duration_since(Instant::now()).as_secs_f64());
                    // Beat Saber (AudioTimeSyncController.Update): song time = audio time minus the
                    // audio latency of the settings, so a delay of the sound system (Bluetooth
                    // headphones) can be compensated and the cuts match what is heard.
                    let audio_ts = self.song_start + ((ts + lead) * audio_info.speed as f64) as f32 - self.audio_latency; // TODO: or use 64 bit ts?

                    inner.game_stats.song_pos = ts;
                    self.update_objs(inner, audio_ts, scene_input);

                    if let Some(env) = inner.env_opt.as_mut() {
                        if let Some(head_pos) = scene_input.head_pos_opt {
                            env.set_camera_pose(head_pos, scene_input.head_rot_opt);
                        }
                        env.set_jump_offset_y(inner.game_stats.jump_offset_y);
                        env.update(audio_ts);
                    }

                    // EnvironmentStartEndSongAudioEffect.Start / Update (the audio is ready once it
                    // plays).
                    if let Some(song_audio) = inner.env_song_audio_opt.as_mut() {
                        let length = self.song_length_opt.unwrap_or(f32::MAX);
                        let random = (audio_ts.to_bits() ^ 0x9e37_79b9).wrapping_mul(2_654_435_761);
                        if let Some(action) = song_audio.state.update(true, audio_ts, length, random >> 8) {
                            song_audio.apply(action);
                        }
                    }

                    let light5_opt = inner.env_opt.as_ref().map(|env| env.light_state(5));
                    let head_z = inner.game_stats.head[2];
                    inner.beat_fx.update(audio_ts, &inner.game_stats.jv, head_z, light5_opt);
                    inner.beat_fx.update_effects(inner.game_stats.dt);
                }
            } else {
                #[cfg(feature = "test")]
                {
                    if inner.start {
                        inner.start_time = Instant::now();
                        inner.start = false;
                    }

                    let ts = inner.start_time.elapsed().as_secs_f32();
                    self.update_objs(inner, ts, scene_input);
                }
            }

            // Update sabers.

            Self::update_saber(&self.saber_l, &scene_input.pose_l_opt);
            Self::update_saber(&self.saber_r, &scene_input.pose_r_opt);

            // Hand movement for the player statistics (SaberActivityCounter, handlePos).
            let hands = [scene_input.pose_l_opt, scene_input.pose_r_opt].map(|pose_opt| pose_opt.filter(|pose| pose.get_render()).map(|pose| { let p = pose.get_pos(); [p.x, p.y, p.z] }));
            inner.hand_distance.update(inner.level_load.elapsed().as_secs_f32(), hands);

            for (saber_fx, pose_opt) in inner.saber_fxs.iter_mut().zip([scene_input.pose_l_opt, scene_input.pose_r_opt]) {
                saber_fx.update(pose_opt.filter(|pose| pose.get_render()).map(|pose| (pose.get_pos(), pose.get_rot())));
            }

            // Saber clash: rumble like in Beat Saber.

            if inner.game_stats.get_clash().is_some() {
                for index in 0..2 {
                    inner.game_stats.play_haptic(index, HapticPreset::Clash);
                }
            }

            inner.game_stats.update_haptics(scene_input);
        } else {
            // The pause doesn't stop the time (GamePause.Pause: song, sabers, score): the effects
            // which are visible go on until their end.
            if inner.fail_start_opt.is_none() {
                let dt = inner.game_stats.update_paused();
                inner.beat_fx.update_effects(dt);
                inner.hud.update(dt);
            }

            // Pause menu: pointer like in the main menu (none after the level failed).

            if inner.resume_start_opt.is_some() {
                // Resume animation: the menu controllers stay, without pointer (Beat Saber:
                // PauseMenuManager.StartResumeAnimation disables the VRPointer).
                scene_mgr.get_ui_subr().update(&self.saber_l, &self.saber_r, &self.pointer, &self.laser, &self.cursor, &[], scene_input);
                self.laser.set_visible(false);
                self.cursor.set_visible(false);
            } else if inner.fail_start_opt.is_none() {
                scene_mgr.get_ui_subr().update(&self.saber_l, &self.saber_r, &self.pointer, &self.laser, &self.cursor, &[&self.pause_window], scene_input);
            }

            // The click sound of the buttons is the main menu's (BasicUIAudioManager is part of
            // the MainMenu scene), the clicks of the pause menu are dropped.
            let _ = scene_mgr.get_ui_subr().take_clicks();
        }

        // Frame rate above the combo (the render loop counts the frames of each second).

        let fps = self.stats.get_inner().fps;

        if fps != inner.hud_fps {
            inner.hud_fps = fps;

            // Performance display: CPU (update, recording of the render commands), GPU per pass,
            // draw calls and pipeline changes (of the last completed frame).

            let stats = self.stats.get_inner();
            let ms = |us: u32| format!("{:.1}", us as f32 / 1000.0).replace('.', ",");
            // One line per GPU pass (most expensive first), so the user can read what costs the most.
            let mut passes = stats.gpu_passes.iter().zip(stats.gpu_pass_names.iter()).filter(|(_, name)| !name.is_empty()).map(|(us, name)| (*us, name.clone())).collect::<Vec<_>>();
            passes.sort_by(|a, b| b.0.cmp(&a.0));
            let passes = passes.iter().map(|(us, name)| format!("{} {} ms", name, ms(*us))).collect::<Vec<_>>().join("\n");
            // Scene: draw calls and triangles per category, render size per eye and MSAA.
            let k = |n: u32| if n >= 10_000 { format!("{}k", n / 1000) } else { n.to_string() };
            let categories = crate::util::SCENE_CATEGORIES.iter().enumerate()
                .filter(|(index, _)| stats.scene_draws[*index] > 0)
                .map(|(index, name)| format!("{} {}/{}", name, stats.scene_draws[index], k(stats.scene_tris[index])))
                .collect::<Vec<_>>().join(" · ");
            let [width, height, samples] = stats.render_size;
            let perf = format!("CPU {} + {} ms · GPU {} ms\n{} Draws · {} Pipel. · {} außer Sicht · {}x{} {}x MSAA\n{}\n(Draws/Dreiecke) {}", ms(stats.cpu_update), ms(stats.cpu_record), ms(stats.frame_time), stats.draw_calls, stats.pipeline_changes, stats.culled, width, height, samples, passes, categories);
            // Cuts: good, bad by reason (saber, direction, speed), missed, frames without tracking, audio latency.
            let diag = inner.game_stats.cut_diag;
            let perf = format!("{}\nSchnitte {} · falsch: Säbel {} Richtung {} Tempo {} · verpasst {} · ohne Tracking L {} R {} · Audiolatenz {} ms · Soundsystem {}", perf, diag.good, diag.bad_saber, diag.bad_dir, diag.bad_speed, diag.missed, diag.lost_frames[0], diag.lost_frames[1], (self.audio_latency * 1000.0).round() as i32, crate::audio::reported_latency().map_or("?".to_string(), |latency| format!("{} ms", (latency * 1000.0).round() as i32)));

            self.ui_loop.add_callback({
                let perf_hud_weak = self.perf_hud_weak.clone();

                move || {
                    if let Some(window) = perf_hud_weak.upgrade() {
                        window.set_perf(perf.into());
                    }
                }
            });

            inner.hud.set_fps(fps.try_into().unwrap_or(i32::MAX));
        }

        // If we are finished, then go to menu (with the results like in Beat Saber).

        if done && !scene_mgr.in_transition() {
            let end_state = if inner.failed {
                crate::playerstats::LevelEndState::Failed
            } else if results {
                crate::playerstats::LevelEndState::Cleared
            } else {
                crate::playerstats::LevelEndState::Incomplete
            };
            self.record_stats(inner, end_state);

            let menu_param = if results { MenuParam::new().with_results(self.create_results(inner)) } else { MenuParam::new() };

            // MenuTransitionsHelper: the level goes on while it fades out.
            scene_mgr.start_transition(if matches!(end_state, crate::playerstats::LevelEndState::Incomplete) { TRANSITION_LEVEL_QUIT } else { TRANSITION_LEVEL_FINISHED }, menu_param);
        }
    }

    fn get_rg(&self) -> &RenderGraph {
        &self.rg
    }
}

// Movement of a jumping object like in Beat Saber (NoteMovement: NoteFloorMovement, then
// NoteJump), positions and rotations of nm in the space of the game.
struct Jumper {
    jump_offset_y: f32, // [m] Jump offset for the player height, when the object was spawned.
    rot: nm::Quat, // Rotation in the space of Beat Saber, kept after the half of the jump.
}

struct JumpState {
    pos: Vector3<f32>,
    rot: Quaternion<f32>,
    jumping: bool, // In the jump (after the floor movement).
    finished: bool, // The jump is over.
    dist: f32, // [m] Distance to the head along the movement (NoteJump.distanceToPlayer).
    jump_start_dist: f32, // [m] Distance of the jump start (NoteMovement.moveEndPos.z).
}

impl Jumper {
    fn new(jump_offset_y: f32) -> Self {
        Self {
            jump_offset_y,
            rot: nm::Quat::IDENTITY,
        }
    }

    fn update(&mut self, spawn: &nm::NoteSpawn, jv: &nm::JumpValues, song_time: f32, game_stats: &GameStats) -> JumpState {
        let head = game_stats.head;
        let (pos, phase) = spawn.position(jv, song_time, self.jump_offset_y, head[2]);

        let (jumping, finished) = match phase {
            nm::NotePhase::Floor => (false, false),
            nm::NotePhase::Jump(p) => {
                if p < 0.5 {
                    self.rot = spawn.rotation(p, pos, head, nm::up_of(self.rot));
                }

                (true, p >= 1.0)
            },
        };

        JumpState {
            pos: bs_to_game(pos),
            rot: bs_rot_to_game(self.rot),
            jumping,
            finished,
            dist: (pos[2] - head[2]).abs(),
            jump_start_dist: jv.move_end_z(nm::NOTE_Z_OFFSET) + head[2],
        }
    }
}

struct CubeObj {
    cube_info: Rc<CubeInfo>,
    jumper: Jumper,
    voice: HitVoice,
    last_pos: Vector3<f32>,
    missed: bool, // Passed the missed marker (Beat Saber: NoteJump._missedTime), can't be cut.
    cut_pose_opt: Option<(Vector3<f32>, Quaternion<f32>, f32)>, // Can be cut in this frame: pose, distance moved in the frame
    #[cfg(feature = "test")]
    test: bool,
}

// Hit sound voice of a note.
#[derive(Clone, Copy)]
enum HitVoice {
    NotStarted,
    Playing {
        id: u64,
        pitch: f32,
        volume: BeforeCutVolume,
    },
    Done,
}

impl CubeObj {
    fn new(cube_info: Rc<CubeInfo>, jump_offset_y: f32, #[cfg(feature = "test")] test: bool) -> Self {
        cube_info.cube.set_visible(true);

        Self {
            jumper: Jumper::new(jump_offset_y),
            voice: if cube_info.sound.play { HitVoice::NotStarted } else { HitVoice::Done },
            cube_info,
            last_pos: Vector3::new(0.0, 0.0, 0.0),
            missed: false,
            cut_pose_opt: None,
            #[cfg(feature = "test")]
            test,
        }
    }
}

impl Obj for CubeObj {
    fn set_hidden(&self, hidden: bool) {
        self.cube_info.cube.set_visible(!hidden);
    }

    fn dissolve(&mut self, audio_ts: f32, _ts_diff: f32, _scene_input: &SceneInput, game_stats: &mut GameStats, t: f32) -> UpdateResult {
        let cube_info = &self.cube_info;
        let jv = cube_info.jv_opt.unwrap_or(game_stats.jv);
        let state = self.jumper.update(&cube_info.spawn, &jv, audio_ts, game_stats);

        if state.finished {
            cube_info.cube.set_visible(false);
            return UpdateResult::Remove;
        }

        cube_info.cube.set_pos(&state.pos);
        cube_info.cube.set_rot(&state.rot);
        cube_info.cube.set_cutout(dissolve_cutout(&DISSOLVE_CURVE_NOTE, t));
        cube_info.cube.set_arrow_transparency(0.0); // ColorNoteVisuals: the arrow is gone at once.

        UpdateResult::Keep
    }

    fn update(&mut self, audio_ts: f32, _ts_diff: f32, scene_input: &SceneInput, game_stats: &mut GameStats) -> UpdateResult {
        cfg_select! {
            feature = "test" => {
                let test = self.test;
            },
            _ => {
                let test = false;
            },
        }

        // Movement like in Beat Saber, the note is done at the end of its jump.

        let cube_info = &self.cube_info;
        let jv = cube_info.jv_opt.unwrap_or(game_stats.jv);
        let song_time = if !test { audio_ts } else { cube_info.ts };
        let state = self.jumper.update(&cube_info.spawn, &jv, song_time, game_stats);

        if !test {
            if state.finished {
                cube_info.cube.set_visible(false);
                game_stats.release_hit_sound(self.voice);

                if !self.missed {
                    game_stats.miss(&self.last_pos, &cube_info.score_def, cube_info.ts);
                    game_stats.arc_head_event(cube_info.ts, cube_info.note_type, cube_info.grid, false);
                }

                return UpdateResult::Remove;
            }

            // Like in Beat Saber: 0.15 s after its time the note can't be cut anymore and counts
            // as missed, it flies on behind the player.

            if !self.missed && cube_info.ts + MISSED_TIME_OFFSET < audio_ts {
                self.missed = true;
                game_stats.miss(&self.last_pos, &cube_info.score_def, cube_info.ts);
                game_stats.arc_head_event(cube_info.ts, cube_info.note_type, cube_info.grid, false);
            }
        }

        let pos = state.pos;
        cube_info.cube.set_pos(&pos);

        // Pro Mode: the trailing small colliders cover the distance moved since the previous
        // frame (ProModeTrailingCollidersController).
        let frame_move = if self.last_pos.y != 0.0 { (self.last_pos.y - pos.y).max(0.0) } else { 0.0 };
        self.last_pos = pos;

        if arrow_hidden(audio_ts, cube_info.ts, jv.half_jump_duration) {
            cube_info.cube.set_arrow_transparency(0.0);
        } else if cube_info.visual != NoteVisual::Normal && state.jumping {
            cube_info.cube.set_arrow_transparency(cube_info.visual.arrow_transparency(state.dist, state.jump_start_dist));
        }

        let rot = state.rot;
        cube_info.cube.set_rot(&rot);

        let saber_index = match cube_info.note_type {
            NoteType::Left => 0,
            NoteType::Right => 1,
        };

        // Hit sound like in Beat Saber: it is started before the note reaches the player,
        // so the sound of the cut is aligned to the beat. The volume follows the saber
        // speed until the note is cut and fades out after the time of the note.

        if !test {
            self.voice = game_stats.update_hit_sound(self.voice, cube_info, saber_index);
        }

        // GameNoteController: the note can be cut from the start of its jump until it is missed.
        self.cut_pose_opt = (!self.missed && (state.jumping || test)).then_some((pos, rot, frame_move));

        UpdateResult::Keep
    }

    fn cut_target(&self) -> Option<(Vector3<f32>, f32)> {
        self.cut_pose_opt.map(|(pos, _, _)| (pos, NOTE_CUT_RADIUS))
    }

    fn cut(&mut self, index: usize, scene_input: &SceneInput, game_stats: &mut GameStats) -> UpdateResult {
        // Cut detection like in Beat Saber: the area swept by the blade since the previous
        // frame against the note boxes. Good cuts count in the big box, bad cuts (wrong
        // saber, wrong direction or too slow) only in the small box in the center.

        let Some((pos, rot, frame_move)) = self.cut_pose_opt else {
            return UpdateResult::Keep;
        };

        let cube_info = &self.cube_info;
        let jv = cube_info.jv_opt.unwrap_or(game_stats.jv);

        let saber_index = match cube_info.note_type {
            NoteType::Left => 0,
            NoteType::Right => 1,
        };

        if [scene_input.pose_l_opt, scene_input.pose_r_opt][index].is_none() {
            return UpdateResult::Keep;
        }

        let Some(rect) = game_stats.get_cut_rect(index) else {
            return UpdateResult::Keep;
        };

        let (big_box, small_box) = game_stats.note_mods.note_boxes(frame_move, cube_info.any, cube_info.chain_head);

        if !rect.overlaps_box(&pos, &rot, &big_box) && !rect.overlaps_box(&pos, &rot, &small_box) {
            return UpdateResult::Keep;
        }

        let cut_info = rect.calc_cut_info(&pos, &rot, cube_info.any, index == saber_index, game_stats.note_mods.cut_angle_tolerance);
        let good = cut_info.is_good();

        if !good && !rect.overlaps_box(&pos, &rot, &small_box) {
            return UpdateResult::Keep;
        }

        game_stats.play_haptic(index, if !good { HapticPreset::BadCut } else if cube_info.chain_head { HapticPreset::ChainHead } else { HapticPreset::HitNote });

        if good {
            game_stats.good_cut(index, &cut_info, &pos, &rot, self.voice, cube_info);
        } else {
            game_stats.bad_cut(&cut_info, self.voice, &cube_info.score_def, cube_info.ts);
            game_stats.arc_head_event(cube_info.ts, cube_info.note_type, cube_info.grid, false);
        }

        self.voice = HitVoice::Done;

        if cube_info.reduce_debris {
            // Like "Reduce Debris" in Beat Saber: the sliced note vanishes without halves.

            cube_info.cube.set_visible(false);
            return UpdateResult::Remove;
        }

        // Debris like in Beat Saber (NoteDebrisSpawner, NoteDebris): two pieces, cut along
        // the saber plane (with the imported note model).

        let move_vec = Vector3::new(0.0, -jv.njs, 0.0);

        if game_stats.spawn_note_debris(&cut_info, &pos, &rot, &move_vec, cube_info.sound.time_to_next, &cube_info.color, cube_info.chain_head) {
            cube_info.cube.set_visible(false);
            return UpdateResult::Remove;
        }

        // Otherwise the halves of the model fly apart along the cut normal, with a part of
        // the saber movement and of the note movement.

        cube_info.cube.sliced();

        let lifetime = (cube_info.sound.time_to_next + 0.05).clamp(0.2, 2.0);

        let move_dir = Vector3::new(0.0, -1.0, 0.0);
        let projected = cut_info.saber_dir - move_dir * cut_info.saber_dir.dot(move_dir);

        let mut v = projected * (cut_info.saber_speed * DEBRIS_CUT_DIR_MULTIPLIER) + move_vec * DEBRIS_MOVE_SPEED_MULTIPLIER;

        if cut_info.point.z < DEBRIS_UP_DOWN_HEIGHT {
            v.z = v.z.min(0.0);
        } else {
            v.z = v.z.max(0.0);
        }

        let normal = rot * Vector3::unit_x(); // Halves of the note model: split along x.
        let angular = normal.cross(projected) * (DEBRIS_ROTATION / (cube_info.sound.time_to_next * 2.0).max(1.0));

        let new_alive_objs: AliveObjs = vec![
            Box::new(CubeSlicedObj::new(Rc::clone(cube_info), &pos, &rot, false, &(v - normal * DEBRIS_FROM_CENTER_SPEED), &angular, lifetime)),
            Box::new(CubeSlicedObj::new(Rc::clone(cube_info), &pos, &rot, true, &(v + normal * DEBRIS_FROM_CENTER_SPEED), &angular, lifetime)),
        ];

        UpdateResult::Replace(new_alive_objs)
    }

    #[cfg(feature = "test")]
    fn get_type(&self) -> ObjType {
        ObjType::Cube
    }
}

struct CubeSlicedObj {
    cube_info: Rc<CubeInfo>,
    pos: Vector3<f32>,
    rot: Quaternion<f32>,
    right: bool,
    v: Vector3<f32>, // [m/s]
    angular: Vector3<f32>, // [rad/s]
    lifetime: f32, // [s]
    age: f32, // [s]
}

impl CubeSlicedObj {
    fn new(cube_info: Rc<CubeInfo>, pos: &Vector3<f32>, rot: &Quaternion<f32>, right: bool, v: &Vector3<f32>, angular: &Vector3<f32>, lifetime: f32) -> Self {
        Self {
            cube_info,
            pos: *pos,
            rot: *rot,
            right,
            v: *v,
            angular: *angular,
            lifetime,
            age: 0.0,
        }
    }
}

impl Obj for CubeSlicedObj {
    fn set_hidden(&self, hidden: bool) {
        if self.right { self.cube_info.cube.set_visible_r(!hidden) } else { self.cube_info.cube.set_visible_l(!hidden) }
    }

    // Debris isn't a beatmap object, it flies on.
    fn dissolve(&mut self, audio_ts: f32, ts_diff: f32, scene_input: &SceneInput, game_stats: &mut GameStats, _t: f32) -> UpdateResult {
        self.update(audio_ts, ts_diff, scene_input, game_stats)
    }

    fn update(&mut self, _audio_ts: f32, ts_diff: f32, _scene_input: &SceneInput, _game_stats: &mut GameStats) -> UpdateResult {
        let cube_info = &self.cube_info;

        self.age += ts_diff;

        // Handle gravity, position and rotation.

        self.v.z -= G * ts_diff;
        self.pos += self.v * ts_diff;

        let angle = self.angular.magnitude() * ts_diff;
        if angle > 1.0e-6 {
            self.rot = Quaternion::from_axis_angle(self.angular.normalize(), Rad(angle)) * self.rot;
        }

        // Like in Beat Saber, the debris vanishes after its lifetime.

        let visible = self.age < self.lifetime && self.pos.z > -OBJ_SIZE;

        if !self.right {
            if visible {
                cube_info.cube.set_pos_l(&self.pos);
                cube_info.cube.set_rot_l(&self.rot);
            } else {
                cube_info.cube.set_visible_l(false);
            }
        } else {
            if visible {
                cube_info.cube.set_pos_r(&self.pos);
                cube_info.cube.set_rot_r(&self.rot);
            } else {
                cube_info.cube.set_visible_r(false);
            }
        }

        if visible {
            UpdateResult::Keep
        } else {
            UpdateResult::Remove
        }
    }

    #[cfg(feature = "test")]
    fn get_type(&self) -> ObjType {
        ObjType::Cube
    }
}

// Chain link: moves like a note, any cut direction, fixed score.
struct LinkObj {
    link_info: Rc<LinkInfo>,
    jumper: Jumper,
    last_pos: Vector3<f32>,
    missed: bool,
    cut_pose_opt: Option<(Vector3<f32>, Quaternion<f32>)>, // Can be cut in this frame
}

impl LinkObj {
    fn new(link_info: Rc<LinkInfo>, jump_offset_y: f32) -> Self {
        link_info.link.set_visible(true);

        Self {
            link_info,
            jumper: Jumper::new(jump_offset_y),
            last_pos: Vector3::new(0.0, 0.0, 0.0),
            missed: false,
            cut_pose_opt: None,
        }
    }
}

impl Obj for LinkObj {
    fn set_hidden(&self, hidden: bool) {
        self.link_info.link.set_visible(!hidden);
    }

    fn dissolve(&mut self, audio_ts: f32, _ts_diff: f32, _scene_input: &SceneInput, game_stats: &mut GameStats, t: f32) -> UpdateResult {
        let link_info = &self.link_info;
        let jv = game_stats.jv;
        let state = self.jumper.update(&link_info.spawn, &jv, audio_ts, game_stats);

        if state.finished {
            link_info.link.set_visible(false);
            return UpdateResult::Remove;
        }

        link_info.link.set_pos(&state.pos);
        link_info.link.set_rot(&state.rot);
        link_info.link.set_cutout(dissolve_cutout(&DISSOLVE_CURVE_NOTE, t));
        link_info.link.set_arrow_transparency(0.0); // ColorNoteVisuals: the dot is gone at once.

        UpdateResult::Keep
    }

    fn update(&mut self, audio_ts: f32, _ts_diff: f32, scene_input: &SceneInput, game_stats: &mut GameStats) -> UpdateResult {
        let link_info = &self.link_info;
        let jv = game_stats.jv;
        let state = self.jumper.update(&link_info.spawn, &jv, audio_ts, game_stats);

        if state.finished {
            link_info.link.set_visible(false);

            if !self.missed {
                game_stats.link_miss(&self.last_pos, link_info);
            }

            return UpdateResult::Remove;
        }

        // Missed 0.15 s after its time (Beat Saber: BurstSliderGameNoteController.
        // NoteDidPassMissedMarker), it flies on and can't be cut anymore.

        if !self.missed && link_info.ts + MISSED_TIME_OFFSET < audio_ts {
            self.missed = true;
            game_stats.link_miss(&self.last_pos, link_info);
        }

        let pos = state.pos;
        let rot = state.rot;
        link_info.link.set_pos(&pos);
        link_info.link.set_rot(&rot);
        self.last_pos = pos;

        if arrow_hidden(audio_ts, link_info.ts, jv.half_jump_duration) {
            link_info.link.set_arrow_transparency(0.0);
        } else if link_info.visual != NoteVisual::Normal && state.jumping {
            link_info.link.set_arrow_transparency(link_info.visual.arrow_transparency(state.dist, state.jump_start_dist));
        }

        self.cut_pose_opt = (!self.missed && state.jumping).then_some((pos, rot));

        UpdateResult::Keep
    }

    fn cut_target(&self) -> Option<(Vector3<f32>, f32)> {
        self.cut_pose_opt.map(|(pos, _)| (pos, LINK_CUT_RADIUS))
    }

    fn cut(&mut self, index: usize, scene_input: &SceneInput, game_stats: &mut GameStats) -> UpdateResult {
        let Some((pos, rot)) = self.cut_pose_opt else {
            return UpdateResult::Keep;
        };

        let link_info = &self.link_info;
        let jv = game_stats.jv;

        // BurstSliderGameNoteController: the big box is elongated by the distance to the previous link
        // (SetBigCuttableColliderSize) and scaled like the ones of the notes, the small box only by the
        // scale of the note.
        let note_mods = game_stats.note_mods;
        let big_box = LINK_BIG_BOX.elongated(jv.njs * link_info.time_to_prev).scaled(note_mods.box_scale());
        let small_box = LINK_SMALL_BOX.scaled(note_mods.scale);

        let saber_index = match link_info.note_type {
            NoteType::Left => 0,
            NoteType::Right => 1,
        };

        if [scene_input.pose_l_opt, scene_input.pose_r_opt][index].is_none() {
            return UpdateResult::Keep;
        }

        let Some(rect) = game_stats.get_cut_rect(index) else {
            return UpdateResult::Keep;
        };

        if !rect.overlaps_box(&pos, &rot, &big_box) {
            return UpdateResult::Keep;
        }

        let cut_info = rect.calc_cut_info(&pos, &rot, true, index == saber_index, game_stats.note_mods.cut_angle_tolerance);
        let good = cut_info.is_good();

        if !good && !rect.overlaps_box(&pos, &rot, &small_box) {
            return UpdateResult::Keep;
        }

        game_stats.play_haptic(index, if good { HapticPreset::ChainLink } else { HapticPreset::BadCut });

        if good {
            game_stats.link_good_cut(index, &cut_info, &pos, &rot, link_info);
        } else {
            game_stats.link_bad_cut(&cut_info, link_info);
        }

        if link_info.reduce_debris {
            link_info.link.set_visible(false);
            return UpdateResult::Remove;
        }

        link_info.link.sliced();

        // Debris like the notes (Beat Saber: NoteDebrisSpawner, also for the links).

        let move_dir = Vector3::new(0.0, -1.0, 0.0);
        let projected = cut_info.saber_dir - move_dir * cut_info.saber_dir.dot(move_dir);
        let mut v = projected * (cut_info.saber_speed * DEBRIS_CUT_DIR_MULTIPLIER) + move_dir * (jv.njs * DEBRIS_MOVE_SPEED_MULTIPLIER);

        if cut_info.point.z < DEBRIS_UP_DOWN_HEIGHT {
            v.z = v.z.min(0.0);
        } else {
            v.z = v.z.max(0.0);
        }

        let lifetime = (link_info.time_to_next + 0.05).clamp(0.2, 2.0);
        let normal = rot * Vector3::unit_x();
        let angular = normal.cross(projected) * (DEBRIS_ROTATION / (link_info.time_to_next * 2.0).max(1.0));

        let new_alive_objs: AliveObjs = vec![
            Box::new(LinkSlicedObj::new(Rc::clone(link_info), &pos, &rot, false, &(v - normal * DEBRIS_FROM_CENTER_SPEED), &angular, lifetime)),
            Box::new(LinkSlicedObj::new(Rc::clone(link_info), &pos, &rot, true, &(v + normal * DEBRIS_FROM_CENTER_SPEED), &angular, lifetime)),
        ];

        UpdateResult::Replace(new_alive_objs)
    }

    #[cfg(feature = "test")]
    fn get_type(&self) -> ObjType {
        ObjType::Cube
    }
}

struct LinkSlicedObj {
    link_info: Rc<LinkInfo>,
    pos: Vector3<f32>,
    rot: Quaternion<f32>,
    right: bool,
    v: Vector3<f32>, // [m/s]
    angular: Vector3<f32>, // [rad/s]
    lifetime: f32, // [s]
    age: f32, // [s]
}

impl LinkSlicedObj {
    fn new(link_info: Rc<LinkInfo>, pos: &Vector3<f32>, rot: &Quaternion<f32>, right: bool, v: &Vector3<f32>, angular: &Vector3<f32>, lifetime: f32) -> Self {
        Self {
            link_info,
            pos: *pos,
            rot: *rot,
            right,
            v: *v,
            angular: *angular,
            lifetime,
            age: 0.0,
        }
    }
}

impl Obj for LinkSlicedObj {
    fn set_hidden(&self, hidden: bool) {
        if self.right { self.link_info.link.set_visible_r(!hidden) } else { self.link_info.link.set_visible_l(!hidden) }
    }

    // Debris isn't a beatmap object, it flies on.
    fn dissolve(&mut self, audio_ts: f32, ts_diff: f32, scene_input: &SceneInput, game_stats: &mut GameStats, _t: f32) -> UpdateResult {
        self.update(audio_ts, ts_diff, scene_input, game_stats)
    }

    fn update(&mut self, _audio_ts: f32, ts_diff: f32, _scene_input: &SceneInput, _game_stats: &mut GameStats) -> UpdateResult {
        let link = &self.link_info.link;

        self.age += ts_diff;
        self.v.z -= G * ts_diff;
        self.pos += self.v * ts_diff;

        let angle = self.angular.magnitude() * ts_diff;
        if angle > 1.0e-6 {
            self.rot = Quaternion::from_axis_angle(self.angular.normalize(), Rad(angle)) * self.rot;
        }

        let visible = self.age < self.lifetime && self.pos.z > -OBJ_SIZE;

        match (self.right, visible) {
            (false, true) => {
                link.set_pos_l(&self.pos);
                link.set_rot_l(&self.rot);
            },
            (true, true) => {
                link.set_pos_r(&self.pos);
                link.set_rot_r(&self.rot);
            },
            (false, false) => link.set_visible_l(false),
            (true, false) => link.set_visible_r(false),
        }

        if visible {
            UpdateResult::Keep
        } else {
            UpdateResult::Remove
        }
    }

    #[cfg(feature = "test")]
    fn get_type(&self) -> ObjType {
        ObjType::Cube
    }
}

// Arc: the ribbon moves in the vertex shader (see p_arc.wgsl), here the instance data, the
// intensity (see ArcIntensity), the saber attraction and the vibration are updated.
struct ArcObj {
    arc_info: Rc<ArcInfo>,
    jump_offset_y: f32, // [m] At the spawn (SliderController._jumpOffsetY)
    tail_offset_diff: f32, // [m] _TailHeadNoteJumpOffsetDifference
    intensity: ArcIntensity,
    head_event_done: bool,
    saber_point_opt: Option<FixedSmoothV3>, // Beat Saber: SliderController._closeSmoothedSaberInteractionPos
}

impl ArcObj {
    fn new(arc_info: Rc<ArcInfo>, jump_offset_y: f32) -> Self {
        arc_info.arc.set_visible(true, arc_info.segments_index);
        let settings = Settings::get();
        let intensity = ArcIntensity::new(arc_info.tail_ts - arc_info.head_ts, arc_info.half_jump_duration, arc_info.has_head_note)
            .with_settings(settings.arc_visibility_factor(), settings.arcs_haptic_feedback);

        Self {
            arc_info,
            jump_offset_y,
            tail_offset_diff: 0.0,
            intensity,
            head_event_done: false,
            saber_point_opt: None,
        }
    }
}

impl Obj for ArcObj {
    fn set_hidden(&self, hidden: bool) {
        self.arc_info.arc.set_visible(!hidden, self.arc_info.segments_index);
    }

    fn update(&mut self, audio_ts: f32, _ts_diff: f32, scene_input: &SceneInput, game_stats: &mut GameStats) -> UpdateResult {
        let arc_info = &self.arc_info;

        // SliderMovement: done after 3/4 of the jump of the tail.

        if audio_ts > arc_info.tail_ts + game_stats.jv.half_jump_duration * 0.5 {
            arc_info.arc.set_visible(false, arc_info.segments_index);
            return UpdateResult::Remove;
        }

        // Beat Saber: SliderController.HandleNoteWasCut / HandleNoteWasMissed of the head note (same
        // color and position).

        if !self.head_event_done && let Some((.., good)) = game_stats.arc_head_events.iter().find(|(ts, note_type, x, z, _)| (ts - arc_info.head_ts).abs() < 1.0e-3 && *note_type == arc_info.note_type && (x - arc_info.head_x).abs() < 1.0e-3 && (z - arc_info.head_z).abs() < 1.0e-3) {
            self.head_event_done = true;
            self.intensity.head_cut(*good, audio_ts);
        }

        self.intensity.update(audio_ts, arc_info.head_ts);

        // SliderShaderHelper.UpdateMaterialPropertyBlock: until the tail starts its jump, the arc
        // follows the jump offset at its tail.
        if audio_ts - (arc_info.head_ts - game_stats.jv.half_jump_duration) < arc_info.tail_ts - arc_info.head_ts {
            self.tail_offset_diff = self.jump_offset_y - game_stats.jump_offset_y;
        }

        // Beat Saber: SliderShaderHelper.UpdateMaterialPropertyBlock sets _Color to initColor *
        // colorIntensity (all four channels): the alpha is scaled too (so the color and the white
        // boost of the shader grow faster than linear with the intensity).
        let intensity = self.intensity.color_intensity();

        // Beat Saber: the saber interaction point (70 % along the blade of the saber of the arc
        // color), smoothed in the fixed updates, attracts the arc and fades it nearby.

        let saber_point = match game_stats.get_blade(arc_info.saber_index) {
            Some((bottom, top)) => {
                let target = saber_interaction_point(bottom, top);
                let smooth = self.saber_point_opt.get_or_insert_with(|| FixedSmoothV3::new(target));
                smooth.update(target, game_stats.dt);
                smooth.value()
            },
            None => Vector3::new(0.0, -1000.0, 0.0),
        };

        let attraction = if self.intensity.is_attracting() { 1.0 } else { 0.0 };
        self.write(audio_ts, game_stats, intensity, &saber_point, attraction);
        let arc_info = &self.arc_info;

        // Beat Saber: SliderHapticFeedbackInteractionEffect, while attracting the saber vibrates
        // every frame, if the interaction value (core times effect intensity) is above 0.2.

        if self.intensity.interaction() > ARC_HAPTIC_MIN_INTENSITY {
            game_stats.play_haptic(arc_info.saber_index, HapticPreset::Arc);
        }

        UpdateResult::Keep
    }

    // Level failed: the arc moves on (its shader has no cutout, Beat Saber's SliderNoteCrossedStrips
    // has no ENABLE_CUTOUT), without the saber, and is gone after the dissolve duration.
    fn dissolve(&mut self, audio_ts: f32, _ts_diff: f32, _scene_input: &SceneInput, game_stats: &mut GameStats, _t: f32) -> UpdateResult {
        let arc_info = &self.arc_info;

        if audio_ts > arc_info.tail_ts + game_stats.jv.half_jump_duration * 0.5 {
            arc_info.arc.set_visible(false, arc_info.segments_index);
            return UpdateResult::Remove;
        }

        self.intensity.update(audio_ts, arc_info.head_ts);
        let intensity = self.intensity.color_intensity();
        self.write(audio_ts, game_stats, intensity, &Vector3::new(0.0, -1000.0, 0.0), 0.0);

        UpdateResult::Keep
    }

    #[cfg(feature = "test")]
    fn get_type(&self) -> ObjType {
        ObjType::Cube
    }
}

impl ArcObj {
    fn write(&self, audio_ts: f32, game_stats: &GameStats, intensity: f32, saber_point: &Vector3<f32>, attraction: f32) {
        let arc_info = &self.arc_info;
        let jv = game_stats.jv;

        // Beat Saber: the notes (and so the arcs) are moved up/down for the player height.
        let jump_offset_y = self.jump_offset_y;
        // The length follows the current NJS (_SliderZLength).
        let z_len = (arc_info.tail_ts - arc_info.head_ts) * jv.njs;
        let z_scale = z_len / arc_info.z_len;
        let p = &arc_info.points.map(|point| [point[0], point[1] + jump_offset_y, point[2] * z_scale]);
        let color = arc_info.color.0;

        // The arc moves like its notes (see p_arc.wgsl): linear with the NJS, every point jumps on
        // the parabola of the notes. Its head arrives with the note center.
        let head_dist = nm::CENTER_Z + nm::NOTE_Z_OFFSET + game_stats.head[2];

        arc_info.arc.set(&InstArcBuf {
            data: [
                [p[0][0], p[0][1], p[0][2], arc_info.head_ts - audio_ts],
                [p[1][0], p[1][1], p[1][2], jv.njs],
                [p[2][0], p[2][1], p[2][2], jv.half_jump_duration],
                [p[3][0], p[3][1], p[3][2], intensity],
                [p[4][0], p[4][1], p[4][2], if arc_info.squeeze_heights { 1.0 } else { 0.0 }],
                [p[5][0], p[5][1], p[5][2], self.tail_offset_diff],
                [p[6][0], p[6][1], p[6][2], if arc_info.two_segments { 1.0 } else { 0.0 }],
                [color[0] * intensity, color[1] * intensity, color[2] * intensity, ARC_WIDTH],
                [head_dist, arc_info.rise + jump_offset_y, arc_info.random, arc_info.len],
                [arc_info.fade[0], arc_info.fade[1], z_len, arc_info.tail_rise + jump_offset_y],
                [saber_point.x, saber_point.y, saber_point.z, attraction],
            ],
        });
    }
}

struct ObstacleObj {
    obstacle_info: Rc<ObstacleInfo>,
    jump_offset_y: f32,
    #[cfg(feature = "test")]
    test: bool,
}

impl ObstacleObj {
    fn new(obstacle_info: Rc<ObstacleInfo>, jump_offset_y: f32, #[cfg(feature = "test")] test: bool) -> Self {
        obstacle_info.obstacle.set_visible(true);

        Self {
            obstacle_info,
            jump_offset_y,
            #[cfg(feature = "test")]
            test,
        }
    }
}

impl ObstacleObj {
    // Movement like in Beat Saber (ObstacleController.GetPosForTime): the front arrives at
    // the player at the start time, the walls are moved up/down for the player height
    // (jumpOffsetY).
    fn place(&self, song_time: f32, jv: &nm::JumpValues, game_stats: &GameStats) {
        let obstacle_info = &self.obstacle_info;
        let front = jv.obstacle_z(obstacle_info.ts_start, obstacle_info.duration, song_time) + game_stats.head[2];
        // ObstacleController.GetObstacleLength: the length follows the current NJS.
        let mut offset_y = obstacle_info.offset_y;
        let z = match obstacle_info.clamp_opt {
            // Beat Saber (GetObstacleSpawnData): the bottom is at least 0.1 m, the top at most 3.1 m.
            Some((bottom, height)) => {
                let (y, h) = nm::obstacle_y_height_m(bottom, height, self.jump_offset_y);
                let len = (obstacle_info.duration * jv.njs).max(OBSTACLE_SCALE_MIN);
                offset_y = 0.5 * len;
                obstacle_info.obstacle.set_scale(obstacle_info.scale_x, len, h.max(OBSTACLE_SCALE_MIN));
                y + 0.5 * h
            },
            None => obstacle_info.z + self.jump_offset_y,
        };

        let pos = Vector3::new(obstacle_info.x, front + offset_y, z);
        obstacle_info.obstacle.set_pos(&pos);
    }
}

impl Obj for ObstacleObj {
    fn set_hidden(&self, hidden: bool) {
        self.obstacle_info.obstacle.set_visible(!hidden);
    }

    fn dissolve(&mut self, audio_ts: f32, _ts_diff: f32, _scene_input: &SceneInput, game_stats: &mut GameStats, t: f32) -> UpdateResult {
        let obstacle_info = &self.obstacle_info;
        let jv = obstacle_info.jv_opt.unwrap_or(game_stats.jv);

        if audio_ts > jv.obstacle_end_time(obstacle_info.ts_start, obstacle_info.duration) {
            obstacle_info.obstacle.set_visible(false);
            return UpdateResult::Remove;
        }

        self.place(audio_ts, &jv, game_stats);
        obstacle_info.obstacle.set_cutout(dissolve_cutout(&DISSOLVE_CURVE_NOTE, t));

        UpdateResult::Keep
    }

    fn update(&mut self, audio_ts: f32, _ts_diff: f32, scene_input: &SceneInput, game_stats: &mut GameStats) -> UpdateResult {
        cfg_select! {
            feature = "test" => {
                let test = self.test;
            },
            _ => {
                let test = false;
            },
        }

        // Hide outgoing obstacle.

        let obstacle_info = &self.obstacle_info;
        let jv = obstacle_info.jv_opt.unwrap_or(game_stats.jv);

        if !test && audio_ts > jv.obstacle_end_time(obstacle_info.ts_start, obstacle_info.duration) {
            obstacle_info.obstacle.set_visible(false);
            return UpdateResult::Remove;
        }

        // Movement like in Beat Saber (ObstacleController.GetPosForTime): the front arrives at
        // the player at the start time, the walls are moved up/down for the player height
        // (jumpOffsetY).

        let song_time = if !test { audio_ts } else { obstacle_info.ts_start };
        self.place(song_time, &jv, game_stats);

        // Saber in the wall like in Beat Saber (ObstacleSaberSparkleEffectManager): rumble,
        // and sparkles where the blade enters the wall.

        for (index, pose_opt) in [scene_input.pose_l_opt, scene_input.pose_r_opt].into_iter().enumerate() {
            let (Some(_), Some((bottom, top))) = (pose_opt, game_stats.get_blade(index)) else {
                continue;
            };

            if let Some(point_opt) = obstacle_info.obstacle.intersect_segment(&bottom, &top) {
                game_stats.play_haptic(index, HapticPreset::Obstacle);

                // Beat Saber: the first wall with a surface point per saber and frame.
                if let Some((point, normal)) = point_opt {
                    game_stats.wall_sparkles(index, &point, &normal, &obstacle_info.color);
                }
            }
        }

        // Head in the wall.

        // Beat Saber: PlayerHeadAndObstacleInteraction.RefreshIntersectingObstacles, a wall counts
        // until it passed the avoided mark (ObstacleController._passedAvoidedMarkTime: its end + 0.15 s).

        if obstacle_counts_for_head(audio_ts, obstacle_info.ts_start + obstacle_info.duration) && let Some(head_pos) = &scene_input.head_pos_opt && obstacle_info.obstacle.contains_point(head_pos) {
            game_stats.head_in_obstacle();
        }
        
        UpdateResult::Keep
    }

    #[cfg(feature = "test")]
    fn get_type(&self) -> ObjType {
        ObjType::Obstacle
    }
}

struct BombObj {
    bomb_info: Rc<BombInfo>,
    jumper: Jumper,
    missed: bool,
    cut_pos_opt: Option<Vector3<f32>>, // Can be cut in this frame
    #[cfg(feature = "test")]
    test: bool,
}

impl BombObj {
    fn new(bomb_info: Rc<BombInfo>, jump_offset_y: f32, #[cfg(feature = "test")] test: bool) -> Self {
        bomb_info.bomb.set_visible(true);

        Self {
            bomb_info,
            jumper: Jumper::new(jump_offset_y),
            missed: false,
            cut_pos_opt: None,
            #[cfg(feature = "test")]
            test,
        }
    }
}

impl Obj for BombObj {
    fn set_hidden(&self, hidden: bool) {
        self.bomb_info.bomb.set_visible(!hidden);
    }

    fn dissolve(&mut self, audio_ts: f32, _ts_diff: f32, _scene_input: &SceneInput, game_stats: &mut GameStats, t: f32) -> UpdateResult {
        let bomb_info = &self.bomb_info;
        let jv = bomb_info.jv_opt.unwrap_or(game_stats.jv);
        let state = self.jumper.update(&bomb_info.spawn, &jv, audio_ts, game_stats);

        if state.finished {
            bomb_info.bomb.set_visible(false);
            return UpdateResult::Remove;
        }

        bomb_info.bomb.set_pos(&state.pos);
        bomb_info.bomb.set_cutout(dissolve_cutout(&DISSOLVE_CURVE_LINEAR, t));

        UpdateResult::Keep
    }

    fn update(&mut self, audio_ts: f32, _ts_diff: f32, scene_input: &SceneInput, game_stats: &mut GameStats) -> UpdateResult {
        cfg_select! {
            feature = "test" => {
                let test = self.test;
            },
            _ => {
                let test = false;
            },
        }

        let bomb_info = &self.bomb_info;
        let jv = bomb_info.jv_opt.unwrap_or(game_stats.jv);
        let song_time = if !test { audio_ts } else { bomb_info.ts };
        let state = self.jumper.update(&bomb_info.spawn, &jv, song_time, game_stats);

        if !test {
            if state.finished {
                bomb_info.bomb.set_visible(false);

                if !self.missed {
                    game_stats.bomb_missed(bomb_info.ts);
                }

                return UpdateResult::Remove;
            }

            // Beat Saber: BombNoteController.NoteDidPassMissedMarker, 0.15 s after its time the
            // bomb can't be hit anymore.

            if !self.missed && bomb_info.ts + MISSED_TIME_OFFSET < audio_ts {
                self.missed = true;
                game_stats.bomb_missed(bomb_info.ts);
            }
        }

        let pos = state.pos;
        bomb_info.bomb.set_pos(&pos);

        // Beat Saber: BombNoteController.HandleDidPassHalfJump, the bomb can't be cut anymore
        // after the half of its jump (its time, at the player).

        self.cut_pos_opt = (!self.missed && (test || audio_ts < bomb_info.ts)).then_some(pos);

        UpdateResult::Keep
    }

    fn cut_target(&self) -> Option<(Vector3<f32>, f32)> {
        self.cut_pos_opt.map(|pos| (pos, BOMB_RADIUS))
    }

    fn cut(&mut self, index: usize, scene_input: &SceneInput, game_stats: &mut GameStats) -> UpdateResult {
        let Some(pos) = self.cut_pos_opt else {
            return UpdateResult::Keep;
        };

        let bomb_info = &self.bomb_info;

        // Hit detection like in Beat Saber: the area swept by any blade against the bomb
        // sphere. The bomb explodes.

        if [scene_input.pose_l_opt, scene_input.pose_r_opt][index].is_none() {
            return UpdateResult::Keep;
        }

        if let Some(rect) = game_stats.get_cut_rect(index).filter(|rect| rect.overlaps_sphere(&pos, BOMB_RADIUS)) {
            game_stats.play_haptic(index, HapticPreset::Bomb);
            game_stats.bomb_hit(index, &rect.center(), bomb_info.ts);

            bomb_info.bomb.set_visible(false);
            return UpdateResult::Remove;
        }

        UpdateResult::Keep
    }

    #[cfg(feature = "test")]
    fn get_type(&self) -> ObjType {
        ObjType::Bomb
    }
}

struct GameStats {
    changed: bool,
    scoring: Scoring,
    movements: [SaberMovement; 2],
    cut_rects: [Option<CutRect>; 2],
    clash_opt: Option<Vector3<f32>>,
    rumbles: [Rumble; 2],
    wall_hits: [Option<(Vector3<f32>, Vector3<f32>, [f32; 3])>; 2], // Saber in a wall this frame: point, face normal, effect color
    time: f32, // Play time (without pauses) [s].
    dt: f32, // [s]
    last_instant_opt: Option<Instant>,
    paused_instant_opt: Option<Instant>, // Last frame in the pause.
    hit_sounds_opt: Option<(HitSoundBank, HitSoundsHandle)>,
    random: Cell<u32>,
    cut_fx: CutFx,
    flying_texts: FlyingTexts,
    head_obstacles: u32, // Obstacles containing the head in this frame.
    head_in_obstacle: bool,
    ring: f32, // Fill of the multiplier ring of the HUD.
    arc_head_events: Vec<(f32, NoteType, f32, f32, bool)>, // Cuts and misses of notes: time, type, position, good cut (for the arcs starting at them).
    ring_multiplier: u32,
    // Player height like in Beat Saber (fixed or measured while playing, PlayerHeightDetector).
    player_height: f32, // [m]
    auto_player_height: bool,
    height_change_weight: f32,
    height_walls: Vec<(f32, f32)>, // Walls in the top layer [s]: start and end, not yet seen.
    no_top_walls_time: f32, // [s] The height isn't measured before it (_noTopObstaclesStartTime).
    song_time: f32, // [s]
    jump_offset_y: f32, // [m] Beat Saber: PlayerHeightToJumpOffsetYProvider
    jv: nm::JumpValues, // Jump of the moving objects at the current time (VariableMovementDataProvider).
    head: nm::V3, // Head in the space of Beat Saber (PlayerTransforms.headPseudoLocalPos).
    room_height: f32, // [m] Height offset of the room adjustment (settings).
    note_mods: NoteMods, // Small Notes, Pro Mode, Strict Angles.
    song_speed: f32, // Song speed modifiers: song time per real time.
    song_start: f32, // [s] Position in the audio at the start.
    song_pos: f64, // [s] Played (real) time of the song, that is heard now.
    head_pose: (Vector3<f32>, Quaternion<f32>), // Listener of the hit sounds.
    cut_diag: CutDiag, // Counts for the debug view.
}

// Cut diagnostics for the debug view: why notes were not good cuts, and frames without tracking.
#[derive(Default, Clone, Copy)]
struct CutDiag {
    good: u32,
    bad_saber: u32, // Wrong color.
    bad_dir: u32, // Wrong direction (or a stab).
    bad_speed: u32, // Blade slower than 2 m/s.
    missed: u32,
    lost_frames: [u32; 2], // Frames without a tracked pose (left, right).
}

// Beat Saber: PlayerHeightSettingsController / PlayerHeightDetector (head position to player height).
pub const HEAD_TO_PLAYER_HEIGHT: f32 = 0.1; // [m]

fn settings_height() -> f32 {
    Settings::get().player_height.clamp(1.0, 2.5)
}


impl GameStats {
    fn new(hit_sounds_opt: Option<(HitSoundBank, HitSoundsHandle)>, cut_fx: CutFx, flying_texts: FlyingTexts) -> Self {
        Self {
            changed: true, // Force change on first update.
            scoring: Scoring::new(),
            movements: [SaberMovement::new(), SaberMovement::new()],
            cut_rects: [None, None],
            clash_opt: None,
            rumbles: [Rumble::default(), Rumble::default()],
            wall_hits: [None; 2],
            time: 0.0,
            dt: 0.0,
            last_instant_opt: None,
            paused_instant_opt: None,
            hit_sounds_opt,
            random: Cell::new(0x2545_F491),
            cut_fx,
            flying_texts,
            head_obstacles: 0,
            head_in_obstacle: false,
            ring: 0.0,
            arc_head_events: Vec::new(),
            cut_diag: CutDiag::default(),
            ring_multiplier: 1,
            player_height: settings_height(),
            auto_player_height: Settings::get().auto_player_height,
            height_change_weight: 0.0,
            height_walls: Vec::new(),
            no_top_walls_time: 0.0,
            song_time: 0.0,
            jump_offset_y: Settings::jump_offset_y(settings_height()),
            jv: nm::JumpValues::fixed(10.0, 1.0),
            head: [0.0, 1.8, 0.0],
            room_height: Settings::get_play_space().room_center[2],
            note_mods: NoteMods::default(),
            song_speed: 1.0,
            song_start: 0.0,
            song_pos: 0.0,
            head_pose: (Vector3::new(0.0, 0.0, 1.8), Quaternion::one()),
        }
    }

    // Beat Saber: PlayerHeightDetector.LateUpdate (head height + 0.1 m, rising faster than
    // falling, slower later in the song; not while the player may duck under a wall in the top layer:
    // from 0.5 s before it until 0.5 s after it).
    fn update_player_height(&mut self, head_opt: Option<Vector3<f32>>) {
        if !self.auto_player_height {
            return;
        }

        let song_time = self.song_time;
        let mut no_top_walls_time = self.no_top_walls_time;
        self.height_walls.retain(|(start, end)| {
            let seen = *start - 0.5 <= song_time;
            if seen {
                no_top_walls_time = no_top_walls_time.max(*end + 0.5);
            }
            !seen
        });
        self.no_top_walls_time = no_top_walls_time;

        if song_time < no_top_walls_time {
            return;
        }

        let Some(head) = head_opt else {
            return;
        };

        // Above the floor of the room, independent of the room adjustment (Beat Saber:
        // PlayerTransforms.headPseudoLocalPos).
        let height = head.z + self.room_height + HEAD_TO_PLAYER_HEIGHT;
        let delta = height - self.player_height;
        self.height_change_weight += delta * self.dt * if delta > 0.0 { 16.0 } else { 2.0 };

        let t = (self.dt * self.height_change_weight.abs() * 4.0 / (song_time * 0.1 + 1.0)).clamp(0.0, 1.0);
        self.player_height += (height - self.player_height) * t;
        self.height_change_weight *= 0.9;
        self.jump_offset_y = Settings::jump_offset_y(self.player_height);
    }

    fn get_scoring(&self) -> &Scoring {
        &self.scoring
    }

    fn play_haptic(&mut self, index: usize, preset: HapticPreset) {
        self.rumbles[index].play(preset, self.time);
    }

    // End of the frame (Beat Saber: RumbleHapticFeedbackPlayer.LateUpdate).
    fn update_haptics(&mut self, scene_input: &SceneInput) {
        for (rumble, pose_opt) in self.rumbles.iter_mut().zip([scene_input.pose_l_opt, scene_input.pose_r_opt]) {
            if let Some((duration, strength)) = rumble.update(self.time) && let Some(pose) = pose_opt {
                pose.apply_haptic_preset(duration, strength);
            }
        }
    }

    fn get_cut_rect(&self, index: usize) -> Option<CutRect> {
        self.cut_rects[index]
    }

    fn get_clash(&self) -> Option<Vector3<f32>> {
        self.clash_opt
    }

    // Current blade (bottom, top) of a saber.
    fn get_blade(&self, index: usize) -> Option<(Vector3<f32>, Vector3<f32>)> {
        self.movements[index].last().map(|sample| (sample.bottom, sample.top))
    }

    #[expect(clippy::too_many_arguments)]
    fn spawn_note_debris(&mut self, cut_info: &CutInfo, note_pos: &Vector3<f32>, note_rot: &Quaternion<f32>, move_vec: &Vector3<f32>, time_to_next: f32, color: &Color, chain_head: bool) -> bool {
        self.cut_fx.spawn_note_debris(&cut_info.point, &cut_info.normal, cut_info.saber_speed, &cut_info.saber_dir, note_pos, note_rot, OBJ_SIZE * self.note_mods.scale, color, time_to_next, move_vec, chain_head)
    }

    // The head is inside an obstacle in this frame.
    fn head_in_obstacle(&mut self) {
        self.head_obstacles += 1;
    }

    fn is_head_in_obstacle(&self) -> bool {
        self.head_in_obstacle
    }

    // Beat Saber: ScoreMultiplierUIController.HandleMultiplierDidChange (the ring is emptied when
    // the multiplier increases) and Update (fill = Lerp(fill, progress, 4 * dt), while the
    // difference is more than 0.001). Returns the new fill, if it changed.
    fn update_multiplier_ring(&mut self) -> Option<f32> {
        let prev = self.ring;
        let multiplier = self.scoring.multiplier;

        if multiplier > self.ring_multiplier {
            self.ring = 0.0;
        }

        self.ring_multiplier = multiplier;

        let target = self.scoring.get_multiplier_fraction();

        if (target - self.ring).abs() > 0.001 {
            self.ring += (target - self.ring) * (self.dt * 4.0).clamp(0.0, 1.0);
        }

        (self.ring != prev).then_some(self.ring)
    }

    // After all obstacles were checked, like in Beat Saber (PlayerHeadAndObstacleInteraction):
    // entering walls breaks the combo and decreases the multiplier, inside the energy drains,
    // both controllers rumble (at least 0.2 s).
    fn update_head_in_obstacles(&mut self) {
        let inside = self.head_obstacles > 0;
        self.head_obstacles = 0;

        if inside && !self.head_in_obstacle {
            self.scoring.head_entered_obstacles();
            self.changed();
        }

        if inside {
            self.scoring.obstacle(self.dt);
            self.changed();
        }

        // Beat Saber: HeadInObstacleHapticEffect plays its preset on the headset (XRNode.Head), not on
        // the controllers, so the controllers don't vibrate here (rsaber has no headset haptics).

        self.head_in_obstacle = inside;
    }

    fn wall_sparkles(&mut self, saber: usize, point: &Vector3<f32>, normal: &Vector3<f32>, color: &Color) {
        if self.wall_hits[saber].is_none() {
            self.wall_hits[saber] = Some((*point, *normal, obstacle_effect_color(color)));
        }
    }

    // Adds a sample of the saber blades (every frame, like in Beat Saber).
    fn update_sabers(&mut self, scene_input: &SceneInput) {
        let now = Instant::now();
        let dt = self.last_instant_opt.map_or(0.0, |last_instant| now.saturating_duration_since(last_instant).as_secs_f32()).min(0.1);

        self.last_instant_opt = Some(now);
        self.dt = dt;
        self.time += dt;

        self.update_player_height(scene_input.head_pos_opt);

        for (index, pose_opt) in [scene_input.pose_l_opt, scene_input.pose_r_opt].into_iter().enumerate() {
            match pose_opt {
                Some(pose) if pose.get_render() => {
                    let dir = pose.get_rot() * SABER_DIR.normalize();
                    let bottom = *pose.get_pos();
                    let top = bottom + dir * SABER_LEN;

                    self.movements[index].add(top, bottom, self.time);
                    self.cut_rects[index] = CutRect::new(&self.movements[index]);
                    self.scoring.process_blade_sample(index, &self.movements[index]);
                },
                None if self.movements[index].last().is_some() => {
                    // Tracking lost for a moment: like in Beat Saber (VRController.Update keeps the
                    // last tracked pose, Saber.ManualUpdate samples it every frame) the blade stays
                    // where it was and its movement data goes on, so the blade speed isn't reset
                    // and the first frame with tracking again sweeps from the held pose to the new
                    // one (a reset would lose the cuts of fast swings for several frames).

                    self.cut_diag.lost_frames[index] += 1;

                    let last = *self.movements[index].last().expect("checked by the guard");
                    self.movements[index].add(last.top, last.bottom, self.time);
                    self.cut_rects[index] = CutRect::new(&self.movements[index]);
                    self.scoring.process_blade_sample(index, &self.movements[index]);
                },
                _ => {
                    self.movements[index].reset();
                    self.cut_rects[index] = None;
                },
            }
        }

        // Beat Saber SaberClashEffect.LateUpdate: the effect is placed 4 cm from the clashing point
        // towards the camera (the haptics are played on both hands every frame while clashing).

        self.clash_opt = check_saber_clash(&self.movements, self.time).map(|point| match scene_input.head_pos_opt {
            Some(head_pos) => clash_effect_pos(point, head_pos),
            None => point,
        });
    }

    fn stop_effects(&mut self) {
        self.cut_fx.update_clash(None, 0.0);
        self.cut_fx.stop_burn();
        self.cut_fx.stop_wall();
        self.wall_hits = [None; 2];
    }

    // Level failed: the notes dissolve, their sounds fade out (NoteCutSoundEffect.OnLateUpdate:
    // MoveTowards(volume, 0, 4 * deltaTime)).
    fn fail(&mut self) {
        self.cut_fx.stop_wall();
        self.wall_hits = [None; 2];

        if let Some((_, handle)) = &self.hit_sounds_opt {
            handle.fade_all(VOLUME_FALL);
        }
    }

    // Level failed: the sabers and the effects go on, nothing is scored. Returns the time since the
    // last frame [s].
    fn update_failed(&mut self, scene_input: &SceneInput) -> f32 {
        self.update_sabers(scene_input);

        if self.clash_opt.is_some() {
            for index in 0..2 {
                self.play_haptic(index, HapticPreset::Clash);
            }
        }

        self.update_haptics(scene_input);
        self.cut_fx.update_clash(self.clash_opt, self.dt);
        let blades = [self.get_blade(0), self.get_blade(1)];
        self.cut_fx.update_burn(&blades, self.dt);
        self.cut_fx.update(self.dt);
        self.flying_texts.update(self.dt);

        self.dt
    }

    // Pause: particles, debris and flying texts go on (Time.deltaTime). Returns the time since the
    // last frame [s].
    fn update_paused(&mut self) -> f32 {
        let now = Instant::now();
        let dt = self.paused_instant_opt.map_or(0.0, |instant| now.saturating_duration_since(instant).as_secs_f32()).min(0.1);
        self.paused_instant_opt = Some(now);

        self.cut_fx.update(dt);
        self.flying_texts.update(dt);

        dt
    }

    fn pause(&mut self) {
        self.stop_effects();
        self.paused_instant_opt = None;

        // AudioListener.pause, the sounds go on after the pause.
        if let Some((_, handle)) = &self.hit_sounds_opt {
            handle.set_paused(true);
        }
    }

    fn resume(&mut self) {
        // The game time goes on in the pause (Time.time) and the movement data of the sabers isn't reset:
        // the first frame sweeps from the blades before the pause to the current ones (Saber.
        // ManualUpdate, NoteCutter.Cut), like in Beat Saber.
        let now = Instant::now();
        self.time += self.last_instant_opt.map_or(0.0, |last_instant| now.saturating_duration_since(last_instant).as_secs_f32());
        self.last_instant_opt = Some(now);
        self.clash_opt = None;

        if let Some((_, handle)) = &self.hit_sounds_opt {
            handle.set_paused(false);
        }
    }

    fn next_random(&self) -> u32 {
        let mut x = self.random.get();
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.random.set(x);
        x
    }

    // Level of a hit sound at the position (Beat Saber: 3D sources at the saber tip).
    fn voice_level(&self, volume: f32, pos: &Vector3<f32>) -> VoiceLevel {
        let (head_pos, head_rot) = self.head_pose;
        let rel = head_rot.conjugate() * (pos - head_pos);

        VoiceLevel {
            volume,
            pan: stereo_gains(rel.x, rel.y, rel.z),
        }
    }

    // Beat Saber: NoteCutSoundEffectManager (scheduled in time with the song, with a random pitch
    // that keeps the beat of the clip at the time of the note), NoteCutSoundEffect.OnLateUpdate.
    fn update_hit_sound(&self, voice: HitVoice, cube_info: &CubeInfo, saber_index: usize) -> HitVoice {
        let Some((bank, handle)) = &self.hit_sounds_opt else {
            return voice;
        };

        let Some((_, top)) = self.get_blade(saber_index) else {
            return voice;
        };

        // Real time until the time of the note.
        let to_beat = ((cube_info.ts - self.song_start) / self.song_speed) as f64 - self.song_pos;
        let speed_volume = speed_to_volume(self.movements[saber_index].get_blade_speed());

        match voice {
            HitVoice::NotStarted if to_beat <= SCHEDULE_AHEAD as f64 => {
                let Some(clip) = bank.pick(cube_info.sound.long, self.next_random()) else {
                    return HitVoice::Done;
                };

                let pitch = hit_pitch(self.next_random());
                let mut volume = BeforeCutVolume::new();
                let level = self.voice_level(volume.update(speed_volume, GOOD_CUT_VOLUME, -to_beat as f32, 0.0) * cube_info.sound.volume_mul, &top);
                let id = handle.start(clip, to_beat - (BEAT_ALIGN_OFFSET / pitch) as f64, pitch, level);

                HitVoice::Playing { id, pitch, volume }
            },
            HitVoice::Playing { id, pitch, mut volume } => {
                let level = self.voice_level(volume.update(speed_volume, GOOD_CUT_VOLUME, -to_beat as f32, self.dt) * cube_info.sound.volume_mul, &top);
                handle.set_level(id, level);

                HitVoice::Playing { id, pitch, volume }
            },
            _ => voice,
        }
    }

    // The note is gone, its sound falls silent like before.
    fn release_hit_sound(&self, voice: HitVoice) {
        if let Some((_, handle)) = &self.hit_sounds_opt && let HitVoice::Playing { id, .. } = voice {
            handle.fall(id, VOLUME_FALL);
        }
    }

    // Cuts and misses of notes, for the arcs that start at them (Beat Saber: SliderController
    // HandleNoteWasCut, HandleNoteWasMissed).
    fn arc_head_event(&mut self, note_time: f32, note_type: NoteType, grid: (f32, f32), good: bool) {
        self.arc_head_events.retain(|(ts, ..)| *ts > note_time - 2.0);
        self.arc_head_events.push((note_time, note_type, grid.0, grid.1, good));
    }

    // The last link of a chain is a note at the tail of the chain (BurstSliderSpawner).
    fn link_arc_event(&mut self, link_info: &LinkInfo, good: bool) {
        if let Some(grid) = link_info.tail_grid_opt {
            self.arc_head_event(link_info.ts, link_info.note_type, grid, good);
        }
    }

    #[expect(clippy::too_many_arguments)]
    fn good_cut(&mut self, saber: usize, cut_info: &CutInfo, note_pos: &Vector3<f32>, note_rot: &Quaternion<f32>, voice: HitVoice, cube_info: &CubeInfo) {
        let (id, score, acc_max) = self.scoring.good_cut(saber, &self.movements[saber], note_pos, note_rot, cut_info.center_dist, self.time, cube_info.ts, &cube_info.score_def);
        self.cut_diag.good += 1;

        self.arc_head_event(cube_info.ts, cube_info.note_type, cube_info.grid, true);

        if let Some((_, handle)) = &self.hit_sounds_opt && let HitVoice::Playing { id, .. } = voice {
            handle.set_level(id, self.voice_level(GOOD_CUT_VOLUME * cube_info.sound.volume_mul, &cut_info.point));
        }

        // Effects like in Beat Saber: sparkles, explosion and core streak in the color of
        // the note, the score flies away.

        let lifetime_mul = (cube_info.sound.time_to_next + 0.1).clamp(0.5, 2.0);
        self.cut_fx.spawn_note_cut(&cut_info.point, &cut_info.normal, &cut_info.saber_dir, cut_info.saber_speed, &cube_info.color, lifetime_mul, CUT_COUNTS_NOTE);
        self.flying_texts.spawn_score(id, score, cube_info.score_def.max(), acc_max, &cut_info.point);

        self.changed();
    }

    fn bad_cut(&mut self, cut_info: &CutInfo, voice: HitVoice, def: &ScoreDef, note_time: f32) {
        self.scoring.bad_cut_def(def, note_time);

        if !cut_info.saber_type_ok {
            self.cut_diag.bad_saber += 1;
        } else if !cut_info.direction_ok {
            self.cut_diag.bad_dir += 1;
        } else {
            self.cut_diag.bad_speed += 1;
        }

        // NoteCutSoundEffect.NoteWasCut: the source of the note plays a bad cut clip at once, with the
        // pitch of the note.
        if let Some((bank, handle)) = &self.hit_sounds_opt && let HitVoice::Playing { id, pitch, .. } = voice {
            handle.stop(id);

            if let Some(clip) = bank.pick_bad(self.next_random()) {
                handle.start(clip, 0.0, pitch, self.voice_level(BAD_CUT_VOLUME, &cut_info.point));
            }
        }

        self.flying_texts.spawn_bad_cut(&cut_info.point);
        self.changed();
    }

    fn miss(&mut self, pos: &Vector3<f32>, def: &ScoreDef, note_time: f32) {
        self.scoring.miss_def(def, note_time);
        self.cut_diag.missed += 1;

        self.flying_texts.spawn_miss(pos);
        self.changed();
    }

    // Chain links: a fixed score, no hit sound (Beat Saber plays it only for the head).
    fn link_good_cut(&mut self, saber: usize, cut_info: &CutInfo, link_pos: &Vector3<f32>, link_rot: &Quaternion<f32>, link_info: &LinkInfo) {
        let (id, score, acc_max) = self.scoring.good_cut(saber, &self.movements[saber], link_pos, link_rot, cut_info.center_dist, self.time, link_info.ts, &ScoreDef::CHAIN_LINK);
        self.link_arc_event(link_info, true);

        let lifetime_mul = (link_info.time_to_next + 0.1).clamp(0.5, 2.0);
        self.cut_fx.spawn_note_cut(&cut_info.point, &cut_info.normal, &cut_info.saber_dir, cut_info.saber_speed, &link_info.color, lifetime_mul, CUT_COUNTS_LINK);
        self.flying_texts.spawn_score(id, score, ScoreDef::CHAIN_LINK.max(), acc_max, &cut_info.point);

        self.changed();
    }

    fn link_bad_cut(&mut self, cut_info: &CutInfo, link_info: &LinkInfo) {
        self.scoring.bad_cut_def(&ScoreDef::CHAIN_LINK, link_info.ts);
        self.link_arc_event(link_info, false);
        self.flying_texts.spawn_bad_cut(&cut_info.point);
        self.changed();
    }

    fn link_miss(&mut self, pos: &Vector3<f32>, link_info: &LinkInfo) {
        self.scoring.miss_def(&ScoreDef::CHAIN_LINK, link_info.ts);
        self.link_arc_event(link_info, false);
        self.flying_texts.spawn_miss(pos);
        self.changed();
    }

    fn bomb_missed(&mut self, note_time: f32) {
        self.scoring.bomb_missed(note_time);
    }

    // point: cut point (center of the area swept by the blade).
    fn bomb_hit(&mut self, saber: usize, point: &Vector3<f32>, note_time: f32) {
        self.scoring.bomb(note_time);
        self.cut_fx.spawn_bomb_explosion(point);
        self.flying_texts.spawn_bad_cut(point); // BadNoteCutEffectSpawner: also for bombs.

        // Beat Saber: BombCutSoundEffectManager.HandleNoteWasCut, a random clip of
        // _bombExplosionAudioClips (the BadCut clips) with _volume 1 (times the note's
        // cutSfxVolumeMultiplier, 1), at the blade top (BombCutSoundEffect).
        let pos = self.get_blade(saber).map_or(*point, |(_, top)| top);

        if let Some((bank, handle)) = &self.hit_sounds_opt
            && let Some(clip) = bank.pick_bomb(self.next_random()) {
            handle.start(clip, 0.0, 1.0, self.voice_level(BOMB_CUT_VOLUME, &pos));
        }

        self.changed();
    }

    // Finishes the swing rating of the cuts and updates the effects.
    fn update_effects(&mut self, audio_ts: f32) {
        // The HUD changes with the finished elements, the multiplier and the energy
        // (ScoreController.LateUpdate, GameEnergyCounter.LateUpdate).
        let hud_values = |scoring: &Scoring| (scoring.score, scoring.max_score, scoring.multiplier, scoring.energy);
        let before = hud_values(&self.scoring);

        for change in self.scoring.update(self.time, audio_ts) {
            self.flying_texts.update_score(change.id, change.score, change.max_score);
        }

        if before != hud_values(&self.scoring) {
            self.changed();
        }

        self.cut_fx.update_clash(self.clash_opt, self.dt);

        for saber in 0..2 {
            match self.wall_hits[saber].take() {
                Some((point, normal, color)) => self.cut_fx.update_wall(saber, Some((point, normal)), &color, self.dt),
                None => self.cut_fx.update_wall(saber, None, &[0.0; 3], self.dt),
            }
        }

        let blades = [self.get_blade(0), self.get_blade(1)];
        self.cut_fx.update_burn(&blades, self.dt);
        self.cut_fx.update(self.dt);
        self.flying_texts.update(self.dt);
    }

    fn changed(&mut self) {
        self.changed = true;
    }

    fn is_changed(&mut self) -> bool {
        let changed = self.changed;
        self.changed = false;
        changed
    }
}

cfg_select! {
    feature = "test" => {
        enum ObjType {
            Cube,
            Obstacle,
            Bomb,
        }

        struct CountInfo {
            cube: usize,
            obstacle: usize,
            bomb: usize,
        }
    },
    _ => {},
}

// Beat Saber: NoteCutDirectionExtensions.RotationAngle [deg] (any: like down).
fn bs_rotation_angle(cut_dir: NoteCutDir) -> f32 {
    match cut_dir {
        NoteCutDir::Up => 180.0,
        NoteCutDir::Down | NoteCutDir::Any => 0.0,
        NoteCutDir::Left => -90.0,
        NoteCutDir::Right => 90.0,
        NoteCutDir::UpLeft => -135.0,
        NoteCutDir::UpRight => 135.0,
        NoteCutDir::DownLeft => -45.0,
        NoteCutDir::DownRight => 45.0,
    }
}

// Cut direction (x: right, z: up) including the angle offset [deg].
fn cut_dir_vec(cut_dir: NoteCutDir, angle_offset: f32) -> [f32; 2] {
    let angle = (bs_rotation_angle(cut_dir) + angle_offset).to_radians();
    [angle.sin(), -angle.cos()]
}

// Is the note at this position (heads and tails of chains and arcs)?
fn note_at_pos(note: &Note, bpm_pos: f32, x: f32, y: f32) -> bool {
    (note.get_bpm_pos() - bpm_pos).abs() < 1.0e-3 && (note.get_x() - x).abs() < 1.0e-3 && (note.get_y() - y).abs() < 1.0e-3
}

// Control points of an arc (Beat Saber: SliderMeshController.CreateBezierPathAndMesh) in the space
// of the arc (x, height of the final note position, distance from the head): anchors near the
// notes, control points in the cut directions times the length multipliers, with a mid anchor
// (two segments) for arcs turning around on the same line.
fn calc_arc_points(slider: &Slider, head_note: bool, tail_dist: f32) -> ([[f32; 3]; 7], bool) {
    let add = |a: [f32; 3], b: [f32; 3], f: f32| [a[0] + b[0] * f, a[1] + b[1] * f, a[2] + b[2] * f];

    // Heights at the top of the jump like the notes (HighestJumpPosYForLineLayer, without the
    // jump offset).
    let (head_x, head_z) = (nm::line_x(line_of(slider.x)), nm::highest_jump_y(slider.y));
    let (tail_x, tail_z) = (nm::line_x(line_of(slider.tail_x)), nm::highest_jump_y(slider.tail_y));

    let head_dir = cut_dir_vec(slider.cut_dir, slider.angle_offset);
    let tail_dir = cut_dir_vec(slider.tail_cut_dir, slider.tail_angle_offset);

    let head_offset = if head_note { ARC_ANCHOR_OFFSET } else { ARC_ANCHOR_OFFSET * 0.1 };

    let anchor_head = [head_x + head_dir[0] * head_offset, head_z + head_dir[1] * head_offset, ARC_ANCHOR_OFFSET];
    let anchor_tail = [tail_x - tail_dir[0] * ARC_ANCHOR_OFFSET, tail_z - tail_dir[1] * ARC_ANCHOR_OFFSET, tail_dist + ARC_ANCHOR_OFFSET];

    let control = |cut_dir: NoteCutDir, dir: [f32; 2]| if cut_dir == NoteCutDir::Any { [0.0; 3] } else { [dir[0], dir[1], -1.0e-5] };

    let head_control = add(anchor_head, control(slider.cut_dir, head_dir), slider.mult);
    let tail_control = add(anchor_tail, control(slider.tail_cut_dir, tail_dir), -slider.tail_mult);

    let same_plane = slider.cut_dir != NoteCutDir::Any && slider.tail_cut_dir != NoteCutDir::Any && (head_dir[0] * tail_dir[1] - head_dir[1] * tail_dir[0]).abs() < 1.0e-3;

    let mid_dir_opt = match slider.mid_anchor {
        _ if !same_plane || (slider.x - slider.tail_x).abs() > 1.0e-3 => None,
        SliderMidAnchor::Straight => None,
        SliderMidAnchor::Clockwise => Some([head_dir[1], -head_dir[0]]),
        SliderMidAnchor::CounterClockwise => Some([-head_dir[1], head_dir[0]]),
    };

    let Some(mid_dir) = mid_dir_opt else {
        return ([anchor_head, head_control, tail_control, anchor_tail, anchor_tail, anchor_tail, anchor_tail], false);
    };

    let mid = add(add(anchor_head, anchor_tail, 1.0), [mid_dir[0], mid_dir[1], 0.0], ARC_MID_ANCHOR_OFFSET * 2.0).map(|c| c * 0.5);

    let c1 = [head_control[0] - mid[0], head_control[1] - mid[1], head_control[2] - mid[2]];
    let c2 = [tail_control[0] - mid[0], tail_control[1] - mid[1], tail_control[2] - mid[2]];

    let modifier = |index: usize, factor: f32| {
        let value = (c1[index].abs() + c2[index].abs()) * factor;

        if (c1[index] - c2[index]).abs() < 1.0e-5 {
            0.0
        } else if c1[index] < c2[index] {
            -value
        } else {
            value
        }
    };

    let mod_x = modifier(0, ARC_MID_MOD_X);
    let mod_y = modifier(1, ARC_MID_MOD_Y);
    let mod_z = (c1[2].abs() + c2[2].abs()) * ARC_MID_MOD_Z;

    let mid_before = [mid[0] + mod_x, mid[1] + mod_y, mid[2] - mod_z];
    let mid_after = [mid[0] - mod_x, mid[1] - mod_y, mid[2] + mod_z];

    ([anchor_head, head_control, mid_before, mid, mid_after, tail_control, anchor_tail], true)
}

// Point of the path of an arc (like p_arc.wgsl).
fn arc_path(points: &[[f32; 3]; 7], two_segments: bool, t: f32) -> [f32; 3] {
    let bezier = |p: &[[f32; 3]], t: f32| {
        let u = 1.0 - t;
        let w = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
        [0, 1, 2].map(|i| p[0][i] * w[0] + p[1][i] * w[1] + p[2][i] * w[2] + p[3][i] * w[3])
    };

    if !two_segments {
        bezier(&points[0..4], t)
    } else if t < 0.5 {
        bezier(&points[0..4], t * 2.0)
    } else {
        bezier(&points[3..7], t * 2.0 - 1.0)
    }
}

// Beat Saber: BeatmapDifficultyMethods.Name (level bar of the pause menu).
fn difficulty_name(difficulty: SongDifficulty) -> &'static str {
    match difficulty {
        SongDifficulty::Easy => "Easy",
        SongDifficulty::Normal => "Normal",
        SongDifficulty::Hard => "Hard",
        SongDifficulty::Expert => "Expert",
        SongDifficulty::ExpertPlus => "Expert+",
    }
}

// Beat Saber: ColorManager.GetObstacleEffectColor, the wall color with the value (HSV) 1.
fn obstacle_effect_color(color: &Color) -> [f32; 3] {
    let [r, g, b] = color.0;
    let max = r.max(g).max(b);
    if max <= 0.0 {
        return [1.0, 1.0, 1.0]; // Black: hue 0, saturation 0, value 1 is white.
    }
    [r / max, g / max, b / max]
}

#[cfg(test)]
mod practice_tests {
    use super::*;

    // Level failed: the cutout follows the transition curves of the prefabs over 1.4 s
    // (CutoutAnimateEffect), notes and walls ease in, bombs and arcs are linear.
    #[test]
    fn arrow_after_three_quarters() {
        // Half jump 0.6 s: 3/4 of the jump are 0.3 s after the time of the note.
        assert!(!arrow_hidden(10.0, 10.0, 0.6) && !arrow_hidden(10.29, 10.0, 0.6));
        assert!(arrow_hidden(10.31, 10.0, 0.6));
    }

    #[test]
    fn dissolve_curves() {
        assert_eq!(dissolve_cutout(&DISSOLVE_CURVE_NOTE, 0.0), 0.0);
        assert!((dissolve_cutout(&DISSOLVE_CURVE_NOTE, 0.1484663 * DISSOLVE_DURATION) - 0.30887806).abs() < 1.0e-4);
        assert!((dissolve_cutout(&DISSOLVE_CURVE_NOTE, DISSOLVE_DURATION) - 1.0).abs() < 1.0e-6);
        assert_eq!(dissolve_cutout(&DISSOLVE_CURVE_NOTE, 3.0), 1.0);
        assert!((dissolve_cutout(&DISSOLVE_CURVE_LINEAR, 0.7) - 0.5).abs() < 1.0e-5);
    }

    use super::practice_start_times;

    #[test]
    fn practice_starts_one_second_early() {
        // GameplayCoreInstaller with startInAdvanceAndClearNotes: song from max(0, start - 1),
        // objects from the start time.
        assert_eq!(practice_start_times(30.0), (29.0, 30.0));
        assert_eq!(practice_start_times(0.5), (0.0, 0.5));
    }

    #[test]
    fn audio_latency_shifts_start_and_end() {
        use super::{audio_start_pos, song_did_finish};

        assert_eq!(audio_start_pos(0.0, 0.0), 0.0);
        assert_eq!(audio_start_pos(29.0, 0.25), 29.25); // Song time 29.25 - 0.25 at the start.
        assert_eq!(audio_start_pos(0.0, -0.1), 0.0);

        assert!(!song_did_finish(99.7, 100.0, 0.0) && song_did_finish(99.8, 100.0, 0.0));
        assert!(!song_did_finish(99.5, 100.0, 0.25) && song_did_finish(99.56, 100.0, 0.25));
    }
}
