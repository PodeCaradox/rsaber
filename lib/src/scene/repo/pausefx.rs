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

#[cfg(test)]
mod tests {
    use super::*;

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
