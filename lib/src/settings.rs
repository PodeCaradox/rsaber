// Persistent player settings (comparable to the "Player Options" in Beat Saber).
//
// The settings are stored as JSON:
// - RSABER_SETTINGS (if set),
// - Windows: %APPDATA%\rsaber\settings.json,
// - Linux/macOS: $XDG_CONFIG_HOME/rsaber/settings.json or ~/.config/rsaber/settings.json,
// - Android: not persisted (yet).

use std::fs;
use std::path::PathBuf;
use std::sync::{LazyLock, Mutex};

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum EnvEffects {
    All,
    StrobeFilter,
    None,
}

impl EnvEffects {
    pub fn to_index(self) -> i32 {
        match self {
            Self::All => 0,
            Self::StrobeFilter => 1,
            Self::None => 2,
        }
    }

    pub fn from_index(index: i32) -> Self {
        match index {
            1 => Self::StrobeFilter,
            2 => Self::None,
            _ => Self::All,
        }
    }
}

// Colors of a color scheme (sRGB), like Beat Saber's ColorScheme: sabers, lights (with boost)
// and walls.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct UserColorScheme {
    pub saber_a: [f32; 3],
    pub saber_b: [f32; 3],
    pub env0: [f32; 3],
    pub env1: [f32; 3],
    pub obstacle: [f32; 3],
    pub env0_boost: [f32; 3],
    pub env1_boost: [f32; 3],
}

// Slots of the color scheme editor (Beat Saber's order).
pub const COLOR_SLOT_NAMES: [&str; 7] = ["Linker Säbel", "Rechter Säbel", "Linke Lichter", "Rechte Lichter", "Wände", "Linker Boost", "Rechter Boost"];

impl UserColorScheme {
    pub fn get(&self, slot: usize) -> [f32; 3] {
        match slot {
            0 => self.saber_a,
            1 => self.saber_b,
            2 => self.env0,
            3 => self.env1,
            4 => self.obstacle,
            5 => self.env0_boost,
            _ => self.env1_boost,
        }
    }

    pub fn set(&mut self, slot: usize, color: [f32; 3]) {
        match slot {
            0 => self.saber_a = color,
            1 => self.saber_b = color,
            2 => self.env0 = color,
            3 => self.env1 = color,
            4 => self.obstacle = color,
            5 => self.env0_boost = color,
            _ => self.env1_boost = color,
        }
    }
}

impl Default for UserColorScheme {
    // Beat Saber: the user color schemes start with the colors of "The First".
    fn default() -> Self {
        let env0 = [0.85, 0.085_294_12, 0.085_294_12];
        let env1 = [0.188_235_3, 0.675_294_1, 1.0];

        Self {
            saber_a: [0.784_313_7, 0.078_431_38, 0.078_431_38],
            saber_b: [0.156_862_7, 0.556_862_7, 0.823_529_4],
            env0,
            env1,
            obstacle: [1.0, 0.188_235_3, 0.188_235_3],
            env0_boost: env0,
            env1_boost: env1,
        }
    }
}

pub const USER_COLOR_SCHEMES: usize = 4;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub reduce_debris: bool, // Like Beat Saber "Reduce Debris": sliced notes vanish without halves.
    // Beat Saber "Umgebungseffekte" / "Expert+ Umgebungseffekte" (PlayerSpecificSettings
    // environmentEffectsFilterDefaultPreset / ...ExpertPlusPreset, defaults StrobeFilter and
    // AllEffects; GetEnvironmentEffectsFilterPreset: the Expert+ one for Expert+ maps).
    pub env_effects: EnvEffects,
    pub env_effects_expert_plus: EnvEffects,
    // Beat Saber "Standardumgebungen überschreiben" (OverrideEnvironmentSettings, normal
    // environments): the selected environment replaces the one of the map (and its colors replace
    // the colors of the map, StandardLevelScenesTransitionSetupData.GetColorInfo).
    pub override_environments: bool,
    pub override_environment: String,
    pub bs_environment: bool, // Use imported Beat Saber environment (if available).
    pub env_colors_from_environment: bool, // Use the default color scheme of the environment, if the map doesn't have its own.
    pub no_fail: bool, // Like the Beat Saber modifier "No Fail": the song continues at zero energy (half score from then on).
    pub modifiers: Vec<String>, // Other Beat Saber modifiers (keys of crate::modifiers::MODIFIERS).
    pub favorites: Vec<String>, // Favorite levels (URLs of the local songs), like the favorites of Beat Saber.
    pub beatsaver_users: Vec<String>, // Last searched BeatSaver users (playlists of the BeatSaver tab), newest first.
    pub beatsaver_filter: crate::net::BsFilter, // Filters of the BeatSaver search (like the BetterSongSearch mod).
    pub show_perf: bool, // Performance display (CPU/GPU times) below the frame rate in the HUD.
    // Player settings of Beat Saber (defaults like Beat Saber's).
    pub player_height: f32, // [m] Beat Saber: notes and walls are placed for this height.
    pub auto_player_height: bool, // Beat Saber "Automatische Spielerhöhe": measured while playing.
    pub left_handed: bool, // Beat Saber "Linkshänder": the map is mirrored (BeatmapDataMirrorTransform).
    pub sfx_volume: f32, // Beat Saber "Lautstärke der Soundeffekte" (0..1).
    // Beat Saber "Audiolatenz überschreiben" / "Audiolatenz" (BeatSaber.Settings.AudioSettings
    // overrideLatency / latency [s], 0..0.3): the song time is the audio time minus the latency, so
    // a delay of the sound system (e.g. Bluetooth headphones) can be compensated. Without override
    // the platform default is used (SettingPresets: 0 for standalone, Quest 0.09..0.112).
    pub audio_latency_override: bool,
    pub audio_latency: f32,
    // "Audiolatenz automatisch" (rsaber, not in Beat Saber): the latency reported by the sound
    // system (PipeWire, e.g. Bluetooth codec and transport) is compensated by the audio clock
    // (see audio/latency.rs). Off: the reported latency is not compensated (only the platform
    // default or the override).
    pub audio_latency_auto: bool,
    pub volume: f32, // Beat Saber "Lautstärke" (audio settings, 0..1).
    pub saber_trail_intensity: f32, // Beat Saber "Intensität der Säbelspur" (0..1).
    // Beat Saber "Bei Fehlschlag automatisch neu starten" (PlayerSpecificSettings.autoRestart,
    // default off): after the fail sequence the level restarts instead of the results
    // (StandardLevelFailedController: levelEndAction Restart).
    pub auto_restart: bool,
    // Beat Saber "Sprungdauer (Art)" Dynamisch/Statisch, "Sprungdauer" and
    // "Noten-Sprung-Offset" (noteJumpDurationTypeSettings, noteJumpFixedDuration 0.2..1.0 s,
    // noteJumpStartBeatOffset -0.5..0.5 beats; BeatmapObjectSpawnControllerHelpers.GetNoteJumpValues:
    // static uses the fixed half jump duration, dynamic the map's offset plus the player's).
    pub note_jump_static: bool,
    pub note_jump_fixed_duration: f32,
    pub note_jump_start_beat_offset: f32,
    // Beat Saber "Adaptive SFX" (default on, AdaptiveSfxVolume): the volume of the hit sounds
    // follows the momentary loudness of the song.
    pub adaptive_sfx: bool,
    // Beat Saber "Haptisches Arc-Feedback" (default on) and "Arc-Sichtbarkeit" (ArcVisibilityType
    // None/Low/Standard/High, default Standard).
    pub arcs_haptic_feedback: bool,
    pub arc_visibility: u32,
    // Beat Saber controller settings "Haptisches Feedback" (ControllerSettings.hapticFeedback,
    // default on): all vibrations of the controllers.
    pub haptic_feedback: bool,
    // Beat Saber "Menü-Musiklautstärke" (AudioSettings.ambientVolumeScale 0..1, default 0.8): volume
    // scale of the menu music.
    pub menu_music_volume: f32,
    // Beat Saber "Pausedrücken-Dauer" Sofort/Lang (MiscSettings.pauseButtonResponse, default
    // Instant; GameCoreSceneSetup: Long pauses after the button is held 0.75 s).
    pub pause_long_press: bool,
    // Beat Saber "Controller" (ControllerSettings position/rotation, default 0): offsets of the
    // sabers, position [m] and rotation [deg] (x right, y up, z forward like Unity).
    pub controller_position: [f32; 3],
    pub controller_rotation: [f32; 3],
    // Beat Saber "Auftaucheffekt der Note ausblenden" (PlayerSpecificSettings.hideNoteSpawnEffect,
    // default off): no spawn flash of the notes (BeatEffectSpawner).
    pub hide_note_spawn_effect: bool,
    // Beat Saber PlayerData.practiceSettings.songSpeedMul (kept, the start time is reset to 0 when
    // the practice view opens).
    pub practice_speed: f32,
    pub custom_saber: String, // Imported custom saber (directory name in environments/sabers), empty: the default saber.
    pub no_texts_and_huds: bool, // Beat Saber "Kein Text und keine HUDs".
    pub advanced_hud: bool, // Beat Saber "Erweitertes HUD".
    pub room_center: [f32; 3], // Beat Saber "Raum anpassen": position of the play space [m] (x: right, y: forward, z: up).
    pub room_rotation: f32, // Beat Saber "Raum anpassen": rotation of the play space [deg].
    // Beat Saber "Farben überschreiben": the selected color scheme replaces the default colors
    // (maps with their own colors keep them).
    pub override_colors: bool,
    pub color_scheme: String, // "user0".."user3" or the name of an environment (its default colors)
    pub user_color_schemes: [UserColorScheme; USER_COLOR_SCHEMES],
    pub bloom: bool, // Cheap bloom (glow of the bright lights over the image).
    // Beat Saber "Rauch" (QualitySettings smokeGraphics, on in the PC preset kStandalone, off in
    // kStandaloneMobileGPU, the preset for the Steam Frame): the smoke of the menu (BigSmokePS).
    // New name in the file: the old default was on, but the texture was never loaded.
    #[serde(rename = "smoke_graphics")]
    pub smoke: bool,
    // Beat Saber "Spiegel" (QualitySettings.mirror): off or low (default of kStandaloneMobileGPU, the
    // preset for the Steam Frame): the floor mirror shows the notes and bombs. Medium and high
    // render the scene a second time and are not available.
    pub mirror: bool,
    // Beat Saber "Kantenglättung" (QualitySettings.antiAliasingLevel): MSAA samples 1 (off), 2,
    // 4. Default like Beat Saber on standalone headsets with a mobile GPU (SettingPresets
    // kStandaloneMobileGPU, kQuest3: 4). Takes effect after a restart.
    pub antialiasing: u32,
    // Beat Saber render scale (QualitySettings.vrResolutionScale, Unity XR eye texture resolution
    // scale): factor for the width and height of the render size recommended by the runtime.
    // Values like Beat Saber's settings (FormattedFloatListSettingsController of
    // StandaloneGraphicSettingsViewController._vrRenderingScale): 0.8 .. 1.8 in steps of 0.1,
    // default 1.0. Takes effect after a restart (RSABER_RESOLUTION overrides it).
    pub render_scale: f32,
    // Performance display: the scene is drawn in several measured render passes (objects,
    // environment, background, glows, transparent), costs extra GPU time.
    pub split_scene_profile: bool,
    // Foveated rendering like Beat Saber on Quest (QuestSettings.foveatedRenderingGameplay /
    // foveatedRenderingMenu, FoveatedRenderingLevel 0 Off .. 4 HighTop, defaults 4 and 0, see
    // output/fdmpattern.rs) and eye tracked foveation (Beat Saber: eyeTrackedFoveatedRendering, default off; here on by
    // default, the Steam Frame has eye tracking; without eye gaze it falls back to the fixed centre).
    // Takes effect immediately (XR output with Vulkan fragment density maps).
    pub foveation_gameplay: u32,
    pub foveation_menu: u32,
    pub foveation_eye_tracked: bool,
    // Beat Saber PlayerData.lastSelectedBeatmapDifficulty / lastSelectedBeatmapCharacteristic:
    // stored when the player changes the difficulty or characteristic of a level
    // (StandardLevelDetailViewController.HandleDidChangeDifficultyBeatmap), used when a level is
    // shown (StandardLevelDetailView.SetContent). Difficulty 0 (Easy) .. 4 (Expert+), default
    // Normal (PlayerData constructor), characteristic default Standard.
    pub last_difficulty: i32,
    pub last_characteristic: String,
    // Version of the stored settings (missing in older files: 0), see migrate().
    #[serde(default)]
    pub version: u32,
}

pub const AUDIO_LATENCY_MAX: f32 = 0.3; // [s]
pub const AUDIO_LATENCY_DEFAULT: f32 = 0.0; // [s] SettingPresets.kStandalone / kStandaloneMobileGPU
pub const AUDIO_LATENCY_STEP: f32 = 0.005; // [s]

const SETTINGS_VERSION: u32 = 4;

// Beat Saber ArcVisibilityType (None, Low, Standard, High) and the intensity factor of each
// (SliderController.InitData: 0, 0.5, 1, 1.5).
pub const ARC_VISIBILITY_STANDARD: u32 = 2;
pub const ARC_VISIBILITY_FACTORS: [f32; 4] = [0.0, 0.5, 1.0, 1.5];
pub const ARC_VISIBILITY_NAMES: [&str; 4] = ["Keine", "Niedrig", "Standard", "Hoch"];

// Beat Saber NoteJumpFixedDuration list (0.2 .. 1.0 s) and NoteJumpStartBeatOffsetDropdown.
pub const NOTE_JUMP_FIXED_DURATIONS: [f32; 9] = [0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0];
pub const NOTE_JUMP_START_BEAT_OFFSETS: [(f32, &str); 5] = [(-0.5, "Nahe"), (-0.25, "Näher"), (0.0, "Standard"), (0.25, "Weiter"), (0.5, "Weit")];

// Beat Saber GameCoreSceneSetup: hold time of the pause button with "Pausedrücken-Dauer" Lang [s].
pub const PAUSE_LONG_PRESS_DURATION: f32 = 0.75;

// Values needed every frame (room adjustment), without cloning all settings.
#[derive(Clone, Copy, Debug)]
pub struct PlaySpace {
    pub room_center: [f32; 3],
    pub room_rotation: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            reduce_debris: false, // Beat Saber: off (the cut notes break into two pieces).
            env_effects: EnvEffects::StrobeFilter, // PlayerSpecificSettings constructor
            env_effects_expert_plus: EnvEffects::All,
            override_environments: false,
            override_environment: String::new(),
            bs_environment: true,
            env_colors_from_environment: true,
            no_fail: false,
            modifiers: Vec::new(),
            favorites: Vec::new(),
            beatsaver_users: Vec::new(),
            beatsaver_filter: crate::net::BsFilter::default(),
            show_perf: false,
            player_height: 1.7, // PlayerSpecificSettings constructor
            auto_player_height: true,
            left_handed: false,
            sfx_volume: 0.7,
            audio_latency_override: false,
            audio_latency: 0.0,
            audio_latency_auto: true,
            volume: 1.0,
            saber_trail_intensity: 0.5,
            auto_restart: false,
            note_jump_static: false,
            note_jump_fixed_duration: 0.5,
            note_jump_start_beat_offset: 0.0,
            adaptive_sfx: true,
            arcs_haptic_feedback: true,
            arc_visibility: ARC_VISIBILITY_STANDARD,
            haptic_feedback: true,
            menu_music_volume: 0.8,
            pause_long_press: false,
            controller_position: [0.0; 3],
            controller_rotation: [0.0; 3],
            hide_note_spawn_effect: false,
            practice_speed: 1.0,
            custom_saber: String::new(),
            no_texts_and_huds: false,
            advanced_hud: true, // Like the Beat Saber reference of the user (score, % and rank shown).
            room_center: [0.0; 3],
            room_rotation: 0.0,
            override_colors: false,
            color_scheme: "user0".to_string(),
            user_color_schemes: [UserColorScheme::default(); USER_COLOR_SCHEMES],
            // Beat Saber on the Steam Frame draws no glow over the notes (their colors stay
            // pure in the reference screenshots), so the extra bloom overlay is off.
            bloom: false,
            smoke: false,
            mirror: true,
            antialiasing: 4,
            render_scale: 1.0,
            split_scene_profile: false,
            foveation_gameplay: crate::output::fdmpattern::DEFAULT_GAMEPLAY_LEVEL,
            foveation_menu: crate::output::fdmpattern::DEFAULT_MENU_LEVEL,
            foveation_eye_tracked: true,
            last_difficulty: 1,
            last_characteristic: crate::songdef::CHAR_STANDARD.to_string(),
            version: SETTINGS_VERSION,
        }
    }
}

// Render scale steps (see Settings.render_scale).
pub const RENDER_SCALES: [f32; 11] = [0.8, 0.9, 1.0, 1.1, 1.2, 1.3, 1.4, 1.5, 1.6, 1.7, 1.8];

// Render size per eye recommended by the runtime (before the render scale) and the maximum, set
// by the XR output at startup (shown in the settings).
pub static BASE_RENDER_SIZE: std::sync::OnceLock<([u32; 2], [u32; 2])> = std::sync::OnceLock::new();

// Render size per eye for a render scale (Unity XR: eyeTextureResolutionScale scales width and
// height), limited to the maximum of the runtime.
pub fn scaled_render_size(base: [u32; 2], max: [u32; 2], scale: f32) -> [u32; 2] {
    let scale = if scale.is_finite() { scale.clamp(RENDER_SCALES[0], RENDER_SCALES[RENDER_SCALES.len() - 1]) } else { 1.0 };
    [0, 1].map(|index| (((base[index] as f32) * scale).round() as u32).clamp(1, max[index].max(1)))
}

static SETTINGS: LazyLock<Mutex<Settings>> = LazyLock::new(|| Mutex::new(Settings::load()));

impl Settings {
    pub fn get_modifiers(&self) -> crate::modifiers::ModifierSet {
        crate::modifiers::ModifierSet::from_keys(&self.modifiers, self.no_fail)
    }

    // Audio latency used for the song time [s] (Beat Saber: SettingValidations.AdjustAudioSettings,
    // the platform default without override, clamped to 0..0.3).
    pub fn effective_audio_latency(&self) -> f32 {
        // The audio clock already compensates the latency reported by the sound system; without
        // "Audiolatenz automatisch" that compensation is undone. Override and default are added like
        // in Beat Saber (song time = audio time − latency).
        let manual = if self.audio_latency_override { self.audio_latency.clamp(0.0, AUDIO_LATENCY_MAX) } else { AUDIO_LATENCY_DEFAULT };
        let reported = if self.audio_latency_auto { 0.0 } else { -crate::audio::reported_latency().unwrap_or(0.0) };
        manual + reported
    }

    pub fn get() -> Settings {
        SETTINGS.lock().unwrap().clone()
    }

    // Foveated rendering levels (gameplay, menu) and eye tracking, needed every frame.
    pub fn get_foveation() -> (u32, u32, bool) {
        let settings = SETTINGS.lock().unwrap();
        (settings.foveation_gameplay, settings.foveation_menu, settings.foveation_eye_tracked)
    }

    // Beat Saber HapticFeedbackManager.hapticFeedbackEnabled (controller setting "Haptisches
    // Feedback"): checked for every vibration, without cloning all settings.
    pub fn haptics_enabled() -> bool {
        SETTINGS.lock().unwrap().haptic_feedback
    }

    // Beat Saber "Controller" settings: position [m] and rotation [deg] offset of the sabers (Unity
    // space, applied in the space of the controller's default pose, mirrored for the left hand).
    pub fn get_controller_offset() -> ([f32; 3], [f32; 3]) {
        let settings = SETTINGS.lock().unwrap();
        (settings.controller_position, settings.controller_rotation)
    }

    pub fn get_play_space() -> PlaySpace {
        let settings = SETTINGS.lock().unwrap();

        PlaySpace {
            room_center: settings.room_center,
            room_rotation: settings.room_rotation,
        }
    }

    // Beat Saber PlayerSpecificSettings.GetEnvironmentEffectsFilterPreset: Expert+ (difficulty 4)
    // uses its own preset.
    pub fn env_effects_for(&self, expert_plus: bool) -> EnvEffects {
        if expert_plus { self.env_effects_expert_plus } else { self.env_effects }
    }

    // Beat Saber BeatmapObjectSpawnControllerHelpers.GetNoteJumpValues: Some(half jump duration
    // [s]) with "Statisch", otherwise None and the start beat offset to add to the one of the map.
    pub fn note_jump_values(&self) -> (Option<f32>, f32) {
        if self.note_jump_static {
            (Some(self.note_jump_fixed_duration.clamp(NOTE_JUMP_FIXED_DURATIONS[0], NOTE_JUMP_FIXED_DURATIONS[NOTE_JUMP_FIXED_DURATIONS.len() - 1])), 0.0)
        } else {
            (None, self.note_jump_start_beat_offset.clamp(-0.5, 0.5))
        }
    }

    pub fn arc_visibility_factor(&self) -> f32 {
        ARC_VISIBILITY_FACTORS[(self.arc_visibility as usize).min(ARC_VISIBILITY_FACTORS.len() - 1)]
    }

    // Beat Saber: PlayerHeightToJumpOffsetYProvider.JumpOffsetYForPlayerHeight [m].
    pub fn jump_offset_y(player_height: f32) -> f32 {
        ((player_height - 1.8) * 0.5).clamp(-0.2, 0.6)
    }

    pub fn update<F: FnOnce(&mut Settings)>(func: F) {
        let mut settings = SETTINGS.lock().unwrap();
        func(&mut settings);
        settings.save();
    }

    fn load() -> Settings {
        get_path()
            .and_then(|path| fs::read_to_string(path).ok())
            .and_then(|buf| serde_json::from_str::<Settings>(&buf).ok())
            .map(Settings::migrate)
            .unwrap_or_default()
    }

    // Settings stored by older versions get the new defaults of changed settings.
    fn migrate(mut self) -> Settings {
        if self.version < 1 {
            self.bloom = false;
            self.advanced_hud = true;
        }

        if self.version < 2 {
            self.foveation_eye_tracked = true; // Steam Frame: eye tracked foveation on by default.
        }

        if self.version < 3 {
            self.audio_latency_auto = true; // Measured latency of the sound system compensated.
        }

        if self.version < 4 {
            // The stored "Umgebungseffekte" stays the preset of the normal difficulties, Expert+
            // gets Beat Saber's default.
            self.env_effects_expert_plus = EnvEffects::All;
            self.adaptive_sfx = true;
            self.arcs_haptic_feedback = true;
            self.arc_visibility = ARC_VISIBILITY_STANDARD;
            self.haptic_feedback = true;
            self.menu_music_volume = 0.8;
            self.note_jump_fixed_duration = 0.5;
            self.practice_speed = 1.0;
        }

        self.version = SETTINGS_VERSION;
        self
    }

    fn save(&self) {
        let Some(path) = get_path() else {
            return;
        };

        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
        }

        if let Ok(buf) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, buf);
        }
    }
}

fn get_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("RSABER_SETTINGS") {
        return Some(PathBuf::from(path));
    }

    get_platform_path()
}

#[cfg(target_os = "windows")]
fn get_platform_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|dir| PathBuf::from(dir).join("rsaber").join("settings.json"))
}

#[cfg(target_os = "android")]
fn get_platform_path() -> Option<PathBuf> {
    None
}

#[cfg(not(any(target_os = "windows", target_os = "android")))]
fn get_platform_path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_CONFIG_HOME") && !dir.is_empty() {
        return Some(PathBuf::from(dir).join("rsaber").join("settings.json"));
    }

    std::env::var_os("HOME").map(|dir| PathBuf::from(dir).join(".config").join("rsaber").join("settings.json"))
}

// Highscores of the levels (like Beat Saber's player data), stored as JSON next to the settings
// (highscores.json): level key -> best score.

static HIGHSCORES: LazyLock<Mutex<std::collections::HashMap<String, u32>>> = LazyLock::new(|| {
    Mutex::new(get_highscores_path()
        .and_then(|path| fs::read_to_string(path).ok())
        .and_then(|buf| serde_json::from_str(&buf).ok())
        .unwrap_or_default())
});

// Path of a data file next to the settings (e.g. highscores.json, stats.json).
pub fn get_data_path(file_name: &str) -> Option<PathBuf> {
    get_path().map(|path| path.with_file_name(file_name))
}

fn get_highscores_path() -> Option<PathBuf> {
    get_path().map(|path| path.with_file_name("highscores.json"))
}

// Stores the score if it is higher than the best score of the level. Returns the previous best
// score (None: first result of the level).
pub fn update_highscore(key: &str, score: u32) -> Option<u32> {
    let mut highscores = HIGHSCORES.lock().unwrap();
    let prev_opt = highscores.get(key).copied();

    if prev_opt.is_none_or(|prev| score > prev) {
        highscores.insert(key.to_string(), score);

        if let Some(path) = get_highscores_path() {
            if let Some(dir) = path.parent() {
                let _ = fs::create_dir_all(dir);
            }

            if let Ok(buf) = serde_json::to_string_pretty(&*highscores) {
                let _ = fs::write(path, buf);
            }
        }
    }

    prev_opt
}

#[allow(dead_code)]
pub fn get_highscore(key: &str) -> Option<u32> {
    HIGHSCORES.lock().unwrap().get(key).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_jump_values_like_beat_saber() {
        // BeatmapObjectSpawnControllerHelpers.GetNoteJumpValues: dynamic adds the player's offset
        // to the map's, static gives the fixed half jump duration.
        let mut settings = Settings::default();
        settings.note_jump_start_beat_offset = -0.25;
        assert_eq!(settings.note_jump_values(), (None, -0.25));

        settings.note_jump_static = true;
        settings.note_jump_fixed_duration = 0.7;
        assert_eq!(settings.note_jump_values(), (Some(0.7), 0.0));

        settings.note_jump_fixed_duration = 3.0; // Clamped to the list (0.2 .. 1.0 s)
        assert_eq!(settings.note_jump_values(), (Some(1.0), 0.0));
    }

    #[test]
    fn defaults_and_presets_like_beat_saber() {
        // PlayerSpecificSettings constructor.
        let settings = Settings::default();
        assert_eq!(settings.env_effects, EnvEffects::StrobeFilter);
        assert_eq!(settings.env_effects_expert_plus, EnvEffects::All);
        assert!(settings.adaptive_sfx && settings.arcs_haptic_feedback && settings.auto_player_height);
        assert!(!settings.auto_restart && !settings.hide_note_spawn_effect && !settings.note_jump_static);
        assert_eq!(settings.arc_visibility_factor(), 1.0);
        assert!((settings.player_height - 1.7).abs() < 1.0e-6);

        // GetEnvironmentEffectsFilterPreset: Expert+ uses its own preset.
        assert_eq!(settings.env_effects_for(true), EnvEffects::All);
        assert_eq!(settings.env_effects_for(false), EnvEffects::StrobeFilter);
    }
}
