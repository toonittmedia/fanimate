//! The proxy: a clip as small JPEG frames in one file with an index, so any
//! frame is one read and one decode away, and its sound as a WAV beside it.
//!
//! Layout (little endian): `FVP1`, width, height, frames per second (f32),
//! the JPEG frames end to end, then `count + 1` offsets (u64), the count
//! (u32) and `FVPE`. It is a cache: anything wrong with it means building it
//! again from the clip.

use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use fanimate_core::video::is_fingerprint;

use super::{Probe, VideoError, command, input};

/// The longest side of a proxy picture, in pixels.
pub const PROXY_SIDE: u32 = 960;
/// The most frames a second a proxy keeps.
pub const PROXY_FPS: f32 = 60.0;
/// The most proxy and sound files kept on disk before the oldest go.
pub const CACHE_LIMIT: u64 = 3 * 1024 * 1024 * 1024;

const MAGIC: &[u8; 4] = b"FVP1";
const END: &[u8; 4] = b"FVPE";
const HEADER: u64 = 16;

/// The proxy of the clip with this fingerprint.
pub fn picture_path(cache: &Path, fingerprint: &str) -> Option<PathBuf> {
    is_fingerprint(fingerprint).then(|| cache.join(format!("{fingerprint}.fvp")))
}

/// The clip's sound.
pub fn sound_path(cache: &Path, fingerprint: &str) -> Option<PathBuf> {
    is_fingerprint(fingerprint).then(|| cache.join(format!("{fingerprint}.wav")))
}

/// Whether the cache holds everything for a clip.
pub fn is_built(cache: &Path, fingerprint: &str, sound: bool) -> bool {
    picture_path(cache, fingerprint).is_some_and(|p| Reader::open(&p).is_ok())
        && (!sound || sound_path(cache, fingerprint).is_some_and(|p| p.is_file()))
}

/// Files removed when this is dropped, unless renamed away first.
struct Parts(Vec<PathBuf>);

impl Drop for Parts {
    fn drop(&mut self) {
        for p in &self.0 {
            let _ = std::fs::remove_file(p);
        }
    }
}

/// Build the proxy and sound of `source` into `cache`. `progress` hears how
/// far it is, from 0 to 1, and returning `false` from it stops the build and
/// leaves nothing behind.
pub fn build(
    ffmpeg: &Path,
    source: &Path,
    probe: &Probe,
    cache: &Path,
    fingerprint: &str,
    progress: &mut dyn FnMut(f32) -> bool,
) -> Result<(), VideoError> {
    let (Some(picture), Some(sound)) = (picture_path(cache, fingerprint), sound_path(cache, fingerprint))
    else {
        return Err(VideoError::Missing);
    };
    std::fs::create_dir_all(cache)?;
    let picture_part = picture.with_extension("fvp.part");
    let sound_part = sound.with_extension("wav.part");
    let _parts = Parts(vec![picture_part.clone(), sound_part.clone()]);
    let fps = probe.fps.min(PROXY_FPS);

    let mut cmd = command(ffmpeg);
    // the person goes on working while this runs: it takes half the
    // processors, below everything they are doing
    let half = std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2));
    yielding(&mut cmd);
    cmd.args(["-loglevel", "error", "-y", "-threads", &half.to_string()]);
    cmd.args(["-filter_threads", &half.to_string()]);
    input(&mut cmd, source);
    let filter = format!(
        "fps={fps},scale=trunc(iw*if(gt(sar\\,0)\\,sar\\,1)/2)*2:ih,\
         scale=min({PROXY_SIDE}\\,iw):min({PROXY_SIDE}\\,ih):\
         force_original_aspect_ratio=decrease:force_divisible_by=2:\
         out_color_matrix=bt601:out_range=pc,setsar=1"
    );
    if probe.sound {
        cmd.args([
            "-map",
            "0:a:0",
            "-vn",
            "-ac",
            "2",
            "-ar",
            "48000",
            "-c:a",
            "pcm_s16le",
            "-f",
            "wav",
        ])
        .arg(&sound_part);
    }
    cmd.args(["-map", "0:V:0", "-an", "-sn", "-vf", &filter]);
    cmd.args(["-pix_fmt", "yuvj420p", "-c:v", "mjpeg", "-q:v", "5"]);
    cmd.args(["-threads", &half.to_string()]);
    cmd.args(["-f", "image2pipe", "pipe:1"]);
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| VideoError::Ffmpeg(format!("it could not start ({e})")))?;
    let errors = child.stderr.take().map(|mut err| {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = err.read_to_string(&mut text);
            text
        })
    });
    let out = child.stdout.take().ok_or(VideoError::Cancelled)?;
    let expected = (probe.duration * fps).max(1.0);
    let written = write_frames(out, &picture_part, fps, &mut |n| {
        progress((n as f32 / expected).min(0.99))
    });
    if written.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let complaint = errors.and_then(|t| t.join().ok()).unwrap_or_default();
    let count = match written {
        Err(VideoError::Cancelled) => return Err(VideoError::Cancelled),
        other => other,
    };
    if !status.success() {
        let line = complaint.lines().rev().find(|l| !l.trim().is_empty());
        return Err(VideoError::Ffmpeg(line.map_or_else(
            || status.to_string(),
            |l| l.trim().chars().take(160).collect(),
        )));
    }
    if count? == 0 {
        return Err(VideoError::NoPicture);
    }
    std::fs::rename(&picture_part, &picture)?;
    if probe.sound {
        std::fs::rename(&sound_part, &sound)?;
    }
    progress(1.0);
    Ok(())
}

/// Run `cmd` at a lower priority, so it gives way to the editor.
fn yielding(cmd: &mut std::process::Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        cmd.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
    }
    #[cfg(not(windows))]
    let _ = cmd;
}

/// The end of the first complete JPEG in `data`, looking from `from`. Inside
/// a JPEG's picture data an `FF` is always followed by zero or a restart
/// marker, so the first `FF D9` ends it.
fn jpeg_end(data: &[u8], from: usize) -> Option<usize> {
    data.get(from..)?
        .windows(2)
        .position(|w| w == [0xff, 0xd9])
        .map(|i| from + i + 2)
}

/// Split FFmpeg's stream of JPEGs into an indexed file, returning how many.
fn write_frames(
    mut stream: impl Read,
    path: &Path,
    fps: f32,
    progress: &mut dyn FnMut(usize) -> bool,
) -> Result<usize, VideoError> {
    let mut file = BufWriter::new(File::create(path)?);
    file.write_all(&[0; HEADER as usize])?;
    let mut offsets = vec![HEADER];
    let mut size = None;
    let mut pending = Vec::new();
    let mut searched = 0;
    let mut chunk = vec![0u8; 64 * 1024];
    loop {
        let n = stream.read(&mut chunk)?;
        if n == 0 {
            break;
        }
        pending.extend_from_slice(&chunk[..n]);
        while let Some(end) = jpeg_end(&pending, searched) {
            if size.is_none() {
                size = image::ImageReader::with_format(
                    std::io::Cursor::new(&pending[..end]),
                    image::ImageFormat::Jpeg,
                )
                .into_dimensions()
                .ok();
            }
            file.write_all(&pending[..end])?;
            offsets.push(offsets[offsets.len() - 1] + end as u64);
            pending.drain(..end);
            searched = 0;
            if !progress(offsets.len() - 1) {
                return Err(VideoError::Cancelled);
            }
        }
        searched = pending.len().saturating_sub(1);
    }
    let count = offsets.len() - 1;
    let Some((width, height)) = size else {
        return Ok(0);
    };
    for o in &offsets {
        file.write_all(&o.to_le_bytes())?;
    }
    file.write_all(&(count as u32).to_le_bytes())?;
    file.write_all(END)?;
    file.seek(SeekFrom::Start(0))?;
    file.write_all(MAGIC)?;
    file.write_all(&width.to_le_bytes())?;
    file.write_all(&height.to_le_bytes())?;
    file.write_all(&fps.to_le_bytes())?;
    file.flush()?;
    Ok(count)
}

/// An open proxy.
pub struct Reader {
    file: File,
    offsets: Vec<u64>,
    pub width: u32,
    pub height: u32,
    pub fps: f32,
}

fn damaged() -> VideoError {
    VideoError::Io(std::io::Error::new(
        std::io::ErrorKind::InvalidData,
        "the video cache file is damaged",
    ))
}

impl Reader {
    pub fn open(path: &Path) -> Result<Self, VideoError> {
        let mut file = File::open(path)?;
        let len = file.metadata()?.len();
        let mut head = [0u8; HEADER as usize];
        file.read_exact(&mut head)?;
        let word = |b: &[u8], at: usize| [b[at], b[at + 1], b[at + 2], b[at + 3]];
        let width = u32::from_le_bytes(word(&head, 4));
        let height = u32::from_le_bytes(word(&head, 8));
        let fps = f32::from_le_bytes(word(&head, 12));
        let side = 1..=PROXY_SIDE;
        if &head[..4] != MAGIC
            || !side.contains(&width)
            || !side.contains(&height)
            || !(fps.is_finite() && fps > 0.0)
            || len < HEADER + 8 + 8
        {
            return Err(damaged());
        }
        let mut tail = [0u8; 8];
        file.seek(SeekFrom::End(-8))?;
        file.read_exact(&mut tail)?;
        let count = u64::from(u32::from_le_bytes(word(&tail, 0)));
        let table = count.checked_add(1).and_then(|n| n.checked_mul(8));
        let Some(start) = table.and_then(|t| len.checked_sub(8 + t)) else {
            return Err(damaged());
        };
        if &tail[4..] != END || count == 0 || start < HEADER {
            return Err(damaged());
        }
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = vec![0u8; (count as usize + 1) * 8];
        file.read_exact(&mut bytes)?;
        let offsets: Vec<u64> = bytes
            .as_chunks::<8>()
            .0
            .iter()
            .map(|c| u64::from_le_bytes(*c))
            .collect();
        let ordered = offsets[0] >= HEADER
            && offsets.windows(2).all(|w| w[0] < w[1])
            && offsets[offsets.len() - 1] <= start;
        if !ordered {
            return Err(damaged());
        }
        Ok(Self {
            file,
            offsets,
            width,
            height,
            fps,
        })
    }

    pub fn len(&self) -> usize {
        self.offsets.len() - 1
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The frame shown `seconds` into the clip.
    pub fn index_at(&self, seconds: f64) -> usize {
        let i = (seconds * f64::from(self.fps) + 0.5).floor().max(0.0) as usize;
        i.min(self.len().saturating_sub(1))
    }

    /// Frame `index` as straight RGBA pixels, `width` by `height`.
    pub fn frame(&mut self, index: usize) -> Result<Vec<u8>, VideoError> {
        let index = index.min(self.len().saturating_sub(1));
        let (from, to) = (self.offsets[index], self.offsets[index + 1]);
        let mut jpeg = vec![0u8; usize::try_from(to - from).map_err(|_| damaged())?];
        self.file.seek(SeekFrom::Start(from))?;
        self.file.read_exact(&mut jpeg)?;
        let picture =
            image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg).map_err(|_| damaged())?;
        if (picture.width(), picture.height()) != (self.width, self.height) {
            return Err(damaged());
        }
        Ok(picture.into_rgba8().into_raw())
    }
}

/// Remove the oldest cached clips until the cache holds at most `limit` bytes,
/// keeping those in `keep`.
pub fn prune(cache: &Path, limit: u64, keep: &[String]) {
    let Ok(entries) = std::fs::read_dir(cache) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, u64, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            let path = e.path();
            let ours = path
                .extension()
                .is_some_and(|x| x == "fvp" || x == "wav" || x == "part");
            (m.is_file() && ours).then(|| (m.modified().unwrap_or(std::time::UNIX_EPOCH), m.len(), path))
        })
        .collect();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    files.sort();
    for (_, len, path) in files {
        if total <= limit {
            break;
        }
        let kept = path
            .file_stem()
            .is_some_and(|s| keep.iter().any(|k| s.to_string_lossy() == k.as_str()));
        if !kept && std::fs::remove_file(&path).is_ok() {
            total -= len;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg(shade: u8) -> Vec<u8> {
        let picture = image::RgbImage::from_pixel(8, 6, image::Rgb([shade, shade, shade]));
        let mut out = std::io::Cursor::new(Vec::new());
        picture.write_to(&mut out, image::ImageFormat::Jpeg).unwrap();
        out.into_inner()
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("fanimate-proxy-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// One byte at a time, so a frame is split across reads.
    struct Trickle<'a>(&'a [u8]);

    impl Read for Trickle<'_> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = self.0.len().min(1).min(buf.len());
            buf[..n].copy_from_slice(&self.0[..n]);
            self.0 = &self.0[n..];
            Ok(n)
        }
    }

    #[test]
    fn a_stream_of_jpegs_is_indexed_and_read_back_in_any_order() {
        let d = dir("index");
        let path = d.join("aa.fvp");
        let stream: Vec<u8> = [10, 120, 240].into_iter().flat_map(jpeg).collect();
        assert_eq!(
            write_frames(Trickle(&stream), &path, 10.0, &mut |_| true).unwrap(),
            3
        );
        let mut r = Reader::open(&path).unwrap();
        assert_eq!((r.width, r.height, r.len()), (8, 6, 3));
        for (i, shade) in [(2, 240u8), (0, 10), (1, 120), (99, 240)] {
            let px = r.frame(i).unwrap();
            assert_eq!(px.len(), 8 * 6 * 4);
            assert!(px[0].abs_diff(shade) < 4, "frame {i}: {}", px[0]);
        }
        assert_eq!(r.index_at(0.0), 0);
        assert_eq!(r.index_at(0.1), 1);
        assert_eq!(r.index_at(50.0), 2);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_proxy_being_played_can_still_be_replaced_and_removed() {
        let d = dir("held");
        let path = d.join("aa.fvp");
        write_frames(jpeg(10).as_slice(), &path, 10.0, &mut |_| true).unwrap();
        let _held = Reader::open(&path).unwrap();
        write_frames(jpeg(200).as_slice(), &d.join("new"), 10.0, &mut |_| true).unwrap();
        std::fs::rename(d.join("new"), &path).unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_damaged_cache_file_is_an_error_never_a_panic() {
        let d = dir("damaged");
        let path = d.join("aa.fvp");
        let stream: Vec<u8> = [10, 200].into_iter().flat_map(jpeg).collect();
        write_frames(stream.as_slice(), &path, 10.0, &mut |_| true).unwrap();
        let good = std::fs::read(&path).unwrap();
        for cut in [0, 3, 16, 20, good.len() / 2, good.len() - 1] {
            std::fs::write(&path, &good[..cut]).unwrap();
            assert!(Reader::open(&path).is_err(), "cut at {cut}");
        }
        for at in 0..good.len() {
            let mut bad = good.clone();
            bad[at] ^= 0xff;
            std::fs::write(&path, &bad).unwrap();
            if let Ok(mut r) = Reader::open(&path) {
                for i in 0..r.len() {
                    let _ = r.frame(i);
                }
            }
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_cancelled_write_stops_and_the_oldest_clips_are_pruned() {
        let d = dir("prune");
        let stream: Vec<u8> = [1, 2].into_iter().flat_map(jpeg).collect();
        let stopped = write_frames(stream.as_slice(), &d.join("x.fvp.part"), 10.0, &mut |_| false);
        assert!(matches!(stopped, Err(VideoError::Cancelled)));
        for name in ["aa.fvp", "bb.fvp", "cc.wav", "note.txt"] {
            std::fs::write(d.join(name), [0; 100]).unwrap();
        }
        prune(&d, 0, &["bb".into()]);
        assert!(d.join("bb.fvp").is_file() && d.join("note.txt").is_file());
        assert!(!d.join("aa.fvp").exists() && !d.join("cc.wav").exists());
        assert!(picture_path(&d, "../up").is_none());
        std::fs::remove_dir_all(d).unwrap();
    }
}
