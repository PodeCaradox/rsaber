use slint::{Global, SharedString};
use slint::platform::{Key, WindowEvent};

use std::sync::atomic::{AtomicU32, Ordering};

use crate::ui::{UiFx, WindowBaseConfig};

// Usage pattern:
// - Outside of crate::ui, only the slint builtins listed below are permitted.
// - Always use slintimpl namespace when referring these.
// - In the future, it can happen that we replace slint with an alternative
//   UI framework, and it is much easier to locate code which
//   needs a change.

pub use slint::{Color, ComponentHandle, Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, VecModel, Weak};

pub trait WindowUtil {
    // This trait contains useful functions to avoid bringing in too much slint
    // internals into consumers.

    fn set_input_enabled<'a>(&'a self, enabled: bool) where WindowBaseConfig<'a>: Global<'a, Self>, Self: Sized;
    fn handle_key<S: AsRef<str>>(&self, key: S);
    fn handle_key_end(&self);
    // Hover haptics and click sounds of the buttons (global UiFx), see take_ui_fx().
    fn set_ui_fx<'a>(&'a self) where UiFx<'a>: Global<'a, Self>, Self: Sized;
}

// Feedback events of the windows (UI thread), taken by the scenes (take_ui_fx).
static UI_FX_HOVERS: AtomicU32 = AtomicU32::new(0);
static UI_FX_CLICKS: AtomicU32 = AtomicU32::new(0);

// Returns (hovers, clicks) since the last call: the pointer entered an interactable element
// (Beat Saber: VRInputModule rumble), a button was clicked (BasicUIAudioManager click sound).
pub fn take_ui_fx() -> (u32, u32) {
    (UI_FX_HOVERS.swap(0, Ordering::Relaxed), UI_FX_CLICKS.swap(0, Ordering::Relaxed))
}

impl<C: ComponentHandle> WindowUtil for C {
    fn set_input_enabled<'a>(&'a self, enabled: bool) where WindowBaseConfig<'a>: Global<'a, Self>, Self: Sized {
        let config = self.global::<WindowBaseConfig>();
        config.set_input_enabled(enabled);
    }

    fn handle_key<S: AsRef<str>>(&self, key: S) {
        handle_key_impl(self, key.as_ref().into());
    }

    fn handle_key_end(&self) {
        handle_key_impl(self, Key::End.into());
    }

    fn set_ui_fx<'a>(&'a self) where UiFx<'a>: Global<'a, Self>, Self: Sized {
        let ui_fx = self.global::<UiFx>();
        ui_fx.on_hover(|| {
            UI_FX_HOVERS.fetch_add(1, Ordering::Relaxed);
        });
        ui_fx.on_click(|| {
            UI_FX_CLICKS.fetch_add(1, Ordering::Relaxed);
        });
    }
}

fn handle_key_impl<C: ComponentHandle>(comp: &C, text: SharedString) {
    let window = comp.window();
    window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    window.dispatch_event(WindowEvent::KeyReleased { text });
}
