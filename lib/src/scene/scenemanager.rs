use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Instant;

use cgmath::{Quaternion, Vector3};
use tokio::runtime::Runtime;
use wgpu::CommandEncoder;

use crate::asset::AssetManagerRc;
use crate::audio::AudioEngineRc;
use crate::net::NetManager;
use crate::output::{Frame, OutputDeviceRc};
use crate::render::RenderGraph;
use crate::render::fade::{self, Fade};
use crate::settings::Settings;
use crate::ui::{UIManager, UIManagerRc, UISubr};
use crate::util::StatsRc;

// Quit of the application, requested by the "Beenden" button of the main menu (Beat Saber:
// MainFlowCoordinator.HandleMainMenuViewControllerDidFinish, quit: FadeOutInstant and
// Application.Quit). The outputs end their main loop when it is set.
static QUIT_REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn request_quit() {
    QUIT_REQUESTED.store(true, std::sync::atomic::Ordering::Relaxed);
}

pub fn quit_requested() -> bool {
    QUIT_REQUESTED.load(std::sync::atomic::Ordering::Relaxed)
}

pub trait SceneFactory {
    type Scene: Scene + 'static;
    type Error;

    fn load(self, asset_mgr: AssetManagerRc, output_device: OutputDeviceRc, stats: StatsRc, audio_engine: AudioEngineRc, ui_manager: UIManagerRc, net_manager: &NetManager) -> Result<Self::Scene, Self::Error>; // TODO: Put all these parameters into a struct?
}

pub trait Scene { // TODO: add lifecycle methods?
    fn update(&self, scene_mgr: &SceneManager, scene_input: &SceneInput);
    fn get_rg(&self) -> &RenderGraph;
}

pub struct SceneInput<'a> {
    // As we are using Scene as a trait object, we can't have type parameters
    // for SceneInput. Therefore, use trait object for ScenePose.
    
    pub pose_l_opt: Option<&'a dyn ScenePose>,
    pub pose_r_opt: Option<&'a dyn ScenePose>,

    // Position of the head (center between the eyes) in game space, if known.
    pub head_pos_opt: Option<Vector3<f32>>,

    // Rotation of the head in game space (frame: x right, y forward, z up), if known.
    pub head_rot_opt: Option<Quaternion<f32>>,

    // Predicted point in time when the frame being rendered becomes visible (if known).
    // The poses are predicted for the same point in time.
    pub display_instant_opt: Option<Instant>,

    // The application has the input focus (OpenXR session state FOCUSED). Without it, the level
    // pauses (Beat Saber: PauseController.HandleSystemStateChange, XR state loss).
    pub focused: bool,
}

pub trait ScenePose {
    fn get_pos(&self) -> &Vector3<f32>;
    fn get_rot(&self) -> &Quaternion<f32>;
    fn get_click(&self) -> bool;

    // Firm click (e.g. the full click of the trigger, not only the half press).
    fn get_firm_click(&self) -> bool {
        self.get_click()
    }

    // Button that opens the pause menu during a level (the X button; Beat Saber: the menu
    // button). Without a dedicated button (windowed mode): the firm click.
    fn get_pause_button(&self) -> bool {
        self.get_firm_click()
    }

    fn get_scroll(&self) -> ScenePoseScroll;
    fn get_render(&self) -> bool;
    fn apply_haptic(&self);

    // Haptic pulse with duration [s] and amplitude [0..1] (like the haptic presets of Beat Saber).
    fn apply_haptic_preset(&self, _duration: f32, _amplitude: f32) {
        self.apply_haptic();
    }
}

pub type ScenePoseScroll = (f32, f32);

type SceneBox = Box<dyn Scene>;

pub struct SceneManager {
    asset_mgr: AssetManagerRc,
    output_device: OutputDeviceRc,
    stats: StatsRc,
    audio_engine: AudioEngineRc,
    ui_manager: UIManagerRc,
    ui_subr: UISubr,
    net_manager: NetManager,
    next_scene_opt: RefCell<Option<SceneBox>>,
    in_render: Cell<bool>,
    fade: RefCell<Fade>,
    fade_instant_opt: Cell<Option<Instant>>, // Last update of the fade.
    transition_opt: RefCell<Option<Transition>>,
    load_error_opt: RefCell<Option<String>>,
    inner: RefCell<Inner>,
}

// Loads the next scene at the end of the fade out.
type Transition = Box<dyn FnOnce(&SceneManager) -> Result<(), String>>;

struct Inner {
    scene_opt: Option<SceneBox>,
    size_opt: Option<(u32, u32)>,
}

impl SceneManager {
    pub fn new(asset_mgr: AssetManagerRc, output_device: OutputDeviceRc, stats: StatsRc, audio_engine: AudioEngineRc) -> Self {
        // Init UI subsystem.

        let ui_manager = Rc::new(UIManager::new(Rc::clone(&output_device)));
        let ui_subr = UISubr::new();

        // Init async runtime: at the moment it is created outside of NetManager,
        // since in the future we can have additional subsystems which are using the
        // async runtime.

        let async_runtime = Arc::new(Runtime::new().expect("Failed to initialize async runtime")); // TODO: Specify config parameters?
        let net_manager = NetManager::new(async_runtime);

        let inner = Inner {
            scene_opt: None,
            size_opt: None,
        };

        Self {
            asset_mgr,
            output_device,
            stats,
            audio_engine,
            ui_manager,
            ui_subr,
            net_manager,
            next_scene_opt: RefCell::new(None),
            in_render: Cell::new(false),
            fade: RefCell::new(Fade::new()),
            fade_instant_opt: Cell::new(None),
            transition_opt: RefCell::new(None),
            load_error_opt: RefCell::new(None),
            inner: RefCell::new(inner),
        }
    }

    pub fn load<F: SceneFactory>(&self, factory: F) -> Result<(), F::Error> {
        {
            let mut next_scene_opt = self.next_scene_opt.borrow_mut();
            assert!(next_scene_opt.is_none());

            let next_scene = factory.load(Arc::clone(&self.asset_mgr), Rc::clone(&self.output_device), Arc::clone(&self.stats), Rc::clone(&self.audio_engine), Rc::clone(&self.ui_manager), &self.net_manager);

            // Drop cache after scene load, so the next load will be
            // started with empty cache.

            self.output_device.clear_cache();

            let next_scene = Box::new(next_scene?); // TODO: Load next scene: this is going to block the renderloop. Do it on different thread?
            *next_scene_opt = Some(next_scene);
        }

        if !self.in_render.get() {
            self.change_scene();
        }

        Ok(())
    }

    // Scene transition like in Beat Saber (GameScenesManager): the current scene goes on while it
    // fades to black in the given time, then the next one is loaded and fades in. If the load
    // fails, the current scene fades in again (see take_load_error()). Ignored during a transition.
    pub fn start_transition<F: SceneFactory + 'static>(&self, duration: f32, factory: F) where F::Error: std::fmt::Display {
        let mut transition_opt = self.transition_opt.borrow_mut();

        if transition_opt.is_none() {
            *transition_opt = Some(Box::new(move |scene_mgr| scene_mgr.load(factory).map_err(|e| e.to_string())));
            self.fade.borrow_mut().fade_out(duration);
        }
    }

    pub fn in_transition(&self) -> bool {
        self.transition_opt.borrow().is_some()
    }

    // Error of the last transition.
    pub fn take_load_error(&self) -> Option<String> {
        self.load_error_opt.borrow_mut().take()
    }

    // Fade of the frame, change of the scenes when it is black.
    fn update_fade(&self) {
        // The frame before the load is black, the time of the load doesn't count for the fade in.

        let is_out = self.fade.borrow().is_out();
        let transition_opt = if is_out { self.transition_opt.borrow_mut().take() } else { None };

        if let Some(transition) = transition_opt {
            if let Err(e) = transition(self) {
                *self.load_error_opt.borrow_mut() = Some(e);
            }

            self.fade.borrow_mut().fade_in();
            self.fade_instant_opt.set(None);
        }

        let now = Instant::now();
        let dt = self.fade_instant_opt.replace(Some(now)).map_or(0.0, |last| now.duration_since(last).as_secs_f32());

        let mut fade = self.fade.borrow_mut();
        fade.update(dt);

        if quit_requested() {
            fade.black();
        }

        fade::set_value(fade.get_value());
        self.audio_engine.set_gain(fade.get_audio_gain(Settings::get().volume));
    }

    pub fn configure(&self, width: u32, height: u32) {
        let mut inner = self.inner.borrow_mut();
        inner.size_opt = Some((width, height));

        let scene = inner.scene_opt.as_ref().unwrap();
        let rg = scene.get_rg();
        rg.configure(width, height);
    }

    pub fn render(&self, scene_input: &SceneInput, encoder: &mut CommandEncoder, frame: &dyn Frame, node_done: &mut dyn FnMut(&mut CommandEncoder, usize, &'static str)) {
        // Frame is received as a trait object, so we don't have to
        // utilize type parameters.

        self.update_fade();

        {
            let inner = self.inner.borrow();
            assert!(inner.size_opt.is_some());
            let scene = inner.scene_opt.as_ref().unwrap();
            
            self.in_render.set(true); // Prevent immediate scene change, see load().
            let instant = std::time::Instant::now();
            scene.update(self, scene_input);
            self.stats.get_inner_mut().cpu_update = instant.elapsed().as_micros().try_into().unwrap_or(u32::MAX);
            self.in_render.set(false);
        }

        // If we have loaded a next scene:
        // - Don't do rendering of the current scene.
        // - The next invocation of render() will render the next scene to have scene.update() called.

        if !self.change_scene() {
            let inner = self.inner.borrow();
            let scene = inner.scene_opt.as_ref().unwrap();
            let rg = scene.get_rg();
            let instant = std::time::Instant::now();
            rg.render(encoder, frame, node_done);
            self.stats.get_inner_mut().cpu_record = instant.elapsed().as_micros().try_into().unwrap_or(u32::MAX);
        }
    }

    pub fn get_ui_subr(&self) -> &UISubr {
        &self.ui_subr
    }

    fn change_scene(&self) -> bool {
        let mut next_scene_opt = self.next_scene_opt.borrow_mut();
        if let Some(next_scene) = next_scene_opt.take() {
            // Replace current scene with next scene.

            let mut inner = self.inner.borrow_mut();

            if let Some((width, height)) = inner.size_opt {
                let rg = next_scene.get_rg();
                rg.configure(width, height);
            }

            inner.scene_opt = Some(next_scene); // TODO: Drop current scene: this is going to block the renderloop. Do it on different thread?

            self.ui_subr.reset();

            true
        } else {
            false
        }
    }
}
