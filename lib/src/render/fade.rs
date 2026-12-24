// Fade between the scenes (menu, level) like in Beat Saber: FadeInOutController (value of the
// fade, 0: black, 1: picture) with FadeOutOnSceneTransitionStart and FadeInOnSceneTransitionFinished,
// and the volume of SceneTransitionAudioFadeController.

use std::sync::atomic::{AtomicU32, Ordering};

use crate::animcurve::{self, Key};

// Durations of the transitions (MenuTransitionsHelper) [s]: the scenes change after them.
pub const TRANSITION_START_LEVEL: f32 = 0.7; // Also the restart of a level.
pub const TRANSITION_LEVEL_FINISHED: f32 = 1.3; // Cleared or failed.
pub const TRANSITION_LEVEL_QUIT: f32 = 0.35;

// FadeInOutController (AppCore scene).
const FADE_IN_DURATION: f32 = 0.7; // [s]
const FADE_IN_CURVE: [Key; 2] = [Key::new(0.0, 0.0, 0.0, 0.0), Key::new(1.00073, 1.0, 1.65207, 1.65207)];
const FADE_OUT_CURVE: [Key; 2] = [Key::new(0.0, 0.0, 2.93916, 2.93916), Key::new(1.0, 1.0, 0.0, 0.0)];

// SceneTransitionAudioFadeController.
const AUDIO_FADE_OUT_MIN: f32 = 0.2; // [s]
const AUDIO_FADE_OUT_ADVANCE: f32 = 0.1; // [s]
const AUDIO_FADE_IN: f32 = 0.1; // [s]
const AUDIO_SILENCE: f32 = -80.0; // [dB]

#[derive(Clone, Copy, Debug, PartialEq)]
enum Phase {
    Idle,
    Out { from: f32, duration: f32, elapsed: f32 },
    In { elapsed: f32 },
}

#[derive(Debug)]
pub struct Fade {
    value: f32,
    phase: Phase,
    audio: f32, // AudioManager.mainVolumeFade (0: full volume, 1: silent).
}

impl Fade {
    // The first scene fades in.
    pub fn new() -> Self {
        Self {
            value: 0.0,
            phase: Phase::In { elapsed: 0.0 },
            audio: 0.0,
        }
    }

    // FadeOut(duration), from the current value.
    pub fn fade_out(&mut self, duration: f32) {
        self.phase = Phase::Out { from: self.value, duration, elapsed: 0.0 };
    }

    // FadeIn(), from black.
    pub fn fade_in(&mut self) {
        self.value = 0.0;
        self.phase = Phase::In { elapsed: 0.0 };
    }

    // FadeOutInstant()
    pub fn black(&mut self) {
        self.value = 0.0;
        self.phase = Phase::Idle;
    }

    pub fn update(&mut self, dt: f32) {
        match &mut self.phase {
            Phase::Idle => (),
            Phase::Out { from, duration, elapsed } => {
                *elapsed += dt;
                self.value = if *elapsed < *duration { *from * (1.0 - animcurve::eval(&FADE_OUT_CURVE, *elapsed / *duration)) } else { 0.0 };

                let audio_duration = (*duration - AUDIO_FADE_OUT_ADVANCE).max(AUDIO_FADE_OUT_MIN);
                self.audio = (self.audio + dt / audio_duration).min(1.0);
            },
            Phase::In { elapsed } => {
                *elapsed += dt;
                self.audio = (self.audio - dt / AUDIO_FADE_IN).max(0.0);

                if *elapsed < FADE_IN_DURATION {
                    self.value = animcurve::eval(&FADE_IN_CURVE, *elapsed / FADE_IN_DURATION);
                } else {
                    self.value = 1.0;
                    if self.audio == 0.0 {
                        self.phase = Phase::Idle;
                    }
                }
            },
        }
    }

    // The fade out is over (the scenes can change).
    pub fn is_out(&self) -> bool {
        matches!(self.phase, Phase::Out { duration, elapsed, .. } if elapsed >= duration)
    }

    pub fn get_value(&self) -> f32 {
        self.value.clamp(0.0, 1.0)
    }

    // Gain of all sounds. AudioManager: mainVolume - fade * (mainVolume + 80) [dB], here relative
    // to the volume of the settings (0..1), which the sounds already have.
    pub fn get_audio_gain(&self, volume: f32) -> f32 {
        if self.audio <= 0.0 {
            return 1.0;
        }

        let main = (20.0 * volume.max(1.0e-4).log10()).clamp(AUDIO_SILENCE, 20.0);
        10.0_f32.powf(-self.audio * (main - AUDIO_SILENCE) / 20.0)
    }
}

// Value for the drawing of the current frame.
static VALUE: AtomicU32 = AtomicU32::new(0x3f80_0000); // 1.0

pub fn set_value(value: f32) {
    VALUE.store(value.to_bits(), Ordering::Relaxed);
}

pub fn value() -> f32 {
    f32::from_bits(VALUE.load(Ordering::Relaxed))
}

// Opacity of the black cover as instance index (fade.wgsl), None: nothing to draw.
pub fn cover_instance(value: f32) -> Option<u32> {
    let alpha = ((1.0 - value.clamp(0.0, 1.0)) * 65535.0).round() as u32;
    (alpha > 0).then_some(alpha)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fade_out_and_in() {
        let mut fade = Fade::new();
        assert_eq!(fade.get_value(), 0.0);

        fade.update(FADE_IN_DURATION);
        assert_eq!(fade.get_value(), 1.0);
        assert_eq!(fade.phase, Phase::Idle);

        // Half of the time: Hermite, 0.5 + 2.93916 / 8 of the way to black.
        fade.fade_out(TRANSITION_START_LEVEL);
        fade.update(TRANSITION_START_LEVEL / 2.0);
        assert!((fade.get_value() - (0.5 - 2.93916 / 8.0)).abs() < 1.0e-4);
        assert!(!fade.is_out());

        fade.update(TRANSITION_START_LEVEL / 2.0 + 1.0e-4);
        assert!(fade.is_out());
        assert_eq!(fade.get_value(), 0.0);

        // Half of the fade in: 0.5 - 1.65207 / 8 (the curve ends at 1.00073).
        fade.fade_in();
        assert!(!fade.is_out());
        fade.update(FADE_IN_DURATION / 2.0);
        assert!((fade.get_value() - (0.5 - 1.65207 / 8.0)).abs() < 2.0e-3);

        // Fade out from the current value.
        let from = fade.get_value();
        fade.fade_out(1.0);
        fade.update(0.0);
        assert!((fade.get_value() - from).abs() < 1.0e-6);
    }

    #[test]
    fn audio_fade() {
        let mut fade = Fade::new();
        fade.update(1.0);
        assert_eq!(fade.get_audio_gain(1.0), 1.0);

        // 0.7 s: silent after 0.6 s, linear in dB.
        fade.fade_out(TRANSITION_START_LEVEL);
        fade.update(0.3);
        assert!((fade.get_audio_gain(1.0) - 0.01).abs() < 1.0e-4); // -40 dB
        fade.update(0.3001);
        assert!((fade.get_audio_gain(1.0) - 1.0e-4).abs() < 1.0e-6); // -80 dB

        // The volume of the settings is part of the way to -80 dB.
        assert!((fade.get_audio_gain(0.1) - 1.0e-3).abs() < 1.0e-5);

        fade.fade_in();
        fade.update(AUDIO_FADE_IN + 1.0e-4);
        assert_eq!(fade.get_audio_gain(1.0), 1.0);
    }

    #[test]
    fn cover() {
        assert_eq!(cover_instance(1.0), None);
        assert_eq!(cover_instance(0.0), Some(65535));
    }
}
