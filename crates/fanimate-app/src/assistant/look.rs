//! Pictures of the project for the Assistant and other agents
//! (`render_frame`), rendered on a thread of their own.
//!
//! The window hands over a copy of the document and carries on; the thread
//! opens one graphics device when the first picture is asked for and keeps
//! it, so later ones are quick and the canvas never waits.

use std::sync::Arc;
use std::sync::mpsc::{self, Sender};

use eframe::egui::ColorImage;
use fanimate_core::Document;
use fanimate_export::snapshot::{self, Request, Snapshot};
use fanimate_render::Gpu;

/// What to do with a picture, run on the painter's thread.
type Deliver = Box<dyn FnOnce(Result<Snapshot, String>) + Send>;

/// What the thread does with its graphics device (or why there is none).
type Task = Box<dyn FnOnce(&Result<Gpu, String>) + Send>;

/// A picture for the panel: the small copy it shows, and a larger one as a
/// PNG, to preview.
pub struct Drawn {
    pub small: ColorImage,
    pub full: Arc<[u8]>,
}

/// A frame before and after some changes.
pub struct Compared {
    pub frame: i32,
    pub before: Drawn,
    pub after: Drawn,
}

/// The last of the frames given that looks clearly different in the two
/// documents (at least half as different as the one that changed most), so a
/// movement is shown where it ends up. None when they all look the same.
fn compare(gpu: &Gpu, before: &Document, after: &Document, frames: &[i32]) -> Option<Compared> {
    let request = Request {
        size: Some(f64::from(THUMB)),
        ..Request::default()
    };
    let mut drawn = Vec::with_capacity(frames.len());
    for &frame in frames {
        let old = snapshot::take(gpu, before, &request, frame).ok()?;
        let new = snapshot::take(gpu, after, &request, frame).ok()?;
        drawn.push((difference(&old, &new), frame, old, new));
    }
    let most = drawn.iter().map(|d| d.0).max().filter(|most| *most > 0)?;
    let (_, frame, old, new) = drawn
        .into_iter()
        .filter(|d| d.0 >= most.div_ceil(2))
        .max_by_key(|d| d.1)?;
    // the one frame that is shown is drawn again, large enough to preview
    let request = Request {
        size: Some(f64::from(FULL)),
        ..Request::default()
    };
    let large = |doc, small: &Snapshot| {
        let large = snapshot::take(gpu, doc, &request, frame).ok()?;
        Some(Drawn {
            small: self::small(small)?,
            full: full(&large)?,
        })
    };
    Some(Compared {
        frame,
        before: large(before, &old)?,
        after: large(after, &new)?,
    })
}

fn difference(a: &Snapshot, b: &Snapshot) -> u64 {
    if (a.width, a.height) != (b.width, b.height) {
        return u64::MAX;
    }
    a.rgba
        .iter()
        .zip(&b.rgba)
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum()
}

/// The widest a picture is in the transcript, in pixels.
const THUMB: u32 = 320;

/// The longest side of the copy kept to preview, in pixels.
const FULL: u32 = 1280;

/// The copies of a picture the panel keeps.
pub fn thumbnail(picture: &Snapshot) -> Option<Drawn> {
    Some(Drawn {
        small: small(picture)?,
        full: full(picture)?,
    })
}

/// A PNG of the picture, no longer than [`FULL`] on a side.
fn full(picture: &Snapshot) -> Option<Arc<[u8]>> {
    let image = image::RgbaImage::from_raw(picture.width, picture.height, picture.rgba.clone())?;
    let mut image = image::DynamicImage::from(image);
    if picture.width.max(picture.height) > FULL {
        image = image.thumbnail(FULL, FULL);
    }
    let mut out = std::io::Cursor::new(Vec::new());
    image.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner().into())
}

/// A small copy of a picture, to show beside the step that asked for it.
fn small(picture: &Snapshot) -> Option<ColorImage> {
    let full = image::RgbaImage::from_raw(picture.width, picture.height, picture.rgba.clone())?;
    let (width, height) = (picture.width.max(1), picture.height.max(1));
    let to = [THUMB.min(width), (height * THUMB.min(width) / width).max(1)];
    let small = image::imageops::thumbnail(&full, to[0], to[1]);
    Some(ColorImage::from_rgba_unmultiplied(
        [to[0] as usize, to[1] as usize],
        small.as_raw(),
    ))
}

/// The thread that draws. It starts with the first picture and ends when
/// this is dropped.
#[derive(Default)]
pub struct Painter {
    tasks: Option<Sender<Task>>,
}

impl Painter {
    pub fn draw(&mut self, doc: Document, request: Request, current: i32, deliver: Deliver) {
        self.run(Box::new(move |gpu| {
            deliver(
                gpu.as_ref()
                    .map_err(Clone::clone)
                    .and_then(|gpu| snapshot::take(gpu, &doc, &request, current)),
            );
        }));
    }

    /// Draw a frame that changed between two documents.
    pub fn compare(
        &mut self,
        before: Document,
        after: Document,
        frames: Vec<i32>,
        deliver: Box<dyn FnOnce(Option<Compared>) + Send>,
    ) {
        self.run(Box::new(move |gpu| {
            deliver(
                gpu.as_ref()
                    .ok()
                    .and_then(|gpu| compare(gpu, &before, &after, &frames)),
            );
        }));
    }

    fn run(&mut self, task: Task) {
        let task = match &self.tasks {
            None => task,
            Some(tasks) => match tasks.send(task) {
                Ok(()) => return,
                // the thread is gone (a driver fault): start another
                Err(unsent) => unsent.0,
            },
        };
        let (tx, rx) = mpsc::channel::<Task>();
        let started = std::thread::Builder::new()
            .name("fanimate-look".into())
            .spawn(move || {
                let gpu =
                    Gpu::headless().map_err(|e| format!("there is no graphics adapter to render with: {e}"));
                while let Ok(task) = rx.recv() {
                    task(&gpu);
                }
            });
        match started {
            Ok(_) => {
                // the receiver is alive: the thread has just started with it
                let _ = tx.send(task);
                self.tasks = Some(tx);
            }
            Err(e) => task(&Err(format!("could not start drawing: {e}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_frame_that_clearly_changed_is_shown() {
        use fanimate_core::Color;
        let Ok(gpu) = Gpu::headless() else {
            return;
        };
        let before = Document::new("Test", 200.0, 100.0, 24.0);
        let mut after = before.clone();
        after.background = Color::rgb(1.0, 0.0, 0.0);
        let shown = compare(&gpu, &before, &after, &[1, 5]).expect("a difference");
        assert_eq!(shown.frame, 5);
        assert_ne!(shown.before.small.pixels[0], shown.after.small.pixels[0]);
        assert!(compare(&gpu, &before, &before, &[1]).is_none());
    }

    #[test]
    fn a_thumbnail_keeps_the_shape_and_never_grows() {
        let picture = |width: u32, height: u32| Snapshot {
            width,
            height,
            rgba: vec![255; (width * height * 4) as usize],
            frames: vec![1],
            columns: 1,
            trails: Default::default(),
        };
        assert_eq!(small(&picture(1024, 1280)).unwrap().size, [320, 400]);
        assert_eq!(small(&picture(100, 50)).unwrap().size, [100, 50]);
        assert_eq!(small(&picture(2000, 1)).unwrap().size, [320, 1]);
        let kept = thumbnail(&picture(2048, 1024)).unwrap().full;
        let kept = image::load_from_memory(&kept).unwrap();
        assert_eq!((kept.width(), kept.height()), (1280, 640), "large, within reason");
    }
}
