//! SVG export: a pure-Rust, GPU-free writer for node subtrees or the whole page.
//!
//! Geometry comes from the same helpers as the renderer (`stratum_core::shape`, vector path
//! scaling, [`FontLibrary`] text layout), and coordinates are absolute canvas units: the
//! `viewBox` is the export bounds, so the SVG is 1 unit = 1 px at 100%.
//!
//! Output is deterministic: nodes are written in scene order, numbers use at most three
//! decimals without trailing zeros, and ids are sequential.

use std::fmt::Write as _;

use stratum_core::blob::BlobStore;
use stratum_core::scene::{NodeData, NodeId, NodeKind, Paint, Rgba, SceneGraph, TextAlign};
use stratum_core::shape::{line_endpoints, polygon_vertices};
use stratum_core::vector::PathCmd;

use crate::error::RenderError;
use crate::export::ExportTarget;
use crate::text::FontLibrary;

/// Colour used for image fills whose data is unavailable (matches the renderer's placeholder).
const PLACEHOLDER: Rgba = Rgba { r: 0.8, g: 0.8, b: 0.8, a: 1.0 };

/// Formats a number with at most three decimals and no trailing zeros.
fn num(v: f64) -> String {
    if !v.is_finite() {
        return "0".into();
    }
    let mut s = format!("{:.3}", v);
    while s.ends_with('0') {
        s.pop();
    }
    if s.ends_with('.') {
        s.pop();
    }
    if s == "-0" {
        s = "0".into();
    }
    s
}

/// Escapes text for XML content and attribute values, dropping characters XML cannot hold.
fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            '\t' | '\n' => out.push(ch),
            c if (c as u32) < 0x20 || c == '\u{FFFE}' || c == '\u{FFFF}' => {}
            c => out.push(c),
        }
    }
    out
}

fn hex(c: Rgba) -> String {
    let q = |v: f64| if v.is_finite() { (v.clamp(0.0, 1.0) * 255.0).round() as u8 } else { 0 };
    format!("#{:02x}{:02x}{:02x}", q(c.r), q(c.g), q(c.b))
}

fn alpha(a: f64) -> f64 {
    if a.is_finite() {
        a.clamp(0.0, 1.0)
    } else {
        0.0
    }
}

fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

fn mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(&[0xFF, 0xD8]) {
        "image/jpeg"
    } else if bytes.starts_with(b"GIF8") {
        "image/gif"
    } else if bytes.len() > 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "image/png"
    }
}

/// Geometry of one shape element.
enum Geom {
    Rect { x: f64, y: f64, w: f64, h: f64, r: f64 },
    Ellipse { cx: f64, cy: f64, rx: f64, ry: f64 },
    Polygon(String),
    Path(String),
    Line { a: (f64, f64), e: (f64, f64) },
}

impl Geom {
    /// Opening tag text without the closing `/>`, followed by `extra` attributes.
    fn element(&self, extra: &str) -> String {
        match self {
            Geom::Rect { x, y, w, h, r } => {
                let rx = if *r > 0.0 { format!(" rx=\"{}\"", num(*r)) } else { String::new() };
                format!("<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\"{rx}{extra}/>", num(*x), num(*y), num(*w), num(*h))
            }
            Geom::Ellipse { cx, cy, rx, ry } => {
                format!("<ellipse cx=\"{}\" cy=\"{}\" rx=\"{}\" ry=\"{}\"{extra}/>", num(*cx), num(*cy), num(*rx), num(*ry))
            }
            Geom::Polygon(points) => format!("<polygon points=\"{points}\"{extra}/>"),
            Geom::Path(d) => format!("<path d=\"{d}\"{extra}/>"),
            Geom::Line { a, e } => {
                format!("<line x1=\"{}\" y1=\"{}\" x2=\"{}\" y2=\"{}\"{extra}/>", num(a.0), num(a.1), num(e.0), num(e.1))
            }
        }
    }
}

struct Writer<'a> {
    graph: &'a SceneGraph,
    blobs: Option<&'a BlobStore>,
    fonts: FontLibrary,
    defs: String,
    body: String,
    next_id: u32,
}

impl Writer<'_> {
    fn fresh(&mut self, prefix: &str) -> String {
        self.next_id += 1;
        format!("{prefix}{}", self.next_id)
    }

    /// Returns the `(paint value, opacity)` for `p`. Image fills become a `<pattern>` in the
    /// defs that covers the node bounds like the renderer does (centred, aspect kept, cropped).
    fn paint(&mut self, p: &Paint, n: &NodeData, b: (f64, f64, f64, f64)) -> (String, f64) {
        match p {
            Paint::Solid(c) => (hex(*c), alpha(c.a)),
            Paint::Image { hash } => {
                let bytes = self.blobs.and_then(|s| s.get(hash).ok()).filter(|v| !v.is_empty());
                let Some(bytes) = bytes else { return (hex(PLACEHOLDER), 1.0) };
                let id = self.fresh("img");
                let _ = n;
                let _ = write!(
                    self.defs,
                    "<pattern id=\"{id}\" patternUnits=\"userSpaceOnUse\" x=\"{x}\" y=\"{y}\" width=\"{w}\" height=\"{h}\">\
                     <image x=\"0\" y=\"0\" width=\"{w}\" height=\"{h}\" preserveAspectRatio=\"xMidYMid slice\" href=\"data:{m};base64,{d}\"/></pattern>\n",
                    x = num(b.0),
                    y = num(b.1),
                    w = num(b.2),
                    h = num(b.3),
                    m = mime(&bytes),
                    d = base64(&bytes),
                );
                (format!("url(#{id})"), 1.0)
            }
        }
    }

    fn fill_attrs(&mut self, p: &Paint, n: &NodeData, b: (f64, f64, f64, f64)) -> String {
        let (v, a) = self.paint(p, n, b);
        let op = if a < 1.0 { format!(" fill-opacity=\"{}\"", num(a)) } else { String::new() };
        format!(" fill=\"{v}\"{op}")
    }

    fn stroke_attrs(&mut self, p: &Paint, width: f64, n: &NodeData, b: (f64, f64, f64, f64), round_join: bool, round_cap: bool) -> String {
        let (v, a) = self.paint(p, n, b);
        let op = if a < 1.0 { format!(" stroke-opacity=\"{}\"", num(a)) } else { String::new() };
        let cap = if round_cap { " stroke-linecap=\"round\"" } else { "" };
        let join = if round_join { " stroke-linejoin=\"round\"" } else { "" };
        format!(" fill=\"none\" stroke=\"{v}\"{op} stroke-width=\"{}\"{cap}{join}", num(width))
    }

    /// Writes the fills then the strokes of `geom`, each paint as its own element.
    fn paint_geom(&mut self, n: &NodeData, b: (f64, f64, f64, f64), geom: &Geom, fill: bool, round: bool) {
        if fill {
            for f in n.fills.clone() {
                let attrs = format!("{} stroke=\"none\"", self.fill_attrs(&f, n, b));
                self.body.push_str(&geom.element(&attrs));
                self.body.push('\n');
            }
        }
        for s in n.strokes.clone() {
            if s.width.is_finite() && s.width > 0.0 {
                let attrs = self.stroke_attrs(&s.paint, s.width, n, b, round, round);
                self.body.push_str(&geom.element(&attrs));
                self.body.push('\n');
            }
        }
    }

    fn text(&mut self, n: &NodeData, b: (f64, f64, f64, f64)) {
        let Some(props) = &n.text else { return };
        let lines = self.fonts.text_lines(props, b.2);
        if lines.iter().all(|(t, _)| t.is_empty()) {
            return;
        }
        let (anchor, x) = match props.align {
            TextAlign::Left => ("start", b.0),
            TextAlign::Center => ("middle", b.0 + b.2 / 2.0),
            TextAlign::Right => ("end", b.0 + b.2),
        };
        let fill = n
            .fills
            .iter()
            .find_map(|f| match f {
                Paint::Solid(c) => Some(*c),
                Paint::Image { .. } => None,
            })
            .unwrap_or(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 });
        let family = if props.family.trim().is_empty() {
            "sans-serif".to_string()
        } else {
            format!("'{}', sans-serif", esc(&props.family.replace('\'', "")))
        };
        let op = if alpha(fill.a) < 1.0 { format!(" fill-opacity=\"{}\"", num(alpha(fill.a))) } else { String::new() };
        let spacing = if props.letter_spacing != 0.0 { format!(" letter-spacing=\"{}\"", num(props.letter_spacing)) } else { String::new() };
        let _ = write!(
            self.body,
            "<text font-family=\"{family}\" font-size=\"{}\" font-weight=\"{}\"{spacing} text-anchor=\"{anchor}\" fill=\"{}\"{op} xml:space=\"preserve\">",
            num(props.size),
            props.weight,
            hex(fill),
        );
        for (t, y) in lines.iter().filter(|(t, _)| !t.is_empty()) {
            let _ = write!(self.body, "<tspan x=\"{}\" y=\"{}\">{}</tspan>", num(x), num(b.1 + f64::from(*y)), esc(t));
        }
        self.body.push_str("</text>\n");
    }

    fn line(&mut self, n: &NodeData, b: (f64, f64, f64, f64)) {
        let (a, e) = line_endpoints(b.0, b.1, b.2, b.3, n.flip);
        let geom = if n.kind == NodeKind::Arrow {
            let mut d = format!("M{} {}L{} {}", num(a.0), num(a.1), num(e.0), num(e.1));
            let (dx, dy) = (e.0 - a.0, e.1 - a.1);
            let len = dx.hypot(dy);
            if len > 0.0 {
                let width = n.strokes.iter().map(|s| s.width).filter(|w| w.is_finite()).fold(1.0, f64::max);
                let head = (width * 4.0).max(10.0).min(len);
                let (ux, uy) = (dx / len, dy / len);
                for sign in [-1.0, 1.0] {
                    let (s, c) = (sign * std::f64::consts::FRAC_PI_6).sin_cos();
                    let (rx, ry) = (ux * c - uy * s, ux * s + uy * c);
                    let _ = write!(d, "M{} {}L{} {}", num(e.0), num(e.1), num(e.0 - rx * head), num(e.1 - ry * head));
                }
            }
            Geom::Path(d)
        } else {
            Geom::Line { a, e }
        };
        self.paint_geom(n, b, &geom, false, true);
    }

    fn vector(&mut self, n: &NodeData, b: (f64, f64, f64, f64)) {
        let Some(p) = &n.path else { return };
        let sx = if p.width > 0.0 { b.2 / p.width } else { 1.0 };
        let sy = if p.height > 0.0 { b.3 / p.height } else { 1.0 };
        let pt = |q: (f64, f64)| format!("{} {}", num(b.0 + q.0 * sx), num(b.1 + q.1 * sy));
        let mut d = String::new();
        for c in &p.cmds {
            match *c {
                PathCmd::MoveTo(q) => {
                    let _ = write!(d, "M{}", pt(q));
                }
                PathCmd::LineTo(q) => {
                    let _ = write!(d, "L{}", pt(q));
                }
                PathCmd::CubicTo(a, c2, q) => {
                    let _ = write!(d, "C{} {} {}", pt(a), pt(c2), pt(q));
                }
                PathCmd::Close => d.push('Z'),
            }
        }
        self.paint_geom(n, b, &Geom::Path(d), p.has_closed_subpath(), true);
    }

    /// Writes one node and its children.
    fn node(&mut self, id: NodeId) {
        let Some(n) = self.graph.get(id).cloned() else { return };
        if !n.visible {
            return;
        }
        let Some(b) = self.graph.world_bounds(id) else { return };
        if ![b.0, b.1, b.2, b.3].iter().all(|v| v.is_finite()) || b.2 < 0.0 || b.3 < 0.0 {
            return;
        }
        let children: Vec<NodeId> = self.graph.children(id).to_vec();
        let opacity = alpha(n.opacity);
        let grouped = opacity < 1.0 || n.kind == NodeKind::Frame || !children.is_empty();
        if grouped {
            let op = if opacity < 1.0 { format!(" opacity=\"{}\"", num(opacity)) } else { String::new() };
            let _ = writeln!(self.body, "<g{op}>");
        }
        let radius = if n.corner_radius.is_finite() { n.corner_radius.clamp(0.0, b.2.min(b.3) / 2.0) } else { 0.0 };
        match n.kind {
            NodeKind::Text => self.text(&n, b),
            NodeKind::Line | NodeKind::Arrow => self.line(&n, b),
            NodeKind::Vector => self.vector(&n, b),
            _ if b.2 == 0.0 || b.3 == 0.0 => {}
            NodeKind::Ellipse => {
                let g = Geom::Ellipse { cx: b.0 + b.2 / 2.0, cy: b.1 + b.3 / 2.0, rx: b.2 / 2.0, ry: b.3 / 2.0 };
                self.paint_geom(&n, b, &g, true, false);
            }
            NodeKind::Polygon | NodeKind::Star => {
                let v = polygon_vertices(n.kind, b.0, b.1, b.2, b.3, n.point_count, n.inner_ratio);
                let pts = v.iter().map(|(x, y)| format!("{},{}", num(*x), num(*y))).collect::<Vec<_>>().join(" ");
                self.paint_geom(&n, b, &Geom::Polygon(pts), true, false);
            }
            _ => {
                let g = Geom::Rect { x: b.0, y: b.1, w: b.2, h: b.3, r: radius };
                self.paint_geom(&n, b, &g, true, false);
            }
        }
        if n.kind == NodeKind::Frame && !children.is_empty() {
            let clip = self.fresh("clip");
            let r = Geom::Rect { x: b.0, y: b.1, w: b.2, h: b.3, r: radius };
            let _ = writeln!(self.body, "<clipPath id=\"{clip}\">{}</clipPath>", r.element(""));
            let _ = writeln!(self.body, "<g clip-path=\"url(#{clip})\">");
            for c in children {
                self.node(c);
            }
            self.body.push_str("</g>\n");
        } else {
            for c in children {
                self.node(c);
            }
        }
        if grouped {
            self.body.push_str("</g>\n");
        }
    }
}

/// Exports `target` as an SVG document. The viewBox is the bounding box of the target nodes
/// and `width`/`height` are its size in pixels. Images are embedded as data URIs read from
/// `blobs`; without a store (or when a blob is missing) a grey placeholder is used. The page
/// background is written only when the page has "Show in exports" set.
pub fn export_svg(graph: &SceneGraph, target: &ExportTarget, blobs: Option<&BlobStore>) -> Result<String, RenderError> {
    let roots: Vec<NodeId> = match target {
        ExportTarget::Nodes(r) => r.clone(),
        ExportTarget::Page => graph.children(graph.root()).to_vec(),
    };
    // Keep each node once, in the given order, and drop nodes nested under another root.
    let mut kept: Vec<NodeId> = Vec::new();
    for id in &roots {
        let mut anc = graph.parent(*id);
        let mut nested = false;
        while let Some(a) = anc {
            if roots.contains(&a) {
                nested = true;
                break;
            }
            anc = graph.parent(a);
        }
        let visible = {
            let mut cur = Some(*id);
            let mut v = graph.contains(*id);
            while let Some(c) = cur {
                v &= graph.get(c).is_none_or(|d| d.visible);
                cur = graph.parent(c);
            }
            v
        };
        if *id != graph.root() && visible && !nested && !kept.contains(id) {
            kept.push(*id);
        }
    }
    let mut bbox: Option<(f64, f64, f64, f64)> = None;
    for id in &kept {
        if let Some((x, y, w, h)) = graph.world_bounds(*id).filter(|b| [b.0, b.1, b.2, b.3].iter().all(|v| v.is_finite())) {
            bbox = Some(match bbox {
                None => (x, y, x + w, y + h),
                Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x + w), y1.max(y + h)),
            });
        }
    }
    let Some((x0, y0, x1, y1)) = bbox else {
        return Err(RenderError::Export("nothing to export".into()));
    };
    let (w, h) = (x1 - x0, y1 - y0);

    let mut wr = Writer { graph, blobs, fonts: FontLibrary::default(), defs: String::new(), body: String::new(), next_id: 0 };
    let page = graph.page_settings();
    if page.show_in_exports && page.visible {
        let a = alpha(page.opacity);
        let op = if a < 1.0 { format!(" fill-opacity=\"{}\"", num(a)) } else { String::new() };
        let _ = writeln!(
            wr.body,
            "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{}\" fill=\"{}\"{op}/>",
            num(x0),
            num(y0),
            num(w),
            num(h),
            hex(page.color)
        );
    }
    for id in kept {
        wr.node(id);
    }

    let mut out = String::new();
    let _ = writeln!(out, "<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
    let _ = writeln!(
        out,
        "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"{}px\" height=\"{}px\" viewBox=\"{} {} {} {}\">",
        num(w),
        num(h),
        num(x0),
        num(y0),
        num(w),
        num(h)
    );
    if !wr.defs.is_empty() {
        let _ = write!(out, "<defs>\n{}</defs>\n", wr.defs);
    }
    out.push_str(&wr.body);
    out.push_str("</svg>\n");
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use stratum_core::scene::{Op, PropPatch, Stroke, TextProps};
    use stratum_core::vector::VectorPath;

    fn solid(r: f64, g: f64, b: f64) -> Paint {
        Paint::Solid(Rgba { r, g, b, a: 1.0 })
    }

    fn add(g: &mut SceneGraph, id: u128, parent: u128, kind: NodeKind, b: (f64, f64, f64, f64), f: impl FnOnce(&mut NodeData)) {
        let mut node = NodeData::new(NodeId(id), kind, b.0, b.1, b.2, b.3);
        f(&mut node);
        g.apply(Op::Create { node, parent: NodeId(parent), index: g.children(NodeId(parent)).len() }).unwrap();
    }

    fn parse(svg: &str) -> roxmltree::Document<'_> {
        roxmltree::Document::parse(svg).unwrap_or_else(|e| panic!("not well-formed: {e}\n{svg}"))
    }

    fn count(doc: &roxmltree::Document, tag: &str) -> usize {
        doc.descendants().filter(|n| n.has_tag_name(tag)).count()
    }

    fn tprops(s: &str, align: TextAlign) -> TextProps {
        TextProps {
            string: s.into(),
            family: "Inter".into(),
            size: 20.0,
            weight: 700,
            line_height: 1.5,
            letter_spacing: 1.0,
            align,
            auto_width: false,
        }
    }

    fn scene() -> SceneGraph {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, 0, NodeKind::Frame, (10.0, 20.0, 200.0, 100.0), |n| n.fills = vec![solid(1.0, 1.0, 1.0)]);
        add(&mut g, 2, 1, NodeKind::Rectangle, (5.0, 5.0, 50.0, 30.0), |n| {
            n.fills = vec![solid(1.0, 0.0, 0.0)];
            n.strokes = vec![Stroke { paint: solid(0.0, 0.0, 1.0), width: 2.0 }];
            n.corner_radius = 4.0;
        });
        add(&mut g, 3, 1, NodeKind::Ellipse, (60.0, 5.0, 40.0, 20.0), |n| n.fills = vec![solid(0.0, 1.0, 0.0)]);
        add(&mut g, 4, 1, NodeKind::Arrow, (0.0, 50.0, 60.0, 20.0), |n| n.strokes = vec![Stroke { paint: solid(0.0, 0.0, 0.0), width: 2.0 }]);
        add(&mut g, 5, 1, NodeKind::Line, (0.0, 80.0, 60.0, 10.0), |n| n.strokes = vec![Stroke { paint: solid(0.0, 0.0, 0.0), width: 1.0 }]);
        add(&mut g, 6, 1, NodeKind::Star, (100.0, 40.0, 40.0, 40.0), |n| n.fills = vec![solid(1.0, 1.0, 0.0)]);
        add(&mut g, 7, 1, NodeKind::Polygon, (150.0, 40.0, 40.0, 40.0), |n| n.fills = vec![solid(0.5, 0.5, 0.5)]);
        add(&mut g, 8, 1, NodeKind::Vector, (70.0, 50.0, 20.0, 20.0), |n| {
            n.fills = vec![solid(0.0, 0.0, 0.0)];
            n.path = Some(VectorPath {
                cmds: vec![PathCmd::MoveTo((0.0, 0.0)), PathCmd::LineTo((10.0, 0.0)), PathCmd::CubicTo((10.0, 5.0), (5.0, 10.0), (0.0, 10.0)), PathCmd::Close],
                width: 10.0,
                height: 10.0,
            });
        });
        add(&mut g, 9, 1, NodeKind::Text, (120.0, 5.0, 80.0, 60.0), |n| {
            n.fills = vec![solid(0.0, 0.0, 0.0)];
            n.text = Some(tprops("Tom & <Jerry>\nsecond", TextAlign::Center));
        });
        g
    }

    #[test]
    fn every_kind_produces_its_element() {
        let svg = export_svg(&scene(), &ExportTarget::Page, None).unwrap();
        let doc = parse(&svg);
        let root = doc.root_element();
        assert_eq!(root.attribute("viewBox"), Some("10 20 200 100"));
        assert_eq!(root.attribute("width"), Some("200px"));
        assert_eq!(count(&doc, "clipPath"), 1);
        assert!(doc.descendants().any(|n| n.has_tag_name("g") && n.attribute("clip-path").is_some()));
        // Frame fill + rectangle fill and stroke.
        assert_eq!(count(&doc, "rect"), 4, "frame fill, rect fill, rect stroke, clip rect");
        let rect = doc.descendants().find(|n| n.has_tag_name("rect") && n.attribute("rx").is_some()).unwrap();
        assert_eq!(rect.attribute("rx"), Some("4"));
        assert_eq!(count(&doc, "ellipse"), 1);
        assert_eq!(count(&doc, "line"), 1);
        assert_eq!(count(&doc, "polygon"), 2);
        let star = doc.descendants().find(|n| n.has_tag_name("polygon")).unwrap();
        assert_eq!(star.attribute("points").unwrap().split(' ').count(), 10);
        // Arrow (head path) and vector path.
        let paths: Vec<_> = doc.descendants().filter(|n| n.has_tag_name("path")).collect();
        assert_eq!(paths.len(), 2);
        assert!(paths[0].attribute("d").unwrap().matches('M').count() == 3);
        assert_eq!(paths[0].attribute("stroke-linecap"), Some("round"));
        assert!(paths[1].attribute("d").unwrap().ends_with('Z'));
        assert_eq!(paths[1].attribute("d").unwrap().split('L').count(), 2);
        assert_eq!(paths[1].attribute("fill"), Some("#000000"));
    }

    #[test]
    fn text_is_wrapped_into_escaped_tspans() {
        let svg = export_svg(&scene(), &ExportTarget::Page, None).unwrap();
        let doc = parse(&svg);
        let text = doc.descendants().find(|n| n.has_tag_name("text")).unwrap();
        assert_eq!(text.attribute("text-anchor"), Some("middle"));
        assert_eq!(text.attribute("font-weight"), Some("700"));
        assert_eq!(text.attribute("font-size"), Some("20"));
        assert_eq!(text.attribute("letter-spacing"), Some("1"));
        assert_eq!(text.attribute("font-family"), Some("'Inter', sans-serif"));
        let spans: Vec<_> = text.children().filter(|n| n.has_tag_name("tspan")).collect();
        assert!(spans.len() >= 2);
        let joined: String = spans.iter().filter_map(|s| s.text()).collect::<Vec<_>>().join("|");
        assert!(joined.contains("Tom") && joined.contains("<Jerry>") && joined.contains("second"), "{joined}");
        assert!(svg.contains("&amp;") && svg.contains("&lt;Jerry&gt;"));
        // Centre anchor at x = 10 + 120 + 80/2 and second line one line-height (30) lower.
        assert_eq!(spans[0].attribute("x"), Some("170"));
        let (y0, y1): (f64, f64) = (spans[0].attribute("y").unwrap().parse().unwrap(), spans[1].attribute("y").unwrap().parse().unwrap());
        assert!((y1 - y0 - 30.0).abs() < 0.01 || spans.len() > 2);
    }

    #[test]
    fn special_characters_in_font_family_stay_well_formed() {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, 0, NodeKind::Text, (0.0, 0.0, 100.0, 30.0), |n| {
            let mut p = tprops("a\u{1}b\"c", TextAlign::Left);
            p.family = "A\"B'<&>".into();
            n.text = Some(p);
        });
        let svg = export_svg(&g, &ExportTarget::Page, None).unwrap();
        let doc = parse(&svg);
        let t = doc.descendants().find(|n| n.has_tag_name("text")).unwrap();
        assert!(t.attribute("font-family").unwrap().contains("A\"B"));
        assert!(svg.contains("ab&quot;c"));
    }

    #[test]
    fn hidden_nodes_and_subtrees_are_skipped() {
        let mut g = scene();
        g.apply(Op::SetProps { id: NodeId(3), props: PropPatch { visible: Some(false), ..Default::default() } }).unwrap();
        g.apply(Op::SetProps { id: NodeId(2), props: PropPatch { visible: Some(false), ..Default::default() } }).unwrap();
        let doc_svg = export_svg(&g, &ExportTarget::Page, None).unwrap();
        let doc = parse(&doc_svg);
        assert_eq!(count(&doc, "ellipse"), 0);
        assert!(doc.descendants().all(|n| n.attribute("rx").is_none()));
        // A hidden export root is an error (nothing to export).
        g.apply(Op::SetProps { id: NodeId(1), props: PropPatch { visible: Some(false), ..Default::default() } }).unwrap();
        assert!(export_svg(&g, &ExportTarget::Nodes(vec![NodeId(1)]), None).is_err());
    }

    #[test]
    fn background_only_when_shown_in_exports() {
        let mut g = scene();
        let set = |g: &mut SceneGraph, show: bool| {
            let mut page = g.page_settings();
            page.show_in_exports = show;
            page.color = Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 };
            page.opacity = 0.5;
            g.apply(Op::SetProps { id: g.root(), props: PropPatch { page: Some(page), ..Default::default() } }).unwrap();
        };
        set(&mut g, false);
        let off = export_svg(&g, &ExportTarget::Page, None).unwrap();
        assert!(!parse(&off).root_element().children().any(|n| n.has_tag_name("rect")));
        set(&mut g, true);
        let on = export_svg(&g, &ExportTarget::Page, None).unwrap();
        let doc = parse(&on);
        let bg = doc.root_element().children().find(|n| n.has_tag_name("rect")).unwrap();
        assert_eq!(bg.attribute("fill"), Some("#0000ff"));
        assert_eq!(bg.attribute("fill-opacity"), Some("0.5"));
    }

    #[test]
    fn opacity_alpha_and_number_formatting() {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, 0, NodeKind::Rectangle, (0.25, 0.0, 10.12345, 10.0), |n| {
            n.opacity = 0.5;
            n.fills = vec![Paint::Solid(Rgba { r: 1.0, g: 0.5, b: 0.0, a: 0.25 })];
        });
        let svg = export_svg(&g, &ExportTarget::Page, None).unwrap();
        let doc = parse(&svg);
        let grp = doc.descendants().find(|n| n.has_tag_name("g")).unwrap();
        assert_eq!(grp.attribute("opacity"), Some("0.5"));
        let r = doc.descendants().find(|n| n.has_tag_name("rect")).unwrap();
        assert_eq!(r.attribute("fill"), Some("#ff8000"));
        assert_eq!(r.attribute("fill-opacity"), Some("0.25"));
        assert_eq!(r.attribute("x"), Some("0.25"));
        assert_eq!(r.attribute("width"), Some("10.123"));
        assert_eq!(num(-0.0001), "0");
        assert_eq!(num(3.0), "3");
    }

    #[test]
    fn nodes_target_uses_node_bounds_and_output_is_deterministic() {
        let g = scene();
        let t = ExportTarget::Nodes(vec![NodeId(2), NodeId(3)]);
        let a = export_svg(&g, &t, None).unwrap();
        assert_eq!(a, export_svg(&g, &t, None).unwrap());
        let doc = parse(&a);
        assert_eq!(doc.root_element().attribute("viewBox"), Some("15 25 95 30"));
        assert_eq!(count(&doc, "clipPath"), 0);
        assert!(export_svg(&SceneGraph::new(NodeId(0)), &ExportTarget::Page, None).is_err());
    }

    #[test]
    fn image_fill_is_embedded_as_data_uri_pattern() {
        let dir = std::env::temp_dir().join(format!("stratum-svg-test-{}", std::process::id()));
        let store = BlobStore::open(&dir).unwrap();
        let png = {
            let mut out = Vec::new();
            let img = image::RgbaImage::from_pixel(2, 1, image::Rgba([255, 0, 0, 255]));
            image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
            out
        };
        let hash = store.put(&png).unwrap();
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, 0, NodeKind::Ellipse, (0.0, 0.0, 40.0, 20.0), |n| n.fills = vec![Paint::Image { hash: hash.clone() }]);
        let svg = export_svg(&g, &ExportTarget::Page, Some(&store)).unwrap();
        let doc = parse(&svg);
        let img = doc.descendants().find(|n| n.has_tag_name("image")).unwrap();
        assert_eq!(img.attribute("preserveAspectRatio"), Some("xMidYMid slice"));
        let href = img.attribute("href").unwrap();
        assert!(href.starts_with("data:image/png;base64,iVBOR"), "{href}");
        let e = doc.descendants().find(|n| n.has_tag_name("ellipse")).unwrap();
        assert!(e.attribute("fill").unwrap().starts_with("url(#img"));
        // Without a store the placeholder grey is used.
        let none = export_svg(&g, &ExportTarget::Page, None).unwrap();
        assert!(none.contains("#cccccc") && !none.contains("<image"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }
}
