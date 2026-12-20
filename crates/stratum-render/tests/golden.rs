//! Headless golden-image tests for rendering properties and sub-pixel placement
//! (Requirements 2.2, 2.6).
//!
//! Each case renders a small scene on the headless wgpu adapter and compares it with
//! `tests/golden/<name>.png` using a tolerance (see `CHANNEL_TOLERANCE` and
//! `MAX_BAD_FRACTION`), because adapters differ slightly in anti-aliasing.
//!
//! Cases skip with a message when the machine has no usable adapter.
//!
//! Regenerating goldens: run with `STRATUM_UPDATE_GOLDEN=1`, review the PNG diff, commit.
//!
//! ```text
//! STRATUM_UPDATE_GOLDEN=1 cargo test -p stratum-render --test golden      (bash)
//! $env:STRATUM_UPDATE_GOLDEN=1; cargo test -p stratum-render --test golden (PowerShell)
//! ```
//!
//! On a mismatch the actual output is written to `tests/golden/<name>.actual.png`.

use std::path::PathBuf;

use stratum_core::scene::*;
use stratum_core::viewport::{Size, Viewport};
use stratum_render::{Frame, RenderBackend, RenderError, RenderSnapshot, VelloBackend};

const SIZE: u32 = 64;
/// Max allowed per-channel difference for a pixel to count as matching.
const CHANNEL_TOLERANCE: u8 = 8;
/// Fraction of pixels allowed to exceed `CHANNEL_TOLERANCE`.
const MAX_BAD_FRACTION: f64 = 0.005;

fn solid(r: f64, g: f64, b: f64) -> Paint {
    Paint::Solid(Rgba { r, g, b, a: 1.0 })
}

fn add(g: &mut SceneGraph, mut n: NodeData) {
    let idx = g.children(NodeId(0)).len();
    n.name = "n".into();
    g.apply(Op::Create { node: n, parent: NodeId(0), index: idx }).unwrap();
}

fn node(kind: NodeKind, x: f64, y: f64, w: f64, h: f64) -> NodeData {
    NodeData::new(NodeId(1), kind, x, y, w, h)
}

fn golden_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests").join("golden")
}

/// Serialises GPU use: creating several headless devices at once is flaky on some drivers.
static GPU_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn render(n: NodeData) -> Option<Frame> {
    let _guard = GPU_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let mut backend = match VelloBackend::new_headless(SIZE, SIZE) {
        Ok(b) => b,
        Err(RenderError::NoAdapter { .. }) => {
            eprintln!("skipping: no GPU adapter");
            return None;
        }
        Err(e) => panic!("{e}"),
    };
    let mut g = SceneGraph::new(NodeId(0));
    // Goldens were recorded on a white canvas; the default page colour is E5E5E5.
    let white = PageSettings { color: Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 }, ..PageSettings::default() };
    g.apply(Op::SetProps { id: NodeId(0), props: PropPatch { page: Some(white), ..Default::default() } }).unwrap();
    add(&mut g, n);
    let vp = Viewport::default();
    let snap = RenderSnapshot::build(&g, &vp, Size::new(SIZE as f64, SIZE as f64));
    backend.draw(&snap, &vp).unwrap();
    Some(backend.read_pixels().unwrap())
}

fn check(name: &str, n: NodeData) {
    let Some(frame) = render(n) else { return };
    let dir = golden_dir();
    let path = dir.join(format!("{name}.png"));

    if std::env::var_os("STRATUM_UPDATE_GOLDEN").is_some() {
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbaImage::from_raw(frame.width, frame.height, frame.rgba.clone())
            .unwrap()
            .save(&path)
            .unwrap();
        eprintln!("updated golden {}", path.display());
        return;
    }

    let expected = image::open(&path)
        .unwrap_or_else(|e| {
            panic!(
                "missing golden {} ({e}). Generate it with STRATUM_UPDATE_GOLDEN=1 cargo test -p stratum-render --test golden",
                path.display()
            )
        })
        .to_rgba8();
    assert_eq!(
        (expected.width(), expected.height()),
        (frame.width, frame.height),
        "golden {name} has a different size"
    );

    let bad = expected
        .as_raw()
        .chunks_exact(4)
        .zip(frame.rgba.chunks_exact(4))
        .filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > CHANNEL_TOLERANCE))
        .count();
    let fraction = bad as f64 / (frame.width * frame.height) as f64;
    if fraction > MAX_BAD_FRACTION {
        let actual = dir.join(format!("{name}.actual.png"));
        let _ = image::RgbaImage::from_raw(frame.width, frame.height, frame.rgba).unwrap().save(&actual);
        panic!(
            "{name}: {bad} pixels differ by more than {CHANNEL_TOLERANCE} ({:.2}% > {:.2}%). Actual written to {}",
            fraction * 100.0,
            MAX_BAD_FRACTION * 100.0,
            actual.display()
        );
    }
}

#[test]
fn golden_fill() {
    let mut n = node(NodeKind::Rectangle, 8.0, 8.0, 48.0, 48.0);
    n.fills = vec![solid(0.9, 0.2, 0.1)];
    check("fill", n);
}

#[test]
fn golden_stroke() {
    let mut n = node(NodeKind::Rectangle, 12.0, 12.0, 40.0, 40.0);
    n.fills = vec![solid(1.0, 1.0, 0.6)];
    n.strokes = vec![Stroke { paint: solid(0.0, 0.0, 0.8), width: 4.0 }];
    check("stroke", n);
}

#[test]
fn golden_corner_radius() {
    let mut n = node(NodeKind::Frame, 8.0, 8.0, 48.0, 48.0);
    n.fills = vec![solid(0.1, 0.6, 0.3)];
    n.corner_radius = 16.0;
    check("corner_radius", n);
}

#[test]
fn golden_opacity() {
    let mut n = node(NodeKind::Rectangle, 8.0, 8.0, 48.0, 48.0);
    n.fills = vec![solid(0.0, 0.0, 0.0)];
    n.opacity = 0.4;
    check("opacity", n);
}

#[test]
fn golden_ellipse() {
    let mut n = node(NodeKind::Ellipse, 6.0, 14.0, 52.0, 36.0);
    n.fills = vec![solid(0.5, 0.1, 0.7)];
    check("ellipse", n);
}

#[test]
fn golden_text() {
    let mut n = node(NodeKind::Text, 6.0, 12.0, 52.0, 40.0);
    n.fills = vec![solid(0.0, 0.0, 0.0)];
    n.text = Some(TextProps {
        string: "Hi".into(),
        family: "Inter".into(),
        size: 32.0,
        weight: 700,
        line_height: 1.2,
        letter_spacing: 0.0,
        align: TextAlign::Left,
        auto_width: false,
    });
    check("text", n);
}

#[test]
fn golden_subpixel_placement() {
    let mut n = node(NodeKind::Rectangle, 10.5, 10.25, 30.5, 30.75);
    n.fills = vec![solid(0.0, 0.0, 0.0)];
    check("subpixel", n);
}
