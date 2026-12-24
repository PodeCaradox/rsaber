use std::f32::consts::PI;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::audio::{AudioInput, AudioSource, AudioSourceState};

// Low-pass filter of the song like in Beat Saber (MainAudioEffects with an AudioLowPassFilter):
// the cutoff frequency moves smoothly to the target, at the normal frequency the filter is off.

pub const LOWPASS_NORMAL: f32 = 22000.0; // [Hz] Beat Saber: MainAudioEffects.ResumeNormalSound
pub const LOWPASS_MUFFLED: f32 = 150.0; // [Hz] Beat Saber: MainAudioEffects.TriggerLowPass

// Beat Saber: MainAudioMixer, default snapshot, group Music: -3.93 dB.
pub const MUSIC_GAIN: f32 = 0.636;

const SMOOTH: f32 = 16.0; // [1/s] Beat Saber: MainAudioEffects._smooth (value of the gameplay scenes)
const RESONANCE_Q: f32 = 1.0; // Unity: AudioLowPassFilter.lowpassResonanceQ (default)

pub struct AudioLowPass<T> {
    inner_input: T,
    target: Arc<AtomicU32>,
    gain: f32,
}

impl<T: AudioInput> AudioLowPass<T> {
    // gain: additional gain, for the song MUSIC_GAIN times the volume of the settings. The filter
    // of Beat Saber is on the audio listener, so all sounds of the game share the handle.
    pub fn new(inner_input: T, handle: &AudioLowPassHandle, gain: f32) -> Self {
        Self {
            inner_input,
            target: Arc::clone(&handle.target),
            gain: gain.max(0.0),
        }
    }
}

impl<T: AudioInput> AudioInput for AudioLowPass<T> {
    type Source = AudioLowPassSource<T::Source>;

    fn build(self, channels: u16, sample_rate: u32) -> Self::Source {
        AudioLowPassSource {
            inner_source: self.inner_input.build(channels, sample_rate),
            target: self.target,
            gain: self.gain,
            channels: channels.max(1) as usize,
            sample_rate: sample_rate.max(1) as f32,
            cutoff: LOWPASS_NORMAL,
            active: false,
            state: vec![[0.0; 4]; channels.max(1) as usize],
        }
    }
}

// Beat Saber: MainAudioEffects.LateUpdate.
fn next_cutoff(cutoff: f32, target: f32, dt: f32) -> f32 {
    if (cutoff - target).abs() < 1.0 { target } else { cutoff + (target - cutoff) * (dt * SMOOTH).min(1.0) }
}

pub struct AudioLowPassSource<T> {
    inner_source: T,
    target: Arc<AtomicU32>,
    gain: f32,
    channels: usize,
    sample_rate: f32,
    cutoff: f32,
    active: bool,
    state: Vec<[f32; 4]>, // Per channel: x1, x2, y1, y2
}

impl<T: AudioSource> AudioSource for AudioLowPassSource<T> {
    fn get_samples(&mut self, buf: &mut [f32]) -> AudioSourceState {
        let result = self.inner_source.get_samples(buf);
        if !matches!(result, AudioSourceState::Playing) {
            return result;
        }

        let gain = self.gain;
        buf.iter_mut().for_each(|sample| *sample *= gain);

        // Cutoff frequency towards the target (Beat Saber: lerp with deltaTime * smooth).

        let target = f32::from_bits(self.target.load(Ordering::Relaxed));
        let dt = (buf.len() / self.channels) as f32 / self.sample_rate;
        self.cutoff = next_cutoff(self.cutoff, target, dt);

        if self.cutoff >= LOWPASS_NORMAL {
            if self.active {
                self.active = false;
                self.state.iter_mut().for_each(|state| *state = [0.0; 4]);
            }
            return result;
        }

        self.active = true;

        // Biquad low-pass (12 dB/octave).

        let fc = self.cutoff.clamp(10.0, 0.45 * self.sample_rate);
        let w0 = 2.0 * PI * fc / self.sample_rate;
        let (sin, cos) = w0.sin_cos();
        let alpha = sin / (2.0 * RESONANCE_Q);
        let a0 = 1.0 + alpha;
        let b0 = (1.0 - cos) / 2.0 / a0;
        let b1 = (1.0 - cos) / a0;
        let b2 = b0;
        let a1 = -2.0 * cos / a0;
        let a2 = (1.0 - alpha) / a0;

        for frame in buf.chunks_exact_mut(self.channels) {
            for (sample, state) in frame.iter_mut().zip(self.state.iter_mut()) {
                let x = *sample;
                let y = b0 * x + b1 * state[0] + b2 * state[1] - a1 * state[2] - a2 * state[3];
                *state = [x, state[0], y, state[2]];
                *sample = y;
            }
        }

        result
    }
}

#[derive(Clone)]
pub struct AudioLowPassHandle {
    target: Arc<AtomicU32>,
}

impl AudioLowPassHandle {
    pub fn new() -> Self {
        Self {
            target: Arc::new(AtomicU32::new(LOWPASS_NORMAL.to_bits())),
        }
    }

    // Target cutoff frequency [Hz].
    pub fn set_target(&self, cutoff: f32) {
        self.target.store(cutoff.to_bits(), Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cutoff_like_main_audio_effects() {
        // Lerp with 16 * dt, the last hertz is skipped.
        assert_eq!(next_cutoff(22000.0, 150.0, 0.01), 22000.0 - 21850.0 * 0.16);
        assert_eq!(next_cutoff(150.9, 150.0, 0.01), 150.0);
        assert_eq!(next_cutoff(22000.0, 150.0, 1.0), 150.0);
    }
}
