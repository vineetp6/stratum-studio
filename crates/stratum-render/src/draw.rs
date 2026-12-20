//! Encodes a [`RenderSnapshot`] into a vello [`Scene`].

use stratum_core::scene::{NodeKind, Paint, Rgba};
use stratum_core::viewport::Viewport;
use stratum_core::shape::{line_endpoints, polygon_vertices};
use vello::kurbo::{Affine, BezPath, Cap, Ellipse, Join, Line, Point, Rect, RoundedRect, Shape, Stroke};
use vello::peniko::{Brush, Color, Fill, ImageBrush, ImageQuality, ImageSampler};
use vello::Scene;

use crate::images::{ImageLoader, ImageState};
use crate::snapshot::{RenderNode, RenderSnapshot};
use crate::text::FontLibrary;

/// Colour of the missing-asset placeholder (also used for the cross drawn over it).
const IMAGE_PLACEHOLDER: Rgba = Rgba { r: 0.8, g: 0.8, b: 0.8, a: 1.0 };

/// World to screen transform: `screen = world * zoom + offset`.
pub fn world_to_screen(vp: &Viewport) -> Affine {
    Affine::new([vp.zoom, 0.0, 0.0, vp.zoom, vp.offset.x, vp.offset.y])
}

fn color(c: Rgba, opacity: f64) -> Color {
    let q = |v: f64| if v.is_finite() { v.clamp(0.0, 1.0) as f32 } else { 0.0 };
    Color::new([q(c.r), q(c.g), q(c.b), q(c.a * opacity)])
}

/// A paint turned into a vello brush, with the brush-space transform images need.
struct Resolved {
    brush: Brush,
    transform: Option<Affine>,
    /// Image is missing: the caller also draws a cross over the placeholder.
    missing: bool,
}

fn solid(brush: Color) -> Resolved {
    Resolved { brush: Brush::Solid(brush), transform: None, missing: false }
}

/// Resolves `p` for node `n`. Image fills are scaled to cover the node bounds (centred,
/// aspect preserved, overflow clipped by the shape) and sampled from the mip level that
/// matches the on-screen size. While an image loads or when it is missing, a grey
/// placeholder is used instead.
fn resolve(p: &Paint, n: &RenderNode, zoom: f64, images: &ImageLoader) -> Resolved {
    let hash = match p {
        Paint::Solid(c) => return solid(color(*c, n.opacity)),
        Paint::Image { hash } => hash,
    };
    match images.get(hash) {
        ImageState::Ready(chain) => {
            let b = n.bounds;
            let (fw, fh) = (chain.width as f64, chain.height as f64);
            let cover = (b.w / fw).max(b.h / fh);
            let level = chain.level_for_scale(cover * zoom);
            let img = chain.levels[level].clone();
            let (sx, sy) = (cover * fw / img.width as f64, cover * fh / img.height as f64);
            let ox = b.x + (b.w - fw * cover) / 2.0;
            let oy = b.y + (b.h - fh * cover) / 2.0;
            let alpha = if n.opacity.is_finite() { n.opacity.clamp(0.0, 1.0) as f32 } else { 0.0 };
            let sampler = ImageSampler::new().with_quality(ImageQuality::Medium).with_alpha(alpha);
            Resolved {
                brush: Brush::Image(ImageBrush { image: img, sampler }),
                transform: Some(Affine::translate((ox, oy)) * Affine::scale_non_uniform(sx, sy)),
                missing: false,
            }
        }
        ImageState::Pending => solid(color(Rgba { r: 0.9, g: 0.9, b: 0.9, a: 1.0 }, n.opacity)),
        ImageState::Missing => Resolved { missing: true, ..solid(color(IMAGE_PLACEHOLDER, n.opacity)) },
    }
}

/// Fills and strokes `shape` with the node's paints. Fills paint first, then strokes,
/// each in list order. Strokes are centred on the shape edge.
fn paint_shape(scene: &mut Scene, t: Affine, n: &RenderNode, zoom: f64, images: &ImageLoader, shape: &impl Shape) {
    for f in &n.fills {
        let r = resolve(f, n, zoom, images);
        scene.fill(Fill::NonZero, t, &r.brush, r.transform, shape);
        if r.missing && zoom.is_finite() && zoom > 0.0 {
            let b = n.bounds;
            let cross = color(Rgba { r: 0.55, g: 0.55, b: 0.55, a: 1.0 }, n.opacity);
            let style = Stroke::new(1.5 / zoom);
            scene.stroke(&style, t, cross, None, &Line::new((b.x, b.y), (b.x + b.w, b.y + b.h)));
            scene.stroke(&style, t, cross, None, &Line::new((b.x + b.w, b.y), (b.x, b.y + b.h)));
        }
    }
    for s in &n.strokes {
        if s.width.is_finite() && s.width > 0.0 {
            let r = resolve(&s.paint, n, zoom, images);
            scene.stroke(&Stroke::new(s.width), t, &r.brush, r.transform, shape);
        }
    }
}
fn draw_text(scene: &mut Scene, t: Affine, n: &RenderNode, fonts: &FontLibrary) {
    let Some(props) = &n.text else { return };
    let Some(layout) = fonts.layout(props, n.bounds.w) else { return };
    let brush = n
        .fills
        .iter()
        .find_map(|f| match f {
            Paint::Solid(c) => Some(color(*c, n.opacity)),
            Paint::Image { .. } => None,
        })
        .unwrap_or_else(|| color(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }, n.opacity));
    let origin = t * Affine::translate((n.bounds.x, n.bounds.y));
    scene
        .draw_glyphs(&layout.font)
        .transform(origin)
        .font_size(props.size as f32)
        .normalized_coords(&layout.coords)
        .brush(brush)
        .draw(Fill::NonZero, layout.glyphs.into_iter());
}

/// Strokes a line or arrow. Fills do not apply. An arrow gets an open head at its end
/// point, sized from the stroke width.
fn draw_line(scene: &mut Scene, t: Affine, n: &RenderNode, zoom: f64, images: &ImageLoader) {
    let b = n.bounds;
    let (a, e) = line_endpoints(b.x, b.y, b.w, b.h, n.flip);
    let mut path = BezPath::new();
    path.move_to(a);
    path.line_to(e);
    if n.kind == NodeKind::Arrow {
        let (dx, dy) = (e.0 - a.0, e.1 - a.1);
        let len = dx.hypot(dy);
        if len > 0.0 {
            let width = n.strokes.iter().map(|s| s.width).filter(|w| w.is_finite()).fold(1.0, f64::max);
            let head = (width * 4.0).max(10.0).min(len);
            let (ux, uy) = (dx / len, dy / len);
            let spread = std::f64::consts::FRAC_PI_6;
            for sign in [-1.0, 1.0] {
                let (s, c) = (sign * spread).sin_cos();
                let (rx, ry) = (ux * c - uy * s, ux * s + uy * c);
                path.move_to(e);
                path.line_to((e.0 - rx * head, e.1 - ry * head));
            }
        }
    }
    for s in &n.strokes {
        if s.width.is_finite() && s.width > 0.0 {
            let r = resolve(&s.paint, n, zoom, images);
            let style = Stroke::new(s.width).with_caps(Cap::Round);
            scene.stroke(&style, t, &r.brush, r.transform, &path);
        }
    }
}

/// Draws a vector path scaled to the node bounds: fills (closed subpaths only, non-zero rule),
/// then strokes with round joins and caps.
fn draw_vector(scene: &mut Scene, t: Affine, n: &RenderNode, zoom: f64, images: &ImageLoader) {
    let Some(p) = &n.path else { return };
    let b = n.bounds;
    let path = p.to_bez_path(b.x, b.y, b.w, b.h);
    if p.has_closed_subpath() {
        for f in &n.fills {
            let r = resolve(f, n, zoom, images);
            scene.fill(Fill::NonZero, t, &r.brush, r.transform, &path);
        }
    }
    for s in &n.strokes {
        if s.width.is_finite() && s.width > 0.0 {
            let r = resolve(&s.paint, n, zoom, images);
            let style = Stroke::new(s.width).with_caps(Cap::Round).with_join(Join::Round);
            scene.stroke(&style, t, &r.brush, r.transform, &path);
        }
    }
}

/// Appends every node of `snapshot` to `scene` (which should be empty).
pub fn encode(
    scene: &mut Scene,
    snapshot: &RenderSnapshot,
    viewport: &Viewport,
    fonts: &FontLibrary,
    images: &ImageLoader,
) {
    let t = world_to_screen(viewport);
    for n in &snapshot.nodes {
        let b = n.bounds;
        let finite = [b.x, b.y, b.w, b.h].iter().all(|v| v.is_finite());
        if !finite || b.w < 0.0 || b.h < 0.0 {
            continue;
        }
        if n.kind == NodeKind::Text {
            draw_text(scene, t, n, fonts);
            continue;
        }
        if matches!(n.kind, NodeKind::Line | NodeKind::Arrow) {
            draw_line(scene, t, n, viewport.zoom, images);
            continue;
        }
        if n.kind == NodeKind::Vector {
            draw_vector(scene, t, n, viewport.zoom, images);
            continue;
        }
        if b.w == 0.0 || b.h == 0.0 {
            continue;
        }
        let rect = Rect::new(b.x, b.y, b.x + b.w, b.y + b.h);
        match n.kind {
            NodeKind::Ellipse => {
                let e = Ellipse::new(Point::new(b.x + b.w / 2.0, b.y + b.h / 2.0), (b.w / 2.0, b.h / 2.0), 0.0);
                paint_shape(scene, t, n, viewport.zoom, images, &e);
            }
            NodeKind::Polygon | NodeKind::Star => {
                let v = polygon_vertices(n.kind, b.x, b.y, b.w, b.h, n.point_count, n.inner_ratio);
                let mut path = BezPath::new();
                for (i, (px, py)) in v.iter().enumerate() {
                    if i == 0 {
                        path.move_to((*px, *py));
                    } else {
                        path.line_to((*px, *py));
                    }
                }
                path.close_path();
                paint_shape(scene, t, n, viewport.zoom, images, &path);
            }
            _ => {
                let r = if n.corner_radius.is_finite() { n.corner_radius.clamp(0.0, b.w.min(b.h) / 2.0) } else { 0.0 };
                if r > 0.0 {
                    paint_shape(scene, t, n, viewport.zoom, images, &RoundedRect::from_rect(rect, r));
                } else {
                    paint_shape(scene, t, n, viewport.zoom, images, &rect);
                }
            }
        }
    }
}
