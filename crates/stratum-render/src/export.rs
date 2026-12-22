//! Raster export: renders node subtrees (or the whole page) offscreen and encodes PNG/JPEG.
//!
//! Each export uses its own headless backend, so the on-screen render thread is not disturbed.

use std::time::{Duration, Instant};

use stratum_core::blob::BlobStore;
use stratum_core::scene::{NodeId, Paint, SceneGraph};
use stratum_core::viewport::{Vec2, Viewport};
use vello::peniko::Color;

use crate::backend::{RenderBackend, VelloBackend};
use crate::error::RenderError;
use crate::snapshot::{page_background, RenderSnapshot};

/// What to export.
#[derive(Debug, Clone, PartialEq)]
pub enum ExportTarget {
    /// These nodes and all their descendants.
    Nodes(Vec<NodeId>),
    /// Everything on the page.
    Page,
}

/// Rendered pixels: straight (un-premultiplied) RGBA8, row-major.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExportImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// Colour JPEG output is flattened on: the page colour when the page is shown in
    /// exports, white otherwise.
    pub flatten_rgb: [u8; 3],
}

const IMAGE_LOAD_TIMEOUT: Duration = Duration::from_secs(15);

fn collect_subtree(graph: &SceneGraph, id: NodeId, out: &mut Vec<NodeId>) {
    if !graph.contains(id) || out.contains(&id) {
        return;
    }
    out.push(id);
    for c in graph.children(id) {
        collect_subtree(graph, *c, out);
    }
}

/// Renders `target` at `scale` (pixels per world unit). Images are loaded from `blobs`
/// when given; without a store, image fills show the missing-asset placeholder.
pub fn render_to_rgba_with_blobs(
    graph: &SceneGraph,
    target: &ExportTarget,
    scale: f64,
    blobs: Option<BlobStore>,
) -> Result<ExportImage, RenderError> {
    if !scale.is_finite() || scale <= 0.0 {
        return Err(RenderError::Export(format!("invalid scale {scale}")));
    }
    let mut ids = Vec::new();
    match target {
        ExportTarget::Nodes(roots) => roots.iter().for_each(|r| collect_subtree(graph, *r, &mut ids)),
        ExportTarget::Page => graph.children(graph.root()).iter().for_each(|r| collect_subtree(graph, *r, &mut ids)),
    }
    ids.retain(|id| *id != graph.root());
    let snapshot = RenderSnapshot::build_for_nodes(graph, ids);

    // Bounding box of the target nodes in world units. For a single frame this is the
    // frame itself, so children overflowing it are clipped by the image edge.
    let mut bbox: Option<(f64, f64, f64, f64)> = None;
    let roots: Vec<NodeId> = match target {
        ExportTarget::Nodes(r) => r.clone(),
        ExportTarget::Page => graph.children(graph.root()).to_vec(),
    };
    let in_snapshot = |id: NodeId| snapshot.nodes.iter().any(|n| n.id == id);
    for id in roots.into_iter().filter(|id| in_snapshot(*id)) {
        if let Some((x, y, w, h)) = graph.world_bounds(id).filter(|b| [b.0, b.1, b.2, b.3].iter().all(|v| v.is_finite())) {
            bbox = Some(match bbox {
                None => (x, y, x + w, y + h),
                Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x + w), y1.max(y + h)),
            });
        }
    }
    let Some((x0, y0, x1, y1)) = bbox else {
        return Err(RenderError::Export("nothing to export".into()));
    };
    let wf = ((x1 - x0) * scale).ceil().max(1.0);
    let hf = ((y1 - y0) * scale).ceil().max(1.0);

    let mut backend = VelloBackend::new_headless(1, 1)?;
    let limits = backend.gpu().device.limits();
    let max_edge = limits.max_texture_dimension_2d.min(8192) as f64;
    if wf > max_edge || hf > max_edge {
        return Err(RenderError::Export(format!(
            "export size {wf}x{hf} px exceeds the maximum of {max_edge} px per side; use a smaller scale or fewer nodes"
        )));
    }
    let (width, height) = (wf as u32, hf as u32);
    let padded_row = ((width * 4) as u64).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as u64);
    if padded_row * height as u64 > limits.max_buffer_size {
        return Err(RenderError::Export("export is too large for this GPU; use a smaller scale".into()));
    }

    let page = graph.page_settings();
    let show_bg = page.show_in_exports && page.visible;
    let base = if show_bg {
        let q = |v: f64| v.clamp(0.0, 1.0) as f32;
        Color::new([q(page.color.r), q(page.color.g), q(page.color.b), q(page.opacity)])
    } else {
        Color::TRANSPARENT
    };
    let flatten_rgb = if page.show_in_exports {
        let [r, g, b] = page_background(&page);
        [r, g, b].map(|v| (v * 255.0).round().clamp(0.0, 255.0) as u8)
    } else {
        [255, 255, 255]
    };

    if let Some(store) = blobs {
        backend.images().set_store(Some(store));
    }
    wait_for_images(&backend, &snapshot);

    backend.resize(width, height)?;
    backend.set_background(base);
    let viewport = Viewport { offset: Vec2::new(-x0 * scale, -y0 * scale), zoom: scale };
    backend.draw(&snapshot, &viewport)?;
    // Vello writes straight (un-premultiplied) alpha, which is what PNG expects.
    let frame = backend.read_pixels()?;
    Ok(ExportImage { width, height, rgba: frame.rgba, flatten_rgb })
}

/// Renders `target` at `scale` without an image blob store (see [`render_to_rgba_with_blobs`]).
pub fn render_to_rgba(graph: &SceneGraph, target: &ExportTarget, scale: f64) -> Result<ExportImage, RenderError> {
    render_to_rgba_with_blobs(graph, target, scale, None)
}

/// Starts loading every image used by `snapshot` and waits until none is pending.
fn wait_for_images(backend: &VelloBackend, snapshot: &RenderSnapshot) {
    let hashes: Vec<&str> = snapshot
        .nodes
        .iter()
        .flat_map(|n| n.fills.iter().chain(n.strokes.iter().map(|s| &s.paint)))
        .filter_map(|p| match p {
            Paint::Image { hash } => Some(hash.as_str()),
            Paint::Solid(_) => None,
        })
        .collect();
    let start = Instant::now();
    while start.elapsed() < IMAGE_LOAD_TIMEOUT
        && hashes.iter().any(|h| matches!(backend.images().get(h), crate::images::ImageState::Pending))
    {
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Encodes as PNG with an alpha channel.
pub fn encode_png(img: &ExportImage) -> Result<Vec<u8>, RenderError> {
    use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
    let mut out = Vec::new();
    PngEncoder::new(&mut out)
        .write_image(&img.rgba, img.width, img.height, ExtendedColorType::Rgba8)
        .map_err(|e| RenderError::Export(e.to_string()))?;
    Ok(out)
}

/// Encodes as JPEG at `quality` (clamped to 1..=100), flattened on `img.flatten_rgb`.
pub fn encode_jpeg(img: &ExportImage, quality: u8) -> Result<Vec<u8>, RenderError> {
    use image::{codecs::jpeg::JpegEncoder, ExtendedColorType};
    let bg = img.flatten_rgb.map(|v| v as u32);
    let mut rgb = Vec::with_capacity(img.rgba.len() / 4 * 3);
    for px in img.rgba.chunks_exact(4) {
        let a = px[3] as u32;
        for i in 0..3 {
            rgb.push(((px[i] as u32 * a + bg[i] * (255 - a) + 127) / 255) as u8);
        }
    }
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100))
        .encode(&rgb, img.width, img.height, ExtendedColorType::Rgb8)
        .map_err(|e| RenderError::Export(e.to_string()))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use stratum_core::scene::{NodeData, NodeKind, Op, PropPatch, Rgba};

    fn gpu_available() -> bool {
        match crate::gpu::GpuContext::new_headless() {
            Ok(_) => true,
            Err(e) => {
                eprintln!("skipping GPU test: {e}");
                false
            }
        }
    }

    fn red() -> Paint {
        Paint::Solid(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 })
    }

    fn add_rect(g: &mut SceneGraph, id: u128, x: f64, y: f64, w: f64, h: f64) {
        let mut node = NodeData::new(NodeId(id), NodeKind::Rectangle, x, y, w, h);
        node.fills = vec![red()];
        g.apply(Op::Create { node, parent: g.root(), index: g.children(g.root()).len() }).unwrap();
    }

    fn px(img: &ExportImage, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * img.width + x) * 4) as usize;
        img.rgba[i..i + 4].try_into().unwrap()
    }

    fn set_page(g: &mut SceneGraph, show: bool) {
        let mut page = g.page_settings();
        page.show_in_exports = show;
        page.visible = true;
        page.opacity = 1.0;
        page.color = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 };
        g.apply(Op::SetProps { id: g.root(), props: PropPatch { page: Some(page), ..Default::default() } }).unwrap();
    }

    #[test]
    fn rect_at_2x_doubles_size_and_is_red_on_transparent() {
        if !gpu_available() {
            return;
        }
        let mut g = SceneGraph::new(NodeId(0));
        add_rect(&mut g, 1, 10.0, 20.0, 30.0, 10.0);
        let img = render_to_rgba(&g, &ExportTarget::Nodes(vec![NodeId(1)]), 2.0).unwrap();
        assert_eq!((img.width, img.height), (60, 20));
        assert_eq!(px(&img, 30, 10), [255, 0, 0, 255]);
        assert_eq!(img.flatten_rgb, [255, 255, 255]);
        // PNG round trip keeps size and alpha.
        let png = encode_png(&img).unwrap();
        let back = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(back.dimensions(), (60, 20));
        assert_eq!(back.get_pixel(30, 10).0, [255, 0, 0, 255]);
    }

    #[test]
    fn translucent_pixels_are_straight_alpha() {
        if !gpu_available() {
            return;
        }
        let mut g = SceneGraph::new(NodeId(0));
        add_rect(&mut g, 1, 0.0, 0.0, 10.0, 10.0);
        let half = Paint::Solid(Rgba { r: 0.5, g: 0.0, b: 0.0, a: 0.5 });
        g.apply(Op::SetProps { id: NodeId(1), props: PropPatch { fills: Some(vec![half]), ..Default::default() } }).unwrap();
        let img = render_to_rgba(&g, &ExportTarget::Page, 1.0).unwrap();
        let p = px(&img, 5, 5);
        assert!((p[0] as i32 - 128).abs() <= 2 && (p[3] as i32 - 128).abs() <= 2, "{p:?}");
    }

    #[test]
    fn background_transparent_unless_show_in_exports() {
        if !gpu_available() {
            return;
        }
        let mut g = SceneGraph::new(NodeId(0));
        add_rect(&mut g, 1, 0.0, 0.0, 10.0, 10.0);
        add_rect(&mut g, 2, 20.0, 0.0, 10.0, 10.0);
        set_page(&mut g, false);
        let t = ExportTarget::Page;
        let img = render_to_rgba(&g, &t, 1.0).unwrap();
        assert_eq!((img.width, img.height), (30, 10));
        assert_eq!(px(&img, 15, 5)[3], 0);
        set_page(&mut g, true);
        let img = render_to_rgba(&g, &t, 1.0).unwrap();
        assert_eq!(px(&img, 15, 5), [0, 0, 255, 255]);
        assert_eq!(px(&img, 5, 5), [255, 0, 0, 255]);
        assert_eq!(img.flatten_rgb, [0, 0, 255]);
    }

    #[test]
    fn nodes_outside_target_are_excluded() {
        if !gpu_available() {
            return;
        }
        let mut g = SceneGraph::new(NodeId(0));
        add_rect(&mut g, 1, 0.0, 0.0, 10.0, 10.0);
        add_rect(&mut g, 2, 5.0, 0.0, 10.0, 10.0);
        g.apply(Op::SetProps { id: NodeId(2), props: PropPatch { fills: Some(vec![Paint::Solid(Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 })]), ..Default::default() } }).unwrap();
        let img = render_to_rgba(&g, &ExportTarget::Nodes(vec![NodeId(1)]), 1.0).unwrap();
        assert_eq!((img.width, img.height), (10, 10));
        let img2 = render_to_rgba(&g, &ExportTarget::Nodes(vec![NodeId(2)]), 1.0).unwrap();
        assert_eq!(px(&img2, 0, 5), [0, 0, 255, 255]);
        // Node 2 overlaps x 5..10 of node 1 but node 1's export must not show more than its bounds.
        assert_eq!(px(&img, 9, 5), [255, 0, 0, 255]);
    }

    #[test]
    fn jpeg_round_trip_roughly_matches_and_flattens() {
        if !gpu_available() {
            return;
        }
        let mut g = SceneGraph::new(NodeId(0));
        add_rect(&mut g, 1, 0.0, 0.0, 16.0, 16.0);
        add_rect(&mut g, 2, 32.0, 0.0, 16.0, 16.0);
        let img = render_to_rgba(&g, &ExportTarget::Page, 1.0).unwrap();
        let jpg = encode_jpeg(&img, 95).unwrap();
        let back = image::load_from_memory(&jpg).unwrap().to_rgb8();
        assert_eq!(back.dimensions(), (48, 16));
        let close = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| (*x as i32 - y as i32).abs() < 30);
        assert!(close(back.get_pixel(8, 8).0, [255, 0, 0]));
        assert!(close(back.get_pixel(24, 8).0, [255, 255, 255]));
    }

    #[test]
    fn too_large_export_is_a_clear_error() {
        if !gpu_available() {
            return;
        }
        let mut g = SceneGraph::new(NodeId(0));
        add_rect(&mut g, 1, 0.0, 0.0, 5000.0, 10.0);
        let err = render_to_rgba(&g, &ExportTarget::Nodes(vec![NodeId(1)]), 4.0).unwrap_err();
        assert!(err.to_string().contains("exceeds"), "{err}");
    }

    #[test]
    fn empty_target_and_bad_scale_are_errors() {
        let g = SceneGraph::new(NodeId(0));
        assert!(render_to_rgba(&g, &ExportTarget::Page, 1.0).is_err());
        assert!(render_to_rgba(&g, &ExportTarget::Page, 0.0).is_err());
    }
}
