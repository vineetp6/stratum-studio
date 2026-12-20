//! The `RenderBackend` trait and its vello/wgpu implementation.

use stratum_core::viewport::Viewport;
use vello::peniko::Color;
use vello::{AaConfig, AaSupport, RenderParams, Renderer, RendererOptions, Scene};

use crate::draw;
use crate::error::RenderError;
use crate::gpu::GpuContext;
use crate::images::ImageLoader;
use crate::snapshot::RenderSnapshot;
use crate::text::FontLibrary;

/// RGBA8 pixels, row-major, `width * height * 4` bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Draws snapshots into the backend's target. Kept behind a trait so another engine
/// (for example `skia-safe`) can replace vello.
pub trait RenderBackend {
    /// Changes the target size in pixels. Contents are undefined until the next `draw`.
    fn resize(&mut self, width: u32, height: u32) -> Result<(), RenderError>;
    /// Renders `snapshot` as seen through `viewport` into the target.
    fn draw(&mut self, snapshot: &RenderSnapshot, viewport: &Viewport) -> Result<(), RenderError>;
    /// Copies the target pixels back to the CPU.
    fn read_pixels(&mut self) -> Result<Frame, RenderError>;
}

/// Background colour behind all nodes.
pub const CANVAS_BACKGROUND: Color = Color::new([1.0, 1.0, 1.0, 1.0]);

struct Target {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
}

/// Vello renderer drawing into an offscreen `Rgba8Unorm` texture.
///
/// The same texture can be blitted to a window surface by a presenter, or read back with
/// [`RenderBackend::read_pixels`] for headless use.
pub struct VelloBackend {
    gpu: GpuContext,
    renderer: Renderer,
    scene: Scene,
    fonts: FontLibrary,
    images: ImageLoader,
    target: Target,
    base_color: Color,
}

fn make_target(gpu: &GpuContext, width: u32, height: u32) -> Target {
    let texture = gpu.device.create_texture(&wgpu::TextureDescriptor {
        label: Some("stratum-render target"),
        size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::STORAGE_BINDING
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    Target { texture, view, width, height }
}

impl VelloBackend {
    /// Creates a backend with a `width` x `height` target on an existing GPU context.
    pub fn new(gpu: GpuContext, width: u32, height: u32) -> Result<Self, RenderError> {
        let (width, height) = (width.max(1), height.max(1));
        let renderer = Renderer::new(
            &gpu.device,
            RendererOptions {
                antialiasing_support: AaSupport::area_only(),
                ..Default::default()
            },
        )
        .map_err(|e| RenderError::Renderer(e.to_string()))?;
        let target = make_target(&gpu, width, height);
        Ok(Self {
            gpu,
            renderer,
            scene: Scene::new(),
            fonts: FontLibrary::default(),
            images: ImageLoader::default(),
            target,
            base_color: CANVAS_BACKGROUND,
        })
    }

    /// Headless backend on the default adapter, falling back to a software adapter.
    pub fn new_headless(width: u32, height: u32) -> Result<Self, RenderError> {
        Self::new(GpuContext::new_headless()?, width, height)
    }

    pub fn fonts_mut(&mut self) -> &mut FontLibrary {
        &mut self.fonts
    }

    /// The async image loader. Set its blob store with `set_store` and listen for
    /// `ImageEvent`s (loaded, missing-asset) with `set_event_callback` or `drain_events`.
    pub fn images(&self) -> &ImageLoader {
        &self.images
    }

    pub fn set_background(&mut self, color: Color) {
        self.base_color = color;
    }

    pub fn size(&self) -> (u32, u32) {
        (self.target.width, self.target.height)
    }

    /// The render target, for presenters that blit it to a surface.
    pub fn target_texture(&self) -> &wgpu::Texture {
        &self.target.texture
    }

    pub fn gpu(&self) -> &GpuContext {
        &self.gpu
    }
}

impl RenderBackend for VelloBackend {
    fn resize(&mut self, width: u32, height: u32) -> Result<(), RenderError> {
        let (width, height) = (width.max(1), height.max(1));
        if (width, height) != (self.target.width, self.target.height) {
            self.target = make_target(&self.gpu, width, height);
        }
        Ok(())
    }

    fn draw(&mut self, snapshot: &RenderSnapshot, viewport: &Viewport) -> Result<(), RenderError> {
        self.scene.reset();
        draw::encode(&mut self.scene, snapshot, viewport, &self.fonts, &self.images);
        self.renderer
            .render_to_texture(
                &self.gpu.device,
                &self.gpu.queue,
                &self.scene,
                &self.target.view,
                &RenderParams {
                    base_color: snapshot.background.map_or(self.base_color, |[r, g, b]| Color::new([r as f32, g as f32, b as f32, 1.0])),
                    width: self.target.width,
                    height: self.target.height,
                    antialiasing_method: AaConfig::Area,
                },
            )
            .map_err(|e| RenderError::Renderer(e.to_string()))
    }

    fn read_pixels(&mut self) -> Result<Frame, RenderError> {
        let (w, h) = (self.target.width, self.target.height);
        let row = (w * 4) as usize;
        let padded = row.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize);
        let buffer = self.gpu.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("stratum-render readback"),
            size: (padded * h as usize) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.gpu.device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        enc.copy_texture_to_buffer(
            self.target.texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded as u32),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.gpu.queue.submit([enc.finish()]);

        let (tx, rx) = std::sync::mpsc::channel();
        buffer.slice(..).map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.gpu
            .device
            .poll(wgpu::PollType::wait_indefinitely())
            .map_err(|e| RenderError::Readback(e.to_string()))?;
        rx.recv()
            .map_err(|e| RenderError::Readback(e.to_string()))?
            .map_err(|e| RenderError::Readback(e.to_string()))?;

        let mapped = buffer
            .slice(..)
            .get_mapped_range()
            .map_err(|e| RenderError::Readback(e.to_string()))?;
        let mut rgba = Vec::with_capacity(row * h as usize);
        for r in 0..h as usize {
            rgba.extend_from_slice(&mapped[r * padded..r * padded + row]);
        }
        drop(mapped);
        buffer.unmap();
        Ok(Frame { width: w, height: h, rgba })
    }
}
