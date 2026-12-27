//! Sound and lip sync: WAV audio layers, switch layers, and turning a
//! line of dialogue into mouth shapes.
//!
//! Lip sync uses Rhubarb Lip Sync's mouth shapes. The app runs Rhubarb on
//! the sound; this module reads its result and keys a switch layer whose
//! children are the mouths, named after Rhubarb's letters (A to H, X) or
//! the Preston Blair names many mouth sets use (MBP, etc, E, AI, O, U, FV,
//! L, rest).

use std::sync::Arc;

use fanimate_core::{Audio, Frame, Interpolation, Key, Layer, LayerId, LayerKind, MediaFile};
use serde::Deserialize;

use super::{Editor, StatusKind, labelled};

/// A sound file's length and layout.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SoundInfo {
    pub seconds: f32,
    pub channels: u16,
    pub sample_rate: u32,
}

/// Read a WAV file's header. Errors are for showing the user.
pub fn sound_info(bytes: &[u8]) -> Result<SoundInfo, String> {
    let reader = hound::WavReader::new(std::io::Cursor::new(bytes))
        .map_err(|e| format!("not a WAV file Fanimate can read: {e}"))?;
    let spec = reader.spec();
    if spec.channels == 0 || spec.sample_rate == 0 {
        return Err("the WAV file has no sound in it".into());
    }
    let frames = reader.duration();
    Ok(SoundInfo {
        seconds: frames as f32 / spec.sample_rate as f32,
        channels: spec.channels,
        sample_rate: spec.sample_rate,
    })
}

/// The most sound a file may hold once decoded: ten minutes of stereo at
/// 48 kHz. A bigger one would only fill the project with data nobody plays.
const MAX_SAMPLES: usize = 48_000 * 2 * 600;

/// The sound files Fanimate reads, by extension. WAV is kept as it is;
/// the others are turned into WAV on import, so playback, scrubbing and
/// the export mixer only ever deal with one format, and a project does not
/// depend on a decoder being there to be played.
pub const SOUND_EXTENSIONS: [&str; 6] = ["wav", "mp3", "ogg", "flac", "m4a", "aac"];

/// A layer's sound as lip sync should hear it: 16-bit WAV holding only what
/// the layer plays, so the cues count from the layer's first frame.
pub fn lip_sync_wav(bytes: &[u8], trim_in: f32, trim_out: Option<f32>) -> Result<Vec<u8>, String> {
    let wav = sound_to_wav(bytes, "wav")?;
    if trim_in <= 0.0 && trim_out.is_none() {
        return Ok(wav);
    }
    let unreadable = |e: hound::Error| format!("the sound could not be cut: {e}");
    let mut reader = hound::WavReader::new(std::io::Cursor::new(&wav)).map_err(unreadable)?;
    let spec = reader.spec();
    let at = |seconds: f32| (f64::from(seconds.max(0.0)) * f64::from(spec.sample_rate)) as u32;
    let first = at(trim_in).min(reader.duration());
    let end = trim_out.map_or(reader.duration(), at).min(reader.duration());
    if end <= first {
        return Err("the layer plays none of this sound".into());
    }
    reader
        .seek(first)
        .map_err(|e| format!("the sound could not be cut: {e}"))?;
    let mut out = std::io::Cursor::new(Vec::new());
    let mut writer = hound::WavWriter::new(&mut out, spec).map_err(unreadable)?;
    for sample in reader
        .samples::<i16>()
        .take((end - first) as usize * usize::from(spec.channels))
    {
        writer
            .write_sample(sample.map_err(unreadable)?)
            .map_err(unreadable)?;
    }
    writer.finalize().map_err(unreadable)?;
    Ok(out.into_inner())
}

/// Decode an MP3, Ogg Vorbis, FLAC or AAC (M4A) file into a 16-bit WAV file
/// with the same sample rate and (up to two) channels. More than two channels
/// are mixed down to one. `ext` (without the dot) helps tell the formats
/// apart. Never panics on a damaged file: it is an error to show, or the
/// sound up to where the damage starts.
pub fn sound_to_wav(bytes: &[u8], ext: &str) -> Result<Vec<u8>, String> {
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
    use symphonia::core::errors::Error;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    let unreadable = || "this is not a sound file Fanimate can read (WAV, MP3, Ogg, FLAC or AAC)".to_owned();
    let stream = MediaSourceStream::new(Box::new(std::io::Cursor::new(bytes.to_vec())), Default::default());
    let mut hint = Hint::new();
    hint.with_extension(ext);
    let probed = symphonia::default::get_probe()
        .format(
            &hint,
            stream,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|_| unreadable())?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or("there is no sound in this file")?;
    let id = track.id;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|_| unreadable())?;

    let (mut samples, mut rate, mut channels) = (Vec::<i16>::new(), 0u32, 0usize);
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            // the end of the file, or damage we cannot read past: keep what there is
            Err(Error::IoError(_) | Error::ResetRequired | Error::DecodeError(_)) => break,
            Err(_) => break,
        };
        if packet.track_id() != id {
            continue;
        }
        match decoder.decode(&packet) {
            Ok(decoded) => {
                let spec = *decoded.spec();
                if rate == 0 {
                    (rate, channels) = (spec.rate, spec.channels.count());
                } else if (rate, channels) != (spec.rate, spec.channels.count()) {
                    // a change of layout part way through is not one sound
                    break;
                }
                let mut buffer = SampleBuffer::<i16>::new(decoded.capacity() as u64, spec);
                buffer.copy_interleaved_ref(decoded);
                samples.extend_from_slice(buffer.samples());
                if samples.len() > MAX_SAMPLES {
                    return Err(
                        "this sound is longer than ten minutes; Fanimate keeps shorter sounds".into(),
                    );
                }
            }
            // a bad packet is a click, not the end of the sound
            Err(Error::DecodeError(_)) => continue,
            Err(_) => break,
        }
    }
    if samples.is_empty() || rate == 0 || channels == 0 {
        return Err("there is no sound in this file".into());
    }
    // a damaged header can claim any rate; the WAV writer needs a believable one
    if !(1_000..=768_000).contains(&rate) {
        return Err(format!("the sample rate {rate} Hz is not one Fanimate can use"));
    }
    let out_channels = if channels <= 2 { channels } else { 1 };
    if channels > 2 {
        samples = samples
            .chunks_exact(channels)
            .map(|frame| (frame.iter().map(|s| i32::from(*s)).sum::<i32>() / channels as i32) as i16)
            .collect();
    }
    let spec = hound::WavSpec {
        channels: out_channels as u16,
        sample_rate: rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut out = std::io::Cursor::new(Vec::new());
    {
        let mut writer = hound::WavWriter::new(&mut out, spec).map_err(|e| e.to_string())?;
        for s in &samples {
            writer.write_sample(*s).map_err(|e| e.to_string())?;
        }
        writer.finalize().map_err(|e| e.to_string())?;
    }
    Ok(out.into_inner())
}

/// One mouth shape from Rhubarb, starting `start` seconds into the sound.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct MouthCue {
    pub start: f32,
    pub value: String,
}

#[derive(Deserialize)]
struct RhubarbOutput {
    #[serde(rename = "mouthCues")]
    mouth_cues: Vec<MouthCue>,
}

/// Read Rhubarb Lip Sync's JSON output (`rhubarb -f json`).
pub fn parse_rhubarb(json: &str) -> Result<Vec<MouthCue>, String> {
    serde_json::from_str::<RhubarbOutput>(json)
        .map(|o| o.mouth_cues)
        .map_err(|e| format!("Rhubarb's result could not be read: {e}"))
}

/// One of the nine mouth shapes lip sync uses.
pub struct MouthShape {
    /// Rhubarb's letter, the usual layer name.
    pub letter: &'static str,
    /// The sounds it stands for.
    pub sounds: &'static str,
    /// What the drawing shows.
    pub looks: &'static str,
    /// Other layer names that mean this shape.
    pub aliases: &'static [&'static str],
    /// The shape that stands in when this one has no drawing. Only the three
    /// optional shapes have one.
    pub stand_in: Option<&'static str>,
}

/// Every mouth shape, A to H and the closed rest X.
pub const MOUTH_SHAPES: [MouthShape; 9] = [
    MouthShape {
        letter: "A",
        sounds: "M, B, P",
        looks: "Lips closed and pressed together",
        aliases: &["MBP"],
        stand_in: None,
    },
    MouthShape {
        letter: "B",
        sounds: "Most consonants, EE",
        looks: "Slightly open, teeth nearly together",
        aliases: &["etc"],
        stand_in: None,
    },
    MouthShape {
        letter: "C",
        sounds: "EH, AE",
        looks: "Open, teeth apart, tongue resting",
        aliases: &["E"],
        stand_in: None,
    },
    MouthShape {
        letter: "D",
        sounds: "AH, I",
        looks: "Wide open, jaw dropped",
        aliases: &["AI"],
        stand_in: None,
    },
    MouthShape {
        letter: "E",
        sounds: "OH, ER",
        looks: "Rounded and open",
        aliases: &["O"],
        stand_in: None,
    },
    MouthShape {
        letter: "F",
        sounds: "OO, W",
        looks: "Small, puckered lips",
        aliases: &["U", "WQ"],
        stand_in: None,
    },
    MouthShape {
        letter: "G",
        sounds: "F, V",
        looks: "Top teeth on the lower lip",
        aliases: &["FV"],
        stand_in: Some("A"),
    },
    MouthShape {
        letter: "H",
        sounds: "L",
        looks: "Open, tongue raised behind the top teeth",
        aliases: &["L"],
        stand_in: Some("C"),
    },
    MouthShape {
        letter: "X",
        sounds: "Silence",
        looks: "Relaxed and closed",
        aliases: &["rest"],
        stand_in: Some("A"),
    },
];

/// The names of the mouth sets that can be inserted, by index.
pub const MOUTH_SET_NAMES: [&str; 11] = [
    "Ink brush",
    "Pencil",
    "Full lips",
    "Rubber hose",
    "Side view",
    "Cut paper",
    "Ink brush, three-quarter",
    "Pencil, three-quarter",
    "Full lips, three-quarter",
    "Rubber hose, three-quarter",
    "Cut paper, three-quarter",
];

/// Which child layer is drawn for each of [`MOUTH_SHAPES`], by name.
pub type MouthMap = [Option<String>; 9];

/// Guess the drawing for each shape from the layers' names. An exact name
/// wins over one with extra words, such as "Mouth A" or "mbp_closed".
pub fn match_mouths(children: &[Layer]) -> MouthMap {
    let words = |name: &str| -> Vec<String> {
        name.split(|c: char| !c.is_ascii_alphanumeric())
            .filter(|w| !w.is_empty() && !w.eq_ignore_ascii_case("mouth") && !w.eq_ignore_ascii_case("shape"))
            .map(str::to_ascii_lowercase)
            .collect()
    };
    std::array::from_fn(|i| {
        let shape = &MOUTH_SHAPES[i];
        let names = || std::iter::once(shape.letter).chain(shape.aliases.iter().copied());
        let exact = names().find_map(|n| children.iter().find(|c| c.name.eq_ignore_ascii_case(n)));
        let loose = || {
            // the letter anywhere in the name; "e" also means C in some sets,
            // so a lone letter is only trusted as the shape's own
            children.iter().find(|c| {
                let words = words(&c.name);
                words.iter().any(|w| w.eq_ignore_ascii_case(shape.letter))
            })
        };
        exact.or_else(loose).map(|c| c.name.clone())
    })
}

/// The switch keys for mouth cues of a sound that starts on frame `start`,
/// and how many cues had no matching child. Two cues on one frame: the later
/// wins.
pub(crate) fn mouth_keys(
    map: &MouthMap,
    cues: &[MouthCue],
    start: Frame,
    fps: f32,
) -> (Vec<Key<String>>, usize) {
    let mut keys: Vec<Key<String>> = Vec::new();
    let mut unmatched = 0;
    for cue in cues {
        let at = |letter: &str| {
            MOUTH_SHAPES
                .iter()
                .position(|s| s.letter.eq_ignore_ascii_case(letter))
        };
        let child = at(&cue.value).and_then(|i| {
            let stand_in = || {
                MOUTH_SHAPES[i]
                    .stand_in
                    .and_then(at)
                    .and_then(|j| map[j].as_ref())
            };
            map[i].as_ref().or_else(stand_in)
        });
        let Some(child) = child else {
            unmatched += 1;
            continue;
        };
        let frame = start + (cue.start * fps).round() as Frame;
        if frame < 0 {
            continue;
        }
        let key = Key {
            frame,
            value: child.clone(),
            interp: Interpolation::Step,
        };
        match keys.last_mut() {
            Some(last) if last.frame == frame => *last = key,
            _ => keys.push(key),
        }
    }
    (keys, unmatched)
}

impl Editor {
    /// Import a sound file as an audio layer starting on the current frame:
    /// a WAV as it is, an MP3, Ogg, FLAC or AAC file turned into WAV first
    /// (see [`sound_to_wav`]). One undo step.
    pub fn import_audio(&mut self, name: &str, bytes: Vec<u8>) -> Result<LayerId, String> {
        let ext = std::path::Path::new(name)
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let bytes = if ext == "wav" || bytes.starts_with(b"RIFF") {
            bytes
        } else {
            sound_to_wav(&bytes, &ext)?
        };
        let info = sound_info(&bytes)?;
        self.checkpoint("Import sound");
        let media = MediaFile::name_for(&bytes, "wav");
        self.doc
            .media
            .entry(media.clone())
            .or_insert_with(|| Arc::new(MediaFile { bytes }));
        let mut audio = Audio::new(media);
        audio.start = self.current_frame();
        let layer = labelled(
            self.doc
                .new_layer(super::import::stem(name), LayerKind::Audio(audio)),
        );
        let id = layer.id;
        self.place_imported(layer);
        self.set_status(
            StatusKind::Success,
            format!(
                "Imported {} ({:.1} seconds)",
                super::import::file_name(name),
                info.seconds
            ),
        );
        Ok(id)
    }

    /// Set audio layer `id`'s start frame and volume (0 is silent, 1 as
    /// recorded, up to 2). The caller checkpoints, once per gesture.
    pub fn set_audio(&mut self, id: LayerId, start: Frame, volume: f32) {
        if let Some(LayerKind::Audio(a)) = self.doc.find_mut(id).map(|l| &mut l.kind) {
            a.start = start;
            a.volume = if volume.is_finite() {
                volume.clamp(0.0, 2.0)
            } else {
                1.0
            };
            self.dirty = true;
        }
    }

    /// Set where sound layer `id` starts and which seconds of the recording it
    /// plays (`to` unset: to the end). The caller checkpoints, once per gesture.
    pub fn trim_audio(&mut self, id: LayerId, start: Frame, from: f32, to: Option<f32>) -> bool {
        let shortest = 1.0 / self.doc.fps.max(1.0);
        let Some(LayerKind::Audio(a)) = self.doc.find_mut(id).map(|l| &mut l.kind) else {
            return false;
        };
        a.start = start;
        a.trim_in = if from.is_finite() { from.max(0.0) } else { 0.0 };
        a.trim_out = to.filter(|t| t.is_finite()).map(|t| t.max(a.trim_in + shortest));
        self.dirty = true;
        true
    }

    /// The layers the canvas should show inside their switch layers: each selected layer and
    /// everything it is inside, so a switch holding a selected layer (or one inside a selected
    /// child) shows that child instead of its keyed one. A selected switch layer is in the list
    /// too, but only its children matter, so it still shows what its keys say.
    pub fn switch_peek(&self) -> Vec<LayerId> {
        let mut path = Vec::new();
        for id in &self.selection {
            let mut current = Some(*id);
            while let Some(c) = current {
                if !path.contains(&c) {
                    path.push(c);
                }
                current = self.doc.locate(c).and_then(|(p, _)| p);
            }
        }
        path
    }

    /// Insert a switch layer holding one of the drawn mouth sets, its nine
    /// drawings already named for lip sync, in the middle of the page. One
    /// undo step.
    pub fn add_mouth_set(&mut self, index: usize) -> Option<LayerId> {
        use crate::templates::art;
        let set = art::SETS.get(index)?;
        if self.editing_blocked() {
            return None;
        }
        self.checkpoint("Add mouth set");
        // the drawings are about 110 units wide; an eighth of the page suits a face
        let scale = (self.doc.width / 8.0 / 110.0).max(0.05);
        let centre = self.doc.size() / 2.0;
        let mut layer = art::vector_mouths(&mut self.doc, set, centre, scale, None);
        layer.name = format!("Mouth ({})", set.name);
        let id = layer.id;
        self.place_imported(layer);
        self.set_status(StatusKind::Success, format!("Added the {} mouth set", set.name));
        Some(id)
    }

    /// The selected switch layer.
    pub fn switch_layer(&self) -> Option<LayerId> {
        let id = self.primary()?;
        matches!(self.doc.find(id)?.kind, LayerKind::Switch { .. }).then_some(id)
    }

    /// Show child `index` of the selected switch layer from the current
    /// frame on: a key naming it.
    pub(super) fn set_switch(&mut self, index: usize) -> bool {
        let Some(id) = self.switch_layer() else {
            return false;
        };
        let Some(name) = self
            .doc
            .find(id)
            .and_then(|l| l.kind.children())
            .and_then(|c| c.get(index))
            .map(|c| c.name.clone())
        else {
            return false;
        };
        let frame = self.current_frame();
        self.checkpoint("Switch layer");
        if let Some(LayerKind::Switch { switch, .. }) = self.doc.find_mut(id).map(|l| &mut l.kind) {
            let key = Key {
                frame,
                value: name,
                interp: Interpolation::Step,
            };
            match switch.binary_search_by_key(&frame, |k| k.frame) {
                Ok(i) => switch[i] = key,
                Err(i) => switch.insert(i, key),
            }
        }
        true
    }

    /// Key switch layer `id` from mouth cues of a sound starting on frame
    /// `start`, replacing its keys over the sound's span. Returns how many
    /// cues had no matching child layer. One undo step.
    pub fn apply_lip_sync(&mut self, id: LayerId, cues: &[MouthCue], start: Frame) -> Result<usize, String> {
        let map = self.mouth_map(id)?;
        self.apply_lip_sync_with(id, &map, cues, start)
    }

    /// The drawings switch layer `id` has for each mouth shape, by name.
    pub fn mouth_map(&self, id: LayerId) -> Result<MouthMap, String> {
        match self.doc.find(id).map(|l| &l.kind) {
            Some(LayerKind::Switch { children, .. }) => Ok(match_mouths(children)),
            Some(_) => Err("lip sync needs a switch layer with a mouth shape in each child".into()),
            None => Err("the switch layer is gone".into()),
        }
    }

    /// [`apply_lip_sync`](Self::apply_lip_sync) with the drawing for each
    /// shape chosen by hand.
    pub fn apply_lip_sync_with(
        &mut self,
        id: LayerId,
        map: &MouthMap,
        cues: &[MouthCue],
        start: Frame,
    ) -> Result<usize, String> {
        let Some(layer) = self.doc.find(id) else {
            return Err("the switch layer is gone".into());
        };
        if !matches!(layer.kind, LayerKind::Switch { .. }) {
            return Err("lip sync needs a switch layer with a mouth shape in each child".into());
        }
        let (keys, unmatched) = mouth_keys(map, cues, start, self.doc.fps);
        if keys.is_empty() {
            return Err(
                "no mouth shape matched a layer: name the switch layer's children A to H and X, or MBP, etc, E, AI, O, U, FV, L and rest"
                    .into(),
            );
        }
        let (first, last) = (keys[0].frame, keys[keys.len() - 1].frame);
        self.checkpoint("Lip sync");
        if let Some(LayerKind::Switch { switch, .. }) = self.doc.find_mut(id).map(|l| &mut l.kind) {
            switch.retain(|k| k.frame < first || k.frame > last);
            switch.extend(keys);
            switch.sort_by_key(|k| k.frame);
        }
        Ok(unmatched)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lip_sync_hears_only_what_the_layer_plays() {
        let seconds = |b: &[u8]| sound_info(b).unwrap().seconds;
        let whole = lip_sync_wav(&wav(1.0), 0.0, None).unwrap();
        assert!((seconds(&whole) - 1.0).abs() < 1e-3);
        let cut = lip_sync_wav(&wav(1.0), 0.25, Some(0.75)).unwrap();
        assert!((seconds(&cut) - 0.5).abs() < 1e-3);
        assert!(lip_sync_wav(&wav(1.0), 2.0, None).is_err());
    }

    #[test]
    fn an_added_mouth_set_is_ready_to_lip_sync() {
        let mut ed = Editor::new(fanimate_core::Document::new("m", 1280.0, 720.0, 24.0));
        let id = ed.add_mouth_set(2).unwrap();
        assert!(ed.mouth_map(id).unwrap().iter().all(Option::is_some));
        assert_eq!(ed.switch_layer(), Some(id));
        assert!(fanimate_fnm::validate(&ed.doc).is_clean());
        ed.undo();
        assert!(ed.doc.layers.is_empty());
        assert!(ed.add_mouth_set(99).is_none());
    }

    #[test]
    fn mouth_layers_are_found_by_names_with_extra_words() {
        let mut doc = fanimate_core::Document::new("m", 10.0, 10.0, 24.0);
        let children: Vec<Layer> = ["Mouth A", "b_shape", "MBP", "smile"]
            .iter()
            .map(|n| doc.new_layer(*n, LayerKind::Vector { shapes: Vec::new() }))
            .collect();
        let map = match_mouths(&children);
        assert_eq!(map[0].as_deref(), Some("MBP"), "an exact name wins");
        assert_eq!(map[1].as_deref(), Some("b_shape"));
        assert_eq!(map[3], None);
        let cue = |value: &str| MouthCue {
            start: 0.0,
            value: value.into(),
        };
        let (keys, unmatched) = mouth_keys(&map, &[cue("X")], 1, 24.0);
        assert_eq!(
            (keys[0].value.as_str(), unmatched),
            ("MBP", 0),
            "rest falls back to A"
        );
    }
    use crate::Action;

    pub(crate) fn wav(seconds: f32) -> Vec<u8> {
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 8000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut bytes = Vec::new();
        {
            let mut w = hound::WavWriter::new(std::io::Cursor::new(&mut bytes), spec).unwrap();
            for i in 0..(8000.0 * seconds) as i32 {
                w.write_sample(((i as f32 * 0.05).sin() * 8000.0) as i16).unwrap();
            }
            w.finalize().unwrap();
        }
        bytes
    }

    fn stereo_wav(frames: usize, rate: u32) -> Vec<u8> {
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut bytes = Vec::new();
        {
            let mut w = hound::WavWriter::new(std::io::Cursor::new(&mut bytes), spec).unwrap();
            for i in 0..frames as i32 {
                w.write_sample((i % 1000) as i16).unwrap();
                w.write_sample(-((i % 1000) as i16)).unwrap();
            }
            w.finalize().unwrap();
        }
        bytes
    }

    #[test]
    fn a_decoded_sound_keeps_its_rate_channels_and_length() {
        // WAV goes through the same decoder as MP3, Ogg, FLAC and AAC
        let src = stereo_wav(4410, 44_100);
        let out = sound_to_wav(&src, "wav").expect("a wav decodes");
        let info = sound_info(&out).unwrap();
        assert_eq!((info.channels, info.sample_rate), (2, 44_100));
        assert!((info.seconds - 0.1).abs() < 0.002, "{}", info.seconds);
        let samples: Vec<i16> = hound::WavReader::new(std::io::Cursor::new(&out))
            .unwrap()
            .samples::<i16>()
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            &samples[..6],
            &[0, 0, 1, -1, 2, -2],
            "the samples are the ones in the file"
        );
    }

    #[test]
    fn what_is_not_a_sound_is_an_error_and_never_a_panic() {
        for junk in [
            &b""[..],
            b"hello",
            &[0u8; 4096],
            b"ID3\x04\x00\x00\x00\x00\x00\x00garbage",
        ] {
            for ext in ["mp3", "ogg", "flac", "m4a", "wav", ""] {
                assert!(sound_to_wav(junk, ext).is_err(), "{ext}: {junk:?}");
            }
        }
        // a file cut short keeps the sound up to the cut, or is refused, but cannot crash
        let src = stereo_wav(4410, 44_100);
        for cut in [44, 100, src.len() / 2, src.len() - 1] {
            let _ = sound_to_wav(&src[..cut], "wav");
        }
        // every byte changed one at a time in the header: still no panic
        for i in 0..44 {
            let mut bad = src.clone();
            bad[i] ^= 0xFF;
            let _ = sound_to_wav(&bad, "wav");
        }
    }

    #[test]
    fn importing_a_sound_that_cannot_be_read_adds_nothing() {
        let mut ed = Editor::untitled();
        let layers = ed.doc.layer_count();
        let err = ed
            .import_audio("voice.mp3", b"this is not an mp3".to_vec())
            .unwrap_err();
        assert!(err.contains("not a sound file"), "{err}");
        assert_eq!(ed.doc.layer_count(), layers);
        assert!(ed.history.undo_label().is_none(), "no undo step for nothing");
        // a WAV named as something else is still a WAV
        let id = ed
            .import_audio("voice.flac", wav(0.5))
            .expect("it is a wav inside");
        assert!(ed.doc.find(id).is_some());
        for ext in SOUND_EXTENSIONS {
            assert!(
                !ext.starts_with('.') && ext.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            );
        }
    }

    fn audio_fixture(name: &str) -> Vec<u8> {
        std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/fixtures/audio")
                .join(name),
        )
        .unwrap()
    }

    /// Decode a real encoded file (a generated 0.3 s, 440 Hz mono tone at
    /// 22 050 Hz, see tests/fixtures/audio/README.md) and check what comes out.
    fn check_tone(name: &str) {
        let ext = name.rsplit('.').next().unwrap();
        let wav = sound_to_wav(&audio_fixture(name), ext).unwrap_or_else(|e| panic!("{name}: {e}"));
        let info = sound_info(&wav).unwrap();
        assert_eq!(info.channels, 1, "{name}");
        assert_eq!(info.sample_rate, 22_050, "{name}");
        // encoders add priming and padding frames, so the length is only close
        assert!((info.seconds - 0.3).abs() < 0.12, "{name}: {} s", info.seconds);
        let samples: Vec<i16> = hound::WavReader::new(std::io::Cursor::new(&wav))
            .unwrap()
            .samples::<i16>()
            .map(Result::unwrap)
            .collect();
        let peak = samples.iter().map(|s| s.unsigned_abs()).max().unwrap_or(0);
        assert!(peak > 1_000, "{name}: the decoded sound is silent (peak {peak})");
        // a 440 Hz tone crosses zero about 880 times a second; noise or a
        // wrong sample order would cross far more or far less often
        let mid = &samples[samples.len() / 4..samples.len() * 3 / 4];
        let crossings = mid.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count();
        let per_second = crossings as f32 / (mid.len() as f32 / 22_050.0);
        assert!(
            (per_second - 880.0).abs() < 120.0,
            "{name}: {per_second} crossings a second"
        );
    }

    #[test]
    fn mp3_decodes() {
        check_tone("tone.mp3");
    }

    #[test]
    fn ogg_vorbis_decodes() {
        check_tone("tone.ogg");
    }

    #[test]
    fn flac_decodes_with_its_exact_length() {
        check_tone("tone.flac");
        let wav = sound_to_wav(&audio_fixture("tone.flac"), "flac").unwrap();
        // lossless and without padding: 0.3 s at 22 050 Hz is 6 615 samples
        assert_eq!(
            hound::WavReader::new(std::io::Cursor::new(&wav))
                .unwrap()
                .duration(),
            6_615
        );
    }

    #[test]
    fn aac_in_m4a_decodes() {
        check_tone("tone.m4a");
    }

    #[test]
    fn aac_in_adts_decodes() {
        check_tone("tone.aac");
    }

    #[test]
    fn encoded_files_import_as_audio_layers_and_are_stored_as_wav() {
        let mut ed = Editor::untitled();
        for name in ["tone.mp3", "tone.ogg", "tone.flac", "tone.m4a", "tone.aac"] {
            let id = ed
                .import_audio(name, audio_fixture(name))
                .unwrap_or_else(|e| panic!("{name}: {e}"));
            let Some(LayerKind::Audio(a)) = ed.doc.find(id).map(|l| &l.kind) else {
                panic!("{name}: not an audio layer");
            };
            let stored = &ed.doc.media[&a.media].bytes;
            assert!(stored.starts_with(b"RIFF"), "{name}: the project keeps WAV");
        }
    }

    #[test]
    fn a_cut_encoded_file_keeps_its_start_or_is_refused() {
        for name in ["tone.mp3", "tone.ogg", "tone.flac", "tone.m4a", "tone.aac"] {
            let ext = name.rsplit('.').next().unwrap();
            let src = audio_fixture(name);
            for cut in [0, 4, 64, src.len() / 2, src.len() - 1] {
                // an error or the sound up to the cut, never a panic
                let _ = sound_to_wav(&src[..cut], ext);
            }
        }
    }

    fn mouths() -> (Editor, LayerId) {
        let mut ed = Editor::untitled();
        ed.run(Action::NewSwitchLayer);
        let sw = ed.primary().unwrap();
        for name in ["rest", "MBP", "AI", "E"] {
            let child = ed.doc.new_layer(name, LayerKind::vector(vec![]));
            ed.doc.insert(Some(sw), 0, child);
        }
        ed.selection = vec![sw];
        (ed, sw)
    }

    #[test]
    fn sound_files_become_audio_layers() {
        let mut ed = Editor::untitled();
        ed.go_to(12);
        let id = ed.import_audio("line.wav", wav(0.5)).unwrap();
        let LayerKind::Audio(a) = &ed.doc.find(id).unwrap().kind else {
            panic!()
        };
        assert_eq!(a.start, 12);
        assert!(ed.doc.media.contains_key(&a.media));
        assert!(fanimate_fnm::validate(&ed.doc).is_clean());
        assert!((sound_info(&wav(0.5)).unwrap().seconds - 0.5).abs() < 1e-3);
        assert!(ed.import_audio("x.wav", b"RIFF nonsense".to_vec()).is_err());
    }

    #[test]
    fn rhubarb_cues_key_the_switch_layer() {
        let (mut ed, sw) = mouths();
        let cues = parse_rhubarb(
            r#"{"metadata":{},"mouthCues":[
                {"start":0.00,"end":0.10,"value":"X"},
                {"start":0.10,"end":0.30,"value":"D"},
                {"start":0.30,"end":0.35,"value":"A"},
                {"start":0.35,"end":0.50,"value":"G"}
            ]}"#,
        )
        .unwrap();
        let unmatched = ed.apply_lip_sync(sw, &cues, 24).unwrap();
        assert_eq!(unmatched, 0, "G has no FV mouth, so A stands in");
        let LayerKind::Switch { switch, .. } = &ed.doc.find(sw).unwrap().kind else {
            panic!()
        };
        let keys: Vec<(Frame, &str)> = switch.iter().map(|k| (k.frame, k.value.as_str())).collect();
        assert_eq!(keys, [(24, "rest"), (26, "AI"), (31, "MBP"), (32, "MBP")]);
        assert_eq!(ed.key_frames(sw), [24, 26, 31, 32]);
        assert!(fanimate_fnm::validate(&ed.doc).is_clean());
        assert!(parse_rhubarb("not json").is_err());
    }

    #[test]
    fn switching_by_hand_keys_the_current_frame() {
        let (mut ed, sw) = mouths();
        ed.go_to(5);
        // children are listed bottom first: E, AI, MBP, rest
        ed.run(Action::SetSwitch(1));
        let LayerKind::Switch { switch, .. } = &ed.doc.find(sw).unwrap().kind else {
            panic!()
        };
        assert_eq!(switch[0].value, "AI");
        ed.run(Action::Undo);
        let LayerKind::Switch { switch, .. } = &ed.doc.find(sw).unwrap().kind else {
            panic!()
        };
        assert!(switch.is_empty());
    }

    #[test]
    fn selecting_a_layer_inside_a_switch_peeks_at_it_and_selecting_the_switch_or_nothing_does_not() {
        let (mut ed, sw) = mouths();
        let child = ed.doc.find(sw).unwrap().kind.children().unwrap()[0].id;
        // the child is selected: it and the switch above it are in the peek
        ed.selection = vec![child];
        let peek = ed.switch_peek();
        assert!(peek.contains(&child) && peek.contains(&sw), "{peek:?}");
        // the switch itself: only itself, so no child of it is asked for
        ed.selection = vec![sw];
        assert_eq!(ed.switch_peek(), [sw]);
        // nothing selected, nothing peeked
        ed.selection.clear();
        assert!(ed.switch_peek().is_empty());
        // two selected layers are both in it, and a gone layer is harmless
        let other = ed.doc.find(sw).unwrap().kind.children().unwrap()[1].id;
        ed.selection = vec![child, other, fanimate_core::LayerId(9999)];
        let peek = ed.switch_peek();
        assert!(peek.contains(&child) && peek.contains(&other));
    }

    #[test]
    fn audio_start_and_volume_are_set_and_kept_in_range() {
        let mut ed = Editor::untitled();
        let id = ed.import_audio("line.wav", wav(0.5)).unwrap();
        ed.set_audio(id, -4, 7.0);
        let LayerKind::Audio(a) = &ed.doc.find(id).unwrap().kind else {
            panic!()
        };
        assert_eq!((a.start, a.volume), (-4, 2.0));
        ed.set_audio(id, 0, f32::NAN);
        let LayerKind::Audio(a) = &ed.doc.find(id).unwrap().kind else {
            panic!()
        };
        assert_eq!(a.volume, 1.0);
        assert!(fanimate_fnm::validate(&ed.doc).is_clean());
    }
}
