// Fire of Pyro and Metallica (Beat Saber: BurstFireEffect, ContinuousFireEffect) and the
// flipbook of Custom/CustomParticles (TEXTURE_FLIPBOOK, derived from the disassembled shader).
// The effects are started by the color events of one light group element. Everything is a
// function of the song time, so it also works after jumps.

use crate::animcurve::{self, Key};
use crate::ease::ease;

const OUT_QUAD: i32 = 6;
const IN_OUT_QUAD: i32 = 7;

pub enum FireKind {
    // BurstFireEffect: a tween over fade_out seconds, events during the tween are ignored.
    Burst { fade_out: f32 },
    // ContinuousFireEffect: burns from an event to the next event of the element.
    Continuous { fade_in: f32, fade_out: f32, sustain: f32 },
}

pub struct FireEffect {
    kind: FireKind,
    curve: Box<[Key]>, // Alpha of the flipbook.
    bloom_curve: Box<[Key]>, // Alpha of the light.
    spans: Box<[(f32, f32)]>, // (start, end), sorted, without overlaps
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FireState {
    pub start: f32, // _StartTime of the flipbook
    pub alpha: f32, // _Color.a of the flipbook
    pub light: f32, // FireEffect.NotifyAlphaWasChanged
}

impl FireEffect {
    // events: (time, brightness), sorted. The last fire without a further event burns on until
    // the end of the song, see set_song_end().
    pub fn new(kind: FireKind, curve: Box<[Key]>, bloom_curve: Box<[Key]>, events: &[(f32, f32)]) -> Self {
        let mut spans: Vec<(f32, f32)> = Vec::new();

        match &kind {
            FireKind::Burst { fade_out } => {
                for (time, brightness) in events {
                    if *brightness > 0.0 && spans.last().is_none_or(|(_, end)| *time >= *end) {
                        spans.push((*time, *time + *fade_out));
                    }
                }
            },
            FireKind::Continuous { .. } => {
                // HandleColorChangeBeatmapEvent: off ends the effect; on while it is enabled is
                // ignored, even if the fire has already faded out.
                let mut enabled = false;
                for (index, (time, brightness)) in events.iter().enumerate() {
                    if *brightness <= 0.0 {
                        enabled = false;
                    } else if !enabled {
                        enabled = true;
                        spans.push((*time, events.get(index + 1).map_or(f32::INFINITY, |next| next.0)));
                    }
                }
            },
        }

        Self {
            kind,
            curve,
            bloom_curve,
            spans: spans.into_boxed_slice(),
        }
    }

    // ContinuousFireEffect.HandleColorChangeBeatmapEvent: without a further event the fire ends
    // (and fades out before) at IAudioTimeSource.songEndTime.
    pub fn set_song_end(&mut self, song_end: f32) {
        if let Some((_, end)) = self.spans.last_mut() && end.is_infinite() {
            *end = song_end;
        }
    }

    // None: the renderers are off.
    pub fn eval(&self, ts: f32) -> Option<FireState> {
        let index = self.spans.partition_point(|(start, _)| *start <= ts);
        let (start, end) = *self.spans.get(index.checked_sub(1)?)?;
        if ts >= end {
            return None;
        }

        let (fade, progress) = match &self.kind {
            FireKind::Burst { fade_out } => (1.0, (ts - start) / fade_out.max(1.0e-6)),
            FireKind::Continuous { fade_in, fade_out, sustain } => {
                let fade_in_end = (start + fade_in).min(end);
                let fade_out_start = (end - fade_out).max(start);
                let fade_in = ease(inverse_lerp(start, fade_in_end, ts), OUT_QUAD);
                let fade_out = if end.is_finite() { ease(1.0 - inverse_lerp(fade_out_start, end, ts), IN_OUT_QUAD) } else { 1.0 };
                (fade_in * fade_out, (ts - start) / sustain.max(1.0e-6))
            },
        };

        Some(FireState {
            start,
            alpha: fade * animcurve::eval(&self.curve, progress),
            light: fade * animcurve::eval(&self.bloom_curve, progress),
        })
    }
}

// Mathf.InverseLerp
fn inverse_lerp(a: f32, b: f32, v: f32) -> f32 {
    if a == b { 0.0 } else { ((v - a) / (b - a)).clamp(0.0, 1.0) }
}

#[derive(Clone, Copy)]
pub struct Flipbook {
    pub cols: f32,
    pub rows: f32,
    pub nonloop: f32, // _FlipbookNonloopableFrames
    pub speed: f32, // [cells/s]
    pub blend: bool, // without FLIPBOOK_BLENDING_OFF
}

impl Flipbook {
    // time: seconds since _StartTime. Returns the offset of the cell in uv (v = 0 is the bottom
    // row) and the weights of the texture channels: each cell has four frames (r, g, b, a).
    pub fn eval(&self, time: f32) -> ([f32; 2], [f32; 4]) {
        let count = (self.rows * self.cols).trunc();
        let frames = (count - self.nonloop).trunc();
        let x = time * self.speed;
        let frame = if x < count {
            x
        } else {
            // HLSL's fmod with the sign handling of the compiled shader.
            let rest = x - self.nonloop;
            let l = if frames * rest >= -(frames * rest) { frames } else { -frames };
            let q = rest / l;
            self.nonloop + l * (q - q.floor())
        };

        let cell = frame.floor();
        let row = (frame / self.cols).floor();
        let col = cell - self.cols * (cell / self.cols).trunc();
        let s = frame - cell;

        let weights = if self.blend {
            let s3 = s * 3.0;
            [(1.0 - s3).max(0.0), (1.0 - (s3 - 1.0).abs()).max(0.0), (1.0 - (s3 - 2.0).abs()).max(0.0), (s3 - 2.0).max(0.0)]
        } else if s < 0.25 {
            [1.0, 0.0, 0.0, 0.0]
        } else if s < 0.5 {
            [0.0, 1.0, 0.0, 0.0]
        } else if s < 0.75 {
            [0.0, 0.0, 1.0, 0.0]
        } else {
            [0.0, 0.0, 0.0, 1.0]
        };

        ([col / self.cols, (self.rows - 1.0 - row) / self.rows], weights)
    }
}

// _BILLBOARD_Y_AXIS: (cos, sin) of the turn about the up axis (rsaber's z) in the space of the
// object. eye: position of the camera in this space (right, forward).
pub fn billboard_up(eye: [f32; 2]) -> (f32, f32) {
    let len = (eye[0] * eye[0] + eye[1] * eye[1]).sqrt();
    if len > 1.0e-6 { (-eye[1] / len, eye[0] / len) } else { (1.0, 0.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat() -> Box<[Key]> {
        Box::from([Key::new(0.0, 1.0, 0.0, 0.0), Key::new(1.0, 1.0, 0.0, 0.0)])
    }

    fn line() -> Box<[Key]> {
        Box::from([Key::new(0.0, 0.0, 1.0, 1.0), Key::new(1.0, 1.0, 1.0, 1.0)])
    }

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 1.0e-4
    }

    #[test]
    fn burst_ignores_events_while_active() {
        let fire = FireEffect::new(FireKind::Burst { fade_out: 1.0 }, flat(), line(), &[(1.0, 1.0), (1.5, 1.0), (1.8, 0.0), (2.0, 1.0), (4.0, 0.0)]);
        assert!(fire.eval(0.9).is_none());
        let state = fire.eval(1.75).unwrap();
        assert_eq!(state.start, 1.0);
        assert!(near(state.alpha, 1.0) && near(state.light, 0.75));
        assert_eq!(fire.eval(2.25).unwrap().start, 2.0);
        assert!(fire.eval(3.0).is_none() && fire.eval(4.5).is_none());
    }

    #[test]
    fn continuous_fades_to_the_next_event() {
        let kind = FireKind::Continuous { fade_in: 0.3, fade_out: 0.4, sustain: 2.0 };
        let fire = FireEffect::new(kind, flat(), line(), &[(1.0, 1.0), (4.0, 1.0), (5.0, 1.0), (6.0, 0.0), (7.0, 0.5)]);
        assert!(near(fire.eval(1.0).unwrap().alpha, 0.0));
        assert!(near(fire.eval(1.15).unwrap().alpha, 0.75)); // OutQuad(0.5)
        assert!(near(fire.eval(2.0).unwrap().alpha, 1.0));
        assert!(near(fire.eval(2.0).unwrap().light, 0.5)); // Curve over _sustainDuration
        assert!(near(fire.eval(3.8).unwrap().alpha, 0.5)); // InOutQuad(0.5)
        // The second "on" doesn't start it again before an "off".
        assert!(fire.eval(4.5).is_none() && fire.eval(5.5).is_none());
        // Without a further event it burns on.
        assert_eq!(fire.eval(100.0).unwrap(), FireState { start: 7.0, alpha: 1.0, light: 1.0 });

        // With the length of the song it fades out in the last 0.4 s.
        let mut fire = fire;
        fire.set_song_end(100.2);
        assert!(near(fire.eval(99.7).unwrap().alpha, 1.0));
        assert!(near(fire.eval(100.0).unwrap().alpha, 0.5));
        assert!(fire.eval(100.2).is_none());
    }

    #[test]
    fn short_continuous_fire() {
        // Shorter than the fades: fade in to the end, fade out from the start.
        let kind = FireKind::Continuous { fade_in: 0.3, fade_out: 0.4, sustain: 2.0 };
        let fire = FireEffect::new(kind, flat(), flat(), &[(0.0, 1.0), (0.2, 0.0)]);
        assert!(near(fire.eval(0.1).unwrap().alpha, 0.75 * 0.5));
    }

    #[test]
    fn flipbook_cells() {
        // Metallica, 4 x 4 cells at 10 cells/s, all frames loop.
        let book = Flipbook { cols: 4.0, rows: 4.0, nonloop: 0.0, speed: 10.0, blend: true };
        assert_eq!(book.eval(0.0), ([0.0, 0.75], [1.0, 0.0, 0.0, 0.0]));
        let (uv, _) = book.eval(0.55); // Cell 5: column 1, row 1 from the top.
        assert_eq!(uv, [0.25, 0.5]);
        let (uv, weights) = book.eval(1.65); // 16.5 -> cell 0
        assert_eq!(uv, [0.0, 0.75]);
        assert!(near(weights[1], 0.5) && near(weights[2], 0.5) && near(weights[0] + weights[3], 0.0));
    }

    #[test]
    fn flipbook_nonloopable_frames() {
        // Metallica, 6 x 7 cells: 0..42 once, then 21..42 again and again.
        let book = Flipbook { cols: 6.0, rows: 7.0, nonloop: 21.0, speed: 10.0, blend: true };
        let cell = |time: f32| {
            let (uv, _) = book.eval(time);
            ((6.0 - uv[1] * 7.0) * 6.0 + uv[0] * 6.0).round() as i32
        };
        assert_eq!(cell(4.15), 41);
        assert_eq!(cell(4.25), 21);
        assert_eq!(cell(6.25), 41);
        assert_eq!(cell(6.35), 21);
    }

    #[test]
    fn flipbook_without_blending() {
        let book = Flipbook { cols: 8.0, rows: 2.0, nonloop: 0.0, speed: 12.0, blend: false };
        for (part, channel) in [(0.1, 0), (0.3, 1), (0.6, 2), (0.9, 3)] {
            let (_, weights) = book.eval((9.0 + part) / 12.0);
            assert_eq!(weights[channel], 1.0);
            assert_eq!(weights.iter().sum::<f32>(), 1.0);
        }
        assert_eq!(book.eval(9.5 / 12.0).0, [0.125, 0.0]);
    }

    #[test]
    fn billboard_faces_the_camera() {
        // The front of the flame (its -forward side) turns to the camera.
        for eye in [[0.0, -5.0], [3.0, -4.0], [-2.0, 1.0]] {
            let (cos, sin) = billboard_up(eye);
            let front = [sin, -cos]; // (0, -1) turned by the angle
            let len = (eye[0] * eye[0] + eye[1] * eye[1]).sqrt();
            assert!(near(front[0] * eye[0] / len + front[1] * eye[1] / len, 1.0));
        }
        assert_eq!(billboard_up([0.0, -5.0]), (1.0, 0.0));
    }
}
