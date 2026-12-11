use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::audio::{AudioInput, AudioSource, AudioSourceState};

// Volume of an audio input, set by the main thread (e.g. every frame, like Beat Saber's
// AudioSource.volume). Within an output buffer the volume changes linearly from the previous
// to the new value, so that there are no clicks.
pub struct AudioVolume<T> {
    inner_input: T,
    volume: Arc<AtomicU32>,
}

impl<T: AudioInput> AudioVolume<T> {
    pub fn new(inner_input: T, volume: f32) -> (Self, AudioVolumeHandle) {
        let volume = Arc::new(AtomicU32::new(volume.to_bits()));

        let input = Self {
            inner_input,
            volume: Arc::clone(&volume),
        };

        (input, AudioVolumeHandle { volume })
    }
}

impl<T: AudioInput> AudioInput for AudioVolume<T> {
    type Source = AudioVolumeSource<T::Source>;

    fn build(self, channels: u16, sample_rate: u32) -> Self::Source {
        let level = f32::from_bits(self.volume.load(Ordering::Relaxed));

        AudioVolumeSource {
            inner_source: self.inner_input.build(channels, sample_rate),
            volume: self.volume,
            channels: channels as usize,
            level,
        }
    }
}

pub struct AudioVolumeSource<T> {
    inner_source: T,
    volume: Arc<AtomicU32>,
    channels: usize,
    level: f32, // Volume at the end of the previous buffer.
}

impl<T: AudioSource> AudioSource for AudioVolumeSource<T> {
    fn get_samples(&mut self, buf: &mut [f32]) -> AudioSourceState {
        let state = self.inner_source.get_samples(buf);

        if matches!(state, AudioSourceState::Playing) {
            let target = f32::from_bits(self.volume.load(Ordering::Relaxed));
            let frames = (buf.len() / self.channels).max(1);
            let step = (target - self.level) / frames as f32;

            for (frame, samples) in buf.chunks_mut(self.channels).enumerate() {
                let level = self.level + step * (frame + 1) as f32;
                for sample in samples {
                    *sample *= level;
                }
            }

            self.level = target;
        }

        state
    }
}

pub struct AudioVolumeHandle {
    volume: Arc<AtomicU32>,
}

impl AudioVolumeHandle {
    pub fn set(&self, volume: f32) {
        self.volume.store(volume.to_bits(), Ordering::Relaxed);
    }
}
