use std::cell::RefCell;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use cgmath::{Deg, Quaternion, Rotation3, Vector3};
use url::Url;

use crate::APP_VERSION;
use crate::asset::{AssetFileBox, AssetManagerRc};
use crate::audio::{AudioEngineRc, AudioFader, AudioFaderHandle, AudioFile, AudioFileHandle};
use crate::mailbox::{self, Receiver, TryRecvError};
use crate::net::{AssetFileRequest, BeatSaverSearchRequest, ImageRequest, ImageResponse, LocalCoverRequest, LocalSong, LocalSongAudioRequest, LocalSongStatsRequest, NetManager, SongZipRequest};
use crate::output::OutputDeviceRc;
use crate::render::{RenderGraph, RenderGraphBuilder, RenderNodeInOut};
use crate::render::model::*;
use crate::scene::{GameParam, Scene, SceneFactory, SceneInput, SceneManager, create_floor, create_saber};
use crate::songdef::{CHAR_STANDARD, SongDifficulty};
use crate::songinfo::{SongInfo, ColorScheme};
use crate::settings::{EnvEffects, Settings, get_highscore, update_highscore};
use crate::ui::{LeaderboardWindow, MainMenuWindow, ResultsWindow, SearchWindow, SearchWindowCharacteristic, SearchWindowItem, SearchWindowLetter, SearchWindowMode, SearchWindowPack, SearchWindowStats, SettingsWindow, UILoop, UIManagerRc, VirtualKeyboardWindow};
use crate::ui::slintimpl::{self, ComponentHandle as slintimpl_ComponentHandle, Model as slintimpl_Model, WindowUtil as slintimpl_WindowUtil};
use crate::util::StatsRc;

const POINTER_COLOR: Color = Color([0.55, 0.8, 1.0]);
const FADE_RATE: u8 = 80; // [dB/s]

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

impl SceneFactory for MenuParam {
    type Scene = Menu;
    type Error = ();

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
    main_menu_window: Rc<Window>,
    main_menu_rx: Receiver<MainMenuMessage>,
    head_height_mutex: Arc<Mutex<Option<f32>>>,
    saber_l: Rc<Saber>,
    saber_r: Rc<Saber>,
    pointer: Rc<Pointer>,
    laser: Rc<TubeLight>,
    cursor: Rc<TubeLight>,
    rg: RenderGraph,
    inner: RefCell<Inner>,
}

struct Inner {
    audio_info_opt: Option<AudioInfo>,
    preview_info_opt: Option<PreviewInfo>,
}

enum SearchMessage {
    PreviewStart(AssetFileBox, usize),
    PreviewStop,
    GameStart(AssetManagerRc, SongInfo, usize, bool), // (.., practice)
    #[cfg(feature = "test")]
    TestStart,
}

struct SearchState {
    active_info_opt: Option<ActiveInfo>,
    preview_serial: usize,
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
}

// Level selection like in Beat Saber: tabs with the music packs (imported from Beat Saber),
// the own maps, the favorites and the search (local songs and BeatSaver).
const PACK_ID_CUSTOM: &str = "rsaber:custom";
const MENU_BACKGROUND: [f64; 3] = [0.006, 0.010, 0.022]; // Linear, dark blue like Beat Saber's menu.
const MENU_STARS: usize = 300;
const TAB_PACKS: i32 = 0;
const TAB_CUSTOM: i32 = 1;
const TAB_FAVORITES: i32 = 2;
const TAB_SEARCH: i32 = 3;

struct PackEntry {
    id: String,
    name: String,
    cover_opt: Option<(Url, String)>, // (map, cover filename)
    tab: i32,
}

struct ActiveInfo {
    item_index: usize,
    preview_active: bool,
}

struct AudioInfo {
    file_handle: AudioFileHandle,
    fader_handle: AudioFaderHandle,
}

struct PreviewInfo {
    file_handle: AudioFileHandle,
    serial: usize,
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
    fn new(param: MenuParam, asset_mgr: AssetManagerRc, output_device: OutputDeviceRc, stats: StatsRc, audio_engine: AudioEngineRc, ui_manager: UIManagerRc, net_manager: &NetManager) -> Result<Self, ()> {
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

        let window_param = WindowParam::new(700, 350, {
            let vkbd_window_tx = vkbd_window_tx.clone();
            let vkbd_window_func_opt_mutex = Arc::clone(&vkbd_window_func_opt_mutex);
            
            || {
                let window = VirtualKeyboardWindow::new().unwrap();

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

        let vkbd_window = model_reg.create(window_param);
        vkbd_window.set_scale(2.4, 1.0);
        vkbd_window.set_pos(&Vector3::new(0.0, 1.75, 0.8));
        vkbd_window.set_rot(&Quaternion::from_angle_x(Deg(-27.0)));

        // Version and diagnostic information (the about window of rsaber), shown in the
        // settings. On some platforms, the diagnostic information is a multiline string.

        let output_info = output_device.get_output_info();
        let info_text = format!("rsaber {} · {}", APP_VERSION.as_str(), output_info.get_diags().iter().map(|diag| diag.replace("\n", ", ")).collect::<Vec<_>>().join(" · "));

        // Screen right of the level selection like the leaderboard of Beat Saber (local best
        // scores). The level selection updates it.

        let leaderboard_weak: Arc<Mutex<Option<slintimpl::Weak<LeaderboardWindow>>>> = Arc::new(Mutex::new(None));

        let window_param = WindowParam::new(640, 900, {
            let leaderboard_weak = Arc::clone(&leaderboard_weak);

            move || {
                let window = LeaderboardWindow::new().unwrap();
                *leaderboard_weak.lock().unwrap() = Some(window.as_weak());
                window
            }
        });

        let leaderboard_window = model_reg.create(window_param);
        leaderboard_window.set_visible(true);
        leaderboard_window.set_scale(1.5, 2.1);
        leaderboard_window.set_pos(&Vector3::new(2.3, 1.9, 1.5));
        leaderboard_window.set_rot(&Quaternion::from_angle_z(Deg(-50.0)));

        // Setup settings window (player options, like in Beat Saber).

        let env_info = crate::environment::get_env_info();

        let head_height_mutex: Arc<Mutex<Option<f32>>> = Arc::new(Mutex::new(None));

        let window_param = WindowParam::new(640, 900, {
            let head_height_mutex = Arc::clone(&head_height_mutex);

            move || {
                let window = SettingsWindow::new().unwrap();

                let settings = Settings::get();
                window.set_reduce_debris(settings.reduce_debris);
                window.set_env_effects(settings.env_effects.to_index());
                window.set_bs_environment(settings.bs_environment);
                window.set_env_colors(settings.env_colors_from_environment);
                window.set_no_fail(settings.no_fail);
                window.set_show_perf(settings.show_perf);
                window.set_override_colors(settings.override_colors);
                window.set_bloom(settings.bloom);
                window.set_left_handed(settings.left_handed);
                window.set_auto_height(settings.auto_player_height);
                window.set_no_huds(settings.no_texts_and_huds);
                window.set_advanced_hud(settings.advanced_hud);
                window.set_env_info(env_info.into());
                window.set_info_text(info_text.as_str().into());
                Self::update_settings_texts(&window, &settings);

                window.on_changed({
                    let window_weak = window.as_weak();

                    move || {
                        let window = window_weak.unwrap();

                        Settings::update(|settings| {
                            settings.reduce_debris = window.get_reduce_debris();
                            settings.env_effects = EnvEffects::from_index(window.get_env_effects());
                            settings.bs_environment = window.get_bs_environment();
                            settings.env_colors_from_environment = window.get_env_colors();
                            settings.no_fail = window.get_no_fail();
                            settings.show_perf = window.get_show_perf();
                            settings.override_colors = window.get_override_colors();
                            settings.bloom = window.get_bloom();
                            settings.left_handed = window.get_left_handed();
                            settings.auto_player_height = window.get_auto_height();
                            settings.no_texts_and_huds = window.get_no_huds();
                            settings.advanced_hud = window.get_advanced_hud();
                        });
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
                                "trail" => settings.saber_trail_intensity = Self::step_percent(settings.saber_trail_intensity, dir),
                                "volume" => settings.volume = Self::step_percent(settings.volume, dir),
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
        settings_window.set_scale(1.5, 2.1);
        settings_window.set_pos(&Vector3::new(-2.3, 1.9, 1.5));
        settings_window.set_rot(&Quaternion::from_angle_z(Deg(50.0)));

        // Main menu like in Beat Saber: shown at the start, the level selection after a level.

        let (main_menu_tx, main_menu_rx) = mailbox::mailbox::<MainMenuMessage>();
        let in_solo = param.results_opt.is_some() || LAST_LEVEL.lock().unwrap().is_some();

        // Setup search window.

        let (search_window_tx, search_window_rx) = mailbox::mailbox();
        let search_window_state_mutex = Arc::new(Mutex::new(SearchState {
            active_info_opt: None,
            preview_serial: 0,
        }));

        let window_param = WindowParam::new(1500, 850, {
            let net_manager_exec = net_manager.create_executor(ui_loop.clone());
            let vkbd_window_weak = vkbd_window.as_weak::<VirtualKeyboardWindow>();
            let search_window_state_mutex = Arc::clone(&search_window_state_mutex);
            let main_menu_tx = main_menu_tx.clone();

            move || {
                let window = SearchWindow::new().unwrap();
                window.set_items(slintimpl::ModelRc::new(slintimpl::VecModel::default()));
                window.set_letters(slintimpl::ModelRc::new(slintimpl::VecModel::default()));
                window.set_packs(slintimpl::ModelRc::new(slintimpl::VecModel::default()));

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

                        let query = window.get_query();
                        let order = window.get_order();
                        let ascending = window.get_ascending();

                        window.set_mode(SearchWindowMode::Message);
                        window.set_show_detail(false);
                        window.set_message("Suche ...".into());

                        // Clear active item. Since UI- and main-thread are running parallel, preview_serial is used
                        // to match the actual audio file.

                        {
                            let mut search_window_state = search_window_state_mutex.lock().unwrap();

                            search_window_state.preview_serial += 1;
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

                        let (local_songs, online, list_title, empty_message): (Vec<LocalSong>, bool, String, &str) = match tab {
                            TAB_PACKS | TAB_CUSTOM => {
                                // Selected pack of the tab (the last one, if the tab is selected again).

                                let last_pack_index = if tab == TAB_PACKS { window.get_tab0_pack() } else { window.get_tab1_pack() };
                                let pack_index_opt = [window.get_pack_index(), last_pack_index].into_iter()
                                    .filter_map(|pack_index| usize::try_from(pack_index).ok())
                                    .find(|pack_index| tab_packs.contains(pack_index))
                                    .or_else(|| tab_packs.first().copied());

                                match pack_index_opt {
                                    Some(pack_index) => {
                                        window.set_pack_index(pack_index as i32);
                                        if tab == TAB_PACKS {
                                            window.set_tab0_pack(pack_index as i32);
                                        } else {
                                            window.set_tab1_pack(pack_index as i32);
                                        }

                                        let entry = &pack_entries[pack_index];

                                        let mut local_songs: Vec<_> = LocalSong::scan("").into_iter().filter(|local_song| match local_song.get_pack_opt() {
                                            Some(pack) => pack.id == entry.id,
                                            None => entry.id == PACK_ID_CUSTOM,
                                        }).collect();

                                        // Songs of a music pack in the order of Beat Saber (the scan sorts by name).
                                        local_songs.sort_by_key(|local_song| local_song.get_pack_opt().map_or(i64::MAX, |pack| pack.index));

                                        (local_songs, false, entry.name.clone(), "Keine Level gefunden")
                                    },
                                    None if tab == TAB_PACKS => (Vec::new(), false, "Musikpakete".to_string(), "Keine Musikpakete: die Songs von Beat Saber lassen sich mit tools/bs_env_import/bs_dlc_import.py importieren."),
                                    None => (Vec::new(), false, "Benutzerdefinierte Level".to_string(), "Du hast keine benutzerdefinierten Songs (Ordner maps)."),
                                }
                            },
                            TAB_FAVORITES => {
                                let local_songs = LocalSong::scan("").into_iter().filter(|local_song| favorites.iter().any(|favorite| favorite == local_song.get_url().as_str())).collect();
                                (local_songs, false, "Favoriten".to_string(), "Keine Songs wurden zu den Favoriten hinzugefügt. Drücke auf das Herzsymbol neben dem Titel eines Songs, um ihn zu den Favoriten hinzuzufügen.")
                            },
                            _ => {
                                // Search: local songs (all packs) and BeatSaver.

                                let local_songs = if query.trim().is_empty() { Vec::new() } else { LocalSong::scan(query.as_str()) };
                                let list_title = if query.trim().is_empty() { "BeatSaver".to_string() } else { format!("Suche: {}", query) };
                                (local_songs, true, list_title, "Keine Level gefunden")
                            },
                        };

                        window.set_list_title(list_title.into());

                        let local_len = local_songs.len();

                        if local_len > 0 {
                            let empty_img = slintimpl::Image::from_rgba8(slintimpl::SharedPixelBuffer::new(1, 1)); // slint does not allow (0, 0) for image dimension.
                            let items: Vec<_> = local_songs.iter().map(|local_song| Self::create_local_item(local_song, &empty_img, &favorites)).collect();

                            window.set_mode(SearchWindowMode::Item);

                            // Letter index of the list (like in Beat Saber: custom levels and favorites).
                            let letters = if tab == TAB_CUSTOM || tab == TAB_FAVORITES { Self::get_letters(&items) } else { Vec::new() };
                            window.set_letters(slintimpl::ModelRc::new(slintimpl::VecModel::from(letters)));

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
                        } else {
                            window.set_letters(slintimpl::ModelRc::new(slintimpl::VecModel::default()));

                            let model = window.get_items();
                            let model = model.as_any().downcast_ref::<slintimpl::VecModel<SearchWindowItem>>().expect("Model expected");
                            model.set_vec(Vec::new());
                        }

                        if !online {
                            if local_len == 0 {
                                window.set_mode(SearchWindowMode::Message);
                                window.set_message(empty_message.into());
                            }

                            return;
                        }

                        // Submit search.

                        let handle = net_manager_exec.submit(BeatSaverSearchRequest::new(query, order, ascending), {
                            let net_manager_exec = net_manager_exec.clone();
                            let window_weak = window_weak.clone();
                            let handles_mutex_weak = handles_mutex_weak.clone();

                            move |r| {
                                let window = window_weak.unwrap();
                                let model = window.get_items();

                                // Keep the local songs on top (see above).

                                let mut items: Vec<_> = (0..local_len).filter_map(|item_index| model.row_data(item_index)).collect();

                                match r {
                                    Ok(r) => {
                                        let empty_img = slintimpl::Image::from_rgba8(slintimpl::SharedPixelBuffer::new(1, 1)); // slint does not allow (0, 0) for image dimension.
                                        let songs = r.get_songs();

                                        if !songs.is_empty() {
                                            window.set_mode(SearchWindowMode::Item);
                                            
                                            let handles_mutex = handles_mutex_weak.upgrade().unwrap();
                                            let mut handles = handles_mutex.lock().unwrap();

                                            for (item_index, (song, version)) in songs.iter().filter_map(|song| song.get_published_version().map(|version| (song, version))).enumerate() {
                                                let item_index = local_len + item_index; // Local songs are on top.

                                                // Characteristics and difficulties (with the stats of the level details).

                                                let mut characteristic_names: Vec<&str> = version.get_variants().iter().map(|variant| variant.get_characteristic()).filter(|name| Self::is_playable_characteristic(name)).collect();
                                                characteristic_names.sort_by_key(|name| Self::get_characteristic_order(name));
                                                characteristic_names.dedup();

                                                let characteristics: Vec<_> = characteristic_names.iter().map(|name| {
                                                    let mut variants: Vec<_> = version.get_variants().iter().filter(|variant| variant.get_characteristic() == *name).collect();
                                                    variants.sort_unstable_by_key(|variant| variant.get_difficulty());

                                                    let difficulties: Vec<_> = variants.iter().map(|variant| variant.get_difficulty()).collect();
                                                    let stats: Vec<_> = variants.iter().map(|variant| {
                                                        let (notes, obstacles, bombs, nps) = variant.get_stats();
                                                        Self::create_stats(notes as usize, obstacles as usize, bombs as usize, Some(nps))
                                                    }).collect();

                                                    Self::create_characteristic(name, &difficulties, stats)
                                                }).collect();

                                                // Create item.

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

                                                let item = Self::create_item(
                                                    song.get_name(),
                                                    &title,
                                                    metadata.get_song_author_name(),
                                                    mapper,
                                                    &empty_img,
                                                    &format!("{}:{:02}", duration / 60, duration % 60),
                                                    &format!("{:.0}", metadata.get_bpm()),
                                                    &format!("{:.2}%", song.get_stats().get_score() * 100.0),
                                                    version.get_preview_url().as_str(),
                                                    version.get_download_url().as_str(),
                                                    characteristics,
                                                    false,
                                                    false,
                                                );

                                                items.push(item);

                                                // Submit cover image fetch.

                                                let handle = net_manager_exec.submit(ImageRequest::new(version.get_cover_url().clone()), { // TODO: cache?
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
                                        } else if local_len == 0 {
                                            window.set_mode(SearchWindowMode::Message);
                                            window.set_message("Keine Level gefunden".into());
                                        }
                                    },
                                    Err(e) => {
                                        if local_len == 0 { // Otherwise the local songs are still shown.
                                            window.set_mode(SearchWindowMode::Message);
                                            window.set_message(format!("Netzwerkfehler: {}", e).into());
                                        }
                                    },
                                }

                                // Update model.

                                let model = model.as_any().downcast_ref::<slintimpl::VecModel<SearchWindowItem>>().expect("Model expected");
                                model.set_vec(items);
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
                                search();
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

                        // Stop audio.

                        search_window_state.preview_serial += 1;
                        let preview_serial = search_window_state.preview_serial;

                        search_window_tx.send(SearchMessage::PreviewStop).unwrap();

                        // Terminate fetch.

                        *handle_opt_ref = None;

                        // Set active item.
                        // TODO: use window->detail_item instead of active_info.item_index?

                        let model = window.get_items();

                        // Characteristic and difficulty of the previous level (kept, if available).

                        let selection_opt = Self::get_selection(&window);

                        if let Some(active_info) = &search_window_state.active_info_opt {
                            if item_index_selected == active_info.item_index {
                                if active_info.preview_active {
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

                        let (characteristic_index, difficulty_index) = match &selection_opt {
                            Some((characteristic_name, difficulty_int)) => Self::find_selection(&item, characteristic_name, *difficulty_int),
                            None => (0, Self::find_difficulty(&item.characteristics.row_data(0).unwrap_or_default(), i32::MAX)),
                        };

                        window.set_show_detail(true);
                        window.set_detail_item(item);
                        window.set_detail_message("".into());
                        window.set_characteristic_index(characteristic_index as i32);
                        window.set_difficulty_index(difficulty_index as i32);

                        // Submit audio preview fetch. For local songs, the whole song is played.

                        let url = Url::parse(&preview_url).expect("Invalid url");

                        let preview_done = {
                            let search_window_tx = search_window_tx.clone();
                            let search_window_state_mutex = Arc::clone(&search_window_state_mutex);
                            let window_weak = window_weak.clone();

                            move |asset_file_opt: Option<AssetFileBox>| {
                                if let Some(asset_file) = asset_file_opt {
                                    search_window_tx.send(SearchMessage::PreviewStart(asset_file, preview_serial)).unwrap();
                                } else {
                                    let mut search_window_state = search_window_state_mutex.lock().unwrap();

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
                                }
                            });

                            *stats_handle_opt_ref = Some(handle);
                        }

                        let handle = if url.scheme() == "file" {
                            net_manager_exec.submit(LocalSongAudioRequest::new(url), move |r| preview_done(r.ok()))
                        } else {
                            net_manager_exec.submit(AssetFileRequest::new(url), move |r| preview_done(r.ok())) // TODO: cache?
                        };

                        *handle_opt_ref = Some(handle);
                    }
                });

                // Start of the level: "SPIELEN", or "ÜBEN" (practice, never fails).

                let start = Rc::new({
                    let search_window_tx = search_window_tx.clone();
                    let net_manager_exec = net_manager_exec.clone();
                    let search_window_state_mutex = Arc::clone(&search_window_state_mutex);
                    let window_weak = window.as_weak();
                    let set_input_enabled = Arc::clone(&set_input_enabled);
                    let handle_cell = RefCell::new(None);

                    move |practice: bool| { // TODO: use window->detail_item instead of active_info.item_index?
                        let window = window_weak.unwrap();
                        let item_index = {
                            let search_window_state = search_window_state_mutex.lock().unwrap();
                            let active_info = search_window_state.active_info_opt.as_ref().expect("Active expected");
                            active_info.item_index
                        };

                        let model = window.get_items();
                        let item = model.row_data(item_index).expect("Item expected");

                        let Some((characteristic_name, difficulty_int)) = Self::get_selection(&window) else {
                            return;
                        };
                        let difficulty: SongDifficulty = difficulty_int.try_into().unwrap();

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
                        window.set_message("Download läuft".into());

                        set_input_enabled(false);

                        // Submit song zip fetch.

                        let download_url: String = item.download_url.clone().into();
                        let url = Url::parse(&download_url).expect("Invalid url");

                        let handle = net_manager_exec.submit(SongZipRequest::new(url), { // TODO: cache?
                            let search_window_tx = search_window_tx.clone();
                            let window_weak = window_weak.clone();
                            let set_input_enabled = Arc::clone(&set_input_enabled);

                            move |r| {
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
                                        e_opt = Some(format!("Network error: {:?}", e)); // TODO: instead of debug, use display trait for formatting error msg?
                                    },
                                }

                                if let Some(e) = e_opt {
                                    let window = window_weak.unwrap();
                                    window.set_mode(SearchWindowMode::Item);
                                    window.set_detail_message(e.into());

                                    set_input_enabled(true);
                                }
                            }
                        });

                        *handle_cell.borrow_mut() = Some(handle);
                    }
                });

                window.on_play({
                    let start = Rc::clone(&start);

                    move || {
                        start(false);
                    }
                });

                window.on_practice({
                    let start = Rc::clone(&start);

                    move || {
                        start(true);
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
                    }
                });

                window.on_select_tab({
                    let search = Arc::clone(&search);
                    let window_weak = window.as_weak();

                    move |tab| {
                        let window = window_weak.unwrap();
                        window.set_tab(tab);
                        search();
                    }
                });

                window.on_back({
                    let search_window_tx = search_window_tx.clone();
                    let search_window_state_mutex = Arc::clone(&search_window_state_mutex);
                    let window_weak = window.as_weak();
                    let main_menu_tx = main_menu_tx.clone();

                    move || {
                        // Deselect the level (stops the preview), without a selected level back to
                        // the main menu like in Beat Saber.

                        let window = window_weak.unwrap();

                        if !window.get_show_detail() {
                            main_menu_tx.send(MainMenuMessage::Back).unwrap();
                            return;
                        }

                        let mut search_window_state = search_window_state_mutex.lock().unwrap();

                        search_window_state.preview_serial += 1;
                        search_window_tx.send(SearchMessage::PreviewStop).unwrap();

                        Self::update_item(&window, &mut search_window_state, UpdateItemOp::Clear);
                        window.set_show_detail(false);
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
                    }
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

                // Execute initial query: the music packs (if there are any), or the level
                // played before with its pack (like in Beat Saber).

                let pack_entries = Self::get_pack_entries();
                let last_level_opt = LAST_LEVEL.lock().unwrap().as_ref().filter(|last_level| last_level.tab != TAB_SEARCH).map(|last_level| {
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
                    Self::select_level(&window, &download_url, &characteristic_name, difficulty_int);
                }

                window
            }
        });

        let results_opt = param.results_opt;
        let has_results = results_opt.is_some();

        let search_window = model_reg.create(window_param);
        search_window.set_visible(in_solo && !has_results); // Results first (see below).
        leaderboard_window.set_visible(in_solo && !has_results);
        search_window.set_scale(3.6, 2.04);
        search_window.set_pos(&Vector3::new(0.0, 2.7, 1.55));

        // Setup results window: after a level like in Beat Saber, in place of the level
        // selection ("FORTFAHREN" shows the level selection, the restart button plays the
        // level again).

        let (results_window_tx, results_window_rx) = mailbox::mailbox();
        let restart_opt = results_opt.as_ref().map(|results| RestartInfo {
            asset_mgr: Arc::clone(&results.asset_mgr),
            beatmap_info_index: results.beatmap_info_index,
            practice: results.practice,
        });

        // Highscore of the level (like Beat Saber: only cleared levels, not in practice mode).

        let new_highscore = results_opt.as_ref().is_some_and(|results| {
            if !results.cleared || results.practice || results.score == 0 {
                return false;
            }

            let key = format!("{}|{}|{}", results.artist, results.title, Self::get_difficulty_str(results.difficulty));
            update_highscore(&key, results.score).is_none_or(|prev| results.score > prev)
        });

        let window_param = WindowParam::new(1000, 760, move || {
            let window = ResultsWindow::new().unwrap();
            window.set_new_highscore(new_highscore);

            if let Some(results) = results_opt {
                window.set_cleared(results.cleared);
                window.set_level_title(results.title.into());
                window.set_level_artist(results.artist.into());
                window.set_difficulty(Self::get_difficulty_str(results.difficulty).into());
                window.set_practice(results.practice);
                window.set_rank(results.rank.into());
                window.set_score(format_score(results.score).into());
                window.set_good_cuts(results.good_cuts.to_string().into());
                window.set_notes(results.notes.to_string().into());
                window.set_full_combo(results.full_combo);
                window.set_max_combo(results.max_combo.to_string().into());
                window.set_accuracy(format!("{:.1} %", results.accuracy * 100.0).replace('.', ",").into());
                window.set_bad_cuts(results.bad_cuts.to_string().into());
                window.set_misses(results.misses.to_string().into());

                if let Some(cover) = LAST_LEVEL.lock().unwrap().as_ref().and_then(|last_level| last_level.cover_opt.clone()) {
                    window.set_cover_img(slintimpl::Image::from_rgba8(cover));
                    window.set_has_cover(true);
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
        results_window.set_visible(has_results);
        results_window.set_scale(2.4, 1.824); // 2.4 mm per px like the level selection.
        results_window.set_pos(&Vector3::new(0.0, 2.7, 1.55));

        // Setup main menu window.

        let main_menu_window = Self::create_main_menu_window(&mut model_reg, main_menu_tx, in_solo);

        if !in_solo {
            settings_window.set_visible(false);
        }

        // Setup floor.

        create_floor(&mut model_reg, 30, 30);

        // Background like the menu of Beat Saber: dark blue with stars.

        model_reg.set_clear_color(MENU_BACKGROUND);
        Self::create_stars(&mut model_reg);

        // Setup sabers.

        let color_scheme = ColorScheme::default();
        let color_l = color_scheme.get_color_l();
        let color_r = color_scheme.get_color_r();

        let models_opt = if Settings::get().bs_environment {
            crate::environment::load_models()
        } else {
            None
        };

        let (saber_l, saber_r) = create_saber(&mut model_reg, color_l, color_r, models_opt);

        // Setup pointer.

        let pointer_param = PointerParam::new(&POINTER_COLOR);
        let pointer = model_reg.create(pointer_param);

        let laser = model_reg.create(TubeLightParam::new());
        let cursor = model_reg.create(TubeLightParam::new());

        // Setup render graph.

        let rgb = RenderGraphBuilder::new(Arc::clone(&asset_mgr), output_device, stats);

        let model_renderer: Rc<ModelRenderer> = rgb
            .create_node()
            .build_with_param(model_reg);

        let rg = rgb.build(model_renderer.get_out("out_color"));
        
        let inner = Inner {
            audio_info_opt: None,
            preview_info_opt: None,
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
            main_menu_window,
            main_menu_rx,
            head_height_mutex,
            saber_l,
            saber_r,
            pointer,
            laser,
            cursor,
            rg,
            inner: RefCell::new(inner),
        })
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
                tab: TAB_CUSTOM,
            });
        }

        let mut packs: Vec<(i64, PackEntry)> = Vec::new();

        for local_song in local_songs.iter() {
            if let Some(pack) = local_song.get_pack_opt() && !packs.iter().any(|(_, entry)| entry.id == pack.id) {
                packs.push((pack.order, PackEntry {
                    id: pack.id.clone(),
                    name: pack.name.clone(),
                    cover_opt: pack.cover_filename_opt.as_ref().map(|cover_filename| (local_song.get_url().clone(), cover_filename.clone())),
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

    fn update_settings_texts(window: &SettingsWindow, settings: &Settings) {
        let meters = |value: f32| format!("{:.2} m", value).replace('.', ",").replace("-0,00", "0,00");
        let percent = |value: f32| format!("{} %", (value * 100.0).round() as i32);

        window.set_height_text(meters(settings.player_height).into());
        window.set_sfx_text(percent(settings.sfx_volume).into());
        window.set_trail_text(percent(settings.saber_trail_intensity).into());
        window.set_volume_text(percent(settings.volume).into());
        window.set_room_x_text(meters(settings.room_center[0]).into());
        window.set_room_y_text(meters(settings.room_center[1]).into());
        window.set_room_z_text(meters(settings.room_center[2]).into());
        window.set_room_rot_text(format!("{}°", settings.room_rotation.round() as i32).into());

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

            SearchWindowPack {
                id: entry.id.clone().into(),
                name: entry.name.clone().into(),
                cover_img: old_opt.map_or_else(|| empty_img.clone(), |pack| pack.cover_img.clone()),
                has_cover: old_opt.is_some(),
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
        }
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
    fn create_main_menu_window(model_reg: &mut ModelRegistry, main_menu_tx: mailbox::Sender<MainMenuMessage>, in_solo: bool) -> Rc<Window> {
        let window_param = WindowParam::new(1400, 700, move || {
            let window = MainMenuWindow::new().unwrap();

            if let Some((pixels, width, height)) = crate::environment::load_logo() {
                let mut buf = slintimpl::SharedPixelBuffer::<slintimpl::Rgba8Pixel>::new(width, height);
                buf.make_mut_bytes().copy_from_slice(&pixels);
                window.set_logo(slintimpl::Image::from_rgba8(buf));
                window.set_has_logo(true);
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

            window
        });

        let main_menu_window = model_reg.create(window_param);
        main_menu_window.set_visible(!in_solo);
        main_menu_window.set_scale(3.36, 1.68); // 2.4 mm per px like the level selection.
        main_menu_window.set_pos(&Vector3::new(0.0, 2.7, 1.55));
        main_menu_window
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
                        self.main_menu_window.set_visible(false);
                        self.search_window.set_visible(true);
                        self.leaderboard_window.set_visible(true);
                        self.settings_window.set_visible(true);
                    },
                    MainMenuMessage::Settings => {
                        let open = !self.settings_window.is_visible();
                        self.settings_window.set_visible(open);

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
                        self.search_window.set_visible(false);
                        self.leaderboard_window.set_visible(false);
                        self.settings_window.set_visible(false);
                        self.main_menu_window.set_visible(true);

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

        difficulty_ints.iter().position(|other| *other == difficulty_int)
            .or_else(|| difficulty_ints.iter().rposition(|other| *other < difficulty_int))
            .unwrap_or(0)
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

        Self::create_item(local_song.get_name(), local_song.get_title(), local_song.get_author(), local_song.get_level_author(), empty_img, &duration, &bpm, "-", url, url, characteristics, true, favorite)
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
        let inner = &mut *self.inner.borrow_mut();

        // Remember the head height for the "MESSEN" button of the settings window.

        if let Some(head_pos) = &scene_input.head_pos_opt {
            *self.head_height_mutex.lock().unwrap() = Some(head_pos.z);
        }

        // Start audio on first update, and when ended.
        // TODO: implement lifecycle methods?

        let mut restart = false;

        if let Some(audio_info) = &inner.audio_info_opt {
            if audio_info.file_handle.at_eof() {
                restart = true;
            }
        } else {
            restart = true;
        }

        if restart {
            let asset_file = self.asset_mgr.open_or_err("/audio/menu.mp3");

            let (file_input, file_handle) = AudioFile::new(asset_file);
            let (fader_input, fader_handle) = AudioFader::new(file_input);
            self.audio_engine.add(fader_input);

            // If preview is active, then silence menu song.

            if inner.preview_info_opt.is_some() {
                fader_handle.silence();
            }

            file_handle.play();

            let audio_info = AudioInfo {
                file_handle,
                fader_handle,
            };

            inner.audio_info_opt = Some(audio_info);
        }

        let audio_info = inner.audio_info_opt.as_ref().unwrap();
        let fader_handle = &audio_info.fader_handle;

        // Handle UI events.

        let windows = &[&self.vkbd_window, &self.leaderboard_window, &self.search_window, &self.results_window, &self.settings_window, &self.main_menu_window];
        scene_mgr.get_ui_subr().update(&self.saber_l, &self.saber_r, &self.pointer, &self.laser, &self.cursor, windows, scene_input);

        // Handle virtual keyboard.

        match self.vkbd_window_rx.try_recv() {
            Ok(msg) => {
                match msg {
                    VirtualKeyboardMessage::Open => {
                        // Show keyboard.

                        self.vkbd_window.set_visible(true);
                    },
                    VirtualKeyboardMessage::Close => {
                        // Hide keyboard.

                        self.vkbd_window.set_visible(false);
                    },
                }
            },
            Err(e) => {
                assert!(matches!(e, TryRecvError::Empty));
            },
        }

        // Poll for messages from search window.

        match self.search_window_rx.try_recv() {
            Ok(msg) => {
                match msg {
                    SearchMessage::PreviewStart(asset_file, serial) => {
                        fader_handle.fade_out(FADE_RATE);

                        // TODO: At the moment we can't start preview directly on the UI thread,
                        // as the AudioEngineRc is Rc and not Arc. 
                        // TODO: Use Content-Type from response to avoid format guess?

                        let (input, file_handle) = AudioFile::new(asset_file);
                        self.audio_engine.add(input);

                        file_handle.play();

                        let preview_info = PreviewInfo {
                            file_handle,
                            serial,
                        };

                        inner.preview_info_opt = Some(preview_info);
                    },
                    SearchMessage::PreviewStop => {
                        fader_handle.fade_in(FADE_RATE);

                        inner.preview_info_opt = None;
                    },
                    SearchMessage::GameStart(asset_mgr, song_info, beatmap_info_index, practice) => {
                        if let Err(e) = scene_mgr.load(GameParam::new(asset_mgr, song_info, beatmap_info_index, #[cfg(feature = "test")] false).with_practice(practice)) {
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
                    },
                    #[cfg(feature = "test")]
                    SearchMessage::TestStart => {
                        *LAST_LEVEL.lock().unwrap() = None; // No level of the level selection.

                        let song_info = SongInfo::test(Arc::clone(&self.asset_mgr));
                        scene_mgr.load(GameParam::new(Arc::clone(&self.asset_mgr), song_info, 0, true)).expect("Unable to load scene");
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
                        SongInfo::load(Arc::clone(&restart.asset_mgr)).ok().map(|song_info| GameParam::new(Arc::clone(&restart.asset_mgr), song_info, restart.beatmap_info_index, #[cfg(feature = "test")] false).with_practice(restart.practice))
                    }),
                };

                match game_param_opt.map(|game_param| scene_mgr.load(game_param)) {
                    Some(Ok(())) => (),
                    _ => {
                        self.results_window.set_visible(false);
                        self.search_window.set_visible(true);
                        self.leaderboard_window.set_visible(true);
                    },
                }
            },
            Err(e) => {
                assert!(matches!(e, TryRecvError::Empty));
            },
        }

        // Handle the end of audio preview.

        if let Some(preview_info) = &inner.preview_info_opt && preview_info.file_handle.at_eof() {
            fader_handle.fade_in(FADE_RATE);

            self.ui_loop.add_callback({
                let search_window_state_mutex = Arc::clone(&self.search_window_state_mutex);            
                let window_weak = self.search_window.as_weak::<SearchWindow>();
                let preview_serial = preview_info.serial;

                move || {
                    let window_opt = window_weak.upgrade();
                    if window_opt.is_none() {
                        return;
                    }
                    let window = window_opt.unwrap();

                    let mut search_window_state = search_window_state_mutex.lock().unwrap();
                    if search_window_state.preview_serial == preview_serial {
                        Self::update_item(&window, &mut search_window_state, UpdateItemOp::PreviewStop);
                    }
                }
            });

            inner.preview_info_opt = None;
        }
    }

    fn get_rg(&self) -> &RenderGraph {
        &self.rg
    }
}

// sRGB color <-> hue [deg], saturation, value (0..1), for the color scheme editor.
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
