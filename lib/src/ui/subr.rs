use std::cell::RefCell;
use std::rc::Rc;

use cgmath::{InnerSpace, Quaternion, Vector3};

use crate::render::model::{Color, Pointer, SABER_DIR, Saber, SaberVisibility, TubeLight, Window};
use crate::scene::{SceneInput, ScenePose};
use crate::ui::{UIEvent, slintimpl};

const ACTIVE: f32 = 0.15; // [m]

// Pointer laser and cursor like in the Beat Saber menu (VRPointer: _laserPointerWidth 0.003,
// _defaultLaserPointerLength 5 without a hit; laser prefab VRLaserPointer, material
// BlueGlowLaserPointer _Color (0.125, 0.753, 1); cursor prefab VRCursor scale 0.03, material
// UICursor _Color (0, 0.502, 1)). The laser has the same color with and without a hit.
const LASER_RADIUS: f32 = 0.0015; // [m]
const LASER_IDLE_LENGTH: f32 = 5.0; // [m]
const LASER_COLOR_ACTIVE: Color = Color([0.125, 0.753, 1.0]);
const LASER_COLOR_IDLE: Color = LASER_COLOR_ACTIVE;
const CURSOR_RADIUS: f32 = 0.015; // [m]
const CURSOR_COLOR: Color = Color([0.0, 0.502, 1.0]);

// Rumble when the pointer enters an interactable element (VRInputModule._rumblePreset:
// duration 0.01 s, strength 1).
const HOVER_HAPTIC: (f32, f32) = (0.01, 1.0);

pub struct UISubr {
    inner: RefCell<Inner>,
}

struct Inner {
    pending_clicks: u32, // Button clicks of the windows (UiFx), see take_clicks().
    prev_click_l: Option<bool>,
    prev_click_r: Option<bool>,
    active_saber: ActiveSaber,
    active_info_opt: Option<ActiveInfo>,
}

enum ActiveSaber {
    Left,
    Right,
}

struct ActiveInfo {
    window: Rc<Window>,
    last_move: Option<(f32, f32)>,
}

impl UISubr {
    pub fn new() -> Self {
        Self {
            inner: RefCell::new(Inner {
                pending_clicks: 0,
                prev_click_l: None,
                prev_click_r: None,
                active_saber: ActiveSaber::Right, // Right saber is active by default.
                active_info_opt: None,
            })
        }
    }

    pub fn reset(&self) {
        let mut inner = self.inner.borrow_mut();

        // Keep active saber during reset.

        inner.prev_click_l = None;
        inner.prev_click_r = None;
        inner.active_info_opt = None;
    }

    #[expect(clippy::too_many_arguments)]
    pub fn update(&self, saber_l: &Saber, saber_r: &Saber, pointer: &Pointer, laser: &TubeLight, cursor: &TubeLight, windows: &[&Rc<Window>], scene_input: &SceneInput) {
        let mut inner = self.inner.borrow_mut();

        let pose_l_opt = &scene_input.pose_l_opt;
        let pose_r_opt = &scene_input.pose_r_opt;

        // Update sabers.

        Self::update_saber(saber_l, pose_l_opt);
        Self::update_saber(saber_r, pose_r_opt);

        // Detect trigger (rising edge) click.

        let click_l = Self::update_click(&mut inner.prev_click_l, pose_l_opt);
        let click_r = Self::update_click(&mut inner.prev_click_r, pose_r_opt);

        // Determine active saber.

        let active_saber = &mut inner.active_saber;
        let mut click = false;

        if click_l && click_r {
            // Click both sabers at the same time: no action.
        } else if click_l {
            *active_saber = ActiveSaber::Left;
            click = true;
        } else if click_r {
            *active_saber = ActiveSaber::Right;
            click = true;
        } else {
            // No click: keep active saber.
        }

        // Query pose.

        let pose_opt = match active_saber {
            ActiveSaber::Left => pose_l_opt,
            ActiveSaber::Right => pose_r_opt,
        };

        // Check window<->saber intersection.

        let mut pointer_visible = false;

        if let Some(pose) = *pose_opt {
            if pose.get_render() {
                pointer_visible = true;
            }
            
            let mut pointer_scale = ACTIVE;
            let mut have_window = false;

            // Determine input window:
            // - Should be visible.
            // - Intersection returns with the smallest distance.

            if let Some((window, d, x, y)) = windows.iter()
                .filter_map(|window| window.intersect(pose).map(|(d, x, y)| (window, d, x, y)))
                .min_by(|(_, _, _, d1), (_, _, _, d2)| d1.total_cmp(d2)) {
                // If the active window is changed, then send UIEvent::PointerExit to
                // the previous window.

                if let Some(active_info) = &inner.active_info_opt && !Rc::ptr_eq(&active_info.window, window) {
                    active_info.window.handle_event(UIEvent::PointerExit);
                }

                // Handle event.

                let mut active_info = ActiveInfo {
                    window: Rc::clone(window),
                    last_move: None,
                };

                let scroll = pose.get_scroll();

                let event_opt = if click {
                    Some(UIEvent::PointerPress(x, y))
                } else if scroll != (0.0, 0.0) { // TODO: provide method to determine zero?
                    Some(UIEvent::PointerScroll(x, y, scroll.0, scroll.1))
                } else {
                    active_info.last_move = Some((x, y));

                    // Send UIEvent::PointerMove only if the position has been changed:
                    // - This is to reduce the number of events sent to the UI thread.
                    // - Mostly relevant if the pose is controlled by mouse.

                    if let Some(active_info) = &inner.active_info_opt && Rc::ptr_eq(&active_info.window, window) && let Some(last_move) = &active_info.last_move && *last_move == (x, y) {
                        None
                    } else {
                        Some(UIEvent::PointerMove(x, y))
                    }
                };

                inner.active_info_opt = Some(active_info);

                if let Some(event) = event_opt {
                    window.handle_event(event);
                }
                
                pointer_scale = d;
                have_window = true;
            }

            if !have_window && let Some(active_info) = inner.active_info_opt.take() {
                active_info.window.handle_event(UIEvent::PointerExit);
            }

            pointer.set_scale(pointer_scale);
            pointer.set_pos(pose.get_pos());
            pointer.set_rot(pose.get_rot());

            // Laser with glow, and a cursor where it hits the window.

            if have_window {
                laser.set_transform(&Vector3::new(LASER_RADIUS, LASER_RADIUS, pointer_scale), pose.get_rot(), pose.get_pos());
                laser.set_color(&LASER_COLOR_ACTIVE);
                laser.set_glow_param([0.3, 0.7, 0.4, 0.01]);

                let hit = pose.get_pos() + pose.get_rot() * SABER_DIR.normalize() * (pointer_scale - 0.01);
                cursor.set_transform(&Vector3::new(CURSOR_RADIUS, CURSOR_RADIUS, 2.0 * CURSOR_RADIUS), &Quaternion::new(1.0, 0.0, 0.0, 0.0), &(hit - Vector3::new(0.0, 0.0, CURSOR_RADIUS)));
                cursor.set_color(&CURSOR_COLOR);
                cursor.set_glow_param([0.25, 1.0, 0.6, 0.5]);
                cursor.set_visible(pointer_visible);

            } else {
                laser.set_transform(&Vector3::new(LASER_RADIUS, LASER_RADIUS, LASER_IDLE_LENGTH), pose.get_rot(), pose.get_pos());
                laser.set_color(&LASER_COLOR_IDLE);
                laser.set_glow_param([0.3, 0.7, 0.2, -0.9]);
                cursor.set_visible(false);
            }

            laser.set_visible(pointer_visible);

            // Feedback of the windows (UiFx, from the UI thread): the controller of the pointer
            // vibrates when an interactable element is entered (Beat Saber has no haptics on the
            // click itself), the clicks are taken by the scene (click sound).

            let (hovers, clicks) = slintimpl::take_ui_fx();
            if hovers > 0 {
                pose.apply_haptic_preset(HOVER_HAPTIC.0, HOVER_HAPTIC.1);
            }
            inner.pending_clicks += clicks;
        } else {
            if let Some(active_info) = inner.active_info_opt.take() {
                active_info.window.handle_event(UIEvent::PointerExit);
            }

            laser.set_visible(false);
            cursor.set_visible(false);
        }

        pointer.set_visible(pointer_visible);
    }

    // Button clicks since the last call (Beat Saber: BasicUIAudioManager plays a click sound).
    pub fn take_clicks(&self) -> u32 {
        std::mem::take(&mut self.inner.borrow_mut().pending_clicks)
    }

    fn update_saber(saber: &Saber, pose_opt: &Option<&dyn ScenePose>) {
        if let Some(pose) = pose_opt && pose.get_render() {
            saber.set_visible(SaberVisibility::Handle);
            saber.set_pos(pose.get_pos());
            saber.set_rot(pose.get_rot());
        } else {
            saber.set_visible(SaberVisibility::Hidden);
        }
    }

    fn update_click(prev_click: &mut Option<bool>, pose_opt: &Option<&dyn ScenePose>) -> bool {
        let mut click_triggered = false;

        *prev_click = if let Some(pose) = pose_opt {
            let click = pose.get_click();

            if prev_click.is_some() && !prev_click.unwrap() && click {
                click_triggered = true;
            }

            Some(click)
        } else {
            None
        };

        click_triggered
    }
}
