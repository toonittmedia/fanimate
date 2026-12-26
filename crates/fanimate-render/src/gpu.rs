//! The wgpu pipeline that draws tessellated meshes.

use std::collections::HashMap;

use fanimate_core::{Color, Media, Vec2};

mod compose;

pub use compose::Composition;

use crate::tess::{Mesh, RAMP_LEN, Run, Vertex};

const SHADER: &str = r#"
struct Globals {
    scale: vec2<f32>,
    offset: vec2<f32>,
};
@group(0) @binding(0) var<uniform> g: Globals;

@group(1) @binding(0) var tex: texture_2d<f32>;
@group(1) @binding(1) var samp: sampler;

// a gradient, or a kind of 0 for flat colour and pictures (see `Ramp` in tess.rs)
struct Ramp {
    kind: vec4<f32>,
    focus: vec4<f32>,
    colors: array<vec4<f32>, 32>,
    places: array<vec4<f32>, 8>,
};
@group(2) @binding(0) var<uniform> ramp: Ramp;

struct VOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
};

@vertex
fn vs(@location(0) p: vec2<f32>, @location(1) c: vec4<f32>, @location(2) uv: vec2<f32>) -> VOut {
    var o: VOut;
    o.pos = vec4<f32>(p * g.scale + g.offset, 0.0, 1.0);
    o.color = c;
    o.uv = uv;
    return o;
}

fn place(i: i32) -> f32 {
    return ramp.places[i / 4][i % 4];
}

// the gradient's colour at p, a point in its own space: linear light, premultiplied
fn gradient(p: vec2<f32>) -> vec4<f32> {
    var t = p.x;
    if (ramp.kind.x > 1.5) {
        // how far p is from the focus to the circle's edge, going through p
        let f = ramp.focus.xy;
        let d = p - f;
        let b = dot(f, d);
        let c = 1.0 - dot(f, f);
        t = (b + sqrt(max(b * b + dot(d, d) * c, 0.0))) / c;
    }
    if (ramp.kind.y > 1.5) {
        t = fract(t);
    } else if (ramp.kind.y > 0.5) {
        t = 1.0 - abs(t - 2.0 * floor(t / 2.0) - 1.0);
    }
    var c = ramp.colors[0];
    let n = i32(ramp.kind.z);
    for (var i = 1; i < n; i++) {
        let a = place(i - 1);
        let b = place(i);
        if (t >= b) {
            c = ramp.colors[i];
            continue;
        }
        if (t > a) {
            c = mix(ramp.colors[i - 1], ramp.colors[i], (t - a) / (b - a));
        }
        break;
    }
    // colours mix in sRGB, as in SVG, and are blended in linear light
    let s = max(c.rgb, vec3<f32>(0.0));
    let lin = select(pow((s + 0.055) / 1.055, vec3<f32>(2.4)), s / 12.92, s <= vec3<f32>(0.04045));
    return vec4<f32>(lin * c.a, c.a);
}

@fragment
fn fs(i: VOut) -> @location(0) vec4<f32> {
    // flat colour samples a white pixel; pictures are straight alpha
    let t = textureSample(tex, samp, i.uv);
    if (ramp.kind.x > 0.5) {
        return gradient(i.uv) * i.color;
    }
    return vec4<f32>(t.rgb * t.a, t.a) * i.color;
}
"#;

/// Maps document coordinates to clip space: `clip = doc * scale + offset`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub scale: Vec2,
    pub offset: Vec2,
    /// Target pixels per document unit; use for tessellation tolerance.
    pub zoom: f32,
}

impl View {
    /// Fit a document of `doc_size` centred in a `target` of pixels, with
    /// `margin` pixels of pasteboard around it.
    pub fn fit(doc_size: Vec2, target: (u32, u32), margin: f32) -> Self {
        let t = Vec2::new(target.0.max(1) as f32, target.1.max(1) as f32);
        let avail = (t - Vec2::splat(2.0 * margin)).max(Vec2::ONE);
        let zoom = (avail / doc_size.max(Vec2::ONE)).min_element();
        Self::centered(doc_size, t, zoom)
    }

    /// Document centred in the target at an exact zoom.
    pub fn centered(doc_size: Vec2, target: Vec2, zoom: f32) -> Self {
        Self::looking_at(doc_size / 2.0, target, zoom)
    }

    /// The document point `center` in the middle of the target, at `zoom`
    /// target pixels per document unit. This is how the canvas pans.
    pub fn looking_at(center: Vec2, target: Vec2, zoom: f32) -> Self {
        // y points down in documents and up in clip space
        let scale = Vec2::new(2.0 * zoom / target.x.max(1.0), -2.0 * zoom / target.y.max(1.0));
        let offset = -center * scale;
        Self { scale, offset, zoom }
    }
}

/// A texture to draw into, with its size in pixels.
#[derive(Clone, Copy)]
pub struct RenderTarget<'a> {
    pub view: &'a wgpu::TextureView,
    pub size: (u32, u32),
}

/// A video layer's picture on the graphics card.
struct VideoTexture {
    texture: wgpu::Texture,
    group: wgpu::BindGroup,
    /// Which picture it holds.
    serial: usize,
}

pub struct Renderer {
    format: wgpu::TextureFormat,
    sample_count: u32,
    shader: wgpu::ShaderModule,
    pipeline_layout: wgpu::PipelineLayout,
    pipeline: wgpu::RenderPipeline,
    /// What frames that use compositing need, made the first time one does.
    compositor: Option<compose::Compositor>,
    globals: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    vertices: wgpu::Buffer,
    indices: wgpu::Buffer,
    msaa: Option<(wgpu::TextureView, (u32, u32))>,
    texture_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    /// A white pixel, for flat colour.
    white: wgpu::BindGroup,
    /// A grey pixel, shown for a picture that is missing or unreadable.
    missing: wgpu::BindGroup,
    /// Uploaded pictures by media name, with the bytes they came from so a
    /// changed file is uploaded again.
    textures: HashMap<String, Picture>,
    /// Bytes of picture textures held, and a count of frames drawn, so the
    /// pictures a sequence has moved past can be let go.
    picture_bytes: u64,
    drawn: u64,
    /// One picture for each video layer, overwritten as the clip moves on.
    videos: HashMap<String, VideoTexture>,
    ramp_layout: wgpu::BindGroupLayout,
    /// The frame's gradients, [`RAMP_STRIDE`] bytes apart. The first is none
    /// at all, for flat colour and pictures.
    ramps: wgpu::Buffer,
    ramp_group: wgpu::BindGroup,
    /// Which of them each run of the frame uses.
    ramp_of_run: Vec<u32>,
}

/// The bytes of one gradient, and how far apart they are in the buffer (a
/// multiple of 256, the most a graphics card may ask for).
const RAMP_BYTES: usize = RAMP_LEN * 16;
const RAMP_STRIDE: usize = RAMP_BYTES.next_multiple_of(256);

impl Renderer {
    /// `format` is the target texture format; `sample_count` is 1 or 4.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        sample_count: u32,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("fanimate shapes"),
            source: wgpu::ShaderSource::Wgsl(SHADER.into()),
        });
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fanimate globals"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fanimate globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fanimate globals"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            }],
        });
        let texture_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fanimate picture"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("fanimate picture"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let ramp_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fanimate gradient"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: std::num::NonZeroU64::new(RAMP_BYTES as u64),
                },
                count: None,
            }],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("fanimate shapes"),
            bind_group_layouts: &[Some(&layout), Some(&texture_layout), Some(&ramp_layout)],
            immediate_size: 0,
        });
        let pipeline = create_scene_pipeline(
            device,
            &shader,
            &pipeline_layout,
            format,
            sample_count,
            wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            "fanimate shapes",
        );

        // new buffers are all zeros, so the first gradient is already none
        let ramps = empty_buffer(device, wgpu::BufferUsages::UNIFORM);
        let ramp_group = ramp_bind_group(device, &ramp_layout, &ramps);
        let pixel = |rgba: [u8; 4]| texture_bind_group(device, queue, &texture_layout, &sampler, 1, 1, &rgba);
        Self {
            format,
            sample_count,
            shader,
            pipeline_layout,
            pipeline,
            compositor: None,
            globals,
            bind_group,
            vertices: empty_buffer(device, wgpu::BufferUsages::VERTEX),
            indices: empty_buffer(device, wgpu::BufferUsages::INDEX),
            msaa: None,
            white: pixel([255; 4]),
            missing: pixel([128, 128, 128, 160]),
            texture_layout,
            sampler,
            textures: HashMap::new(),
            picture_bytes: 0,
            drawn: 0,
            videos: HashMap::new(),
            ramp_layout,
            ramps,
            ramp_group,
            ramp_of_run: Vec::new(),
        }
    }

    /// Upload the gradients of `runs` for this frame.
    fn upload_ramps(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, runs: &[Run]) {
        self.ramp_of_run.clear();
        let mut bytes = Vec::new();
        for run in runs {
            let at = match &run.ramp {
                None => 0,
                Some(ramp) => {
                    bytes.resize(bytes.len().next_multiple_of(RAMP_STRIDE).max(RAMP_STRIDE), 0);
                    let at = bytes.len() / RAMP_STRIDE;
                    bytes.extend_from_slice(bytemuck::cast_slice(ramp.as_slice()));
                    at as u32
                }
            };
            self.ramp_of_run.push(at);
        }
        let before = self.ramps.size();
        upload(
            device,
            queue,
            &mut self.ramps,
            wgpu::BufferUsages::UNIFORM,
            &bytes,
        );
        if self.ramps.size() != before {
            self.ramp_group = ramp_bind_group(device, &self.ramp_layout, &self.ramps);
        }
    }

    /// Give video layer `layer` its picture: `width` by `height` straight
    /// RGBA pixels. `serial` says which picture it is, so the same one is
    /// not sent again; the texture is reused while the size stays.
    #[allow(clippy::too_many_arguments)]
    pub fn set_video(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layer: fanimate_core::LayerId,
        serial: usize,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) {
        let most = device.limits().max_texture_dimension_2d;
        if width == 0
            || height == 0
            || width > most
            || height > most
            || rgba.len() != width as usize * height as usize * 4
        {
            return;
        }
        let name = crate::tess::video_name(layer);
        let have = self.videos.get_mut(&name);
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let layout = wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        };
        if let Some(v) = have
            && v.texture.size() == size
        {
            if v.serial != serial {
                queue.write_texture(v.texture.as_image_copy(), rgba, layout, size);
                v.serial = serial;
            }
            return;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("fanimate video"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(texture.as_image_copy(), rgba, layout, size);
        let group = bind_texture(device, &self.texture_layout, &self.sampler, &texture);
        self.videos.insert(
            name,
            VideoTexture {
                texture,
                group,
                serial,
            },
        );
    }

    /// Free the pictures of video layers that are not in `keep`.
    pub fn retain_videos(&mut self, keep: &[fanimate_core::LayerId]) {
        if !self.videos.is_empty() {
            self.videos
                .retain(|name, _| keep.iter().any(|l| *name == crate::tess::video_name(*l)));
        }
    }

    /// Bytes of graphics memory the video pictures take.
    pub fn video_memory(&self) -> u64 {
        self.videos
            .values()
            .map(|v| u64::from(v.texture.width()) * u64::from(v.texture.height()) * 4)
            .sum()
    }

    /// The bind group for picture `name`, uploading it on first use.
    fn texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        media: &Media,
        name: &str,
    ) -> &wgpu::BindGroup {
        let Some(file) = media.get(name) else {
            return &self.missing;
        };
        let fresh = self.textures.get_mut(name).is_some_and(|p| {
            p.used = self.drawn;
            std::sync::Arc::ptr_eq(&p.file, file)
        });
        if !fresh {
            match image::load_from_memory(&file.bytes) {
                Ok(mut img) => {
                    // a panorama can be wider than a texture: draw it smaller
                    let most = device.limits().max_texture_dimension_2d;
                    if img.width() > most || img.height() > most {
                        img = img.thumbnail(most, most);
                    }
                    let rgba = img.to_rgba8();
                    let group = texture_bind_group(
                        device,
                        queue,
                        &self.texture_layout,
                        &self.sampler,
                        rgba.width(),
                        rgba.height(),
                        rgba.as_raw(),
                    );
                    let picture = Picture {
                        file: file.clone(),
                        group,
                        bytes: rgba.as_raw().len() as u64,
                        used: self.drawn,
                    };
                    self.picture_bytes += picture.bytes;
                    if let Some(old) = self.textures.insert(name.to_owned(), picture) {
                        self.picture_bytes -= old.bytes;
                    }
                }
                Err(e) => {
                    log::warn!("picture {name} could not be read: {e}");
                    return &self.missing;
                }
            }
        }
        &self.textures[name].group
    }

    /// Let go of the pictures used longest ago until what is held fits the
    /// budget. Those of the frame being drawn stay.
    fn trim_pictures(&mut self) {
        while self.picture_bytes > PICTURE_BUDGET {
            let oldest = self
                .textures
                .iter()
                .filter(|(_, p)| p.used < self.drawn)
                .min_by_key(|(_, p)| p.used)
                .map(|(name, _)| name.clone());
            let Some(old) = oldest.and_then(|name| self.textures.remove(&name)) else {
                break;
            };
            self.picture_bytes -= old.bytes;
        }
    }

    /// Draw `mesh` into `target`, clearing it to `clear`. `runs` say which
    /// triangles show which picture from `media`.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: RenderTarget<'_>,
        view: &View,
        mesh: &Mesh,
        runs: &[Run],
        composition: Composition<'_>,
        media: &Media,
        clear: Color,
    ) {
        // a picture the project no longer holds (a painted tile that was replaced) is dropped,
        // so painting does not fill the graphics memory with old versions
        if self.textures.len() > media.len() {
            self.textures.retain(|name, _| media.contains_key(name));
            self.picture_bytes = self.textures.values().map(|p| p.bytes).sum();
        }
        self.drawn += 1;
        // upload any new pictures before the pass borrows the cache
        for run in runs {
            if let Some(name) = &run.media {
                self.texture(device, queue, media, name);
            }
        }
        self.trim_pictures();
        self.upload_ramps(device, queue, runs);
        let RenderTarget { view: target, size } = target;
        let g = [view.scale.x, view.scale.y, view.offset.x, view.offset.y];
        queue.write_buffer(&self.globals, 0, bytemuck::cast_slice(&g));
        upload(
            device,
            queue,
            &mut self.vertices,
            wgpu::BufferUsages::VERTEX,
            bytemuck::cast_slice(&mesh.vertices),
        );
        upload(
            device,
            queue,
            &mut self.indices,
            wgpu::BufferUsages::INDEX,
            bytemuck::cast_slice(&mesh.indices),
        );

        if self.sample_count > 1 && self.msaa.as_ref().is_none_or(|(_, s)| *s != size) {
            {
                let tex = device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("fanimate msaa"),
                    size: wgpu::Extent3d {
                        width: size.0.max(1),
                        height: size.1.max(1),
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: self.sample_count,
                    dimension: wgpu::TextureDimension::D2,
                    format: self.format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                    view_formats: &[],
                });
                self.msaa = Some((tex.create_view(&Default::default()), size));
            }
        }
        // a frame that uses masks, clips, blend modes or flattened groups draws
        // its scopes one by one; one that does not is a single pass
        if composition.scopes.len() > 1 {
            self.render_composed(
                device,
                queue,
                RenderTarget { view: target, size },
                composition,
                runs,
                media,
                clear,
            );
            return;
        }
        let (color_view, resolve) = if self.sample_count > 1 {
            (&self.msaa.as_ref().expect("created above").0, Some(target))
        } else {
            (target, None)
        };

        let c = clear.to_linear_premultiplied();
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("fanimate frame"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("fanimate shapes"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: color_view,
                    depth_slice: None,
                    resolve_target: resolve,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: c[0] as f64,
                            g: c[1] as f64,
                            b: c[2] as f64,
                            a: c[3] as f64,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            if !mesh.indices.is_empty() {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, &self.bind_group, &[]);
                pass.set_vertex_buffer(0, self.vertices.slice(..));
                pass.set_index_buffer(self.indices.slice(..), wgpu::IndexFormat::Uint32);
                self.draw_range(&mut pass, runs, media, 0, mesh.indices.len() as u32);
            }
        }
        queue.submit([encoder.finish()]);
    }
}

fn ramp_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    ramps: &wgpu::Buffer,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("fanimate gradient"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: ramps,
                offset: 0,
                size: std::num::NonZeroU64::new(RAMP_BYTES as u64),
            }),
        }],
    })
}

/// The pipeline that draws the mesh's triangles, laying them down with `blend`.
fn create_scene_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    format: wgpu::TextureFormat,
    sample_count: u32,
    blend: wgpu::BlendState,
    label: &str,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[Some(wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<Vertex>() as u64,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x4, 2 => Float32x2],
            })],
        },
        primitive: wgpu::PrimitiveState::default(),
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: sample_count,
            ..Default::default()
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend: Some(blend),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

/// A texture of `width` by `height` RGBA8 sRGB pixels, ready to sample.
fn texture_bind_group(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> wgpu::BindGroup {
    let size = wgpu::Extent3d {
        width: width.max(1),
        height: height.max(1),
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("fanimate picture"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let layout_info = wgpu::TexelCopyBufferLayout {
        offset: 0,
        bytes_per_row: Some(4 * size.width),
        rows_per_image: Some(size.height),
    };
    let copy = wgpu::TexelCopyTextureInfo {
        texture: &texture,
        mip_level: 0,
        origin: wgpu::Origin3d::ZERO,
        aspect: wgpu::TextureAspect::All,
    };
    queue.write_texture(copy, rgba, layout_info, size);
    bind_texture(device, layout, sampler, &texture)
}

fn bind_texture(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    texture: &wgpu::Texture,
) -> wgpu::BindGroup {
    let view = texture.create_view(&Default::default());
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("fanimate picture"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    })
}

fn empty_buffer(device: &wgpu::Device, usage: wgpu::BufferUsages) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("fanimate mesh"),
        size: 4096,
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

/// Write `data` into `buf`, growing it (to the next power of two) if needed.
/// An uploaded picture.
struct Picture {
    /// The bytes it came from, so a changed file is uploaded again.
    file: std::sync::Arc<fanimate_core::MediaFile>,
    group: wgpu::BindGroup,
    bytes: u64,
    /// The last frame that drew it.
    used: u64,
}

/// How much picture texture is kept before old pictures are let go: about
/// forty-five full HD pictures, far more than a frame shows.
const PICTURE_BUDGET: u64 = 384 * 1024 * 1024;

fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    buf: &mut wgpu::Buffer,
    usage: wgpu::BufferUsages,
    data: &[u8],
) {
    if data.is_empty() {
        return;
    }
    if (data.len() as u64) > buf.size() {
        let size = (data.len() as u64).next_power_of_two();
        *buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fanimate mesh"),
            size,
            usage: usage | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
    }
    // write_buffer needs a multiple of 4 bytes; f32 and u32 data always is
    queue.write_buffer(buf, 0, data);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fit_centres_and_flips_y() {
        let v = View::fit(Vec2::new(100.0, 50.0), (200, 100), 0.0);
        assert_eq!(v.zoom, 2.0);
        let clip = |p: Vec2| p * v.scale + v.offset;
        assert!(clip(Vec2::ZERO).abs_diff_eq(Vec2::new(-1.0, 1.0), 1e-6));
        assert!(clip(Vec2::new(100.0, 50.0)).abs_diff_eq(Vec2::new(1.0, -1.0), 1e-6));
    }

    #[test]
    fn fit_letterboxes_tall_targets() {
        let v = View::fit(Vec2::new(100.0, 100.0), (400, 200), 0.0);
        assert_eq!(v.zoom, 2.0);
        let clip = |p: Vec2| p * v.scale + v.offset;
        // 200 px wide square in a 400 px target spans clip x -0.5..0.5
        assert!(clip(Vec2::ZERO).abs_diff_eq(Vec2::new(-0.5, 1.0), 1e-6));
    }
}
