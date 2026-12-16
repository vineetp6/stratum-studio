//! wgpu instance, adapter, device and queue.

use crate::error::RenderError;

pub struct GpuContext {
    pub instance: wgpu::Instance,
    pub adapter: wgpu::Adapter,
    pub device: wgpu::Device,
    pub queue: wgpu::Queue,
}

impl GpuContext {
    /// Creates a context with no window surface. First tries a hardware adapter, then a
    /// software (fallback) adapter so headless tests also run on machines without a GPU.
    pub fn new_headless() -> Result<Self, RenderError> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let mut last = None;
        for fallback in [false, true] {
            let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: fallback,
                compatible_surface: None,
                ..Default::default()
            }));
            match adapter {
                Ok(adapter) => return Self::with_adapter(instance, adapter),
                Err(e) => last = Some(e.to_string()),
            }
        }
        Err(RenderError::NoAdapter {
            backends: format!("{:?} ({})", wgpu::Backends::all(), last.unwrap_or_default()),
        })
    }

    /// Builds a context from an adapter chosen by the caller (for example one that is
    /// compatible with a window surface).
    pub fn with_adapter(instance: wgpu::Instance, adapter: wgpu::Adapter) -> Result<Self, RenderError> {
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("stratum-render device"),
            required_features: wgpu::Features::empty(),
            required_limits: wgpu::Limits::default(),
            ..Default::default()
        }))
        .map_err(|e| RenderError::Device(e.to_string()))?;
        Ok(Self { instance, adapter, device, queue })
    }
}
