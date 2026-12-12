use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::audio::{AudioInput, AudioSource, AudioSourceState};

const CHUNK_FRAMES: usize = 256;

// Pitch of an audio input like Unity's AudioSource.pitch: the input is played faster or slower
// (resampled, so the pitch changes with the speed). Set by the main thread, e.g. every frame for
// Beat Saber's AudioPitchGainEffect; within an output buffer the pitch changes linearly from the
// previous to the new value. At pitch 1 the samples pass through unchanged.
pub struct AudioPitch<T> {
    inner_input: T,
    pitch: Arc<AtomicU32>,
}

impl<T: AudioInput> AudioPitch<T> {
    pub fn new(inner_input: T) -> (Self, AudioPitchHandle) {
        let pitch = Arc::new(AtomicU32::new(1.0_f32.to_bits()));

        let input = Self {
            inner_input,
            pitch: Arc::clone(&pitch),
        };

        (input, AudioPitchHandle { pitch })
    }
}

impl<T: AudioInput> AudioInput for AudioPitch<T> {
    type Source = AudioPitchSource<T::Source>;

    fn build(self, channels: u16, sample_rate: u32) -> Self::Source {
        AudioPitchSource {
            inner_source: self.inner_input.build(channels, sample_rate),
            pitch: self.pitch,
            resampler: Resampler::new(channels as usize),
        }
    }
}

pub struct AudioPitchSource<T> {
    inner_source: T,
    pitch: Arc<AtomicU32>,
    resampler: Resampler,
}

impl<T: AudioSource> AudioSource for AudioPitchSource<T> {
    fn get_samples(&mut self, buf: &mut [f32]) -> AudioSourceState {
        let target = f32::from_bits(self.pitch.load(Ordering::Relaxed)).max(0.0);
        self.resampler.process(&mut self.inner_source, target, buf)
    }
}

// Linear interpolation resampler with a varying rate (frames of the input per output frame).
struct Resampler {
    channels: usize,
    rate: f32, // Rate at the end of the previous buffer.
    buf: Vec<f32>, // Input frames not yet consumed (interleaved).
    pos: f64, // Position in buf [frames].
    chunk: Vec<f32>,
    eof: bool,
}

impl Resampler {
    fn new(channels: usize) -> Self {
        Self {
            channels,
            rate: 1.0,
            buf: Vec::new(),
            pos: 0.0,
            chunk: vec![0.0; CHUNK_FRAMES * channels],
            eof: false,
        }
    }

    fn frames(&self) -> usize {
        self.buf.len() / self.channels
    }

    fn process<S: AudioSource>(&mut self, source: &mut S, target: f32, out: &mut [f32]) -> AudioSourceState {
        let channels = self.channels;
        let frames_out = out.len() / channels;

        // Unchanged speed: pass through.

        if target == 1.0 && self.rate == 1.0 && self.buf.is_empty() && self.pos == 0.0 {
            return source.get_samples(out);
        }

        // Input frames needed for this buffer.

        let step = (target - self.rate) / frames_out.max(1) as f32;
        let advance: f64 = (0..frames_out).map(|i| (self.rate + step * (i + 1) as f32) as f64).sum();
        let needed = (self.pos + advance).floor() as usize + 2;

        while self.frames() < needed && !self.eof {
            match source.get_samples(&mut self.chunk) {
                AudioSourceState::Playing => self.buf.extend_from_slice(&self.chunk),
                AudioSourceState::Paused => return AudioSourceState::Paused,
                AudioSourceState::Drop => self.eof = true,
            }
        }

        if self.eof && self.frames() < 2 {
            return AudioSourceState::Drop;
        }

        for (i, frame) in out.chunks_mut(channels).enumerate() {
            let index = self.pos.floor() as usize;
            let frac = (self.pos - index as f64) as f32;

            if index + 1 < self.frames() {
                let a = &self.buf[index * channels..(index + 1) * channels];
                let b = &self.buf[(index + 1) * channels..(index + 2) * channels];

                for (c, sample) in frame.iter_mut().enumerate() {
                    *sample = a[c] + (b[c] - a[c]) * frac;
                }
            } else {
                frame.fill(0.0); // Only at the end of the input.
            }

            self.pos += (self.rate + step * (i + 1) as f32) as f64;
        }

        self.rate = target;

        // Drop the consumed input.

        let consumed = (self.pos.floor() as usize).min(self.frames());
        self.buf.drain(..consumed * channels);
        self.pos -= consumed as f64;

        AudioSourceState::Playing
    }
}

pub struct AudioPitchHandle {
    pitch: Arc<AtomicU32>,
}

impl AudioPitchHandle {
    pub fn set(&self, pitch: f32) {
        self.pitch.store(pitch.to_bits(), Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Mono ramp 0, 1, 2, ... in chunks.
    struct Ramp {
        next: f32,
    }

    impl AudioSource for Ramp {
        fn get_samples(&mut self, buf: &mut [f32]) -> AudioSourceState {
            for sample in buf.iter_mut() {
                *sample = self.next;
                self.next += 1.0;
            }
            AudioSourceState::Playing
        }
    }

    #[test]
    fn pitch_one_passes_through() {
        let mut resampler = Resampler::new(1);
        let mut source = Ramp { next: 0.0 };
        let mut out = [0.0; 8];

        resampler.process(&mut source, 1.0, &mut out);
        assert_eq!(out, [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0]);
    }

    #[test]
    fn half_pitch_plays_half_as_fast() {
        let mut resampler = Resampler::new(1);
        let mut source = Ramp { next: 0.0 };
        let mut out = [0.0; 8];

        // From rate 1 to 0.5 within the first buffer, then constant 0.5.
        resampler.process(&mut source, 0.5, &mut out);
        let mut out2 = [0.0; 8];
        resampler.process(&mut source, 0.5, &mut out2);

        for pair in out2.windows(2) {
            assert!((pair[1] - pair[0] - 0.5).abs() < 1.0e-4);
        }

        // The ramp keeps going up (no jumps between buffers).
        assert!(out2[0] > out[7]);
    }

    #[test]
    fn pitch_zero_holds() {
        let mut resampler = Resampler::new(1);
        let mut source = Ramp { next: 0.0 };
        let mut out = [0.0; 8];

        resampler.process(&mut source, 0.0, &mut out);
        let mut out2 = [0.0; 8];
        resampler.process(&mut source, 0.0, &mut out2);

        assert!(out2.iter().all(|sample| *sample == out2[0]));
    }
}
