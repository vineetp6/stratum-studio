//! Dedicated render thread consuming immutable snapshots.

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

use stratum_core::viewport::Viewport;

use crate::backend::RenderBackend;
use crate::error::RenderError;
use crate::snapshot::RenderSnapshot;

enum Cmd<B> {
    Draw(RenderSnapshot, Viewport),
    Resize(u32, u32),
    With(Box<dyn FnOnce(&mut B) + Send>),
    Shutdown,
}

/// Handle to a running render thread. Dropping it stops and joins the thread.
pub struct RenderThread<B> {
    tx: Sender<Cmd<B>>,
    join: Option<JoinHandle<()>>,
}

impl<B: RenderBackend + 'static> RenderThread<B> {
    /// Starts the thread. `make_backend` runs on the new thread (GPU objects are created
    /// where they are used) and its error is returned here. After every draw,
    /// `on_frame` receives the backend and the draw result, so it can read pixels or
    /// present the target.
    pub fn spawn<F, C>(make_backend: F, mut on_frame: C) -> Result<Self, RenderError>
    where
        F: FnOnce() -> Result<B, RenderError> + Send + 'static,
        C: FnMut(&mut B, Result<(), RenderError>) + Send + 'static,
    {
        let (tx, rx): (Sender<Cmd<B>>, Receiver<Cmd<B>>) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel();
        let join = std::thread::Builder::new()
            .name("stratum-render".into())
            .spawn(move || {
                let mut backend = match make_backend() {
                    Ok(b) => {
                        let _ = ready_tx.send(Ok(()));
                        b
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                while let Ok(first) = rx.recv() {
                    // Collapse the backlog: only the newest draw matters.
                    let mut pending = Some(first);
                    let mut latest_draw: Option<(RenderSnapshot, Viewport)> = None;
                    let mut shutdown = false;
                    while let Some(cmd) = pending.take().or_else(|| rx.try_recv().ok()) {
                        match cmd {
                            Cmd::Draw(s, v) => latest_draw = Some((s, v)),
                            Cmd::Resize(w, h) => {
                                if let Err(e) = backend.resize(w, h) {
                                    on_frame(&mut backend, Err(e));
                                }
                            }
                            Cmd::With(f) => f(&mut backend),
                            Cmd::Shutdown => {
                                shutdown = true;
                                break;
                            }
                        }
                    }
                    if shutdown {
                        return;
                    }
                    if let Some((s, v)) = latest_draw {
                        let r = backend.draw(&s, &v);
                        on_frame(&mut backend, r);
                    }
                }
            })
            .map_err(|e| RenderError::Renderer(e.to_string()))?;
        match ready_rx.recv() {
            Ok(Ok(())) => Ok(Self { tx, join: Some(join) }),
            Ok(Err(e)) => {
                let _ = join.join();
                Err(e)
            }
            Err(_) => Err(RenderError::ThreadGone),
        }
    }

    /// Queues a frame. Older queued frames are skipped.
    pub fn submit(&self, snapshot: RenderSnapshot, viewport: Viewport) -> Result<(), RenderError> {
        self.tx.send(Cmd::Draw(snapshot, viewport)).map_err(|_| RenderError::ThreadGone)
    }

    pub fn resize(&self, width: u32, height: u32) -> Result<(), RenderError> {
        self.tx.send(Cmd::Resize(width, height)).map_err(|_| RenderError::ThreadGone)
    }

    /// Runs  on the render thread with the backend (for example to point the image
    /// loader at a new blob store). Runs in order with draws and resizes.
    pub fn with_backend(&self, f: impl FnOnce(&mut B) + Send + 'static) -> Result<(), RenderError> {
        self.tx.send(Cmd::With(Box::new(f))).map_err(|_| RenderError::ThreadGone)
    }

    /// Stops the thread after it finishes the command in progress.
    pub fn shutdown(mut self) {
        self.stop();
    }

}

impl<B> RenderThread<B> {
    fn stop(&mut self) {
        let _ = self.tx.send(Cmd::Shutdown);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

impl<B> Drop for RenderThread<B> {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Frame;
    use std::sync::{Arc, Mutex};

    /// Records draw calls without a GPU.
    struct Fake {
        log: Arc<Mutex<Vec<usize>>>,
    }

    impl RenderBackend for Fake {
        fn resize(&mut self, _: u32, _: u32) -> Result<(), RenderError> {
            Ok(())
        }
        fn draw(&mut self, s: &RenderSnapshot, _: &Viewport) -> Result<(), RenderError> {
            self.log.lock().unwrap().push(s.nodes.len());
            Ok(())
        }
        fn read_pixels(&mut self) -> Result<Frame, RenderError> {
            Err(RenderError::ThreadGone)
        }
    }

    #[test]
    fn draws_on_thread_and_reports_init_failure() {
        let log = Arc::new(Mutex::new(Vec::new()));
        let l2 = log.clone();
        let (done_tx, done_rx) = mpsc::channel();
        let t = RenderThread::spawn(
            move || Ok(Fake { log: l2 }),
            move |_, r| {
                r.unwrap();
                let _ = done_tx.send(());
            },
        )
        .unwrap();
        t.submit(RenderSnapshot::default(), Viewport::default()).unwrap();
        done_rx.recv().unwrap();
        t.shutdown();
        assert_eq!(*log.lock().unwrap(), vec![0]);

        let err = RenderThread::spawn(
            || Err::<Fake, _>(RenderError::NoAdapter { backends: "test".into() }),
            |_, _| {},
        );
        assert!(matches!(err, Err(RenderError::NoAdapter { .. })));
    }
}
