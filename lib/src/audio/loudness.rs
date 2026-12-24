use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use crate::audio::{AudioInput, AudioSource, AudioSourceState};

// Beat Saber "Adaptive SFX" (AdaptiveSfxVolume on the song): the momentary loudness of the song
// (LufsMeter.MomentaryLoudness, ITU-R BS.1770 K-weighting, window 0.4 s, a reading every 0.1 s:
// MomentaryLoudnessBuffer(channels, frequency, 0.4, 4)), each reading at least -16 LUFS
// (_minThreshold), the average of the last 12 readings (MomentaryLoudnessHistory(12)) sets the
// volume of the effects: sfxVolume = loudness - (-10) + user offset [dB] (ApplyLoudness).
pub const ADAPTIVE_SFX_WINDOW: f32 = 0.4; // [s]
pub const ADAPTIVE_SFX_READINGS_PER_WINDOW: usize = 4;
pub const ADAPTIVE_SFX_MIN_LOUDNESS: f32 = -16.0; // [LUFS]
pub const ADAPTIVE_SFX_HISTORY: usize = 12;
pub const ADAPTIVE_SFX_REFERENCE: f32 = -10.0; // [LUFS] loudness with the effects at the user volume

// Gain of the effects for the average loudness [LUFS] (relative to the user volume).
pub fn adaptive_sfx_gain(loudness: f32) -> f32 {
    10.0f32.powf((loudness - ADAPTIVE_SFX_REFERENCE) / 20.0)
}

// Biquad (direct form I) of the K-weighting.
#[derive(Clone, Copy, Debug)]
pub struct Biquad {
    b: [f64; 3],
    a: [f64; 2], // a1, a2 (a0 = 1)
    x: [f64; 2],
    y: [f64; 2],
}

impl Biquad {
    // LufsMeter: AudioJobHelpers.GetHighShelfDeManCoefficients(3.9998438, 0.70717525, 1681.9745, rate)
    // (the formulas of Brecht De Man, as in libebur128).
    pub fn high_shelf(gain_db: f64, q: f64, fc: f64, rate: f64) -> Self {
        let k = (std::f64::consts::PI * fc / rate).tan();
        let vh = 10f64.powf(gain_db / 20.0);
        let vb = vh.powf(0.499666774155);
        let a0 = 1.0 + k / q + k * k;

        Self {
            b: [(vh + vb * k / q + k * k) / a0, 2.0 * (k * k - vh) / a0, (vh - vb * k / q + k * k) / a0],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            x: [0.0; 2],
            y: [0.0; 2],
        }
    }

    // GetHighPassDeManCoefficients(0.50032705, 38.135471, rate).
    pub fn high_pass(q: f64, fc: f64, rate: f64) -> Self {
        let k = (std::f64::consts::PI * fc / rate).tan();
        let a0 = 1.0 + k / q + k * k;

        Self {
            b: [1.0, -2.0, 1.0],
            a: [2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0],
            x: [0.0; 2],
            y: [0.0; 2],
        }
    }

    pub fn process(&mut self, x: f64) -> f64 {
        let y = self.b[0] * x + self.b[1] * self.x[0] + self.b[2] * self.x[1] - self.a[0] * self.y[0] - self.a[1] * self.y[1];
        self.x = [x, self.x[0]];
        self.y = [y, self.y[0]];
        y
    }
}

// Momentary loudness meter with the history of Beat Saber (testable without audio).
pub struct LoudnessMeter {
    channels: usize,
    filters: Vec<(Biquad, Biquad)>,
    block_frames: usize, // Frames of a reading interval (0.1 s)
    block_pos: usize,
    block_sum: f64,
    blocks: [f64; ADAPTIVE_SFX_READINGS_PER_WINDOW], // Sums of the K-weighted squares of the last blocks
    block_index: usize,
    history: [f32; ADAPTIVE_SFX_HISTORY],
    history_index: usize,
    history_full: bool,
}

impl LoudnessMeter {
    pub fn new(channels: usize, sample_rate: u32) -> Self {
        let rate = sample_rate as f64;
        let channels = channels.max(1);

        Self {
            channels,
            filters: (0..channels).map(|_| (Biquad::high_shelf(3.9998438358306885, 0.7071752548217773, 1681.9744873046875, rate), Biquad::high_pass(0.5003270506858826, 38.13547134399414, rate))).collect(),
            block_frames: ((sample_rate as f32 * ADAPTIVE_SFX_WINDOW) as usize / ADAPTIVE_SFX_READINGS_PER_WINDOW).max(1),
            block_pos: 0,
            block_sum: 0.0,
            blocks: [0.0; ADAPTIVE_SFX_READINGS_PER_WINDOW],
            block_index: 0,
            history: [0.0; ADAPTIVE_SFX_HISTORY],
            history_index: 0,
            history_full: false,
        }
    }

    // Interleaved samples; returns true, when a new reading was added.
    pub fn add(&mut self, samples: &[f32]) -> bool {
        let mut added = false;

        for frame in samples.chunks_exact(self.channels) {
            for (value, (shelf, high_pass)) in frame.iter().zip(self.filters.iter_mut()) {
                let z = high_pass.process(shelf.process(*value as f64));
                self.block_sum += z * z;
            }

            self.block_pos += 1;

            if self.block_pos == self.block_frames {
                self.blocks[self.block_index] = self.block_sum;
                self.block_index = (self.block_index + 1) % ADAPTIVE_SFX_READINGS_PER_WINDOW;
                self.block_pos = 0;
                self.block_sum = 0.0;

                // The reading over the whole window, in the first window the rest is silence.
                let mean_square = self.blocks.iter().sum::<f64>() / (self.block_frames * ADAPTIVE_SFX_READINGS_PER_WINDOW) as f64;
                let loudness = if mean_square > 0.0 { (-0.691 + 10.0 * mean_square.log10()) as f32 } else { f32::NEG_INFINITY };
                self.add_reading(loudness);
                added = true;
            }
        }

        added
    }

    // MomentaryLoudnessHistory.Add with Math.Max(_minThreshold, loudness).
    pub fn add_reading(&mut self, loudness: f32) {
        self.history[self.history_index] = loudness.max(ADAPTIVE_SFX_MIN_LOUDNESS);
        self.history_index = (self.history_index + 1) % ADAPTIVE_SFX_HISTORY;
        if self.history_index == 0 {
            self.history_full = true;
        }
    }

    // MomentaryLoudnessHistory.GetAverageLoudness: the average of the readings (0 without any).
    pub fn average(&self) -> f32 {
        let count = if self.history_full { ADAPTIVE_SFX_HISTORY } else { self.history_index };
        self.history[..count].iter().map(|value| value / count as f32).sum()
    }

    pub fn has_readings(&self) -> bool {
        self.history_full || self.history_index > 0
    }
}

// Audio input that measures the loudness of the inner input (samples pass unchanged).
pub struct AudioLoudness<T> {
    inner_input: T,
    average: Arc<AtomicU32>,
}

impl<T: AudioInput> AudioLoudness<T> {
    pub fn new(inner_input: T) -> (Self, AudioLoudnessHandle) {
        let average = Arc::new(AtomicU32::new(f32::NAN.to_bits()));

        let input = Self {
            inner_input,
            average: Arc::clone(&average),
        };

        (input, AudioLoudnessHandle { average })
    }
}

impl<T: AudioInput> AudioInput for AudioLoudness<T> {
    type Source = AudioLoudnessSource<T::Source>;

    fn build(self, channels: u16, sample_rate: u32) -> Self::Source {
        AudioLoudnessSource {
            inner_source: self.inner_input.build(channels, sample_rate),
            meter: LoudnessMeter::new(channels as usize, sample_rate),
            average: self.average,
        }
    }
}

pub struct AudioLoudnessSource<T> {
    inner_source: T,
    meter: LoudnessMeter,
    average: Arc<AtomicU32>,
}

impl<T: AudioSource> AudioSource for AudioLoudnessSource<T> {
    fn get_samples(&mut self, buf: &mut [f32]) -> AudioSourceState {
        let state = self.inner_source.get_samples(buf);

        // OnAudioFilterRead only runs while the song plays.
        if matches!(state, AudioSourceState::Playing) && self.meter.add(buf) {
            self.average.store(self.meter.average().to_bits(), Ordering::Relaxed);
        }

        state
    }
}

#[derive(Clone)]
pub struct AudioLoudnessHandle {
    average: Arc<AtomicU32>,
}

impl AudioLoudnessHandle {
    // Average momentary loudness [LUFS], None before the first reading.
    pub fn average(&self) -> Option<f32> {
        let value = f32::from_bits(self.average.load(Ordering::Relaxed));
        (!value.is_nan()).then_some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn k_weighted_sine_loudness() {
        // ITU-R BS.1770: a 1 kHz sine at 0 dBFS on one channel reads -3.01 LUFS (stereo both
        // channels -0.0); within 0.1 LU.
        let rate = 48000;
        let mut meter = LoudnessMeter::new(2, rate);
        let samples: Vec<f32> = (0..rate as usize).flat_map(|i| {
            let v = (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / rate as f32).sin();
            [v, 0.0]
        }).collect();
        meter.add(&samples);

        let last = meter.history[(meter.history_index + ADAPTIVE_SFX_HISTORY - 1) % ADAPTIVE_SFX_HISTORY];
        assert!((last - -3.01).abs() < 0.1, "{}", last);
    }

    #[test]
    fn history_min_threshold_and_average() {
        let mut meter = LoudnessMeter::new(2, 48000);
        assert!(!meter.has_readings());
        assert_eq!(meter.average(), 0.0);

        meter.add_reading(-40.0); // Silence counts as -16
        meter.add_reading(-10.0);
        assert!((meter.average() - -13.0).abs() < 1.0e-4);

        for _ in 0..ADAPTIVE_SFX_HISTORY {
            meter.add_reading(-8.0);
        }
        assert!((meter.average() - -8.0).abs() < 1.0e-4); // Only the last 12 readings
    }

    #[test]
    fn readings_every_tenth_second() {
        let rate = 48000;
        let mut meter = LoudnessMeter::new(1, rate);
        let samples = vec![0.5f32; rate as usize]; // 1 s
        meter.add(&samples);

        // The first reading after 0.1 s (over 0.4 s with silence), then every 0.1 s.
        assert_eq!(meter.history_index, 10);

        // Blocks of 0.1 s of a full scale sine: the first reading is 6 dB below the fourth.
        let mut meter = LoudnessMeter::new(1, rate);
        let samples: Vec<f32> = (0..(rate / 10 * 4) as usize).map(|i| (2.0 * std::f32::consts::PI * 1000.0 * i as f32 / rate as f32).sin()).collect();
        meter.add(&samples);
        assert!((meter.history[3] - meter.history[0] - 6.02).abs() < 0.1, "{:?}", meter.history);
    }

    #[test]
    fn gain() {
        assert!((adaptive_sfx_gain(-10.0) - 1.0).abs() < 1.0e-6);
        assert!((adaptive_sfx_gain(-16.0) - 0.501).abs() < 1.0e-3);
    }
}
