// Audio latency: the delay between the samples rsaber writes and the moment they are heard.
//
// 1. Latency reported by the sound system. PipeWire reports per output buffer how long it takes
//    until the buffer reaches the device (pw_time.delay, for Bluetooth sinks including the codec
//    and transport delay, A2DP delay reporting), rsaber_hackedcpal passes it as the playback
//    timestamp of the output callback. The audio clock of rsaber (Stream::get_timestamp) already
//    subtracts this delay and the queued buffer, so the song time is aligned to what is heard as
//    far as the sound system knows it. The value is measured continuously (also when Bluetooth
//    headphones are connected) and shown in the settings and the debug view.
//
// 2. A remaining delay the sound system doesn't know (headphones that don't report their delay)
//    is compensated with Beat Saber's "Audiolatenz" (manual value, song time = audio time −
//    latency). It can be set with Beat Saber's visual metronome (VisualMetronome) or measured
//    with the tap test ("Latenz messen"): clicks at a steady tempo, the player presses the
//    trigger on each click they hear, the median offset of the presses is the latency.

use std::sync::atomic::{AtomicU32, Ordering};

// Latency reported by the sound system [s] (NaN: unknown), set by the audio engine.
static REPORTED_LATENCY: AtomicU32 = AtomicU32::new(0x7fc00000); // f32::NAN

pub fn set_reported_latency(latency: f32) {
    REPORTED_LATENCY.store(latency.to_bits(), Ordering::Relaxed);
}

// Latency reported by the sound system [s], already compensated by the audio clock.
pub fn reported_latency() -> Option<f32> {
    let latency = f32::from_bits(REPORTED_LATENCY.load(Ordering::Relaxed));
    latency.is_finite().then_some(latency)
}

// Latency of one output buffer [s]: the delay from the callback to the playback of its first frame
// (pw_time.delay) plus the buffer itself (what Stream::get_timestamp subtracts: the queued and
// buffered frames and the delay).
pub fn buffer_latency(callback_ns: u128, playback_ns: u128, frames: usize, sample_rate: u32) -> f32 {
    let delay = playback_ns.saturating_sub(callback_ns) as f64 / 1e9;
    let buffer = if sample_rate > 0 { frames as f64 / sample_rate as f64 } else { 0.0 };
    (delay + buffer) as f32
}

// Smoothing of the per-buffer values (they jitter by a buffer). A change of more than JUMP (e.g.
// other headphones) is taken over at once.
pub struct LatencySmoother {
    value: Option<f32>,
}

impl LatencySmoother {
    const RATE: f32 = 0.02; // Per buffer
    const JUMP: f32 = 0.03; // [s]

    pub const fn new() -> Self {
        Self { value: None }
    }

    pub fn update(&mut self, latency: f32) -> f32 {
        let value = match self.value {
            Some(value) if (latency - value).abs() <= Self::JUMP => value + (latency - value) * Self::RATE,
            _ => latency,
        };
        self.value = Some(value);
        value
    }
}

// Tap test ("Latenz messen").
pub const TAP_BPM: f64 = 100.0;
pub const TAP_CLICKS: usize = 16;
pub const TAP_SKIP: usize = 4; // The first clicks are only for getting into the tempo.
pub const TAP_LEAD_IN: f64 = 1.0; // [s] before the first click.
pub const TAP_MIN_TAPS: usize = 6;
pub const LATENCY_STEP: f32 = 0.005; // [s] like the setting
pub const LATENCY_MAX: f32 = 0.3; // [s] Beat Saber: TimeSlider 0..0.3

pub fn tap_interval() -> f64 {
    60.0 / TAP_BPM
}

// Times of the clicks of the tap test [s] since the start of the click track.
pub fn tap_click_times() -> Vec<f64> {
    (0..TAP_CLICKS).map(|i| TAP_LEAD_IN + i as f64 * tap_interval()).collect()
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TapResult {
    pub latency: f32, // [s] rounded to LATENCY_STEP, clamped to 0..LATENCY_MAX
    pub raw: f32, // [s] median offset before rounding and clamping
    pub used: usize, // Number of presses used
}

fn median(values: &mut [f64]) -> f64 {
    values.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = values.len();
    if n % 2 == 1 { values[n / 2] } else { (values[n / 2 - 1] + values[n / 2]) / 2.0 }
}

// Offsets of the presses to the clicks: each press is assigned to the nearest click (within half
// an interval), only the first press per click counts, the first `skip` clicks are ignored. Then
// the outliers are removed (more than 3 robust standard deviations from the median, at least 20 ms)
// and the median of the rest is the latency.
pub fn analyze_taps(click_times: &[f64], tap_times: &[f64], skip: usize) -> Option<TapResult> {
    if click_times.len() < 2 {
        return None;
    }

    let interval = click_times[1] - click_times[0];
    let mut offsets_by_click: Vec<Option<f64>> = vec![None; click_times.len()];

    for &tap in tap_times {
        let (index, offset) = click_times.iter().enumerate()
            .map(|(index, click)| (index, tap - click))
            .min_by(|a, b| a.1.abs().partial_cmp(&b.1.abs()).unwrap())?;

        if offset.abs() <= interval / 2.0 && index >= skip && offsets_by_click[index].is_none() {
            offsets_by_click[index] = Some(offset);
        }
    }

    let mut offsets: Vec<f64> = offsets_by_click.into_iter().flatten().collect();
    if offsets.len() < TAP_MIN_TAPS {
        return None;
    }

    let med = median(&mut offsets.clone());
    let mut deviations: Vec<f64> = offsets.iter().map(|offset| (offset - med).abs()).collect();
    let mad = median(&mut deviations);
    let limit = (3.0 * 1.4826 * mad).max(0.02);
    offsets.retain(|offset| (offset - med).abs() <= limit);

    if offsets.len() < TAP_MIN_TAPS {
        return None;
    }

    let used = offsets.len();
    let raw = median(&mut offsets) as f32;
    let latency = ((raw / LATENCY_STEP).round() * LATENCY_STEP).clamp(0.0, LATENCY_MAX);

    Some(TapResult { latency, raw, used })
}

// Beat Saber's VisualMetronome (settings, audio latency): a ticker moves left and right, it turns
// at each full interval (the metronome sound of the interval), the center ticker flashes wide
// at the turn and high at half the interval, then shrinks back with lerp(size, normal, dt * smooth).
// The time is the audio time minus the latency (zeroOffset), so the movement is delayed like the
// notes in a level.
pub struct VisualMetronome {
    prev_time: f32,
    direction: f32,
    size: (f32, f32), // [UI units]
}

impl VisualMetronome {
    // VisualMetronome prefab (MainMenu scene): _metronomeInterval 1, _normalTickerSize (1.2, 1.2),
    // _tickTickerSize0 (40, 4), _tickTickerSize1 (0.8, 5), _smooth 12, padding 2 left and right.
    pub const INTERVAL: f32 = 1.0;
    pub const NORMAL_SIZE: (f32, f32) = (1.2, 1.2);
    pub const TICK_SIZE0: (f32, f32) = (40.0, 4.0);
    pub const TICK_SIZE1: (f32, f32) = (0.8, 5.0);
    pub const SMOOTH: f32 = 12.0;
    pub const PADDING: f32 = 2.0;

    pub const fn new() -> Self {
        Self {
            prev_time: 0.0,
            direction: 1.0,
            size: Self::NORMAL_SIZE,
        }
    }

    // Returns the position of the moving ticker (0..1) and the size of the center ticker.
    // VisualMetronome.Update: t = (audioTime − zeroOffset) mod interval.
    pub fn update(&mut self, audio_time: f32, zero_offset: f32, dt: f32, dont_tick: bool) -> (f32, (f32, f32)) {
        let t = audio_time - zero_offset;
        let t = t - (t / Self::INTERVAL).floor() * Self::INTERVAL;

        if t < self.prev_time {
            self.direction = -self.direction;
            if !dont_tick {
                self.size = Self::TICK_SIZE0;
            }
        }

        if self.prev_time <= 0.5 && t >= 0.5 {
            if !dont_tick {
                self.size = Self::TICK_SIZE1;
            }
        } else {
            let f = (dt * Self::SMOOTH).clamp(0.0, 1.0);
            self.size.0 += (Self::NORMAL_SIZE.0 - self.size.0) * f;
            self.size.1 += (Self::NORMAL_SIZE.1 - self.size.1) * f;
        }

        let mut pos = t / Self::INTERVAL;
        if self.direction < 0.0 {
            pos = 1.0 - pos;
        }

        self.prev_time = t;
        (pos, self.size)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_buffer_latency() {
        // 40 ms delay to the device plus a buffer of 480 frames at 48 kHz (10 ms).
        let latency = buffer_latency(1_000_000_000, 1_040_000_000, 480, 48000);
        assert!((latency - 0.05).abs() < 1e-6);

        // Playback before the callback (clock jitter): no negative delay.
        assert!((buffer_latency(2_000, 1_000, 0, 48000)).abs() < 1e-9);
        assert_eq!(buffer_latency(0, 0, 480, 0), 0.0);
    }

    #[test]
    fn test_smoother() {
        let mut smoother = LatencySmoother::new();
        assert_eq!(smoother.update(0.05), 0.05);

        // Jitter of a buffer is smoothed.
        let value = smoother.update(0.06);
        assert!(value > 0.05 && value < 0.051);

        // Other headphones (Bluetooth, +150 ms): taken over at once.
        assert_eq!(smoother.update(0.2), 0.2);
    }

    #[test]
    fn test_reported_latency() {
        set_reported_latency(f32::NAN);
        assert_eq!(reported_latency(), None);
        set_reported_latency(0.12);
        assert_eq!(reported_latency(), Some(0.12));
    }

    fn make_taps(offsets: &[f64]) -> (Vec<f64>, Vec<f64>) {
        let clicks = tap_click_times();
        let taps = clicks.iter().zip(offsets).map(|(click, offset)| click + offset).collect();
        (clicks, taps)
    }

    #[test]
    fn test_taps_median() {
        // Constant 150 ms (Bluetooth) with some jitter, the first clicks are ignored.
        let mut offsets = vec![0.3, 0.25, 0.2, 0.18];
        offsets.extend([0.14, 0.16, 0.15, 0.152, 0.148, 0.155, 0.145, 0.15, 0.149, 0.151, 0.15, 0.153]);
        let (clicks, taps) = make_taps(&offsets);

        let result = analyze_taps(&clicks, &taps, TAP_SKIP).unwrap();
        assert_eq!(result.used, 12);
        assert!((result.raw - 0.15).abs() < 0.002);
        assert!((result.latency - 0.15).abs() < 1e-6);
    }

    #[test]
    fn test_taps_outliers() {
        // Two presses far off (a double press, a late reaction) are removed.
        let offsets = [0.0, 0.0, 0.0, 0.0, 0.08, 0.082, 0.079, 0.081, 0.08, 0.25, 0.078, 0.083, -0.2, 0.08, 0.081, 0.079];
        let (clicks, taps) = make_taps(&offsets);

        let result = analyze_taps(&clicks, &taps, TAP_SKIP).unwrap();
        assert_eq!(result.used, 10);
        assert!((result.latency - 0.08).abs() < 1e-6);
    }

    #[test]
    fn test_taps_rounding_and_clamp() {
        // Rounded to 5 ms.
        let (clicks, taps) = make_taps(&[0.0, 0.0, 0.0, 0.0, 0.122, 0.122, 0.122, 0.122, 0.122, 0.122, 0.122, 0.122, 0.122, 0.122, 0.122, 0.122]);
        assert!((analyze_taps(&clicks, &taps, TAP_SKIP).unwrap().latency - 0.12).abs() < 1e-6);

        // Presses before the clicks (anticipation): 0, never negative.
        let (clicks, taps) = make_taps(&[-0.03; TAP_CLICKS]);
        assert_eq!(analyze_taps(&clicks, &taps, TAP_SKIP).unwrap().latency, 0.0);
    }

    #[test]
    fn test_taps_too_few() {
        // Only 5 presses after the lead-in: no result.
        let clicks = tap_click_times();
        let taps: Vec<f64> = clicks[TAP_SKIP..TAP_SKIP + 5].iter().map(|click| click + 0.1).collect();
        assert_eq!(analyze_taps(&clicks, &taps, TAP_SKIP), None);

        // Double presses count once per click.
        let mut taps: Vec<f64> = clicks[TAP_SKIP..TAP_SKIP + 5].iter().map(|click| click + 0.1).collect();
        taps.extend(clicks[TAP_SKIP..TAP_SKIP + 5].iter().map(|click| click + 0.12));
        assert_eq!(analyze_taps(&clicks, &taps, TAP_SKIP), None);
    }

    #[test]
    fn test_visual_metronome() {
        let mut metronome = VisualMetronome::new();
        let dt = 1.0 / 72.0;
        let mut time = 0.0;
        let mut flashes = 0;

        // Two intervals: the ticker turns once (wide flash) and flashes high at each half.
        let (pos0, _) = metronome.update(time, 0.0, dt, false);
        assert!(pos0 < 0.02);

        let mut max_pos: f32 = 0.0;
        while time < 1.99 {
            time += dt;
            let (pos, size) = metronome.update(time, 0.0, dt, false);
            if size.0 > 30.0 { // Wide flash (already shrunk by one lerp step in the same frame).
                flashes += 1;
                assert!(pos > 0.98); // Turned: moving back from the right.
            }
            if time < 1.0 {
                max_pos = max_pos.max(pos);
            }
        }
        assert_eq!(flashes, 1);
        assert!(max_pos > 0.98);

        // The latency delays the movement (zeroOffset).
        let mut a = VisualMetronome::new();
        let mut b = VisualMetronome::new();
        let (pos_a, _) = a.update(0.3, 0.0, dt, false);
        let (pos_b, _) = b.update(0.4, 0.1, dt, false);
        assert!((pos_a - pos_b).abs() < 1e-5);
    }
}
