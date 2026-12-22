use std::sync::{Arc, Mutex};

use crate::audio::{AudioInput, AudioSource, AudioSourceState};

// Spectrum of the song for the spectrograms of the environments, like Beat Saber's
// BasicSpectrogramData:
// - AudioSource.GetSpectrumData(samples, channel 0, FFTWindow.BlackmanHarris) with a 64 entry
//   array, once per frame. Unity's spectrum has as many bins as the array, from 0 Hz to the
//   Nyquist frequency, so it is the first half of a 128 point FFT of the latest samples of
//   channel 0 (left).
// - ProcessSamples: target = log(sample + 1) * (index + 1); rising by more than
//   _instantChangeThreshold (0.1) is taken over at once, otherwise the value moves towards the
//   target with Mathf.Lerp(value, target, deltaTime * 8) (rising) or deltaTime * 4 (falling).
//
// Assumption (not in Beat Saber's code, Unity/FMOD internals): the magnitude of a bin is
// |X(k)| * 2 / N (N = 128), so a full scale sine gives about the coherent gain of the window
// (0.36) in its bin.
pub const SPECTRUM_BINS: usize = 64;
pub const SPECTRUM_FFT_SIZE: usize = 2 * SPECTRUM_BINS;
pub const SPECTROGRAM_INSTANT_CHANGE: f32 = 0.1; // _instantChangeThreshold

// 4-term Blackman-Harris window (FFTWindow.BlackmanHarris), symmetric.
pub fn blackman_harris(n: usize, size: usize) -> f32 {
    let x = 2.0 * std::f64::consts::PI * n as f64 / (size - 1) as f64;
    (0.35875 - 0.48829 * x.cos() + 0.14128 * (2.0 * x).cos() - 0.01168 * (3.0 * x).cos()) as f32
}

// Precomputed window and twiddle factors of the 128 point transform.
pub struct SpectrumAnalyzer {
    window: [f32; SPECTRUM_FFT_SIZE],
    cos: [f32; SPECTRUM_FFT_SIZE],
    sin: [f32; SPECTRUM_FFT_SIZE],
}

impl SpectrumAnalyzer {
    pub fn new() -> Self {
        let mut window = [0.0; SPECTRUM_FFT_SIZE];
        let mut cos = [0.0; SPECTRUM_FFT_SIZE];
        let mut sin = [0.0; SPECTRUM_FFT_SIZE];

        for i in 0..SPECTRUM_FFT_SIZE {
            window[i] = blackman_harris(i, SPECTRUM_FFT_SIZE);
            let a = 2.0 * std::f64::consts::PI * i as f64 / SPECTRUM_FFT_SIZE as f64;
            cos[i] = a.cos() as f32;
            sin[i] = a.sin() as f32;
        }

        Self {
            window,
            cos,
            sin,
        }
    }

    // Magnitudes of the bins 0..63 of the windowed samples (oldest first). A direct DFT: 64 x 128
    // multiply-adds per frame, cheaper than the bookkeeping of an FFT at this size.
    pub fn spectrum(&self, samples: &[f32; SPECTRUM_FFT_SIZE]) -> [f32; SPECTRUM_BINS] {
        let mut windowed = [0.0f32; SPECTRUM_FFT_SIZE];
        for i in 0..SPECTRUM_FFT_SIZE {
            windowed[i] = samples[i] * self.window[i];
        }

        let mut out = [0.0; SPECTRUM_BINS];
        let scale = 2.0 / SPECTRUM_FFT_SIZE as f32;

        for (k, value) in out.iter_mut().enumerate() {
            let mut re = 0.0f32;
            let mut im = 0.0f32;
            let mut index = 0usize;
            for x in windowed.iter() {
                re += x * self.cos[index];
                im -= x * self.sin[index];
                index = (index + k) % SPECTRUM_FFT_SIZE;
            }
            *value = (re * re + im * im).sqrt() * scale;
        }

        out
    }
}

impl Default for SpectrumAnalyzer {
    fn default() -> Self {
        Self::new()
    }
}

// Smoothed values of the spectrogram (BasicSpectrogramData.ProcessedSamples).
#[derive(Clone)]
pub struct SpectrogramData {
    pub processed: [f32; SPECTRUM_BINS],
}

impl SpectrogramData {
    pub fn new() -> Self {
        Self {
            processed: [0.0; SPECTRUM_BINS],
        }
    }

    // BasicSpectrogramData.ProcessSamples, dt: Time.deltaTime [s].
    pub fn process(&mut self, samples: &[f32; SPECTRUM_BINS], dt: f32) {
        for (i, (value, sample)) in self.processed.iter_mut().zip(samples.iter()).enumerate() {
            let target = (sample + 1.0).ln() * (i + 1) as f32;
            if *value < target {
                if target - *value > SPECTROGRAM_INSTANT_CHANGE {
                    *value = target;
                } else {
                    *value = lerp(*value, target, dt * 8.0);
                }
            } else {
                *value = lerp(*value, target, dt * 4.0);
            }
        }
    }
}

impl Default for SpectrogramData {
    fn default() -> Self {
        Self::new()
    }
}

// Mathf.Lerp: t clamped to 0..1.
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t.clamp(0.0, 1.0)
}

// Audio input which keeps the latest 128 samples of channel 0 of the inner input for the
// spectrum (samples pass unchanged).
pub struct AudioSpectrum<T> {
    inner_input: T,
    latest: Arc<Mutex<[f32; SPECTRUM_FFT_SIZE]>>,
}

impl<T: AudioInput> AudioSpectrum<T> {
    pub fn new(inner_input: T) -> (Self, AudioSpectrumHandle) {
        let latest = Arc::new(Mutex::new([0.0; SPECTRUM_FFT_SIZE]));

        let input = Self {
            inner_input,
            latest: Arc::clone(&latest),
        };

        (input, AudioSpectrumHandle { latest, analyzer: Arc::new(SpectrumAnalyzer::new()) })
    }
}

impl<T: AudioInput> AudioInput for AudioSpectrum<T> {
    type Source = AudioSpectrumSource<T::Source>;

    fn build(self, channels: u16, sample_rate: u32) -> Self::Source {
        AudioSpectrumSource {
            inner_source: self.inner_input.build(channels, sample_rate),
            channels: channels.max(1) as usize,
            ring: [0.0; SPECTRUM_FFT_SIZE],
            ring_pos: 0,
            latest: self.latest,
        }
    }
}

pub struct AudioSpectrumSource<T> {
    inner_source: T,
    channels: usize,
    ring: [f32; SPECTRUM_FFT_SIZE],
    ring_pos: usize,
    latest: Arc<Mutex<[f32; SPECTRUM_FFT_SIZE]>>,
}

impl<T: AudioSource> AudioSource for AudioSpectrumSource<T> {
    fn get_samples(&mut self, buf: &mut [f32]) -> AudioSourceState {
        let state = self.inner_source.get_samples(buf);

        if matches!(state, AudioSourceState::Playing) {
            for frame in buf.chunks_exact(self.channels) {
                self.ring[self.ring_pos] = frame[0];
                self.ring_pos = (self.ring_pos + 1) % SPECTRUM_FFT_SIZE;
            }

            // The audio thread never waits for the render thread.
            if let Ok(mut latest) = self.latest.try_lock() {
                let (newer, older) = self.ring.split_at(self.ring_pos);
                latest[..older.len()].copy_from_slice(older);
                latest[older.len()..].copy_from_slice(newer);
            }
        }

        state
    }
}

#[derive(Clone)]
pub struct AudioSpectrumHandle {
    latest: Arc<Mutex<[f32; SPECTRUM_FFT_SIZE]>>,
    analyzer: Arc<SpectrumAnalyzer>,
}

impl AudioSpectrumHandle {
    // Spectrum of the latest samples (AudioSource.GetSpectrumData).
    pub fn spectrum(&self) -> [f32; SPECTRUM_BINS] {
        let samples = *self.latest.lock().unwrap();
        self.analyzer.spectrum(&samples)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window() {
        // Symmetric 4-term Blackman-Harris: almost 0 at the ends, 1 in the middle.
        assert!((blackman_harris(0, SPECTRUM_FFT_SIZE) - 0.00006).abs() < 1.0e-4);
        assert!((blackman_harris(SPECTRUM_FFT_SIZE - 1, SPECTRUM_FFT_SIZE) - 0.00006).abs() < 1.0e-4);
        let mid = (blackman_harris(63, SPECTRUM_FFT_SIZE) + blackman_harris(64, SPECTRUM_FFT_SIZE)) * 0.5;
        assert!((mid - 1.0).abs() < 1.0e-3, "{}", mid);
        for i in 0..SPECTRUM_FFT_SIZE {
            let a = blackman_harris(i, SPECTRUM_FFT_SIZE);
            let b = blackman_harris(SPECTRUM_FFT_SIZE - 1 - i, SPECTRUM_FFT_SIZE);
            assert!((a - b).abs() < 1.0e-5);
        }
    }

    #[test]
    fn bins() {
        // A full scale sine at the center of bin 10 (sample rate / 128 * 10): its bin is the
        // largest, about the coherent gain of the window (0.359), far away bins are near 0.
        let analyzer = SpectrumAnalyzer::new();
        let mut samples = [0.0f32; SPECTRUM_FFT_SIZE];
        for (i, s) in samples.iter_mut().enumerate() {
            *s = (2.0 * std::f32::consts::PI * 10.0 * i as f32 / SPECTRUM_FFT_SIZE as f32).sin();
        }
        let spectrum = analyzer.spectrum(&samples);

        let max = (0..SPECTRUM_BINS).max_by(|a, b| spectrum[*a].total_cmp(&spectrum[*b])).unwrap();
        assert_eq!(max, 10);
        assert!((spectrum[10] - 0.359).abs() < 0.01, "{}", spectrum[10]);
        assert!(spectrum[20] < 1.0e-3 && spectrum[40] < 1.0e-3);

        // Silence and DC.
        assert!(analyzer.spectrum(&[0.0; SPECTRUM_FFT_SIZE]).iter().all(|v| *v == 0.0));
        let dc = analyzer.spectrum(&[0.5; SPECTRUM_FFT_SIZE]);
        assert!((dc[0] - 0.5 * 2.0 * 0.359).abs() < 0.01, "{}", dc[0]);
    }

    #[test]
    fn smoothing() {
        let mut data = SpectrogramData::new();
        let mut samples = [0.0; SPECTRUM_BINS];

        // Bin 0: target log(1.2) = 0.182 > 0.1 above: taken over at once.
        samples[0] = 0.2;
        // Bin 1: target log(1.02) * 2 = 0.0396, less than 0.1 above: lerp with dt * 8.
        samples[1] = 0.02;
        data.process(&samples, 0.01);
        assert!((data.processed[0] - 1.2f32.ln()).abs() < 1.0e-6);
        assert!((data.processed[1] - 1.02f32.ln() * 2.0 * 0.08).abs() < 1.0e-6);

        // Falling: lerp with dt * 4.
        let before = data.processed[0];
        data.process(&[0.0; SPECTRUM_BINS], 0.01);
        assert!((data.processed[0] - before * (1.0 - 0.04)).abs() < 1.0e-6);

        // Mathf.Lerp clamps t: a long frame reaches the target.
        data.process(&[0.0; SPECTRUM_BINS], 1.0);
        assert!(data.processed.iter().all(|v| *v == 0.0));
    }
}
