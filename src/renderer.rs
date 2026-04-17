use std::collections::{HashMap, HashSet};
use std::mem;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use fontdb::{Database, Family, Query, Stretch, Style, Weight};
use swash::scale::image::Image;
use swash::scale::{Render, ScaleContext, Source, StrikeWith};
use swash::{FontRef, GlyphId};
use wgpu::util::DeviceExt;
use winit::window::Window;

use crate::config::Config;
use crate::terminal::{Color, TerminalSnapshot};

const ATLAS_WIDTH: u32 = 2048;
const ATLAS_HEIGHT: u32 = 2048;
const ATLAS_PADDING: u32 = 1;

pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surf_config: wgpu::SurfaceConfiguration,
    bg_color: wgpu::Color,
    screen_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    background_pipeline: wgpu::RenderPipeline,
    glyph_pipeline: wgpu::RenderPipeline,
    glyph_texture: wgpu::Texture,
    atlas: GlyphAtlas,
    fonts: Vec<LoadedFont>,
    glyph_cache: HashMap<GlyphKey, CachedGlyph>,
    font_lookup: HashMap<char, usize>,
    scale_context: ScaleContext,
    font_size: f32,
    scale_factor: f32,
    cell_width: f32,
    line_height: f32,
    baseline: f32,
}

impl Renderer {
    pub async fn new(window: Arc<Window>, app_config: &Config) -> Self {
        let size = window.inner_size();
        let scale_factor = window.scale_factor() as f32;
        let instance = wgpu::Instance::default();
        let surface = instance.create_surface(window).unwrap();
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
            .unwrap();
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default(), None)
            .await
            .unwrap();

        let caps = surface.get_capabilities(&adapter);
        let format = caps.formats.iter().copied().find(|candidate| candidate.is_srgb()).unwrap_or(caps.formats[0]);
        let present_mode = if caps.present_modes.contains(&wgpu::PresentMode::Mailbox) {
            wgpu::PresentMode::Mailbox
        } else if caps.present_modes.contains(&wgpu::PresentMode::Immediate) {
            wgpu::PresentMode::Immediate
        } else {
            wgpu::PresentMode::Fifo
        };

        let surf_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width,
            height: size.height,
            present_mode,
            desired_maximum_frame_latency: 1,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: vec![],
        };
        surface.configure(&device, &surf_config);

        let glyph_texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyph-atlas"),
            size: wgpu::Extent3d { width: ATLAS_WIDTH, height: ATLAS_HEIGHT, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let glyph_view = glyph_texture.create_view(&wgpu::TextureViewDescriptor::default());
        let glyph_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("glyph-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let screen_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("screen-uniform"),
            contents: bytemuck::cast_slice(&[[surf_config.width as f32, surf_config.height as f32, 0.0, 0.0]]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("renderer-bind-group-layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("renderer-bind-group"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: screen_buffer.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&glyph_view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&glyph_sampler) },
            ],
        });

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("renderer-shader"),
            source: wgpu::ShaderSource::Wgsl(RENDER_SHADER.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("renderer-pipeline-layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        let background_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("background-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("bg_vs"),
                buffers: &[background_instance_layout()],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("bg_fs"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let glyph_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("glyph-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("glyph_vs"),
                buffers: &[glyph_instance_layout()],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("glyph_fs"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let fonts = load_fonts(app_config);
        let mut renderer = Self {
            surface,
            device,
            queue,
            surf_config,
            bg_color: app_config.bg_color(),
            screen_buffer,
            bind_group,
            background_pipeline,
            glyph_pipeline,
            glyph_texture,
            atlas: GlyphAtlas::default(),
            fonts,
            glyph_cache: HashMap::new(),
            font_lookup: HashMap::new(),
            scale_context: ScaleContext::new(),
            font_size: 0.0,
            scale_factor,
            cell_width: 0.0,
            line_height: 0.0,
            baseline: 0.0,
        };
        renderer.rebuild_metrics(app_config);
        renderer
    }

    pub fn reconfigure(&mut self, width: u32, height: u32, scale_factor: f32) {
        if width == 0 || height == 0 {
            return;
        }

        let scale_changed = (self.scale_factor - scale_factor).abs() > f32::EPSILON;
        self.scale_factor = scale_factor;
        if scale_changed {
            self.rebuild_metrics_from_current();
            self.reset_glyph_cache();
        }

        self.surf_config.width = width;
        self.surf_config.height = height;
        self.surface.configure(&self.device, &self.surf_config);
        self.queue.write_buffer(
            &self.screen_buffer,
            0,
            bytemuck::cast_slice(&[[width as f32, height as f32, 0.0, 0.0]]),
        );
    }

    pub fn terminal_size(&self) -> (usize, usize) {
        let cols = (self.surf_config.width as f32 / self.cell_width) as usize;
        let rows = (self.surf_config.height as f32 / self.line_height) as usize;
        (cols.max(1), rows.max(1))
    }

    pub fn render(&mut self, terminal: &TerminalSnapshot) {
        let frame = match self.surface.get_current_texture() {
            Ok(frame) => frame,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                self.surface.configure(&self.device, &self.surf_config);
                return;
            }
            Err(wgpu::SurfaceError::Timeout) => return,
            Err(wgpu::SurfaceError::OutOfMemory) => panic!("wgpu surface out of memory"),
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());

        let (backgrounds, glyphs) = self.build_instances(terminal);
        let background_buffer = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("background-instance-buffer"),
            contents: bytemuck::cast_slice(&backgrounds),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let glyph_buffer = self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("glyph-instance-buffer"),
            contents: bytemuck::cast_slice(&glyphs),
            usage: wgpu::BufferUsages::VERTEX,
        });

        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("terminal-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(self.bg_color),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_bind_group(0, &self.bind_group, &[]);

            if !backgrounds.is_empty() {
                pass.set_pipeline(&self.background_pipeline);
                pass.set_vertex_buffer(0, background_buffer.slice(..));
                pass.draw(0..6, 0..backgrounds.len() as u32);
            }

            if !glyphs.is_empty() {
                pass.set_pipeline(&self.glyph_pipeline);
                pass.set_vertex_buffer(0, glyph_buffer.slice(..));
                pass.draw(0..6, 0..glyphs.len() as u32);
            }
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        frame.present();
    }

    fn build_instances(&mut self, terminal: &TerminalSnapshot) -> (Vec<BackgroundInstance>, Vec<GlyphInstance>) {
        let mut backgrounds = Vec::with_capacity(terminal.rows.saturating_mul(terminal.cols));
        for (row_index, row) in terminal.cells.iter().enumerate() {
            for (column_index, cell) in row.iter().enumerate() {
                backgrounds.push(BackgroundInstance {
                    rect: [
                        column_index as f32 * self.cell_width,
                        row_index as f32 * self.line_height,
                        self.cell_width,
                        self.line_height,
                    ],
                    color: color_to_f32(cell.bg),
                });
            }
        }

        let mut glyphs = Vec::new();
        for (row_index, row) in terminal.cells.iter().enumerate() {
            for (column_index, cell) in row.iter().enumerate() {
                if cell.c == ' ' {
                    continue;
                }
                if let Some(cached) = self.cached_glyph(cell.c) {
                    let cell_x = column_index as f32 * self.cell_width;
                    let cell_y = row_index as f32 * self.line_height;
                    glyphs.push(GlyphInstance {
                        rect: [
                            cell_x + cached.left,
                            cell_y + self.baseline - cached.top,
                            cached.width,
                            cached.height,
                        ],
                        uv: cached.uv,
                        color: color_to_f32(cell.fg),
                    });
                }
            }
        }

        (backgrounds, glyphs)
    }

    fn cached_glyph(&mut self, character: char) -> Option<CachedGlyph> {
        let key = self.resolve_glyph_key(character)?;
        if let Some(cached) = self.glyph_cache.get(&key).copied() {
            return Some(cached);
        }

        let cached = self.rasterize_glyph(key)?;
        self.glyph_cache.insert(key, cached);
        self.glyph_cache.get(&key).copied()
    }

    fn resolve_glyph_key(&mut self, character: char) -> Option<GlyphKey> {
        if let Some(font_index) = self.font_lookup.get(&character).copied() {
            let glyph_id = self.glyph_id(font_index, character)?;
            return Some(GlyphKey { font_index, glyph_id });
        }

        let resolved = self
            .fonts
            .iter()
            .enumerate()
            .find_map(|(font_index, _)| self.glyph_id(font_index, character).map(|glyph_id| (font_index, glyph_id)))
            .or_else(|| self.resolve_fallback_glyph())?;

        self.font_lookup.insert(character, resolved.0);
        Some(GlyphKey { font_index: resolved.0, glyph_id: resolved.1 })
    }

    fn resolve_fallback_glyph(&self) -> Option<(usize, GlyphId)> {
        self.fonts
            .iter()
            .enumerate()
            .find_map(|(font_index, _)| self.glyph_id(font_index, '?').map(|glyph_id| (font_index, glyph_id)))
    }

    fn glyph_id(&self, font_index: usize, character: char) -> Option<GlyphId> {
        let font = self.fonts.get(font_index)?.font_ref()?;
        let glyph_id = font.charmap().map(character);
        (glyph_id != 0).then_some(glyph_id)
    }

    fn rasterize_glyph(&mut self, key: GlyphKey) -> Option<CachedGlyph> {
        let font = self.fonts.get(key.font_index)?.font_ref()?;
        let mut scaler = self.scale_context.builder(font).size(self.font_size).hint(true).build();
        let image = Render::new(&[
            Source::ColorOutline(0),
            Source::ColorBitmap(StrikeWith::BestFit),
            Source::Outline,
        ])
        .render(&mut scaler, key.glyph_id)?;

        if image.placement.width == 0 || image.placement.height == 0 {
            return None;
        }

        let allocation = self
            .atlas
            .allocate(image.placement.width, image.placement.height)
            .or_else(|| {
                self.reset_glyph_cache();
                self.atlas.allocate(image.placement.width, image.placement.height)
            })?;
        upload_mask(&self.queue, &self.glyph_texture, allocation, &image);

        Some(CachedGlyph {
            left: image.placement.left as f32,
            top: image.placement.top as f32,
            width: image.placement.width as f32,
            height: image.placement.height as f32,
            uv: self.atlas.uv_rect(allocation, image.placement.width, image.placement.height),
        })
    }

    fn rebuild_metrics(&mut self, app_config: &Config) {
        self.font_size = app_config.font.size * self.scale_factor;
        self.rebuild_metrics_from_current();
    }

    fn rebuild_metrics_from_current(&mut self) {
        let primary_font = self.fonts.first().and_then(LoadedFont::font_ref).expect("primary font not found");
        let font_metrics = primary_font.metrics(&[]).scale(self.font_size);
        let glyph_metrics = primary_font.glyph_metrics(&[]).scale(self.font_size);
        let probe = primary_font.charmap().map('M');
        let advance = glyph_metrics.advance_width(probe);
        self.cell_width = advance.ceil().max(1.0);
        self.line_height = (font_metrics.ascent - font_metrics.descent + font_metrics.leading).ceil().max(1.0);
        self.baseline = font_metrics.ascent.ceil().max(1.0);
    }

    fn reset_glyph_cache(&mut self) {
        self.glyph_cache.clear();
        self.font_lookup.clear();
        self.atlas.reset();
    }
}

#[derive(Clone)]
struct LoadedFont {
    data: Arc<dyn AsRef<[u8]> + Send + Sync>,
    face_index: usize,
}

impl LoadedFont {
    fn font_ref(&self) -> Option<FontRef<'_>> {
        FontRef::from_index(self.data.as_ref().as_ref(), self.face_index)
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
struct GlyphKey {
    font_index: usize,
    glyph_id: GlyphId,
}

#[derive(Clone, Copy)]
struct CachedGlyph {
    left: f32,
    top: f32,
    width: f32,
    height: f32,
    uv: [f32; 4],
}

#[derive(Default)]
struct GlyphAtlas {
    cursor_x: u32,
    cursor_y: u32,
    row_height: u32,
}

impl GlyphAtlas {
    fn allocate(&mut self, width: u32, height: u32) -> Option<(u32, u32)> {
        let padded_width = width + ATLAS_PADDING * 2;
        let padded_height = height + ATLAS_PADDING * 2;
        if padded_width > ATLAS_WIDTH || padded_height > ATLAS_HEIGHT {
            return None;
        }

        if self.cursor_x + padded_width > ATLAS_WIDTH {
            self.cursor_x = 0;
            self.cursor_y += self.row_height;
            self.row_height = 0;
        }

        if self.cursor_y + padded_height > ATLAS_HEIGHT {
            return None;
        }

        let x = self.cursor_x + ATLAS_PADDING;
        let y = self.cursor_y + ATLAS_PADDING;
        self.cursor_x += padded_width;
        self.row_height = self.row_height.max(padded_height);
        Some((x, y))
    }

    fn uv_rect(&self, allocation: (u32, u32), width: u32, height: u32) -> [f32; 4] {
        let (x, y) = allocation;
        [
            x as f32 / ATLAS_WIDTH as f32,
            y as f32 / ATLAS_HEIGHT as f32,
            (x + width) as f32 / ATLAS_WIDTH as f32,
            (y + height) as f32 / ATLAS_HEIGHT as f32,
        ]
    }

    fn reset(&mut self) {
        self.cursor_x = 0;
        self.cursor_y = 0;
        self.row_height = 0;
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BackgroundInstance {
    rect: [f32; 4],
    color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GlyphInstance {
    rect: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
}

fn background_instance_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: mem::size_of::<BackgroundInstance>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x4,
            },
            wgpu::VertexAttribute {
                offset: mem::size_of::<[f32; 4]>() as u64,
                shader_location: 1,
                format: wgpu::VertexFormat::Float32x4,
            },
        ],
    }
}

fn glyph_instance_layout() -> wgpu::VertexBufferLayout<'static> {
    wgpu::VertexBufferLayout {
        array_stride: mem::size_of::<GlyphInstance>() as u64,
        step_mode: wgpu::VertexStepMode::Instance,
        attributes: &[
            wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x4,
            },
            wgpu::VertexAttribute {
                offset: mem::size_of::<[f32; 4]>() as u64,
                shader_location: 1,
                format: wgpu::VertexFormat::Float32x4,
            },
            wgpu::VertexAttribute {
                offset: (mem::size_of::<[f32; 4]>() * 2) as u64,
                shader_location: 2,
                format: wgpu::VertexFormat::Float32x4,
            },
        ],
    }
}

fn load_fonts(app_config: &Config) -> Vec<LoadedFont> {
    let mut database = Database::new();
    database.load_system_fonts();
    // Only override the monospace family for actual font names, not CSS generic names.
    // Passing a generic name like "monospace" to set_monospace_family breaks fontdb's
    // internal resolution because it looks for a font literally named "monospace".
    match app_config.font.primary.as_str() {
        "serif" | "sans-serif" | "cursive" | "fantasy" | "monospace" => {}
        name => database.set_monospace_family(name),
    }

    let mut resolved = Vec::new();
    let mut seen = HashSet::new();
    let families = std::iter::once(app_config.font.primary.as_str())
        .chain(app_config.font.fallback.iter().map(String::as_str))
        .chain(std::iter::once("monospace"))
        .collect::<Vec<_>>();

    for family_name in families {
        let Some(face_id) = query_font_id(&database, family_name) else {
            continue;
        };
        if !seen.insert(face_id) {
            continue;
        }
        let Some((data, face_index)) = (unsafe { database.make_shared_face_data(face_id) }) else {
            continue;
        };
        resolved.push(LoadedFont { data, face_index: face_index as usize });
    }

    resolved
}

fn query_font_id(database: &Database, family_name: &str) -> Option<fontdb::ID> {
    let family = match family_name {
        "serif" => Family::Serif,
        "sans-serif" => Family::SansSerif,
        "cursive" => Family::Cursive,
        "fantasy" => Family::Fantasy,
        "monospace" => Family::Monospace,
        _ => Family::Name(family_name),
    };
    database.query(&Query {
        families: &[family],
        weight: Weight::NORMAL,
        stretch: Stretch::Normal,
        style: Style::Normal,
    })
}

fn upload_mask(queue: &wgpu::Queue, texture: &wgpu::Texture, allocation: (u32, u32), image: &Image) {
    queue.write_texture(
        wgpu::ImageCopyTexture {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d { x: allocation.0, y: allocation.1, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        &image.data,
        wgpu::ImageDataLayout {
            offset: 0,
            bytes_per_row: Some(image.placement.width),
            rows_per_image: Some(image.placement.height),
        },
        wgpu::Extent3d {
            width: image.placement.width,
            height: image.placement.height,
            depth_or_array_layers: 1,
        },
    );
}

fn color_to_f32(color: Color) -> [f32; 4] {
    [
        color.r as f32 / 255.0,
        color.g as f32 / 255.0,
        color.b as f32 / 255.0,
        1.0,
    ]
}

const RENDER_SHADER: &str = r#"
struct Screen {
    size: vec4<f32>,
};

@group(0) @binding(0)
var<uniform> screen: Screen;

@group(0) @binding(1)
var glyph_texture: texture_2d<f32>;

@group(0) @binding(2)
var glyph_sampler: sampler;

struct BackgroundIn {
    @location(0) rect: vec4<f32>,
    @location(1) color: vec4<f32>,
};

struct GlyphIn {
    @location(0) rect: vec4<f32>,
    @location(1) uv: vec4<f32>,
    @location(2) color: vec4<f32>,
};

struct VertexOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

fn quad_vertex(vertex_index: u32) -> vec2<f32> {
    switch vertex_index {
        case 0u { return vec2<f32>(0.0, 0.0); }
        case 1u { return vec2<f32>(1.0, 0.0); }
        case 2u { return vec2<f32>(0.0, 1.0); }
        case 3u { return vec2<f32>(0.0, 1.0); }
        case 4u { return vec2<f32>(1.0, 0.0); }
        default { return vec2<f32>(1.0, 1.0); }
    }
}

fn to_ndc(pixel: vec2<f32>) -> vec2<f32> {
    return vec2<f32>(
        (pixel.x / screen.size.x) * 2.0 - 1.0,
        1.0 - (pixel.y / screen.size.y) * 2.0
    );
}

@vertex
fn bg_vs(@builtin(vertex_index) vertex_index: u32, instance: BackgroundIn) -> VertexOut {
    let quad = quad_vertex(vertex_index);
    let pixel = instance.rect.xy + quad * instance.rect.zw;
    var out: VertexOut;
    out.position = vec4<f32>(to_ndc(pixel), 0.0, 1.0);
    out.uv = quad;
    out.color = instance.color;
    return out;
}

@fragment
fn bg_fs(in: VertexOut) -> @location(0) vec4<f32> {
    return in.color;
}

@vertex
fn glyph_vs(@builtin(vertex_index) vertex_index: u32, instance: GlyphIn) -> VertexOut {
    let quad = quad_vertex(vertex_index);
    let pixel = instance.rect.xy + quad * instance.rect.zw;
    let uv = mix(instance.uv.xy, instance.uv.zw, quad);
    var out: VertexOut;
    out.position = vec4<f32>(to_ndc(pixel), 0.0, 1.0);
    out.uv = uv;
    out.color = instance.color;
    return out;
}

@fragment
fn glyph_fs(in: VertexOut) -> @location(0) vec4<f32> {
    let alpha = textureSample(glyph_texture, glyph_sampler, in.uv).r;
    return vec4<f32>(in.color.rgb, in.color.a * alpha);
}
"#;
