//! PDF export: one page per exported frame, built from the SVG writer.
//!
//! Each page is produced by [`export_svg`] for a single root, parsed by `usvg` with the bundled
//! Noto Sans in its font database, and converted by `svg2pdf` into a vector Form XObject (text
//! becomes subsetted embedded glyphs). The XObjects are placed on pages of a document written
//! with `pdf-writer`. Page size is the frame bounds with 1 px = 1 pt.
//!
//! Which pages: for [`ExportTarget::Nodes`], every selected frame is a page and the remaining
//! non-frame nodes share one extra page; for [`ExportTarget::Page`], every top-level frame is
//! a page, or one page with all content when the page has no frames.

use std::collections::HashMap;
use std::sync::Arc;

use pdf_writer::{Content, Finish, Name, Pdf, Rect, Ref, TextStr};
use stratum_core::blob::BlobStore;
use stratum_core::scene::{NodeId, SceneGraph};
#[cfg(test)]
use stratum_core::scene::NodeKind;
use svg2pdf::usvg::{self, fontdb};

use crate::error::RenderError;
use crate::export::ExportTarget;
use crate::svg::export_svg;
use crate::text::DEFAULT_FONT;

const FALLBACK_FAMILY: &str = "Noto Sans";

fn err(e: impl std::fmt::Display) -> RenderError {
    RenderError::Export(e.to_string())
}

/// Splits `target` into the export targets of the individual pages.
fn page_targets(graph: &SceneGraph, target: &ExportTarget) -> Vec<ExportTarget> {
    let is_frame = |id: &NodeId| graph.get(*id).is_some_and(|n| n.kind.is_container());
    match target {
        ExportTarget::Page => {
            let top = graph.children(graph.root()).to_vec();
            let frames: Vec<NodeId> = top.iter().copied().filter(is_frame).collect();
            if frames.is_empty() {
                vec![ExportTarget::Page]
            } else {
                frames.into_iter().map(|f| ExportTarget::Nodes(vec![f])).collect()
            }
        }
        ExportTarget::Nodes(ids) => {
            let mut pages: Vec<ExportTarget> = Vec::new();
            let mut others: Vec<NodeId> = Vec::new();
            for id in ids {
                if is_frame(id) {
                    pages.push(ExportTarget::Nodes(vec![*id]));
                } else {
                    others.push(*id);
                }
            }
            if !others.is_empty() {
                pages.push(ExportTarget::Nodes(others));
            }
            pages
        }
    }
}

fn font_options() -> usvg::Options<'static> {
    let mut db = fontdb::Database::new();
    db.load_font_data(DEFAULT_FONT.to_vec());
    db.set_sans_serif_family(FALLBACK_FAMILY);
    db.set_serif_family(FALLBACK_FAMILY);
    db.set_monospace_family(FALLBACK_FAMILY);
    db.set_cursive_family(FALLBACK_FAMILY);
    db.set_fantasy_family(FALLBACK_FAMILY);
    let mut options = usvg::Options::default();
    options.font_family = FALLBACK_FAMILY.to_string();
    *options.fontdb_mut() = db;
    options.fontdb = Arc::new(options.fontdb.as_ref().clone());
    options
}

/// Exports `target` as a PDF document with one page per frame (see the module docs). Works
/// without a GPU. Fails with "nothing to export" when no page has visible content.
pub fn export_pdf(graph: &SceneGraph, target: &ExportTarget, blobs: Option<&BlobStore>) -> Result<Vec<u8>, RenderError> {
    let options = font_options();
    let mut trees = Vec::new();
    for page in page_targets(graph, target) {
        // A page with nothing visible (hidden or empty frame) is skipped.
        let Ok(svg) = export_svg(graph, &page, blobs) else { continue };
        trees.push(usvg::Tree::from_str(&svg, &options).map_err(err)?);
    }
    if trees.is_empty() {
        return Err(RenderError::Export("nothing to export".into()));
    }

    let mut alloc = Ref::new(1);
    let catalog_id = alloc.bump();
    let tree_id = alloc.bump();
    let info_id = alloc.bump();
    let mut pdf = Pdf::new();
    let mut page_ids = Vec::new();
    let mut chunks = Vec::new();
    for (i, tree) in trees.iter().enumerate() {
        let (chunk, svg_id) = svg2pdf::to_chunk(tree, svg2pdf::ConversionOptions::default()).map_err(err)?;
        let mut map = HashMap::new();
        let chunk = chunk.renumber(|old| *map.entry(old).or_insert_with(|| alloc.bump()));
        let svg_id = *map.get(&svg_id).ok_or_else(|| err("missing page object"))?;
        let (page_id, content_id) = (alloc.bump(), alloc.bump());
        let size = tree.size();
        let (w, h) = (size.width(), size.height());
        let name = format!("S{i}");

        let mut page = pdf.page(page_id);
        page.media_box(Rect::new(0.0, 0.0, w, h));
        page.parent(tree_id);
        page.contents(content_id);
        page.resources().x_objects().pair(Name(name.as_bytes()), svg_id);
        page.finish();

        let mut content = Content::new();
        content.transform([w, 0.0, 0.0, h, 0.0, 0.0]).x_object(Name(name.as_bytes()));
        pdf.stream(content_id, &content.finish());
        page_ids.push(page_id);
        chunks.push(chunk);
    }
    pdf.catalog(catalog_id).pages(tree_id);
    pdf.pages(tree_id).kids(page_ids.iter().copied()).count(page_ids.len() as i32);
    pdf.document_info(info_id).producer(TextStr("Stratum Studio"));
    for chunk in &chunks {
        pdf.extend(chunk);
    }
    Ok(pdf.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use stratum_core::scene::{NodeData, Op, Paint, Rgba, TextAlign, TextProps};

    fn add(g: &mut SceneGraph, id: u128, parent: u128, kind: NodeKind, b: (f64, f64, f64, f64), f: impl FnOnce(&mut NodeData)) {
        let mut node = NodeData::new(NodeId(id), kind, b.0, b.1, b.2, b.3);
        f(&mut node);
        g.apply(Op::Create { node, parent: NodeId(parent), index: g.children(NodeId(parent)).len() }).unwrap();
    }

    fn red() -> Vec<Paint> {
        vec![Paint::Solid(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 })]
    }

    fn scene() -> SceneGraph {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, 0, NodeKind::Frame, (0.0, 0.0, 200.0, 100.0), |n| n.fills = red());
        add(&mut g, 2, 1, NodeKind::Rectangle, (10.0, 10.0, 50.0, 30.0), |n| n.fills = red());
        add(&mut g, 3, 1, NodeKind::Text, (10.0, 50.0, 150.0, 30.0), |n| {
            n.fills = vec![Paint::Solid(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 })];
            n.text = Some(TextProps {
                string: "Hello PDF".into(),
                family: "Inter".into(),
                size: 20.0,
                weight: 400,
                line_height: 1.5,
                letter_spacing: 0.0,
                align: TextAlign::Left,
                auto_width: false,
            });
        });
        add(&mut g, 4, 0, NodeKind::Frame, (300.0, 0.0, 120.0, 80.0), |n| n.fills = red());
        g
    }

    fn has_font_file(doc: &lopdf::Document) -> bool {
        doc.objects.values().any(|o| match o {
            lopdf::Object::Dictionary(d) => d.has(b"FontFile2") || d.has(b"FontFile3"),
            _ => false,
        })
    }

    #[test]
    fn one_page_per_frame_with_embedded_font() {
        let bytes = export_pdf(&scene(), &ExportTarget::Page, None).unwrap();
        assert!(bytes.starts_with(b"%PDF"));
        let doc = lopdf::Document::load_mem(&bytes).unwrap();
        assert_eq!(doc.get_pages().len(), 2);
        assert!(has_font_file(&doc), "text glyph font must be embedded");
        let first = doc.get_pages()[&1];
        let page = doc.get_dictionary(first).unwrap();
        let mb: Vec<f32> = page.get(b"MediaBox").unwrap().as_array().unwrap().iter().map(|v| v.as_float().unwrap()).collect();
        assert_eq!(mb, vec![0.0, 0.0, 200.0, 100.0]);
    }

    #[test]
    fn selected_frames_and_loose_nodes() {
        let g = scene();
        let one = export_pdf(&g, &ExportTarget::Nodes(vec![NodeId(4)]), None).unwrap();
        assert_eq!(lopdf::Document::load_mem(&one).unwrap().get_pages().len(), 1);
        // A frame plus a non-frame node (a child of frame 1 is nested, so use the rectangle alone).
        let mixed = export_pdf(&g, &ExportTarget::Nodes(vec![NodeId(4), NodeId(2)]), None).unwrap();
        assert_eq!(lopdf::Document::load_mem(&mixed).unwrap().get_pages().len(), 2);
    }

    #[test]
    fn no_frames_gives_single_page() {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, 0, NodeKind::Rectangle, (0.0, 0.0, 50.0, 50.0), |n| n.fills = red());
        add(&mut g, 2, 0, NodeKind::Ellipse, (60.0, 0.0, 50.0, 50.0), |n| n.fills = red());
        let bytes = export_pdf(&g, &ExportTarget::Page, None).unwrap();
        assert_eq!(lopdf::Document::load_mem(&bytes).unwrap().get_pages().len(), 1);
    }

    #[test]
    fn empty_target_is_an_error() {
        let g = SceneGraph::new(NodeId(0));
        assert!(export_pdf(&g, &ExportTarget::Page, None).is_err());
        assert!(export_pdf(&g, &ExportTarget::Nodes(vec![]), None).is_err());
    }
}
