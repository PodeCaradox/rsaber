// Time stretching of the song for the song speed modifiers (Slower, Faster, Super Fast Song).
//
// Beat Saber plays the song faster or slower (AudioSource.pitch = song speed) and corrects the
// pitch with a pitch shifter in the audio mixer (AudioManager.musicPitch = 1 / song speed,
// "MusicPitchShifterWet"): the tempo changes, the pitch stays. rsaber does the same with WSOLA
// (waveform similarity overlap-add): frames of the input are taken at speed * the output hop and
// overlap-added with a Hann window; each frame is shifted within a search range to the position
// that continues the previous frame best (cross correlation), so there is no phasing.

const FRAME: usize = 2048; // [frames] Window length (~43 ms at 48 kHz).
const HOP_OUT: usize = FRAME / 2; // [frames] Output hop (Hann windows sum to 1 at 50 % overlap).
const SEARCH: usize = 384; // [frames] Max. shift of a frame from its nominal position.
const CORR_LEN: usize = FRAME / 2; // [frames] Length compared for the best shift.
const COARSE_STEP: usize = 4; // Coarse search: every 4th shift and sample, then refined.

pub struct TimeStretch {
    channels: usize,
    speed: f64,
    window: Box<[f32]>,
    input: Vec<f32>, // Interleaved.
    mono: Vec<f32>, // Channel mix of input (for the correlation).
    input_start: usize, // Absolute frame index of input[0].
    nominal: f64, // Absolute input position of the next frame.
    prev_pos_opt: Option<usize>, // Absolute input position of the previous frame.
    acc: Box<[f32]>, // Overlap-add accumulator (FRAME frames, interleaved).
}

impl TimeStretch {
    pub fn new(channels: usize, speed: f32) -> Self {
        let window = Box::from_iter((0..FRAME).map(|i| {
            let x = i as f32 / FRAME as f32; // Periodic Hann.
            0.5 - 0.5 * (2.0 * std::f32::consts::PI * x).cos()
        }));

        Self {
            channels,
            speed: speed as f64,
            window,
            input: Vec::new(),
            mono: Vec::new(),
            input_start: 0,
            nominal: 0.0,
            prev_pos_opt: None,
            acc: Box::from_iter(std::iter::repeat_n(0.0, FRAME * channels)),
        }
    }

    // Adds interleaved input samples, appends the stretched output to out.
    pub fn process(&mut self, buf: &[f32], out: &mut Vec<f32>) {
        out.clear();

        let channels = self.channels;
        self.input.extend_from_slice(buf);
        self.mono.extend(buf.chunks_exact(channels).map(|frame| frame.iter().sum::<f32>() / channels as f32));

        self.run(out);
    }

    // At the end of the input: the remaining output.
    pub fn flush(&mut self, out: &mut Vec<f32>) {
        let silence = vec![0.0; (FRAME + SEARCH * 2 + HOP_OUT) * self.channels];
        self.process(&silence, out);
    }

    fn run(&mut self, out: &mut Vec<f32>) {
        let channels = self.channels;
        let hop_in = HOP_OUT as f64 * self.speed;

        loop {
            let available_end = self.input_start + self.mono.len(); // Absolute end of the input.
            let center = self.nominal.round() as usize;

            // The frame (with search range) and the natural continuation of the previous frame
            // must be in the input.

            let needed = center + SEARCH + FRAME;
            let continuation_end = self.prev_pos_opt.map_or(0, |prev| prev + HOP_OUT + CORR_LEN);
            if needed > available_end || continuation_end > available_end {
                break;
            }

            let pos = match self.prev_pos_opt {
                Some(prev) => self.best_pos(center, prev + HOP_OUT),
                None => center,
            };

            // Overlap-add the frame and emit the first hop.

            let base = (pos - self.input_start) * channels;
            for i in 0..FRAME {
                let w = self.window[i];
                for c in 0..channels {
                    self.acc[i * channels + c] += w * self.input[base + i * channels + c];
                }
            }

            out.extend_from_slice(&self.acc[..HOP_OUT * channels]);
            self.acc.copy_within(HOP_OUT * channels.., 0);
            let len = self.acc.len();
            self.acc[len - HOP_OUT * channels..].fill(0.0);

            self.prev_pos_opt = Some(pos);
            self.nominal += hop_in;

            // Drop input that is not needed anymore.

            let keep_from = (self.nominal.floor() as usize).saturating_sub(SEARCH).min(pos + HOP_OUT);
            if keep_from > self.input_start + FRAME * 4 {
                let drop = keep_from - self.input_start;
                self.input.drain(..drop * channels);
                self.mono.drain(..drop);
                self.input_start += drop;
            }
        }
    }

    // Position in [center - SEARCH, center + SEARCH] that is most similar to the input at target.
    fn best_pos(&self, center: usize, target: usize) -> usize {
        let lo = center.saturating_sub(SEARCH).max(self.input_start);
        let hi = center + SEARCH;
        let t = &self.mono[target - self.input_start..target - self.input_start + CORR_LEN];

        let corr = |pos: usize, step: usize| {
            let x = &self.mono[pos - self.input_start..pos - self.input_start + CORR_LEN];
            let mut sum = 0.0;
            let mut energy = 1.0e-9;
            let mut i = 0;
            while i < CORR_LEN {
                sum += x[i] * t[i];
                energy += x[i] * x[i];
                i += step;
            }
            sum / energy.sqrt()
        };

        let mut best = center.clamp(lo, hi);
        let mut best_corr = f32::MIN;

        let mut pos = lo;
        while pos <= hi {
            let c = corr(pos, COARSE_STEP);
            if c > best_corr {
                best_corr = c;
                best = pos;
            }
            pos += COARSE_STEP;
        }

        let coarse = best;
        best_corr = f32::MIN;
        for pos in coarse.saturating_sub(COARSE_STEP).max(lo)..=(coarse + COARSE_STEP).min(hi) {
            let c = corr(pos, 1);
            if c > best_corr {
                best_corr = c;
                best = pos;
            }
        }

        best
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The output is 1 / speed as long as the input and keeps the frequency of a sine.
    #[test]
    fn stretch_length_and_pitch() {
        let rate = 48000.0;
        let input: Vec<f32> = (0..48000 * 2).flat_map(|i| {
            let v = (2.0 * std::f32::consts::PI * 440.0 * i as f32 / rate).sin();
            [v, v]
        }).collect();

        for speed in [0.85, 1.2, 1.5] {
            let mut ts = TimeStretch::new(2, speed);
            let mut out = Vec::new();
            let mut all = Vec::new();
            for chunk in input.chunks(4096) {
                ts.process(chunk, &mut out);
                all.extend_from_slice(&out);
            }
            ts.flush(&mut out);
            all.extend_from_slice(&out);

            let frames = all.len() / 2;
            let expected = 96000.0 / speed;
            assert!((frames as f32 - expected).abs() < expected * 0.05, "speed {speed}: {frames} frames, expected {expected}");

            // Zero crossings in the middle: 880 per second for 440 Hz.
            let mid = &all[(frames / 4) * 2..(frames * 3 / 4) * 2];
            let crossings = mid.chunks_exact(2).collect::<Vec<_>>().windows(2).filter(|w| (w[0][0] < 0.0) != (w[1][0] < 0.0)).count();
            let seconds = (mid.len() / 2) as f32 / rate;
            let freq = crossings as f32 / seconds / 2.0;
            assert!((freq - 440.0).abs() < 10.0, "speed {speed}: {freq} Hz");
        }
    }
}
