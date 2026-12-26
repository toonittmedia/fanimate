//! A video as one picture: frames of a stretch of it on a numbered,
//! timestamped sheet, for a model that cannot watch.
//!
//! FFmpeg is the user's own, opens local files only (as the rest of the video
//! code does) and is asked for one frame at a time.

use std::io::Read;
use std::path::Path;
use std::process::Stdio;

use serde_json::Value;

use super::{Probe, VideoError, command, input};
use crate::motion_view;
use crate::snapshot::{Snapshot, layout};

/// The most frames on one sheet.
pub const FRAMES: usize = 12;

/// The longest side of a sheet, in pixels.
const SIZE: u32 = 1568;

/// The longest PNG of one frame that is read, in bytes.
const MOST_BYTES: u64 = 32 * 1024 * 1024;

/// A sheet and the time of each frame on it, in seconds.
pub struct Sheet {
    pub picture: Snapshot,
    pub times: Vec<f32>,
}

/// The times of `count` frames from `from` to `to` (seconds), both ends
/// included and kept inside the clip.
pub fn times(probe: &Probe, from: Option<f32>, to: Option<f32>, count: usize) -> Result<Vec<f32>, String> {
    // the last frame that can be sought to
    let last = (probe.duration - 1.0 / probe.fps.max(1.0)).max(0.0);
    let from = from.unwrap_or(0.0);
    let to = to.unwrap_or(probe.duration);
    if !(from.is_finite() && to.is_finite()) || from < 0.0 || to <= from {
        return Err("\"from\" and \"to\" are seconds into the clip, with \"to\" after \"from\"".into());
    }
    if from > last {
        return Err(format!("the clip is {:.2} seconds long", probe.duration));
    }
    let to = to.min(last);
    // no more frames than the stretch holds
    let held = ((to - from) * probe.fps).floor() as usize + 1;
    let count = count.clamp(1, FRAMES).min(held.max(1));
    Ok((0..count)
        .map(|i| {
            if count == 1 {
                from
            } else {
                from + (to - from) * i as f32 / (count - 1) as f32
            }
        })
        .collect())
}

/// Draw the sheet for `times`.
pub fn sheet(ffmpeg: &Path, source: &Path, probe: &Probe, times: &[f32]) -> Result<Sheet, VideoError> {
    if times.is_empty() {
        return Err(VideoError::NoPicture);
    }
    let aspect = probe.width as f32 / probe.height as f32;
    let (columns, cell_w, cell_h) = layout(times.len(), aspect, SIZE);
    let rows = times.len().div_ceil(columns);
    let (width, height) = (cell_w * columns as u32, cell_h * rows as u32);
    let mut sheet = image::RgbaImage::from_pixel(width, height, image::Rgba([255; 4]));
    for (i, &time) in times.iter().enumerate() {
        let mut cell = one(ffmpeg, source, time, cell_w, cell_h)?;
        let dot = (cell_w as i32 / 130).clamp(2, 3);
        motion_view::label_text(&mut cell, (0, 0), &format!("{}  {time:.2}s", i + 1), dot, [32; 3]);
        let at = ((i % columns) as u32 * cell_w, (i / columns) as u32 * cell_h);
        image::imageops::replace(&mut sheet, &cell, i64::from(at.0), i64::from(at.1));
    }
    Ok(Sheet {
        picture: Snapshot {
            width,
            height,
            rgba: sheet.into_raw(),
            frames: (1..=times.len() as i32).collect(),
            columns,
            trails: Value::Null,
        },
        times: times.to_vec(),
    })
}

/// The frame at `time`, scaled to a cell. The sound can run on past the last
/// picture, so a time with none shows the last one before it.
fn one(
    ffmpeg: &Path,
    source: &Path,
    time: f32,
    width: u32,
    height: u32,
) -> Result<image::RgbaImage, VideoError> {
    let mut result = grab(ffmpeg, source, time, width, height, "");
    for back in [1.0, 4.0, 16.0, 64.0] {
        if result.is_ok() {
            break;
        }
        // turned round, the first picture out is the last there is
        result = grab(ffmpeg, source, (time - back).max(0.0), width, height, ",reverse");
    }
    result
}

fn grab(
    ffmpeg: &Path,
    source: &Path,
    time: f32,
    width: u32,
    height: u32,
    then: &str,
) -> Result<image::RgbaImage, VideoError> {
    let mut cmd = command(ffmpeg);
    cmd.args(["-loglevel", "error", "-ss", &format!("{time:.3}")]);
    input(&mut cmd, source);
    let scale = format!("scale={width}:{height},setsar=1{then}");
    cmd.args(["-map", "0:V:0", "-frames:v", "1", "-vf", &scale]);
    cmd.args(["-f", "image2pipe", "-c:v", "png", "pipe:1"]);
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| VideoError::Ffmpeg(format!("it could not start ({e})")))?;
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .map(|out| out.take(MOST_BYTES).read_to_end(&mut bytes));
    let status = child.wait()?;
    read.transpose()?;
    if !status.success() || bytes.is_empty() {
        return Err(VideoError::Ffmpeg(format!("no frame at {time:.2} seconds")));
    }
    let picture = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
        .map_err(|e| VideoError::Ffmpeg(e.to_string()))?;
    Ok(picture.into_rgba8())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe() -> Probe {
        Probe {
            width: 640,
            height: 360,
            fps: 24.0,
            duration: 4.0,
            sound: false,
        }
    }

    #[test]
    fn the_times_cover_the_stretch_and_stay_in_the_clip() {
        let all = times(&probe(), None, None, 12).unwrap();
        assert_eq!(all.len(), 12);
        assert_eq!(all[0], 0.0);
        assert!((all[11] - (4.0 - 1.0 / 24.0)).abs() < 1e-4);
        assert!(all.windows(2).all(|w| w[1] > w[0]));
        // a quarter of a second holds only seven frames
        assert_eq!(times(&probe(), Some(1.0), Some(1.25), 12).unwrap().len(), 7);
        assert!(times(&probe(), Some(2.0), Some(1.0), 12).is_err());
        assert!(times(&probe(), Some(9.0), None, 12).is_err());
        assert!(times(&probe(), Some(f32::NAN), None, 12).is_err());
    }

    /// Needs FFmpeg; skips without it.
    #[test]
    fn a_sheet_shows_numbered_frames_of_a_real_clip() {
        let Some(ffmpeg) = crate::ffmpeg::find(None) else {
            eprintln!("no FFmpeg; skipping");
            return;
        };
        let dir = std::env::temp_dir().join(format!("fanimate-sheet-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let clip = dir.join("clip.mp4");
        let made = crate::ffmpeg::command(&ffmpeg)
            .args(["-loglevel", "error", "-y", "-f", "lavfi", "-i"])
            .arg("testsrc=size=320x180:rate=24:duration=2")
            .arg(&clip)
            .status()
            .unwrap();
        assert!(made.success());
        let probe = crate::video::probe(&ffmpeg, &clip).unwrap();
        let at = times(&probe, None, None, FRAMES).unwrap();
        let sheet = sheet(&ffmpeg, &clip, &probe, &at).unwrap();
        assert_eq!(sheet.times.len(), 12);
        assert!(sheet.picture.width <= SIZE + 12 && sheet.picture.height <= SIZE + 12);
        assert!(!sheet.picture.png().unwrap().is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
