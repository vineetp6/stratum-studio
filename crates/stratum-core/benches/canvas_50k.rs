//! Criterion benchmarks for viewport culling and hit testing on a 50,000-node document
//! (requirement 15.1). Run with `cargo bench -p stratum-core`.
//!
//! A 60 fps pan has a 16.6 ms frame budget; cull and hit-test must use a small part of it.
//! Both the full `SceneGraph` and the paged compact table are measured.

use criterion::{black_box, criterion_group, criterion_main, Criterion};
use stratum_core::paged::PagedScene;
use stratum_core::scene::SceneGraph;
use stratum_core::store::Store;
use stratum_core::synthetic::generate_document;
use stratum_core::viewport::{Point, Rect};

const NODES: usize = 50_000;
/// A 1920x1080 screen at 100% zoom, and the same screen at 10% zoom (about 100 frames' worth of area).
const VIEW_100: (f64, f64) = (1920.0, 1080.0);
const VIEW_10: (f64, f64) = (19_200.0, 10_800.0);

fn setup() -> (SceneGraph, PagedScene, std::path::PathBuf) {
    let g = generate_document(NODES);
    let dir = std::env::temp_dir().join(format!("stratum-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let db = dir.join("doc.sqlite");
    let _ = std::fs::remove_file(&db);
    let store = Store::open(&db).unwrap();
    store.init_document(&g).unwrap();
    drop(store);
    let paged = PagedScene::open(&db).unwrap();
    (g, paged, dir)
}

fn bench_cull_and_hit_test(c: &mut Criterion) {
    let (graph, paged, dir) = setup();
    assert_eq!(paged.spatial_index().len(), NODES);

    // Pan positions inside the first frame row, so each iteration hits different tree nodes.
    let views = |(w, h): (f64, f64)| -> Vec<Rect> {
        (0..64).map(|i| Rect::new(i as f64 * 97.0, i as f64 * 53.0, w, h)).collect()
    };
    let rects_100 = views(VIEW_100);
    let rects_10 = views(VIEW_10);

    let mut g = c.benchmark_group("cull_50k");
    for (name, rects) in [("1080p_zoom100", &rects_100), ("1080p_zoom10", &rects_10)] {
        let mut i = 0;
        g.bench_function(format!("spatial_index_{name}"), |b| {
            b.iter(|| {
                i = (i + 1) % rects.len();
                black_box(graph.spatial_index().query_rect(black_box(rects[i])))
            })
        });
        let mut i = 0;
        g.bench_function(format!("paged_cull_sorted_{name}"), |b| {
            b.iter(|| {
                i = (i + 1) % rects.len();
                black_box(paged.cull(black_box(rects[i])))
            })
        });
    }
    g.finish();

    let points: Vec<Point> = (0..256).map(|i| Point::new(30.0 + i as f64 * 61.0, 30.0 + i as f64 * 37.0)).collect();
    let mut g = c.benchmark_group("hit_test_50k");
    let mut i = 0;
    g.bench_function("scene_graph", |b| {
        b.iter(|| {
            i = (i + 1) % points.len();
            black_box(graph.hit_test(black_box(points[i])))
        })
    });
    let mut i = 0;
    g.bench_function("paged", |b| {
        b.iter(|| {
            i = (i + 1) % points.len();
            black_box(paged.hit_test(black_box(points[i])))
        })
    });
    g.finish();

    drop(paged);
    let _ = std::fs::remove_dir_all(dir);
}

criterion_group!(benches, bench_cull_and_hit_test);
criterion_main!(benches);
