use std::io;
use std::iter;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use atomic::Atomic;
use bytemuck::NoUninit;
use rubato::{Fft, FixedSync, Resampler};
use rubato::audioadapter_buffers::direct::InterleavedSlice;
use symphonia::core::errors::Error as symphonia_Error;
use symphonia::core::formats::TrackType;
use symphonia::core::io::{MediaSourceStream, ReadOnlySource};

use crate::asset::AssetFileBox;
use crate::audio::{AudioInput, AudioSource, AudioSourceState};
use crate::audio::stretch::TimeStretch;
use crate::circbuf::{self, Receiver, Sender};

const BUF_LEN: u16 = 3; // [s]
const RATE_CONV_CHUNK: usize = 1024;

pub struct AudioFile {
    asset_file: AssetFileBox,
    inner: InnerRc,
    start: f32, // [s] Playback starts here (Beat Saber: AudioSource.time, e.g. previewStartTime).
    looped: bool, // Beat Saber: AudioSource.loop, the file is played again from the start at its end.
    speed: f32, // Song speed (tempo, the pitch stays), see stretch.rs.
}

// Skips the first frames of the output (start time of the playback).
struct Skip {
    frames: usize,
    channels: usize,
}

impl Skip {
    fn new(start: f32, channels: usize, sample_rate: u32) -> Self {
        Self {
            frames: (start.max(0.0) * sample_rate as f32) as usize,
            channels,
        }
    }

    // The part of buf after the skipped frames.
    fn process<'a>(&mut self, buf: &'a [f32]) -> &'a [f32] {
        let frames = buf.len() / self.channels;
        let skip = self.frames.min(frames);
        self.frames -= skip;
        &buf[skip * self.channels..]
    }
}

impl AudioFile {
    pub fn new(asset_file: AssetFileBox) -> (Self, AudioFileHandle) {
        let inner = Inner {
            state: Atomic::new(State::Paused),
            at_eof: AtomicBool::new(false),
        };
        let inner_rc = Arc::new(inner);

        let input = Self {
            asset_file,
            inner: Arc::clone(&inner_rc),
            start: 0.0,
            looped: false,
            speed: 1.0,
        };

        let handle = AudioFileHandle::new(inner_rc);

        (input, handle)
    }

    // Playback starts at this time [s] (Beat Saber: AudioSource.time).
    pub fn with_start(mut self, start: f32) -> Self {
        self.start = start;
        self
    }

    // The file is played again from the start at its end (Beat Saber: AudioSource.loop).
    pub fn with_loop(mut self, looped: bool) -> Self {
        self.looped = looped;
        self
    }

    // Song speed modifiers: the song is played faster or slower with the same pitch.
    pub fn with_speed(mut self, speed: f32) -> Self {
        self.speed = speed;
        self
    }

    fn build(self, channels: u16, sample_rate: u32) -> AudioFileSource {
        let rx = Self::build_impl(self.asset_file, channels, sample_rate, self.start, self.looped, self.speed);
        AudioFileSource::new(self.inner, rx)
    }

    fn build_impl(asset_file: AssetFileBox, channels: u16, sample_rate: u32, start: f32, looped: bool, speed: f32) -> Receiver<f32> {
        let channels = channels as usize;
        let skip = Skip::new(start, channels, sample_rate);
        let stretch_opt = ((speed - 1.0).abs() > 1.0e-3).then(|| TimeStretch::new(channels, speed));

        // Setup circular buffer.

        let len = channels * sample_rate as usize * BUF_LEN as usize;
        let (tx, rx) = circbuf::circbuf::<f32>(len);

        // Start decoder thread: it opens the audio file (again at its end, if looped). At the
        // end, the decoded data should be converted to interleaved samples, since this is the
        // format expected by the audio engine. If the file can't be played, the thread ends and
        // the receiver reports EOF.

        thread::spawn(move || {
            let open = |asset_file: &AssetFileBox| {
                let read = match asset_file.read() { // TODO: Report error on UI
                    Ok(read) => read,
                    Err(_) => return None,
                };

                let src = ReadOnlySource::new(read);
                let mss = MediaSourceStream::new(Box::new(src), Default::default());
                let format = match symphonia::default::get_probe().probe(&Default::default(), mss, Default::default(), Default::default()) { // TODO: Report error on UI
                    Ok(format) => format,
                    Err(_) => return None,
                };

                let track = match format.default_track(TrackType::Audio) { // TODO: Report error on UI
                    Some(track) => track,
                    None => return None,
                };

                let codec_params = match track.codec_params.as_ref().and_then(|codec_params| codec_params.audio()) { // TODO: Report error on UI
                    Some(codec_params) => codec_params,
                    None => return None,
                };

                if codec_params.channels.as_ref().map(|channels| channels.count()) != Some(channels) { // TODO: Report error on UI
                    return None;
                }

                let decoder = match symphonia::default::get_codecs().make_audio_decoder(codec_params, &Default::default()) { // TODO: Report error on UI
                    Ok(decoder) => decoder,
                    Err(_) => return None,
                };

                let track_id = track.id;
                let decoder_sample_rate = match codec_params.sample_rate {
                    Some(decoder_sample_rate) => decoder_sample_rate,
                    None => return None,
                };

                Some((format, decoder, track_id, decoder_sample_rate))
            };

            let Some((format, decoder, track_id, decoder_sample_rate)) = open(&asset_file) else {
                return;
            };

            let mut cur = (format, decoder, track_id);

            // Determine, if we need rate conversion.

            let rate_conv_opt = if decoder_sample_rate != sample_rate {
                let rate_conv = Fft::<f32>::new(decoder_sample_rate as usize, sample_rate as usize, RATE_CONV_CHUNK, channels, FixedSync::Both).expect("Unable to create sample rate converter");
                Some(rate_conv)
            } else {
                None
            };

            let mut sink = Sink {
                tx,
                skip,
                stretch_opt,
                stretch_buf: Vec::new(),
            };

            let mut decoded_since_open = false;

            let mut do_decode = || {
                loop {
                    let packet_opt = match cur.0.next_packet() {
                        Ok(packet_opt) => packet_opt,
                        Err(err) => match err {
                            symphonia_Error::IoError(err) => {
                                if err.kind() == io::ErrorKind::UnexpectedEof {
                                    None
                                } else {
                                    None // TODO: Report error on UI
                                }
                            },
                            _ => {
                                None // TODO: Report error on UI
                            }
                        }
                    };

                    let Some(packet) = packet_opt else {
                        // End of the file: again from the start, if looped (not for files
                        // without any audio).

                        if looped && decoded_since_open && let Some((format, decoder, track_id, _)) = open(&asset_file) {
                            cur = (format, decoder, track_id);
                            decoded_since_open = false;
                            continue;
                        }

                        break None;
                    };

                    if packet.track_id != cur.2 {
                        continue;
                    }

                    let decoded = match cur.1.decode(&packet) { // TODO: Report error on UI
                        Ok(decoded) => decoded,
                        Err(_) => break None,
                    };

                    let decoded_len = decoded.frames();
                    if decoded_len == 0 {
                        continue;
                    }

                    decoded_since_open = true;

                    let mut buf = vec![0.0; decoded.samples_interleaved()];
                    decoded.copy_to_slice_interleaved(&mut buf);

                    break Some((buf, decoded_len));
                }
            };

            if let Some(mut rate_conv) = rate_conv_opt {
                // Rate conversion is needed.

                let in_max = rate_conv.input_frames_max();
                let out_max = rate_conv.output_frames_max();
                let mut in_buf = Self::create_rate_conv_buf(channels, in_max);
                let mut out_buf = Self::create_rate_conv_buf(channels, out_max);

                let mut decoded_buf_opt = None;
                let mut in_i = 0;
                let mut end = false;

                while !end { // Process entire input.
                    // Collect the required number of input frames for rate converter.

                    let in_next = rate_conv.input_frames_next();

                    loop {
                        let mut todo = in_next - in_i;
                        if todo == 0 {
                            break;
                        }

                        if decoded_buf_opt.is_none() {
                            match do_decode() {
                                Some((buf, len)) => {
                                    let decoded_buf = DecodedBuf {
                                        buf,
                                        i: 0,
                                        len,
                                    };

                                    decoded_buf_opt = Some(decoded_buf);
                                },
                                None => {
                                    // At EOF, fill remaining input with silence.

                                    let in_buf_sl = &mut in_buf[(in_i * channels)..];
                                    in_buf_sl.fill(0.0);

                                    in_i += todo;
                                    end = true;
                                    break;
                                },
                            }
                        }

                        // Copy from decoded_buf into in_buf: it is needed, since the decoder and the rate converter have
                        // different buffer sizes.

                        let decoded_buf = decoded_buf_opt.as_mut().unwrap();
                        todo = (decoded_buf.len - decoded_buf.i).min(todo);
                        assert!(todo > 0);

                        let decoded_buf_sl = &decoded_buf.buf[(decoded_buf.i * channels)..((decoded_buf.i + todo) * channels)];
                        let in_buf_sl = &mut in_buf[(in_i * channels)..((in_i + todo) * channels)];
                        in_buf_sl.copy_from_slice(decoded_buf_sl);

                        // Consume decode buffer.

                        decoded_buf.i += todo;
                        if decoded_buf.i == decoded_buf.len {
                            decoded_buf_opt = None;
                        }

                        in_i += todo;
                    }

                    assert!(in_i == in_next);

                    // Do rate conversion. We can't create adapters before the while loop, since:
                    // - in_buf: they don't support memcpy (see copy_from_slice above).
                    // - out_buf: not possible to obtain a reference to the internal buffer (see send below).

                    let in_adapter = Self::create_rate_conv_adapter(&mut in_buf, channels, in_max); // TODO: We don't need mutability for in_buf.
                    let mut out_adapter = Self::create_rate_conv_adapter(&mut out_buf, channels, out_max);
                    let (in_rd, out_wr) = rate_conv.process_into_buffer(&in_adapter, &mut out_adapter, None).expect("Unable to do rate conversion");

                    // Consume input buffer.

                    if (1..in_i).contains(&in_rd) {
                        in_buf.copy_within((in_rd * channels)..(in_i * channels), 0);
                    }

                    in_i -= in_rd;

                    // Send output.

                    let out = &out_buf[..(out_wr * channels)];
                    if !sink.send(out) {
                        break;
                    }
                }

                sink.finish();
            } else {
                // Rate conversion is not needed.

                while let Some((buf, _)) = do_decode() {
                    if !sink.send(&buf) {
                        break;
                    }
                }

                sink.finish();
            }
        });

        // Wait until the buffer is full.

        rx.wait_full();

        rx
    }

    fn create_rate_conv_buf(channels: usize, len: usize) -> Box<[f32]> {
        Box::from_iter(iter::repeat_n(0.0_f32, channels * len))
    }

    fn create_rate_conv_adapter(buf: &mut [f32], channels: usize, len: usize) -> InterleavedSlice<&mut [f32]> {
        InterleavedSlice::new_mut(buf, channels, len).expect("Unable to create adapter")
    }
}

// Output of the decoder thread: time stretch (song speed), start time, buffer.
struct Sink {
    tx: Sender<f32>,
    skip: Skip,
    stretch_opt: Option<TimeStretch>,
    stretch_buf: Vec<f32>,
}

impl Sink {
    // Returns false, when the output is done (buffer dropped).
    fn send(&mut self, buf: &[f32]) -> bool {
        let buf = match self.stretch_opt.as_mut() {
            Some(stretch) => {
                stretch.process(buf, &mut self.stretch_buf);
                if self.stretch_buf.is_empty() {
                    return true;
                }
                &self.stretch_buf[..]
            },
            None => buf,
        };

        let buf = self.skip.process(buf);
        buf.is_empty() || self.tx.send(buf)
    }

    // End of the input: the rest of the time stretch.
    fn finish(&mut self) {
        if let Some(mut stretch) = self.stretch_opt.take() {
            let mut out = Vec::new();
            stretch.flush(&mut out);
            if !out.is_empty() {
                self.send(&out);
            }
        }
    }
}

type InnerRc = Arc<Inner>;

struct Inner {
    state: Atomic<State>,
    at_eof: AtomicBool,
}

#[repr(C)]
#[derive(Clone, Copy, NoUninit)]
enum State {
    Paused,
    Playing,
    Drop,
}

struct DecodedBuf {
    buf: Vec<f32>,
    i: usize,
    len: usize,
}

impl AudioInput for AudioFile {
    type Source = AudioFileSource;

    fn build(self, channels: u16, sample_rate: u32) -> Self::Source {
        self.build(channels, sample_rate)
    }
}

pub struct AudioFileSource {
    inner: InnerRc,
    rx: Receiver<f32>,
}

impl AudioFileSource {
    fn new(inner: InnerRc, rx: Receiver<f32>) -> Self {
        Self {
            inner,
            rx,
        }
    }
}

impl AudioSource for AudioFileSource {
    fn get_samples(&mut self, buf: &mut [f32]) -> AudioSourceState {
        match self.inner.state.load(Ordering::Relaxed) {
            State::Paused => {
                AudioSourceState::Paused
            },
            State::Playing => {
                let len = self.rx.recv(buf); // TODO: It should never block.

                if len == 0 {
                    self.inner.at_eof.store(true, Ordering::Relaxed);
                    return AudioSourceState::Drop;
                } else if len < buf.len() { // TODO: Do this one in engine?
                    // At EOF, pad with silence.

                    buf[len..].fill(0.0);
                }

                AudioSourceState::Playing
            },
            State::Drop => {
                AudioSourceState::Drop
            },
        }
    }
}

pub struct AudioFileHandle {
    inner: InnerRc,
}

impl AudioFileHandle {
    fn new(inner: InnerRc) -> Self {
        Self {
            inner,
        }
    }

    pub fn at_eof(&self) -> bool {
        self.inner.at_eof.load(Ordering::Relaxed)
    }

    pub fn play(&self) {
        self.inner.state.store(State::Playing, Ordering::Relaxed);
    }

    #[expect(dead_code)] // TODO: remove dead_code once it is used
    pub fn pause(&self) {
        self.inner.state.store(State::Paused, Ordering::Relaxed);
    }
}

impl Drop for AudioFileHandle {
    fn drop(&mut self) {
        self.inner.state.store(State::Drop, Ordering::Relaxed);
    }
}
