// Clicks for the audio latency settings: Beat Saber's metronome of the audio latency view
// (VisualMetronome, its AudioSource loops a clip with one interval) and the clicks of the tap test.
//
// The clip of Beat Saber's metronome is not referenced by the prefab (the AudioSource has no clip
// in the MainMenu scene), so the clicks are generated: an accented click at the start of each
// interval and a softer one at its half, like the ticks of the visual metronome.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::audio::{AudioInput, AudioSource, AudioSourceState};

const CLICK_LENGTH: f32 = 0.04; // [s]
const CLICK_DECAY: f32 = 0.008; // [s] exponential decay
const ACCENT_FREQ: f32 = 1760.0; // [Hz]
const NORMAL_FREQ: f32 = 1320.0; // [Hz]

#[derive(Clone, Copy)]
pub struct Click {
    pub time: f64, // [s] since the start of the click track (within the loop period)
    pub accent: bool,
}

pub struct ClickTrack {
    clicks: Vec<Click>,
    period_opt: Option<f64>, // Looping with this period, else played once.
    gain: f32,
    stop: Arc<AtomicBool>,
}

// Stops the click track (the source is dropped with the next buffer).
pub struct ClickTrackHandle {
    stop: Arc<AtomicBool>,
}

impl ClickTrackHandle {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for ClickTrackHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

impl ClickTrack {
    // Beat Saber's metronome: one interval, accent at its start, soft click at its half.
    pub fn metronome(interval: f64, gain: f32) -> (Self, ClickTrackHandle) {
        Self::new(vec![Click { time: 0.0, accent: true }, Click { time: interval / 2.0, accent: false }], Some(interval), gain)
    }

    // Clicks played once (tap test), the first and every fourth click accented.
    pub fn once(times: &[f64], gain: f32) -> (Self, ClickTrackHandle) {
        let clicks = times.iter().enumerate().map(|(i, time)| Click { time: *time, accent: i % 4 == 0 }).collect();
        Self::new(clicks, None, gain)
    }

    fn new(clicks: Vec<Click>, period_opt: Option<f64>, gain: f32) -> (Self, ClickTrackHandle) {
        let stop = Arc::new(AtomicBool::new(false));
        (Self { clicks, period_opt, gain, stop: Arc::clone(&stop) }, ClickTrackHandle { stop })
    }
}

impl AudioInput for ClickTrack {
    type Source = ClickTrackSource;

    fn build(self, channels: u16, sample_rate: u32) -> Self::Source {
        ClickTrackSource {
            track: self,
            channels: channels as usize,
            sample_rate: sample_rate as f64,
            frame: 0,
        }
    }
}

pub struct ClickTrackSource {
    track: ClickTrack,
    channels: usize,
    sample_rate: f64,
    frame: u64,
}

// Sample of a click at time t [s] after its start.
fn click_sample(t: f32, accent: bool) -> f32 {
    if !(0.0..CLICK_LENGTH).contains(&t) {
        return 0.0;
    }

    let freq = if accent { ACCENT_FREQ } else { NORMAL_FREQ };
    let amp = if accent { 1.0 } else { 0.6 };
    amp * (t * freq * std::f32::consts::TAU).sin() * (-t / CLICK_DECAY).exp()
}

impl AudioSource for ClickTrackSource {
    fn get_samples(&mut self, buf: &mut [f32]) -> AudioSourceState {
        if self.track.stop.load(Ordering::Relaxed) {
            return AudioSourceState::Drop;
        }

        let last = self.track.clicks.last().map_or(0.0, |click| click.time);

        for samples in buf.chunks_mut(self.channels) {
            let time = self.frame as f64 / self.sample_rate;
            let local = match self.track.period_opt {
                Some(period) => time % period,
                None => time,
            };

            let mut value = 0.0;
            for click in &self.track.clicks {
                value += click_sample((local - click.time) as f32, click.accent);
            }
            value *= self.track.gain;

            samples.fill(value);
            self.frame += 1;
        }

        if self.track.period_opt.is_none() && self.frame as f64 / self.sample_rate > last + 0.5 {
            return AudioSourceState::Drop;
        }

        AudioSourceState::Playing
    }
}
