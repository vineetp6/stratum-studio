//! Render thread startup and its wiring to the open document.
//!
//! If the GPU cannot be initialised the app stays open: the failure is kept in
//! [`RenderState`] and announced with the `gpu-unavailable` event (requirement 2.5).

use std::sync::Mutex;

use stratum_core::blob::BlobStore;
use stratum_core::document::Session;
use stratum_core::scene::{Paint, SceneGraph};
use stratum_core::viewport::{Size, Viewport};
use stratum_render::backend::{RenderBackend, VelloBackend};
use stratum_render::error::RenderError;
use stratum_render::images::ImageEvent;
use stratum_render::snapshot::RenderSnapshot;
use stratum_render::thread::RenderThread;
use tauri::{AppHandle, Manager};
use tauri_specta::Event;

use crate::commands::AppState;
use crate::events::{GpuUnavailable, MissingAsset};

/// Initial render target size; resized once the canvas reports its real size.
const INITIAL_SIZE: (u32, u32) = (1280, 800);

/// Render thread handle and the state needed to redraw.
pub struct RenderState {
    pub thread: Mutex<Option<RenderThread<VelloBackend>>>,
    /// Set when startup failed; read by the `gpu_status` command so a banner can be
    /// shown even if the event fired before the frontend was listening.
    pub gpu_error: Mutex<Option<GpuUnavailable>>,
    pub view: Mutex<(Viewport, Size)>,
}

impl RenderState {
    pub fn new(thread: Option<RenderThread<VelloBackend>>, gpu_error: Option<GpuUnavailable>) -> Self {
        let size = Size { w: INITIAL_SIZE.0 as f64, h: INITIAL_SIZE.1 as f64 };
        Self { thread: Mutex::new(thread), gpu_error: Mutex::new(gpu_error), view: Mutex::new((Viewport::default(), size)) }
    }
}

/// Splits the `backends` text of `RenderError::NoAdapter` (for example
/// `Backends(VULKAN | GL) (last error)`) into backend names.
pub fn parse_backends(text: &str) -> Vec<String> {
    let head = text.split(')').next().unwrap_or(text);
    let head = head.strip_prefix("Backends(").unwrap_or(head);
    let names: Vec<String> = head.split(['|', ',']).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
    if names.is_empty() {
        vec![text.to_string()]
    } else {
        names
    }
}

/// Maps a startup error to the event payload. Only `NoAdapter` names backends.
pub fn gpu_unavailable_event(err: &RenderError) -> GpuUnavailable {
    let attempted_backends = match err {
        RenderError::NoAdapter { backends } => parse_backends(backends),
        _ => Vec::new(),
    };
    GpuUnavailable { attempted_backends, message: err.to_string() }
}

/// Starts the render thread. If the backend cannot be created, calls `on_failure` with
/// the event payload and returns `None` instead of exiting.
pub fn start_render<B: RenderBackend + 'static>(
    make_backend: impl FnOnce() -> Result<B, RenderError> + Send + 'static,
    on_failure: impl FnOnce(GpuUnavailable),
) -> Option<RenderThread<B>> {
    match RenderThread::spawn(make_backend, |_, _| {}) {
        Ok(t) => Some(t),
        Err(e) => {
            on_failure(gpu_unavailable_event(&e));
            None
        }
    }
}

/// Finds a node whose fill or stroke uses the image `hash`.
pub fn node_for_hash(graph: &SceneGraph, hash: &str) -> Option<String> {
    let mut stack = vec![graph.root()];
    while let Some(id) = stack.pop() {
        if let Some(d) = graph.get(id) {
            let uses = d.fills.iter().chain(d.strokes.iter().map(|s| &s.paint)).any(|p| matches!(p, Paint::Image { hash: h } if h == hash));
            if uses {
                return Some(format!("{:032x}", id.0));
            }
        }
        stack.extend_from_slice(graph.children(id));
    }
    None
}

/// Builds and submits a frame for the open document. No-op without a renderer or document.
pub fn redraw(app: &AppHandle) {
    let (Some(render), Some(state)) = (app.try_state::<RenderState>(), app.try_state::<AppState>()) else { return };
    let (viewport, size) = *render.view.lock().unwrap_or_else(|p| p.into_inner());
    let snapshot = {
        let guard = state.session.lock().unwrap_or_else(|p| p.into_inner());
        match guard.as_ref() {
            Some(s) => RenderSnapshot::build(&s.graph, &viewport, size),
            None => return,
        }
    };
    if let Some(t) = render.thread.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
        let _ = t.submit(snapshot, viewport);
    };
}

/// Image loader callback: redraw when an image loads, emit `missing-asset` when one is missing.
pub fn image_callback(app: AppHandle) -> impl Fn(&ImageEvent) + Send + Sync + 'static {
    move |event| match event {
        ImageEvent::Loaded { .. } => redraw(&app),
        ImageEvent::Missing { hash, .. } => {
            let node_id = app
                .try_state::<AppState>()
                .and_then(|s| {
                    let guard = s.session.lock().unwrap_or_else(|p| p.into_inner());
                    guard.as_ref().and_then(|sess| node_for_hash(&sess.graph, hash))
                })
                .unwrap_or_default();
            let _ = MissingAsset { node_id, hash: hash.clone() }.emit(&app);
        }
    }
}

/// Starts the real renderer, emitting `gpu-unavailable` on failure.
pub fn start_app_render(app: &AppHandle) -> RenderState {
    let cb = image_callback(app.clone());
    let make = move || {
        let backend = VelloBackend::new_headless(INITIAL_SIZE.0, INITIAL_SIZE.1)?;
        backend.images().set_event_callback(cb);
        Ok(backend)
    };
    let mut failure = None;
    let thread = start_render(make, |ev| {
        let _ = ev.emit(app);
        failure = Some(ev);
    });
    RenderState::new(thread, failure)
}

/// Points the image loader at the blob store of a newly opened document, then redraws.
pub fn attach_document(app: &AppHandle, session: &Session) {
    let Some(render) = app.try_state::<RenderState>() else { return };
    let store: BlobStore = session.blobs().clone();
    if let Some(t) = render.thread.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
        let _ = t.with_backend(move |b| b.images().set_store(Some(store)));
    };
    redraw(app);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    struct Never;
    impl RenderBackend for Never {
        fn resize(&mut self, _: u32, _: u32) -> Result<(), RenderError> {
            Ok(())
        }
        fn draw(&mut self, _: &RenderSnapshot, _: &Viewport) -> Result<(), RenderError> {
            Ok(())
        }
        fn read_pixels(&mut self) -> Result<stratum_render::backend::Frame, RenderError> {
            Err(RenderError::ThreadGone)
        }
    }

    #[test]
    fn adapter_failure_yields_event_with_backends_and_no_thread() {
        let (tx, rx) = mpsc::channel();
        let t = start_render(
            || Err::<Never, _>(RenderError::NoAdapter { backends: "Backends(VULKAN | DX12 | GL) (no adapter)".into() }),
            move |ev| tx.send(ev).unwrap(),
        );
        assert!(t.is_none());
        let ev = rx.try_recv().expect("gpu-unavailable payload");
        assert_eq!(ev.attempted_backends, vec!["VULKAN", "DX12", "GL"]);
        assert!(ev.message.contains("no GPU adapter"));
    }

    #[test]
    fn successful_start_does_not_report_failure() {
        let t = start_render(|| Ok(Never), |_| panic!("unexpected failure"));
        assert!(t.is_some());
    }

    #[test]
    fn non_adapter_errors_have_no_backend_list() {
        let ev = gpu_unavailable_event(&RenderError::Device("lost".into()));
        assert!(ev.attempted_backends.is_empty());
    }
}
