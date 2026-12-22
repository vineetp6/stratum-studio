//! End-to-end export check: one document with a frame, rectangle, text and vector is exported
//! to PNG, JPEG, SVG and PDF files, and each file is checked for content and magic bytes.
//! PNG/JPEG need a GPU adapter and are skipped (with a message) without one.

use stratum_core::scene::*;
use stratum_core::vector::{PathCmd, VectorPath};
use stratum_render::export::{encode_jpeg, encode_png, render_to_rgba, ExportTarget};
use stratum_render::pdf::export_pdf;
use stratum_render::svg::export_svg;
use stratum_render::{GpuContext, RenderError};

fn solid(r: f64, g: f64, b: f64) -> Paint {
    Paint::Solid(Rgba { r, g, b, a: 1.0 })
}

fn add(g: &mut SceneGraph, id: u128, parent: u128, kind: NodeKind, b: (f64, f64, f64, f64), f: impl FnOnce(&mut NodeData)) {
    let mut node = NodeData::new(NodeId(id), kind, b.0, b.1, b.2, b.3);
    node.name = format!("n{id}");
    f(&mut node);
    let index = g.children(NodeId(parent)).len();
    g.apply(Op::Create { node, parent: NodeId(parent), index }).unwrap();
}

fn sample() -> SceneGraph {
    let mut g = SceneGraph::new(NodeId(0));
    add(&mut g, 1, 0, NodeKind::Frame, (0.0, 0.0, 200.0, 120.0), |n| n.fills = vec![solid(1.0, 1.0, 1.0)]);
    add(&mut g, 2, 1, NodeKind::Rectangle, (10.0, 10.0, 60.0, 40.0), |n| n.fills = vec![solid(1.0, 0.0, 0.0)]);
    add(&mut g, 3, 1, NodeKind::Text, (80.0, 10.0, 100.0, 30.0), |n| {
        n.fills = vec![solid(0.0, 0.0, 0.0)];
        n.text = Some(TextProps {
            string: "Hello".into(),
            family: "Inter".into(),
            size: 20.0,
            weight: 400,
            line_height: 1.2,
            letter_spacing: 0.0,
            align: TextAlign::Left,
            auto_width: false,
        });
    });
    add(&mut g, 4, 1, NodeKind::Vector, (10.0, 60.0, 40.0, 40.0), |n| {
        n.fills = vec![solid(0.0, 0.0, 1.0)];
        n.path = Some(VectorPath {
            cmds: vec![PathCmd::MoveTo((0.0, 0.0)), PathCmd::LineTo((10.0, 0.0)), PathCmd::CubicTo((10.0, 5.0), (5.0, 10.0), (0.0, 10.0)), PathCmd::Close],
            width: 10.0,
            height: 10.0,
        });
    });
    g
}

fn write_checked(dir: &std::path::Path, name: &str, bytes: &[u8]) -> Vec<u8> {
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    let back = std::fs::read(&path).unwrap();
    assert!(!back.is_empty(), "{name} is empty");
    back
}

#[test]
fn exports_png_jpeg_svg_pdf_with_valid_headers() {
    let dir = std::env::temp_dir().join(format!("stratum-export-e2e-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let g = sample();
    let target = ExportTarget::Page;

    let svg = export_svg(&g, &target, None).unwrap();
    let svg = write_checked(&dir, "out.svg", svg.as_bytes());
    let head = String::from_utf8_lossy(&svg[..svg.len().min(64)]).trim_start().to_string();
    assert!(head.starts_with("<svg") || head.starts_with("<?xml"), "svg header: {head}");

    let pdf = export_pdf(&g, &target, None).unwrap();
    let pdf = write_checked(&dir, "out.pdf", &pdf);
    assert!(pdf.starts_with(b"%PDF"), "pdf header");

    match GpuContext::new_headless() {
        Ok(_) => {
            let img = render_to_rgba(&g, &target, 1.0).unwrap();
            let png = write_checked(&dir, "out.png", &encode_png(&img).unwrap());
            assert!(png.starts_with(b"\x89PNG"), "png header");
            let jpg = write_checked(&dir, "out.jpg", &encode_jpeg(&img, 90).unwrap());
            assert!(jpg.starts_with(&[0xFF, 0xD8]), "jpeg header");
        }
        Err(RenderError::NoAdapter { .. }) => eprintln!("skipping PNG/JPEG: no GPU adapter"),
        Err(e) => panic!("{e}"),
    }
    let _ = std::fs::remove_dir_all(&dir);
}
