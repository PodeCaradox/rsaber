// Effects of the level failed and the pause/resume sequence, with the values of Beat Saber's
// prefabs and animation clips (read from the own installation with tools like
// tools/bs_env_import; only the numbers are used here).

use crate::animcurve::{eval, Key};

// GameSongController.FailStopSong -> AudioPitchGainEffect "FailPitchGainEffect" (GameCore
// scenes): _duration 2, pitch = start pitch * _pitchCurve(t / duration), volume = _gainCurve(t /
// duration) * volumeScale (1). At the end the song stops.
pub const FAIL_EFFECT_DURATION: f32 = 2.0; // [s]

const FAIL_PITCH_CURVE: [Key; 2] = [
    Key::new(0.0, 1.0, 0.0, 0.0),
    Key::new(1.0, 0.0, -1.0, -1.0),
];

const FAIL_GAIN_CURVE: [Key; 3] = [
    Key::new(0.0, 1.0, 0.0, 0.0),
    Key::new(0.85, 1.0, 0.0, 0.0),
    Key::new(1.0, 0.0, 0.0, 0.0),
];

// (pitch, gain) of the song at the time [s] since the level failed.
pub fn fail_pitch_gain(elapsed: f32) -> (f32, f32) {
    let t = (elapsed / FAIL_EFFECT_DURATION).clamp(0.0, 1.0);
    (eval(&FAIL_PITCH_CURVE, t), eval(&FAIL_GAIN_CURVE, t))
}

// PauseMenuManager.StartResumeAnimation -> PauseAnimationController (Animator trigger
// "ResumeFromPause"): clip "ResumeFromPause", 61 frames at 60 fps, its event
// ResumeFromPauseAnimationDidFinish at the end resumes the game (PauseController.
// HandlePauseMenuManagerDidFinishResumeAnimation -> GamePause.Resume: song, sabers, score).
pub const RESUME_DURATION: f32 = 61.0 / 60.0; // [s]

// The clip disables the menu canvas (Wrapper/MenuWrapper/Canvas m_Enabled 0) and shows the
// "Resume" canvas: Wrapper/Resume/FGCircle, an Image (sprite "Circle", white, Filled, Radial360,
// origin top, clockwise) of 1 m at 1.5 m height, 3 m in front of the player.
const RESUME_ALPHA_CURVE: [Key; 3] = [
    Key::new(5.0 / 60.0, 0.0, 0.0, 0.0),
    Key::new(0.25, 1.0, 0.0, 0.0),
    Key::new(1.0, 0.0, 0.0, 0.0),
];

const RESUME_FILL_CURVE: [Key; 2] = [
    Key::new(0.0, 1.0, -1.0, -1.0),
    Key::new(1.0, 0.0, -1.0, -1.0),
];

pub const RESUME_CIRCLE_POS: [f32; 3] = [0.0, 3.0, 1.5]; // [m] (x, forward, height)
pub const RESUME_CIRCLE_SIZE: f32 = 1.0; // [m] 100 units, canvas scale 0.01

// (alpha, fill amount) of the resume circle at the time [s] since continue was pressed.
pub fn resume_circle(elapsed: f32) -> (f32, f32) {
    (eval(&RESUME_ALPHA_CURVE, elapsed), eval(&RESUME_FILL_CURVE, elapsed))
}

// State of the pause (PauseController, PauseMenuManager). Times: real time since the start of the
// scene [s].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseState {
    Playing,
    Paused,
    Resuming, // Resume animation, the game still stands.
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuButtonAction {
    None,
    Pause,
    Continue,
}

const PAUSE_CHANGE_DELAY: f32 = 0.05; // [s] PauseController.canChangePauseState
const MENU_BUTTON_DELAY: f32 = 0.2; // [s] PauseMenuManager._disabledInteractionRemainingTime

pub struct PauseControl {
    pub state: PauseState,
    long_press_opt: Option<f32>, // [s] "Pausedrücken-Dauer" Lang (DelayedMenuButtonTrigger._pressDuration)
    changed_time: f32,
    menu_time: f32,
    prev_button: bool,
    timer: f32,
    wait_release: bool,
    prev_time: f32,
}

impl PauseControl {
    pub fn new(long_press_opt: Option<f32>) -> Self {
        Self {
            state: PauseState::Playing,
            long_press_opt,
            changed_time: f32::NEG_INFINITY,
            menu_time: 0.0,
            prev_button: true, // The button may still be pressed.
            timer: 0.0,
            wait_release: false,
            prev_time: 0.0,
        }
    }

    // The buttons of the pause menu and the menu button work a moment after the last change.
    pub fn can_change(&self, time: f32) -> bool {
        time - self.changed_time > PAUSE_CHANGE_DELAY
    }

    // The menu button (every frame): it pauses the game, also in the resume animation, in the pause
    // menu it continues (on the press, for both settings).
    pub fn update_button(&mut self, button: bool, time: f32) -> MenuButtonAction {
        let down = button && !self.prev_button;
        let dt = (time - self.prev_time).max(0.0);
        self.prev_button = button;
        self.prev_time = time;

        let triggered = match self.long_press_opt {
            None => down,
            Some(duration) => {
                // Once per press (DelayedMenuButtonTrigger._waitingForButtonRelease).
                if button && !self.wait_release {
                    self.timer += dt;
                    self.wait_release = self.timer > duration;
                    self.wait_release
                } else {
                    self.timer = 0.0;
                    self.wait_release = button;
                    false
                }
            },
        };

        if self.state == PauseState::Paused {
            if down && time - self.menu_time >= MENU_BUTTON_DELAY && self.can_change(time) { MenuButtonAction::Continue } else { MenuButtonAction::None }
        } else if triggered && self.can_change(time) {
            MenuButtonAction::Pause
        } else {
            MenuButtonAction::None
        }
    }

    pub fn paused(&mut self, time: f32) {
        self.state = PauseState::Paused;
        self.changed_time = time;
        self.menu_time = time;
    }

    pub fn resuming(&mut self, time: f32) {
        self.state = PauseState::Resuming;
        self.changed_time = time;
    }

    pub fn resumed(&mut self, time: f32) {
        self.state = PauseState::Playing;
        self.changed_time = time;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_button_pauses_and_continues() {
        let mut control = PauseControl::new(None);
        // Still pressed from the menu: no pause.
        assert_eq!(control.update_button(true, 0.0), MenuButtonAction::None);
        assert_eq!(control.update_button(false, 1.0), MenuButtonAction::None);
        assert_eq!(control.update_button(true, 2.0), MenuButtonAction::Pause);
        control.paused(2.0);

        // Pressed again: too early within 0.2 s, then it continues.
        control.update_button(false, 2.05);
        assert_eq!(control.update_button(true, 2.1), MenuButtonAction::None);
        control.update_button(false, 2.2);
        assert_eq!(control.update_button(true, 2.3), MenuButtonAction::Continue);
        control.resuming(2.3);
        assert!(!control.can_change(2.34) && control.can_change(2.36));

        // In the resume animation it pauses again.
        control.update_button(false, 2.5);
        assert_eq!(control.update_button(true, 2.6), MenuButtonAction::Pause);
    }

    #[test]
    fn long_press() {
        let mut control = PauseControl::new(Some(0.75));
        // The time counts from the previous frame, while the button is held.
        assert_eq!(control.update_button(false, 0.9), MenuButtonAction::None);
        assert_eq!(control.update_button(true, 1.0), MenuButtonAction::None);
        control.update_button(false, 1.1);
        assert_eq!(control.update_button(true, 1.2), MenuButtonAction::None);
        assert_eq!(control.update_button(true, 1.8), MenuButtonAction::None);
        assert_eq!(control.update_button(true, 2.0), MenuButtonAction::Pause);
        control.paused(2.0);
        control.resumed(2.5);
        assert_eq!(control.update_button(true, 3.0), MenuButtonAction::None); // Still the same press.
        control.paused(2.5);
        // In the menu a short press is enough.
        control.update_button(false, 3.0);
        assert_eq!(control.update_button(true, 3.1), MenuButtonAction::Continue);
    }

    #[test]
    fn fail_effect() {
        assert_eq!(fail_pitch_gain(0.0), (1.0, 1.0));

        // The volume stays until 85 % of the effect, then fades out.
        let (pitch, gain) = fail_pitch_gain(1.6);
        assert_eq!(gain, 1.0);
        assert!(pitch > 0.0 && pitch < 0.5);

        let (_, gain) = fail_pitch_gain(1.85);
        assert!(gain > 0.0 && gain < 1.0);

        assert_eq!(fail_pitch_gain(2.0), (0.0, 0.0));
        assert_eq!(fail_pitch_gain(5.0), (0.0, 0.0));
    }

    #[test]
    fn resume_animation() {
        // Invisible at first, fully visible at 0.25 s, gone at 1 s.
        assert_eq!(resume_circle(0.05).0, 0.0);
        assert_eq!(resume_circle(0.25).0, 1.0);
        assert_eq!(resume_circle(1.0).0, 0.0);

        // The circle empties linearly within 1 s.
        assert!((resume_circle(0.5).1 - 0.5).abs() < 1.0e-6);
        assert_eq!(resume_circle(RESUME_DURATION).1, 0.0);

        // The clip's streamed curve: 4.7407 t³ - 5.3333 t² + 1 (t from 0.25 s).
        let t = 0.5_f32;
        let expected = 4.7407 * t * t * t - 5.3333 * t * t + 1.0;
        assert!((resume_circle(0.25 + t).0 - expected).abs() < 1.0e-3);
    }
}
