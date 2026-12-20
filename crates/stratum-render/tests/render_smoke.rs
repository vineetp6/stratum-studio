//! Headless end-to-end check: scene graph -> snapshot -> vello -> pixels.
//! Skips (with a message) when the machine has no usable adapter.

use stratum_core::scene::*;
use stratum_core::viewport::{Size, Viewport};
use stratum_render::{RenderBackend, RenderError, RenderSnapshot, VelloBackend};

/// Default page background E5E5E5.
const BG: [u8; 4] = [229, 229, 229, 255];

fn px(f: &stratum_render::Frame, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * f.width + x) * 4) as usize;
    [f.rgba[i], f.rgba[i + 1], f.rgba[i + 2], f.rgba[i + 3]]
}

fn solid(r: f64, g: f64, b: f64) -> Paint {
    Paint::Solid(Rgba { r, g, b, a: 1.0 })
}

fn add(g: &mut SceneGraph, mut n: NodeData) {
    let idx = g.children(NodeId(0)).len();
    n.name = "n".into();
    g.apply(Op::Create { node: n, parent: NodeId(0), index: idx }).unwrap();
}

#[test]
fn draws_shapes_text_opacity_and_subpixel_edges() {
    let mut backend = match VelloBackend::new_headless(100, 100) {
        Ok(b) => b,
        Err(RenderError::NoAdapter { .. }) => {
            eprintln!("skipping: no GPU adapter");
            return;
        }
        Err(e) => panic!("{e}"),
    };

    let mut g = SceneGraph::new(NodeId(0));
    // Red rectangle with a half-pixel left edge.
    let mut r = NodeData::new(NodeId(1), NodeKind::Rectangle, 10.5, 10.0, 20.0, 20.0);
    r.fills = vec![solid(1.0, 0.0, 0.0)];
    add(&mut g, r);
    // Blue ellipse at 50% opacity over white.
    let mut e = NodeData::new(NodeId(2), NodeKind::Ellipse, 50.0, 10.0, 40.0, 40.0);
    e.fills = vec![solid(0.0, 0.0, 1.0)];
    e.opacity = 0.5;
    add(&mut g, e);
    // Green rounded frame: the corner pixel stays background.
    let mut f = NodeData::new(NodeId(3), NodeKind::Frame, 10.0, 60.0, 30.0, 30.0);
    f.fills = vec![solid(0.0, 1.0, 0.0)];
    f.corner_radius = 15.0;
    add(&mut g, f);
    // Black text.
    let mut t = NodeData::new(NodeId(4), NodeKind::Text, 50.0, 60.0, 45.0, 30.0);
    t.fills = vec![solid(0.0, 0.0, 0.0)];
    t.text = Some(TextProps {
        string: "HH".into(),
        family: "Inter".into(),
        size: 24.0,
        weight: 700,
        line_height: 1.2,
        letter_spacing: 0.0,
        align: TextAlign::Left,
        auto_width: false,
    });
    add(&mut g, t);

    let vp = Viewport::default();
    let snap = RenderSnapshot::build(&g, &vp, Size::new(100.0, 100.0));
    assert_eq!(snap.nodes.len(), 4);
    backend.draw(&snap, &vp).unwrap();
    let frame = backend.read_pixels().unwrap();
    assert_eq!((frame.width, frame.height), (100, 100));

    assert_eq!(px(&frame, 5, 5), BG, "background");
    assert_eq!(px(&frame, 20, 20), [255, 0, 0, 255], "rect interior");
    // Pixel column 10 is half covered by the rect edge at x = 10.5: blended, not red, not white.
    let edge = px(&frame, 10, 20);
    assert!(edge[0] > 229 && edge[1] > 90 && edge[1] < 165, "sub-pixel edge was {edge:?}");
    let ell = px(&frame, 70, 30);
    assert!(ell[0] > 110 && ell[0] < 145 && ell[2] > 229, "half-opacity ellipse was {ell:?}");
    assert_eq!(px(&frame, 11, 61), BG, "rounded corner is empty");
    assert_eq!(px(&frame, 25, 75), [0, 255, 0, 255], "frame interior");
    let dark = (50..95).flat_map(|x| (60..90).map(move |y| (x, y))).filter(|&(x, y)| px(&frame, x, y)[0] < 64).count();
    assert!(dark > 20, "expected text pixels, found {dark}");
}

#[test]
fn image_fill_draws_placeholder_then_texture_and_reports_missing() {
    use stratum_core::blob::BlobStore;
    use stratum_render::ImageEvent;

    let mut backend = match VelloBackend::new_headless(40, 40) {
        Ok(b) => b,
        Err(RenderError::NoAdapter { .. }) => {
            eprintln!("skipping: no GPU adapter");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    let root = std::env::temp_dir().join(format!("stratum-render-img-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let store = BlobStore::open(&root).unwrap();
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(8, 8, image::Rgba([0, 0, 255, 255]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let good = store.put(&png.into_inner()).unwrap();
    let absent = "f".repeat(64);
    backend.images().set_store(Some(store));

    let mut g = SceneGraph::new(NodeId(0));
    let mut a = NodeData::new(NodeId(1), NodeKind::Rectangle, 0.0, 0.0, 20.0, 20.0);
    a.fills = vec![Paint::Image { hash: good }];
    add(&mut g, a);
    let mut b = NodeData::new(NodeId(2), NodeKind::Rectangle, 20.0, 20.0, 20.0, 20.0);
    b.fills = vec![Paint::Image { hash: absent.clone() }];
    add(&mut g, b);

    let vp = Viewport::default();
    let snap = RenderSnapshot::build(&g, &vp, Size::new(40.0, 40.0));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let mut events = Vec::new();
    loop {
        backend.draw(&snap, &vp).unwrap();
        let frame = backend.read_pixels().unwrap();
        events.extend(backend.images().drain_events());
        if px(&frame, 5, 15) == [0, 0, 255, 255] {
            // Missing asset keeps the grey placeholder.
            let p = px(&frame, 22, 30);
            assert!(p[0] == p[1] && p[1] == p[2] && p[0] > 100 && p[0] < 240, "placeholder was {p:?}");
            break;
        }
        assert!(std::time::Instant::now() < deadline, "image never loaded");
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert!(events
        .iter()
        .any(|e| matches!(e, ImageEvent::Missing { hash, .. } if *hash == absent)));
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn draws_line_arrow_polygon_and_star() {
    let mut backend = match VelloBackend::new_headless(100, 100) {
        Ok(b) => b,
        Err(RenderError::NoAdapter { .. }) => {
            eprintln!("skipping: no GPU adapter");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    let black = || Stroke { paint: solid(0.0, 0.0, 0.0), width: 4.0 };
    let mut g = SceneGraph::new(NodeId(0));
    // Horizontal line (zero height).
    let mut a = NodeData::new(NodeId(1), NodeKind::Line, 5.0, 20.0, 40.0, 0.0);
    a.strokes = vec![black()];
    add(&mut g, a);
    // Line from bottom-left to top-right.
    let mut b = NodeData::new(NodeId(2), NodeKind::Line, 5.0, 40.0, 40.0, 40.0);
    b.flip = true;
    b.strokes = vec![black()];
    add(&mut g, b);
    // Arrow pointing right; its head sweeps back from (90, 10).
    let mut c = NodeData::new(NodeId(3), NodeKind::Arrow, 50.0, 10.0, 40.0, 0.0);
    c.strokes = vec![black()];
    add(&mut g, c);
    let mut d = NodeData::new(NodeId(4), NodeKind::Polygon, 50.0, 30.0, 40.0, 40.0);
    d.fills = vec![solid(1.0, 0.0, 0.0)];
    add(&mut g, d);
    let mut e = NodeData::new(NodeId(5), NodeKind::Star, 5.0, 70.0, 28.0, 28.0);
    e.fills = vec![solid(0.0, 1.0, 0.0)];
    add(&mut g, e);

    let vp = Viewport::default();
    let snap = RenderSnapshot::build(&g, &vp, Size::new(100.0, 100.0));
    assert_eq!(snap.nodes.len(), 5);
    backend.draw(&snap, &vp).unwrap();
    let f = backend.read_pixels().unwrap();

    assert_eq!(px(&f, 25, 19), [0, 0, 0, 255], "horizontal line");
    assert_eq!(px(&f, 25, 59), [0, 0, 0, 255], "flipped diagonal midpoint");
    assert_eq!(px(&f, 10, 45), BG, "flipped line leaves the top-left corner empty");
    assert_eq!(px(&f, 70, 9), [0, 0, 0, 255], "arrow shaft");
    assert!(px(&f, 83, 14)[0] < 100, "arrow head");
    assert_eq!(px(&f, 70, 50), [255, 0, 0, 255], "triangle interior");
    assert_eq!(px(&f, 52, 32), BG, "triangle corner is empty");
    assert_eq!(px(&f, 19, 84), [0, 255, 0, 255], "star interior");
    assert_eq!(px(&f, 6, 71), BG, "star bounding-box corner is empty");
}

#[test]
fn draws_vector_paths_scaled_to_their_bounds() {
    use stratum_core::vector::{PathCmd, VectorPath};
    let mut backend = match VelloBackend::new_headless(100, 100) {
        Ok(b) => b,
        Err(RenderError::NoAdapter { .. }) => {
            eprintln!("skipping: no GPU adapter");
            return;
        }
        Err(e) => panic!("{e}"),
    };
    let mut g = SceneGraph::new(NodeId(0));
    // Closed filled triangle, natural size 20x20 drawn into 40x40 bounds.
    let mut a = NodeData::new(NodeId(1), NodeKind::Vector, 5.0, 5.0, 40.0, 40.0);
    a.path = Some(VectorPath {
        cmds: vec![PathCmd::MoveTo((0.0, 0.0)), PathCmd::LineTo((20.0, 0.0)), PathCmd::LineTo((0.0, 20.0)), PathCmd::Close],
        width: 20.0,
        height: 20.0,
    });
    a.fills = vec![solid(1.0, 0.0, 0.0)];
    add(&mut g, a);
    // Open stroked curve: unfilled even though it has a fill.
    let mut b = NodeData::new(NodeId(2), NodeKind::Vector, 50.0, 60.0, 40.0, 20.0);
    b.path = Some(VectorPath {
        cmds: vec![PathCmd::MoveTo((0.0, 10.0)), PathCmd::LineTo((20.0, 10.0)), PathCmd::LineTo((20.0, 0.0))],
        width: 20.0,
        height: 10.0,
    });
    b.fills = vec![solid(0.0, 1.0, 0.0)];
    b.strokes = vec![Stroke { paint: solid(0.0, 0.0, 0.0), width: 4.0 }];
    add(&mut g, b);
    let vp = Viewport::default();
    let snap = RenderSnapshot::build(&g, &vp, Size::new(100.0, 100.0));
    backend.draw(&snap, &vp).unwrap();
    let f = backend.read_pixels().unwrap();
    assert_eq!(px(&f, 15, 15), [255, 0, 0, 255], "scaled triangle interior");
    assert_eq!(px(&f, 40, 40), BG, "beyond the triangle hypotenuse");
    // Natural y 10 of height 10 -> bottom of the bounds (y = 80), natural x 20 -> x = 90.
    assert_eq!(px(&f, 70, 79), [0, 0, 0, 255], "scaled stroke");
    assert_eq!(px(&f, 70, 70), BG, "open path is not filled");
}

fn frame_with_page(page: PageSettings) -> Option<stratum_render::Frame> {
    let mut backend = match VelloBackend::new_headless(16, 16) {
        Ok(b) => b,
        Err(RenderError::NoAdapter { .. }) => {
            eprintln!("skipping: no GPU adapter");
            return None;
        }
        Err(e) => panic!("{e}"),
    };
    let mut g = SceneGraph::new(NodeId(0));
    g.apply(Op::SetProps { id: NodeId(0), props: PropPatch { page: Some(page), ..Default::default() } }).unwrap();
    let vp = Viewport::default();
    backend.draw(&RenderSnapshot::build(&g, &vp, Size::new(16.0, 16.0)), &vp).unwrap();
    Some(backend.read_pixels().unwrap())
}

#[test]
fn background_uses_page_colour_opacity_and_visibility() {
    let red = Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 };
    let page = PageSettings { color: red, ..PageSettings::default() };
    if let Some(f) = frame_with_page(page) {
        assert_eq!(px(&f, 8, 8), [255, 0, 0, 255], "page colour");
    }
    // 50% opacity composites over white.
    if let Some(f) = frame_with_page(PageSettings { opacity: 0.5, ..page }) {
        let p = px(&f, 8, 8);
        assert!(p[0] == 255 && (126..=129).contains(&p[1]) && (126..=129).contains(&p[2]), "half opacity was {p:?}");
    }
    // A hidden page background falls back to the default colour.
    if let Some(f) = frame_with_page(PageSettings { visible: false, ..page }) {
        assert_eq!(px(&f, 8, 8), BG, "hidden background");
    }
}