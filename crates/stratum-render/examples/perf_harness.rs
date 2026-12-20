//! Performance harness for the 50,000-node document (requirements 15.1, 15.2, 15.4).
//!
//! Run in release mode: `cargo run --release -p stratum-render --example perf_harness`.
//! Options: `--nodes N` (default 50000), `--frames N` (default 600), `--no-gpu` (CPU path only),
//! `--out FILE` (also write the report there).
//!
//! The document is generated and saved by a child process, so the measured process never holds
//! the generator's memory. Measured, in order:
//! 1. Open time: `PagedScene::open` (compact table and spatial index).
//! 2. First frame: open, cull, snapshot, draw and GPU readback, as milliseconds since open began.
//! 3. Pan frame time over a scripted path at two zoom levels.
//! 4. Resident set size (RSS) after open, during the pan, and at its maximum sample.
//!
//! The frame includes `read_pixels`, which forces the GPU to finish. That is stricter than a real
//! swap-chain present, so the numbers are conservative for a GPU adapter.
//! Without a GPU adapter wgpu uses a software adapter, and the numbers say nothing about the
//! Reference_Machine.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use stratum_core::paged::PagedScene;
use stratum_core::scene::{NodeKind, Paint, Rgba};
use stratum_core::store::Store;
use stratum_core::synthetic::generate_document;
use stratum_core::viewport::{Size, Vec2, Viewport};
use stratum_render::snapshot::viewport_world_rect;
use stratum_render::{RenderBackend, RenderNode, RenderSnapshot, VelloBackend};

const SCREEN: (u32, u32) = (1920, 1080);

fn rss_mb() -> f64 {
    memory_stats::memory_stats().map_or(f64::NAN, |m| m.physical_mem as f64 / (1024.0 * 1024.0))
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// Builds a snapshot from the paged scene. Nodes whose full data is not cached yet are drawn as
/// grey boxes from their compact bounds, and a load is requested for them.
fn snapshot(scene: &PagedScene, vp: &Viewport) -> (RenderSnapshot, usize) {
    let rect = viewport_world_rect(vp, Size::new(SCREEN.0 as f64, SCREEN.1 as f64));
    let ids = scene.cull(rect);
    let mut missing = 0;
    let mut nodes = Vec::with_capacity(ids.len());
    for id in ids {
        let meta = scene.meta(id).expect("culled id has meta");
        match scene.get(id) {
            Some(d) => nodes.push(RenderNode {
                id,
                kind: d.kind,
                bounds: meta.bounds,
                opacity: d.opacity,
                fills: d.fills.clone(),
                strokes: d.strokes.clone(),
                corner_radius: d.corner_radius,
                text: d.text.clone(),
                point_count: d.point_count,
                inner_ratio: d.inner_ratio,
                flip: d.flip,
                path: d.path.clone(),
            }),
            None => {
                missing += 1;
                scene.request(id);
                nodes.push(RenderNode {
                    id,
                    kind: NodeKind::Rectangle,
                    bounds: meta.bounds,
                    opacity: 1.0,
                    fills: vec![Paint::Solid(Rgba { r: 0.8, g: 0.8, b: 0.8, a: 1.0 })],
                    strokes: Vec::new(),
                    corner_radius: 0.0,
                    text: None,
                    point_count: 0,
                    inner_ratio: 0.382,
                    flip: false,
                    path: None,
                });
            }
        }
    }
    (RenderSnapshot { nodes, ..Default::default() }, missing)
}

fn viewport_at(world_x: f64, world_y: f64, zoom: f64) -> Viewport {
    Viewport { offset: Vec2::new(-world_x * zoom, -world_y * zoom), zoom }
}

#[derive(Default)]
struct Stats(Vec<f64>);

impl Stats {
    fn pct(&self, p: f64) -> f64 {
        let mut v = self.0.clone();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[((v.len() - 1) as f64 * p).round() as usize]
    }
    fn mean(&self) -> f64 {
        self.0.iter().sum::<f64>() / self.0.len() as f64
    }
}

struct Report(String);

impl Report {
    fn line(&mut self, s: impl AsRef<str>) {
        println!("{}", s.as_ref());
        self.0.push_str(s.as_ref());
        self.0.push('\n');
    }
}

fn generate_to(path: &Path, nodes: usize) {
    let g = generate_document(nodes);
    let store = Store::open(path).expect("open store");
    store.init_document(&g).expect("init document");
}

fn arg_value(args: &[String], name: &str) -> Option<String> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let nodes: usize = arg_value(&args, "--nodes").map_or(50_000, |v| v.parse().expect("--nodes"));
    if let Some(path) = arg_value(&args, "--generate") {
        generate_to(Path::new(&path), nodes);
        return;
    }
    let frames: usize = arg_value(&args, "--frames").map_or(600, |v| v.parse().expect("--frames"));
    let no_gpu = args.iter().any(|a| a == "--no-gpu");

    let dir: PathBuf = std::env::temp_dir().join(format!("stratum-perf-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("doc.sqlite");
    let gen_start = Instant::now();
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--generate", db.to_str().unwrap(), "--nodes", &nodes.to_string()])
        .status()
        .expect("spawn generator");
    assert!(status.success(), "generator failed");
    let gen_time = gen_start.elapsed();

    let mut r = Report(String::new());
    r.line(format!("# Stratum perf harness: {nodes} nodes, {frames} frames per pan, screen {}x{}", SCREEN.0, SCREEN.1));
    r.line(format!("os={} arch={} cpus={}", std::env::consts::OS, std::env::consts::ARCH, std::thread::available_parallelism().map_or(0, |n| n.get())));
    r.line(format!("document generation + save (child process, not a target): {:.0} ms", ms(gen_time)));
    r.line(format!("db size: {:.1} MB", std::fs::metadata(&db).unwrap().len() as f64 / 1048576.0));

    let rss_baseline = rss_mb();
    r.line(format!("RSS at start (before GPU, before open): {rss_baseline:.1} MB"));

    // GPU setup is app startup, not document open, so it is timed separately.
    let gpu_start = Instant::now();
    let mut backend = if no_gpu {
        None
    } else {
        match VelloBackend::new_headless(SCREEN.0, SCREEN.1) {
            Ok(b) => Some(b),
            Err(e) => {
                r.line(format!("GPU unavailable ({e}); running CPU path only"));
                None
            }
        }
    };
    if let Some(b) = &backend {
        let info = b.gpu().adapter.get_info();
        r.line(format!("adapter: {} ({:?}, {:?}); init {:.0} ms", info.name, info.device_type, info.backend, ms(gpu_start.elapsed())));
    } else {
        r.line("adapter: none (CPU path only: cull and snapshot, no draw)");
    }
    let rss_after_gpu = rss_mb();
    r.line(format!("RSS after GPU init: {rss_after_gpu:.1} MB"));

    // --- Open and first frame ---------------------------------------------------------------
    let vp0 = viewport_at(500.0, 500.0, 1.0);
    let t0 = Instant::now();
    let mut scene = PagedScene::open(&db).expect("open");
    let open_time = t0.elapsed();
    assert_eq!(scene.spatial_index().len(), nodes, "all nodes indexed");
    let (snap, missing) = snapshot(&scene, &vp0);
    let snapshot_time = t0.elapsed();
    if let Some(b) = backend.as_mut() {
        b.draw(&snap, &vp0).expect("draw");
        b.read_pixels().expect("readback");
    }
    let first_frame = t0.elapsed();
    r.line("");
    r.line("## Open time and first frame (requirement 15.4: first frame within 3000 ms)");
    r.line(format!("open (compact table + index): {:.1} ms", ms(open_time)));
    r.line(format!("first snapshot ready: {:.1} ms ({} nodes, {missing} drawn as placeholders)", ms(snapshot_time), snap.nodes.len()));
    r.line(format!("first frame complete: {:.1} ms after open began", ms(first_frame)));
    let rss_open = rss_mb();
    r.line(format!("RSS after open + first frame: {rss_open:.1} MB"));
    let mut rss_max = rss_open;

    // --- Pan --------------------------------------------------------------------------------
    r.line("");
    r.line("## Pan frame time (requirement 15.1: >= 60 fps, i.e. mean <= 16.7 ms)");
    for zoom in [1.0f64, 0.25] {
        let mut total = Stats::default();
        let mut prep = Stats::default();
        let mut nodes_drawn = Stats::default();
        let mut placeholders = 0usize;
        // Warm-up lets the loader thread fill the cache for the starting area.
        for i in 0..(frames + 30) {
            let step = 16.0 / zoom * i as f64;
            let vp = viewport_at(500.0 + step % 18_000.0, 500.0 + (step * 0.6) % 18_000.0, zoom);
            let f0 = Instant::now();
            let (snap, missing) = snapshot(&scene, &vp);
            let prep_t = f0.elapsed();
            if let Some(b) = backend.as_mut() {
                b.draw(&snap, &vp).expect("draw");
                b.read_pixels().expect("readback");
            }
            let frame_t = f0.elapsed();
            if i >= 30 {
                total.0.push(ms(frame_t));
                prep.0.push(ms(prep_t));
                nodes_drawn.0.push(snap.nodes.len() as f64);
                placeholders += missing;
            }
            if i % 30 == 0 {
                rss_max = rss_max.max(rss_mb());
            }
        }
        let fps = 1000.0 / total.mean();
        r.line(format!(
            "zoom {zoom}: mean {:.2} ms ({fps:.0} fps), p50 {:.2}, p95 {:.2}, p99 {:.2}, max {:.2} ms; CPU prep (cull+snapshot) mean {:.2} ms, p99 {:.2}; visible nodes mean {:.0}, max {:.0}; placeholder draws {placeholders}; cached {}",
            total.mean(), total.pct(0.5), total.pct(0.95), total.pct(0.99), total.pct(1.0),
            prep.mean(), prep.pct(0.99), nodes_drawn.mean(), nodes_drawn.pct(1.0), scene.cached_len()
        ));
    }
    scene.invalidate_all();
    let _ = scene.reload();

    // --- Memory -----------------------------------------------------------------------------
    rss_max = rss_max.max(rss_mb());
    r.line("");
    r.line("## Resident memory (requirement 15.2: < 350 MB)");
    r.line(format!("RSS at start {rss_baseline:.1} MB, after open {rss_open:.1} MB, max sampled during pan {rss_max:.1} MB"));
    r.line(format!("RSS growth from start to max: {:.1} MB", rss_max - rss_baseline));

    if let Some(out) = arg_value(&args, "--out") {
        std::fs::write(out, r.0).expect("write report");
    }
    drop(scene);
    let _ = std::fs::remove_dir_all(dir);
}
