//! Render thread startup and its wiring to the open document.
//!
//! If the GPU cannot be initialised the app stays open: the failure is kept in
//! [`RenderState`] and announced with the `gpu-unavailable` event (requirement 2.5).

use std::sync::{Arc, Mutex};

use stratum_core::blob::BlobStore;
use stratum_core::document::Session;
use stratum_core::scene::{Paint, SceneGraph};
use stratum_core::viewport::{Size, Viewport};
use stratum_render::backend::{Frame, RenderBackend, VelloBackend};
use stratum_render::error::RenderError;
use stratum_render::images::ImageEvent;
use stratum_render::snapshot::RenderSnapshot;
use stratum_render::thread::RenderThread;
use tauri::{AppHandle, Manager};
use tauri_specta::Event;

use crate::commands::AppState;
use crate::events::{FrameReady, GpuUnavailable, MissingAsset};

/// Initial render target size; resized once the canvas reports its real size.
const INITIAL_SIZE: (u32, u32) = (1280, 800);

/// Render thread handle and the state needed to redraw.
pub struct RenderState {
    pub thread: Mutex<Option<RenderThread<VelloBackend>>>,
    /// Set when startup failed; read by the `gpu_status` command so a banner can be
    /// shown even if the event fired before the frontend was listening.
    pub gpu_error: Mutex<Option<GpuUnavailable>>,
    /// Camera in CSS pixels and the render target size in device pixels.
    pub view: Mutex<(Viewport, Size)>,
    /// Device pixel ratio of the canvas; the camera is scaled by it when drawing.
    pub dpr: Mutex<f64>,
    /// Newest rendered frame not yet fetched by the frontend. Older frames are replaced.
    pub latest: Arc<Mutex<Option<Frame>>>,
}

impl RenderState {
    pub fn new(
        thread: Option<RenderThread<VelloBackend>>,
        gpu_error: Option<GpuUnavailable>,
        latest: Arc<Mutex<Option<Frame>>>,
    ) -> Self {
        let size = Size { w: INITIAL_SIZE.0 as f64, h: INITIAL_SIZE.1 as f64 };
        Self {
            thread: Mutex::new(thread),
            gpu_error: Mutex::new(gpu_error),
            view: Mutex::new((Viewport::default(), size)),
            dpr: Mutex::new(1.0),
            latest,
        }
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
    on_frame: impl FnMut(&mut B, Result<(), RenderError>) + Send + 'static,
    on_failure: impl FnOnce(GpuUnavailable),
) -> Option<RenderThread<B>> {
    match RenderThread::spawn(make_backend, on_frame) {
        Ok(t) => Some(t),
        Err(e) => {
            on_failure(gpu_unavailable_event(&e));
            None
        }
    }
}

/// Largest render target edge, in device pixels.
const MAX_EDGE: f64 = 8192.0;

/// Target size in device pixels for a canvas of `css_w` x `css_h` at `dpr`. Non-finite
/// or non-positive input falls back to 1, and each edge is capped at `MAX_EDGE`.
pub fn target_size(css_w: f64, css_h: f64, dpr: f64) -> (u32, u32) {
    let dpr = if dpr.is_finite() && dpr > 0.0 { dpr } else { 1.0 };
    let px = |v: f64| if v.is_finite() { (v * dpr).round().clamp(1.0, MAX_EDGE) as u32 } else { 1 };
    (px(css_w), px(css_h))
}

/// Frame wire format: width and height as little-endian u32, then RGBA8 rows. The
/// target is opaque (the canvas background is drawn into it), so alpha is not premultiplied.
pub fn encode_frame(frame: &Frame) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + frame.rgba.len());
    out.extend_from_slice(&frame.width.to_le_bytes());
    out.extend_from_slice(&frame.height.to_le_bytes());
    out.extend_from_slice(&frame.rgba);
    out
}

/// Builds the render thread's frame callback: reads the target back, keeps only the
/// newest frame in `latest`, and calls `notify` with its size.
pub fn frame_sink<B: RenderBackend>(
    latest: Arc<Mutex<Option<Frame>>>,
    notify: impl Fn(u32, u32) + Send + 'static,
) -> impl FnMut(&mut B, Result<(), RenderError>) + Send + 'static {
    move |backend, result| {
        let frame = result.and_then(|()| backend.read_pixels());
        match frame {
            Ok(f) => {
                let (w, h) = (f.width, f.height);
                *latest.lock().unwrap_or_else(|p| p.into_inner()) = Some(f);
                notify(w, h);
            }
            Err(e) => eprintln!("render failed: {e}"),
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
    let (css_viewport, size) = *render.view.lock().unwrap_or_else(|p| p.into_inner());
    let dpr = *render.dpr.lock().unwrap_or_else(|p| p.into_inner());
    let mut viewport = css_viewport;
    viewport.zoom *= dpr;
    viewport.offset.x *= dpr;
    viewport.offset.y *= dpr;
    let mut snapshot = {
        let guard = state.session.lock().unwrap_or_else(|p| p.into_inner());
        match guard.as_ref() {
            Some(s) => RenderSnapshot::build(&s.graph, &viewport, size),
            None => return,
        }
    };
    // The text editor overlay shows the node being edited; do not draw it underneath.
    if let Some(editing) = *state.editing_text.lock().unwrap_or_else(|p| p.into_inner()) {
        snapshot.nodes.retain(|n| n.id != editing);
    }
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
    let latest: Arc<Mutex<Option<Frame>>> = Arc::default();
    let handle = app.clone();
    let on_frame = frame_sink::<VelloBackend>(latest.clone(), move |width, height| {
        let _ = FrameReady { width, height }.emit(&handle);
    });
    let make = move || {
        let backend = VelloBackend::new_headless(INITIAL_SIZE.0, INITIAL_SIZE.1)?;
        backend.images().set_event_callback(cb);
        Ok(backend)
    };
    let mut failure = None;
    let thread = start_render(make, on_frame, |ev| {
        let _ = ev.emit(app);
        failure = Some(ev);
    });
    RenderState::new(thread, failure, latest)
}

/// Resizes the render target to the canvas (CSS size and device pixel ratio) and redraws.
pub fn set_canvas_size(app: &AppHandle, css_w: f64, css_h: f64, dpr: f64) {
    let Some(render) = app.try_state::<RenderState>() else { return };
    let (w, h) = target_size(css_w, css_h, dpr);
    *render.dpr.lock().unwrap_or_else(|p| p.into_inner()) = if dpr.is_finite() && dpr > 0.0 { dpr } else { 1.0 };
    render.view.lock().unwrap_or_else(|p| p.into_inner()).1 = Size { w: w as f64, h: h as f64 };
    if let Some(t) = render.thread.lock().unwrap_or_else(|p| p.into_inner()).as_ref() {
        let _ = t.resize(w, h);
    };
    redraw(app);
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
            |_, _| {},
            move |ev| tx.send(ev).unwrap(),
        );
        assert!(t.is_none());
        let ev = rx.try_recv().expect("gpu-unavailable payload");
        assert_eq!(ev.attempted_backends, vec!["VULKAN", "DX12", "GL"]);
        assert!(ev.message.contains("no GPU adapter"));
    }

    #[test]
    fn successful_start_does_not_report_failure() {
        let t = start_render(|| Ok(Never), |_, _| {}, |_| panic!("unexpected failure"));
        assert!(t.is_some());
    }

    #[test]
    fn non_adapter_errors_have_no_backend_list() {
        let ev = gpu_unavailable_event(&RenderError::Device("lost".into()));
        assert!(ev.attempted_backends.is_empty());
    }

    /// Backend that "renders" a solid frame of its current size.
    struct Solid(u32, u32);
    impl RenderBackend for Solid {
        fn resize(&mut self, w: u32, h: u32) -> Result<(), RenderError> {
            self.0 = w;
            self.1 = h;
            Ok(())
        }
        fn draw(&mut self, _: &RenderSnapshot, _: &Viewport) -> Result<(), RenderError> {
            Ok(())
        }
        fn read_pixels(&mut self) -> Result<Frame, RenderError> {
            Ok(Frame { width: self.0, height: self.1, rgba: vec![7; (self.0 * self.1 * 4) as usize] })
        }
    }

    #[test]
    fn submitted_frame_reaches_delivery_callback_at_resized_size() {
        let latest = Arc::default();
        let (tx, rx) = mpsc::channel();
        let sink = frame_sink::<Solid>(Arc::clone(&latest), move |w, h| tx.send((w, h)).unwrap());
        let t = start_render(|| Ok(Solid(4, 2)), sink, |_| panic!("unexpected failure")).unwrap();
        t.resize(6, 3).unwrap();
        t.submit(RenderSnapshot::default(), Viewport::default()).unwrap();
        assert_eq!(rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap(), (6, 3));
        let frame = latest.lock().unwrap().take().expect("latest frame");
        let bytes = encode_frame(&frame);
        assert_eq!(&bytes[..8], &[6, 0, 0, 0, 3, 0, 0, 0]);
        assert_eq!(bytes.len(), 8 + 6 * 3 * 4);
    }

    #[test]
    fn target_size_scales_by_dpr_and_clamps() {
        assert_eq!(target_size(800.0, 600.0, 1.5), (1200, 900));
        assert_eq!(target_size(0.0, f64::NAN, 0.0), (1, 1));
        assert_eq!(target_size(1e9, 10.0, 1.0), (8192, 10));
    }
}