use thiserror::Error;

#[derive(Debug, Error)]
pub enum RenderError {
    /// No usable GPU adapter. `backends` names what was attempted (used by task 12.3).
    #[error("no GPU adapter available (tried: {backends})")]
    NoAdapter { backends: String },
    #[error("GPU device request failed: {0}")]
    Device(String),
    #[error("renderer error: {0}")]
    Renderer(String),
    #[error("pixel readback failed: {0}")]
    Readback(String),
    #[error("export failed: {0}")]
    Export(String),
    #[error("render thread is not running")]
    ThreadGone,
}
