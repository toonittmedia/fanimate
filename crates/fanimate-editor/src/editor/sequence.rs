//! Importing a picture sequence: numbered PNG or JPEG files as one switch
//! layer that shows one picture a frame.
//!
//! A switch layer of image layers needs nothing new from the file format,
//! the renderer or the exporters, and its keys can be moved to retime it.
//! The numbers in the file names place the pictures, so a missing number
//! holds the picture before it.

use std::collections::HashSet;

use fanimate_core::anim::Key;
use fanimate_core::{Frame, Image, Interpolation, LayerId, LayerKind, Vec2};

use super::{Editor, StatusKind, labelled};

/// The most pictures one sequence holds.
pub const MAX_SEQUENCE_PICTURES: usize = 2000;
/// The most bytes of picture files one sequence adds to a project.
pub const MAX_SEQUENCE_BYTES: u64 = 512 * 1024 * 1024;

/// One picture of a sequence, already read from disk.
pub struct SequencePicture {
    /// The file's name, with or without its folders.
    pub name: String,
    pub bytes: Vec<u8>,
    /// Width and height in pixels.
    pub size: [u32; 2],
}

/// The parts of a numbered file name: `walk_0012.png` is `walk_`, 12 and
/// `png`. `None` when the name does not end in a number.
pub fn numbered(name: &str) -> Option<(&str, u64, &str)> {
    let file = super::import::file_name(name);
    let (stem, ext) = file.rsplit_once('.')?;
    let before = stem.trim_end_matches(|c: char| c.is_ascii_digit());
    let digits = &stem[before.len()..];
    Some((before, digits.parse().ok()?, ext))
}

impl Editor {
    /// Add `pictures` as a switch layer, centred, starting on the current
    /// frame. A project that ends sooner is lengthened. One undo step.
    pub fn import_sequence(&mut self, mut pictures: Vec<SequencePicture>) -> Result<LayerId, String> {
        if pictures.is_empty() {
            return Err("there are no pictures in the sequence".into());
        }
        if pictures.len() > MAX_SEQUENCE_PICTURES {
            return Err(format!(
                "a sequence holds at most {MAX_SEQUENCE_PICTURES} pictures"
            ));
        }
        if pictures.iter().map(|p| p.bytes.len() as u64).sum::<u64>() > MAX_SEQUENCE_BYTES {
            return Err("these pictures are over 512 MB together. Make a video of them instead".into());
        }
        // by number where there is one, so 2 comes before 10
        pictures.sort_by_cached_key(|p| {
            let number = numbered(&p.name).map_or(u64::MAX, |n| n.1);
            (number, super::import::file_name(&p.name).to_owned())
        });
        let numbers: Vec<Option<u64>> = pictures.iter().map(|p| numbered(&p.name).map(|n| n.1)).collect();
        // offsets from the first picture: the file numbers when every file
        // has its own and they are not far apart, else one after another
        let by_number = numbers.iter().all(Option::is_some)
            && numbers.windows(2).all(|w| w[0] < w[1])
            && numbers
                .last()
                .and_then(|l| Some((*l)? - numbers[0]?))
                .is_some_and(|span| span < 4 * MAX_SEQUENCE_PICTURES as u64);
        let offsets: Vec<Frame> = (0..pictures.len())
            .map(|i| match (by_number, numbers[i], numbers[0]) {
                (true, Some(n), Some(first)) => (n - first) as Frame,
                _ => i as Frame,
            })
            .collect();

        let first_name = super::import::stem(&pictures[0].name);
        let prefix = numbered(&pictures[0].name)
            .map(|n| n.0.trim_end_matches(['_', '-', '.', ' ']))
            .filter(|p| !p.is_empty())
            .map_or(first_name, str::to_owned);

        self.checkpoint("Import picture sequence");
        let start = self.current_frame().max(self.doc.start);
        let page = self.doc.size();
        let mut names = HashSet::new();
        let mut children = Vec::with_capacity(pictures.len());
        let mut switch = Vec::with_capacity(pictures.len());
        let count = pictures.len();
        for (picture, offset) in pictures.into_iter().zip(&offsets) {
            let stem = super::import::stem(&picture.name);
            let mut name = stem.clone();
            let mut n = 2;
            // a switch names its children, so each name is its own
            while !names.insert(name.to_ascii_lowercase()) {
                name = format!("{stem} {n}");
                n += 1;
            }
            let jpeg = picture.bytes.starts_with(&[0xFF, 0xD8]);
            let size = Vec2::new(picture.size[0] as f32, picture.size[1] as f32);
            let media = self.store_media(picture.bytes, if jpeg { "jpg" } else { "png" });
            let mut child = labelled(
                self.doc
                    .new_layer(name.clone(), LayerKind::Image(Image::new(media, size.x, size.y))),
            );
            child.transform.position.base = (page - size) / 2.0;
            children.push(child);
            switch.push(Key {
                frame: start.saturating_add(*offset),
                value: name,
                interp: Interpolation::default(),
            });
        }
        // the last child is the one shown before the first key, so the first
        // picture goes last: it is also the top of the list
        children.reverse();
        let last = switch.last().map_or(start, |k| k.frame);
        let layer = labelled(self.doc.new_layer(prefix, LayerKind::Switch { children, switch }));
        let id = layer.id;
        self.place_imported(layer);
        // hundreds of rows would bury every other layer
        self.collapsed.insert(id);
        let mut message = format!("Imported {count} pictures");
        if last > self.doc.end {
            self.doc.end = last;
            message.push_str(&format!(". The timeline now ends at frame {last}"));
        }
        self.set_status(StatusKind::Success, message);
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Action;
    use fanimate_core::scene::switch_choice;
    use fanimate_core::{Document, LayerKind};

    fn picture(name: &str, shade: u8) -> SequencePicture {
        let img = image::RgbaImage::from_pixel(4, 2, image::Rgba([shade, 0, 0, 255]));
        let mut bytes = Vec::new();
        img.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        SequencePicture {
            name: format!("C:\\shots\\{name}"),
            bytes,
            size: [4, 2],
        }
    }

    #[test]
    fn names_with_numbers_are_read_and_others_are_not() {
        assert_eq!(numbered("a/b/walk_0012.png"), Some(("walk_", 12, "png")));
        assert_eq!(numbered("7.jpg"), Some(("", 7, "jpg")));
        assert_eq!(numbered("walk.png"), None);
        assert_eq!(numbered("walk12"), None);
        // too long to be a frame number: not a panic
        assert_eq!(numbered("a99999999999999999999999.png"), None);
    }

    #[test]
    fn pictures_show_on_the_frames_their_numbers_say_and_undo_as_one() {
        let mut ed = Editor::new(Document::new("t", 100.0, 100.0, 24.0));
        ed.doc.end = 3;
        // out of order, and number 3 is missing
        let id = ed
            .import_sequence(vec![
                picture("run_10.png", 3),
                picture("run_2.png", 2),
                picture("run_1.png", 1),
            ])
            .unwrap();
        let layer = ed.doc.find(id).unwrap();
        assert_eq!(layer.name, "run");
        let LayerKind::Switch { children, switch } = &layer.kind else {
            panic!("a switch layer")
        };
        let shown = |f: f32| {
            children[switch_choice(children, switch, f).unwrap()]
                .name
                .as_str()
        };
        assert_eq!(shown(0.0), "run_1");
        assert_eq!(shown(1.0), "run_1");
        assert_eq!(shown(2.0), "run_2");
        assert_eq!(shown(9.0), "run_2", "a gap holds the picture before it");
        assert_eq!(shown(10.0), "run_10");
        assert_eq!(ed.doc.end, 10);
        assert_eq!(
            children.last().unwrap().transform.position.base,
            Vec2::new(48.0, 49.0)
        );
        ed.run(Action::Undo);
        assert!(ed.doc.layers.is_empty() && ed.doc.media.is_empty() == ed.doc.layers.is_empty());
        assert_eq!(ed.doc.end, 3);
    }

    #[test]
    fn names_without_numbers_go_one_after_another_and_an_empty_list_is_refused() {
        let mut ed = Editor::new(Document::new("t", 100.0, 100.0, 24.0));
        assert!(ed.import_sequence(Vec::new()).is_err());
        assert!(!ed.dirty);
        let id = ed
            .import_sequence(vec![picture("b.png", 2), picture("a.png", 1)])
            .unwrap();
        let LayerKind::Switch { switch, .. } = &ed.doc.find(id).unwrap().kind else {
            panic!("a switch layer")
        };
        let keys: Vec<_> = switch.iter().map(|k| (k.frame, k.value.as_str())).collect();
        assert_eq!(keys, [(1, "a"), (2, "b")]);
    }
}
