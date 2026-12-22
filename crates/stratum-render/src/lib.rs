//! GPU renderer for Stratum Studio (vello on wgpu).
//!
//! `stratum-core` stays GPU-free; this crate turns a scene graph into pixels:
//! [`RenderSnapshot::build`] culls and orders nodes, a [`RenderBackend`] draws them, and
//! [`RenderThread`] runs the backend off the command thread.

pub mod backend;
pub mod draw;
pub mod error;
pub mod export;
pub mod gpu;
pub mod images;
pub mod pdf;
pub mod snapshot;
pub mod svg;
pub mod text;
pub mod thread;

pub use backend::{Frame, RenderBackend, VelloBackend};
pub use error::RenderError;
pub use gpu::GpuContext;
pub use images::{ImageEvent, ImageLoader, ImageState, MissingReason};
pub use snapshot::{RenderNode, RenderSnapshot};
pub use thread::RenderThread;
