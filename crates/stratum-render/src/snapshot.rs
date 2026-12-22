//! Immutable description of what to draw for one frame.
//!
//! The command thread builds a [`RenderSnapshot`] from the scene graph and hands it to
//! the render thread, so the renderer never touches the live graph.

use stratum_core::scene::{NodeId, NodeKind, PageSettings, Paint, SceneGraph, Stroke, TextProps};
use stratum_core::viewport::{Point, Rect, Size, Viewport};

/// One visible node, resolved to world coordinates.
#[derive(Debug, Clone, PartialEq)]
pub struct RenderNode {
    pub id: NodeId,
    pub kind: NodeKind,
    /// Absolute canvas bounds. Fractional values are kept as is (sub-pixel placement).
    pub bounds: Rect,
    /// Own opacity multiplied by the opacity of every ancestor.
    pub opacity: f64,
    pub fills: Vec<Paint>,
    pub strokes: Vec<Stroke>,
    pub corner_radius: f64,
    pub text: Option<TextProps>,
    pub point_count: u32,
    pub inner_ratio: f64,
    pub flip: bool,
    /// Path of a vector node.
    pub path: Option<stratum_core::vector::VectorPath>,
}

/// Visible nodes in draw order, bottom to top.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RenderSnapshot {
    pub nodes: Vec<RenderNode>,
    /// Opaque canvas background (RGB, 0..=1) taken from the document's page settings.
    /// `None` leaves the backend's own background (white) in place.
    pub background: Option<[f64; 3]>,
}

/// Canvas background for the page settings: the page colour at the page opacity, composited
/// over white so the frame stays opaque. When the page background is hidden the default
/// page colour (E5E5E5) is used, so hiding it never exposes a transparent canvas.
pub fn page_background(page: &PageSettings) -> [f64; 3] {
    let (c, a) = if page.visible { (page.color, page.opacity.clamp(0.0, 1.0)) } else { (PageSettings::default().color, 1.0) };
    let over_white = |v: f64| v.clamp(0.0, 1.0) * a + (1.0 - a);
    [over_white(c.r), over_white(c.g), over_white(c.b)]
}

/// World-space rectangle covered by a screen of `screen` size under `viewport`.
pub fn viewport_world_rect(viewport: &Viewport, screen: Size) -> Rect {
    let a = viewport.screen_to_world(Point::new(0.0, 0.0));
    let b = viewport.screen_to_world(Point::new(screen.w, screen.h));
    Rect::new(a.x.min(b.x), a.y.min(b.y), (b.x - a.x).abs(), (b.y - a.y).abs())
}

/// Child indices from the root down. Lexicographic order is depth-first paint order.
fn paint_key(graph: &SceneGraph, id: NodeId) -> Vec<usize> {
    let mut key = Vec::new();
    let mut cur = id;
    while let Some(p) = graph.parent(cur) {
        let idx = graph.children(p).iter().position(|c| *c == cur).unwrap_or(0);
        key.push(idx);
        cur = p;
    }
    key.reverse();
    key
}

impl RenderSnapshot {
    /// Builds the snapshot for `viewport` on a screen of `screen` size.
    ///
    /// Candidates come from the spatial index query of the viewport's world rectangle.
    /// Nodes that are hidden, or that sit under a hidden ancestor, are dropped. Locked
    /// nodes are still drawn: locking only affects editing.
    pub fn build(graph: &SceneGraph, viewport: &Viewport, screen: Size) -> Self {
        let rect = viewport_world_rect(viewport, screen);
        let candidates = graph.spatial_index().query_rect(rect);
        let nodes = Self::resolve_nodes(graph, candidates);
        RenderSnapshot { nodes, background: Some(page_background(&graph.page_settings())) }
    }

    /// Builds a snapshot of exactly `ids` (no viewport culling), in draw order. Hidden
    /// nodes and nodes under hidden ancestors are dropped. `background` is `None`.
    pub fn build_for_nodes(graph: &SceneGraph, ids: impl IntoIterator<Item = NodeId>) -> Self {
        RenderSnapshot { nodes: Self::resolve_nodes(graph, ids), background: None }
    }

    fn resolve_nodes(graph: &SceneGraph, ids: impl IntoIterator<Item = NodeId>) -> Vec<RenderNode> {
        let mut keyed: Vec<(Vec<usize>, NodeId)> = ids.into_iter().map(|id| (paint_key(graph, id), id)).collect();
        keyed.sort_by(|a, b| a.0.cmp(&b.0));

        let mut nodes = Vec::with_capacity(keyed.len());
        for (_, id) in keyed {
            let Some(data) = graph.get(id) else { continue };
            let mut opacity = 1.0;
            let mut visible = true;
            let mut cur = Some(id);
            while let Some(c) = cur {
                if let Some(d) = graph.get(c) {
                    visible &= d.visible;
                    opacity *= d.opacity;
                }
                cur = graph.parent(c);
            }
            if !visible {
                continue;
            }
            let Some((x, y, w, h)) = graph.world_bounds(id) else { continue };
            nodes.push(RenderNode {
                id,
                kind: data.kind,
                bounds: Rect::new(x, y, w, h),
                opacity: opacity.clamp(0.0, 1.0),
                fills: data.fills.clone(),
                strokes: data.strokes.clone(),
                corner_radius: data.corner_radius,
                text: data.text.clone(),
                point_count: data.point_count,
                inner_ratio: data.inner_ratio,
                flip: data.flip,
                path: data.path.clone(),
            });
        }
        nodes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stratum_core::scene::{NodeData, Op, PropPatch};

    fn add(g: &mut SceneGraph, id: u128, kind: NodeKind, parent: u128, x: f64, w: f64) {
        let node = NodeData::new(NodeId(id), kind, x, 0.0, w, 10.0);
        g.apply(Op::Create { node, parent: NodeId(parent), index: g.children(NodeId(parent)).len() }).unwrap();
    }

    #[test]
    fn culls_to_viewport_and_sorts_by_draw_order() {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, NodeKind::Frame, 0, 0.0, 50.0);
        add(&mut g, 2, NodeKind::Rectangle, 1, 5.0, 10.0);
        add(&mut g, 3, NodeKind::Rectangle, 0, 10.0, 10.0);
        add(&mut g, 4, NodeKind::Rectangle, 0, 1000.0, 10.0);
        let s = RenderSnapshot::build(&g, &Viewport::default(), Size::new(100.0, 100.0));
        let ids: Vec<u128> = s.nodes.iter().map(|n| n.id.0).collect();
        assert_eq!(ids, vec![1, 2, 3]);
    }

    #[test]
    fn hidden_subtrees_dropped_locked_kept_and_opacity_inherited() {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, NodeKind::Frame, 0, 0.0, 50.0);
        add(&mut g, 2, NodeKind::Rectangle, 1, 5.0, 10.0);
        add(&mut g, 3, NodeKind::Rectangle, 0, 10.0, 10.0);
        fn patch(id: u128, props: PropPatch) -> Op {
            Op::SetProps { id: NodeId(id), props }
        }
        g.apply(patch(1, PropPatch { opacity: Some(0.5), ..Default::default() })).unwrap();
        g.apply(patch(2, PropPatch { opacity: Some(0.5), locked: Some(true), ..Default::default() })).unwrap();
        g.apply(patch(3, PropPatch { visible: Some(false), ..Default::default() })).unwrap();
        let s = RenderSnapshot::build(&g, &Viewport::default(), Size::new(100.0, 100.0));
        let ids: Vec<u128> = s.nodes.iter().map(|n| n.id.0).collect();
        assert_eq!(ids, vec![1, 2]);
        assert_eq!(s.nodes[1].opacity, 0.25);
        assert_eq!(s.nodes[1].bounds, Rect::new(5.0, 0.0, 10.0, 10.0));
    }

    #[test]
    fn zoom_and_pan_change_the_culling_rect() {
        let vp = Viewport { offset: stratum_core::viewport::Vec2::new(-200.0, 0.0), zoom: 2.0 };
        let r = viewport_world_rect(&vp, Size::new(100.0, 100.0));
        assert_eq!(r, Rect::new(100.0, 0.0, 50.0, 50.0));
    }
}
