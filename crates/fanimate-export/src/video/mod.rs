//! Placed video: reading a clip's facts, finding its file again, and the
//! three ways its pictures are decoded.
//!
//! Everything goes through the user's own FFmpeg, run as a separate program
//! (see [`crate::ffmpeg`]) and allowed to open local files only, so a project
//! or a clip can never make it use the network.
//!
//! - [`proxy`] turns a clip into a local file of small JPEG frames with an
//!   index, plus its sound as a WAV, so any frame can be had at once.
//! - [`player`] reads those frames off the UI thread and keeps a bounded
//!   number of them.
//! - [`originals`] decodes the file itself at full size, for exports.

pub mod originals;
pub mod player;
pub mod proxy;
pub mod sheet;

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command;

use fanimate_core::video::{MAX_CLIP_FPS, MAX_CLIP_SECONDS, is_unread};
use fanimate_core::{Document, LayerKind};

/// What an export that cannot carry an image item calls it in its report.
pub(crate) fn left_out(item: &fanimate_core::DrawItem<'_>) -> &'static str {
    if item.image.as_ref().is_some_and(|i| i.video.is_some()) {
        "video left out"
    } else {
        "pictures left out"
    }
}

/// The file extensions imported as video.
pub const VIDEO_EXTENSIONS: [&str; 7] = ["mp4", "mov", "m4v", "webm", "mkv", "avi", "flv"];

/// Whether `path` is named like a video.
pub fn is_video_path(path: &Path) -> bool {
    path.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .is_some_and(|e| VIDEO_EXTENSIONS.contains(&e.as_str()))
}

#[derive(Debug, thiserror::Error)]
pub enum VideoError {
    #[error("video needs FFmpeg, a free program Fanimate does not include: set it up in Edit › Preferences")]
    NoFfmpeg,
    #[error("the file is not there")]
    Missing,
    #[error("there is no picture in this file")]
    NoPicture,
    #[error(
        "the clip is longer than {} minutes; cut the part you need first",
        MAX_CLIP_SECONDS as u32 / 60
    )]
    TooLong,
    #[error("FFmpeg could not read it: {0}")]
    Ffmpeg(String),
    #[error("cancelled")]
    Cancelled,
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// What a video file holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Probe {
    /// The picture's size as shown: turned by the file's rotation and with
    /// square pixels, both sides even.
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    /// Seconds.
    pub duration: f32,
    pub sound: bool,
}

/// FFmpeg set up to open local files only.
pub(crate) fn command(ffmpeg: &Path) -> Command {
    let mut cmd = crate::ffmpeg::command(ffmpeg);
    cmd.args(["-hide_banner", "-nostdin"]);
    cmd
}

/// `-protocol_whitelist file,pipe -i file:<source>`.
pub(crate) fn input(cmd: &mut Command, source: &Path) {
    let mut name = std::ffi::OsString::from("file:");
    name.push(source);
    cmd.args(["-protocol_whitelist", "file,pipe", "-i"]).arg(name);
}

/// Read the facts of the file at `source`.
pub fn probe(ffmpeg: &Path, source: &Path) -> Result<Probe, VideoError> {
    if !source.is_file() {
        return Err(VideoError::Missing);
    }
    let mut cmd = command(ffmpeg);
    input(&mut cmd, source);
    // with no output FFmpeg says what the file holds and stops with an error
    let out = cmd.output()?;
    parse_probe(&String::from_utf8_lossy(&out.stderr))
}

fn parse_probe(text: &str) -> Result<Probe, VideoError> {
    let mut duration = None;
    let mut video: Option<(u32, u32, f32)> = None;
    let mut sound = false;
    let mut turned = false;
    // lines after the video stream describe it until the next stream
    let mut in_video = false;
    for line in text.lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix("Duration:") {
            duration = parse_time(rest.split(',').next().unwrap_or_default().trim());
        } else if t.starts_with("Stream #") {
            in_video = false;
            if t.contains(": Audio:") {
                sound = true;
            } else if t.contains(": Video:") && !t.contains("(attached pic)") && video.is_none() {
                video = parse_video(t);
                in_video = video.is_some();
            }
        } else if in_video {
            let angle = t
                .split_once("rotation of ")
                .map(|(_, r)| r)
                .or_else(|| t.strip_prefix("rotate").map(|r| r.trim_start_matches([' ', ':'])))
                .and_then(|r| r.split_whitespace().next())
                .and_then(|v| v.parse::<f32>().ok());
            if let Some(angle) = angle {
                turned = (angle.abs() % 180.0 - 90.0).abs() < 45.0;
            }
        }
    }
    let Some((mut width, mut height, fps)) = video else {
        if duration.is_none() && !sound {
            let why = text
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("unknown");
            return Err(VideoError::Ffmpeg(why.trim().chars().take(160).collect()));
        }
        return Err(VideoError::NoPicture);
    };
    if turned {
        std::mem::swap(&mut width, &mut height);
    }
    let duration = duration.ok_or_else(|| VideoError::Ffmpeg("its length is not known".into()))?;
    if duration > MAX_CLIP_SECONDS {
        return Err(VideoError::TooLong);
    }
    Ok(Probe {
        width: (width / 2 * 2).max(2),
        height: (height / 2 * 2).max(2),
        fps: if fps.is_finite() && fps > 0.0 {
            fps.min(MAX_CLIP_FPS)
        } else {
            30.0
        },
        duration: duration.max(0.04),
        sound,
    })
}

/// "00:01:02.50" in seconds.
fn parse_time(text: &str) -> Option<f32> {
    let mut parts = text.split(':');
    let h: f32 = parts.next()?.parse().ok()?;
    let m: f32 = parts.next()?.parse().ok()?;
    let s: f32 = parts.next()?.parse().ok()?;
    let total = h * 3600.0 + m * 60.0 + s;
    total.is_finite().then_some(total)
}

/// The size (with square pixels) and rate on a "Video:" stream line.
fn parse_video(line: &str) -> Option<(u32, u32, f32)> {
    let size = |part: &str| {
        let (w, h) = part.split_whitespace().next()?.split_once('x')?;
        let (w, h) = (w.parse::<u32>().ok()?, h.parse::<u32>().ok()?);
        (w > 0 && h > 0 && w <= 32_768 && h <= 32_768).then_some((w, h))
    };
    let (mut w, h) = line.split(", ").find_map(size)?;
    if let Some((_, rest)) = line.split_once("SAR ")
        && let Some((n, d)) = rest.split_whitespace().next().and_then(|r| r.split_once(':'))
        && let (Ok(n), Ok(d)) = (n.parse::<f64>(), d.parse::<f64>())
        && n > 0.0
        && d > 0.0
    {
        w = (f64::from(w) * n / d).round().clamp(2.0, 32_768.0) as u32;
    }
    let rate = |unit: &str| {
        line.split(", ").find_map(|p| {
            p.trim()
                .strip_suffix(unit)
                .and_then(|v| v.trim().parse::<f32>().ok())
        })
    };
    let fps = rate(" fps").or_else(|| rate(" tbr")).unwrap_or(30.0);
    Some((w, h, fps))
}

/// How much of each end of a file its fingerprint reads.
const SAMPLE: u64 = 64 * 1024;

/// A short name for the content of the file at `path`: its size and a hash of
/// its two ends. Enough to tell clips apart without reading gigabytes.
pub fn fingerprint(path: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(path)?;
    let size = file.metadata()?.len();
    // FNV-1a, 64-bit
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut buf = Vec::new();
    for from in [0, size.saturating_sub(SAMPLE)] {
        buf.clear();
        file.seek(SeekFrom::Start(from))?;
        (&mut file).take(SAMPLE).read_to_end(&mut buf)?;
        for b in &buf {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    Ok(format!("{h:016x}-{size:x}"))
}

/// Whether `source` names a file on another computer.
pub fn is_network_path(source: &str) -> bool {
    source.starts_with("\\\\") || source.starts_with("//")
}

/// The clip's file: where the project says, or beside the project under the
/// same name, if it still holds what was imported. A clip not read yet (see
/// [`fanimate_core::video::unread_fingerprint`]) takes the file by its name.
pub fn locate(source: &str, fingerprint_wanted: &str, project: Option<&Path>) -> Option<PathBuf> {
    let unread = is_unread(fingerprint_wanted);
    let same = |p: &Path| p.is_file() && (unread || fingerprint(p).is_ok_and(|f| f == fingerprint_wanted));
    let path = Path::new(source);
    // a bare file name is only ever looked for beside the project, never in
    // whatever folder the program happens to run in
    if source.contains(['/', '\\']) && same(path) {
        return Some(path.to_path_buf());
    }
    // a project moved to another computer with its footage next to it
    // the file name alone: `C:clip.mp4` would leave the folder on Windows
    let name = Path::new(source.rsplit(['/', '\\']).next()?).file_name()?;
    let project = project?;
    // `.` and `..` name the project's folder and have no parent to take
    let folder = match project.file_name() {
        Some(_) => project.parent()?.to_path_buf(),
        None => project.join(".."),
    };
    let beside = folder.join(name);
    // in full, also for a project opened by its bare file name: a name with
    // no folder is not looked at again
    same(&beside).then(|| std::path::absolute(&beside).unwrap_or(beside))
}

/// Read the files of the clips an import placed without reading them, for a
/// caller with no window to do it in. Returns how many could not be read.
/// Files on other computers are left alone.
pub fn read_unread(doc: &mut Document, ffmpeg: &Path, project: Option<&Path>) -> usize {
    let mut waiting = Vec::new();
    doc.walk(|l| {
        if let LayerKind::Video(v) = &l.kind
            && is_unread(&v.fingerprint)
        {
            waiting.push((l.id, v.source.clone(), v.fingerprint.clone()));
        }
    });
    let mut unread = 0;
    for (id, source, wanted) in waiting {
        let facts = (!is_network_path(&source))
            .then(|| locate(&source, &wanted, project))
            .flatten()
            .and_then(|p| Some((probe(ffmpeg, &p).ok()?, fingerprint(&p).ok()?, p)));
        let Some((facts, print, path)) = facts else {
            unread += 1;
            continue;
        };
        if let Some(LayerKind::Video(v)) = doc.find_mut(id).map(|l| &mut l.kind) {
            v.source = path.display().to_string();
            v.resolve(
                print,
                [facts.width, facts.height],
                facts.fps,
                facts.duration,
                facts.sound,
            );
        }
    }
    unread
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_folder_given_as_dots_looks_beside_itself() {
        let unread = fanimate_core::video::unread_fingerprint("Cargo.toml");
        // beside `..` is two up from here, the workspace
        let found = locate("Cargo.toml", &unread, Some(Path::new(".."))).unwrap();
        assert_eq!(
            found.canonicalize().unwrap(),
            Path::new("../../Cargo.toml").canonicalize().unwrap()
        );
        if cfg!(windows) {
            let found = locate("C:Cargo.toml", &unread, Some(Path::new("Cargo.toml")));
            assert!(found.is_some_and(|f| f.is_absolute()));
        }
    }

    #[test]
    fn footage_beside_a_project_named_without_a_folder_is_found_in_full() {
        // the tests run in the crate's folder
        let unread = fanimate_core::video::unread_fingerprint("Cargo.toml");
        let found = locate("Cargo.toml", &unread, Some(Path::new("Cargo.toml"))).unwrap();
        assert!(found.is_absolute(), "{found:?}");
    }

    const LISTING: &str = "Input #0, mov,mp4,m4a,3gp,3g2,mj2, from 'file:a.mp4':
  Duration: 00:01:02.50, start: 0.000000, bitrate: 2000 kb/s
  Stream #0:0[0x1](und): Video: h264 (High) (avc1 / 0x31637661), yuv420p(tv, bt709, progressive), 1920x1080 [SAR 1:1 DAR 16:9], 1900 kb/s, 29.97 fps, 29.97 tbr, 30k tbn (default)
      Side data:
        displaymatrix: rotation of -90.00 degrees
  Stream #0:1[0x2](und): Audio: aac (LC) (mp4a / 0x6134706D), 48000 Hz, stereo, fltp, 128 kb/s (default)
At least one output file must be specified";

    #[test]
    fn a_listing_gives_size_rate_length_and_sound() {
        let p = parse_probe(LISTING).unwrap();
        assert_eq!((p.width, p.height, p.sound), (1080, 1920, true));
        assert!((p.fps - 29.97).abs() < 1e-3 && (p.duration - 62.5).abs() < 1e-3);
    }

    #[test]
    fn a_file_without_a_picture_or_too_long_is_refused() {
        let audio = "  Duration: 00:00:05.00, start\n  Stream #0:0: Audio: aac, 48000 Hz\n\
                     \n  Stream #0:1: Video: mjpeg, yuvj420p, 300x300, 90k tbr (attached pic)\n";
        assert!(matches!(parse_probe(audio), Err(VideoError::NoPicture)));
        let long = LISTING.replace("00:01:02.50", "01:00:00.00");
        assert!(matches!(parse_probe(&long), Err(VideoError::TooLong)));
        assert!(matches!(parse_probe("garbage"), Err(VideoError::Ffmpeg(_))));
    }

    #[test]
    fn only_video_names_are_videos_and_network_paths_are_told_apart() {
        assert!(is_video_path(Path::new("A.MP4")) && is_video_path(Path::new("b.webm")));
        assert!(!is_video_path(Path::new("c.m4a")));
        assert!(is_network_path(r"\\host\share\a.mp4") && !is_network_path(r"C:\a.mp4"));
    }

    #[test]
    fn a_moved_clip_is_found_beside_the_project_only_if_it_is_the_same() {
        let dir = std::env::temp_dir().join(format!("fanimate-locate-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("clip.mp4"), b"footage").unwrap();
        let print = fingerprint(&dir.join("clip.mp4")).unwrap();
        assert!(fanimate_core::video::is_fingerprint(&print));
        let project = dir.join("film.fnm");
        let old = r"Z:\gone\clip.mp4";
        assert_eq!(locate(old, &print, Some(&project)), Some(dir.join("clip.mp4")));
        assert_eq!(locate(old, "1-1", Some(&project)), None);
        assert_eq!(locate(old, &print, None), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
