use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::rc::Rc;
use std::sync::{Arc, Mutex, Weak as ArcWeak};

use cgmath::{InnerSpace, Quaternion, Rad, Rotation3, Vector3, Zero};
use url::Url;

use crate::APP_VERSION;
use crate::asset::{AssetFileBox, AssetManagerRc, BytesAssetFile};
use crate::audio::{AudioEngineRc, AudioFile, AudioFileHandle, AudioPitch, AudioTimestamp, AudioVolume, ClickTrack, ClickTrackHandle, SongPreviewPlayer, TapResult, VisualMetronome, analyze_taps, reported_latency, tap_click_times, TAP_CLICKS, TAP_SKIP};
use crate::mailbox::{self, Receiver, TryRecvError};
use crate::net::{DEBOUNCE, Debounce, rate_limited_message, AssetFileRequest, BeatSaverDownloadRequest, BeatSaverMapsRequest, BeatSaverPlaylist, BeatSaverPlaylistFileRequest, BeatSaverFilteredSearchRequest, BeatSaverPlaylistRequest, BeatSaverSong, BsFilter, OwnedMaps, filter_rows, BeatSaverUserPlaylistsRequest, PLAYLIST_MAPS_PAGE_SIZE, PLAYLISTS_PAGE_SIZE, BeatSaverSongVersion, Handle, ImageRequest, ImageResponse, LocalCoverRequest, LocalSong, LocalSongAudioRequest, LocalSongStatsRequest, NetManager, NetManagerExecutor, NetManagerRunner, Playlist, PlaylistSong, PreviewAudio, PreviewSegment, SongZipRequest, decode_playlist_cover, encode_playlist_cover};
use crate::output::OutputDeviceRc;
use crate::environment::{EnvLevel, EnvPalette, EnvRuntime};
use crate::render::{RenderGraph, RenderGraphBuilder, RenderNodeInOut};
use crate::render::fade::TRANSITION_START_LEVEL;
use crate::render::fog::{FogRenderer, FogShared};
use crate::render::model::*;
use crate::scene::{GameParam, Scene, SceneFactory, SceneInput, SceneManager, ScenePose, ScenePoseScroll, create_saber};
use crate::songdef::{CHAR_STANDARD, SongDifficulty, closest_difficulty_index};
use crate::songinfo::{SongInfo, ColorScheme, music_volume_for_loudness};
use crate::settings::{AUDIO_LATENCY_MAX, AUDIO_LATENCY_STEP, EnvEffects, Settings, get_highscore, update_highscore};
use crate::ui::{LeaderboardWindow, MainMenuSprites, MainMenuWindow, PlayerStatsView, ResultsWindow, SearchWindow, SearchWindowBsPlaylist, SearchWindowCharacteristic, SearchWindowFilterRow, SearchWindowItem, SearchWindowLetter, SearchWindowMode, SearchWindowPack, SearchWindowPlaylist, SearchWindowStats, SettingsModifier, SettingsWindow, UILoop, UIManagerRc, VirtualKeyboardWindow};
use crate::ui::slintimpl::{self, ComponentHandle as slintimpl_ComponentHandle, Model as slintimpl_Model, WindowUtil as slintimpl_WindowUtil};
use crate::util::StatsRc;

use super::gameplay::SFX_GAIN;
use super::game::{PRACTICE_SPEED_MAX, PRACTICE_SPEED_MIN, PRACTICE_SPEED_STEP};

// Practice song start step [s] (Beat Saber: a continuous TimeSlider; here a stepper).
const PRACTICE_START_STEP: f32 = 5.0;
use super::results::{FIREWORKS_DELAY, FIREWORK_SIZE, Fireworks, LEVEL_CLEARED_MUSIC_VOLUME, LIGHTS_TRANSITION, MenuLights, MenuLightsPreset, combo_text, difficulty_name, is_new_highscore, total_notes};

const POINTER_COLOR: Color = Color([0.55, 0.8, 1.0]);

pub struct MenuParam {
    results_opt: Option<LevelResults>,
}

impl MenuParam {
    #[expect(clippy::new_without_default)]
    pub fn new() -> Self {
        Self {
            results_opt: None,
        }
    }

    // Menu with the results of the level played before (like in Beat Saber).
    pub fn with_results(mut self, results: LevelResults) -> Self {
        self.results_opt = Some(results);
        self
    }
}

// Results of a level like in Beat Saber: shown in the menu after the level, in place of the
// level selection.
pub struct LevelResults {
    pub cleared: bool, // Otherwise failed (energy reached zero).
    pub title: String,
    pub artist: String,
    pub difficulty: SongDifficulty,
    pub practice: bool,
    pub practice_start: f32, // [s] Practice settings (for "Neu starten").
    pub practice_speed: f32,
    pub score: u32,
    pub rank: &'static str,
    pub good_cuts: u32,
    pub notes: u32, // Good cuts, bad cuts and misses.
    pub max_combo: u32,
    pub full_combo: bool,
    pub accuracy: f32, // Relative score [0..1]
    pub bad_cuts: u32,
    pub misses: u32,
    pub asset_mgr: AssetManagerRc, // For the restart of the level.
    pub beatmap_info_index: usize,
}

// Score with groups of thousands like in Beat Saber (e.g. "1 018 393").
pub fn format_score(score: u32) -> String {
    let digits = score.to_string();
    let mut s = String::with_capacity(digits.len() + digits.len() / 3);

    for (index, c) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            s.push(' ');
        }

        s.push(c);
    }

    s
}

// The level started last: the level selection shows it again after the level (like in
// Beat Saber), with its pack, characteristic and difficulty.
struct LastLevel {
    tab: i32,
    pack_id_opt: Option<String>,
    download_url: String,
    characteristic: String,
    difficulty_int: i32,
    cover_opt: Option<slintimpl::SharedPixelBuffer<slintimpl::Rgba8Pixel>>, // For the results.
}

static LAST_LEVEL: Mutex<Option<LastLevel>> = Mutex::new(None);

// Playlists of a BeatSaver user in the BeatSaver tab ("PLAYLISTS"): the playlists of the shown
// page, the opened playlist and the requests of "ÜBERNEHMEN" (kept until they are done).
struct BsState {
    user_name: String, // Name of the user as BeatSaver knows it.
    user_page: i32, // Page of the user's playlists (restored by "ZURÜCK").
    playlists: Vec<BeatSaverPlaylist>,
    open_opt: Option<BeatSaverPlaylist>,
    import_handles: Vec<Handle>,
    // Pages of BeatSaver where the pages of the filtered search start (a page of the results can
    // span several pages of BeatSaver, see BeatSaverFilteredSearchRequest).
    search_page_starts: Vec<u32>,
}

static BS_STATE: Mutex<BsState> = Mutex::new(BsState {
    user_name: String::new(),
    user_page: 0,
    playlists: Vec::new(),
    open_opt: None,
    import_handles: Vec::new(),
    search_page_starts: Vec::new(),
});

// Keys of the maps in the download queue (and the running download), marked in the list.
static QUEUED_KEYS: Mutex<Vec<String>> = Mutex::new(Vec::new());

// Searches of the level selection (see search_debounced(), retry_search()).
static SEARCH_DEBOUNCE: Debounce = Debounce::new();

// Number of remembered BeatSaver users (Settings::beatsaver_users).
const BS_RECENT_USERS: usize = 5;

// Adds a BeatSaver user to the recent users (newest first, without duplicates).
fn remember_bs_user(users: &mut Vec<String>, name: &str) {
    let name = name.trim();
    if name.is_empty() {
        return;
    }

    users.retain(|other| !other.eq_ignore_ascii_case(name));
    users.insert(0, name.to_string());
    users.truncate(BS_RECENT_USERS);
}

// Cover of the level started last (for the level bar of the pause menu).
pub(crate) fn last_level_cover() -> Option<slintimpl::SharedPixelBuffer<slintimpl::Rgba8Pixel>> {
    LAST_LEVEL.lock().unwrap().as_ref().and_then(|last_level| last_level.cover_opt.clone())
}

impl SceneFactory for MenuParam {
    type Scene = Menu;
    type Error = String;

    fn load(self, asset_mgr: AssetManagerRc, output_device: OutputDeviceRc, stats: StatsRc, audio_engine: AudioEngineRc, ui_manager: UIManagerRc, net_manager: &NetManager) -> Result<Self::Scene, Self::Error> {
        Menu::new(self, asset_mgr, output_device, stats, audio_engine, ui_manager, net_manager)
    }
}

pub struct Menu {
    asset_mgr: AssetManagerRc,
    audio_engine: AudioEngineRc,
    ui_loop: UILoop,
    vkbd_window: Rc<Window>,
    vkbd_window_rx: Receiver<VirtualKeyboardMessage>,
    leaderboard_window: Rc<Window>,
    search_window_rx: Receiver<SearchMessage>,
    search_window_state_mutex: Arc<Mutex<SearchState>>,
    search_window: Rc<Window>,
    results_window: Rc<Window>,
    results_window_rx: Receiver<ResultsMessage>,
    restart_opt: Option<RestartInfo>,
    settings_window: Rc<Window>,
    floor: Rc<Floor>,
    fog_ring: Rc<FogRing>,
    main_menu_window: Rc<Window>,
    main_menu_rx: Receiver<MainMenuMessage>,
    head_height_mutex: Arc<Mutex<Option<f32>>>,
    latency_ui_mutex: Arc<Mutex<LatencyUiShared>>,
    settings_mode: std::cell::Cell<i32>, // Mode of the settings window (see set_settings_mode).
    saber_l: Rc<Saber>,
    saber_r: Rc<Saber>,
    pointer: Rc<Pointer>,
    laser: Rc<TubeLight>,
    cursor: Rc<TubeLight>,
    rg: RenderGraph,
    inner: RefCell<Inner>,
}

struct Inner {
    preview_player: SongPreviewPlayer, // Menu music and song previews like Beat Saber's SongPreviewPlayer.
    last_update_opt: Option<std::time::Instant>,
    volume_check: u32, // Frames until the volume setting is read again.
    results_fx: ResultsFx,
    latency: LatencyCalibration,
    env_opt: Option<EnvRuntime>, // Beat Saber's menu environment (imported), see new().
    env_time: f32,
    ui_click: UiClickSound,
    logo_flicker: LogoFlicker, // E of the 2D logo of the main menu window (without the 3D logo)
    logo_fx_opt: Option<super::logofx::LogoFx>, // 3D logo of the menu environment (flickering E, sparks)
    logo_2d_hidden: bool,
    smoke_opt: Option<MenuSmoke>,
    vkbd_modal_opt: Option<(bool, std::time::Instant)>, // Keyboard modal shown / hidden, since.
}

// Click sound of the buttons (Beat Saber: BasicUIAudioManager, a RandomObjectPicker over
// _clickSounds with 0.07 s minimum time between picks, pitch random 0.95 .. 1.05, AudioSource
// volume 1; the clip "MenuClick0" is imported as sounds/UIClick1).
struct UiClickSound {
    clip_opt: Option<crate::audio::PcmClipRc>,
    last_opt: Option<std::time::Instant>,
    rng: u32,
}

const UI_CLICK_MIN_INTERVAL: f32 = 0.07; // [s]
const UI_CLICK_PITCH: (f32, f32) = (0.95, 1.05);

impl UiClickSound {
    fn new() -> Self {
        let clip_opt = crate::environment::load_sound("UIClick1").and_then(|(data, _)| crate::audio::PcmClip::from_wav(&data));
        Self { clip_opt, last_opt: None, rng: 0x1234_5678 }
    }

    fn random(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng >> 8) as f32 / (1u32 << 24) as f32
    }

    fn play(&mut self, audio_engine: &AudioEngineRc) {
        let Some(clip) = self.clip_opt.clone() else {
            return;
        };
        let now = std::time::Instant::now();
        if self.last_opt.is_some_and(|last| now.duration_since(last).as_secs_f32() < UI_CLICK_MIN_INTERVAL) {
            return;
        }
        self.last_opt = Some(now);

        let pitch = UI_CLICK_PITCH.0 + (UI_CLICK_PITCH.1 - UI_CLICK_PITCH.0) * self.random();
        let settings = Settings::get();
        let gain = SFX_GAIN * settings.sfx_volume / 0.7 * settings.volume; // SFX mixer group like the fireworks
        audio_engine.add(crate::audio::PcmClipPlay::new(clip, pitch, gain));
    }
}

// The flickering E of the logo (Beat Saber: FlickeringNeonSign on DefaultMenuEnvironment/Logo/
// EFlickering: on for 0.05 .. 0.8 s, off for 0.05 .. 0.15 s; off: sprite color black). The
// importer writes the logo with the E off as ui/logo_e_off.png.
struct LogoFlicker {
    on: bool,
    remaining: f32, // [s] until the next change
    rng: u32,
}

const LOGO_ON_DELAY: (f32, f32) = (0.05, 0.8);
const LOGO_OFF_DELAY: (f32, f32) = (0.05, 0.15);

impl LogoFlicker {
    fn new() -> Self {
        Self { on: true, remaining: 0.3, rng: 0x9E37_79B9 }
    }

    fn random(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng >> 8) as f32 / (1u32 << 24) as f32
    }

    // Returns the new state if it changed.
    fn update(&mut self, dt: f32) -> Option<bool> {
        self.remaining -= dt;
        if self.remaining > 0.0 {
            return None;
        }
        self.on = !self.on;
        let (min, max) = if self.on { LOGO_ON_DELAY } else { LOGO_OFF_DELAY };
        self.remaining = min + (max - min) * self.random();
        Some(self.on)
    }
}

// Smoke of the menu like Beat Saber's BigSmokePS (MenuEnvironmentCore/BigSmokePS, active while the
// graphics setting smokeGraphics, "Rauch", is on: GraphicSettingsConditionalActivator type 0).
// Particle system values of the scene: looping with prewarm, emission 0.5 per second, lifetime 5 s,
// at most 5 particles, start speed 0, start size 24..25 m, start rotation 0..2 pi, rotation over
// lifetime 1 degree per second, start color alpha 0.4, color over lifetime alpha keys 0 / 0.753 /
// 1 / 0.753 / 0 at 0 / 0.25 / 0.5 / 0.75 / 1 (linear), mesh particles (Cube), emitted at the
// origin (sphere radius 0.01). See p_menusmoke.wgsl for the rendering.
pub(crate) struct MenuSmoke {
    cubes: Vec<Rc<MenuSmokeCube>>,
    particles: Vec<SmokeParticle>,
    emit_acc: f32,
    rng: u32,
    enabled: bool,
    settings_check: f32, // [s] until the setting is read again
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SmokeParticle {
    pub age: f32,
    pub size: f32,
    pub rotation: f32,
}

pub(crate) const SMOKE_RATE: f32 = 0.5;
pub(crate) const SMOKE_LIFETIME: f32 = 5.0;
pub(crate) const SMOKE_MAX: usize = 5;
const SMOKE_SIZE: (f32, f32) = (24.0, 25.0);
const SMOKE_ANGULAR_VELOCITY: f32 = 0.017453292; // 1 degree per second
const SMOKE_START_ALPHA: f32 = 0.4;
const SMOKE_ALPHA_KEYS: [(f32, f32); 5] = [(0.0, 0.0), (0.25, 0.75294), (0.5, 1.0), (0.75, 0.75294), (1.0, 0.0)];

// Alpha of the particle color: start color alpha times the color over lifetime gradient.
pub(crate) fn smoke_alpha(age: f32) -> f32 {
    let t = (age / SMOKE_LIFETIME).clamp(0.0, 1.0);
    for pair in SMOKE_ALPHA_KEYS.windows(2) {
        let ((t0, a0), (t1, a1)) = (pair[0], pair[1]);
        if t <= t1 {
            return SMOKE_START_ALPHA * (a0 + (a1 - a0) * (t - t0) / (t1 - t0));
        }
    }
    0.0
}

impl MenuSmoke {
    fn new(cubes: Vec<Rc<MenuSmokeCube>>) -> Self {
        let mut smoke = Self { cubes, particles: Vec::new(), emit_acc: 0.0, rng: 0x2545_F491, enabled: Settings::get().smoke, settings_check: 0.5 };

        // Prewarm: the state after one loop (duration 5 s, like Unity's prewarm).
        let steps = 50;
        for _ in 0..steps {
            smoke.simulate(SMOKE_LIFETIME / steps as f32);
        }
        smoke
    }

    fn random(&mut self) -> f32 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 17;
        self.rng ^= self.rng << 5;
        (self.rng >> 8) as f32 / (1u32 << 24) as f32
    }

    pub(crate) fn simulate(&mut self, dt: f32) {
        for p in self.particles.iter_mut() {
            p.age += dt;
            p.rotation += SMOKE_ANGULAR_VELOCITY * dt;
        }
        self.particles.retain(|p| p.age < SMOKE_LIFETIME);

        self.emit_acc += SMOKE_RATE * dt;
        while self.emit_acc >= 1.0 {
            self.emit_acc -= 1.0;
            if self.particles.len() < SMOKE_MAX {
                let size = SMOKE_SIZE.0 + (SMOKE_SIZE.1 - SMOKE_SIZE.0) * self.random();
                let rotation = std::f32::consts::TAU * self.random();
                self.particles.push(SmokeParticle { age: 0.0, size, rotation });
            }
        }
    }

    fn update(&mut self, dt: f32) {
        self.settings_check -= dt;
        if self.settings_check <= 0.0 {
            self.settings_check = 0.5;
            self.enabled = Settings::get().smoke;
        }

        self.simulate(dt);

        for (index, cube) in self.cubes.iter().enumerate() {
            match self.particles.get(index) {
                Some(p) if self.enabled => {
                    cube.set(p.rotation, p.size, smoke_alpha(p.age));
                    cube.set_visible(true);
                }
                _ => cube.set_visible(false),
            }
        }
    }
}

// Audio latency settings (tab "SPIELEROPTIONEN" of the level selection): the requests of the
// window (UI thread) to the menu.
#[derive(Default)]
struct LatencyUiShared {
    tab: i32,
    requests: Vec<String>,
}

// Beat Saber's VisualMetronome with its sound while "Audiolatenz überschreiben" is on and the tab is
// shown, and the tap test "Latenz messen" (see audio/latency.rs).
struct LatencyCalibration {
    metronome_opt: Option<(ClickTrackHandle, AudioTimestamp)>,
    visual: VisualMetronome,
    zero_offset: f32,
    test_opt: Option<TapTest>,
    result_opt: Option<TapResult>,
    failed: bool,
    prev_click: [bool; 2],
    last_text: String,
    last_system_push: Option<std::time::Instant>,
}

struct TapTest {
    _handle: ClickTrackHandle,
    ts: AudioTimestamp,
    clicks: Vec<f64>,
    taps: Vec<f64>,
}

impl LatencyCalibration {
    fn new() -> Self {
        Self {
            metronome_opt: None,
            visual: VisualMetronome::new(),
            zero_offset: 0.0,
            test_opt: None,
            result_opt: None,
            failed: false,
            prev_click: [false; 2],
            last_text: String::new(),
            last_system_push: None,
        }
    }

    // The menu music is faded out while the metronome or the tap test plays (Beat Saber:
    // AudioLatencyViewController.DidActivate, SongPreviewPlayer.FadeOut).
    fn plays(&self) -> bool {
        self.metronome_opt.is_some() || self.test_opt.is_some()
    }
}

// A pose without clicks: during the tap test the trigger presses are taps, not UI clicks.
struct NoClickPose<'a>(&'a dyn ScenePose);

impl ScenePose for NoClickPose<'_> {
    fn get_pos(&self) -> &Vector3<f32> {
        self.0.get_pos()
    }

    fn get_rot(&self) -> &Quaternion<f32> {
        self.0.get_rot()
    }

    fn get_click(&self) -> bool {
        false
    }

    fn get_firm_click(&self) -> bool {
        false
    }

    fn get_pause_button(&self) -> bool {
        false
    }

    fn get_scroll(&self) -> ScenePoseScroll {
        self.0.get_scroll()
    }

    fn get_render(&self) -> bool {
        self.0.get_render()
    }

    fn apply_haptic(&self) {
        self.0.apply_haptic();
    }

    fn apply_haptic_preset(&self, duration: f32, amplitude: f32) {
        self.0.apply_haptic_preset(duration, amplitude);
    }
}

// Streaks of the fireworks at most (FireworkItem: 70 particles, at most about 8 items at a time).
const MAX_FIREWORK_STREAKS: usize = 600;
// Serial of the "LevelCleared" clip in the SongPreviewPlayer (no song preview).
const LEVEL_CLEARED_SERIAL: usize = usize::MAX;

// After a level like in Beat Saber (see results.rs): the menu lights of the results
// (SoloFreePlayFlowCoordinator, MenuLightsManager), on a new highscore the fireworks
// (ResultsViewController.StartFireworksAfterDelay, FireworksController) with their sounds.
struct ResultsFx {
    lights: MenuLights,
    fireworks: Fireworks,
    fireworks_delay_opt: Option<f32>, // [s] until the fireworks start
    streaks: Box<[Rc<TubeLight>]>, // Only with results.
    visible_streaks: usize,
    sounds: Vec<Arc<[u8]>>, // Fireworks1 .. Fireworks6 (imported from Beat Saber)
    playing: Vec<AudioFileHandle>, // One shots of the explosion sounds
}

impl ResultsFx {
    fn stop_fireworks(&mut self) {
        self.fireworks_delay_opt = None;
        self.fireworks.set_enabled(false);
    }
}

enum SearchMessage {
    PreviewStart(AssetFileBox, Option<PreviewSegment>, f32, usize), // (.., music volume [dB], serial)
    GameStart(AssetManagerRc, SongInfo, usize, Option<(f32, f32)>), // (.., practice start and speed)
    #[cfg(feature = "test")]
    TestStart,
}

struct SearchState {
    active_info_opt: Option<ActiveInfo>,
    preview_serial: usize,
    // The level played before is selected again after the level: like in Beat Saber (the menu
    // stays as it was, LevelCollectionViewController keeps its selection) without starting its
    // preview, the menu music plays (SongPreviewPlayer.OnEnable).
    select_without_preview: bool,
    // No level is selected (anymore): the menu music is crossfaded in (Beat Saber:
    // CrossfadeToDefault), handled by the main thread.
    to_default: bool,
}

// Main menu like in Beat Saber (SOLO shows the level selection, its back button the main menu).
enum MainMenuMessage {
    Solo,
    Settings,
    Back,
}

enum ResultsMessage {
    Continue,
    Restart,
}

// The level of the results (for the restart button).
struct RestartInfo {
    asset_mgr: AssetManagerRc,
    beatmap_info_index: usize,
    practice: bool,
    practice_start: f32,
    practice_speed: f32,
}

// Level selection like in Beat Saber: tabs with the music packs (imported from Beat Saber),
// the own maps, the favorites and the search (local songs and BeatSaver).
const PACK_ID_CUSTOM: &str = "rsaber:custom";
// _Color of the menu's fog ring, set by InstancedMaterialLightWithId (light id 1 of
// DefaultMenuLightsPreset: MenuEnvLight3 (0.204, 0.333, 0.416), alpha 1; _intensity 3, not HDR):
// rgb converted to linear by Unity, alpha = 1 * 3.
const MENU_FOG_RING_COLOR: [f32; 4] = [0.0343, 0.0908, 0.1441, 3.0];
const MENU_BACKGROUND: [f64; 3] = [0.006, 0.010, 0.022]; // Linear, dark blue like Beat Saber's menu.
const MENU_STARS: usize = 300;
const TAB_PACKS: i32 = 0;
const TAB_CUSTOM: i32 = 1;
const TAB_FAVORITES: i32 = 2;
const TAB_SEARCH: i32 = 3;
const TAB_BEATSAVER: i32 = 4; // BeatSaver browser (like the "More Songs" mods of Beat Saber).
const PACK_ID_NEW_PLAYLIST: &str = "rsaber:new-playlist";
const BEATSAVER_ORDERS: [&str; 5] = ["Latest", "Relevance", "Rating", "Curated", "Duration"]; // See SearchWindow.order.

struct PackEntry {
    id: String,
    name: String,
    cover_opt: Option<(Url, String)>, // (map, cover filename)
    cover_data_opt: Option<Vec<u8>>, // Encoded image (playlists).
    tab: i32,
}

// Levels of the list which are not in the maps folder: BeatSaver search results or the songs of
// a playlist which are not downloaded.
enum Remote {
    None,
    Search,
    Maps(Vec<PlaylistSong>),
    UserPlaylists(String), // Playlists of a BeatSaver user.
    BsPlaylist(u64), // Maps of a BeatSaver playlist.
}

enum RemoteEntry<'a> {
    Song(&'a BeatSaverSong),
    Missing(&'a PlaylistSong), // Not found on BeatSaver (yet).
}

// Downloads of the BeatSaver browser and of the playlists ("FEHLENDE LADEN"), one after another.
struct DownloadState {
    handle_opt: Option<Handle>,
    queue: VecDeque<DownloadJob>,
}

struct DownloadJob {
    url: Url,
    filename: String,
    key: String,
    refresh: bool, // Update the list afterwards.
}

type SearchFunc = Arc<dyn Fn() + Send + Sync>;

// Context of the handlers of the BeatSaver browser and the playlists.
#[derive(Clone)]
struct LibraryCtx {
    net_manager_exec: NetManagerExecutor<UILoop>,
    ui_loop: UILoop,
    search: SearchFunc,
    search_window_state_mutex: Arc<Mutex<SearchState>>,
    download_state: Arc<Mutex<DownloadState>>,
    vkbd_window_weak: slintimpl::Weak<VirtualKeyboardWindow>,
    vkbd_window_func_opt_mutex: VirtualKeyboardFuncMutex,
    vkbd_window_tx: mailbox::Sender<VirtualKeyboardMessage>,
}

struct ActiveInfo {
    item_index: usize,
    preview_active: bool,
}


enum VirtualKeyboardMessage {
    Open,
    Close,
}

type VirtualKeyboardFuncMutex = Arc<Mutex<Option<Arc<dyn Fn(String) + Send + Sync>>>>;

enum UpdateItemOp {
    Clear,
    Active(usize),
    PreviewStop,
}

impl Menu {
    fn new(param: MenuParam, asset_mgr: AssetManagerRc, output_device: OutputDeviceRc, stats: StatsRc, audio_engine: AudioEngineRc, ui_manager: UIManagerRc, net_manager: &NetManager) -> Result<Self, String> {
        // Prepare.

        let mut model_reg = ModelRegistry::new(Arc::clone(&asset_mgr), Rc::clone(&output_device), Rc::clone(&ui_manager));
        let ui_loop = ui_manager.get_ui_loop();

        // Implementation notes:
        // - Weak window references in event handlers (on_*):
        //   - If a weak reference to its parent window is unwrapped (window_weak.unwrap()),
        //     then it is safe.
        //   - Otherwise, if it is a weak reference to a different window, then testing
        //     is needed (window_weak.upgrade()).
        // - For net_manager_exec.submit():
        //   - The done_func closure is executed on the UI thread, if the returned handle
        //     is still alive.
        //   - Don't store strong references (owned, Rc, Arc) of handles in the done_func
        //     closure, as this would make cancelling of requests impossible.
        // TODO: Rework: would be nice if we can replace/simplify Arc/Mutex with Rc/RefCell in the
        // window + net_manager logic.

        // Setup virtual keyboard window.
        // TODO: move into UISubr, since it is common?

        let (vkbd_window_tx, vkbd_window_rx) = mailbox::mailbox();
        let vkbd_window_func_opt_mutex: VirtualKeyboardFuncMutex = Arc::new(Mutex::new(None));

        let window_param = WindowParam::new(960, 320, { // KeyboardWrapper: 96 x 32 units.
            let vkbd_window_tx = vkbd_window_tx.clone();
            let vkbd_window_func_opt_mutex = Arc::clone(&vkbd_window_func_opt_mutex);
            
            || {
                let window = VirtualKeyboardWindow::new().unwrap();
                window.set_ui_fx(); // Hover haptics and click sounds (Beat Saber: VRInputModule, BasicUIAudioManager).

                window.on_pressed({
                    let window_weak = window.as_weak();
                    
                    move |value| {
                        // Send key events.

                        let window = window_weak.unwrap();
                        window.handle_key(value);
                    }
                });

                window.on_edited({
                    let vkbd_window_func_opt_mutex = Arc::clone(&vkbd_window_func_opt_mutex);

                    move |value| {
                        // Value has been changed.

                        let func_opt = vkbd_window_func_opt_mutex.lock().unwrap().as_ref().map(Arc::clone);

                        // Invoke callback (the lock has been already released).

                        if let Some(func) = func_opt {
                            func(value.into());
                        }
                    }
                });

                window.on_enter(move || {
                    // Remove callback: the remaining keystrokes (if any) will be discarded.

                    let mut vkbd_window_func_opt = vkbd_window_func_opt_mutex.lock().unwrap();
                    *vkbd_window_func_opt = None;

                    // Close keyboard.

                    vkbd_window_tx.send(VirtualKeyboardMessage::Close).unwrap();
                });

                window
            }
        });

        // Beat Saber: the KeyboardContainer is a screen of the screen system, the keyboard is a
        // modal view in its middle, in front of the main screen (here 2 cm in front of it).
        let vkbd_window = model_reg.create(window_param);
        set_screen_size(&vkbd_window, 960, 320);
        {
            let r = SCREEN_CURVE_RADIUS - 0.02;
            vkbd_window.set_curve_radius(r);
            vkbd_window.set_fog_background(true);
            vkbd_window.set_pos(&Vector3::new(0.0, SCREEN_DIST - SCREEN_CURVE_RADIUS + r, SCREEN_HEIGHT));
            vkbd_window.set_rot(&Quaternion::from_angle_z(Rad(0.0)));
        }

        // Version and diagnostic information (the about window of rsaber), shown in the
        // settings. On some platforms, the diagnostic information is a multiline string.

        let output_info = output_device.get_output_info();
        let info_text = format!("rsaber {} · {}", APP_VERSION.as_str(), output_info.get_diags().iter().map(|diag| diag.replace("\n", ", ")).collect::<Vec<_>>().join(" · "));

        // Screen right of the level selection like the leaderboard of Beat Saber (local best
        // scores). The level selection updates it.

        let leaderboard_weak: Arc<Mutex<Option<slintimpl::Weak<LeaderboardWindow>>>> = Arc::new(Mutex::new(None));

        let window_param = WindowParam::new(1200, 800, {
            let leaderboard_weak = Arc::clone(&leaderboard_weak);

            move || {
                let window = LeaderboardWindow::new().unwrap();
                *leaderboard_weak.lock().unwrap() = Some(window.as_weak());
                window
            }
        });

        let leaderboard_window = model_reg.create(window_param);
        leaderboard_window.set_visible(true);
        // Beat Saber's RightScreen (ScreenContainer, anchored x +140 units).
        set_screen_size(&leaderboard_window, 1200, 800); // RightScreen / PlatformLeaderboardViewController 120 x 80 units.
        place_on_screen_cylinder(&leaderboard_window, -SIDE_SCREEN_X / SCREEN_CURVE_RADIUS, SCREEN_HEIGHT);

        // Setup settings window (player options, like in Beat Saber).

        let env_info = crate::environment::get_env_info();

        let head_height_mutex: Arc<Mutex<Option<f32>>> = Arc::new(Mutex::new(None));
        let latency_ui_mutex: Arc<Mutex<LatencyUiShared>> = Arc::new(Mutex::new(LatencyUiShared::default()));

        // Beat Saber's left screen: 120 x 80 UI units (MenuCore/UI/ScreenSystem/ScreenContainer/
        // LeftScreen), 10 px per unit like the level selection.
        let window_param = WindowParam::new(1200, 800, {
            let head_height_mutex = Arc::clone(&head_height_mutex);
            let latency_ui_mutex = Arc::clone(&latency_ui_mutex);

            move || {
                let window = SettingsWindow::new().unwrap();
                window.set_ui_fx(); // Hover haptics and click sounds (Beat Saber: VRInputModule, BasicUIAudioManager).

                let settings = Settings::get();
                window.set_reduce_debris(settings.reduce_debris);
                window.set_audio_latency_override(settings.audio_latency_override);
                window.set_audio_latency_auto(settings.audio_latency_auto);

                window.on_tab_changed({
                    let latency_ui_mutex = Arc::clone(&latency_ui_mutex);

                    move |tab| {
                        latency_ui_mutex.lock().unwrap().tab = tab;
                    }
                });

                window.on_latency_test({
                    let latency_ui_mutex = Arc::clone(&latency_ui_mutex);

                    move |cmd| {
                        latency_ui_mutex.lock().unwrap().requests.push(cmd.to_string());
                    }
                });
                window.set_env_effects(settings.env_effects.to_index());
                window.set_env_effects_expert_plus(settings.env_effects_expert_plus.to_index());
                window.set_override_environments(settings.override_environments);
                window.set_hide_spawn_effect(settings.hide_note_spawn_effect);
                window.set_adaptive_sfx(settings.adaptive_sfx);
                window.set_arc_haptic(settings.arcs_haptic_feedback);
                window.set_auto_restart(settings.auto_restart);
                window.set_haptic_feedback(settings.haptic_feedback);
                window.set_bs_environment(settings.bs_environment);
                window.set_env_colors(settings.env_colors_from_environment);
                window.set_show_perf(settings.show_perf);
                window.set_override_colors(settings.override_colors);
                window.set_bloom(settings.bloom);
                window.set_smoke(settings.smoke);
                window.set_mirror(settings.mirror);
                window.set_split_scene(settings.split_scene_profile);
                window.set_foveation_eye_tracked(settings.foveation_eye_tracked);
                window.set_left_handed(settings.left_handed);
                window.set_auto_height(settings.auto_player_height);
                window.set_no_huds(settings.no_texts_and_huds);
                window.set_advanced_hud(settings.advanced_hud);
                window.set_env_info(env_info.into());
                window.set_info_text(info_text.as_str().into());
                Self::update_settings_texts(&window, &settings);
                Self::init_modifiers(&window, &settings);

                window.on_toggle_modifier({
                    let window_weak = window.as_weak();

                    move |index| {
                        let window = window_weak.unwrap();

                        Settings::update(|settings| {
                            let mut modifiers = settings.get_modifiers();
                            modifiers.toggle(index.max(0) as usize);
                            settings.no_fail = modifiers.is_on(crate::modifiers::Modifier::NoFail);
                            settings.modifiers = modifiers.to_keys();
                        });

                        Self::update_modifiers(&window, &Settings::get());
                    }
                });

                window.on_changed({
                    let window_weak = window.as_weak();

                    move || {
                        let window = window_weak.unwrap();

                        Settings::update(|settings| {
                            settings.reduce_debris = window.get_reduce_debris();
                            settings.audio_latency_override = window.get_audio_latency_override();
                            settings.audio_latency_auto = window.get_audio_latency_auto();
                            settings.env_effects = EnvEffects::from_index(window.get_env_effects());
                            settings.env_effects_expert_plus = EnvEffects::from_index(window.get_env_effects_expert_plus());
                            settings.override_environments = window.get_override_environments();
                            if settings.override_environments && settings.override_environment.is_empty() {
                                settings.override_environment = crate::environment::DEFAULT_ENV_NAME.to_string();
                            }
                            settings.hide_note_spawn_effect = window.get_hide_spawn_effect();
                            settings.adaptive_sfx = window.get_adaptive_sfx();
                            settings.arcs_haptic_feedback = window.get_arc_haptic();
                            settings.auto_restart = window.get_auto_restart();
                            settings.haptic_feedback = window.get_haptic_feedback();
                            settings.bs_environment = window.get_bs_environment();
                            settings.env_colors_from_environment = window.get_env_colors();
                            settings.show_perf = window.get_show_perf();
                            settings.override_colors = window.get_override_colors();
                            settings.bloom = window.get_bloom();
                            settings.smoke = window.get_smoke();
                            settings.mirror = window.get_mirror();
                            settings.split_scene_profile = window.get_split_scene();
                            settings.foveation_eye_tracked = window.get_foveation_eye_tracked();
                            settings.left_handed = window.get_left_handed();
                            settings.auto_player_height = window.get_auto_height();
                            settings.no_texts_and_huds = window.get_no_huds();
                            settings.advanced_hud = window.get_advanced_hud();
                        });

                        Self::update_settings_texts(&window, &Settings::get()); // The audio latency depends on its override.
                    }
                });

                // Steps like in Beat Saber: height 1 cm, volumes and trail 10 %, room 5 cm and 5°.

                window.on_step({
                    let window_weak = window.as_weak();

                    move |id, dir| {
                        let window = window_weak.unwrap();
                        let dir = dir as f32;

                        Settings::update(|settings| {
                            match id.as_str() {
                                "height" => settings.player_height = (settings.player_height + dir * 0.01).clamp(1.0, 2.5),
                                "sfx" => settings.sfx_volume = Self::step_percent(settings.sfx_volume, dir),
                                // Beat Saber "Audiolatenz" (0..300 ms), only with "Audiolatenz überschreiben".
                                "latency" if settings.audio_latency_override => {
                                    let steps = (settings.audio_latency / AUDIO_LATENCY_STEP).round() + dir;
                                    settings.audio_latency = (steps * AUDIO_LATENCY_STEP).clamp(0.0, AUDIO_LATENCY_MAX);
                                },
                                "trail" => settings.saber_trail_intensity = Self::step_percent(settings.saber_trail_intensity, dir),
                                // Custom sabers (imported .saber files), "" is the default saber.
                                "saber" => {
                                    let mut ids = vec![String::new()];
                                    ids.extend(crate::environment::list_custom_sabers().into_iter().map(|(id, _, _)| id));

                                    let current = ids.iter().position(|id| *id == settings.custom_saber).unwrap_or(0) as i32;
                                    let next = (current + dir as i32).rem_euclid(ids.len() as i32) as usize;
                                    settings.custom_saber = ids[next].clone();
                                },
                                "volume" => settings.volume = Self::step_percent(settings.volume, dir),
                                // Beat Saber "Menü-Musiklautstärke" (ambientVolumeScale, 0..1).
                                "menu-volume" => settings.menu_music_volume = Self::step_percent(settings.menu_music_volume, dir),
                                // Beat Saber "Arc-Sichtbarkeit": Keine, Niedrig, Standard, Hoch.
                                "arc-visibility" => settings.arc_visibility = (settings.arc_visibility as i32 + dir as i32).clamp(0, crate::settings::ARC_VISIBILITY_NAMES.len() as i32 - 1) as u32,
                                // Beat Saber "Sprungdauer (Art)": Dynamisch, Statisch.
                                "jump-type" => settings.note_jump_static = dir > 0.0,
                                // "Sprungdauer" 0.2 .. 1.0 s (static) or "Noten-Sprung-Offset" (dynamic).
                                "jump-value" => {
                                    if settings.note_jump_static {
                                        let list = crate::settings::NOTE_JUMP_FIXED_DURATIONS;
                                        let current = list.iter().position(|value| (value - settings.note_jump_fixed_duration).abs() < 0.01).unwrap_or(3) as i32;
                                        settings.note_jump_fixed_duration = list[(current + dir as i32).clamp(0, list.len() as i32 - 1) as usize];
                                    } else {
                                        let list = crate::settings::NOTE_JUMP_START_BEAT_OFFSETS;
                                        let current = list.iter().position(|(value, _)| (value - settings.note_jump_start_beat_offset).abs() < 0.01).unwrap_or(2) as i32;
                                        settings.note_jump_start_beat_offset = list[(current + dir as i32).clamp(0, list.len() as i32 - 1) as usize].0;
                                    }
                                },
                                // Environments for "Standardumgebungen überschreiben".
                                "override-env" => {
                                    let names = crate::environment::list_override_environments();
                                    if !names.is_empty() {
                                        let current = names.iter().position(|name| name.eq_ignore_ascii_case(&settings.override_environment)).map_or(-1, |index| index as i32);
                                        let next = (current + dir as i32).rem_euclid(names.len() as i32) as usize;
                                        settings.override_environment = names[next].clone();
                                    }
                                },
                                // Beat Saber controller settings: position -10 .. 10 cm, rotation -180 .. 180°
                                // (ControllersTransformSettings sliders; here steps of 0.5 cm and 1°).
                                "ctrl-pos-x" | "ctrl-pos-y" | "ctrl-pos-z" => {
                                    let axis = match id.as_str() { "ctrl-pos-x" => 0, "ctrl-pos-y" => 1, _ => 2 };
                                    let value = ((settings.controller_position[axis] * 200.0).round() + dir) / 200.0;
                                    settings.controller_position[axis] = value.clamp(-0.1, 0.1);
                                },
                                "ctrl-rot-x" | "ctrl-rot-y" | "ctrl-rot-z" => {
                                    let axis = match id.as_str() { "ctrl-rot-x" => 0, "ctrl-rot-y" => 1, _ => 2 };
                                    settings.controller_rotation[axis] = (settings.controller_rotation[axis].round() + dir).clamp(-180.0, 180.0);
                                },
                                // Beat Saber "Pausedrücken-Dauer": Sofort, Lang.
                                "pause-press" => settings.pause_long_press = dir > 0.0,
                                // Beat Saber "Kantenglättung": aus, 2x, 4x (after a restart).
                                "antialiasing" => {
                                    const LEVELS: [u32; 3] = [1, 2, 4];
                                    let current = LEVELS.iter().position(|level| *level == settings.antialiasing).unwrap_or(2) as i32;
                                    settings.antialiasing = LEVELS[(current + dir as i32).clamp(0, LEVELS.len() as i32 - 1) as usize];
                                },
                                // Foveated rendering levels like Beat Saber on Quest (Off .. HighTop).
                                "fov-game" => settings.foveation_gameplay = (settings.foveation_gameplay as i32 + dir as i32).clamp(0, crate::output::fdmpattern::FOVEATION_LEVELS.len() as i32 - 1) as u32,
                                "fov-menu" => settings.foveation_menu = (settings.foveation_menu as i32 + dir as i32).clamp(0, crate::output::fdmpattern::FOVEATION_LEVELS.len() as i32 - 1) as u32,
                                // Beat Saber render scale 0.8 .. 1.8 (after a restart).
                                "render-scale" => {
                                    let levels = crate::settings::RENDER_SCALES;
                                    let current = levels.iter().position(|level| (level - settings.render_scale).abs() < 0.01).unwrap_or(2) as i32;
                                    settings.render_scale = levels[(current + dir as i32).clamp(0, levels.len() as i32 - 1) as usize];
                                },
                                "room-x" => settings.room_center[0] = Self::step_room(settings.room_center[0], dir),
                                "room-y" => settings.room_center[1] = Self::step_room(settings.room_center[1], dir),
                                "room-z" => settings.room_center[2] = Self::step_room(settings.room_center[2], dir),
                                "room-rot" => settings.room_rotation = (settings.room_rotation + dir * 5.0).rem_euclid(360.0),
                                "scheme" => {
                                    // User schemes first, then the presets (default colors of the environments).
                                    let mut ids: Vec<String> = (0..crate::settings::USER_COLOR_SCHEMES).map(|index| format!("user{}", index)).collect();
                                    ids.extend(crate::environment::list_color_presets().iter().map(|(name, _, _)| name.clone()));

                                    let current = ids.iter().position(|id| id.eq_ignore_ascii_case(&settings.color_scheme)).unwrap_or(0) as i32;
                                    let next = (current + dir as i32).rem_euclid(ids.len() as i32) as usize;
                                    settings.color_scheme = ids[next].clone();
                                },
                                "slot" => {
                                    let slot = (window.get_color_slot() + dir as i32).rem_euclid(crate::settings::COLOR_SLOT_NAMES.len() as i32);
                                    window.set_color_slot(slot);
                                },
                                "hue" | "sat" | "val" => {
                                    if let Some(index) = settings.color_scheme.strip_prefix("user").and_then(|index| index.parse::<usize>().ok()) && index < crate::settings::USER_COLOR_SCHEMES {
                                        let slot = window.get_color_slot().max(0) as usize;
                                        let scheme = &mut settings.user_color_schemes[index];
                                        let (mut h, mut s, mut v) = rgb_to_hsv(scheme.get(slot));

                                        match id.as_str() {
                                            "hue" => h = (h + dir * 5.0).rem_euclid(360.0),
                                            "sat" => s = (s + dir * 0.05).clamp(0.0, 1.0),
                                            _ => v = (v + dir * 0.05).clamp(0.0, 1.0),
                                        }

                                        scheme.set(slot, hsv_to_rgb(h, s, v));
                                    }
                                },
                                _ => {}
                            }
                        });

                        Self::update_settings_texts(&window, &Settings::get());
                    }
                });

                window.on_measure_height({
                    let window_weak = window.as_weak();
                    let head_height_mutex = Arc::clone(&head_height_mutex);

                    move || {
                        let window = window_weak.unwrap();

                        if let Some(head_height) = *head_height_mutex.lock().unwrap() {
                            // Beat Saber measures the head above the floor of the room (pseudo local
                            // position), independent of the room adjustment.
                            let head_height = head_height + Settings::get_play_space().room_center[2];

                            Settings::update(|settings| {
                                settings.player_height = (head_height + super::game::HEAD_TO_PLAYER_HEIGHT).clamp(1.0, 2.5);
                            });

                            Self::update_settings_texts(&window, &Settings::get());
                        }
                    }
                });

                window.on_reset_controller({
                    let window_weak = window.as_weak();

                    move || {
                        let window = window_weak.unwrap();

                        Settings::update(|settings| {
                            settings.controller_position = [0.0; 3];
                            settings.controller_rotation = [0.0; 3];
                        });

                        Self::update_settings_texts(&window, &Settings::get());
                    }
                });

                window.on_reset_room({
                    let window_weak = window.as_weak();

                    move || {
                        let window = window_weak.unwrap();

                        Settings::update(|settings| {
                            settings.room_center = [0.0; 3];
                            settings.room_rotation = 0.0;
                        });

                        Self::update_settings_texts(&window, &Settings::get());
                    }
                });

                window
            }
        });

        let settings_window = model_reg.create(window_param);
        settings_window.set_visible(true);
        // Beat Saber's LeftScreen (anchored x -140 units = main half width 80 + left half width 60).
        set_screen_size(&settings_window, 1200, 800);
        place_on_screen_cylinder(&settings_window, SIDE_SCREEN_X / SCREEN_CURVE_RADIUS, SCREEN_HEIGHT);

        // Main menu like in Beat Saber: shown at the start, the level selection after a level.

        let (main_menu_tx, main_menu_rx) = mailbox::mailbox::<MainMenuMessage>();
        let in_solo = param.results_opt.is_some() || LAST_LEVEL.lock().unwrap().is_some();

        // Setup search window.

        let (search_window_tx, search_window_rx) = mailbox::mailbox();
        let search_window_state_mutex = Arc::new(Mutex::new(SearchState {
            active_info_opt: None,
            preview_serial: 0,
            select_without_preview: false,
            to_default: false,
        }));

        let window_param = WindowParam::new(1600, 800, {
            let net_manager_exec = net_manager.create_executor(ui_loop.clone());
            let ui_loop = ui_loop.clone();
            let vkbd_window_weak = vkbd_window.as_weak::<VirtualKeyboardWindow>();
            let search_window_state_mutex = Arc::clone(&search_window_state_mutex);
            let main_menu_tx = main_menu_tx.clone();

            move || {
                let window = SearchWindow::new().unwrap();
                window.set_ui_fx(); // Hover haptics and click sounds (Beat Saber: VRInputModule, BasicUIAudioManager).
                window.set_items(slintimpl::ModelRc::new(slintimpl::VecModel::default()));
                window.set_bs_playlists(slintimpl::ModelRc::new(slintimpl::VecModel::default()));
                Self::update_bs_recent_users(&window);

                // Icons of the level params (Beat Saber's LevelParamsPanel sprites), if imported.
                if let (Some(nps), Some(notes), Some(walls), Some(bombs)) = (Self::ui_icon("NPSIcon"), Self::ui_icon("GameNoteIcon"), Self::ui_icon("ObstacleIcon"), Self::ui_icon("BombIcon")) {
                    window.set_icon_nps(nps);
                    window.set_icon_notes(notes);
                    window.set_icon_walls(walls);
                    window.set_icon_bombs(bombs);
                    window.set_imported_icons(true);
                }
                if let Some(icon) = Self::ui_icon("LoadingIndicator") {
                    window.set_icon_loading(icon);
                    window.set_has_icon_loading(true);
                }
                window.set_letters(slintimpl::ModelRc::new(slintimpl::VecModel::default()));
                window.set_packs(slintimpl::ModelRc::new(slintimpl::VecModel::default()));
                Self::set_bs_filter_rows(&window);

                let handles_mutex = Arc::new(Mutex::new(Vec::new()));

                // Construct search method:
                // - Before calling search(), caller should ensure that the SearchWindow is still alive.
                // - The search method (owned by SearchWindow and VirtualKeyboardWindow (via vkbd_window_func_opt_mutex))
                //   has weak reference to handles_mutex. The handles_mutex is having the same lifecycle as the SearchWindow.
                //   If the SearchWindow is dropped, then all in-progress fetches will be terminated as well.

                let search = Arc::new({
                    let net_manager_exec = net_manager_exec.clone();
                    let search_window_state_mutex = Arc::clone(&search_window_state_mutex);
                    let window_weak = window.as_weak();
                    let handles_mutex_weak = Arc::downgrade(&handles_mutex);

                    move || {
                        let window = window_weak.unwrap();

                        SEARCH_DEBOUNCE.bump(); // A pending search of the keyboard is replaced by this one.

                        let query = window.get_query();
                        let order = BEATSAVER_ORDERS.get(window.get_order_index() as usize).copied().unwrap_or(BEATSAVER_ORDERS[0]);
                        let ascending = window.get_ascending();

                        window.set_mode(SearchWindowMode::Message);
                        window.set_show_detail(false);
                        window.set_loading(true); // LoadingControl.ShowLoading
                        window.set_message("Suche ...".into());

                        // Clear active item. Since UI- and main-thread are running parallel, preview_serial is used
                        // to match the actual audio file. A new list without a selected level: the menu
                        // music like Beat Saber (LevelCollectionViewController.SetData: CrossfadeToDefault).

                        {
                            let mut search_window_state = search_window_state_mutex.lock().unwrap();

                            search_window_state.preview_serial += 1;
                            search_window_state.to_default = true;
                            Self::update_item(&window, &mut search_window_state, UpdateItemOp::Clear);
                        }

                        // Terminate in-progress fetches.

                        let handles_mutex = handles_mutex_weak.upgrade().unwrap();
                        let mut handles = handles_mutex.lock().unwrap();
                        handles.clear();

                        // Level selection like in Beat Saber: the music packs (imported DLC
                        // packs), the own maps, the favorites and the search.

                        let tab = window.get_tab();
                        let pack_entries = Self::get_pack_entries();

                        // The packs are identified by their ids: playlists can be added, renamed
                        // (sorted by title) and deleted.

                        let old_packs = window.get_packs();
                        let pack_ids = [window.get_pack_index(), window.get_tab0_pack(), window.get_tab1_pack()].map(|index| {
                            usize::try_from(index).ok().and_then(|index| old_packs.row_data(index)).map(|pack| pack.id.to_string())
                        });

                        if old_packs.row_count() > 0 {
                            let index_of = |id_opt: &Option<String>| id_opt.as_ref().and_then(|id| pack_entries.iter().position(|entry| &entry.id == id)).map_or(-1, |index| index as i32);
                            window.set_pack_index(index_of(&pack_ids[0]));
                            window.set_tab0_pack(index_of(&pack_ids[1]));
                            window.set_tab1_pack(index_of(&pack_ids[2]));
                        }

                        for (index, url, cover_filename) in Self::update_packs(&window, &pack_entries) {
                            let handle = net_manager_exec.submit(LocalCoverRequest::new(url, cover_filename), {
                                let window_weak = window_weak.clone();
                                let pack_id = pack_entries[index].id.clone();

                                move |r| {
                                    if let Ok(img_raw) = r {
                                        let window = window_weak.unwrap();
                                        Self::set_pack_img(&window, index, &pack_id, &img_raw);
                                    }
                                }
                            });

                            handles.push(handle);
                        }

                        let tab_packs: Vec<usize> = (0..pack_entries.len()).filter(|index| pack_entries[*index].tab == tab).collect();
                        window.set_pack_count(tab_packs.len() as i32);

                        let favorites = Settings::get().favorites;
                        let mut in_playlist = false;

                        let (local_songs, remote, list_title, empty_message): (Vec<LocalSong>, Remote, String, &str) = match tab {
                            TAB_PACKS | TAB_CUSTOM => {
                                // Selected pack of the tab (the last one, if the tab is selected again).

                                let last_pack_index = if tab == TAB_PACKS { window.get_tab0_pack() } else { window.get_tab1_pack() };
                                let selectable = |pack_index: &usize| tab_packs.contains(pack_index) && pack_entries[*pack_index].id != PACK_ID_NEW_PLAYLIST;
                                let pack_index_opt = choose_pack_index(&[window.get_pack_index(), last_pack_index], &tab_packs, selectable);

                                match pack_index_opt {
                                    Some(pack_index) => {
                                        window.set_pack_index(pack_index as i32);
                                        if tab == TAB_PACKS {
                                            window.set_tab0_pack(pack_index as i32);
                                        } else {
                                            window.set_tab1_pack(pack_index as i32);
                                        }

                                        let entry = &pack_entries[pack_index];

                                        if Playlist::is_id(&entry.id) {
                                            in_playlist = true;

                                            match Playlist::find(&entry.id) {
                                                Some(playlist) => {
                                                    let (local_songs, missing) = Self::get_playlist_songs(&playlist);

                                                    window.set_playlist_info(match missing.len() {
                                                        0 => format!("{} Songs", local_songs.len()),
                                                        len => format!("{} Songs, davon {} nicht heruntergeladen", local_songs.len() + len, len),
                                                    }.into());

                                                    (local_songs, Remote::Maps(missing), playlist.get_title(), "Diese Playlist ist leer: füge Songs mit \"ZUR PLAYLIST\" in den Level-Details hinzu (auch aus dem BeatSaver-Tab).")
                                                },
                                                None => (Vec::new(), Remote::None, entry.name.clone(), "Die Playlist wurde nicht gefunden."),
                                            }
                                        } else {

                                        let mut local_songs: Vec<_> = LocalSong::scan("").into_iter().filter(|local_song| match local_song.get_pack_opt() {
                                            Some(pack) => pack.id == entry.id,
                                            None => entry.id == PACK_ID_CUSTOM,
                                        }).collect();

                                        // Songs of a music pack in the order of Beat Saber (the scan sorts by name).
                                        local_songs.sort_by_key(|local_song| local_song.get_pack_opt().map_or(i64::MAX, |pack| pack.index));

                                        (local_songs, Remote::None, entry.name.clone(), "Keine Level gefunden")
                                        }
                                    },
                                    None if tab == TAB_PACKS => (Vec::new(), Remote::None, "Musikpakete".to_string(), "Keine Musikpakete: die Songs von Beat Saber lassen sich mit tools/bs_env_import/bs_dlc_import.py importieren."),
                                    None => (Vec::new(), Remote::None, "Benutzerdefinierte Level".to_string(), "Du hast keine benutzerdefinierten Songs (Ordner maps). Neue Songs gibt es im BeatSaver-Tab."),
                                }
                            },
                            TAB_FAVORITES => {
                                let local_songs = LocalSong::scan("").into_iter().filter(|local_song| favorites.iter().any(|favorite| favorite == local_song.get_url().as_str())).collect();
                                (local_songs, Remote::None, "Favoriten".to_string(), "Keine Songs wurden zu den Favoriten hinzugefügt. Drücke auf das Herzsymbol neben dem Titel eines Songs, um ihn zu den Favoriten hinzuzufügen.")
                            },
                            TAB_SEARCH => {
                                // Search of the local songs (all packs).

                                let local_songs = LocalSong::scan(query.as_str());
                                let list_title = if query.trim().is_empty() { "Alle Level".to_string() } else { format!("Suche: {}", query) };
                                (local_songs, Remote::None, list_title, "Keine Level gefunden. Neue Songs gibt es im BeatSaver-Tab.")
                            },
                            _ => match window.get_bs_mode() {
                                1 => {
                                    // Playlists of a BeatSaver user.

                                    let user = window.get_bs_user().trim().to_string();
                                    let list_title = if user.is_empty() { "BeatSaver-Playlists".to_string() } else { format!("Playlists: {}", user) };
                                    BS_STATE.lock().unwrap().user_page = window.get_page();
                                    (Vec::new(), Remote::UserPlaylists(user), list_title, "Gib im Suchfeld den Namen eines BeatSaver-Benutzers ein, um seine Playlists zu sehen.")
                                },
                                2 => {
                                    // Maps of the opened playlist.

                                    let open_opt = BS_STATE.lock().unwrap().open_opt.clone();

                                    match open_opt {
                                        Some(playlist) => (Vec::new(), Remote::BsPlaylist(playlist.id), format!("Playlist: {}", playlist.name), "Diese Playlist ist leer."),
                                        None => (Vec::new(), Remote::None, "BeatSaver-Playlists".to_string(), "Keine Playlist geöffnet."),
                                    }
                                },
                                _ => {
                                    // BeatSaver browser.

                                    let list_title = if query.trim().is_empty() { "BeatSaver".to_string() } else { format!("BeatSaver: {}", query) };
                                    (Vec::new(), Remote::Search, list_title, "Keine Level gefunden")
                                },
                            },
                        };

                        Self::set_bs_playlists(&window, Vec::new());

                        window.set_list_title(list_title.into());
                        window.set_in_playlist(in_playlist);
                        window.set_show_playlists(false);
                        window.set_has_more(false);

                        let local_len = local_songs.len();
                        let empty_img = slintimpl::Image::from_rgba8(slintimpl::SharedPixelBuffer::new(1, 1)); // slint does not allow (0, 0) for image dimension.

                        let mut items: Vec<_> = local_songs.iter().map(|local_song| Self::create_local_item(local_song, &empty_img, &favorites)).collect();

                        // Songs of the playlist which are not downloaded (completed by BeatSaver, see below).

                        if let Remote::Maps(missing) = &remote {
                            items.extend(missing.iter().map(|song| Self::create_missing_item(song, &empty_img)));
                        }

                        // Letter index of the list (like in Beat Saber: custom levels and favorites).
                        let letters = if (tab == TAB_CUSTOM && !in_playlist) || tab == TAB_FAVORITES { Self::get_letters(&items) } else { Vec::new() };
                        window.set_letters(slintimpl::ModelRc::new(slintimpl::VecModel::from(letters)));

                        let has_items = !items.is_empty();
                        if has_items {
                            window.set_mode(SearchWindowMode::Item);
                        }

                        let model = window.get_items();
                        let model = model.as_any().downcast_ref::<slintimpl::VecModel<SearchWindowItem>>().expect("Model expected");
                        model.set_vec(items);

                        // Submit cover image loads.

                        for (item_index, local_song) in local_songs.iter().enumerate() {
                            if let Some(cover_filename) = local_song.get_cover_filename_opt() {
                                let handle = net_manager_exec.submit(LocalCoverRequest::new(local_song.get_url().clone(), cover_filename.to_string()), {
                                    let window_weak = window_weak.clone();

                                    move |r| {
                                        if let Ok(img_raw) = r {
                                            let window = window_weak.unwrap();
                                            Self::set_cover_img(&window, item_index, &img_raw);
                                        }
                                    }
                                });

                                handles.push(handle);
                            }
                        }

                        // Playlists of a BeatSaver user and the maps of one of them.

                        let remote = match remote {
                            Remote::UserPlaylists(user) => {
                                if let Some(handle) = Self::submit_user_playlists(&window, user, empty_message, &net_manager_exec, &handles_mutex_weak) {
                                    handles.push(handle);
                                }

                                return;
                            },
                            Remote::BsPlaylist(id) => {
                                handles.push(Self::submit_bs_playlist(&window, id, empty_message, &net_manager_exec, &handles_mutex_weak));
                                return;
                            },
                            remote => remote,
                        };

                        let missing = match remote {
                            Remote::None => {
                                if !has_items {
                                    window.set_mode(SearchWindowMode::Message);
                                    window.set_loading(false);
                                    window.set_message(empty_message.into());
                                }

                                return;
                            },
                            Remote::Maps(missing) => {
                                if missing.is_empty() {
                                    if !has_items {
                                        window.set_mode(SearchWindowMode::Message);
                                        window.set_loading(false);
                                        window.set_message(empty_message.into());
                                    }

                                    return;
                                }

                                Some(missing)
                            },
                            Remote::Search => None,
                            Remote::UserPlaylists(_) | Remote::BsPlaylist(_) => return, // Handled above.
                        };

                        // Songs of the playlist which are not downloaded: details from BeatSaver
                        // (downloaded on demand, see download()).

                        if let Some(missing) = missing {
                            let keys = missing.iter().filter_map(|song| song.key_opt.clone()).collect();
                            let hashes = missing.iter().filter(|song| song.key_opt.is_none()).filter_map(|song| song.hash_opt.clone()).collect();

                            let handle = net_manager_exec.submit(BeatSaverMapsRequest::new(keys, hashes), {
                                let net_manager_exec = net_manager_exec.clone();
                                let window_weak = window_weak.clone();
                                let handles_mutex_weak = handles_mutex_weak.clone();

                                move |r| {
                                    let Ok(songs) = r else {
                                        return; // The songs are still shown (not downloadable).
                                    };

                                    let window = window_weak.unwrap();
                                    let entries: Vec<_> = missing.iter().map(|missing_song| {
                                        songs.iter()
                                            .find(|song| missing_song.matches(Some(song.get_key()), song.get_published_version().map(|version| version.get_hash())))
                                            .map_or(RemoteEntry::Missing(missing_song), RemoteEntry::Song)
                                    }).collect();

                                    let handles_mutex = handles_mutex_weak.upgrade().unwrap();
                                    let mut handles = handles_mutex.lock().unwrap();
                                    Self::set_remote_items(&window, local_len, &entries, &net_manager_exec, &mut handles);
                                }
                            });

                            handles.push(handle);
                            return;
                        }

                        // Filters of the BeatSaver browser (Settings::beatsaver_filter): the page of
                        // the results starts at the BeatSaver page after the previous one.

                        let page = window.get_page().max(0) as usize;
                        let start_page = {
                            let mut bs_state = BS_STATE.lock().unwrap();
                            if page == 0 {
                                bs_state.search_page_starts = vec![0];
                            }
                            bs_state.search_page_starts.get(page).copied().unwrap_or_else(|| bs_state.search_page_starts.last().copied().unwrap_or(0))
                        };
                        let req = BeatSaverFilteredSearchRequest::new(query.as_str(), order, ascending, Settings::get().beatsaver_filter, start_page);

                        // Submit search.

                        let handle = net_manager_exec.submit(req, {
                            let net_manager_exec = net_manager_exec.clone();
                            let window_weak = window_weak.clone();
                            let handles_mutex_weak = handles_mutex_weak.clone();

                            move |r| {
                                let window = window_weak.unwrap();

                                match r {
                                    Ok(r) => {
                                        window.set_has_more(!r.exhausted);

                                        {
                                            let mut bs_state = BS_STATE.lock().unwrap();
                                            let starts = &mut bs_state.search_page_starts;
                                            starts.truncate(page + 1);
                                            starts.resize(page + 1, start_page);
                                            starts.push(r.next_page);
                                        }

                                        let entries: Vec<_> = r.songs.iter().map(RemoteEntry::Song).collect();

                                        let handles_mutex = handles_mutex_weak.upgrade().unwrap();
                                        let mut handles = handles_mutex.lock().unwrap();
                                        Self::set_remote_items_owned(&window, local_len, &entries, Some(&r.owned), &net_manager_exec, &mut handles);

                                        if window.get_items().row_count() == 0 {
                                            window.set_mode(SearchWindowMode::Message);
                                            window.set_loading(false);
                                            window.set_message("Keine Level gefunden".into());
                                        }
                                    },
                                    Err(e) => {
                                        if let Some(secs) = e.retry_after() {
                                            if local_len == 0 {
                                                window.set_mode(SearchWindowMode::Message);
                                                window.set_loading(false);
                                                window.set_message(rate_limited_message(secs).into());
                                            }
                                            Self::retry_search(&window, secs);
                                        } else if local_len == 0 {
                                            window.set_mode(SearchWindowMode::Message);
                                            window.set_loading(false);
                                            window.set_message(format!("Netzwerkfehler: {}", e).into());
                                        }
                                    },
                                }
                            }
                        });

                        handles.push(handle);
                    }
                });

                // TODO: move into UISubr, since it is common?
                let set_input_enabled = Arc::new({
                    // For events which result in scene switch:
                    // - Disable further input on the UI.
                    // - Prevent UI from sending any message to the main thread
                    //   (e.g. via mailbox), since the receiving side (current scene) is
                    //   going to be dropped.

                    let vkbd_window_weak = vkbd_window_weak.clone();
                    let window_weak = window.as_weak();

                    move |enabled| {
                        let vkbd_window_opt = vkbd_window_weak.upgrade();
                        if vkbd_window_opt.is_none() {
                            return;
                        }
                        let vkbd_window = vkbd_window_opt.unwrap();

                        vkbd_window.set_input_enabled(enabled);

                        let window = window_weak.unwrap();
                        window.set_input_enabled(enabled);
                    }
                });

                let vkbd_window_weak_lib = vkbd_window_weak.clone();
                let vkbd_window_func_opt_mutex_lib = Arc::clone(&vkbd_window_func_opt_mutex);
                let vkbd_window_tx_lib = vkbd_window_tx.clone();

                window.on_change_query({
                    let window_weak = window.as_weak();
                    let search = Arc::clone(&search);
                    
                    move || {
                        let _ = Arc::strong_count(&handles_mutex); // As long as the SearchWindow is alive, handles_mutex is alive as well.

                        // Open keyboard.

                        let vkbd_window_opt = vkbd_window_weak.upgrade();
                        if vkbd_window_opt.is_none() {
                            return;
                        }
                        let vkbd_window = vkbd_window_opt.unwrap();

                        let window = window_weak.unwrap();
                        let query = window.get_query();

                        vkbd_window.set_shift(false);
                        vkbd_window.set_value(query);
                        vkbd_window.handle_key_end(); // Move cursor to the end of the string.

                        let mut vkbd_window_func_opt = vkbd_window_func_opt_mutex.lock().unwrap();
                        *vkbd_window_func_opt = Some(Arc::new({
                            let window_weak = window_weak.clone();
                            let search = Arc::clone(&search);

                            move |query| {
                                let window_opt = window_weak.upgrade();
                                if window_opt.is_none() {
                                    return;
                                }
                                let window = window_opt.unwrap();

                                window.set_query(query.into());
                                window.set_page(0);
                                Self::search_debounced(&window, &search);
                            }
                        }));

                        vkbd_window_tx.send(VirtualKeyboardMessage::Open).unwrap();
                    }
                });

                window.on_change_other({
                    let search = Arc::clone(&search);

                    move || {
                        search();
                    }
                });

                window.on_select_pack({
                    let search = Arc::clone(&search);
                    let window_weak = window.as_weak();

                    move |pack_index| {
                        let window = window_weak.unwrap();

                        // "+ Neue Playlist": creates a playlist and selects it.

                        let is_new_playlist = usize::try_from(pack_index).ok().and_then(|index| window.get_packs().row_data(index)).is_some_and(|pack| pack.id.as_str() == PACK_ID_NEW_PLAYLIST);

                        if is_new_playlist {
                            if let Some(playlist) = Playlist::create(&Playlist::new_title()) {
                                let entries = Self::get_pack_entries();
                                Self::update_packs(&window, &entries);

                                if let Some(index) = entries.iter().position(|entry| entry.id == playlist.get_id()) {
                                    window.set_pack_index(index as i32);
                                    window.set_tab1_pack(index as i32);
                                }

                                search();
                            }

                            return;
                        }

                        if window.get_pack_index() != pack_index {
                            window.set_pack_index(pack_index);
                            search();
                        }
                    }
                });

                window.on_refresh({
                    let search = Arc::clone(&search);
                    
                    move || {
                        search();
                    }
                });

                window.on_select({
                    let search_window_tx = search_window_tx.clone();
                    let net_manager_exec = net_manager_exec.clone();
                    let search_window_state_mutex = Arc::clone(&search_window_state_mutex);
                    let window_weak = window.as_weak();
                    let mut handle_opt = None;
                    let mut stats_handle_opt = None;

                    move |item_index_selected| {
                        let window = window_weak.unwrap();
                        let item_index_selected: usize = item_index_selected.try_into().unwrap();
                        let mut search_window_state = search_window_state_mutex.lock().unwrap();
                        let handle_opt_ref = &mut handle_opt; // Suppress "value captured by ... is never read" warnings.

                        // New selection: an older preview, which is still being loaded, isn't played
                        // anymore. Like Beat Saber the playing music continues until the preview of
                        // the level is loaded (SongPlayerCrossfadeToLevelAsync).

                        search_window_state.preview_serial += 1;
                        let preview_serial = search_window_state.preview_serial;

                        // Terminate fetch.

                        *handle_opt_ref = None;

                        // Set active item.
                        // TODO: use window->detail_item instead of active_info.item_index?

                        let model = window.get_items();

                        // Restored selection after a level: no preview (see SearchState).

                        let with_preview = !std::mem::take(&mut search_window_state.select_without_preview);

                        if let Some(active_info) = &search_window_state.active_info_opt {
                            if item_index_selected == active_info.item_index {
                                if active_info.preview_active {
                                    search_window_state.to_default = true;
                                    Self::update_item(&window, &mut search_window_state, UpdateItemOp::PreviewStop);
                                    return;
                                }
                            } else {
                                Self::update_item(&window, &mut search_window_state, UpdateItemOp::Clear);
                            }
                        }

                        Self::update_item(&window, &mut search_window_state, UpdateItemOp::Active(item_index_selected));

                        // Set detail.

                        let item = model.row_data(item_index_selected).expect("Item expected");
                        let preview_url: String = item.preview_url.clone().into();

                        // Characteristic and difficulty like Beat Saber (StandardLevelDetailView.SetContent):
                        // the last selected ones of the player (stored), or the closest lower difficulty.

                        let (characteristic_index, difficulty_index) = {
                            let settings = Settings::get();
                            Self::find_selection(&item, &settings.last_characteristic, settings.last_difficulty)
                        };

                        window.set_show_detail(true);
                        window.set_show_playlists(false);
                        window.set_detail_item(item);
                        window.set_practice_mode(false);
                        window.set_detail_message("".into());
                        window.set_characteristic_index(characteristic_index as i32);
                        window.set_difficulty_index(difficulty_index as i32);

                        // Submit audio preview fetch: for local songs the preview part of the song
                        // (Info.dat previewStartTime, previewDuration), for BeatSaver songs their
                        // preview file.

                        let Ok(url) = Url::parse(&preview_url) else {
                            // Song of a playlist which is not on BeatSaver: no preview, the menu music.

                            search_window_state.to_default = true;
                            Self::update_item(&window, &mut search_window_state, UpdateItemOp::PreviewStop);
                            return;
                        };

                        let preview_done = {
                            let search_window_tx = search_window_tx.clone();
                            let search_window_state_mutex = Arc::clone(&search_window_state_mutex);
                            let window_weak = window_weak.clone();

                            move |audio_opt: Option<PreviewAudio>| {
                                let mut search_window_state = search_window_state_mutex.lock().unwrap();

                                // Another selection meanwhile (or the level is started): the preview
                                // is not played anymore. The single message slot must not lose
                                // another message (e.g. the start of the level).

                                if search_window_state.preview_serial != preview_serial {
                                    return;
                                }

                                if let Some((asset_file, segment_opt, music_volume)) = audio_opt {
                                    search_window_tx.send(SearchMessage::PreviewStart(asset_file, segment_opt, music_volume, preview_serial)).unwrap();
                                } else {
                                    // Remove play icon.

                                    let window = window_weak.unwrap();
                                    Self::update_item(&window, &mut search_window_state, UpdateItemOp::PreviewStop);
                                }
                            }
                        };

                        // Stats of the difficulties (local songs, BeatSaver songs have them already).

                        let stats_handle_opt_ref = &mut stats_handle_opt; // Suppress "value captured by ... is never read" warnings.
                        *stats_handle_opt_ref = None;

                        if url.scheme() == "file" {
                            let handle = net_manager_exec.submit(LocalSongStatsRequest::new(url.clone()), {
                                let search_window_state_mutex = Arc::clone(&search_window_state_mutex);
                                let window_weak = window_weak.clone();

                                move |r| {
                                    let Ok(stats) = r else {
                                        return;
                                    };

                                    let window = window_weak.unwrap();
                                    let search_window_state = search_window_state_mutex.lock().unwrap();

                                    if search_window_state.active_info_opt.as_ref().map(|active_info| active_info.item_index) != Some(item_index_selected) {
                                        return;
                                    }

                                    let model = window.get_items();
                                    let Some(mut item) = model.row_data(item_index_selected) else {
                                        return;
                                    };

                                    let duration_opt = Self::parse_duration(item.duration.as_str());

                                    let characteristics: Vec<_> = item.characteristics.iter().map(|mut characteristic| {
                                        let stats_vec: Vec<_> = characteristic.difficulty_ints.iter().map(|difficulty_int| {
                                            stats.iter().find(|(name, difficulty, ..)| name.as_str() == characteristic.name.as_str() && i32::from(*difficulty) == difficulty_int).map_or_else(SearchWindowStats::default, |(_, _, notes, walls, bombs)| {
                                                Self::create_stats(*notes, *walls, *bombs, duration_opt.map(|duration| *notes as f32 / duration))
                                            })
                                        }).collect();

                                        let stats_model = slintimpl::VecModel::default();
                                        stats_model.set_vec(stats_vec);
                                        characteristic.stats = slintimpl::ModelRc::new(stats_model);
                                        characteristic
                                    }).collect();

                                    let characteristics_model = slintimpl::VecModel::default();
                                    characteristics_model.set_vec(characteristics);
                                    item.characteristics = slintimpl::ModelRc::new(characteristics_model);

                                    model.set_row_data(item_index_selected, item.clone());
                                    window.set_detail_item(item);
                                    window.set_practice_mode(false);
                                }
                            });

                            *stats_handle_opt_ref = Some(handle);
                        }

                        if !with_preview {
                            Self::update_item(&window, &mut search_window_state, UpdateItemOp::PreviewStop);
                            return;
                        }

                        // BeatSaver previews: loudness unknown, the default of Beat Saber's loudness
                        // correction.

                        let handle = if url.scheme() == "file" {
                            net_manager_exec.submit(LocalSongAudioRequest::new(url), move |r| preview_done(r.ok()))
                        } else {
                            net_manager_exec.submit(AssetFileRequest::new(url), move |r| preview_done(r.ok().map(|asset_file| (asset_file, None, music_volume_for_loudness(None))))) // TODO: cache?
                        };

                        *handle_opt_ref = Some(handle);
                    }
                });

                // Start of the level: "SPIELEN", or "ÜBEN" (practice, never fails).

                let start = Rc::new({
                    let search_window_tx = search_window_tx.clone();
                    let net_manager_exec = net_manager_exec.clone();
                    let ui_loop = ui_loop.clone();
                    let search_window_state_mutex = Arc::clone(&search_window_state_mutex);
                    let window_weak = window.as_weak();
                    let set_input_enabled = Arc::clone(&set_input_enabled);
                    let handle_cell = RefCell::new(None);

                    move |practice: Option<(f32, f32)>| { // TODO: use window->detail_item instead of active_info.item_index?
                        let window = window_weak.unwrap();
                        let item_index = {
                            let mut search_window_state = search_window_state_mutex.lock().unwrap();
                            search_window_state.preview_serial += 1; // A preview still being loaded isn't started anymore.
                            let active_info = search_window_state.active_info_opt.as_ref().expect("Active expected");
                            active_info.item_index
                        };

                        let model = window.get_items();
                        let item = model.row_data(item_index).expect("Item expected");

                        let Some((characteristic_name, difficulty_int)) = Self::get_selection(&window) else {
                            return;
                        };
                        let difficulty: SongDifficulty = difficulty_int.try_into().unwrap();

                        let download_url: String = item.download_url.clone().into();
                        let Ok(url) = Url::parse(&download_url) else {
                            return; // Song of a playlist which is not on BeatSaver.
                        };

                        // Remember the level: the level selection shows it again after the level.

                        let tab = window.get_tab();
                        let pack_id_opt = if tab == TAB_PACKS || tab == TAB_CUSTOM {
                            usize::try_from(window.get_pack_index()).ok().and_then(|pack_index| window.get_packs().row_data(pack_index)).map(|pack| pack.id.to_string())
                        } else {
                            None
                        };

                        *LAST_LEVEL.lock().unwrap() = Some(LastLevel {
                            tab,
                            pack_id_opt,
                            download_url: item.download_url.to_string(),
                            characteristic: characteristic_name.clone(),
                            difficulty_int,
                            cover_opt: item.cover_img.to_rgba8().filter(|cover| cover.width() > 1), // Not the empty image.
                        });

                        window.set_mode(SearchWindowMode::Message);
                        window.set_loading(false);
                        window.set_message("Download läuft".into());

                        set_input_enabled(false);

                        // Load the level: maps of BeatSaver are downloaded into the maps folder
                        // first (with progress), so they are in the own levels afterwards.

                        let loaded = {
                            let search_window_tx = search_window_tx.clone();
                            let window_weak = window_weak.clone();
                            let set_input_enabled = Arc::clone(&set_input_enabled);

                            move |r: Result<AssetManagerRc, String>| {
                                let mut e_opt = None;

                                match r {
                                    Ok(asset_mgr) => {
                                        // TODO: On which thread should we do the processing of the song data?
                                        match SongInfo::load(Arc::clone(&asset_mgr)) {
                                            Ok(song_info) => {
                                                let beatmap_infos = song_info.get_beatmap_infos();

                                                if let Some(beatmap_info_index) = beatmap_infos.iter().position(|beatmap_info| beatmap_info.get_characteristic() == characteristic_name && beatmap_info.get_difficulty() == difficulty) {
                                                    search_window_tx.send(SearchMessage::GameStart(asset_mgr, song_info, beatmap_info_index, practice)).unwrap();
                                                } else {
                                                    e_opt = Some("No such characteristic/difficulty".to_string());
                                                }
                                            },
                                            Err(e) => {
                                                e_opt = Some(format!("Unable to load song: {:?}", e)); // TODO: instead of debug, use display trait for formatting error msg?
                                            },
                                        }
                                    },
                                    Err(e) => {
                                        e_opt = Some(e);
                                    },
                                }

                                if let Some(e) = e_opt {
                                    let window = window_weak.unwrap();
                                    window.set_mode(SearchWindowMode::Item);
                                    window.set_detail_message(e.into());
                                    window.set_download_progress(-1.0);

                                    set_input_enabled(true);
                                }
                            }
                        };

                        let handle = if item.beatsaver && !item.key.is_empty() {
                            let progress_func = Self::create_progress_func(&ui_loop, &window);

                            net_manager_exec.submit(BeatSaverDownloadRequest::new(url, Self::get_map_filename(&item), progress_func), move |r| {
                                loaded(r.map(|(_, asset_mgr)| asset_mgr).map_err(|e| format!("Download error: {:?}", e)));
                            })
                        } else {
                            net_manager_exec.submit(SongZipRequest::new(url), move |r| { // TODO: cache?
                                loaded(r.map_err(|e| format!("Network error: {:?}", e)));
                            })
                        };

                        *handle_cell.borrow_mut() = Some(handle);
                    }
                });

                window.on_play({
                    let start = Rc::clone(&start);

                    move || {
                        start(None);
                    }
                });

                // Beat Saber "ÜBEN" opens the PracticeViewController: the song start (0 at
                // first, at most the song length - 1 s) and the speed (0.5 .. 2, kept in the
                // player data), its SPIELEN starts the practice.

                let practice_state = Rc::new(Cell::new((0.0f32, 0.0f32))); // (start, max start) [s]

                window.on_practice({
                    let window_weak = window.as_weak();
                    let practice_state = Rc::clone(&practice_state);

                    move || {
                        let window = window_weak.unwrap();
                        let length = Self::parse_duration(window.get_detail_item().duration.as_str()).unwrap_or(0.0);
                        practice_state.set((0.0, (length - 1.0).max(0.0)));
                        Self::update_practice_texts(&window, practice_state.get().0);
                        window.set_practice_mode(true);
                    }
                });

                window.on_practice_step({
                    let window_weak = window.as_weak();
                    let practice_state = Rc::clone(&practice_state);

                    move |id, dir| {
                        let window = window_weak.unwrap();
                        let (start, max_start) = practice_state.get();

                        match id.as_str() {
                            "start" => {
                                let next = ((start / PRACTICE_START_STEP).round() + dir as f32) * PRACTICE_START_STEP;
                                practice_state.set((next.clamp(0.0, max_start), max_start));
                            },
                            _ => Settings::update(|settings| {
                                let steps = ((settings.practice_speed - PRACTICE_SPEED_MIN) / PRACTICE_SPEED_STEP).round() + dir as f32;
                                settings.practice_speed = (PRACTICE_SPEED_MIN + steps * PRACTICE_SPEED_STEP).clamp(PRACTICE_SPEED_MIN, PRACTICE_SPEED_MAX);
                            }),
                        }

                        Self::update_practice_texts(&window, practice_state.get().0);
                    }
                });

                window.on_practice_play({
                    let start = Rc::clone(&start);
                    let practice_state = Rc::clone(&practice_state);

                    move || {
                        let (start_time, max_start) = practice_state.get();
                        start(Some((start_time.min(max_start), Settings::get().practice_speed)));
                    }
                });

                window.on_selection_changed({
                    let window_weak = window.as_weak();
                    let leaderboard_weak = Arc::clone(&leaderboard_weak);

                    move || {
                        // Leaderboard like in Beat Saber: the local best score of the selection.

                        let window = window_weak.unwrap();
                        let Some(leaderboard) = leaderboard_weak.lock().unwrap().as_ref().and_then(|weak| weak.upgrade()) else {
                            return;
                        };

                        let item = window.get_detail_item();
                        let difficulty_opt = usize::try_from(window.get_characteristic_index()).ok()
                            .and_then(|index| item.characteristics.row_data(index))
                            .and_then(|characteristic| usize::try_from(window.get_difficulty_index()).ok().and_then(|index| characteristic.difficulty_strs.row_data(index)));

                        match (window.get_show_detail(), difficulty_opt) {
                            (true, Some(difficulty)) => {
                                let key = format!("{}|{}|{}", item.artist, item.title, difficulty);
                                leaderboard.set_has_level(true);
                                leaderboard.set_level_title(item.title.clone());
                                leaderboard.set_difficulty(difficulty);
                                leaderboard.set_score(get_highscore(&key).map(|score| format_score(score)).unwrap_or_default().into());
                            },
                            _ => leaderboard.set_has_level(false),
                        }
                    }
                });

                window.on_select_characteristic({
                    let window_weak = window.as_weak();

                    move |characteristic_index| {
                        // Same difficulty (or the next lower one) like in Beat Saber.

                        let window = window_weak.unwrap();
                        let difficulty_int = Self::get_selection(&window).map_or(i32::MAX, |(_, difficulty_int)| difficulty_int);
                        let characteristic = window.get_detail_item().characteristics.row_data(characteristic_index as usize).unwrap_or_default();

                        window.set_characteristic_index(characteristic_index);
                        window.set_difficulty_index(Self::find_difficulty(&characteristic, difficulty_int) as i32);

                        Self::store_selection(&window);
                    }
                });

                window.on_select_difficulty({
                    let window_weak = window.as_weak();

                    move |difficulty_index| {
                        let window = window_weak.unwrap();
                        window.set_difficulty_index(difficulty_index);

                        Self::store_selection(&window);
                    }
                });

                window.on_select_tab({
                    let search = Arc::clone(&search);
                    let window_weak = window.as_weak();

                    move |tab| {
                        let window = window_weak.unwrap();
                        window.set_tab(tab);
                        window.set_page(0);
                        search();
                    }
                });

                window.on_back({
                    let search_window_state_mutex = Arc::clone(&search_window_state_mutex);
                    let window_weak = window.as_weak();
                    let main_menu_tx = main_menu_tx.clone();

                    move || {
                        // Like Beat Saber: the level selection is the root view of SOLO, its back
                        // button returns to the main menu (SinglePlayerLevelSelectionFlowCoordinator.
                        // BackButtonWasPressed), the level list crossfades to the menu music
                        // (LevelCollectionViewController.DidDeactivate: CrossfadeToDefault). The
                        // playlist chooser of rsaber is closed first.

                        let window = window_weak.unwrap();

                        if window.get_show_playlists() {
                            window.set_show_playlists(false);
                            return;
                        }

                        let mut search_window_state = search_window_state_mutex.lock().unwrap();

                        search_window_state.preview_serial += 1;
                        search_window_state.to_default = true;

                        if search_window_state.active_info_opt.as_ref().is_some_and(|active_info| active_info.preview_active) {
                            Self::update_item(&window, &mut search_window_state, UpdateItemOp::PreviewStop);
                        }

                        main_menu_tx.send(MainMenuMessage::Back).unwrap();
                    }
                });

                window.on_toggle_favorite({
                    let search_window_state_mutex = Arc::clone(&search_window_state_mutex);
                    let window_weak = window.as_weak();

                    move || {
                        let window = window_weak.unwrap();
                        let search_window_state = search_window_state_mutex.lock().unwrap();

                        let Some(active_info) = &search_window_state.active_info_opt else {
                            return;
                        };

                        let model = window.get_items();
                        let Some(mut item) = model.row_data(active_info.item_index) else {
                            return;
                        };

                        if !item.can_favorite {
                            return;
                        }

                        let url = item.download_url.to_string();
                        let favorite = !item.favorite;

                        Settings::update(|settings| {
                            settings.favorites.retain(|favorite_url| favorite_url != &url);
                            if favorite {
                                settings.favorites.push(url.clone());
                            }
                        });

                        item.favorite = favorite;
                        model.set_row_data(active_info.item_index, item);

                        let mut detail_item = window.get_detail_item();
                        detail_item.favorite = favorite;
                        window.set_detail_item(detail_item);
                        window.set_practice_mode(false);
                    }
                });

                // BeatSaver browser (downloads) and playlists.

                Self::setup_library_handlers(&window, LibraryCtx {
                    net_manager_exec: net_manager_exec.clone(),
                    ui_loop: ui_loop.clone(),
                    search: search.clone(),
                    search_window_state_mutex: Arc::clone(&search_window_state_mutex),
                    download_state: Arc::new(Mutex::new(DownloadState {
                        handle_opt: None,
                        queue: VecDeque::new(),
                    })),
                    vkbd_window_weak: vkbd_window_weak_lib,
                    vkbd_window_func_opt_mutex: vkbd_window_func_opt_mutex_lib,
                    vkbd_window_tx: vkbd_window_tx_lib,
                });

                // Setup test, if configured.
                // TODO: Add support for https://github.com/BeatLeader/BS-Open-Replay ?

                #[cfg(feature = "test")]
                {
                    window.set_test_visible(true);

                    window.on_test(move || {
                        set_input_enabled(false);

                        search_window_tx.send(SearchMessage::TestStart).unwrap();
                    });
                }

                // SOLO in the main menu: like Beat Saber (LevelSelectionFlowCoordinator.DidActivate
                // without a start state) the first category (the music packs, the own levels
                // without music packs) with its first pack, no level selected: the pack is shown
                // (LevelCollectionViewController.SetData selects the pack header) and the menu
                // music plays (CrossfadeToDefault).

                window.on_solo_entered({
                    let search = Arc::clone(&search);
                    let search_window_state_mutex = Arc::clone(&search_window_state_mutex);
                    let window_weak = window.as_weak();

                    move || {
                        let window = window_weak.unwrap();

                        {
                            let mut search_window_state = search_window_state_mutex.lock().unwrap();

                            search_window_state.preview_serial += 1;
                            search_window_state.select_without_preview = false;
                            search_window_state.to_default = true;

                            if search_window_state.active_info_opt.is_some() {
                                Self::update_item(&window, &mut search_window_state, UpdateItemOp::Clear);
                            }
                        }

                        let has_packs = Self::get_pack_entries().iter().any(|entry| entry.tab == TAB_PACKS);

                        window.set_show_playlists(false);
                        window.set_show_detail(false);
                        window.set_tab(solo_start_tab(has_packs));
                        window.set_pack_index(-1);
                        window.set_tab0_pack(-1);
                        window.set_tab1_pack(-1);
                        window.set_page(0);

                        search();
                    }
                });

                // Execute initial query: the music packs (if there are any), or the level
                // played before with its pack (like in Beat Saber).

                let pack_entries = Self::get_pack_entries();
                let last_level_opt = LAST_LEVEL.lock().unwrap().as_ref().filter(|last_level| last_level.tab != TAB_SEARCH && last_level.tab != TAB_BEATSAVER).map(|last_level| {
                    (last_level.tab, last_level.pack_id_opt.clone(), last_level.download_url.clone(), last_level.characteristic.clone(), last_level.difficulty_int)
                });

                if !pack_entries.iter().any(|entry| entry.tab == TAB_PACKS) {
                    window.set_tab(TAB_CUSTOM);
                }

                if let Some((tab, pack_id_opt, ..)) = &last_level_opt {
                    window.set_tab(*tab);

                    if let Some(pack_index) = pack_id_opt.as_ref().and_then(|pack_id| pack_entries.iter().position(|entry| &entry.id == pack_id)) {
                        window.set_pack_index(pack_index as i32);
                    }
                }

                search();

                if let Some((_, _, download_url, characteristic_name, difficulty_int)) = last_level_opt {
                    search_window_state_mutex.lock().unwrap().select_without_preview = true;
                    Self::select_level(&window, &download_url, &characteristic_name, difficulty_int);
                    search_window_state_mutex.lock().unwrap().select_without_preview = false; // The level might not be in the list.
                }

                window
            }
        });

        let results_opt = param.results_opt;
        let has_results = results_opt.is_some();

        let search_window = model_reg.create(window_param);
        search_window.set_visible_animated(in_solo && !has_results); // Results first (see below).
        leaderboard_window.set_visible_animated(in_solo && !has_results);
        set_screen_size(&search_window, 1600, 800); // MainScreen 160 x 80 units (level selection).
        place_on_screen_cylinder(&search_window, 0.0, SCREEN_HEIGHT);

        // Setup results window: after a level like in Beat Saber, in place of the level
        // selection ("FORTFAHREN" shows the level selection, the restart button plays the
        // level again).

        let (results_window_tx, results_window_rx) = mailbox::mailbox();
        let restart_opt = results_opt.as_ref().map(|results| RestartInfo {
            asset_mgr: Arc::clone(&results.asset_mgr),
            beatmap_info_index: results.beatmap_info_index,
            practice: results.practice,
            practice_start: results.practice_start,
            practice_speed: results.practice_speed,
        });

        // Highscore of the level (Beat Saber: SoloFreePlayFlowCoordinator.IsNewHighScore, not in
        // practice mode; the stored highscore only changes for a cleared level).

        let new_highscore = results_opt.as_ref().is_some_and(|results| {
            if !results.cleared || results.practice {
                return false;
            }

            let key = format!("{}|{}|{}", results.artist, results.title, Self::get_difficulty_str(results.difficulty));
            let prev_opt = update_highscore(&key, results.score);
            is_new_highscore(prev_opt, results.score, results.cleared, results.practice)
        });

        // Menu lights of the results (SetColorPreset(.., animated, 0.5)) and on a new highscore of
        // a cleared level the "LevelCleared" clip and the fireworks after 1.95 s
        // (ResultsViewController.DidActivate).

        let results_preset_opt = results_opt.as_ref().map(|results| if results.cleared { MenuLightsPreset::ResultsCleared } else { MenuLightsPreset::ResultsFailed });
        let fireworks = results_opt.as_ref().is_some_and(|results| results.cleared) && new_highscore;

        let window_param = WindowParam::new(1600, 800, move || {
            let window = ResultsWindow::new().unwrap();
            window.set_ui_fx(); // Hover haptics and click sounds (Beat Saber: VRInputModule, BasicUIAudioManager).
            window.set_new_highscore(new_highscore);

            if let Some(results) = results_opt {
                // ResultsViewController.SetDataToUI and LevelBar.SetupData.
                window.set_cleared(results.cleared);
                window.set_level_title(results.title.into());
                window.set_level_artist(results.artist.into());
                window.set_difficulty(difficulty_name(results.difficulty).into());
                window.set_rank(results.rank.into());
                window.set_score(format_score(results.score).into());
                window.set_good_cuts(results.good_cuts.to_string().into());
                window.set_notes(total_notes(results.good_cuts, results.bad_cuts, results.misses).to_string().into());
                window.set_combo(combo_text(results.full_combo, results.max_combo).into());

                if let Some(last_level) = LAST_LEVEL.lock().unwrap().as_ref() {
                    window.set_characteristic(last_level.characteristic.clone().into());

                    if let Some(cover) = last_level.cover_opt.clone() {
                        window.set_cover_img(slintimpl::Image::from_rgba8(cover));
                        window.set_has_cover(true);
                    }
                }
            }

            window.on_continue_clicked({
                let results_window_tx = results_window_tx.clone();

                move || {
                    results_window_tx.send(ResultsMessage::Continue).unwrap();
                }
            });

            window.on_restart_clicked({
                let window_weak = window.as_weak();

                move || {
                    // The scene is going to be switched: no further input.

                    let window = window_weak.unwrap();
                    window.set_input_enabled(false);

                    results_window_tx.send(ResultsMessage::Restart).unwrap();
                }
            });

            window
        });

        let results_window = model_reg.create(window_param);
        results_window.set_visible_animated(has_results);
        set_screen_size(&results_window, 1600, 800); // MainScreen (StandardLevelResultsViewController 160 x 80 units).
        place_on_screen_cylinder(&results_window, 0.0, SCREEN_HEIGHT);

        // Setup main menu window.

        let main_menu_window = Self::create_main_menu_window(&mut model_reg, main_menu_tx, in_solo);

        // Beat Saber hides the left and right screens with the results (the level selection flow
        // coordinator sets them to null for any other view controller than the level selection).

        if !in_solo || has_results {
            settings_window.set_visible(false);
        }

        // Background like the menu of Beat Saber: dark blue with stars, the floor lit by the menu
        // light and fading into the fog (BasicMenuGround), no grid.

        model_reg.set_clear_color(MENU_BACKGROUND);

        let models_opt = if Settings::get().bs_environment {
            crate::environment::load_models()
        } else {
            None
        };

        let dirt_opt = models_opt.as_ref().and_then(|models| models.get_texture_repeat(MENU_FLOOR_DIRT_TEXTURE, &output_device));
        let floor = model_reg.create(FloorParam::new(&Color([MENU_BACKGROUND[0] as f32, MENU_BACKGROUND[1] as f32, MENU_BACKGROUND[2] as f32]), 0, 0).with_dirt(dirt_opt));
        floor.set_visible(true);
        floor.set_scale(200.0, 200.0);
        floor.set_pos(&Vector3::zero());

        // Beat Saber's menu environment (MainMenu: DefaultMenuEnvironment, MenuEnvironmentCore and
        // the DustPS of the menu camera), imported from the own installation: the notes lying
        // around, the neon letters of the logo, the dust around the head, lit by the default
        // menu lights (DefaultMenuLightsPreset). The floor and the fog ring are drawn by rsaber
        // (they follow the menu lights of the results). Without the import: rsaber's stars.

        let menu_pack_opt = if Settings::get().bs_environment {
            crate::environment::load_menu()
        } else {
            None
        };

        let menu_fog_opt = menu_pack_opt.as_ref().filter(|pack_data| pack_data.pack.fog.is_some()).map(|_| FogShared::new());
        if let Some(fog) = &menu_fog_opt {
            model_reg.set_fog(Rc::clone(fog));
        }

        if menu_pack_opt.is_none() {
            Self::create_stars(&mut model_reg);
        }

        let menu_env_opt = menu_pack_opt.map(|pack_data| {
            let palette = EnvPalette::new(&pack_data.pack.colors, ColorScheme::default().get_env_colors());
            EnvRuntime::new(&mut model_reg, pack_data, &palette, &[], Vec::new(), &[], &[], &|_: f32| None, EnvEffects::All, menu_fog_opt.clone(), false, EnvLevel::default())
        });

        // Beat Saber's 3D logo is part of the menu environment (DefaultMenuEnvironment/Logo); its
        // flickering E with the sparks (FlickeringNeonSign) is run by LogoFx.
        let logo_fx_opt = menu_env_opt.as_ref().and_then(|env| env.flicker()).map(|flicker| super::logofx::LogoFx::new(&mut model_reg, flicker));

        // Glowing ring around the menu (Beat Saber: MenuFogRing).

        let ring_tex_opt = models_opt.as_ref().and_then(|models| models.get_texture_repeat(MENU_FOG_RING_TEXTURE, &output_device));
        let fog_ring = model_reg.create(FogRingParam::new(ring_tex_opt));
        fog_ring.set_color(MENU_FOG_RING_COLOR);
        fog_ring.set_visible(true);

        // Smoke (Beat Saber: BigSmokePS), only with the imported texture.

        let smoke_opt = models_opt.as_ref().and_then(|models| models.get_texture_repeat(MENU_SMOKE_TEXTURE, &output_device)).map(|tex| {
            let cubes = (0..SMOKE_MAX).map(|_| {
                let cube = model_reg.create(MenuSmokeParam::new((tex.0.clone(), tex.1.clone())));
                cube.set_visible(false);
                cube
            }).collect();
            MenuSmoke::new(cubes)
        });

        // Results: menu lights, fireworks (stretched particles, drawn as glowing streaks like the
        // cut particles) and their sounds.

        let mut lights = MenuLights::new();
        if let Some(preset) = results_preset_opt {
            lights.set_preset(preset, true, LIGHTS_TRANSITION);
        }

        let streaks = if fireworks {
            Box::from_iter((0..MAX_FIREWORK_STREAKS).map(|_| {
                let streak = model_reg.create(TubeLightParam::new());
                streak.set_visible(false);
                streak
            }))
        } else {
            Box::from([])
        };

        let firework_sounds = if fireworks {
            (1..=6).filter_map(|i| crate::environment::load_sound(&format!("Fireworks{}", i)).map(|(data, _)| data)).collect()
        } else {
            Vec::new()
        };

        let results_fx = ResultsFx {
            lights,
            fireworks: Fireworks::default(),
            fireworks_delay_opt: fireworks.then_some(FIREWORKS_DELAY),
            streaks,
            visible_streaks: 0,
            sounds: firework_sounds,
            playing: Vec::new(),
        };

        // Setup sabers.

        let color_scheme = ColorScheme::default();
        let color_l = color_scheme.get_color_l();
        let color_r = color_scheme.get_color_r();

        let (saber_l, saber_r) = create_saber(&mut model_reg, color_l, color_r, models_opt, None);

        // Setup pointer.

        let pointer_param = PointerParam::new(&POINTER_COLOR);
        let pointer = model_reg.create(pointer_param);

        let laser = model_reg.create(TubeLightParam::new());
        let cursor = model_reg.create(TubeLightParam::new());

        // Setup render graph.

        let rgb = RenderGraphBuilder::new(Arc::clone(&asset_mgr), output_device, stats);

        if let Some(fog) = &menu_fog_opt {
            let _fog_renderer: Rc<FogRenderer> = rgb
                .create_node()
                .build_with_param(Rc::clone(fog));
        }

        let model_renderer: Rc<ModelRenderer> = rgb
            .create_node()
            .build_with_param(model_reg);

        let rg = rgb.build(model_renderer.get_out("out_color"));
        
        // Menu music: Beat Saber's default clip of the SongPreviewPlayer ("Menu", imported from the
        // own installation), else the menu song of rsaber.

        let open_default: Box<dyn Fn() -> Option<(AssetFileBox, f32)>> = match crate::environment::load_menu_music() {
            Some((data, length)) => Box::new(move || Some((Box::new(BytesAssetFile::new(Arc::clone(&data))) as AssetFileBox, length))),
            None => {
                let asset_mgr = Arc::clone(&asset_mgr);
                Box::new(move || asset_mgr.open("/audio/menu.mp3").ok().map(|asset_file| (asset_file, 0.0)))
            },
        };

        let mut preview_player = SongPreviewPlayer::new(Rc::clone(&audio_engine), open_default, Settings::get().volume);

        // New highscore: SongPreviewPlayer.CrossfadeTo(_levelClearedAudioClip, -4 dB, 0, length),
        // the menu music follows at its end.
        if fireworks && let Some((data, length)) = crate::environment::load_sound("LevelCleared") {
            preview_player.crossfade_to_preview(Box::new(BytesAssetFile::new(data)), LEVEL_CLEARED_SERIAL, LEVEL_CLEARED_MUSIC_VOLUME, 0.0, length);
        }

        let inner = Inner {
            preview_player,
            last_update_opt: None,
            volume_check: 0,
            results_fx,
            latency: LatencyCalibration::new(),
            env_opt: menu_env_opt,
            env_time: 0.0,
            ui_click: UiClickSound::new(),
            logo_flicker: LogoFlicker::new(),
            logo_fx_opt,
            logo_2d_hidden: false,
            smoke_opt,
            vkbd_modal_opt: None,
        };

        Ok(Self {
            asset_mgr,
            audio_engine,
            ui_loop: ui_loop.clone(),
            vkbd_window,
            vkbd_window_rx,
            leaderboard_window,
            search_window_rx,
            search_window_state_mutex,
            search_window,
            results_window,
            results_window_rx,
            restart_opt,
            settings_window,
            floor,
            fog_ring,
            main_menu_window,
            main_menu_rx,
            head_height_mutex,
            latency_ui_mutex,
            settings_mode: std::cell::Cell::new(0),
            saber_l,
            saber_r,
            pointer,
            laser,
            cursor,
            rg,
            inner: RefCell::new(inner),
        })
    }

    // Results (see ResultsFx): the menu lights on the floor and the fog ring, the fireworks after
    // their delay, the streaks of their particles and the explosion sounds.
    fn update_results_fx(fx: &mut ResultsFx, floor: &Floor, fog_ring: &FogRing, audio_engine: &AudioEngineRc, dt: f32, scene_input: &SceneInput) {
        fx.lights.update(dt);
        floor.set_light(&fx.lights.get_floor_light());
        fog_ring.set_color(fx.lights.get_fog_ring_color());

        if let Some(delay) = &mut fx.fireworks_delay_opt {
            *delay -= dt;
            if *delay <= 0.0 {
                fx.fireworks_delay_opt = None;
                fx.fireworks.set_enabled(true);
            }
        }

        fx.playing.retain(|handle| !handle.at_eof());

        if fx.fireworks.is_idle() && fx.visible_streaks == 0 {
            return;
        }

        // Explosion sounds: pitch and volume of the AudioSource, SFX mixer group like the hit
        // sounds (3D panning is not reproduced, the rolloff is).

        let listener = scene_input.head_pos_opt.unwrap_or(Vector3::new(0.0, 0.0, 1.7));
        let settings = Settings::get();
        let sfx_gain = SFX_GAIN * settings.sfx_volume / 0.7 * settings.volume;

        for sound in fx.fireworks.update(dt, &listener) {
            let Some(data) = fx.sounds.get(sound.clip) else {
                continue;
            };

            let (file_input, file_handle) = AudioFile::new(Box::new(BytesAssetFile::new(Arc::clone(data))));
            let (pitch_input, pitch_handle) = AudioPitch::new(file_input);
            pitch_handle.set(sound.pitch);
            let (input, _volume_handle) = AudioVolume::new(pitch_input, sound.volume * sfx_gain);
            audio_engine.add(input);
            file_handle.play();
            fx.playing.push(file_handle);
        }

        // Streaks (head at the particle, the tail behind it).

        let mut count = 0;
        let streaks = &fx.streaks;
        fx.fireworks.for_each_particle(|pos, vel, length, rgb| {
            let Some(streak) = streaks.get(count) else {
                return;
            };

            let dir = if vel.magnitude2() > 1.0e-12 { vel.normalize() } else { Vector3::unit_z() };
            let rot = Quaternion::from_arc(Vector3::unit_z(), dir, None);
            let tail = pos - dir * length;

            streak.set_color(&Color(rgb));
            streak.set_glow_param([0.35, 0.7, 0.6, 0.3]);
            streak.set_transform(&Vector3::new(FIREWORK_SIZE, FIREWORK_SIZE, length), &rot, &tail);
            streak.set_visible(true);
            count += 1;
        });

        for streak in streaks.iter().take(fx.visible_streaks).skip(count) {
            streak.set_visible(false);
        }
        fx.visible_streaks = count;
    }

    // Stars around the player (like the background of Beat Saber's menu), fixed positions.
    fn create_stars(model_reg: &mut ModelRegistry) {
        let mut seed: u32 = 0x2545_f491;
        let mut rand = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1 << 24) as f32
        };

        for _ in 0..MENU_STARS {
            let azimuth = rand() * std::f32::consts::TAU;
            let z = 0.05 + 0.95 * rand(); // Above the horizon.
            let r = (1.0 - z * z).sqrt();
            let dist = 40.0 + 30.0 * rand();
            let pos = Vector3::new(r * azimuth.cos(), r * azimuth.sin(), z) * dist;

            let size = dist * (0.003 + 0.004 * rand());
            let intensity = 0.4 + 0.6 * rand();

            let star = model_reg.create(BillboardParam::new());
            star.set(&pos, size, &[intensity * 0.85, intensity * 0.92, intensity, 1.0]);
            star.set_visible(true);
        }
    }

    // Music packs: the packs of the local songs (sorted like in Beat Saber) and the own maps
    // (without pack).
    fn get_pack_entries() -> Vec<PackEntry> {
        let local_songs = LocalSong::scan("");
        let mut entries = Vec::new();

        if local_songs.iter().any(|local_song| local_song.get_pack_opt().is_none()) {
            entries.push(PackEntry {
                id: PACK_ID_CUSTOM.to_string(),
                name: "Benutzerdefinierte Level".to_string(),
                cover_opt: None,
                cover_data_opt: None,
                tab: TAB_CUSTOM,
            });
        }

        // Playlists after the own maps (like the PlaylistManager mod of Beat Saber), and a tile
        // for a new playlist.

        for playlist in Playlist::list() {
            entries.push(PackEntry {
                id: playlist.get_id(),
                name: playlist.get_title(),
                cover_opt: None,
                cover_data_opt: playlist.get_image_data(),
                tab: TAB_CUSTOM,
            });
        }

        entries.push(PackEntry {
            id: PACK_ID_NEW_PLAYLIST.to_string(),
            name: "+ Neue Playlist".to_string(),
            cover_opt: None,
            cover_data_opt: None,
            tab: TAB_CUSTOM,
        });

        let mut packs: Vec<(i64, PackEntry)> = Vec::new();

        for local_song in local_songs.iter() {
            if let Some(pack) = local_song.get_pack_opt() && !packs.iter().any(|(_, entry)| entry.id == pack.id) {
                packs.push((pack.order, PackEntry {
                    id: pack.id.clone(),
                    name: pack.name.clone(),
                    cover_opt: pack.cover_filename_opt.as_ref().map(|cover_filename| (local_song.get_url().clone(), cover_filename.clone())),
                    cover_data_opt: None,
                    tab: TAB_PACKS,
                }));
            }
        }

        packs.sort_by(|(order1, entry1), (order2, entry2)| order1.cmp(order2).then_with(|| entry1.name.cmp(&entry2.name)));
        entries.extend(packs.into_iter().map(|(_, entry)| entry));

        entries
    }

    // Updates the pack model (the covers of packs which are already shown are kept). Returns
    // the packs with covers to load: (index, map, cover filename).
    fn step_percent(value: f32, dir: f32) -> f32 {
        ((value * 10.0).round() + dir).clamp(0.0, 10.0) / 10.0
    }

    fn step_room(value: f32, dir: f32) -> f32 {
        (((value * 20.0).round() + dir) / 20.0).clamp(-2.0, 2.0)
    }

    // Menu sprite imported from the own Beat Saber installation (see tools/bs_env_import).
    pub(crate) fn ui_icon(name: &str) -> Option<slintimpl::Image> {
        let (pixels, width, height) = crate::environment::load_ui_icon(name)?;
        let mut buf = slintimpl::SharedPixelBuffer::<slintimpl::Rgba8Pixel>::new(width, height);
        buf.make_mut_bytes().copy_from_slice(&pixels);
        Some(slintimpl::Image::from_rgba8(buf))
    }

    // Modifier grid like Beat Saber's GameplayModifiersPanelController.
    fn init_modifiers(window: &SettingsWindow, settings: &Settings) {
        let empty_img = slintimpl::Image::from_rgba8(slintimpl::SharedPixelBuffer::new(1, 1));
        let set = settings.get_modifiers();

        let items: Vec<SettingsModifier> = crate::modifiers::MODIFIERS.iter().enumerate().map(|(index, info)| {
            let icon_opt = Self::ui_icon(info.icon);

            SettingsModifier {
                name: crate::modifiers::display_name(info).into(),
                value: crate::modifiers::multiplier_text(info).into(),
                positive: info.multiplier > 0.0,
                harder: info.harder,
                on: set.is_on_index(index),
                supported: info.supported,
                has_icon: icon_opt.is_some(),
                icon: icon_opt.unwrap_or_else(|| empty_img.clone()),
            }
        }).collect();

        window.set_modifiers(slintimpl::ModelRc::new(slintimpl::VecModel::from(items)));
        Self::update_modifiers(window, settings);
    }

    fn update_modifiers(window: &SettingsWindow, settings: &Settings) {
        let set = settings.get_modifiers();
        let model = window.get_modifiers();

        for index in 0..model.row_count() {
            if let Some(mut item) = model.row_data(index) && item.on != set.is_on_index(index) {
                item.on = set.is_on_index(index);
                model.set_row_data(index, item);
            }
        }

        // "Punkte insgesamt" and "Max. Rang" (GameplayModifiersPanelController.RefreshTotalMultiplierAndRankUI:
        // multiplier at energy 1, so No Fail doesn't count; positive color if it is at least 1).
        let total = set.total_multiplier(false);
        window.set_total_text(crate::modifiers::format_percent(total).into());
        window.set_total_positive(total >= 1.0);
        window.set_rank_text(set.max_rank().into());
    }

    fn update_settings_texts(window: &SettingsWindow, settings: &Settings) {
        let meters = |value: f32| format!("{:.2} m", value).replace('.', ",").replace("-0,00", "0,00");
        let percent = |value: f32| format!("{} %", (value * 100.0).round() as i32);

        window.set_height_text(meters(settings.player_height).into());
        window.set_sfx_text(percent(settings.sfx_volume).into());
        // Beat Saber's "Audiolatenz" (the override or the platform default), the latency of the sound
        // system is shown separately.
        let manual = if settings.audio_latency_override { settings.audio_latency.clamp(0.0, AUDIO_LATENCY_MAX) } else { crate::settings::AUDIO_LATENCY_DEFAULT };
        window.set_audio_latency_text(format!("{} ms", (manual * 1000.0).round() as i32).into());
        window.set_trail_text(percent(settings.saber_trail_intensity).into());
        window.set_saber_text(match crate::environment::list_custom_sabers().into_iter().find(|(id, _, _)| *id == settings.custom_saber) {
            Some((_, name, author)) if !author.is_empty() => format!("{} ({})", name, author),
            Some((_, name, _)) => name,
            None => "Standard".to_string(),
        }.into());

        match crate::environment::load_custom_saber_cover(&settings.custom_saber) {
            Some((pixels, width, height)) => {
                let mut buf = slintimpl::SharedPixelBuffer::<slintimpl::Rgba8Pixel>::new(width, height);
                buf.make_mut_bytes().copy_from_slice(&pixels);
                window.set_saber_cover(slintimpl::Image::from_rgba8(buf));
                window.set_has_saber_cover(true);
            },
            None => window.set_has_saber_cover(false),
        }
        window.set_volume_text(percent(settings.volume).into());
        window.set_antialiasing_text(match settings.antialiasing {
            1 => "Aus".to_string(),
            level => format!("{level}x MSAA"),
        }.into());
        window.set_foveation_gameplay_text(crate::output::fdmpattern::FoveationLevel::from_index(settings.foveation_gameplay).get_name().into());
        window.set_foveation_menu_text(crate::output::fdmpattern::FoveationLevel::from_index(settings.foveation_menu).get_name().into());
        window.set_render_scale_text(match crate::settings::BASE_RENDER_SIZE.get() {
            Some((base, max)) => {
                let [width, height] = crate::settings::scaled_render_size(*base, *max, settings.render_scale);
                format!("{:.1} ({}x{})", settings.render_scale, width, height)
            },
            None => format!("{:.1}", settings.render_scale),
        }.replace('.', ",").into());
        window.set_room_x_text(meters(settings.room_center[0]).into());
        window.set_room_y_text(meters(settings.room_center[1]).into());
        window.set_room_z_text(meters(settings.room_center[2]).into());
        window.set_room_rot_text(format!("{}°", settings.room_rotation.round() as i32).into());

        window.set_menu_volume_text(percent(settings.menu_music_volume).into());
        let visibility = (settings.arc_visibility as usize).min(crate::settings::ARC_VISIBILITY_NAMES.len() - 1);
        window.set_arc_visibility_text(crate::settings::ARC_VISIBILITY_NAMES[visibility].into());
        window.set_arc_visibility_warning(visibility == 0);
        window.set_jump_static(settings.note_jump_static);
        window.set_jump_type_text(if settings.note_jump_static { "Statisch" } else { "Dynamisch" }.into());
        window.set_jump_value_text(if settings.note_jump_static {
            format!("{:.1} s", settings.note_jump_fixed_duration).replace('.', ",")
        } else {
            crate::settings::NOTE_JUMP_START_BEAT_OFFSETS.iter().find(|(value, _)| (value - settings.note_jump_start_beat_offset).abs() < 0.01).map_or("Standard", |(_, name)| name).to_string()
        }.into());
        window.set_override_environment_text(crate::environment::override_environment_name(&Settings { override_environments: true, ..settings.clone() })
            .map(|name| name.trim_end_matches("Environment").to_string())
            .unwrap_or_else(|| "–".to_string()).into());
        let cm = |value: f32| format!("{:.1} cm", value * 100.0).replace('.', ",").replace("-0,0", "0,0");
        window.set_ctrl_pos_x_text(cm(settings.controller_position[0]).into());
        window.set_ctrl_pos_y_text(cm(settings.controller_position[1]).into());
        window.set_ctrl_pos_z_text(cm(settings.controller_position[2]).into());
        window.set_ctrl_rot_x_text(format!("{}°", settings.controller_rotation[0].round() as i32).into());
        window.set_ctrl_rot_y_text(format!("{}°", settings.controller_rotation[1].round() as i32).into());
        window.set_ctrl_rot_z_text(format!("{}°", settings.controller_rotation[2].round() as i32).into());
        window.set_pause_press_text(if settings.pause_long_press { "Lang" } else { "Sofort" }.into());

        // Color scheme (FARBEN).

        let user_index_opt = settings.color_scheme.strip_prefix("user").and_then(|index| index.parse::<usize>().ok()).filter(|index| *index < crate::settings::USER_COLOR_SCHEMES);
        let scheme_text = match user_index_opt {
            Some(index) => format!("Benutzerdefiniert {}", index + 1),
            None => crate::environment::list_color_presets().iter().find(|(name, _, _)| name.eq_ignore_ascii_case(&settings.color_scheme)).map_or_else(|| settings.color_scheme.clone(), |(_, display, _)| display.clone()),
        };
        window.set_scheme_text(scheme_text.into());
        window.set_scheme_editable(user_index_opt.is_some());

        let colors = crate::environment::resolve_color_scheme(settings).unwrap_or_default();
        let to_slint = |c: [f32; 3]| slintimpl::Color::from_rgb_u8((c[0].clamp(0.0, 1.0) * 255.0).round() as u8, (c[1].clamp(0.0, 1.0) * 255.0).round() as u8, (c[2].clamp(0.0, 1.0) * 255.0).round() as u8);
        let swatches: Vec<slintimpl::Color> = (0..crate::settings::COLOR_SLOT_NAMES.len()).map(|slot| to_slint(colors.get(slot))).collect();
        window.set_scheme_colors(slintimpl::ModelRc::new(slintimpl::VecModel::from(swatches)));

        let slot = (window.get_color_slot().max(0) as usize).min(crate::settings::COLOR_SLOT_NAMES.len() - 1);
        let (h, s, v) = rgb_to_hsv(colors.get(slot));
        window.set_slot_text(crate::settings::COLOR_SLOT_NAMES[slot].into());
        window.set_hue_text(format!("{}°", h.round() as i32).into());
        window.set_sat_text(format!("{} %", (s * 100.0).round() as i32).into());
        window.set_val_text(format!("{} %", (v * 100.0).round() as i32).into());
    }

    fn update_packs(window: &SearchWindow, entries: &[PackEntry]) -> Vec<(usize, Url, String)> {
        let model = window.get_packs();
        let old: Vec<SearchWindowPack> = (0..model.row_count()).filter_map(|index| model.row_data(index)).collect();
        let empty_img = slintimpl::Image::from_rgba8(slintimpl::SharedPixelBuffer::new(1, 1)); // slint does not allow (0, 0) for image dimension.

        let mut loads = Vec::new();

        let packs: Vec<_> = entries.iter().enumerate().map(|(index, entry)| {
            let old_opt = old.iter().find(|pack| pack.id.as_str() == entry.id && pack.has_cover);

            if old_opt.is_none() && let Some((url, cover_filename)) = &entry.cover_opt {
                loads.push((index, url.clone(), cover_filename.clone()));
            }

            let pos = entries[..index].iter().filter(|other| other.tab == entry.tab).count();

            // Cover of a playlist (decoded here, it's small).
            let decoded_opt = if old_opt.is_none() { entry.cover_data_opt.as_ref().and_then(|data| decode_playlist_cover(data)).and_then(|img_raw| Self::create_img(&img_raw)) } else { None };

            SearchWindowPack {
                id: entry.id.clone().into(),
                name: entry.name.clone().into(),
                cover_img: old_opt.map_or_else(|| decoded_opt.clone().unwrap_or_else(|| empty_img.clone()), |pack| pack.cover_img.clone()),
                has_cover: old_opt.is_some() || decoded_opt.is_some(),
                tab: entry.tab,
                pos: pos as i32,
            }
        }).collect();

        let model = model.as_any().downcast_ref::<slintimpl::VecModel<SearchWindowPack>>().expect("Model expected");
        model.set_vec(packs);

        loads
    }

    fn set_pack_img(window: &SearchWindow, pack_index: usize, pack_id: &str, img_raw: &ImageResponse) {
        let width = img_raw.get_width();
        let height = img_raw.get_height();

        if width > 0 && height > 0 {
            let mut buf = slintimpl::SharedPixelBuffer::<slintimpl::Rgba8Pixel>::new(width, height);
            buf.make_mut_bytes().copy_from_slice(img_raw.get_data());

            let model = window.get_packs();

            if let Some(mut pack) = model.row_data(pack_index) && pack.id.as_str() == pack_id {
                pack.cover_img = slintimpl::Image::from_rgba8(buf);
                pack.has_cover = true;
                model.set_row_data(pack_index, pack);
            }
        }
    }

    #[expect(clippy::too_many_arguments)]
    fn create_item(name: &str, title: &str, artist: &str, mapper: &str, empty_img: &slintimpl::Image, duration: &str, bpm: &str, score: &str, preview_url: &str, download_url: &str, characteristics: Vec<SearchWindowCharacteristic>, can_favorite: bool, favorite: bool) -> SearchWindowItem {
        let characteristics_model = slintimpl::VecModel::default();
        characteristics_model.set_vec(characteristics);

        SearchWindowItem {
            name: name.into(),
            title: if title.is_empty() { name.into() } else { title.into() },
            artist: artist.into(),
            uploader_name: mapper.into(),
            cover_img: empty_img.clone(),
            duration: duration.into(),
            bpm: bpm.into(),
            score: score.into(),
            preview_url: preview_url.into(),
            download_url: download_url.into(),
            characteristics: slintimpl::ModelRc::new(characteristics_model),
            can_favorite,
            favorite,
            active: false,
            preview_active: false,
            ..Default::default()
        }
    }

    fn create_img(img_raw: &ImageResponse) -> Option<slintimpl::Image> {
        let width = img_raw.get_width();
        let height = img_raw.get_height();

        if width == 0 || height == 0 {
            return None;
        }

        let mut buf = slintimpl::SharedPixelBuffer::<slintimpl::Rgba8Pixel>::new(width, height);
        buf.make_mut_bytes().copy_from_slice(img_raw.get_data());
        Some(slintimpl::Image::from_rgba8(buf))
    }

    // Songs of a playlist in its order: the songs in the maps folder (by BeatSaver key, otherwise
    // by hash) and the songs which are not downloaded.
    fn get_playlist_songs(playlist: &Playlist) -> (Vec<LocalSong>, Vec<PlaylistSong>) {
        let all = LocalSong::scan("");
        let mut local_songs: Vec<LocalSong> = Vec::new();
        let mut missing = Vec::new();

        for song in playlist.get_songs() {
            let found_opt = all.iter()
                .find(|local_song| local_song.get_key_opt().is_some_and(|key| song.matches(Some(key), None)))
                .or_else(|| song.hash_opt.as_ref().and_then(|_| all.iter().filter(|local_song| local_song.get_pack_opt().is_none()).find(|local_song| local_song.get_hash_opt().is_some_and(|hash| song.matches(None, Some(hash.as_str()))))));

            match found_opt {
                Some(local_song) => {
                    if !local_songs.iter().any(|other| other.get_url() == local_song.get_url()) {
                        local_songs.push(local_song.clone());
                    }
                },
                None => missing.push(song),
            }
        }

        (local_songs, missing)
    }

    // Song of a playlist which is not downloaded (until BeatSaver has answered).
    fn create_missing_item(song: &PlaylistSong, empty_img: &slintimpl::Image) -> SearchWindowItem {
        let name = if song.song_name.is_empty() { song.key_opt.clone().or_else(|| song.hash_opt.clone()).unwrap_or_default() } else { song.song_name.clone() };

        let mut item = Self::create_item(&name, &name, "", &song.level_author_name, empty_img, "-", "-", "-", "", "", Vec::new(), false, false);
        item.key = song.key_opt.clone().unwrap_or_default().into();
        item.hash = song.hash_opt.clone().unwrap_or_default().into();
        item.beatsaver = true;
        item.info = "Nicht heruntergeladen".into();
        item
    }

    fn get_characteristic_label(name: &str) -> &str {
        match name {
            "OneSaber" => "One Saber",
            "NoArrows" => "No Arrows",
            "90Degree" => "90°",
            "360Degree" => "360°",
            _ => name,
        }
    }

    // Level of BeatSaver (like the "More Songs" mods): downloaded maps are played from the maps
    // folder.
    fn create_beatsaver_item(song: &BeatSaverSong, version: &BeatSaverSongVersion, local_urls: &HashMap<String, Url>, favorites: &[String], empty_img: &slintimpl::Image) -> SearchWindowItem {
        Self::create_beatsaver_item_owned(song, version, local_urls, None, favorites, empty_img)
    }

    // owned_opt: the downloaded maps (also the ones without BeatSaver key, found by their hash).
    fn create_beatsaver_item_owned(song: &BeatSaverSong, version: &BeatSaverSongVersion, local_urls: &HashMap<String, Url>, owned_opt: Option<&OwnedMaps>, favorites: &[String], empty_img: &slintimpl::Image) -> SearchWindowItem {
        // Characteristics and difficulties (with the stats of the level details).

        let mut characteristic_names: Vec<&str> = version.get_variants().iter().map(|variant| variant.get_characteristic()).collect();
        characteristic_names.sort_by_key(|name| Self::get_characteristic_order(name));
        characteristic_names.dedup();

        let characteristics: Vec<_> = characteristic_names.iter().filter(|name| Self::is_playable_characteristic(name)).map(|name| {
            let mut variants: Vec<_> = version.get_variants().iter().filter(|variant| variant.get_characteristic() == *name).collect();
            variants.sort_unstable_by_key(|variant| variant.get_difficulty());

            let difficulties: Vec<_> = variants.iter().map(|variant| variant.get_difficulty()).collect();
            let stats: Vec<_> = variants.iter().map(|variant| {
                let (notes, obstacles, bombs, nps) = variant.get_stats();
                Self::create_stats(notes as usize, obstacles as usize, bombs as usize, Some(nps))
            }).collect();

            Self::create_characteristic(name, &difficulties, stats)
        }).collect();

        // All characteristics are shown, but only Standard can be played for now.

        let modes = if characteristic_names.iter().any(|name| !Self::is_playable_characteristic(name)) {
            format!("{} (nur Standard spielbar)", characteristic_names.iter().map(|name| Self::get_characteristic_label(name)).collect::<Vec<_>>().join(", "))
        } else {
            String::new()
        };

        let metadata = song.get_metadata();
        let duration = metadata.get_duration();

        let title = if metadata.get_song_name().is_empty() {
            song.get_name().to_string()
        } else if metadata.get_song_sub_name().is_empty() {
            metadata.get_song_name().to_string()
        } else {
            format!("{} {}", metadata.get_song_name(), metadata.get_song_sub_name())
        };
        let mapper = if metadata.get_level_author_name().is_empty() { song.get_uploader().get_name() } else { metadata.get_level_author_name() };

        let (upvotes, downvotes) = song.get_stats().get_votes();
        let mut info = Vec::new();
        if song.is_ranked() {
            info.push("Ranked".to_string());
        }
        if song.is_curated() {
            info.push("Kuratiert".to_string());
        }
        info.push(format!("{:.1} % ({} / {})", song.get_stats().get_score() * 100.0, upvotes, downvotes).replace('.', ","));
        info.push(format!("Key {}", song.get_key()));

        let key = song.get_key().to_lowercase();
        let local_url_opt = local_urls.get(&key);

        let (preview_url, download_url) = match local_url_opt {
            Some(url) => (url.to_string(), url.to_string()),
            None => (version.get_preview_url().to_string(), version.get_download_url().to_string()),
        };
        let favorite = local_url_opt.is_some_and(|url| favorites.iter().any(|favorite_url| favorite_url == url.as_str()));

        let mut item = Self::create_item(
            song.get_name(),
            &title,
            metadata.get_song_author_name(),
            mapper,
            empty_img,
            &format!("{}:{:02}", duration / 60, duration % 60),
            &format!("{:.0}", metadata.get_bpm()),
            &format!("{:.2}%", song.get_stats().get_score() * 100.0),
            &preview_url,
            &download_url,
            characteristics,
            local_url_opt.is_some(),
            favorite,
        );

        item.can_playlist = !key.is_empty();
        item.key = key.into();
        item.hash = version.get_hash().to_lowercase().into();
        // A map which is downloaded under another name (no key, same hash): marked as downloaded,
        // but played like a map of BeatSaver (its local file isn't known here).
        let owned_by_hash = local_url_opt.is_none() && owned_opt.is_some_and(|owned| owned.contains("", version.get_hash()));

        item.beatsaver = local_url_opt.is_none() && !owned_by_hash;
        item.downloaded = local_url_opt.is_some() || owned_by_hash;
        item.queued = Self::is_queued(item.key.as_str());
        item.can_delete = local_url_opt.is_some();
        item.info = info.join(" · ").into();
        item.modes = modes.into();
        item
    }

    // Sets the levels of BeatSaver after the local levels of the list (and loads their covers).
    fn set_remote_items(window: &SearchWindow, local_len: usize, entries: &[RemoteEntry<'_>], net_manager_exec: &NetManagerExecutor<UILoop>, handles: &mut Vec<Handle>) {
        Self::set_remote_items_owned(window, local_len, entries, None, net_manager_exec, handles);
    }

    fn set_remote_items_owned(window: &SearchWindow, local_len: usize, entries: &[RemoteEntry<'_>], owned_opt: Option<&OwnedMaps>, net_manager_exec: &NetManagerExecutor<UILoop>, handles: &mut Vec<Handle>) {
        let model = window.get_items();
        let mut items: Vec<_> = (0..local_len).filter_map(|item_index| model.row_data(item_index)).collect();

        let local_urls: HashMap<String, Url> = LocalSong::scan("").into_iter()
            .filter_map(|local_song| local_song.get_key_opt().map(|key| (key.to_string(), local_song.get_url().clone())))
            .collect();
        let favorites = Settings::get().favorites;
        let empty_img = slintimpl::Image::from_rgba8(slintimpl::SharedPixelBuffer::new(1, 1)); // slint does not allow (0, 0) for image dimension.

        let mut covers = Vec::new();

        for entry in entries {
            match entry {
                RemoteEntry::Song(song) => {
                    if let Some(version) = song.get_published_version() {
                        covers.push((items.len(), version.get_cover_url().clone()));
                        items.push(Self::create_beatsaver_item_owned(song, version, &local_urls, owned_opt, &favorites, &empty_img));
                    }
                },
                RemoteEntry::Missing(song) => {
                    let mut item = Self::create_missing_item(song, &empty_img);
                    item.info = "Nicht auf BeatSaver gefunden".into();
                    items.push(item);
                },
            }
        }

        if !items.is_empty() {
            window.set_mode(SearchWindowMode::Item);
        }

        let model = model.as_any().downcast_ref::<slintimpl::VecModel<SearchWindowItem>>().expect("Model expected");
        model.set_vec(items);

        for (item_index, url) in covers {
            let handle = net_manager_exec.submit(ImageRequest::new(url), { // TODO: cache?
                let window_weak = window.as_weak();

                move |r| {
                    if let Ok(img_raw) = r {
                        let window = window_weak.unwrap();
                        Self::set_cover_img(&window, item_index, &img_raw);
                    }
                }
            });

            handles.push(handle);
        }
    }

    // Progress of a download (called on the network thread) for the UI.
    fn create_progress_func(ui_loop: &UILoop, window: &SearchWindow) -> Arc<dyn Fn(f32) + Send + Sync> {
        let ui_loop = Mutex::new(ui_loop.clone());
        let window_weak = Mutex::new(window.as_weak());

        Arc::new(move |progress| {
            let window_weak = window_weak.lock().unwrap().clone();

            ui_loop.lock().unwrap().exec_done(move || {
                if let Some(window) = window_weak.upgrade() {
                    window.set_download_progress(progress);
                }
            });
        })
    }

    // Filename of a downloaded map like in Beat Saber's CustomLevels: "key (song - mapper).zip".
    fn get_map_filename(item: &SearchWindowItem) -> String {
        let clean = |s: &str| -> String {
            s.chars().filter(|c| !c.is_control() && !"<>:\"/\\|?*".contains(*c)).take(60).collect::<String>().trim().to_string()
        };

        format!("{} ({} - {}).zip", clean(item.key.as_str()), clean(item.title.as_str()), clean(item.uploader_name.as_str()))
    }

    // Song of a level for a playlist (the hash of own maps is computed).
    fn get_item_song(item: &SearchWindowItem) -> PlaylistSong {
        let key_opt = Some(item.key.to_string()).filter(|key| !key.is_empty());
        let hash_opt = Some(item.hash.to_string()).filter(|hash| !hash.is_empty()).or_else(|| {
            Url::parse(item.download_url.as_str()).ok().filter(|url| url.scheme() == "file").and_then(|url| LocalSong::find(&url)).and_then(|local_song| local_song.get_hash_opt())
        });

        PlaylistSong {
            key_opt,
            hash_opt,
            song_name: item.title.to_string(),
            level_author_name: item.uploader_name.to_string(),
        }
    }

    // The selected playlist (the selected pack of the own maps tab).
    fn get_selected_playlist(window: &SearchWindow) -> Option<Playlist> {
        if window.get_tab() != TAB_CUSTOM {
            return None;
        }

        let pack = window.get_packs().row_data(usize::try_from(window.get_pack_index()).ok()?)?;
        Playlist::find(pack.id.as_str())
    }

    // Cover of a playlist from the cover of a level.
    fn set_playlist_cover(window: &SearchWindow, playlist: &mut Playlist, cover_img: &slintimpl::Image) -> bool {
        let Some(buf) = cover_img.to_rgba8().filter(|buf| buf.width() > 1) else {
            return false; // Not loaded yet.
        };

        let Some(png) = encode_playlist_cover(buf.width(), buf.height(), buf.as_bytes()) else {
            return false;
        };

        playlist.set_image_png(&png);

        // Update the pack grid.

        let id = playlist.get_id();
        let model = window.get_packs();

        if let Some(index) = (0..model.row_count()).find(|index| model.row_data(*index).is_some_and(|pack| pack.id.as_str() == id)) && let Some(mut pack) = model.row_data(index) {
            pack.cover_img = slintimpl::Image::from_rgba8(buf);
            pack.has_cover = true;
            model.set_row_data(index, pack);
        }

        true
    }

    fn update_playlist_chooser(window: &SearchWindow) {
        let song = Self::get_item_song(&window.get_detail_item());

        let playlists: Vec<_> = Playlist::list().iter().map(|playlist| SearchWindowPlaylist {
            name: playlist.get_title().into(),
            contains: playlist.contains(song.key_opt.as_deref(), song.hash_opt.as_deref()),
        }).collect();

        window.set_playlists(slintimpl::ModelRc::new(slintimpl::VecModel::from(playlists)));
    }

    // Rows of the filter panel and the summary of the active filters (Settings::beatsaver_filter).
    fn set_bs_filter_rows(window: &SearchWindow) {
        let filter = Settings::get().beatsaver_filter;
        let rows: Vec<_> = filter_rows(&filter).into_iter().map(|(label, choices, index)| {
            let choices: Vec<slint::SharedString> = choices.into_iter().map(|choice| choice.into()).collect();
            SearchWindowFilterRow {
                label: label.into(),
                choices: slintimpl::ModelRc::new(slintimpl::VecModel::from(choices)),
                index: index as i32,
            }
        }).collect();

        window.set_bs_filter_rows(slintimpl::ModelRc::new(slintimpl::VecModel::from(rows)));
        window.set_bs_filter_summary(filter.describe().into());
    }

    // Updates the levels of the list after a download (played from the maps folder now).
    fn mark_downloaded(window: &SearchWindow, key: &str, path: &Path) {
        let Ok(url) = Url::from_file_path(path) else {
            return;
        };

        let update = |item: &mut SearchWindowItem| {
            item.downloaded = true;
            item.beatsaver = false;
            item.queued = false;
            item.checked = false;
            item.can_delete = true;
            item.can_favorite = true;
            item.preview_url = url.as_str().into();
            item.download_url = url.as_str().into();
        };

        let model = window.get_items();

        for index in 0..model.row_count() {
            if let Some(mut item) = model.row_data(index) && item.key.as_str() == key {
                update(&mut item);
                model.set_row_data(index, item);
            }
        }

        let mut detail_item = window.get_detail_item();
        if detail_item.key.as_str() == key {
            update(&mut detail_item);
            window.set_detail_item(detail_item);
            window.set_practice_mode(false);
        }
    }

    fn is_queued(key: &str) -> bool {
        !key.is_empty() && QUEUED_KEYS.lock().unwrap().iter().any(|queued_key| queued_key == key)
    }

    // Marks the maps of the list as queued (or not).
    fn set_queued(window: &SearchWindow, keys: &[String], queued: bool) {
        let model = window.get_items();

        for index in 0..model.row_count() {
            if let Some(mut item) = model.row_data(index) && keys.iter().any(|key| key.as_str() == item.key.as_str()) && item.queued != queued {
                item.queued = queued;
                if queued {
                    item.checked = false;
                }
                model.set_row_data(index, item);
            }
        }

        window.set_checked_count(Self::count_checked(window));
    }

    fn count_checked(window: &SearchWindow) -> i32 {
        let model = window.get_items();
        (0..model.row_count()).filter_map(|index| model.row_data(index)).filter(|item| item.checked).count() as i32
    }

    // Download job of a BeatSaver map of the list (None if it is downloaded, queued or not on
    // BeatSaver).
    fn create_job(item: &SearchWindowItem) -> Option<DownloadJob> {
        if !item.beatsaver || item.downloaded || item.queued || item.key.is_empty() {
            return None;
        }

        Url::parse(item.download_url.as_str()).ok().map(|url| DownloadJob {
            url,
            filename: Self::get_map_filename(item),
            key: item.key.to_string(),
            refresh: false,
        })
    }

    // Adds downloads to the queue (without duplicates) and starts them.
    fn enqueue(ctx: &LibraryCtx, window_weak: slintimpl::Weak<SearchWindow>, jobs: Vec<DownloadJob>) -> usize {
        let Some(window) = window_weak.upgrade() else {
            return 0;
        };

        let keys: Vec<String> = {
            let mut download_state = ctx.download_state.lock().unwrap();
            let mut queued_keys = QUEUED_KEYS.lock().unwrap();
            let mut keys = Vec::new();

            for job in jobs {
                if queued_keys.contains(&job.key) || download_state.queue.iter().any(|queued| queued.key == job.key) {
                    continue;
                }

                queued_keys.push(job.key.clone());
                keys.push(job.key.clone());
                download_state.queue.push_back(job);
            }

            window.set_download_queued(download_state.queue.len() as i32);
            keys
        };

        Self::set_queued(&window, &keys, true);
        Self::run_downloads(ctx, window_weak);
        keys.len()
    }

    // Starts the next download of the queue (if no download is running).
    fn run_downloads(ctx: &LibraryCtx, window_weak: slintimpl::Weak<SearchWindow>) {
        let Some(window) = window_weak.upgrade() else {
            return;
        };

        let mut download_state = ctx.download_state.lock().unwrap();

        if download_state.handle_opt.is_some() {
            return; // Continued, once the download is done.
        }

        let Some(job) = download_state.queue.pop_front() else {
            window.set_download_progress(-1.0);
            window.set_download_queued(0);
            return;
        };

        window.set_download_progress(0.0);
        window.set_download_queued(download_state.queue.len() as i32);

        let key = job.key.clone();
        let refresh = job.refresh;
        let progress_func = Self::create_progress_func(&ctx.ui_loop, &window);
        let download_state_weak: ArcWeak<Mutex<DownloadState>> = Arc::downgrade(&ctx.download_state);
        let ctx_weak = (ctx.net_manager_exec.clone(), ctx.ui_loop.clone(), Arc::clone(&ctx.search), Arc::downgrade(&ctx.search_window_state_mutex), ctx.vkbd_window_weak.clone(), Arc::clone(&ctx.vkbd_window_func_opt_mutex), ctx.vkbd_window_tx.clone());

        let handle = ctx.net_manager_exec.submit(BeatSaverDownloadRequest::new(job.url, job.filename, progress_func), move |r| {
            // The download state is owned by the window (no strong reference here, see the
            // handle).

            let Some(download_state) = download_state_weak.upgrade() else {
                return;
            };
            let Some(search_window_state_mutex) = ctx_weak.3.upgrade() else {
                return;
            };

            let ctx = LibraryCtx {
                net_manager_exec: ctx_weak.0,
                ui_loop: ctx_weak.1,
                search: ctx_weak.2,
                search_window_state_mutex,
                download_state,
                vkbd_window_weak: ctx_weak.4,
                vkbd_window_func_opt_mutex: ctx_weak.5,
                vkbd_window_tx: ctx_weak.6,
            };

            let queue_empty = {
                let mut download_state = ctx.download_state.lock().unwrap();
                download_state.handle_opt = None;
                download_state.queue.is_empty()
            };

            let Some(window) = window_weak.upgrade() else {
                return;
            };

            QUEUED_KEYS.lock().unwrap().retain(|queued_key| queued_key != &key);

            match r {
                Ok((path, _)) => Self::mark_downloaded(&window, &key, &path),
                Err(e) => {
                    Self::set_queued(&window, &[key.clone()], false);
                    window.set_detail_message(format!("Download fehlgeschlagen: {:?}", e).into());
                },
            }

            if queue_empty {
                window.set_download_progress(-1.0);

                if refresh {
                    (ctx.search)();
                }
            }

            Self::run_downloads(&ctx, window_weak);
        });

        download_state.handle_opt = Some(handle);
    }

    // Handlers of the BeatSaver browser (download, delete) and of the playlists (like the
    // PlaylistManager mod of Beat Saber). Own function: keeps Menu::new small for the compiler.
    #[inline(never)]
    fn setup_library_handlers(window: &SearchWindow, ctx: LibraryCtx) {
        // Playlists of BeatSaver users (BeatSaver tab, "PLAYLISTS").

        window.on_set_bs_mode({
            let ctx = ctx.clone();
            let window_weak = window.as_weak();

            move |mode| {
                let window = window_weak.unwrap();
                let current = window.get_bs_mode();

                let page = match (current, mode) {
                    (2, 1) => BS_STATE.lock().unwrap().user_page, // "ZURÜCK": the page of the playlists.
                    (current, mode) if current == mode => return,
                    _ => 0,
                };

                // The playlists of the last user, if no user was entered yet.
                if mode == 1 && window.get_bs_user().trim().is_empty() {
                    let users = Settings::get().beatsaver_users;
                    if let Some(user) = users.first() {
                        window.set_bs_user(user.as_str().into());
                    }
                }

                window.set_bs_mode(mode);
                window.set_page(page);
                window.set_bs_status("".into());
                (ctx.search)();
            }
        });

        window.on_change_bs_user({
            let ctx = ctx.clone();
            let window_weak = window.as_weak();

            move || {
                let window = window_weak.unwrap();

                let Some(vkbd_window) = ctx.vkbd_window_weak.upgrade() else {
                    return;
                };

                vkbd_window.set_shift(false);
                vkbd_window.set_value(window.get_bs_user());
                vkbd_window.handle_key_end(); // Move cursor to the end of the string.

                // Searched after typing (like the map search, see search_debounced()).

                *ctx.vkbd_window_func_opt_mutex.lock().unwrap() = Some(Arc::new({
                    let window_weak = window_weak.clone();
                    let search = Arc::clone(&ctx.search);

                    move |user: String| {
                        let Some(window) = window_weak.upgrade() else {
                            return;
                        };

                        window.set_bs_user(user.into());
                        window.set_bs_mode(1);
                        window.set_page(0);
                        Self::search_debounced(&window, &search);
                    }
                }));

                ctx.vkbd_window_tx.send(VirtualKeyboardMessage::Open).unwrap();
            }
        });

        window.on_pick_bs_user({
            let ctx = ctx.clone();
            let window_weak = window.as_weak();

            move |user| {
                let window = window_weak.unwrap();

                window.set_bs_user(user);
                window.set_bs_mode(1);
                window.set_page(0);
                (ctx.search)();
            }
        });

        window.on_open_bs_playlist({
            let ctx = ctx.clone();
            let window_weak = window.as_weak();

            move |index| {
                let window = window_weak.unwrap();

                let user_name = {
                    let mut bs_state = BS_STATE.lock().unwrap();
                    let Some(playlist) = usize::try_from(index).ok().and_then(|index| bs_state.playlists.get(index)).cloned() else {
                        return;
                    };

                    bs_state.open_opt = Some(playlist);
                    bs_state.user_name.clone()
                };

                // The user is remembered, once one of their playlists is opened.
                Settings::update(|settings| remember_bs_user(&mut settings.beatsaver_users, &user_name));
                Self::update_bs_recent_users(&window);

                window.set_bs_mode(2);
                window.set_page(0);
                window.set_bs_status("".into());
                (ctx.search)();
            }
        });

        window.on_import_bs_playlist({
            let ctx = ctx.clone();
            let window_weak = window.as_weak();

            move |download| {
                let window = window_weak.unwrap();

                let Some(playlist) = BS_STATE.lock().unwrap().open_opt.clone() else {
                    return;
                };

                window.set_bs_status("Lade Playlist ...".into());

                let handle = ctx.net_manager_exec.submit(BeatSaverPlaylistFileRequest::new(&playlist), {
                    let ctx = ctx.clone();
                    let window_weak = window_weak.clone();

                    move |r| {
                        let Some(window) = window_weak.upgrade() else {
                            return;
                        };

                        let value = match r {
                            Ok(value) => value,
                            Err(e) => {
                                window.set_bs_status(format!("Fehler: {}", e).into());
                                return;
                            },
                        };

                        let Some(local) = Playlist::import(value) else {
                            window.set_bs_status("Die Playlist konnte nicht gespeichert werden.".into());
                            return;
                        };

                        let title = local.get_title();
                        let (_, missing) = Self::get_playlist_songs(&local);

                        if !download || missing.is_empty() {
                            window.set_bs_status(match (download, missing.len()) {
                                (true, _) => format!("\"{}\" gespeichert, alle Songs sind schon heruntergeladen.", title),
                                (false, 0) => format!("\"{}\" gespeichert (bei den eigenen Playlists).", title),
                                (false, len) => format!("\"{}\" gespeichert, {} Songs fehlen noch.", title, len),
                            }.into());
                            return;
                        }

                        window.set_bs_status(format!("\"{}\" gespeichert, suche {} fehlende Songs ...", title, missing.len()).into());

                        // Missing maps: details from BeatSaver, then downloaded one after another
                        // (like "FEHLENDE LADEN").

                        let keys = missing.iter().filter_map(|song| song.key_opt.clone()).collect();
                        let hashes = missing.iter().filter(|song| song.key_opt.is_none()).filter_map(|song| song.hash_opt.clone()).collect();

                        let handle = ctx.net_manager_exec.submit(BeatSaverMapsRequest::new(keys, hashes), {
                            let ctx = ctx.clone();
                            let window_weak = window_weak.clone();

                            move |r| {
                                let Some(window) = window_weak.upgrade() else {
                                    return;
                                };

                                let songs = match r {
                                    Ok(songs) => songs,
                                    Err(e) => {
                                        window.set_bs_status(format!("\"{}\" gespeichert, Fehler beim Laden der Songs: {}", title, e).into());
                                        return;
                                    },
                                };

                                let local_urls: HashMap<String, Url> = LocalSong::scan("").into_iter()
                                    .filter_map(|local_song| local_song.get_key_opt().map(|key| (key.to_string(), local_song.get_url().clone())))
                                    .collect();
                                let empty_img = slintimpl::Image::from_rgba8(slintimpl::SharedPixelBuffer::new(1, 1));

                                let jobs: Vec<_> = {
                                    let download_state = ctx.download_state.lock().unwrap();

                                    songs.iter()
                                        .filter_map(|song| song.get_published_version().map(|version| Self::create_beatsaver_item(song, version, &local_urls, &[], &empty_img)))
                                        .filter(|item| item.beatsaver && !item.key.is_empty())
                                        .filter(|item| !download_state.queue.iter().any(|job| job.key.as_str() == item.key.as_str()))
                                        .filter_map(|item| Url::parse(item.download_url.as_str()).ok().map(|url| DownloadJob {
                                            url,
                                            filename: Self::get_map_filename(&item),
                                            key: item.key.to_string(),
                                            refresh: false,
                                        }))
                                        .collect()
                                };

                                let not_found = missing.len().saturating_sub(songs.len());

                                window.set_bs_status(match (jobs.len(), not_found) {
                                    (0, _) => format!("\"{}\" gespeichert, keine Songs zum Herunterladen gefunden.", title),
                                    (len, 0) => format!("\"{}\" gespeichert, lade {} Songs ...", title, len),
                                    (len, not_found) => format!("\"{}\" gespeichert, lade {} Songs ({} nicht auf BeatSaver) ...", title, len, not_found),
                                }.into());

                                if !jobs.is_empty() {
                                    ctx.download_state.lock().unwrap().queue.extend(jobs);
                                    Self::run_downloads(&ctx, window_weak.clone());
                                }
                            }
                        });

                        BS_STATE.lock().unwrap().import_handles.push(handle);
                    }
                });

                let mut bs_state = BS_STATE.lock().unwrap();
                bs_state.import_handles.clear(); // A new import replaces the previous one (not the downloads).
                bs_state.import_handles.push(handle);
            }
        });

        window.on_download({
            let ctx = ctx.clone();
            let window_weak = window.as_weak();

            move || {
                let window = window_weak.unwrap();
                let item = window.get_detail_item();

                if let Some(job) = Self::create_job(&item) {
                    Self::enqueue(&ctx, window_weak.clone(), vec![job]);
                }
            }
        });

        // Download button of a row, check boxes and downloads of several maps (BeatSaver tab,
        // like the BetterSongSearch mod).

        window.on_download_item({
            let ctx = ctx.clone();
            let window_weak = window.as_weak();

            move |index| {
                let window = window_weak.unwrap();

                if let Some(item) = usize::try_from(index).ok().and_then(|index| window.get_items().row_data(index)) && let Some(job) = Self::create_job(&item) {
                    Self::enqueue(&ctx, window_weak.clone(), vec![job]);
                }
            }
        });

        window.on_toggle_check({
            let window_weak = window.as_weak();

            move |index| {
                let window = window_weak.unwrap();
                let model = window.get_items();

                if let Some(index) = usize::try_from(index).ok() && let Some(mut item) = model.row_data(index) && Self::create_job(&item).is_some() {
                    item.checked = !item.checked;
                    model.set_row_data(index, item);
                    window.set_checked_count(Self::count_checked(&window));
                }
            }
        });

        window.on_download_checked({
            let ctx = ctx.clone();
            let window_weak = window.as_weak();

            move || {
                let window = window_weak.unwrap();
                let model = window.get_items();
                let jobs: Vec<_> = (0..model.row_count()).filter_map(|index| model.row_data(index)).filter(|item| item.checked).filter_map(|item| Self::create_job(&item)).collect();
                Self::enqueue(&ctx, window_weak.clone(), jobs);
            }
        });

        window.on_download_all({
            let ctx = ctx.clone();
            let window_weak = window.as_weak();

            move || {
                let window = window_weak.unwrap();
                let model = window.get_items();
                let jobs: Vec<_> = (0..model.row_count()).filter_map(|index| model.row_data(index)).filter_map(|item| Self::create_job(&item)).collect();
                Self::enqueue(&ctx, window_weak.clone(), jobs);
            }
        });

        // Filter panel of the BeatSaver search.

        window.on_bs_filter_step({
            let window_weak = window.as_weak();

            move |row, choice| {
                let window = window_weak.unwrap();
                Settings::update(|settings| settings.beatsaver_filter.set_row(row.max(0) as usize, choice.max(0) as usize));
                Self::set_bs_filter_rows(&window);
            }
        });

        window.on_bs_filter_reset({
            let window_weak = window.as_weak();

            move || {
                let window = window_weak.unwrap();
                Settings::update(|settings| settings.beatsaver_filter = BsFilter::default());
                Self::set_bs_filter_rows(&window);
            }
        });

        window.on_bs_filter_done({
            let ctx = ctx.clone();
            let window_weak = window.as_weak();

            move || {
                let window = window_weak.unwrap();
                window.set_page(0);
                (ctx.search)();
            }
        });

        window.on_download_missing({
            let ctx = ctx.clone();
            let window_weak = window.as_weak();

            move || {
                let window = window_weak.unwrap();
                let model = window.get_items();

                let mut jobs: Vec<_> = (0..model.row_count())
                    .filter_map(|index| model.row_data(index))
                    .filter(|item| item.beatsaver && !item.key.is_empty())
                    .filter_map(|item| Url::parse(item.download_url.as_str()).ok().map(|url| DownloadJob {
                        url,
                        filename: Self::get_map_filename(&item),
                        key: item.key.to_string(),
                        refresh: false,
                    }))
                    .collect();

                if jobs.is_empty() {
                    window.set_playlist_info("Alle verfügbaren Songs sind heruntergeladen.".into());
                    return;
                }

                if let Some(job) = jobs.last_mut() {
                    job.refresh = true;
                }

                Self::enqueue(&ctx, window_weak.clone(), jobs);
            }
        });

        window.on_delete_song({
            let ctx = ctx.clone();
            let window_weak = window.as_weak();

            move || {
                let window = window_weak.unwrap();
                let item = window.get_detail_item();

                let Some(local_song) = Url::parse(item.download_url.as_str()).ok().filter(|url| url.scheme() == "file").and_then(|url| LocalSong::find(&url)) else {
                    return;
                };

                match local_song.delete() {
                    Ok(()) => {
                        let url = local_song.get_url().to_string();
                        Settings::update(|settings| settings.favorites.retain(|favorite_url| favorite_url != &url));

                        {
                            let mut search_window_state = ctx.search_window_state_mutex.lock().unwrap();
                            Self::update_item(&window, &mut search_window_state, UpdateItemOp::Clear);
                        }
                        window.set_show_detail(false);

                        (ctx.search)();
                    },
                    Err(e) => window.set_detail_message(format!("Löschen fehlgeschlagen: {:?}", e).into()),
                }
            }
        });

        window.on_open_playlists({
            let window_weak = window.as_weak();

            move || {
                let window = window_weak.unwrap();
                Self::update_playlist_chooser(&window);
                window.set_show_playlists(true);
            }
        });

        window.on_toggle_playlist({
            let window_weak = window.as_weak();

            move |index| {
                let window = window_weak.unwrap();
                let item = window.get_detail_item();
                let song = Self::get_item_song(&item);

                let Some(mut playlist) = usize::try_from(index).ok().and_then(|index| Playlist::list().into_iter().nth(index)) else {
                    return;
                };

                if playlist.contains(song.key_opt.as_deref(), song.hash_opt.as_deref()) {
                    playlist.remove_song(song.key_opt.as_deref(), song.hash_opt.as_deref());
                } else {
                    playlist.add_song(&song);

                    // Cover of the first song (like the PlaylistManager mod).
                    if playlist.get_image_data().is_none() {
                        Self::set_playlist_cover(&window, &mut playlist, &item.cover_img);
                    }
                }

                if let Err(e) = playlist.save() {
                    window.set_detail_message(format!("Playlist konnte nicht gespeichert werden: {}", e).into());
                }

                Self::update_playlist_chooser(&window);
            }
        });

        window.on_new_playlist({
            let window_weak = window.as_weak();

            move || {
                let window = window_weak.unwrap();
                let item = window.get_detail_item();

                let Some(mut playlist) = Playlist::create(&Playlist::new_title()) else {
                    window.set_detail_message("Playlist konnte nicht erstellt werden.".into());
                    return;
                };

                playlist.add_song(&Self::get_item_song(&item));
                Self::set_playlist_cover(&window, &mut playlist, &item.cover_img);

                if let Err(e) = playlist.save() {
                    window.set_detail_message(format!("Playlist konnte nicht gespeichert werden: {}", e).into());
                }

                // New pack tile (the selection is kept by id).

                let model = window.get_packs();
                let ids = [window.get_pack_index(), window.get_tab0_pack(), window.get_tab1_pack()].map(|index| {
                    usize::try_from(index).ok().and_then(|index| model.row_data(index)).map(|pack| pack.id.to_string())
                });

                let entries = Self::get_pack_entries();
                Self::update_packs(&window, &entries);

                let index_of = |id_opt: &Option<String>| id_opt.as_ref().and_then(|id| entries.iter().position(|entry| &entry.id == id)).map_or(-1, |index| index as i32);
                window.set_pack_index(index_of(&ids[0]));
                window.set_tab0_pack(index_of(&ids[1]));
                window.set_tab1_pack(index_of(&ids[2]));

                Self::update_playlist_chooser(&window);
            }
        });

        window.on_remove_from_playlist({
            let ctx = ctx.clone();
            let window_weak = window.as_weak();

            move || {
                let window = window_weak.unwrap();
                let Some(mut playlist) = Self::get_selected_playlist(&window) else {
                    return;
                };

                let song = Self::get_item_song(&window.get_detail_item());

                if playlist.remove_song(song.key_opt.as_deref(), song.hash_opt.as_deref()) {
                    if let Err(e) = playlist.save() {
                        window.set_detail_message(format!("Playlist konnte nicht gespeichert werden: {}", e).into());
                        return;
                    }

                    {
                        let mut search_window_state = ctx.search_window_state_mutex.lock().unwrap();
                        Self::update_item(&window, &mut search_window_state, UpdateItemOp::Clear);
                    }
                    window.set_show_detail(false);

                    (ctx.search)();
                }
            }
        });

        window.on_set_playlist_cover({
            let window_weak = window.as_weak();

            move || {
                let window = window_weak.unwrap();
                let Some(mut playlist) = Self::get_selected_playlist(&window) else {
                    return;
                };

                if Self::set_playlist_cover(&window, &mut playlist, &window.get_detail_item().cover_img) && let Err(e) = playlist.save() {
                    window.set_detail_message(format!("Playlist konnte nicht gespeichert werden: {}", e).into());
                }
            }
        });

        window.on_rename_playlist({
            let ctx = ctx.clone();
            let window_weak = window.as_weak();

            move || {
                let window = window_weak.unwrap();
                let Some(playlist) = Self::get_selected_playlist(&window) else {
                    return;
                };

                let Some(vkbd_window) = ctx.vkbd_window_weak.upgrade() else {
                    return;
                };

                vkbd_window.set_shift(false);
                vkbd_window.set_value(playlist.get_title().into());
                vkbd_window.handle_key_end(); // Move cursor to the end of the string.

                // Saved on every change (like the search).

                let id = playlist.get_id();

                *ctx.vkbd_window_func_opt_mutex.lock().unwrap() = Some(Arc::new({
                    let window_weak = window_weak.clone();

                    move |title: String| {
                        let Some(window) = window_weak.upgrade() else {
                            return;
                        };

                        let Some(mut playlist) = Playlist::find(&id) else {
                            return;
                        };

                        playlist.set_title(&title);
                        if playlist.save().is_err() {
                            return;
                        }

                        let model = window.get_packs();

                        if let Some(index) = (0..model.row_count()).find(|index| model.row_data(*index).is_some_and(|pack| pack.id.as_str() == id)) && let Some(mut pack) = model.row_data(index) {
                            pack.name = playlist.get_title().into();
                            model.set_row_data(index, pack);
                        }

                        window.set_list_title(playlist.get_title().into());
                    }
                }));

                ctx.vkbd_window_tx.send(VirtualKeyboardMessage::Open).unwrap();
            }
        });

        window.on_delete_playlist({
            let ctx = ctx.clone();
            let window_weak = window.as_weak();

            move || {
                let window = window_weak.unwrap();
                let Some(playlist) = Self::get_selected_playlist(&window) else {
                    return;
                };

                match playlist.delete() {
                    Ok(()) => {
                        window.set_pack_index(-1);
                        window.set_tab1_pack(-1);
                        (ctx.search)();
                    },
                    Err(e) => window.set_playlist_info(format!("Löschen fehlgeschlagen: {}", e).into()),
                }
            }
        });
    }

    fn create_characteristic(name: &str, difficulties: &[SongDifficulty], stats: Vec<SearchWindowStats>) -> SearchWindowCharacteristic {
        let difficulty_ints: Vec<_> = difficulties.iter().map(|difficulty| (*difficulty).into()).collect();
        let difficulty_ints_model = slintimpl::VecModel::default();
        difficulty_ints_model.set_vec(difficulty_ints);

        let difficulty_strs: Vec<_> = difficulties.iter().map(|difficulty| Self::get_difficulty_str(*difficulty).into()).collect();
        let difficulty_strs_model = slintimpl::VecModel::default();
        difficulty_strs_model.set_vec(difficulty_strs);

        let stats_model = slintimpl::VecModel::default();
        stats_model.set_vec(stats);

        SearchWindowCharacteristic {
            name: name.into(),
            difficulty_ints: slintimpl::ModelRc::new(difficulty_ints_model),
            difficulty_strs: slintimpl::ModelRc::new(difficulty_strs_model),
            stats: slintimpl::ModelRc::new(stats_model),
        }
    }

    // Characteristics which can be played (TODO: all characteristics, once the game supports
    // them).
    fn is_playable_characteristic(name: &str) -> bool {
        name == CHAR_STANDARD
    }

    // Order of the characteristics in Beat Saber (BeatmapCharacteristicSO sorting order).
    fn get_characteristic_order(name: &str) -> usize {
        ["Standard", "OneSaber", "Legacy", "NoArrows", "360Degree", "90Degree", "Lightshow", "Lawless"].iter().position(|other| *other == name).unwrap_or(usize::MAX)
    }

    // Like the difficulty buttons of Beat Saber.
    // Main menu window like in Beat Saber (own function: keeps Menu::new small for the compiler).
    #[inline(never)]
    // Tabs of the player statistics: Alle, Kampagne, Solo, Gruppe, Online.
    fn player_stats_views() -> Vec<PlayerStatsView> {
        use crate::playerstats::{format_count, format_distance, format_time, OverallStats};

        let stats = crate::playerstats::get();
        let view = |s: &OverallStats| PlayerStatsView {
            played: format_count(s.played_levels).into(),
            cleared: format_count(s.cleared_levels).into(),
            failed: format_count(s.failed_levels).into(),
            time: format_time(s.time_played).into(),
            good_cuts: format_count(s.good_cuts).into(),
            bad_cuts: format_count(s.bad_cuts).into(),
            missed: format_count(s.missed_cuts).into(),
            total_score: format_count(s.total_score).into(),
            full_combos: format_count(s.full_combos).into(),
            hand_distance: format_distance(s.hand_distance_travelled).into(),
        };

        vec![view(&stats.all()), view(&stats.campaign), view(&stats.solo), view(&stats.party), view(&stats.online)]
    }

    fn create_main_menu_window(model_reg: &mut ModelRegistry, main_menu_tx: mailbox::Sender<MainMenuMessage>, in_solo: bool) -> Rc<Window> {
        // Beat Saber's main screen: 160 x 80 UI units (MenuCore/UI/ScreenSystem/ScreenContainer/MainScreen).
        let window_param = WindowParam::new(1600, 800, move || {
            let window = MainMenuWindow::new().unwrap();
            window.set_ui_fx(); // Hover haptics and click sounds (Beat Saber: VRInputModule, BasicUIAudioManager).

            if let Some((pixels, width, height)) = crate::environment::load_logo() {
                let mut buf = slintimpl::SharedPixelBuffer::<slintimpl::Rgba8Pixel>::new(width, height);
                buf.make_mut_bytes().copy_from_slice(&pixels);
                window.set_logo(slintimpl::Image::from_rgba8(buf));
                window.set_has_logo(true);
            }
            if let Some((pixels, width, height)) = crate::environment::load_logo_e_off() {
                let mut buf = slintimpl::SharedPixelBuffer::<slintimpl::Rgba8Pixel>::new(width, height);
                buf.make_mut_bytes().copy_from_slice(&pixels);
                window.set_logo_e_off(slintimpl::Image::from_rgba8(buf));
                window.set_has_logo_e_off(true);
            }

            // Cards and round buttons of Beat Saber's main menu (sprites of the own installation).
            let icon = |name: &str| Self::ui_icon(name);
            let sprites_opt = (|| Some(MainMenuSprites {
                solo: icon("SoloButton")?, solo_hl: icon("SoloHighlightButton")?, solo_overlay: icon("SoloButtonOverlay")?,
                online: icon("OnlineButton")?, online_hl: icon("OnlineHighlightButton")?, online_overlay: icon("OnlineButtonOverlay")?,
                campaign: icon("CampaignButton")?, campaign_hl: icon("CampaignHighlightButton")?, campaign_overlay: icon("CampaignButtonOverlay")?,
                party: icon("LocalPartyButton")?, party_hl: icon("LocalPartyHighlightButton")?, party_overlay: icon("LocalPartyButtonOverlay")?,
                options: icon("OptionsButton")?, options_hl: icon("OptionsHighlightButton")?,
                help: icon("HelpButton")?, help_hl: icon("HelpHighlightButton")?,
                editor: icon("EditorButton")?, editor_hl: icon("EditorHighlightButton")?,
                exit: icon("ExitButton")?, exit_hl: icon("ExitHighlightButton")?,
            }))();

            if let Some(sprites) = sprites_opt {
                window.set_sprites(sprites);
                window.set_has_sprites(true);
            }

            window.on_solo_clicked({
                let main_menu_tx = main_menu_tx.clone();

                move || {
                    main_menu_tx.send(MainMenuMessage::Solo).unwrap();
                }
            });

            window.on_settings_clicked({
                let main_menu_tx = main_menu_tx.clone();

                move || {
                    main_menu_tx.send(MainMenuMessage::Settings).unwrap();
                }
            });

            // HILFE: the player statistics (PlayerStatisticsViewController), refreshed when opened.
            window.on_help_opened({
                let window_weak = window.as_weak();

                move || {
                    if let Some(window) = window_weak.upgrade() {
                        window.set_stats(slintimpl::ModelRc::new(slintimpl::VecModel::from(Self::player_stats_views())));
                    }
                }
            });

            // Beat Saber: the exit button quits the game (FadeOutInstant, Application.Quit).
            window.on_quit_clicked(|| {
                crate::scene::request_quit();
            });

            window
        });

        let main_menu_window = model_reg.create(window_param);
        main_menu_window.set_visible_animated(!in_solo);
        set_screen_size(&main_menu_window, 1600, 800); // MainScreen 160 x 80 units.
        place_on_screen_cylinder(&main_menu_window, 0.0, SCREEN_HEIGHT);
        main_menu_window
    }

    // Audio latency settings (see audio/latency.rs):
    // - Beat Saber's VisualMetronome with its sound, while "Audiolatenz überschreiben" is on and the
    //   tab SPIELEROPTIONEN of the level selection is shown (AudioLatencyViewController.RefreshVisuals),
    // - the tap test "Latenz messen": clicks at 100 BPM, the trigger presses are compared with the
    //   clicks, the result is applied after a confirmation ("ANWENDEN"),
    // - the latency reported by the sound system (shown every 0.5 s).
    fn update_latency(&self, latency: &mut LatencyCalibration, scene_input: &SceneInput, dt: f32) {
        let settings = Settings::get();
        let gain = SFX_GAIN * settings.sfx_volume * settings.volume;
        let requests = {
            let mut shared = self.latency_ui_mutex.lock().unwrap();
            let tab = shared.tab;
            (std::mem::take(&mut shared.requests), tab)
        };
        let (requests, tab) = requests;
        let shown = self.settings_window.is_visible() && self.settings_mode.get() == 0 && tab == 1;

        for request in requests {
            match request.as_str() {
                "start" if latency.test_opt.is_none() => {
                    latency.metronome_opt = None;
                    let clicks = tap_click_times();
                    let (track, handle) = ClickTrack::once(&clicks, gain);
                    let ts = self.audio_engine.add(track);
                    latency.test_opt = Some(TapTest { _handle: handle, ts, clicks, taps: Vec::new() });
                    latency.result_opt = None;
                    latency.failed = false;
                    latency.prev_click = [true; 2]; // A press is only counted after a release.
                },
                "apply" => {
                    if let Some(result) = latency.result_opt.take() {
                        Settings::update(|settings| {
                            settings.audio_latency_override = true;
                            settings.audio_latency = result.latency;
                        });

                        self.ui_loop.add_callback({
                            let window_weak = self.settings_window.as_weak::<SettingsWindow>();

                            move || {
                                if let Some(window) = window_weak.upgrade() {
                                    window.set_audio_latency_override(true);
                                    Self::update_settings_texts(&window, &Settings::get());
                                }
                            }
                        });
                    }
                },
                "cancel" => {
                    latency.result_opt = None;
                    latency.failed = false;
                },
                _ => (),
            }
        }

        // Tap test: presses (trigger of either hand), end after the last click.

        if let Some(test) = &mut latency.test_opt {
            let poses = [scene_input.pose_l_opt, scene_input.pose_r_opt];
            for (hand, pose_opt) in poses.iter().enumerate() {
                let click = pose_opt.is_some_and(|pose| pose.get_click());
                if click && !latency.prev_click[hand] && let Some(time) = test.ts.get_timestamp() {
                    test.taps.push(time);
                }
                latency.prev_click[hand] = click;
            }

            let last = test.clicks.last().copied().unwrap_or(0.0);
            if test.ts.get_timestamp().is_some_and(|time| time > last + 0.8) {
                match analyze_taps(&test.clicks, &test.taps, TAP_SKIP) {
                    Some(result) => latency.result_opt = Some(result),
                    None => latency.failed = true,
                }
                latency.test_opt = None;
            }
        }

        // Metronome (sound and visual) while shown with the override, not during the tap test.

        let metronome = shown && settings.audio_latency_override && latency.test_opt.is_none();
        if metronome && latency.metronome_opt.is_none() {
            let (track, handle) = ClickTrack::metronome(VisualMetronome::INTERVAL as f64, gain);
            let ts = self.audio_engine.add(track);
            latency.metronome_opt = Some((handle, ts));
            latency.visual = VisualMetronome::new();
        } else if !metronome {
            latency.metronome_opt = None;
        }

        if let Some((_, ts)) = &latency.metronome_opt && let Some(time) = ts.get_timestamp() {
            // zeroOffset: the latency of the song time (VisualMetronome.set_zeroOffset, no tick in that frame).
            let zero_offset = settings.effective_audio_latency();
            let dont_tick = zero_offset != latency.zero_offset;
            latency.zero_offset = zero_offset;

            let (pos, size) = latency.visual.update(time as f32, zero_offset, dt, dont_tick);

            self.ui_loop.add_callback({
                let window_weak = self.settings_window.as_weak::<SettingsWindow>();

                move || {
                    if let Some(window) = window_weak.upgrade() {
                        window.set_metronome_pos(pos);
                        window.set_metronome_w(size.0);
                        window.set_metronome_h(size.1);
                    }
                }
            });
        }

        // Texts: tap test state, latency of the sound system.

        let (state, text) = if let Some(test) = &latency.test_opt {
            (1, format!("Drücke den Trigger bei jedem Klick ({}/{})", test.taps.len().min(TAP_CLICKS), TAP_CLICKS))
        } else if let Some(result) = &latency.result_opt {
            (2, format!("Gemessen: {} ms ({} Klicks)", (result.latency * 1000.0).round() as i32, result.used))
        } else if latency.failed {
            (3, "Zu wenige Treffer, bitte erneut messen".to_string())
        } else {
            (0, String::new())
        };

        let now = std::time::Instant::now();
        let system_due = latency.last_system_push.is_none_or(|last| now.duration_since(last).as_secs_f32() >= 0.5);
        let text_changed = text != latency.last_text;

        if system_due || text_changed {
            latency.last_text = text.clone();
            if system_due {
                latency.last_system_push = Some(now);
            }

            let system_text = match reported_latency() {
                Some(value) if settings.audio_latency_auto => format!("Soundsystem: {} ms, wird ausgeglichen", (value * 1000.0).round() as i32),
                Some(value) => format!("Soundsystem: {} ms, nicht ausgeglichen", (value * 1000.0).round() as i32),
                None => "Soundsystem: Latenz unbekannt".to_string(),
            };

            self.ui_loop.add_callback({
                let window_weak = self.settings_window.as_weak::<SettingsWindow>();

                move || {
                    if let Some(window) = window_weak.upgrade() {
                        window.set_latency_test_state(state);
                        window.set_latency_test_text(text.into());
                        window.set_audio_latency_system_text(system_text.into());
                        Self::update_settings_texts(&window, &Settings::get()); // The effective latency follows the system value.
                    }
                }
            });
        }
    }

    // Left screen: gameplay setup of the level selection (0) or the settings of the main menu (1).
    // Starts the present (shown) or dismiss animation of the keyboard modal (VirtualKeyboardWindow).
    fn set_vkbd_shown(&self, shown: bool) {
        self.ui_loop.add_callback({
            let window_weak = self.vkbd_window.as_weak::<VirtualKeyboardWindow>();

            move || {
                if let Some(window) = window_weak.upgrade() {
                    window.set_shown(shown);
                }
            }
        });
    }

    fn set_settings_mode(&self, mode: i32) {
        self.settings_mode.set(mode);

        self.ui_loop.add_callback({
            let window_weak = self.settings_window.as_weak::<SettingsWindow>();

            move || {
                if let Some(window) = window_weak.upgrade() {
                    window.set_mode(mode);
                }
            }
        });
    }

    // Results -> level selection.
    fn leave_results(&self, inner: &mut Inner) {
        inner.results_fx.lights.set_preset(MenuLightsPreset::Default, true, LIGHTS_TRANSITION);
        self.results_window.set_visible_back(false);
        self.search_window.set_visible_back(true);
        self.leaderboard_window.set_visible_back(true);
        self.settings_window.set_visible_back(true);
    }

    // Main menu: SOLO shows the level selection with the player settings, EINSTELLUNGEN
    // shows/hides the settings next to the main menu, the back button of the level selection
    // returns to the main menu.
    #[inline(never)]
    fn handle_main_menu(&self) {
        match self.main_menu_rx.try_recv() {
            Ok(msg) => {
                match msg {
                    MainMenuMessage::Solo => {
                        self.main_menu_window.set_visible_animated(false);
                        self.search_window.set_visible_animated(true);
                        self.leaderboard_window.set_visible_animated(true);
                        self.settings_window.set_visible_animated(true);
                        self.set_settings_mode(0);

                        self.ui_loop.add_callback({
                            let window_weak = self.search_window.as_weak::<SearchWindow>();

                            move || {
                                if let Some(window) = window_weak.upgrade() {
                                    window.invoke_solo_entered();
                                }
                            }
                        });
                    },
                    MainMenuMessage::Settings => {
                        let open = !self.settings_window.is_visible();
                        if open {
                            self.settings_window.set_visible_animated(true);
                        } else {
                            self.settings_window.set_visible_back(false); // Dismissed.
                        }
                        self.set_settings_mode(1);

                        self.ui_loop.add_callback({
                            let window_weak = self.main_menu_window.as_weak::<MainMenuWindow>();

                            move || {
                                if let Some(window) = window_weak.upgrade() {
                                    window.set_settings_open(open);
                                }
                            }
                        });
                    },
                    MainMenuMessage::Back => {
                        self.search_window.set_visible_back(false);
                        self.leaderboard_window.set_visible_back(false);
                        self.settings_window.set_visible_back(false);
                        self.main_menu_window.set_visible_back(true);

                        self.ui_loop.add_callback({
                            let window_weak = self.main_menu_window.as_weak::<MainMenuWindow>();

                            move || {
                                if let Some(window) = window_weak.upgrade() {
                                    window.set_settings_open(false);
                                }
                            }
                        });
                    },
                }
            },
            Err(e) => {
                assert!(matches!(e, TryRecvError::Empty));
            },
        }
    }

    fn get_difficulty_str(difficulty: SongDifficulty) -> &'static str {
        match difficulty {
            SongDifficulty::Easy => "EASY",
            SongDifficulty::Normal => "NORMAL",
            SongDifficulty::Hard => "HARD",
            SongDifficulty::Expert => "EXPERT",
            SongDifficulty::ExpertPlus => "EXPERT+",
        }
    }

    // Selects a level of the list (e.g. the level played before) with the characteristic and
    // difficulty (or the next lower one), and scrolls it into view.
    fn select_level(window: &SearchWindow, download_url: &str, characteristic_name: &str, difficulty_int: i32) {
        let Some(item_index) = window.get_items().iter().position(|item| item.download_url.as_str() == download_url) else {
            return;
        };

        window.invoke_select(item_index as i32);

        let (characteristic_index, difficulty_index) = Self::find_selection(&window.get_detail_item(), characteristic_name, difficulty_int);
        window.set_characteristic_index(characteristic_index as i32);
        window.set_difficulty_index(difficulty_index as i32);

        window.set_scroll_item(item_index as i32);
        window.set_scroll_serial(window.get_scroll_serial() + 1);
    }

    // Beat Saber StandardLevelDetailViewController.HandleDidChangeDifficultyBeatmap: the
    // characteristic and difficulty chosen by the player are stored (PlayerData).
    fn store_selection(window: &SearchWindow) {
        if let Some((characteristic_name, difficulty_int)) = Self::get_selection(window) {
            Settings::update(|settings| {
                settings.last_characteristic = characteristic_name;
                settings.last_difficulty = difficulty_int;
            });
        }
    }

    // Selected (characteristic name, difficulty) of the level details.
    fn get_selection(window: &SearchWindow) -> Option<(String, i32)> {
        let characteristic = window.get_detail_item().characteristics.row_data(usize::try_from(window.get_characteristic_index()).ok()?)?;
        let difficulty_int = characteristic.difficulty_ints.row_data(usize::try_from(window.get_difficulty_index()).ok()?)?;

        Some((characteristic.name.to_string(), difficulty_int))
    }

    // (characteristic index, difficulty index) of a level for the previous selection.
    fn find_selection(item: &SearchWindowItem, characteristic_name: &str, difficulty_int: i32) -> (usize, usize) {
        let characteristic_index = item.characteristics.iter().position(|characteristic| characteristic.name.as_str() == characteristic_name).unwrap_or(0);
        let characteristic = item.characteristics.row_data(characteristic_index).unwrap_or_default();

        (characteristic_index, Self::find_difficulty(&characteristic, difficulty_int))
    }

    // Index of the difficulty, or of the next lower one (the lowest, if there is no lower one).
    fn find_difficulty(characteristic: &SearchWindowCharacteristic, difficulty_int: i32) -> usize {
        let difficulty_ints: Vec<_> = characteristic.difficulty_ints.iter().collect();

        closest_difficulty_index(&difficulty_ints, difficulty_int)
    }

    // Stats of a difficulty like in the level details of Beat Saber (German number format).
    fn create_stats(notes: usize, walls: usize, bombs: usize, nps_opt: Option<f32>) -> SearchWindowStats {
        SearchWindowStats {
            nps: nps_opt.filter(|nps| *nps > 0.0).map_or_else(String::new, |nps| format!("{:.2}", nps).replace('.', ",")).into(),
            notes: notes.to_string().into(),
            walls: walls.to_string().into(),
            bombs: bombs.to_string().into(),
        }
    }

    // "m:ss" -> seconds
    fn update_practice_texts(window: &SearchWindow, start: f32) {
        let seconds = start.round() as i32;
        window.set_practice_start_text(format!("{}:{:02}", seconds / 60, seconds % 60).into());
        window.set_practice_speed_text(format!("{} %", (Settings::get().practice_speed * 100.0).round() as i32).into());
    }

    fn parse_duration(duration: &str) -> Option<f32> {
        let (minutes, seconds) = duration.split_once(':')?;
        let duration = minutes.trim().parse::<f32>().ok()? * 60.0 + seconds.trim().parse::<f32>().ok()?;
        (duration > 0.0).then_some(duration)
    }

    // Letter index (like in Beat Saber): the first level of each starting letter of the titles,
    // other characters as "#".
    fn get_letters(items: &[SearchWindowItem]) -> Vec<SearchWindowLetter> {
        let mut letters: Vec<SearchWindowLetter> = Vec::new();

        for (index, item) in items.iter().enumerate() {
            let letter = match item.title.chars().next().map(|c| c.to_uppercase().next().unwrap_or(c)) {
                Some(c) if c.is_alphabetic() => c.to_string(),
                _ => "#".to_string(),
            };

            if !letters.iter().any(|entry| entry.letter.as_str() == letter) {
                letters.push(SearchWindowLetter {
                    letter: letter.into(),
                    index: index as i32,
                });
            }
        }

        if letters.len() < 2 {
            letters.clear();
        }
        letters
    }

    fn create_local_item(local_song: &LocalSong, empty_img: &slintimpl::Image, favorites: &[String]) -> SearchWindowItem {
        // Local songs are referenced by file URLs: SongZipRequest and LocalSongAudioRequest load them from disk.

        let duration = local_song.get_duration_opt().map_or_else(|| "-".to_string(), |duration| {
            let duration = duration.round() as u32;
            format!("{}:{:02}", duration / 60, duration % 60)
        });

        let bpm = local_song.get_bpm_opt().map_or_else(|| "-".to_string(), |bpm| format!("{:.0}", bpm));
        let url = local_song.get_url().as_str();
        let favorite = favorites.iter().any(|favorite_url| favorite_url == url);

        // TODO: all characteristics of the song, once LocalSong provides them.
        let difficulties = local_song.get_difficulties();
        let characteristics = if difficulties.is_empty() { Vec::new() } else { vec![Self::create_characteristic(CHAR_STANDARD, difficulties, Vec::new())] };

        let mut item = Self::create_item(local_song.get_name(), local_song.get_title(), local_song.get_author(), local_song.get_level_author(), empty_img, &duration, &bpm, "-", url, url, characteristics, true, favorite);

        // Own maps can be deleted and added to playlists (not the music packs, like in Beat Saber).

        let own = local_song.get_pack_opt().is_none();
        item.key = local_song.get_key_opt().unwrap_or_default().into();
        item.can_delete = own;
        item.can_playlist = own;
        item
    }

    // Playlists of a BeatSaver user (mode 1 of the BeatSaver tab).
    fn set_bs_playlists(window: &SearchWindow, rows: Vec<SearchWindowBsPlaylist>) {
        let model = window.get_bs_playlists();
        if let Some(model) = model.as_any().downcast_ref::<slintimpl::VecModel<SearchWindowBsPlaylist>>() {
            model.set_vec(rows);
        }
    }

    fn update_bs_recent_users(window: &SearchWindow) {
        let users: Vec<slint::SharedString> = Settings::get().beatsaver_users.iter().map(|user| user.as_str().into()).collect();
        window.set_bs_recent_users(slintimpl::ModelRc::new(slintimpl::VecModel::from(users)));
    }

    fn set_bs_playlist_img(window: &SearchWindow, index: usize, img_raw: &ImageResponse) {
        let width = img_raw.get_width();
        let height = img_raw.get_height();

        if width > 0 && height > 0 {
            let mut buf = slintimpl::SharedPixelBuffer::<slintimpl::Rgba8Pixel>::new(width, height);
            buf.make_mut_bytes().copy_from_slice(img_raw.get_data());

            let model = window.get_bs_playlists();

            if let Some(mut row) = model.row_data(index) {
                row.cover_img = slintimpl::Image::from_rgba8(buf);
                row.has_cover = true;
                model.set_row_data(index, row);
            }
        }
    }

    // Info line of a playlist: number of maps and the owner (curator, if curated).
    fn get_bs_playlist_info(playlist: &BeatSaverPlaylist) -> String {
        let mut info = vec![match playlist.get_total_maps() {
            1 => "1 Song".to_string(),
            count => format!("{} Songs", count),
        }];

        if let Some(owner) = &playlist.owner && !owner.name.is_empty() {
            info.push(format!("von {}", owner.name));
        }
        if let Some(curator) = &playlist.curator && !curator.name.is_empty() {
            info.push(format!("kuratiert von {}", curator.name));
        }

        info.join(" · ")
    }

    // Looks up the user and shows a page of their playlists (with covers).
    fn submit_user_playlists(window: &SearchWindow, user: String, empty_message: &str, net_manager_exec: &NetManagerExecutor<UILoop>, handles_mutex_weak: &ArcWeak<Mutex<Vec<Handle>>>) -> Option<Handle> {
        if user.is_empty() {
            window.set_mode(SearchWindowMode::Message);
            window.set_loading(false);
            window.set_message(empty_message.into());
            return None;
        }

        let page = window.get_page().max(0) as u32;
        let empty_message = format!("{} hat keine öffentlichen Playlists{}.", user, if page > 0 { " auf dieser Seite" } else { "" });

        window.set_mode(SearchWindowMode::Message);
        window.set_loading(true); // LoadingControl.ShowLoading
        window.set_message("Suche ...".into());

        Some(net_manager_exec.submit(BeatSaverUserPlaylistsRequest::new(&user, page), {
            let net_manager_exec = net_manager_exec.clone();
            let window_weak = window.as_weak();
            let handles_mutex_weak = handles_mutex_weak.clone();

            move |r| {
                let Some(window) = window_weak.upgrade() else {
                    return;
                };

                let r = match r {
                    Ok(r) => r,
                    Err(e) => {
                        window.set_mode(SearchWindowMode::Message);
                        window.set_loading(false);
                        window.set_message(e.to_string().into());
                        if let Some(secs) = e.retry_after() {
                            Self::retry_search(&window, secs);
                        }
                        return;
                    },
                };

                window.set_has_more(r.playlists.len() >= PLAYLISTS_PAGE_SIZE);
                window.set_list_title(format!("Playlists: {}", r.user.name).into());

                let empty_img = slintimpl::Image::from_rgba8(slintimpl::SharedPixelBuffer::new(1, 1));
                let rows: Vec<_> = r.playlists.iter().map(|playlist| SearchWindowBsPlaylist {
                    name: playlist.name.as_str().into(),
                    info: Self::get_bs_playlist_info(playlist).into(),
                    cover_img: empty_img.clone(),
                    has_cover: false,
                }).collect();
                let covers: Vec<_> = r.playlists.iter().enumerate().filter_map(|(index, playlist)| playlist.get_cover_url().map(|url| (index, url.clone()))).collect();

                {
                    let mut bs_state = BS_STATE.lock().unwrap();
                    bs_state.user_name = r.user.name.clone();
                    bs_state.playlists = r.playlists;
                }

                if rows.is_empty() {
                    Self::set_bs_playlists(&window, rows);
                    window.set_mode(SearchWindowMode::Message);
                    window.set_loading(false);
                    window.set_message(empty_message.into());
                    return;
                }

                Self::set_bs_playlists(&window, rows);
                window.set_mode(SearchWindowMode::Item);

                let Some(handles_mutex) = handles_mutex_weak.upgrade() else {
                    return;
                };
                let mut handles = handles_mutex.lock().unwrap();

                for (index, url) in covers {
                    handles.push(net_manager_exec.submit(ImageRequest::new(url), {
                        let window_weak = window.as_weak();

                        move |r| {
                            if let Ok(img_raw) = r && let Some(window) = window_weak.upgrade() {
                                Self::set_bs_playlist_img(&window, index, &img_raw);
                            }
                        }
                    }));
                }
            }
        }))
    }

    // Shows a page of the maps of a BeatSaver playlist (like the results of the map search).
    fn submit_bs_playlist(window: &SearchWindow, id: u64, empty_message: &str, net_manager_exec: &NetManagerExecutor<UILoop>, handles_mutex_weak: &ArcWeak<Mutex<Vec<Handle>>>) -> Handle {
        let page = window.get_page().max(0) as u32;
        let empty_message = empty_message.to_string();

        net_manager_exec.submit(BeatSaverPlaylistRequest::new(id, page), {
            let net_manager_exec = net_manager_exec.clone();
            let window_weak = window.as_weak();
            let handles_mutex_weak = handles_mutex_weak.clone();

            move |r| {
                let Some(window) = window_weak.upgrade() else {
                    return;
                };

                match r {
                    Ok(r) => {
                        window.set_has_more(r.maps.len() >= PLAYLIST_MAPS_PAGE_SIZE);
                        window.set_list_title(format!("Playlist: {}", r.playlist.name).into());

                        let entries: Vec<_> = r.maps.iter().map(RemoteEntry::Song).collect();

                        if let Some(handles_mutex) = handles_mutex_weak.upgrade() {
                            let mut handles = handles_mutex.lock().unwrap();
                            Self::set_remote_items(&window, 0, &entries, &net_manager_exec, &mut handles);
                        }

                        if window.get_items().row_count() == 0 {
                            window.set_mode(SearchWindowMode::Message);
                            window.set_loading(false);
                            window.set_message(empty_message.into());
                        }
                    },
                    Err(e) => {
                        window.set_mode(SearchWindowMode::Message);
                        window.set_loading(false);
                        window.set_message(e.to_string().into());
                        if let Some(secs) = e.retry_after() {
                            Self::retry_search(&window, secs);
                        }
                    },
                }
            }
        })
    }

    // Search while typing on the keyboard: only after DEBOUNCE without a further key (every
    // key used to start a search, which made BeatSaver answer "429 Too Many Requests").
    fn search_debounced<F: Fn() + Send + Sync + ?Sized + 'static>(window: &SearchWindow, search: &Arc<F>) {
        let generation = SEARCH_DEBOUNCE.bump();
        let window_weak = window.as_weak();
        let search = Arc::clone(search);

        slint::Timer::single_shot(DEBOUNCE, move || {
            if SEARCH_DEBOUNCE.is_current(generation) && window_weak.upgrade().is_some() {
                search();
            }
        });
    }

    // BeatSaver's rate limit: the search is repeated after secs, unless another search was started
    // meanwhile.
    fn retry_search(window: &SearchWindow, secs: u64) {
        let generation = SEARCH_DEBOUNCE.current();
        let window_weak = window.as_weak();

        slint::Timer::single_shot(std::time::Duration::from_secs(secs.max(1)), move || {
            if SEARCH_DEBOUNCE.is_current(generation) && let Some(window) = window_weak.upgrade() {
                window.invoke_refresh();
            }
        });
    }

    fn set_cover_img(window: &SearchWindow, item_index: usize, img_raw: &ImageResponse) {
        let width = img_raw.get_width();
        let height = img_raw.get_height();

        if width > 0 && height > 0 {
            let mut buf = slintimpl::SharedPixelBuffer::<slintimpl::Rgba8Pixel>::new(width, height);
            let buf_raw = buf.make_mut_bytes();
            buf_raw.copy_from_slice(img_raw.get_data());
            let img = slintimpl::Image::from_rgba8(buf);

            // Update model.

            let model = window.get_items();

            if let Some(mut item) = model.row_data(item_index) {
                item.cover_img = img;
                model.set_row_data(item_index, item);
            }
        }
    }

    fn update_item(window: &SearchWindow, state: &mut SearchState, op: UpdateItemOp) {
        let model = window.get_items();

        match op {
            UpdateItemOp::Clear => {
                if let Some(active_info) = &state.active_info_opt {
                    let item_index = active_info.item_index;
                    let mut item = model.row_data(item_index).expect("Item expected");

                    item.active = false;
                    item.preview_active = false;

                    model.set_row_data(item_index, item);

                    state.active_info_opt = None;
                }
            },
            UpdateItemOp::Active(item_index) => {
                let mut item = model.row_data(item_index).expect("Item expected");

                item.active = true;
                item.preview_active = true;

                model.set_row_data(item_index, item);

                state.active_info_opt = Some(ActiveInfo {
                    item_index,
                    preview_active: true,
                });
            },
            UpdateItemOp::PreviewStop => {
                let active_info = state.active_info_opt.as_mut().expect("Active expected");
                let item_index = active_info.item_index;
                let mut item = model.row_data(item_index).expect("Item expected");

                item.preview_active = false;

                model.set_row_data(item_index, item);

                active_info.preview_active = false;
            },
        }
    }
}

impl Scene for Menu {
    fn update(&self, scene_mgr: &SceneManager, scene_input: &SceneInput) {
        crate::output::set_gameplay_active(false); // Foveated rendering level (gameplay or menu).

        let inner = &mut *self.inner.borrow_mut();

        // Remember the head height for the "MESSEN" button of the settings window.

        if let Some(head_pos) = &scene_input.head_pos_opt {
            *self.head_height_mutex.lock().unwrap() = Some(head_pos.z);
        }

        // Menu music and song previews (Beat Saber's SongPreviewPlayer.Update), the volume setting
        // is read again every 30 frames.

        let now = std::time::Instant::now();
        let dt = inner.last_update_opt.map_or(0.0, |last| now.duration_since(last).as_secs_f32().min(0.1));
        inner.last_update_opt = Some(now);

        // Menu environment: lights and the dust around the head (Beat Saber: DustPS is a child of
        // the menu camera, its particles stay in the world).

        if let Some(env) = &mut inner.env_opt {
            inner.env_time += dt;
            if let Some(head_pos) = &scene_input.head_pos_opt {
                env.set_particle_origin(*head_pos);
            }
            env.update(inner.env_time);
        }

        // Audio latency settings: metronome, tap test (may mute the menu music, see below).

        self.update_latency(&mut inner.latency, scene_input, dt);

        if inner.volume_check == 0 || inner.latency.plays() {
            let settings = Settings::get();
            inner.preview_player.set_main_volume(if inner.latency.plays() { 0.0 } else { settings.volume });
            inner.preview_player.set_ambient_volume_scale(settings.menu_music_volume);
            inner.volume_check = 30;
        }
        inner.volume_check -= 1;

        // Deselection (the pack is shown) or leaving the level list: Beat Saber CrossfadeToDefault.

        if std::mem::take(&mut self.search_window_state_mutex.lock().unwrap().to_default) {
            inner.preview_player.crossfade_to_default();
        }

        let preview_ended_opt = inner.preview_player.update(dt);

        // Results: menu lights, fireworks and their sounds.

        Self::update_results_fx(&mut inner.results_fx, &self.floor, &self.fog_ring, &self.audio_engine, dt, scene_input);

        // Handle UI events.

        let windows = &[&self.vkbd_window, &self.leaderboard_window, &self.search_window, &self.results_window, &self.settings_window, &self.main_menu_window];

        if inner.latency.test_opt.is_some() {
            // Tap test: the trigger presses are taps, the windows get no clicks.
            let pose_l_opt = scene_input.pose_l_opt.map(NoClickPose);
            let pose_r_opt = scene_input.pose_r_opt.map(NoClickPose);
            let no_click_input = SceneInput {
                pose_l_opt: pose_l_opt.as_ref().map(|pose| pose as &dyn ScenePose),
                pose_r_opt: pose_r_opt.as_ref().map(|pose| pose as &dyn ScenePose),
                head_pos_opt: scene_input.head_pos_opt,
                head_rot_opt: scene_input.head_rot_opt,
                display_instant_opt: scene_input.display_instant_opt,
                focused: scene_input.focused,
            };
            scene_mgr.get_ui_subr().update(&self.saber_l, &self.saber_r, &self.pointer, &self.laser, &self.cursor, windows, &no_click_input);
        } else {
            scene_mgr.get_ui_subr().update(&self.saber_l, &self.saber_r, &self.pointer, &self.laser, &self.cursor, windows, scene_input);
        }

        // Smoke.

        if let Some(smoke) = inner.smoke_opt.as_mut() {
            smoke.update(dt);
        }

        // The flickering E of the logo: Beat Saber's 3D logo (imported), it replaces the 2D logo of
        // the main menu window (Beat Saber shows only the 3D logo above the screens).

        if let Some(logo_fx) = inner.logo_fx_opt.as_mut() {
            if let Some(on) = logo_fx.update(dt) && let Some(env) = &inner.env_opt {
                env.set_flicker_on(on);
            }

            if !inner.logo_2d_hidden {
                inner.logo_2d_hidden = true;
                self.ui_loop.add_callback({
                    let window_weak = self.main_menu_window.as_weak::<MainMenuWindow>();

                    move || {
                        if let Some(window) = window_weak.upgrade() {
                            window.set_has_logo(false);
                            window.set_has_logo_e_off(false);
                        }
                    }
                });
            }
        } else if let Some(on) = inner.logo_flicker.update(dt) {
            self.ui_loop.add_callback({
                let window_weak = self.main_menu_window.as_weak::<MainMenuWindow>();

                move || {
                    if let Some(window) = window_weak.upgrade() {
                        window.set_logo_e_on(on);
                    }
                }
            });
        }

        // Click sound of the buttons.

        if scene_mgr.get_ui_subr().take_clicks() > 0 {
            inner.ui_click.play(&self.audio_engine);
        }

        // Keyboard modal: the level selection below is dimmed (animateParentCanvas), the keyboard
        // is hidden at the end of its dismiss animation.

        if let Some((shown, start)) = inner.vkbd_modal_opt {
            let elapsed = start.elapsed().as_secs_f32();
            self.search_window.set_opacity(modal_parent_alpha(shown, elapsed));
            if !shown && elapsed >= MODAL_DISMISS_DURATION {
                self.vkbd_window.set_visible(false);
                self.search_window.set_opacity(1.0);
                inner.vkbd_modal_opt = None;
            }
        }

        // Handle virtual keyboard.

        match self.vkbd_window_rx.try_recv() {
            Ok(msg) => {
                match msg {
                    VirtualKeyboardMessage::Open => {
                        // Show keyboard (Beat Saber: ModalView.Show with the present animation).

                        self.vkbd_window.set_visible(true);
                        self.set_vkbd_shown(true);
                        inner.vkbd_modal_opt = Some((true, std::time::Instant::now()));
                    },
                    VirtualKeyboardMessage::Close => {
                        // Hide keyboard (ModalView.Hide: dismiss animation, then hidden).

                        self.set_vkbd_shown(false);
                        inner.vkbd_modal_opt = Some((false, std::time::Instant::now()));
                    },
                }
            },
            Err(e) => {
                assert!(matches!(e, TryRecvError::Empty));
            },
        }

        // The level couldn't be loaded: back to the level selection.

        if let Some(e) = scene_mgr.take_load_error() {
            if self.results_window.is_visible() {
                self.leave_results(inner);
            }

            self.ui_loop.add_callback({
                let vkbd_window_weak = self.vkbd_window.as_weak::<VirtualKeyboardWindow>();
                let search_window_weak = self.search_window.as_weak::<SearchWindow>();

                move || {
                    let vkbd_window_opt = vkbd_window_weak.upgrade();
                    let search_window_opt = search_window_weak.upgrade();
                    if vkbd_window_opt.is_none() || search_window_opt.is_none() {
                        return;
                    }
                    let vkbd_window = vkbd_window_opt.unwrap();
                    let search_window = search_window_opt.unwrap();

                    search_window.set_mode(SearchWindowMode::Item);
                    search_window.set_detail_message(e.into());

                    // TODO: Refactor to use a single set_input_enabled implementation.
                    vkbd_window.set_input_enabled(true);
                    search_window.set_input_enabled(true);
                }
            });
        }

        // Poll for messages from search window.

        match self.search_window_rx.try_recv() {
            Ok(msg) => {
                match msg {
                    SearchMessage::PreviewStart(asset_file, segment_opt, music_volume, serial) => {
                        // TODO: At the moment we can't start preview directly on the UI thread,
                        // as the AudioEngineRc is Rc and not Arc. 
                        // TODO: Use Content-Type from response to avoid format guess?

                        // Only the preview of the selected level (a newer selection or a deselection
                        // might have happened meanwhile).

                        if serial == self.search_window_state_mutex.lock().unwrap().preview_serial {
                            // Local songs: the preview part like Beat Saber, else the whole file.
                            let (start, duration) = segment_opt.unwrap_or((0.0, -1.0));
                            inner.preview_player.crossfade_to_preview(asset_file, serial, music_volume, start, duration);
                        }
                    },
                    SearchMessage::GameStart(asset_mgr, song_info, beatmap_info_index, practice_opt) => {
                        let param = GameParam::new(asset_mgr, song_info, beatmap_info_index, #[cfg(feature = "test")] false);
                        let param = match practice_opt {
                            Some((start, speed)) => param.with_practice_settings(start, speed),
                            None => param,
                        };

                        scene_mgr.start_transition(TRANSITION_START_LEVEL, param);
                    },
                    #[cfg(feature = "test")]
                    SearchMessage::TestStart => {
                        *LAST_LEVEL.lock().unwrap() = None; // No level of the level selection.

                        let song_info = SongInfo::test(Arc::clone(&self.asset_mgr));
                        scene_mgr.start_transition(TRANSITION_START_LEVEL, GameParam::new(Arc::clone(&self.asset_mgr), song_info, 0, true));
                    },
                }
            },
            Err(e) => {
                assert!(matches!(e, TryRecvError::Empty));
            },
        }

        // Main menu: SOLO shows the level selection with the player settings, EINSTELLUNGEN
        // shows/hides the settings next to the main menu, the back button of the level selection
        // returns to the main menu.

        self.handle_main_menu();

        // Results: "FORTFAHREN" shows the level selection, the restart button plays the level again.

        match self.results_window_rx.try_recv() {
            Ok(msg) => {
                let game_param_opt = match msg {
                    ResultsMessage::Continue => None,
                    ResultsMessage::Restart => self.restart_opt.as_ref().and_then(|restart| {
                        SongInfo::load(Arc::clone(&restart.asset_mgr)).ok().map(|song_info| GameParam::new(Arc::clone(&restart.asset_mgr), song_info, restart.beatmap_info_index, #[cfg(feature = "test")] false).with_practice(restart.practice).with_practice_start_speed(restart.practice, restart.practice_start, restart.practice_speed))
                    }),
                };

                // ResultsViewController: the fireworks stop (ContinueButtonPressed, DidDeactivate);
                // SoloFreePlayFlowCoordinator: the default menu lights again, animated on continue,
                // at once on restart.

                inner.results_fx.stop_fireworks();

                match game_param_opt {
                    Some(game_param) => {
                        inner.results_fx.lights.set_preset(MenuLightsPreset::Default, false, LIGHTS_TRANSITION);
                        scene_mgr.start_transition(TRANSITION_START_LEVEL, game_param);
                    },
                    None => self.leave_results(inner),
                }
            },
            Err(e) => {
                assert!(matches!(e, TryRecvError::Empty));
            },
        }

        // End of a song preview (the menu music follows): the play icon of the level is removed.

        if let Some(preview_serial) = preview_ended_opt {
            self.ui_loop.add_callback({
                let search_window_state_mutex = Arc::clone(&self.search_window_state_mutex);
                let window_weak = self.search_window.as_weak::<SearchWindow>();

                move || {
                    let window_opt = window_weak.upgrade();
                    if window_opt.is_none() {
                        return;
                    }
                    let window = window_opt.unwrap();

                    let mut search_window_state = search_window_state_mutex.lock().unwrap();
                    if search_window_state.preview_serial == preview_serial && search_window_state.active_info_opt.is_some() {
                        Self::update_item(&window, &mut search_window_state, UpdateItemOp::PreviewStop);
                    }
                }
            });
        }
    }

    fn get_rg(&self) -> &RenderGraph {
        &self.rg
    }
}

// sRGB color <-> hue [deg], saturation, value (0..1), for the color scheme editor.
// Beat Saber LevelFilteringNavigationController.SetupBeatmapLevelPacks: the enabled level
// categories start with the music packs (LevelCategory 1), Setup selects the first one when
// no start state is given (SOLO from the main menu). Without official packs the own levels.
fn solo_start_tab(has_packs: bool) -> i32 {
    if has_packs { TAB_PACKS } else { TAB_CUSTOM }
}

// Pack of a tab: the requested one (pack index, then the last one of the tab), if it can be
// selected, otherwise the first selectable pack of the tab (Beat Saber
// LevelFilteringNavigationController.ShowPacksInSecondChildController: index 0 when
// _levelPackIdToBeSelectedAfterPresent is not set).
fn choose_pack_index(requested: &[i32], tab_packs: &[usize], selectable: impl Fn(&usize) -> bool) -> Option<usize> {
    requested.iter()
        .filter_map(|pack_index| usize::try_from(*pack_index).ok())
        .find(|pack_index| selectable(pack_index))
        .or_else(|| tab_packs.iter().copied().find(|pack_index| selectable(pack_index)))
}

fn rgb_to_hsv(c: [f32; 3]) -> (f32, f32, f32) {
    let [r, g, b] = c.map(|x| x.clamp(0.0, 1.0));
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;

    let h = if d <= 0.0 {
        0.0
    } else if max == r {
        60.0 * ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };

    (h, if max > 0.0 { d / max } else { 0.0 }, max)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = v - c;

    let (r, g, b) = match (h.rem_euclid(360.0) / 60.0) as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };

    [r + m, g + m, b + m]
}

// Beat Saber's screens: MenuCore UI/ScreenSystem (scale 1.5) / ScreenContainer (local z 2.9,
// anchored y 0.85, scale 0.02, CurvedCanvasSettings._radius 140 units), so a UI unit is
// 0.02 * 1.5 = 0.03 m; the screens are 4.35 m in front of the player, their centers 1.275 m high,
// bent on a cylinder of 4.2 m. MainScreen 160 x 80 units, LeftScreen/RightScreen 120 x 80 units
// at x -140/+140 units. The windows here have 10 px per unit (e.g. the main menu 1600 x 800 px).
const SCREEN_UNIT: f32 = 0.02 * 1.5; // [m]
const SCREEN_DIST: f32 = 2.9 * 1.5; // [m]
const SCREEN_CURVE_RADIUS: f32 = 140.0 * SCREEN_UNIT; // [m]
const SCREEN_HEIGHT: f32 = 0.85 * 1.5; // [m]
const SIDE_SCREEN_X: f32 = 140.0 * SCREEN_UNIT; // [m] along the curve
const SCREEN_PX: f32 = SCREEN_UNIT / 10.0; // [m]

// Size of a window of the screen system (10 px per Beat Saber UI unit).
fn set_screen_size(window: &Window, width: u32, height: u32) {
    window.set_scale(width as f32 * SCREEN_PX, height as f32 * SCREEN_PX);
}

// Alpha of the view below a modal view like Beat Saber's HMUI.ModalView (_animateParentCanvas):
// the parent alpha curves of HMUI.DefaultPresentPanelAnimations (0.2 s: (0, 1, slope -1.89) to
// (1, 0.2, 0)) and HMUI.DefaultDismissPanelAnimations (0.07 s: (0, 0.2, 0) to (1, 1, 1.42)), see
// also BsModal.slint. elapsed: [s] since the modal was shown (shown) or hidden.
pub(crate) const MODAL_PRESENT_DURATION: f32 = 0.2;
pub(crate) const MODAL_DISMISS_DURATION: f32 = 0.07;

fn hermite(t: f32, v0: f32, m0: f32, v1: f32, m1: f32) -> f32 {
    let s = t.clamp(0.0, 1.0);
    let (s2, s3) = (s * s, s * s * s);
    (2.0 * s3 - 3.0 * s2 + 1.0) * v0 + (s3 - 2.0 * s2 + s) * m0 + (-2.0 * s3 + 3.0 * s2) * v1 + (s3 - s2) * m1
}

pub(crate) fn modal_parent_alpha(shown: bool, elapsed: f32) -> f32 {
    if shown {
        hermite(elapsed / MODAL_PRESENT_DURATION, 1.0, -1.89, 0.2, 0.0)
    } else {
        hermite(elapsed / MODAL_DISMISS_DURATION, 0.2, 0.0, 1.0, 1.42)
    }
}

// Places a window at the angle (rad, positive: left) on the curved screen system.
fn place_on_screen_cylinder(window: &Window, angle: f32, height: f32) {
    let r = SCREEN_CURVE_RADIUS;
    let center_y = SCREEN_DIST - r;
    window.set_curve_radius(r);
    window.set_pos(&Vector3::new(-r * angle.sin(), center_y + r * angle.cos(), height));
    window.set_rot(&Quaternion::from_angle_z(Rad(angle)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modal_parent_alpha_curves() {
        assert!((modal_parent_alpha(true, 0.0) - 1.0).abs() < 1e-6);
        assert!((modal_parent_alpha(true, MODAL_PRESENT_DURATION) - 0.2).abs() < 1e-6);
        assert!((modal_parent_alpha(true, 1.0) - 0.2).abs() < 1e-6);
        assert!((modal_parent_alpha(false, 0.0) - 0.2).abs() < 1e-6);
        assert!((modal_parent_alpha(false, MODAL_DISMISS_DURATION) - 1.0).abs() < 1e-6);
        // Present: slope -1.89 at the start (faster than linear).
        assert!(modal_parent_alpha(true, 0.1 * MODAL_PRESENT_DURATION) < 1.0 - 0.1 * 0.8);
    }

    #[test]
    fn smoke_alpha_curve() {
        // Start color alpha 0.4 times the color over lifetime gradient of BigSmokePS.
        assert!(smoke_alpha(0.0).abs() < 1e-6);
        assert!((smoke_alpha(SMOKE_LIFETIME * 0.5) - 0.4).abs() < 1e-5);
        assert!((smoke_alpha(SMOKE_LIFETIME * 0.25) - 0.4 * 0.75294).abs() < 1e-5);
        assert!((smoke_alpha(SMOKE_LIFETIME * 0.125) - 0.4 * 0.37647).abs() < 1e-4);
        assert!(smoke_alpha(SMOKE_LIFETIME).abs() < 1e-6);
    }

    #[test]
    fn smoke_emission() {
        // 0.5 particles per second, lifetime 5 s: 2 or 3 particles alive, never more than 5.
        let mut smoke = MenuSmoke { cubes: Vec::new(), particles: Vec::new(), emit_acc: 0.0, rng: 1, enabled: true, settings_check: 1.0 };
        let mut emitted = 0;
        for _ in 0..2000 {
            let before = smoke.particles.len();
            smoke.simulate(0.01);
            if smoke.particles.len() > before {
                emitted += 1;
            }
            assert!(smoke.particles.len() <= 3);
        }
        assert!((9..=10).contains(&emitted)); // 20 s * 0.5 / s
        assert!(smoke.particles.iter().all(|p| p.size >= 24.0 && p.size <= 25.0));
    }

    #[test]
    fn recent_bs_users() {
        let mut users = Vec::new();
        remember_bs_user(&mut users, " Alice ");
        remember_bs_user(&mut users, "bob");
        remember_bs_user(&mut users, "ALICE");
        remember_bs_user(&mut users, "");
        assert_eq!(users, ["ALICE", "bob"]);

        for index in 0..10 {
            remember_bs_user(&mut users, &format!("u{}", index));
        }
        assert_eq!(users.len(), BS_RECENT_USERS);
        assert_eq!(users[0], "u9");
    }

    #[test]
    fn solo_starts_with_the_music_packs() {
        assert_eq!(solo_start_tab(true), TAB_PACKS);
        assert_eq!(solo_start_tab(false), TAB_CUSTOM);
    }

    #[test]
    fn solo_start_selects_the_first_pack() {
        // SOLO resets the pack index (-1, no start state): the first pack of the tab.
        let tab_packs = [2, 3, 5];
        let selectable = |pack_index: &usize| tab_packs.contains(pack_index);
        assert_eq!(choose_pack_index(&[-1, -1], &tab_packs, selectable), Some(2));
    }

    #[test]
    fn pack_selection_keeps_a_valid_request() {
        let tab_packs = [2, 3, 5];
        let selectable = |pack_index: &usize| tab_packs.contains(pack_index);
        assert_eq!(choose_pack_index(&[5, 3], &tab_packs, selectable), Some(5));
        assert_eq!(choose_pack_index(&[-1, 3], &tab_packs, selectable), Some(3)); // Last pack of the tab.
        assert_eq!(choose_pack_index(&[7, -1], &tab_packs, selectable), Some(2)); // Not in the tab.
        assert_eq!(choose_pack_index(&[-1], &[], |_: &usize| true), None);
    }
}
