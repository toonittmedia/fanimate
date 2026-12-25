//! Sound: playing audio layers in time with playback, and their waveforms
//! for the timeline.
//!
//! Sounds are decoded once and kept. While the timeline plays, an output
//! stream mixes every audible audio layer on the fly from the frame
//! playback started at, so a long scene needs no big buffer. A loop or a
//! jump moves the stream that is open: opening the device can take a second.
//! A missing sound device is not an error: playback goes on silently, and
//! the device is tried again at the next Play.
//!
//! While the playhead is scrubbed, a second stream stays open and plays a
//! short piece of the mix from each frame it lands on. Opening the device
//! for every frame would be too slow.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use fanimate_core::Document;
use fanimate_export::sound::{Decoded, decode};

/// One sound to mix: its samples, and when and how it is heard.
#[derive(Clone)]
struct Voice {
    sound: Arc<Decoded>,
    start_seconds: f64,
    heard: fanimate_export::sound::Voice,
}

/// The shortest piece a scrub plays: one frame at 24 fps is too short to
/// make out a syllable.
const GRAIN_SECONDS: f64 = 0.08;
/// Each end of a piece is faded over this long, so it does not click.
const FADE_SECONDS: f64 = 0.005;
/// The scrub stream is closed after this long without a scrub.
const SCRUB_IDLE: Duration = Duration::from_secs(3);

/// A jump further ahead than this moves the sound too.
const JUMP_SECONDS: f32 = 1.0;

/// Where a stream should play from, written by the UI thread and
/// read by the sound thread.
#[derive(Default)]
struct Cue {
    /// Seconds on the timeline, as bits.
    from: AtomicU64,
    /// Goes up with every new piece; 0 means none yet.
    number: AtomicU64,
}

impl Cue {
    fn play(&self, from: f64) {
        self.from.store(from.to_bits(), Ordering::Relaxed);
        self.number.fetch_add(1, Ordering::Release);
    }
}

/// What the sound thread keeps between buffers.
struct Grain {
    number: u64,
    from: f64,
    /// Samples of the piece played so far.
    done: u64,
    length: u64,
    fade: u64,
}

impl Grain {
    fn new(rate: f64, seconds: f64) -> Self {
        Self {
            number: 0,
            from: 0.0,
            done: u64::MAX,
            length: (rate * seconds).round().max(1.0) as u64,
            fade: (rate * FADE_SECONDS).round().max(1.0) as u64,
        }
    }

    /// The timeline time and loudness of the next sample, or silence.
    fn next(&mut self, cue: &Cue, rate: f64) -> Option<(f64, f32)> {
        let number = cue.number.load(Ordering::Acquire);
        if number != self.number {
            self.number = number;
            self.from = f64::from_bits(cue.from.load(Ordering::Relaxed));
            self.done = 0;
        }
        if self.done >= self.length {
            return None;
        }
        let edge = self.done.min(self.length - 1 - self.done);
        let gain = (edge as f32 / self.fade as f32).min(1.0);
        let at = self.from + self.done as f64 / rate;
        self.done += 1;
        Some((at, gain))
    }
}

struct Scrub {
    // held for its sound: dropping it closes the device
    _stream: Output,
    cue: Arc<Cue>,
    /// What the stream was built to play (see [`signature`]).
    built_for: Vec<(String, u64, u32, u64)>,
    used: Instant,
}

/// What would make a scrub stream stale: which sounds, where, how loud.
fn signature(voices: &[Voice]) -> Vec<(String, u64, u32, u64)> {
    voices
        .iter()
        .map(|v| {
            (
                v.heard.media.clone(),
                v.start_seconds.to_bits(),
                v.heard.volume.to_bits(),
                v.heard.offset.to_bits() ^ v.heard.length.to_bits(),
            )
        })
        .collect()
}

/// Per timeline frame, the lowest and highest sample.
pub type Peaks = Arc<Vec<(f32, f32)>>;

/// An open output stream: held for its sound, dropping it closes the device.
type Output = Box<dyn std::any::Any>;
type Opener = Box<dyn FnMut(Vec<Voice>, Source) -> Result<Output, String>>;

pub struct Audio {
    /// Opens a stream on the default device; tests put their own here.
    open: Opener,
    decoded: HashMap<String, Option<Arc<Decoded>>>,
    /// The sound of video layers, by fingerprint, read off the UI thread.
    clips: HashMap<String, Arc<Decoded>>,
    /// Loudest and quietest sample per timeline frame, by sound and frame
    /// rate, for waveforms.
    peaks: HashMap<(String, u32), Peaks>,
    /// The playback stream, and where it is told to play from.
    stream: Option<(Output, Arc<Cue>)>,
    was_playing: bool,
    scrub: Option<Scrub>,
    /// The frame playback was last seen at, to notice loops and jumps.
    last_frame: f32,
    failed: bool,
}

impl Default for Audio {
    fn default() -> Self {
        Self {
            open: Box::new(|voices, source| Ok(Box::new(play(voices, source)?))),
            decoded: HashMap::new(),
            clips: HashMap::new(),
            peaks: HashMap::new(),
            stream: None,
            was_playing: false,
            scrub: None,
            last_frame: 0.0,
            failed: false,
        }
    }
}

impl Audio {
    fn sound(&mut self, doc: &Document, name: &str) -> Option<Arc<Decoded>> {
        self.decoded
            .entry(name.to_owned())
            .or_insert_with(|| doc.media.get(name).and_then(|f| decode(&f.bytes)).map(Arc::new))
            .clone()
    }

    /// Take in a video's sound. Playback under way starts again with it.
    pub fn add_clip(&mut self, fingerprint: String, sound: Arc<Decoded>) {
        self.clips.insert(fingerprint, sound);
        self.stream = None;
        self.scrub = None;
    }

    /// Let go of the sound of videos not in `keep`.
    pub fn keep_clips(&mut self, keep: &std::collections::HashSet<String>) {
        if !self.clips.is_empty() {
            self.clips.retain(|f, _| keep.contains(f));
            self.peaks
                .retain(|(name, _), _| name.starts_with("media/") || keep.contains(name));
        }
    }

    /// The audible audio and video layers of `doc`.
    fn voices(&mut self, doc: &Document) -> Vec<Voice> {
        let fps = doc.fps.max(1.0) as f64;
        fanimate_export::sound::audible(doc)
            .into_iter()
            .filter_map(|v| {
                Some(Voice {
                    sound: if v.video {
                        self.clips.get(&v.media)?.clone()
                    } else {
                        self.sound(doc, &v.media)?
                    },
                    start_seconds: v.start as f64 / fps,
                    heard: v,
                })
            })
            .collect()
    }

    /// Each frame: start, restart or stop the sound to follow playback.
    /// `scrubbing` says the person is moving the playhead by hand, so each
    /// new frame is heard for a moment.
    pub fn follow(&mut self, doc: &Document, playing: bool, scrubbing: bool, frame: f32) {
        let fps = doc.fps.max(1.0);
        let jumped = frame < self.last_frame || frame - self.last_frame > fps * JUMP_SECONDS;
        let moved = frame.floor() != self.last_frame.floor();
        self.last_frame = frame;
        // a device that was busy or gone gets another chance
        if playing && !self.was_playing {
            self.failed = false;
        }
        self.was_playing = playing;
        if !playing {
            self.stream = None;
            if scrubbing && moved {
                self.scrub_to(doc, frame);
            } else if self.scrub.as_ref().is_some_and(|s| s.used.elapsed() > SCRUB_IDLE) {
                self.scrub = None;
            }
            return;
        }
        self.scrub = None;
        let from = f64::from(frame) / f64::from(fps);
        if let Some((_, cue)) = &self.stream {
            if jumped {
                cue.play(from);
            }
            return;
        }
        if self.failed {
            return;
        }
        let voices = self.voices(doc);
        if voices.is_empty() {
            return;
        }
        let cue = Arc::new(Cue::default());
        cue.play(from);
        match (self.open)(voices, Source::From(cue.clone())) {
            Ok(stream) => self.stream = Some((stream, cue)),
            Err(e) => {
                // no device or no permission: keep animating, silently
                log::warn!("sound could not play: {e}");
                self.failed = true;
            }
        }
    }

    /// Play a moment of the mix from `frame`.
    fn scrub_to(&mut self, doc: &Document, frame: f32) {
        let voices = self.voices(doc);
        if voices.is_empty() || self.failed {
            self.scrub = None;
            return;
        }
        let fps = f64::from(doc.fps.max(1.0));
        let from = f64::from(frame.floor()) / fps;
        let built_for = signature(&voices);
        if self.scrub.as_ref().is_none_or(|s| s.built_for != built_for) {
            self.scrub = None;
            let cue = Arc::new(Cue::default());
            let seconds = GRAIN_SECONDS.max(1.0 / fps);
            match (self.open)(voices, Source::Scrub(cue.clone(), seconds)) {
                Ok(stream) => {
                    self.scrub = Some(Scrub {
                        _stream: stream,
                        cue,
                        built_for,
                        used: Instant::now(),
                    });
                }
                Err(e) => {
                    log::warn!("sound could not play: {e}");
                    self.failed = true;
                }
            }
        }
        if let Some(scrub) = &mut self.scrub {
            scrub.cue.play(from);
            scrub.used = Instant::now();
        }
    }

    /// The waveform of sound `name` at `fps`: per timeline frame, the
    /// lowest and highest sample.
    pub fn peaks(&mut self, doc: &Document, name: &str) -> Option<Peaks> {
        let fps = doc.fps.max(1.0);
        let key = (name.to_owned(), fps.to_bits());
        if let Some(p) = self.peaks.get(&key) {
            return Some(p.clone());
        }
        let sound = match self.clips.get(name) {
            Some(clip) => clip.clone(),
            None if name.starts_with("media/") => self.sound(doc, name)?,
            None => return None,
        };
        let per_frame = (sound.rate as f32 / fps).max(1.0) as usize;
        let c = sound.channels.max(1) as usize;
        let peaks: Vec<(f32, f32)> = sound
            .samples
            .chunks(per_frame * c)
            .map(|chunk| {
                chunk
                    .iter()
                    .fold((0.0f32, 0.0f32), |(lo, hi), s| (lo.min(*s), hi.max(*s)))
            })
            .collect();
        let peaks = Arc::new(peaks);
        self.peaks.insert(key, peaks.clone());
        Some(peaks)
    }
}

/// What a stream plays.
enum Source {
    /// Straight on from wherever the cue last said.
    From(Arc<Cue>),
    /// Pieces of this many seconds, from wherever the cue says.
    Scrub(Arc<Cue>, f64),
}

/// Start a stream of `voices` on the default device.
fn play(voices: Vec<Voice>, source: Source) -> Result<cpal::Stream, String> {
    let host = cpal::default_host();
    let device = host.default_output_device().ok_or("no sound output device")?;
    let config = device.default_output_config().map_err(|e| e.to_string())?;
    let format = config.sample_format();
    let config: cpal::StreamConfig = config.into();
    let stream = match format {
        cpal::SampleFormat::F32 => build::<f32>(&device, &config, voices, source),
        cpal::SampleFormat::I16 => build::<i16>(&device, &config, voices, source),
        cpal::SampleFormat::U16 => build::<u16>(&device, &config, voices, source),
        cpal::SampleFormat::I32 => build::<i32>(&device, &config, voices, source),
        other => return Err(format!("sound output format {other} is not supported")),
    }?;
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    voices: Vec<Voice>,
    source: Source,
) -> Result<cpal::Stream, String>
where
    T: cpal::SizedSample + cpal::FromSample<f32>,
{
    let rate = config.sample_rate as f64;
    let channels = config.channels.max(1) as usize;
    let mut grain = match &source {
        Source::Scrub(_, seconds) => Grain::new(rate, *seconds),
        // never ends: a new cue starts it again from there
        Source::From(_) => Grain::new(rate, f64::INFINITY),
    };
    device
        .build_output_stream(
            *config,
            move |out: &mut [T], _: &cpal::OutputCallbackInfo| {
                for frame in out.chunks_mut(channels) {
                    let next = match &source {
                        Source::From(cue) => grain.next(cue, rate).map(|(t, _)| (t, 1.0)),
                        Source::Scrub(cue, _) => grain.next(cue, rate),
                    };
                    let (mut l, mut r) = (0.0f32, 0.0f32);
                    if let Some((t, gain)) = next {
                        for v in &voices {
                            let (a, b) = v.heard.at(&v.sound, t - v.start_seconds);
                            l += a * v.heard.volume * gain;
                            r += b * v.heard.volume * gain;
                        }
                    }
                    for (i, s) in frame.iter_mut().enumerate() {
                        let x = if i % 2 == 0 { l } else { r };
                        *s = T::from_sample(x.clamp(-1.0, 1.0));
                    }
                }
            },
            |e| log::warn!("sound output: {e}"),
            None,
        )
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::rc::Rc;

    use super::*;

    fn wav(channels: u16, samples: &[i16]) -> Vec<u8> {
        let spec = hound::WavSpec {
            channels,
            sample_rate: 100,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut bytes = Vec::new();
        {
            let mut w = hound::WavWriter::new(std::io::Cursor::new(&mut bytes), spec).unwrap();
            for s in samples {
                w.write_sample(*s).unwrap();
            }
            w.finalize().unwrap();
        }
        bytes
    }

    #[test]
    fn a_scrub_plays_one_faded_piece_from_where_it_was_cued() {
        let (cue, rate) = (Cue::default(), 1000.0);
        let mut grain = Grain::new(rate, 0.05);
        assert!(grain.next(&cue, rate).is_none(), "nothing before the first cue");
        cue.play(2.0);
        let piece: Vec<(f64, f32)> = std::iter::from_fn(|| grain.next(&cue, rate)).collect();
        assert_eq!(piece.len(), 50);
        assert_eq!(piece[0], (2.0, 0.0));
        assert_eq!(piece[25].1, 1.0);
        assert_eq!(piece[49].1, 0.0);
        // the same frame cued again plays again, and a new cue cuts in
        cue.play(2.0);
        assert!(grain.next(&cue, rate).is_some());
        cue.play(3.0);
        assert_eq!(grain.next(&cue, rate).map(|(t, _)| t), Some(3.0));
    }

    /// An `Audio` on a device that only counts what is opened, and fails
    /// while told to.
    fn counted() -> (Audio, Rc<Cell<usize>>, Rc<Cell<bool>>) {
        let (opened, broken) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(false)));
        let (count, fail) = (opened.clone(), broken.clone());
        let audio = Audio {
            open: Box::new(move |_, _| {
                count.set(count.get() + 1);
                if fail.get() {
                    return Err("the device is busy".into());
                }
                Ok(Box::new(()))
            }),
            ..Audio::default()
        };
        (audio, opened, broken)
    }

    fn with_sound() -> Document {
        let mut doc = Document::new("t", 10.0, 10.0, 10.0);
        let bytes = wav(1, &[0, 16384, 0, -16384]);
        doc.media
            .insert("media/s.wav".into(), Arc::new(fanimate_core::MediaFile { bytes }));
        let kind = fanimate_core::LayerKind::Audio(fanimate_core::Audio {
            media: "media/s.wav".into(),
            start: 1,
            volume: 1.0,
        });
        let layer = doc.new_layer("s", kind);
        doc.layers.push(layer);
        doc
    }

    #[test]
    fn looping_keeps_the_same_stream() {
        let (mut audio, opened, _) = counted();
        let doc = with_sound();
        for frame in [1.0, 2.0, 3.0, 1.0, 2.0, 1.0] {
            audio.follow(&doc, true, false, frame);
        }
        assert_eq!(opened.get(), 1);
    }

    #[test]
    fn a_device_that_failed_is_tried_again_at_the_next_play() {
        let (mut audio, opened, broken) = counted();
        let doc = with_sound();
        broken.set(true);
        audio.follow(&doc, true, false, 1.0);
        audio.follow(&doc, true, false, 2.0);
        assert_eq!(opened.get(), 1, "not on every frame");
        broken.set(false);
        audio.follow(&doc, false, false, 2.0);
        audio.follow(&doc, true, false, 2.0);
        assert_eq!(opened.get(), 2);
        assert!(audio.stream.is_some());
    }

    #[test]
    fn an_endless_piece_runs_on_until_it_is_cued_again() {
        let (cue, rate) = (Cue::default(), 1000.0);
        let mut grain = Grain::new(rate, f64::INFINITY);
        cue.play(4.0);
        let last = (0..100_000).filter_map(|_| grain.next(&cue, rate)).last();
        assert_eq!(last.map(|(t, _)| t), Some(4.0 + 99.999));
        cue.play(0.5);
        assert_eq!(grain.next(&cue, rate).map(|(t, _)| t), Some(0.5));
    }

    #[test]
    fn waveform_peaks_per_frame() {
        let mut doc = Document::new("t", 10.0, 10.0, 50.0);
        let bytes = wav(1, &[0, 16384, 0, -16384]);
        doc.media
            .insert("media/s.wav".into(), Arc::new(fanimate_core::MediaFile { bytes }));
        let mut audio = Audio::default();
        let p = audio.peaks(&doc, "media/s.wav").unwrap();
        // 100 samples a second at 50 fps: two samples a frame
        assert_eq!(p.len(), 2);
        assert!(p[0].1 > 0.4 && p[1].0 < -0.4);
        assert!(audio.peaks(&doc, "media/missing.wav").is_none());
    }
}
