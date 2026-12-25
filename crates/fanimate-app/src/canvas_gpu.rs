//! Renders the document into a texture that egui shows as the canvas.
//!
//! The canvas uses the same `fanimate-render` renderer as export, on the
//! same wgpu device as the UI. egui samples native textures as
//! `Rgba8Unorm`; we render through an `Rgba8UnormSrgb` view of the same
//! texture so colours are encoded exactly as in an exported PNG.

use eframe::egui;
use eframe::egui_wgpu::RenderState;
use fanimate_core::eval::Evaluator;
use fanimate_core::{Affine2, Document, DrawItem, LayerId, LayerKind, Shape};
use fanimate_export::video::player::Player;
use fanimate_render::{Mesh, RenderTarget, Renderer, Tessellator, View};

/// How strongly the light table shows layers other than the selection.
const LIGHT_TABLE_FADE: f32 = 0.25;

const SAMPLE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const RENDER_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

struct Target {
    texture: wgpu::Texture,
    render_view: wgpu::TextureView,
    id: egui::TextureId,
    size: [u32; 2],
}

/// Other frames shown faintly around the current one (onion skin), and
/// layers faded back (light table). On the canvas only, never in renders.
#[derive(Clone, Debug, Default)]
pub struct Overlays {
    /// (frame, tint colour, opacity) for each onion skin, drawn in order
    /// under the current frame.
    pub onion: Vec<(f32, fanimate_core::Color, f32)>,
    /// Layers the onion skins show; `None` for all.
    pub onion_layers: Option<Vec<LayerId>>,
    /// With the light table on, the layers kept at full strength; others
    /// are faded.
    pub light_table: Option<Vec<LayerId>>,
    /// Layers to see inside their switch layers (see `Evaluator::peek`).
    pub peek: Vec<LayerId>,
    /// Show the canvas as the document's camera sees it.
    pub camera: bool,
    /// The view's turn about its centre, applied to everything drawn (identity when upright).
    pub turn: Affine2,
}

pub struct CanvasGpu {
    renderer: Renderer,
    /// Frames of the video layers, read from their proxies.
    pub player: Option<std::sync::Arc<Player>>,
    target: Option<Target>,
    evaluator: Evaluator,
    tess: Tessellator,
    mesh: Mesh,
    /// Time spent evaluating and tessellating the last frame.
    pub cpu_time: std::time::Duration,
    pub shapes: usize,
}

/// How many frames before the last one a loop's first video frames are read.
const LOOP_WARNING: i32 = 12;

/// A size a texture can have. A window stretched past what the graphics card
/// can draw (another program can ask for any size, and several screens can be
/// joined into one) would otherwise end the program.
fn fit(size: [u32; 2], most: u32) -> [u32; 2] {
    size.map(|side| side.clamp(1, most.max(1)))
}

impl CanvasGpu {
    pub fn new(rs: &RenderState) -> Self {
        Self {
            renderer: Renderer::new(&rs.device, &rs.queue, RENDER_FORMAT, 4),
            player: None,
            target: None,
            evaluator: Evaluator::default(),
            tess: Tessellator::new(),
            mesh: Mesh::new(),
            cpu_time: Default::default(),
            shapes: 0,
        }
    }

    /// Draw `doc` at `frame` into a `size`-pixel texture and return its id.
    /// `extra` (the brush stroke being drawn, in document space) goes on
    /// top, through the same renderer, so the preview is exactly the result.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        rs: &RenderState,
        doc: &Document,
        frame: f32,
        size: [u32; 2],
        view: &View,
        pasteboard: fanimate_core::Color,
        extra: Option<&Shape>,
        overlays: &Overlays,
    ) -> egui::TextureId {
        let size = fit(size, rs.device.limits().max_texture_dimension_2d);
        if self.target.as_ref().is_none_or(|t| t.size != size) {
            self.recreate(rs, size);
        }
        let target = self.target.as_ref().expect("created above");

        let started = std::time::Instant::now();
        let mut items = Vec::new();
        self.evaluator.camera = overlays.camera;
        self.evaluator.peek.clone_from(&overlays.peek);
        self.evaluator.evaluate_into(doc, frame, &mut items);
        // video layers show what has been decoded; one still on its way
        // leaves the last picture up, and a repaint follows it
        if let Some(player) = &self.player {
            player.begin();
            let mut clips = Vec::new();
            for item in &items {
                if let Some(shot) = item.image.as_ref().and_then(|i| i.video) {
                    clips.push(item.layer);
                    if let Some(p) = player.frame(shot.fingerprint, f64::from(shot.seconds)) {
                        self.renderer.set_video(
                            &rs.device, &rs.queue, item.layer, p.serial, p.width, p.height, &p.rgba,
                        );
                    }
                }
            }
            self.renderer.retain_videos(&clips);
            // the first frames again, before playback loops back to them
            if frame > (doc.end - LOOP_WARNING) as f32 {
                doc.walk(|l| {
                    if let LayerKind::Video(v) = &l.kind
                        && let Some(seconds) = v.time_at(doc.start as f32, doc.fps)
                    {
                        player.expect(&v.fingerprint, f64::from(seconds));
                    }
                });
            }
        }
        let turn = overlays.turn;
        if let Some(shape) = extra {
            items.push(DrawItem {
                layer: LayerId(0),
                index: 0,
                shape: std::borrow::Cow::Borrowed(shape),
                part: None,
                image: None,
                transform: Affine2::IDENTITY,
                opacity: 1.0,
                scope: fanimate_core::ROOT_SCOPE,
                ink: fanimate_core::Ink::Over,
            });
        }
        // a turned view turns the picture, never the document
        if turn != Affine2::IDENTITY {
            for item in &mut items {
                item.transform = turn * item.transform;
            }
        }
        if let Some(keep) = &overlays.light_table {
            for item in &mut items {
                if !keep.iter().any(|k| doc.is_within(item.layer, *k)) {
                    item.opacity *= LIGHT_TABLE_FADE;
                }
            }
        }
        self.tess.clear(&mut self.mesh);
        self.tess.tolerance = 0.25 / view.zoom.max(0.01);
        let camera = if overlays.camera {
            fanimate_core::camera_at(doc, frame).unwrap_or(Affine2::IDENTITY)
        } else {
            Affine2::IDENTITY
        };
        self.tess.canvas_through(doc, &mut self.mesh, turn * camera);
        // onion skins under the current frame, each in its tint
        let mut onion = Evaluator::default();
        for &(at, tint, opacity) in &overlays.onion {
            let mut skin = Vec::new();
            onion.evaluate_into(doc, at, &mut skin);
            // a clip has one picture at a time, so it has no ghosts
            skin.retain(|i| i.image.as_ref().is_none_or(|m| m.video.is_none()));
            skin.retain(|i| {
                overlays
                    .onion_layers
                    .as_ref()
                    .is_none_or(|ls| ls.iter().any(|l| doc.is_within(i.layer, *l)))
            });
            // ghosts are drawn plain: the mask layers are left out, and the
            // rest are not clipped or mixed
            fanimate_core::eval::flatten_scopes(&mut skin, &onion.scopes);
            for item in &mut skin {
                item.opacity *= opacity;
                item.transform = turn * item.transform;
            }
            self.tess.tint = Some(tint);
            self.tess.draw_items(&skin, &mut self.mesh);
        }
        self.tess.tint = None;
        self.tess.draw_items(&items, &mut self.mesh);
        self.cpu_time = started.elapsed();
        self.shapes = items.len();

        self.renderer.render(
            &rs.device,
            &rs.queue,
            RenderTarget {
                view: &target.render_view,
                size: (size[0], size[1]),
            },
            view,
            &self.mesh,
            &self.tess.runs,
            self.tess.composition(&self.evaluator.scopes),
            &doc.media,
            pasteboard,
        );
        target.id
    }

    /// The colour shown at pixel (`x`, `y`) of the canvas picture, as it was last
    /// drawn: sRGB bytes, straight alpha. Used by the pipette, so it sees what
    /// the artist sees (images, blends, masks). `None` off the picture or when
    /// the GPU cannot give it back.
    pub fn pixel(&self, rs: &RenderState, x: u32, y: u32) -> Option<[u8; 4]> {
        let target = self.target.as_ref()?;
        if x >= target.size[0] || y >= target.size[1] {
            return None;
        }
        // a texel is 4 bytes; a copy row must be padded to 256
        let buffer = rs.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fanimate pipette"),
            size: u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = rs.device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &target.texture,
                mip_level: 0,
                origin: wgpu::Origin3d { x, y, z: 0 },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        rs.queue.submit([encoder.finish()]);
        let (tx, rx) = std::sync::mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, .., move |r| {
            let _ = tx.send(r);
        });
        rs.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        rx.recv().ok()?.ok()?;
        let data = buffer.get_mapped_range(..).ok()?;
        let px = [data[0], data[1], data[2], data[3]];
        drop(data);
        buffer.unmap();
        Some(px)
    }

    fn recreate(&mut self, rs: &RenderState, size: [u32; 2]) {
        let mut egui_renderer = rs.renderer.write();
        if let Some(old) = self.target.take() {
            egui_renderer.free_texture(&old.id);
            old.texture.destroy();
        }
        let texture = rs.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("fanimate canvas"),
            size: wgpu::Extent3d {
                width: size[0],
                height: size[1],
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: SAMPLE_FORMAT,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[RENDER_FORMAT],
        });
        let render_view = texture.create_view(&wgpu::TextureViewDescriptor {
            format: Some(RENDER_FORMAT),
            ..Default::default()
        });
        let sample_view = texture.create_view(&Default::default());
        let id = egui_renderer.register_native_texture(&rs.device, &sample_view, wgpu::FilterMode::Linear);
        self.target = Some(Target {
            texture,
            render_view,
            id,
            size,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_canvas_is_never_larger_than_the_graphics_card_allows() {
        assert_eq!(fit([1366, 65195], 8192), [1366, 8192]);
        assert_eq!(fit([0, 0], 8192), [1, 1]);
        assert_eq!(fit([800, 600], 8192), [800, 600]);
    }
}
