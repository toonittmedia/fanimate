//! Pictures of a project for something that has to look at it: a frame, part
//! of a frame, or several frames side by side on one sheet.
//!
//! This is what the `render_frame` call answers with, so that a model sees
//! what it made instead of working blind. The frames are rendered exactly as
//! an export renders them. The size is bounded, because a picture travels
//! inside a JSON answer and a model gains nothing from more pixels than it
//! can look at.

use fanimate_core::Document;
use fanimate_render::Gpu;
use serde::Deserialize;
use serde_json::{Value, json};

/// The longest side of a picture when the caller names none, in pixels.
pub const DEFAULT_SIZE: u32 = 1024;
/// The longest side a caller may ask for.
pub const MAX_SIZE: u32 = 2048;
/// The most frames on one sheet.
pub const MAX_FRAMES: usize = 12;
/// The largest frame rendered to cut a small region out of, in pixels.
const MAX_RENDER: f32 = 4096.0;

/// Part of the canvas, in canvas pixels.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct Region {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

/// What to look at. Everything is optional: with nothing given it is the
/// whole canvas on the frame the host says is current.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Request {
    pub frame: Option<f64>,
    /// Several frames, on one sheet in reading order.
    pub frames: Option<Vec<f64>>,
    pub region: Option<Region>,
    /// The picture's longest side, in pixels.
    pub size: Option<f64>,
}

/// A picture, and what is on it.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub width: u32,
    pub height: u32,
    /// Opaque RGBA, 8 bits each.
    pub rgba: Vec<u8>,
    pub frames: Vec<i32>,
    /// Frames in a row of the sheet.
    pub columns: usize,
}

impl Request {
    /// Read a call's parameters (an object, or `null` for none).
    pub fn from_params(params: &Value) -> Result<Self, String> {
        if params.is_null() {
            return Ok(Self::default());
        }
        serde_json::from_value(params.clone()).map_err(|e| format!("render_frame: {e}"))
    }

    /// The frames asked for, checked. `current` is used when none is named.
    pub fn frame_list(&self, current: i32) -> Result<Vec<i32>, String> {
        let asked = match (&self.frames, self.frame) {
            (Some(list), None) if !list.is_empty() => list.clone(),
            (Some(list), Some(_)) if !list.is_empty() => {
                return Err("give \"frame\" or \"frames\", not both".into());
            }
            (_, Some(one)) => vec![one],
            _ => vec![f64::from(current)],
        };
        if asked.len() > MAX_FRAMES {
            return Err(format!("a sheet holds at most {MAX_FRAMES} frames"));
        }
        asked
            .into_iter()
            .map(|f| {
                if f.is_finite() && (0.0..=2_000_000.0).contains(&f) {
                    Ok(f.round() as i32)
                } else {
                    Err("a frame is a whole number from 0".to_owned())
                }
            })
            .collect()
    }

    fn size(&self) -> Result<u32, String> {
        match self.size {
            None => Ok(DEFAULT_SIZE),
            Some(s) if s.is_finite() && s >= 16.0 => Ok((s.round() as u32).min(MAX_SIZE)),
            Some(_) => Err("\"size\" is the picture's longest side, from 16 pixels".into()),
        }
    }
}

/// How the frames are laid out: columns, and the size of one frame's cell.
fn layout(frames: usize, aspect: f32, size: u32) -> (usize, u32, u32) {
    // the column count that leaves the frames largest
    let best = (1..=frames)
        .map(|columns| {
            let rows = frames.div_ceil(columns);
            let width = (size as f32 / columns as f32).min(size as f32 / rows as f32 * aspect);
            (columns, width)
        })
        .fold((1, 0.0f32), |a, b| if b.1 > a.1 { b } else { a });
    let width = best.1.max(1.0);
    (
        best.0,
        (width.round() as u32).max(1),
        ((width / aspect).round() as u32).max(1),
    )
}

/// Render what `request` asks for. `current` is the frame to show when it
/// names none. An error is a sentence the caller can act on.
pub fn take(gpu: &Gpu, doc: &Document, request: &Request, current: i32) -> Result<Snapshot, String> {
    let frames = request.frame_list(current)?;
    let size = request.size()?;
    let page = (doc.width.max(1.0), doc.height.max(1.0));
    let region = match request.region {
        None => Region {
            x: 0.0,
            y: 0.0,
            width: page.0,
            height: page.1,
        },
        Some(r) => on_page(r, page)?,
    };
    let (columns, cell_w, cell_h) = layout(frames.len(), region.width / region.height, size);
    // the whole canvas is rendered large enough for the region to fill its cell
    let limit = MAX_RENDER.min(gpu.device.limits().max_texture_dimension_2d as f32);
    let scale = (cell_w as f32 / region.width).min(limit / page.0.max(page.1));
    let full = (
        ((page.0 * scale).round() as u32).max(1),
        ((page.1 * scale).round() as u32).max(1),
    );
    let rows = frames.len().div_ceil(columns);
    let (width, height) = (cell_w * columns as u32, cell_h * rows as u32);
    let mut rgba = vec![255u8; width as usize * height as usize * 4];
    let mut target = fanimate_render::Offscreen::new(gpu, full.0, full.1);
    for (i, frame) in frames.iter().enumerate() {
        target.draw(gpu, doc, *frame as f32);
        let pixels = target
            .read_rgba(gpu)
            .map_err(|e| format!("the frame could not be rendered: {e}"))?;
        let left = (region.x * scale).round() as u32;
        let top = (region.y * scale).round() as u32;
        let part = image::RgbaImage::from_raw(full.0, full.1, pixels)
            .map(|picture| {
                let w = ((region.width * scale).round() as u32).clamp(1, full.0 - left.min(full.0 - 1));
                let h = ((region.height * scale).round() as u32).clamp(1, full.1 - top.min(full.1 - 1));
                image::imageops::crop_imm(&picture, left.min(full.0 - 1), top.min(full.1 - 1), w, h)
                    .to_image()
            })
            .ok_or("the frame came back in the wrong size")?;
        // a region smaller than the largest render can show is enlarged to its cell
        let part = if part.dimensions() == (cell_w, cell_h) {
            part
        } else {
            image::imageops::resize(&part, cell_w, cell_h, image::imageops::FilterType::Triangle)
        };
        let at = ((i % columns) as u32 * cell_w, (i / columns) as u32 * cell_h);
        lay(&mut rgba, width, &part, at);
        if frames.len() > 1 {
            number(&mut rgba, (width, height), at, *frame);
        }
    }
    Ok(Snapshot {
        width,
        height,
        rgba,
        frames,
        columns,
    })
}

/// A region cut to the canvas.
fn on_page(r: Region, page: (f32, f32)) -> Result<Region, String> {
    if ![r.x, r.y, r.width, r.height].iter().all(|v| v.is_finite()) || r.width < 1.0 || r.height < 1.0 {
        return Err("a region needs x, y, width and height, at least 1 pixel each way".into());
    }
    let (x, y) = (r.x.max(0.0), r.y.max(0.0));
    let (right, bottom) = ((r.x + r.width).min(page.0), (r.y + r.height).min(page.1));
    if right - x < 1.0 || bottom - y < 1.0 {
        return Err(format!(
            "the region is outside the canvas, which is {} by {} pixels",
            page.0, page.1
        ));
    }
    Ok(Region {
        x,
        y,
        width: right - x,
        height: bottom - y,
    })
}

/// Lay a frame on the sheet, over white where the project has no background.
fn lay(sheet: &mut [u8], sheet_width: u32, part: &image::RgbaImage, at: (u32, u32)) {
    for (x, y, pixel) in part.enumerate_pixels() {
        let to = ((at.1 + y) as usize * sheet_width as usize + (at.0 + x) as usize) * 4;
        let alpha = u32::from(pixel[3]);
        for c in 0..3 {
            sheet[to + c] = ((u32::from(pixel[c]) * alpha + 255 * (255 - alpha) + 127) / 255) as u8;
        }
    }
}

/// The digits 0 to 9, three dots wide and five high, one row per 3 bits.
const DIGITS: [u16; 10] = [
    0b111_101_101_101_111,
    0b010_110_010_010_111,
    0b111_001_111_100_111,
    0b111_001_111_001_111,
    0b101_101_111_001_001,
    0b111_100_111_001_111,
    0b111_100_111_101_111,
    0b111_001_010_010_010,
    0b111_101_111_101_111,
    0b111_101_111_001_111,
];

/// Write a frame's number in the corner of its cell, white on a dark plate.
fn number(sheet: &mut [u8], size: (u32, u32), at: (u32, u32), frame: i32) {
    const DOT: u32 = 3;
    let text = frame.to_string();
    let plate = ((text.len() as u32 * 4 + 1) * DOT, 7 * DOT);
    let mut dot = |x: u32, y: u32, shade: u8| {
        let (x, y) = (at.0 + x, at.1 + y);
        if x < size.0 && y < size.1 {
            let to = (y as usize * size.0 as usize + x as usize) * 4;
            sheet[to..to + 3].fill(shade);
        }
    };
    for y in 0..plate.1 {
        for x in 0..plate.0 {
            dot(x, y, 32);
        }
    }
    for (i, c) in text.bytes().enumerate() {
        let bits = DIGITS[usize::from(c.wrapping_sub(b'0')).min(9)];
        for row in 0..5 {
            for column in 0..3 {
                if bits >> (14 - (row * 3 + column)) & 1 == 1 {
                    for y in 0..DOT {
                        for x in 0..DOT {
                            dot((i as u32 * 4 + 1 + column) * DOT + x, (row + 1) * DOT + y, 255);
                        }
                    }
                }
            }
        }
    }
}

impl Snapshot {
    pub fn png(&self) -> Result<Vec<u8>, String> {
        // colour only: the picture is opaque, and three channels are smaller
        let rgb: Vec<u8> = self
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        let mut out = std::io::Cursor::new(Vec::new());
        image::write_buffer_with_format(
            &mut out,
            &rgb,
            self.width,
            self.height,
            image::ExtendedColorType::Rgb8,
            image::ImageFormat::Png,
        )
        .map_err(|e| format!("the picture could not be written: {e}"))?;
        Ok(out.into_inner())
    }

    /// The call's answer: what is on the picture, and the picture itself as
    /// base64 under `image`.
    pub fn to_json(&self) -> Result<Value, String> {
        Ok(json!({
            "frames": self.frames,
            "columns": self.columns,
            "width": self.width,
            "height": self.height,
            "image": {"mime": "image/png", "data": base64(&self.png()?)},
        }))
    }
}

/// Standard base64, with padding.
pub fn base64(bytes: &[u8]) -> String {
    const SET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = u32::from(chunk[0]) << 16
            | u32::from(chunk.get(1).copied().unwrap_or(0)) << 8
            | u32::from(chunk.get(2).copied().unwrap_or(0));
        for i in 0..4 {
            out.push(if i <= chunk.len() {
                char::from(SET[(n >> (18 - 6 * i) & 63) as usize])
            } else {
                '='
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(v: Value) -> Request {
        Request::from_params(&v).unwrap()
    }

    #[test]
    fn frames_are_checked_and_default_to_the_current_one() {
        assert_eq!(request(json!({})).frame_list(7), Ok(vec![7]));
        assert_eq!(request(json!({"frame": 12})).frame_list(7), Ok(vec![12]));
        assert_eq!(request(json!({"frames": [1, 5.0]})).frame_list(7), Ok(vec![1, 5]));
        assert_eq!(request(json!({"frames": []})).frame_list(7), Ok(vec![7]));
        assert!(request(json!({"frame": -1})).frame_list(7).is_err());
        assert!(request(json!({"frame": 1, "frames": [2]})).frame_list(7).is_err());
        assert!(request(json!({"frames": vec![1; 13]})).frame_list(7).is_err());
        assert!(Request::from_params(&json!({"frame": "one"})).is_err());
        assert!(Request::from_params(&Value::Null).is_ok());
    }

    #[test]
    fn sizes_are_bounded() {
        assert_eq!(request(json!({})).size(), Ok(DEFAULT_SIZE));
        assert_eq!(request(json!({"size": 99999})).size(), Ok(MAX_SIZE));
        assert!(request(json!({"size": 0})).size().is_err());
    }

    #[test]
    fn the_layout_keeps_frames_as_large_as_it_can() {
        assert_eq!(layout(1, 16.0 / 9.0, 1024), (1, 1024, 576));
        // tall figures stand in a row, wide pictures stack
        assert_eq!(layout(3, 0.4, 1200).0, 3);
        assert_eq!(layout(2, 3.0, 1200).0, 1);
        for n in 1..=MAX_FRAMES {
            let (columns, w, h) = layout(n, 1.5, 1000);
            assert!(columns as u32 * w <= 1010 && n.div_ceil(columns) as u32 * h <= 1010);
        }
    }

    #[test]
    fn a_region_is_cut_to_the_canvas() {
        let region = |x, y, width, height| Region { x, y, width, height };
        assert_eq!(
            on_page(region(-10.0, 90.0, 60.0, 60.0), (100.0, 100.0)),
            Ok(region(0.0, 90.0, 50.0, 10.0))
        );
        assert!(on_page(region(200.0, 0.0, 10.0, 10.0), (100.0, 100.0)).is_err());
        assert!(on_page(region(0.0, 0.0, 0.0, 10.0), (100.0, 100.0)).is_err());
        assert!(on_page(region(f32::NAN, 0.0, 5.0, 10.0), (100.0, 100.0)).is_err());
    }

    #[test]
    fn base64_is_the_standard_one() {
        for (plain, coded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64(plain.as_bytes()), coded);
        }
        assert_eq!(base64(&[0xfb, 0xff]), "+/8=");
    }

    // Needs a real graphics adapter; Windows only, as the other GPU tests
    // outside fanimate-render are (the Linux runner's software driver).
    #[cfg(windows)]
    #[test]
    fn a_picture_shows_the_frame_a_part_of_it_and_a_numbered_sheet() {
        let Ok(gpu) = Gpu::headless() else {
            eprintln!("no GPU adapter; skipping");
            return;
        };
        let doc = fanimate_core::samples::hello();
        let whole = take(&gpu, &doc, &request(json!({"size": 640})), 0).unwrap();
        assert_eq!((whole.width, whole.height), (640, 360));
        let at = |s: &Snapshot, x: u32, y: u32| {
            let i = ((y * s.width + x) * 4) as usize;
            [s.rgba[i], s.rgba[i + 1], s.rgba[i + 2]]
        };
        // the stem of the F is white, at x = 570 of 1280; the corner is violet
        assert!(at(&whole, 285, 210).iter().all(|c| *c >= 250));
        assert!(at(&whole, 4, 4).iter().all(|c| *c < 80));
        // a region round the stem fills the picture with it
        let region = json!({"region": {"x": 565, "y": 400, "width": 10, "height": 10}, "size": 100});
        let part = take(&gpu, &doc, &request(region), 0).unwrap();
        assert_eq!((part.width, part.height), (100, 100));
        assert!(at(&part, 50, 50).iter().all(|c| *c >= 250));
        // a sheet carries every frame and says which is which
        let sheet = take(&gpu, &doc, &request(json!({"frames": [1, 24], "size": 640})), 0).unwrap();
        assert_eq!(sheet.frames, vec![1, 24]);
        assert_eq!(at(&sheet, 0, 0), [32, 32, 32], "the number's plate");
        let answer = sheet.to_json().unwrap();
        assert_eq!(answer["image"]["mime"], "image/png");
        assert!(answer["image"]["data"].as_str().unwrap().starts_with("iVBOR"));
    }
}
