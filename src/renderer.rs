use glyphon::{
    Attrs, Buffer, Cache, Color as GColor, Family, FontSystem, Metrics, Resolution, Shaping,
    SwashCache, TextArea, TextAtlas, TextBounds, TextRenderer, Viewport,
};
use std::sync::Arc;
use wgpu::MultisampleState;
use winit::window::Window;

use crate::config::Config;
use crate::terminal::TerminalState;

const FONT_SIZE: f32 = 14.0;
const LINE_HEIGHT: f32 = FONT_SIZE * 1.5;

pub struct Renderer {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    surf_config: wgpu::SurfaceConfiguration,
    font_system: FontSystem,
    swash_cache: SwashCache,
    atlas: TextAtlas,
    text_renderer: TextRenderer,
    viewport: Viewport,
    bg_color: wgpu::Color,
}

impl Renderer {
    pub async fn new(window: Arc<Window>, app_config: &Config) -> Self {
        let size = window.inner_size();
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
        let format = caps.formats.iter().copied().find(|f| f.is_srgb()).unwrap_or(caps.formats[0]);

        let surf_config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width,
            height: size.height,
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: 2,
            alpha_mode: wgpu::CompositeAlphaMode::Auto,
            view_formats: vec![],
        };
        surface.configure(&device, &surf_config);

        let cache = Cache::new(&device);
        let viewport = Viewport::new(&device, &cache);
        let font_system = FontSystem::new();
        let swash_cache = SwashCache::new();
        let mut atlas = TextAtlas::new(&device, &queue, &cache, format);
        let text_renderer = TextRenderer::new(&mut atlas, &device, MultisampleState::default(), None);

        Self {
            surface,
            device,
            queue,
            surf_config,
            font_system,
            swash_cache,
            atlas,
            text_renderer,
            viewport,
            bg_color: app_config.bg_color(),
        }
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.surf_config.width = width;
            self.surf_config.height = height;
            self.surface.configure(&self.device, &self.surf_config);
        }
    }

    pub fn terminal_size(&self) -> (usize, usize) {
        let cols = (self.surf_config.width as f32 / (FONT_SIZE * 0.6)) as usize;
        let rows = (self.surf_config.height as f32 / LINE_HEIGHT) as usize;
        (cols.max(1), rows.max(1))
    }

    pub fn render(&mut self, terminal: &TerminalState) {
        let frame = match self.surface.get_current_texture() {
            Ok(f) => f,
            Err(_) => return,
        };
        let view = frame.texture.create_view(&wgpu::TextureViewDescriptor::default());

        self.viewport.update(
            &self.queue,
            Resolution { width: self.surf_config.width, height: self.surf_config.height },
        );

        let buffers = self.build_buffers(terminal);
        let text_areas = make_text_areas(&buffers, terminal, self.surf_config.width, self.surf_config.height);

        self.text_renderer
            .prepare(
                &self.device,
                &self.queue,
                &mut self.font_system,
                &mut self.atlas,
                &mut self.viewport,
                text_areas,
                &mut self.swash_cache,
            )
            .unwrap();

        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: None,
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
            self.text_renderer.render(&self.atlas, &self.viewport, &mut pass).unwrap();
        }

        self.queue.submit(std::iter::once(encoder.finish()));
        frame.present();
        self.atlas.trim();
    }

    fn build_buffers(&mut self, terminal: &TerminalState) -> Vec<Buffer> {
        terminal
            .cells
            .iter()
            .map(|row| {
                let text: String = row.iter().map(|c| c.c).collect();
                let mut buf = Buffer::new(&mut self.font_system, Metrics::new(FONT_SIZE, LINE_HEIGHT));
                buf.set_size(&mut self.font_system, Some(self.surf_config.width as f32), Some(LINE_HEIGHT));
                buf.set_text(
                    &mut self.font_system,
                    &text,
                    Attrs::new().family(Family::Monospace),
                    Shaping::Advanced,
                );
                buf
            })
            .collect()
    }
}

fn make_text_areas<'a>(
    buffers: &'a [Buffer],
    terminal: &TerminalState,
    width: u32,
    height: u32,
) -> Vec<TextArea<'a>> {
    buffers
        .iter()
        .enumerate()
        .map(|(row_idx, buf)| {
            let default_color = terminal
                .cells
                .get(row_idx)
                .and_then(|row| row.first())
                .map(|cell| GColor::rgb(cell.fg.r, cell.fg.g, cell.fg.b))
                .unwrap_or(GColor::rgb(0xcd, 0xd6, 0xf4));
            TextArea {
                buffer: buf,
                left: 0.0,
                top: row_idx as f32 * LINE_HEIGHT,
                scale: 1.0,
                bounds: TextBounds {
                    left: 0,
                    top: 0,
                    right: width as i32,
                    bottom: height as i32,
                },
                default_color,
                custom_glyphs: &[],
            }
        })
        .collect()
}
