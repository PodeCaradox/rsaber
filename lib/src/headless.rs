// The whole application without a GPU, sound device and headset: wgpu's noop backend validates
// all pipelines, bind groups, buffers and passes with the limits and features of the XR output,
// so a wrong binding, a limit that is too low or a panic in a scene shows up here. Nothing is
// drawn, the picture itself can't be checked.
//
// Both tests are ignored by default (a process can have only one UI thread, and they need their own settings):
//   RSABER_SETTINGS=/tmp/x/settings.json cargo test --release -p rsaber_lib --lib headless::smoke -- --ignored
// More with imported data (own Beat Saber installation):
//   RSABER_ENVS=<directory of the packs>
//   RSABER_HEADLESS_MAPS=<directories with maps (zip), separated like PATH>, headless::maps

use std::io::Read;
use std::sync::{Arc, Mutex};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use cgmath::{Deg, Matrix4, Quaternion, Rotation3, Vector3};
use hashbrown::HashMap;
use wgpu::{Device, Extent3d, TextureDescriptor, TextureDimension, TextureUsages, TextureView, TextureViewDescriptor, TextureViewDimension};

use crate::asset::{AssetError, AssetFileBox, AssetManagerRc, AssetManagerTrait, AssetResult, BytesAssetFile, EmbedAssetManager};
use crate::audio::{AudioEngine, AudioEngineRc, NULL_SPEED};
use crate::environment;
use crate::output::{Frame, GAMEPLAY_ACTIVE, OutputInfo, ViewMat};
use crate::render::Render;
use crate::scene::{GameParam, MenuParam, SceneInput, ScenePose, ScenePoseScroll};
use crate::settings::{EnvEffects, Settings};
use crate::songinfo::SongInfo;
use crate::util::Stats;

// Messages of all panics, also of the UI and sound threads.
static PANICS: Mutex<Vec<String>> = Mutex::new(Vec::new());

// Validation errors of wgpu (in the application, the first one is a panic).
static GPU_ERRORS: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn check_gpu_errors() {
    let errors = GPU_ERRORS.lock().unwrap();
    assert!(errors.is_empty(), "wgpu errors:\n{}", errors.join("\n---\n"));
}

struct TestFrame {
    color_view: TextureView,
    cam_pos: Vector3<f32>,
    view_m: [ViewMat; 2],
    head_m: Matrix4<f32>,
}

impl Frame for TestFrame {
    fn get_color_view(&self) -> &TextureView {
        &self.color_view
    }

    fn get_cam_pos(&self) -> &Vector3<f32> {
        &self.cam_pos
    }

    fn get_view_m(&self) -> &[u8] {
        bytemuck::cast_slice(&self.view_m)
    }

    fn get_head_m(&self) -> &Matrix4<f32> {
        &self.head_m
    }

    fn end(self) {
    }
}

struct Pose {
    pos: Vector3<f32>,
    rot: Quaternion<f32>,
    click: bool,
    pause: bool,
}

impl ScenePose for Pose {
    fn get_pos(&self) -> &Vector3<f32> {
        &self.pos
    }

    fn get_rot(&self) -> &Quaternion<f32> {
        &self.rot
    }

    fn get_click(&self) -> bool {
        self.click
    }

    fn get_pause_button(&self) -> bool {
        self.pause
    }

    fn get_scroll(&self) -> ScenePoseScroll {
        (0.0, 0.0)
    }

    fn get_render(&self) -> bool {
        true
    }

    fn apply_haptic(&self) {
    }
}

// Files of a map in memory (names without case, like SongZipRequest).
#[derive(Clone)]
struct Files(HashMap<String, Arc<[u8]>>);

impl Files {
    fn set(&mut self, name: &str, data: impl Into<Vec<u8>>) {
        self.0.insert(format!("/{}", name.to_lowercase()), Arc::from(data.into()));
    }

    fn rc(&self) -> AssetManagerRc {
        Arc::new(self.clone())
    }

    fn song(&self) -> SongInfo {
        SongInfo::load(self.rc()).expect("Unable to load the map")
    }
}

impl AssetManagerTrait for Files {
    fn open(&self, name: &str) -> AssetResult<AssetFileBox> {
        Ok(Box::new(BytesAssetFile::new(Arc::clone(self.0.get(&name.to_lowercase()).ok_or(AssetError::NotFound)?))))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Hands {
    None,
    Rest,
    Swing,
    Pause, // Pause button pressed.
}

struct App {
    device: Device,
    render: Render,
    audio_engine: AudioEngineRc,
    color_view: TextureView,
    rand: u32,
    frames: u32,
}

impl App {
    fn new() -> Self {
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            PANICS.lock().unwrap_or_else(|e| e.into_inner()).push(info.to_string());
            hook(info);
        }));

        let (device, _queue, output_device) = OutputInfo::new_noop_device();
        device.on_uncaptured_error(Arc::new(|e| {
            // Every different error is reported at the end of the test.
            let e = e.to_string();
            let mut errors = GPU_ERRORS.lock().unwrap();
            if !errors.contains(&e) {
                errors.push(e);
            }
        }));
        let audio_engine = std::rc::Rc::new(AudioEngine::new_null());
        audio_engine.start();

        let render = Render::new(Arc::new(EmbedAssetManager::new()), output_device, Arc::new(Stats::new("")), std::rc::Rc::clone(&audio_engine));
        let color_view = Self::create_color_view(&device, 256, 256);
        render.configure(256, 256);

        Self {
            device,
            render,
            audio_engine,
            color_view,
            rand: 1,
            frames: 0,
        }
    }

    fn create_color_view(device: &Device, width: u32, height: u32) -> TextureView {
        device.create_texture(&TextureDescriptor {
            label: None,
            size: Extent3d { width, height, depth_or_array_layers: 2 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        }).create_view(&TextureViewDescriptor { dimension: Some(TextureViewDimension::D2Array), ..Default::default() })
    }

    // Pseudo random number 0..1 (the same in every run).
    fn random(&mut self) -> f32 {
        self.rand = self.rand.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (self.rand >> 8) as f32 / (1 << 24) as f32
    }

    fn frame(&mut self, hands: Hands) {
        let head_pos = Vector3::new(0.0, 0.0, 1.7);

        // Game space (z up) -> view space (-z forward).
        let to_view = Matrix4::new(1.0, 0.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 1.0);
        let head_m: Matrix4<f32> = to_view * Matrix4::from_translation(-head_pos);
        let (near, far) = (0.1, 100.0);
        let proj_m = Matrix4::new(1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, near / (far - near), -1.0, 0.0, 0.0, far * near / (far - near), 0.0);
        let view_m: ViewMat = (proj_m * head_m).into();

        let mut poses = [-1.0_f32, 1.0].map(|side| Pose {
            pos: Vector3::new(0.25 * side, 0.2, 1.1),
            rot: Quaternion::from_angle_x(Deg(-80.0)),
            click: false,
            pause: hands == Hands::Pause,
        });

        if hands == Hands::Swing {
            for (pose, side) in poses.iter_mut().zip([-1.0, 1.0]) {
                // Random swings through the lanes, with clicks (so also the menus get them).
                let t = self.frames as f32 * 0.35;
                pose.pos = Vector3::new(0.3 * side + 0.4 * (self.random() - 0.5), 0.3, 1.1 + 0.5 * (self.random() - 0.5));
                pose.rot = Quaternion::from_angle_z(Deg(40.0 * (self.random() - 0.5))) * Quaternion::from_angle_x(Deg(-90.0 + 70.0 * (t * side).sin()));
                pose.click = self.random() < 0.3;
            }
        }

        let input = SceneInput {
            pose_l_opt: (hands != Hands::None).then_some(&poses[0]),
            pose_r_opt: (hands != Hands::None).then_some(&poses[1]),
            head_pos_opt: Some(head_pos),
            head_rot_opt: Some(Quaternion::from_angle_z(Deg(0.0))),
            display_instant_opt: Some(Instant::now() + Duration::from_millis(15)),
            focused: true,
        };

        let frame = TestFrame {
            color_view: self.color_view.clone(),
            cam_pos: head_pos,
            view_m: [view_m; 2],
            head_m,
        };

        self.render.render(frame, &input);
        self.device.poll(wgpu::PollType::Poll).expect("Unable to poll");
        self.frames += 1;

        let panics = PANICS.lock().unwrap();
        assert!(panics.is_empty(), "Panic in a thread: {:?}", panics);
    }

    // Frames for a time (at most about 250 per second).
    fn run(&mut self, secs: f32, hands: Hands) {
        let start = Instant::now();
        while start.elapsed().as_secs_f32() < secs {
            self.frame(hands);
            std::thread::sleep(Duration::from_millis(4));
        }
    }

    fn quit_level(&mut self) {
        self.render.get_scene_manager().start_transition(0.05, MenuParam::new());
        self.run(0.2, Hands::Rest);
    }

    // Starts a level (after the running transition). Returns false if it can't be loaded, then the
    // menu stays (it takes the error).
    fn start(&mut self, param: GameParam) -> bool {
        while self.render.get_scene_manager().in_transition() {
            self.frame(Hands::Rest);
        }

        self.render.get_scene_manager().start_transition(0.02, param);

        while self.render.get_scene_manager().in_transition() {
            self.frame(Hands::Rest);
        }

        self.frame(Hands::Rest);
        GAMEPLAY_ACTIVE.load(Ordering::Relaxed)
    }
}

fn info(env: &str) -> String {
    format!(r#"{{"_version":"2.0.0","_songName":"Test","_songSubName":"","_songAuthorName":"A","_levelAuthorName":"B","_beatsPerMinute":120,"_shuffle":0,"_shufflePeriod":0.5,"_previewStartTime":0,"_previewDuration":10,"_songFilename":"song.mp3","_coverImageFilename":"cover.jpg","_environmentName":"{env}","_allDirectionsEnvironmentName":"GlassDesertEnvironment","_songTimeOffset":0,
        "_difficultyBeatmapSets":[{{"_beatmapCharacteristicName":"Standard","_difficultyBeatmaps":[{{"_difficulty":"ExpertPlus","_difficultyRank":9,"_beatmapFilename":"map.dat","_noteJumpMovementSpeed":16,"_noteJumpStartBeatOffset":0}}]}}]}}"#)
}

// Map with a beat of everything (notes, bombs, walls, all light events) until the given beat.
fn dense_map(beats: u32) -> String {
    let mut notes = Vec::new();
    let mut events = Vec::new();
    let mut obstacles = Vec::new();
    let mut sliders = Vec::new();

    for beat in 1..beats {
        notes.push(format!(r#"{{"_time":{beat},"_lineIndex":{},"_lineLayer":{},"_type":{},"_cutDirection":{}}}"#, beat % 4, beat % 3, [0, 1, 3][beat as usize % 3], beat % 9));
        notes.push(format!(r#"{{"_time":{beat},"_lineIndex":{},"_lineLayer":{},"_type":{},"_cutDirection":{}}}"#, (beat + 1) % 4, beat % 3, [1, 0, 1][beat as usize % 3], beat % 9));

        if beat % 4 == 0 {
            obstacles.push(format!(r#"{{"_time":{beat},"_lineIndex":{},"_type":{},"_duration":1.5,"_width":1}}"#, if beat % 8 == 0 { 0 } else { 3 }, beat / 4 % 2));
            sliders.push(format!(r#"{{"_colorType":0,"_headTime":{beat},"_headLineIndex":1,"_headLineLayer":0,"_headControlPointLengthMultiplier":1,"_headCutDirection":1,"_tailTime":{},"_tailLineIndex":2,"_tailLineLayer":2,"_tailControlPointLengthMultiplier":1,"_tailCutDirection":0,"_sliderMidAnchorMode":0}}"#, beat + 2));
        }

        for (index, ty) in [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 16, 17, 18, 19].into_iter().enumerate() {
            events.push(format!(r#"{{"_time":{},"_type":{ty},"_value":{},"_floatValue":1}}"#, beat as f32 + index as f32 / 20.0, (beat + index as u32) % 13));
        }
    }

    format!(r#"{{"_version":"2.6.0","_notes":[{}],"_obstacles":[{}],"_sliders":[{}],"_events":[{}],"_waypoints":[]}}"#, notes.join(","), obstacles.join(","), sliders.join(","), events.join(","))
}

fn menu_mp3() -> Vec<u8> {
    let mut data = Vec::new();
    EmbedAssetManager::new().open_or_err("/audio/menu.mp3").read_or_err().read_to_end(&mut data).unwrap();
    data
}

fn files(env: &str, map: &str) -> Files {
    let mut files = Files(HashMap::new());
    files.set("Info.dat", info(env));
    files.set("map.dat", map);
    files.set("song.mp3", menu_mp3());
    files
}

fn param(files: &Files) -> GameParam {
    GameParam::new(files.rc(), files.song(), 0, #[cfg(feature = "test")] false)
}

fn check_settings_path() {
    assert!(std::env::var_os("RSABER_SETTINGS").is_some(), "RSABER_SETTINGS has to be a file for the tests (it is changed)");
}

#[test]
#[ignore = "own process"]
#[expect(clippy::print_stderr)]
fn smoke() {
    check_settings_path();
    Settings::update(|settings| {
        settings.no_fail = false;
        settings.show_perf = true;
    });

    let mut app = App::new();
    app.run(1.0, Hands::None);
    app.run(2.0, Hands::Rest);

    let dense = files("DefaultEnvironment", &dense_map(300));

    // Fail without a swing, results, menu.
    NULL_SPEED.store(4, Ordering::Relaxed);
    assert!(app.start(param(&dense)));
    app.run(6.0, Hands::Rest);
    app.run(1.0, Hands::None);

    // Fast restarts, in all states of the level.
    for wait in [0.0, 0.05, 0.3, 1.0] {
        assert!(app.start(param(&dense)));
        app.run(wait, Hands::Swing);
    }

    // Pause and continue in quick succession, with random clicks on the pause menu.
    for _ in 0..4 {
        app.run(0.1, Hands::Rest);
        app.run(0.05, Hands::Pause);
        app.run(0.3, Hands::Swing);
    }
    app.quit_level();

    // Broken and unusual maps.
    let empty = r#"{"version":"3.0.0","bpmEvents":[],"rotationEvents":[],"colorNotes":[],"bombNotes":[],"obstacles":[],"sliders":[],"burstSliders":[],"basicBeatmapEvents":[],"colorBoostBeatmapEvents":[]}"#;
    assert!(app.start(param(&files("DefaultEnvironment", empty))));
    app.run(1.5, Hands::Swing);
    app.quit_level();

    let one_note = r#"{"_version":"2.0.0","_notes":[{"_time":0,"_lineIndex":1,"_lineLayer":0,"_type":0,"_cutDirection":1}],"_obstacles":[],"_events":[]}"#;
    assert!(app.start(param(&files("NoSuchEnvironment", one_note))));
    app.run(3.0, Hands::Rest);
    app.quit_level();

    let mut broken = files("DefaultEnvironment", one_note);
    broken.0.remove("/song.mp3");
    assert!(!app.start(param(&broken)));

    broken.set("song.mp3", *b"no sound");
    let _ = app.start(param(&broken)); // Error or a level without sound, but no panic.
    app.run(1.0, Hands::Rest);
    app.quit_level();

    broken.set("map.dat", *b"{");
    assert!(!app.start(param(&broken)));

    // Practice start after the end of the song.
    let _ = app.start(param(&dense).with_practice_settings(100_000.0, 2.0));
    app.run(1.0, Hands::Rest);
    app.quit_level();

    // Settings with other render paths.
    let all: [fn(&mut Settings); 6] = [
        |s| { s.mirror = !s.mirror; s.smoke = !s.smoke; },
        |s| { s.bloom = !s.bloom; },
        |s| { s.split_scene_profile = true; },
        |s| { s.left_handed = true; s.reduce_debris = true; s.no_texts_and_huds = true; },
        |s| { s.modifiers = crate::modifiers::MODIFIERS.iter().map(|modifier| modifier.key.to_string()).collect(); },
        |s| { s.env_effects = EnvEffects::None; s.env_effects_expert_plus = EnvEffects::None; s.note_jump_static = true; s.volume = 0.0; s.sfx_volume = 0.0; },
    ];
    for func in all {
        let old = Settings::get();
        Settings::update(func);
        assert!(app.start(param(&dense)));
        app.run(1.5, Hands::Swing);
        app.quit_level();
        app.run(0.3, Hands::Swing);
        Settings::update(|settings| *settings = old);
    }

    // All packs.
    Settings::update(|settings| settings.no_fail = true);
    for (name, _) in environment::list_packs() {
        eprintln!("environment {name}");
        assert!(environment::load(&name).is_some(), "Unable to load {name}");
        assert!(app.start(param(&files(&name, &dense_map(300)))));
        app.run(3.0, Hands::Swing);
        app.quit_level();
    }

    // Random clicks in the menu.
    app.run(5.0, Hands::Swing);
    app.audio_engine.pause();
    app.run(0.5, Hands::Rest);
    app.audio_engine.start();
    app.run(0.5, Hands::Rest);
    eprintln!("{} frames", app.frames);
    check_gpu_errors();
}

// All maps in RSABER_HEADLESS_MAPS for a moment, from the middle of the song.
#[test]
#[ignore = "own process, needs maps"]
#[expect(clippy::print_stderr)]
fn maps() {
    check_settings_path();
    Settings::update(|settings| settings.no_fail = true);
    NULL_SPEED.store(8, Ordering::Relaxed);

    let mut app = App::new();
    app.run(0.2, Hands::Rest);

    let dirs = std::env::var_os("RSABER_HEADLESS_MAPS").expect("RSABER_HEADLESS_MAPS is missing");
    let mut paths: Vec<_> = std::env::split_paths(&dirs).flat_map(|dir| std::fs::read_dir(dir).expect("Unable to read the maps")).map(|entry| entry.unwrap().path()).filter(|path| path.extension().is_some_and(|ext| ext == "zip")).collect();
    paths.sort();

    for (index, path) in paths.iter().enumerate() {
        let mut zip = zip::ZipArchive::new(std::fs::File::open(path).unwrap()).expect("Invalid zip");
        let mut files = Files(HashMap::new());
        for i in 0..zip.len() {
            let mut file = zip.by_index(i).unwrap();
            let name = file.name().unwrap().to_string();
            let mut data = Vec::new();
            file.read_to_end(&mut data).unwrap();
            files.set(&name, data);
        }

        let song = match SongInfo::load(files.rc()) {
            Ok(song) => song,
            Err(e) => {
                eprintln!("{path:?}: {e:?}");
                continue;
            },
        };

        // The first and the last difficulty.
        let count = song.get_beatmap_infos().len();
        for beatmap_index in [0, count.saturating_sub(1)] {
            let start = 20.0 + 5.0 * (index % 20) as f32;
            let info = files.song();
            let env = info.get_beatmap_infos()[beatmap_index].get_environment_name().to_string();
            let load = Instant::now();
            let loaded = app.start(GameParam::new(files.rc(), info, beatmap_index, #[cfg(feature = "test")] false).with_practice_settings(start, 1.0));
            eprintln!("{index}/{} {:?} {beatmap_index} {env} load {:.2} s {}", paths.len(), path.file_name().unwrap(), load.elapsed().as_secs_f32(), if loaded { "" } else { "NOT LOADED" });
            app.run(1.0, Hands::Swing);
        }
    }

    check_gpu_errors();
}
