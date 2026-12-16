//! Async image loading for image fills.
//!
//! A worker thread reads blobs through [`stratum_core::blob::BlobStore`] (which verifies
//! the SHA-256), decodes them and builds a mip chain. The render thread asks for an image
//! with [`ImageLoader::get`], which never blocks: it returns the decoded chain, or
//! `Pending` / `Missing` so the caller can draw a placeholder. Pixels reach the GPU when
//! vello renders a scene that references a mip level; vello keeps its own atlas keyed by
//! the level's blob id, so each level is uploaded once while the chain stays cached.
//!
//! Decoded chains live in an LRU cache bounded by a byte budget. A blob that is absent,
//! fails hash verification or cannot be decoded is reported once through
//! [`ImageEvent::Missing`] and drawn as a placeholder (requirements 13.5, 13.6).

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;

use stratum_core::blob::{BlobError, BlobStore};
use vello::peniko::{Blob, ImageAlphaType, ImageData, ImageFormat};

/// Default decoded-pixel budget for the texture cache (all mip levels counted).
pub const DEFAULT_CACHE_BYTES: usize = 256 * 1024 * 1024;

/// Why an image is treated as missing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MissingReason {
    /// No blob exists for the hash, or no document is open.
    NotFound,
    /// The stored bytes do not hash to the requested value (requirement 13.6).
    HashMismatch,
    /// The blob could not be read.
    Unreadable(String),
    /// The blob is not a supported image.
    Undecodable(String),
}

/// Notification from the loader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImageEvent {
    /// The image finished loading; the next frame can draw it.
    Loaded { hash: String },
    /// The image is missing. Sent once per hash until [`ImageLoader::retry_missing`].
    Missing { hash: String, reason: MissingReason },
}

/// A decoded image and its mip levels. Level 0 is full size; each next level halves
/// each dimension (rounded down, minimum 1) down to 1x1. Pixels are premultiplied RGBA8.
#[derive(Debug)]
pub struct MipChain {
    pub width: u32,
    pub height: u32,
    pub levels: Vec<ImageData>,
}

impl MipChain {
    /// Total decoded size in bytes across all levels.
    pub fn byte_size(&self) -> usize {
        self.levels.iter().map(|l| l.data.len()).sum()
    }

    /// Level to sample when one source pixel covers `scale` screen pixels: the largest
    /// level whose pixels are still no wider than one screen pixel.
    pub fn level_for_scale(&self, scale: f64) -> usize {
        let last = self.levels.len().saturating_sub(1);
        if !scale.is_finite() || scale >= 1.0 || scale <= 0.0 {
            return if scale > 0.0 { 0 } else { last };
        }
        ((1.0 / scale).log2().floor() as usize).min(last)
    }
}

fn make_level(rgba: Vec<u8>, width: u32, height: u32) -> ImageData {
    ImageData {
        data: Blob::from(rgba),
        format: ImageFormat::Rgba8,
        alpha_type: ImageAlphaType::AlphaPremultiplied,
        width,
        height,
    }
}

/// Builds the mip chain from straight-alpha RGBA8 pixels (`width * height * 4` bytes).
/// Levels are premultiplied and reduced with a 2x2 box filter.
pub fn build_mip_chain(mut rgba: Vec<u8>, width: u32, height: u32) -> MipChain {
    assert_eq!(rgba.len(), width as usize * height as usize * 4);
    for px in rgba.chunks_exact_mut(4) {
        let a = px[3] as u32;
        for c in &mut px[..3] {
            *c = ((*c as u32 * a + 127) / 255) as u8;
        }
    }
    let mut cur = rgba;
    let (mut w, mut h) = (width, height);
    let mut levels = vec![make_level(cur.clone(), w, h)];
    while w > 1 || h > 1 {
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        let mut next = vec![0u8; nw as usize * nh as usize * 4];
        for y in 0..nh {
            let (y0, y1) = ((2 * y).min(h - 1), (2 * y + 1).min(h - 1));
            for x in 0..nw {
                let (x0, x1) = ((2 * x).min(w - 1), (2 * x + 1).min(w - 1));
                for c in 0..4 {
                    let at = |xx: u32, yy: u32| cur[((yy * w + xx) * 4) as usize + c] as u32;
                    let sum = at(x0, y0) + at(x1, y0) + at(x0, y1) + at(x1, y1);
                    next[((y * nw + x) * 4) as usize + c] = ((sum + 2) / 4) as u8;
                }
            }
        }
        levels.push(make_level(next.clone(), nw, nh));
        cur = next;
        w = nw;
        h = nh;
    }
    MipChain { width, height, levels }
}

/// Decodes PNG, JPEG, WebP or GIF bytes and builds the mip chain.
pub fn decode(bytes: &[u8]) -> Result<MipChain, String> {
    let img = image::load_from_memory(bytes).map_err(|e| e.to_string())?.into_rgba8();
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return Err("image has zero size".into());
    }
    Ok(build_mip_chain(img.into_raw(), w, h))
}

/// What [`ImageLoader::get`] knows about an image right now.
#[derive(Debug, Clone)]
pub enum ImageState {
    /// Load in flight; draw a placeholder.
    Pending,
    Ready(Arc<MipChain>),
    /// Missing asset; draw the missing-asset placeholder.
    Missing,
}

enum Entry {
    Pending,
    Ready { chain: Arc<MipChain>, bytes: usize, last_used: u64 },
    Missing,
}

struct Inner {
    store: Option<BlobStore>,
    generation: u64,
    entries: HashMap<String, Entry>,
    tick: u64,
    bytes: usize,
    budget: usize,
}

type Callback = Arc<dyn Fn(&ImageEvent) + Send + Sync>;

struct Shared {
    inner: Mutex<Inner>,
    callback: Mutex<Option<Callback>>,
    events_tx: Mutex<Sender<ImageEvent>>,
}

struct Job {
    generation: u64,
    store: BlobStore,
    hash: String,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

impl Shared {
    fn emit(&self, ev: ImageEvent) {
        let _ = lock(&self.events_tx).send(ev.clone());
        let cb = lock(&self.callback).clone();
        if let Some(cb) = cb {
            cb(&ev);
        }
    }
}

impl Inner {
    fn evict(&mut self, keep: &str) {
        while self.bytes > self.budget {
            let victim = self
                .entries
                .iter()
                .filter_map(|(k, e)| match e {
                    Entry::Ready { last_used, .. } if k != keep => Some((*last_used, k.clone())),
                    _ => None,
                })
                .min();
            let Some((_, key)) = victim else { break };
            if let Some(Entry::Ready { bytes, .. }) = self.entries.remove(&key) {
                self.bytes -= bytes;
            }
        }
    }
}

fn classify(e: &BlobError) -> MissingReason {
    match e {
        BlobError::Missing(_) | BlobError::InvalidHash(_) => MissingReason::NotFound,
        BlobError::HashMismatch { .. } => MissingReason::HashMismatch,
        BlobError::Io(e) => MissingReason::Unreadable(e.to_string()),
    }
}

fn run_job(shared: &Shared, job: Job) {
    let outcome = job
        .store
        .get(&job.hash)
        .map_err(|e| classify(&e))
        .and_then(|bytes| decode(&bytes).map_err(MissingReason::Undecodable));
    let event = {
        let mut inner = lock(&shared.inner);
        if inner.generation != job.generation {
            return; // Store changed while loading; result is stale.
        }
        match outcome {
            Ok(chain) => {
                let bytes = chain.byte_size();
                inner.tick += 1;
                let last_used = inner.tick;
                inner.bytes += bytes;
                inner.entries.insert(job.hash.clone(), Entry::Ready { chain: Arc::new(chain), bytes, last_used });
                inner.evict(&job.hash);
                ImageEvent::Loaded { hash: job.hash }
            }
            Err(reason) => {
                inner.entries.insert(job.hash.clone(), Entry::Missing);
                ImageEvent::Missing { hash: job.hash, reason }
            }
        }
    };
    shared.emit(event);
}

/// Loads and caches images off the render thread. See the module docs.
pub struct ImageLoader {
    shared: Arc<Shared>,
    jobs: Option<Sender<Job>>,
    events_rx: Mutex<Receiver<ImageEvent>>,
    worker: Option<JoinHandle<()>>,
}

impl Default for ImageLoader {
    fn default() -> Self {
        Self::new(DEFAULT_CACHE_BYTES)
    }
}

impl ImageLoader {
    /// Creates a loader whose cache holds at most `budget_bytes` of decoded pixels.
    pub fn new(budget_bytes: usize) -> Self {
        let (events_tx, events_rx) = mpsc::channel();
        let shared = Arc::new(Shared {
            inner: Mutex::new(Inner {
                store: None,
                generation: 0,
                entries: HashMap::new(),
                tick: 0,
                bytes: 0,
                budget: budget_bytes,
            }),
            callback: Mutex::new(None),
            events_tx: Mutex::new(events_tx),
        });
        let (jobs, rx) = mpsc::channel::<Job>();
        let s2 = shared.clone();
        let worker = std::thread::Builder::new()
            .name("stratum-image-loader".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    run_job(&s2, job);
                }
            })
            .ok();
        Self { shared, jobs: Some(jobs), events_rx: Mutex::new(events_rx), worker }
    }

    /// Points the loader at a document's blob store (or none). Clears the cache and
    /// discards loads started for the previous store.
    pub fn set_store(&self, store: Option<BlobStore>) {
        let mut inner = lock(&self.shared.inner);
        inner.store = store;
        inner.generation += 1;
        inner.entries.clear();
        inner.bytes = 0;
    }

    /// Registers a callback run on the loader thread (or the caller of `get`) for each
    /// event. Use it to request a redraw when an image finishes or to surface the
    /// `missing-asset` event. It must not call back into this loader's `set_event_callback`.
    pub fn set_event_callback(&self, cb: impl Fn(&ImageEvent) + Send + Sync + 'static) {
        *lock(&self.shared.callback) = Some(Arc::new(cb));
    }

    /// Takes every event queued since the last call.
    pub fn drain_events(&self) -> Vec<ImageEvent> {
        lock(&self.events_rx).try_iter().collect()
    }

    /// Forgets missing entries so the next `get` retries them (for example after a blob
    /// was restored).
    pub fn retry_missing(&self) {
        lock(&self.shared.inner).entries.retain(|_, e| !matches!(e, Entry::Missing));
    }

    /// Changes the cache budget and evicts down to it.
    pub fn set_budget(&self, budget_bytes: usize) {
        let mut inner = lock(&self.shared.inner);
        inner.budget = budget_bytes;
        inner.evict("");
    }

    /// Decoded bytes currently cached.
    pub fn cached_bytes(&self) -> usize {
        lock(&self.shared.inner).bytes
    }

    /// Returns the image state without blocking, starting a load on first use.
    pub fn get(&self, hash: &str) -> ImageState {
        let mut inner = lock(&self.shared.inner);
        inner.tick += 1;
        let tick = inner.tick;
        match inner.entries.get_mut(hash) {
            Some(Entry::Ready { chain, last_used, .. }) => {
                *last_used = tick;
                return ImageState::Ready(chain.clone());
            }
            Some(Entry::Pending) => return ImageState::Pending,
            Some(Entry::Missing) => return ImageState::Missing,
            None => {}
        }
        let Some(store) = inner.store.clone() else {
            inner.entries.insert(hash.to_string(), Entry::Missing);
            drop(inner);
            self.shared.emit(ImageEvent::Missing { hash: hash.to_string(), reason: MissingReason::NotFound });
            return ImageState::Missing;
        };
        inner.entries.insert(hash.to_string(), Entry::Pending);
        let job = Job { generation: inner.generation, store, hash: hash.to_string() };
        drop(inner);
        match self.jobs.as_ref().map(|j| j.send(job)) {
            Some(Ok(())) => ImageState::Pending,
            _ => {
                lock(&self.shared.inner).entries.insert(hash.to_string(), Entry::Missing);
                ImageState::Missing
            }
        }
    }
}

impl Drop for ImageLoader {
    fn drop(&mut self) {
        self.jobs = None;
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn temp_root(name: &str) -> std::path::PathBuf {
        let p = std::env::temp_dir().join(format!("stratum-img-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        p
    }

    fn png(w: u32, h: u32, px: [u8; 4]) -> Vec<u8> {
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba(px));
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    fn wait(rx: &Receiver<ImageEvent>) -> ImageEvent {
        rx.recv_timeout(Duration::from_secs(10)).expect("event")
    }

    fn loader_with_events(store: Option<BlobStore>) -> (ImageLoader, Receiver<ImageEvent>) {
        let loader = ImageLoader::default();
        loader.set_store(store);
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        loader.set_event_callback(move |e| {
            let _ = tx.lock().unwrap().send(e.clone());
        });
        (loader, rx)
    }

    #[test]
    fn mip_chain_halves_to_one_pixel_and_averages() {
        let mut px = Vec::new();
        for i in 0..(5 * 3) {
            px.extend_from_slice(if i % 2 == 0 { &[255, 255, 255, 255] } else { &[0, 0, 0, 255] });
        }
        let chain = build_mip_chain(px, 5, 3);
        let dims: Vec<_> = chain.levels.iter().map(|l| (l.width, l.height)).collect();
        assert_eq!(dims, vec![(5, 3), (2, 1), (1, 1)]);
        assert_eq!(chain.level_for_scale(1.0), 0);
        assert_eq!(chain.level_for_scale(0.5), 1);
        assert_eq!(chain.level_for_scale(0.001), 2);
        let top = chain.levels[2].data.data();
        assert!(top[0] > 80 && top[0] < 180, "average grey, got {}", top[0]);
    }

    #[test]
    fn mip_chain_premultiplies_alpha() {
        let chain = build_mip_chain(vec![200, 100, 50, 128], 1, 1);
        assert_eq!(chain.levels[0].data.data(), &[100, 50, 25, 128]);
    }

    #[test]
    fn loads_image_from_blob_store() {
        let root = temp_root("ok");
        let store = BlobStore::open(&root).unwrap();
        let hash = store.put(&png(4, 4, [10, 20, 30, 255])).unwrap();
        let (loader, rx) = loader_with_events(Some(store));
        assert!(matches!(loader.get(&hash), ImageState::Pending));
        assert_eq!(wait(&rx), ImageEvent::Loaded { hash: hash.clone() });
        match loader.get(&hash) {
            ImageState::Ready(c) => assert_eq!((c.width, c.height, c.levels.len()), (4, 4, 3)),
            other => panic!("{other:?}"),
        }
        assert!(loader.cached_bytes() > 0);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn missing_blob_reports_once_and_draws_placeholder() {
        let root = temp_root("missing");
        let store = BlobStore::open(&root).unwrap();
        let hash = "a".repeat(64);
        let (loader, rx) = loader_with_events(Some(store));
        loader.get(&hash);
        assert_eq!(wait(&rx), ImageEvent::Missing { hash: hash.clone(), reason: MissingReason::NotFound });
        assert!(matches!(loader.get(&hash), ImageState::Missing));
        assert!(rx.recv_timeout(Duration::from_millis(100)).is_err(), "reported twice");
        assert_eq!(loader.drain_events().len(), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn hash_mismatch_is_treated_as_missing() {
        let root = temp_root("mismatch");
        let store = BlobStore::open(&root).unwrap();
        let hash = store.put(&png(2, 2, [1, 2, 3, 255])).unwrap();
        std::fs::write(root.join("blobs").join("sha256").join(&hash), b"corrupt").unwrap();
        let (loader, rx) = loader_with_events(Some(store));
        loader.get(&hash);
        assert_eq!(wait(&rx), ImageEvent::Missing { hash, reason: MissingReason::HashMismatch });
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn undecodable_blob_is_missing_and_lru_evicts_oldest() {
        let root = temp_root("lru");
        let store = BlobStore::open(&root).unwrap();
        let junk = store.put(b"not an image").unwrap();
        let a = store.put(&png(8, 8, [1, 1, 1, 255])).unwrap();
        let b = store.put(&png(8, 8, [2, 2, 2, 255])).unwrap();
        let (loader, rx) = loader_with_events(Some(store));
        loader.get(&junk);
        assert!(matches!(wait(&rx), ImageEvent::Missing { reason: MissingReason::Undecodable(_), .. }));

        // One 8x8 chain is 340 * 4 bytes; budget fits one.
        loader.set_budget(400);
        loader.get(&a);
        wait(&rx);
        loader.get(&b);
        wait(&rx);
        assert!(matches!(loader.get(&b), ImageState::Ready(_)));
        assert!(matches!(loader.get(&a), ImageState::Pending), "oldest entry evicted and reloading");
        assert!(loader.cached_bytes() <= 400);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn no_store_reports_missing() {
        let (loader, rx) = loader_with_events(None);
        assert!(matches!(loader.get(&"b".repeat(64)), ImageState::Missing));
        assert!(matches!(wait(&rx), ImageEvent::Missing { reason: MissingReason::NotFound, .. }));
    }
}
