//! The large view of a picture in the Assistant: it fits the window, steps
//! through the pictures of the same message, and closes with Esc, a click
//! outside it or its close button.

use std::sync::Arc;

use eframe::egui::{self, Id, Key, Modifiers, RichText};

use crate::icons::{self, Icon};
use crate::theme::Palette;

/// A picture of the panel: the small copy it shows, and the whole one, kept
/// compressed so that a long chat stays small in memory.
#[derive(Clone)]
pub struct Picture {
    pub small: egui::TextureHandle,
    pub full: Arc<[u8]>,
}

/// A picture to look at, with what it is called.
pub type Named = (String, Arc<[u8]>);

pub struct Preview {
    pictures: Vec<Named>,
    at: usize,
    /// The picture decoded for the screen, and which one it is.
    shown: Option<(usize, Option<egui::TextureHandle>)>,
}

impl Preview {
    /// Look at picture `at` of these. None when there is no such picture.
    pub fn new(pictures: Vec<Named>, at: usize) -> Option<Self> {
        (at < pictures.len()).then_some(Self {
            pictures,
            at,
            shown: None,
        })
    }

    /// Go to the next picture, or with -1 the one before, round to the other end.
    pub fn step(&mut self, by: isize) {
        let count = self.pictures.len() as isize;
        self.at = (self.at as isize + by).rem_euclid(count) as usize;
    }

    fn texture(&mut self, ctx: &egui::Context) -> Option<egui::TextureHandle> {
        if self.shown.as_ref().is_none_or(|(at, _)| *at != self.at) {
            // no wider than a texture: a larger one ends the program
            let most = ctx.input(|i| i.max_texture_side).min(4096) as u32;
            let texture = image::load_from_memory(&self.pictures[self.at].1)
                .ok()
                .map(|mut image| {
                    if image.width() > most || image.height() > most {
                        image = image.thumbnail(most, most);
                    }
                    let image = image.into_rgba8();
                    let size = [image.width() as usize, image.height() as usize];
                    ctx.load_texture(
                        "assistant-preview",
                        egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw()),
                        egui::TextureOptions::LINEAR,
                    )
                });
            self.shown = Some((self.at, texture));
        }
        self.shown.as_ref().and_then(|(_, texture)| texture.clone())
    }

    /// Draw it over the window. False once it was closed.
    pub fn show(&mut self, ctx: &egui::Context, p: &Palette) -> bool {
        // the keys are the preview's while it is up, not the message box's
        if let Some(focused) = ctx.memory(|m| m.focused()) {
            ctx.memory_mut(|m| m.surrender_focus(focused));
        }
        let many = self.pictures.len() > 1;
        let (close, back, next) = ctx.input_mut(|i| {
            let mut key = |key| i.consume_key(Modifiers::NONE, key);
            (key(Key::Escape), key(Key::ArrowLeft), key(Key::ArrowRight))
        });
        if close {
            return false;
        }
        if back {
            self.step(-1);
        }
        if next {
            self.step(1);
        }
        let texture = self.texture(ctx);
        let room = (ctx.content_rect().size() - egui::vec2(80.0, 120.0)).max(egui::vec2(1.0, 1.0));
        let mut open = true;
        let modal = egui::Modal::new(Id::new("assistant-preview")).show(ctx, |ui| {
            let size = texture.as_ref().map_or(egui::vec2(320.0, 40.0), |texture| {
                let size = texture.size_vec2();
                // small ones are enlarged a little, not into a blur
                size * (room.x / size.x).min(room.y / size.y).min(2.0)
            });
            let width = size.x.max(280.0);
            ui.set_width(width);
            ui.horizontal(|ui| {
                // the buttons first, so a long title is cut and not them
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let button =
                        icons::button(ui, Icon::Close, 24.0, false, false).on_hover_text("Close (Esc)");
                    button.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::WidgetType::Button, true, "Close the preview")
                    });
                    if button.clicked() {
                        open = false;
                    }
                    if many {
                        if ui.button("Next").clicked() {
                            self.step(1);
                        }
                        if ui.button("Previous").clicked() {
                            self.step(-1);
                        }
                        let count = format!("{} of {}", self.at + 1, self.pictures.len());
                        ui.label(RichText::new(count).color(p.text_muted));
                    }
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let title = RichText::new(&self.pictures[self.at].0).color(p.text);
                        ui.add(egui::Label::new(title).truncate())
                            .on_hover_text(&self.pictures[self.at].0);
                    });
                });
            });
            ui.add_space(6.0);
            ui.vertical_centered(|ui| match &texture {
                Some(texture) => {
                    ui.add(egui::Image::new((texture.id(), size)));
                }
                None => {
                    ui.label("The picture could not be shown.");
                }
            });
        });
        open && !modal.backdrop_response.clicked()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pictures(count: usize) -> Vec<Named> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(4, 4)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        let bytes: Arc<[u8]> = bytes.into_inner().into();
        (0..count)
            .map(|i| (format!("Picture {i}"), bytes.clone()))
            .collect()
    }

    /// One frame with the preview up. False once it closed.
    fn frame(ctx: &egui::Context, preview: &mut Preview, events: Vec<egui::Event>) -> bool {
        let p = Palette::of(crate::theme::Theme::StudioGrey);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            events,
            ..Default::default()
        };
        let mut open = true;
        let mut out = ctx.run_ui(input, |ui| open = preview.show(ui.ctx(), &p));
        out.textures_delta.clear();
        open
    }

    fn key(key: Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        }
    }

    fn click(at: egui::Pos2) -> [Vec<egui::Event>; 3] {
        let button = |pressed| egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Modifiers::NONE,
        };
        [
            vec![egui::Event::PointerMoved(at)],
            vec![button(true)],
            vec![button(false)],
        ]
    }

    #[test]
    fn it_opens_on_the_picture_asked_for_and_steps_round() {
        assert!(Preview::new(Vec::new(), 0).is_none());
        assert!(Preview::new(pictures(2), 2).is_none());
        let ctx = egui::Context::default();
        let mut preview = Preview::new(pictures(3), 2).unwrap();
        assert!(frame(&ctx, &mut preview, Vec::new()));
        assert!(frame(&ctx, &mut preview, vec![key(Key::ArrowRight)]));
        assert_eq!(preview.at, 0, "round to the first");
        assert!(frame(&ctx, &mut preview, vec![key(Key::ArrowLeft)]));
        assert_eq!(preview.at, 2);
    }

    #[test]
    fn esc_and_a_click_outside_close_it_and_a_click_inside_does_not() {
        let ctx = egui::Context::default();
        let mut preview = Preview::new(pictures(1), 0).unwrap();
        frame(&ctx, &mut preview, Vec::new());
        assert!(!frame(&ctx, &mut preview, vec![key(Key::Escape)]));
        for (at, stays) in [(egui::pos2(400.0, 300.0), true), (egui::pos2(5.0, 5.0), false)] {
            let mut preview = Preview::new(pictures(1), 0).unwrap();
            // a modal takes a frame or two to know where it is
            frame(&ctx, &mut preview, Vec::new());
            frame(&ctx, &mut preview, Vec::new());
            let open = click(at)
                .into_iter()
                .all(|events| frame(&ctx, &mut preview, events));
            assert_eq!(open, stays, "{at:?}");
        }
    }
}
