//! Direct manipulation gestures: move, resize and marquee selection.
//!
//! Gestures apply their edits to the graph live and record them in a `History`
//! gesture, so one drag collapses to a single undo entry. Coordinates are `f64`
//! and are never rounded (Requirement 6.4). Locked nodes, and nodes under a
//! locked ancestor, are rejected at `begin` (Requirement 8.7).
//!
//! Deltas passed to `update` are total world-space deltas since the gesture
//! began, not incremental. Each update recomputes from the original values, so
//! no floating point error accumulates over a long drag.

use crate::history::History;
use crate::scene::{NodeId, Op, OpError, PropPatch, SceneGraph};
use crate::snap::{self, Guide, Rect as SnapRect};
use crate::viewport::{Point, Rect};

#[derive(Debug, Clone, PartialEq)]
pub enum GestureError {
    /// The node, or one of its ancestors, is locked.
    Locked(NodeId),
    NotFound(NodeId),
    /// Nothing to manipulate.
    EmptySelection,
    Op(OpError),
}

impl From<OpError> for GestureError {
    fn from(e: OpError) -> Self {
        GestureError::Op(e)
    }
}

/// True if the node or any ancestor is locked.
pub fn is_locked(g: &SceneGraph, id: NodeId) -> bool {
    let mut cur = Some(id);
    while let Some(c) = cur {
        if g.get(c).map_or(false, |d| d.locked) {
            return true;
        }
        cur = g.parent(c);
    }
    false
}

fn is_ancestor(g: &SceneGraph, anc: NodeId, mut id: NodeId) -> bool {
    while let Some(p) = g.parent(id) {
        if p == anc {
            return true;
        }
        id = p;
    }
    false
}

fn commit(g: &mut SceneGraph, h: &mut History, op: Op) -> Result<(), GestureError> {
    let inv = g.apply(op.clone())?;
    h.commit(op, inv);
    Ok(())
}

fn pos_patch(x: f64, y: f64) -> PropPatch {
    PropPatch { x: Some(x), y: Some(y), ..Default::default() }
}

/// Click selection: the topmost pickable node under `p`, or `None` (clears selection).
pub fn click_select(g: &SceneGraph, p: Point) -> Option<NodeId> {
    g.hit_test(p)
}

/// Marquee selection: pickable nodes intersecting the rectangle spanned by the two
/// corner points, in any drag direction. Locked and hidden nodes are excluded.
pub fn marquee_select(g: &SceneGraph, start: Point, end: Point) -> Vec<NodeId> {
    let (x0, x1) = (start.x.min(end.x), start.x.max(end.x));
    let (y0, y1) = (start.y.min(end.y), start.y.max(end.y));
    g.query_rect(Rect::new(x0, y0, x1 - x0, y1 - y0))
}

/// An in-progress move of the selection.
#[derive(Debug)]
pub struct MoveGesture {
    /// (id, original parent-relative x, y)
    nodes: Vec<(NodeId, f64, f64)>,
}

/// Result of a move update.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct MoveUpdate {
    /// The delta actually applied after snapping.
    pub dx: f64,
    pub dy: f64,
    pub guides: Vec<Guide>,
}

impl MoveGesture {
    /// Starts moving `selection`. Fails without changing anything if any selected
    /// node is locked or missing. A node whose ancestor is also selected is not
    /// moved separately, since it travels with the ancestor.
    pub fn begin(g: &SceneGraph, history: &mut History, selection: &[NodeId]) -> Result<Self, GestureError> {
        if selection.is_empty() {
            return Err(GestureError::EmptySelection);
        }
        for &id in selection {
            if !g.contains(id) {
                return Err(GestureError::NotFound(id));
            }
            if is_locked(g, id) {
                return Err(GestureError::Locked(id));
            }
        }
        let mut nodes = Vec::new();
        for &id in selection {
            if id == g.root() || selection.iter().any(|&o| o != id && is_ancestor(g, o, id)) {
                continue;
            }
            if nodes.iter().any(|(n, _, _)| *n == id) {
                continue;
            }
            let d = g.get(id).expect("checked");
            nodes.push((id, d.x, d.y));
        }
        if nodes.is_empty() {
            return Err(GestureError::EmptySelection);
        }
        history.begin_gesture();
        Ok(MoveGesture { nodes })
    }

    /// Moves the selection to `original + (dx, dy)`, snapping to siblings and the
    /// parent frame unless `disable_snap` is set. `zoom` converts the 6 px snap
    /// threshold to world units.
    pub fn update(
        &self,
        g: &mut SceneGraph,
        history: &mut History,
        dx: f64,
        dy: f64,
        zoom: f64,
        disable_snap: bool,
    ) -> Result<MoveUpdate, GestureError> {
        let (mut ax, mut ay) = (dx, dy);
        let mut guides = Vec::new();
        if !disable_snap {
            if let Some(moving) = self.moving_bounds(g, dx, dy) {
                let s = snap::snap_screen(moving, &self.candidates(g), zoom, false);
                ax += s.dx;
                ay += s.dy;
                guides = s.guides;
            }
        }
        let ops = self
            .nodes
            .iter()
            .map(|&(id, x, y)| Op::SetProps { id, props: pos_patch(x + ax, y + ay) })
            .collect();
        commit(g, history, Op::Batch(ops))?;
        Ok(MoveUpdate { dx: ax, dy: ay, guides })
    }

    pub fn end(self, history: &mut History) {
        history.end_gesture();
    }

    /// Union of the moved nodes' original world bounds, shifted by (dx, dy).
    fn moving_bounds(&self, g: &SceneGraph, dx: f64, dy: f64) -> Option<SnapRect> {
        let mut u: Option<(f64, f64, f64, f64)> = None;
        for &(id, ox, oy) in &self.nodes {
            // Current position may already be shifted; recover the original world origin.
            let cur = g.get(id)?;
            let (wx, wy, w, h) = g.world_bounds(id)?;
            let (x0, y0) = (wx - cur.x + ox + dx, wy - cur.y + oy + dy);
            u = Some(match u {
                None => (x0, y0, x0 + w, y0 + h),
                Some((a, b, c, d)) => (a.min(x0), b.min(y0), c.max(x0 + w), d.max(y0 + h)),
            });
        }
        u.map(|(a, b, c, d)| SnapRect::new(a, b, c - a, d - b))
    }

    /// Visible siblings of the first moved node (excluding the moved nodes) plus
    /// its parent frame when that is not the page root.
    fn candidates(&self, g: &SceneGraph) -> Vec<SnapRect> {
        let Some(&(first, _, _)) = self.nodes.first() else { return Vec::new() };
        let Some(parent) = g.parent(first) else { return Vec::new() };
        let mut out = Vec::new();
        for &c in g.children(parent) {
            if self.nodes.iter().any(|(n, _, _)| *n == c) || !g.get(c).map_or(false, |d| d.visible) {
                continue;
            }
            if let Some((x, y, w, h)) = g.world_bounds(c) {
                out.push(SnapRect::new(x, y, w, h));
            }
        }
        if parent != g.root() {
            if let Some((x, y, w, h)) = g.world_bounds(parent) {
                out.push(SnapRect::new(x, y, w, h));
            }
        }
        out
    }
}

/// Which resize handle is being dragged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handle {
    N,
    S,
    E,
    W,
    NE,
    NW,
    SE,
    SW,
}

impl Handle {
    fn moves_left(self) -> bool {
        matches!(self, Handle::W | Handle::NW | Handle::SW)
    }
    fn moves_right(self) -> bool {
        matches!(self, Handle::E | Handle::NE | Handle::SE)
    }
    fn moves_top(self) -> bool {
        matches!(self, Handle::N | Handle::NE | Handle::NW)
    }
    fn moves_bottom(self) -> bool {
        matches!(self, Handle::S | Handle::SE | Handle::SW)
    }
}

/// An in-progress resize of one node. The opposite edge or corner stays fixed.
/// Dragging a handle past the opposite edge clamps the size at zero.
#[derive(Debug)]
pub struct ResizeGesture {
    id: NodeId,
    handle: Handle,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl ResizeGesture {
    pub fn begin(g: &SceneGraph, history: &mut History, id: NodeId, handle: Handle) -> Result<Self, GestureError> {
        let d = g.get(id).ok_or(GestureError::NotFound(id))?;
        if id == g.root() || is_locked(g, id) {
            return Err(GestureError::Locked(id));
        }
        let (x, y, w, h) = (d.x, d.y, d.w, d.h);
        history.begin_gesture();
        Ok(ResizeGesture { id, handle, x, y, w, h })
    }

    /// Resizes by the total world-space pointer delta `(dx, dy)`. With `constrain`,
    /// the original width-to-height ratio is preserved (when both sizes are nonzero).
    /// Returns the new parent-relative `(x, y, w, h)`.
    pub fn update(
        &self,
        g: &mut SceneGraph,
        history: &mut History,
        dx: f64,
        dy: f64,
        constrain: bool,
    ) -> Result<(f64, f64, f64, f64), GestureError> {
        let (x, y, w, h) = self.compute(dx, dy, constrain);
        let props = PropPatch { x: Some(x), y: Some(y), w: Some(w), h: Some(h), ..Default::default() };
        commit(g, history, Op::SetProps { id: self.id, props })?;
        Ok((x, y, w, h))
    }

    pub fn end(self, history: &mut History) {
        history.end_gesture();
    }

    fn compute(&self, dx: f64, dy: f64, constrain: bool) -> (f64, f64, f64, f64) {
        let hd = self.handle;
        let mut w = self.w + if hd.moves_right() { dx } else if hd.moves_left() { -dx } else { 0.0 };
        let mut h = self.h + if hd.moves_bottom() { dy } else if hd.moves_top() { -dy } else { 0.0 };
        w = w.max(0.0);
        h = h.max(0.0);
        let horizontal = hd.moves_left() || hd.moves_right();
        let vertical = hd.moves_top() || hd.moves_bottom();
        if constrain && self.w > 0.0 && self.h > 0.0 {
            let (fx, fy) = (w / self.w, h / self.h);
            let s = match (horizontal, vertical) {
                (true, true) => fx.max(fy),
                (true, false) => fx,
                _ => fy,
            };
            w = self.w * s;
            h = self.h * s;
        }
        // Anchor the opposite edge. A handle on one axis only keeps the other axis centered.
        let x = if hd.moves_left() {
            self.x + self.w - w
        } else if hd.moves_right() {
            self.x
        } else {
            self.x + (self.w - w) / 2.0
        };
        let y = if hd.moves_top() {
            self.y + self.h - h
        } else if hd.moves_bottom() {
            self.y
        } else {
            self.y + (self.h - h) / 2.0
        };
        (x, y, w, h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{NodeData, NodeKind};

    fn add(g: &mut SceneGraph, id: u128, kind: NodeKind, parent: u128, x: f64, y: f64, w: f64, h: f64) {
        let index = g.children(NodeId(parent)).len();
        g.apply(Op::Create { node: NodeData::new(NodeId(id), kind, x, y, w, h), parent: NodeId(parent), index })
            .unwrap();
    }

    fn setup() -> (SceneGraph, History) {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, NodeKind::Rectangle, 0, 10.0, 10.0, 100.0, 50.0);
        add(&mut g, 2, NodeKind::Rectangle, 0, 500.0, 500.0, 20.0, 20.0);
        (g, History::new())
    }

    #[test]
    fn move_keeps_fractions_collapses_to_one_undo_entry() {
        let (mut g, mut h) = setup();
        let before = g.clone();
        let mv = MoveGesture::begin(&g, &mut h, &[NodeId(1)]).unwrap();
        for i in 1..=5 {
            mv.update(&mut g, &mut h, 0.1 * i as f64, 0.37, 1.0, true).unwrap();
        }
        let d = g.get(NodeId(1)).unwrap();
        assert_eq!((d.x, d.y), (10.0 + 0.5, 10.0 + 0.37));
        mv.end(&mut h);
        assert_eq!(h.undo_entries().len(), 1);
        assert!(h.undo(&mut g));
        assert_eq!(g, before);
    }

    #[test]
    fn move_snaps_unless_disabled() {
        let (mut g, mut h) = setup();
        let mv = MoveGesture::begin(&g, &mut h, &[NodeId(2)]).unwrap();
        // Node 2 left edge 500 -> 108 + 392... target node 1 right edge 110: dx = -390 + 2.
        let u = mv.update(&mut g, &mut h, -388.0, 0.0, 1.0, false).unwrap();
        assert_eq!(g.get(NodeId(2)).unwrap().x, 110.0);
        assert_eq!(u.dx, -390.0);
        assert!(!u.guides.is_empty());
        let u = mv.update(&mut g, &mut h, -388.0, 0.0, 1.0, true).unwrap();
        assert_eq!(g.get(NodeId(2)).unwrap().x, 112.0);
        assert!(u.guides.is_empty());
    }

    #[test]
    fn locked_nodes_rejected_including_via_ancestor() {
        let (mut g, mut h) = setup();
        add(&mut g, 3, NodeKind::Frame, 0, 0.0, 0.0, 50.0, 50.0);
        add(&mut g, 4, NodeKind::Rectangle, 3, 1.0, 1.0, 5.0, 5.0);
        g.apply(Op::SetProps { id: NodeId(3), props: PropPatch { locked: Some(true), ..Default::default() } }).unwrap();
        let before = g.clone();
        assert_eq!(MoveGesture::begin(&g, &mut h, &[NodeId(1), NodeId(4)]).unwrap_err(), GestureError::Locked(NodeId(4)));
        assert_eq!(
            ResizeGesture::begin(&g, &mut h, NodeId(3), Handle::SE).unwrap_err(),
            GestureError::Locked(NodeId(3))
        );
        assert!(!h.in_gesture());
        assert_eq!(g, before);
    }

    #[test]
    fn moving_frame_and_child_together_moves_child_once() {
        let mut g = SceneGraph::new(NodeId(0));
        let mut h = History::new();
        add(&mut g, 1, NodeKind::Frame, 0, 0.0, 0.0, 100.0, 100.0);
        add(&mut g, 2, NodeKind::Rectangle, 1, 5.0, 5.0, 10.0, 10.0);
        let mv = MoveGesture::begin(&g, &mut h, &[NodeId(1), NodeId(2)]).unwrap();
        mv.update(&mut g, &mut h, 30.0, 40.0, 1.0, true).unwrap();
        assert_eq!(g.world_bounds(NodeId(2)).unwrap(), (35.0, 45.0, 10.0, 10.0));
    }

    #[test]
    fn resize_se_and_nw_anchor_opposite_corner() {
        let (mut g, mut h) = setup();
        let r = ResizeGesture::begin(&g, &mut h, NodeId(1), Handle::SE).unwrap();
        assert_eq!(r.update(&mut g, &mut h, 0.25, 0.5, false).unwrap(), (10.0, 10.0, 100.25, 50.5));
        r.end(&mut h);
        let r = ResizeGesture::begin(&g, &mut h, NodeId(1), Handle::NW).unwrap();
        let (x, y, w, hh) = r.update(&mut g, &mut h, -5.5, -2.0, false).unwrap();
        assert_eq!((x, y, w, hh), (4.5, 8.0, 105.75, 52.5));
        r.end(&mut h);
    }

    #[test]
    fn resize_constrain_preserves_aspect_ratio() {
        let (mut g, mut h) = setup();
        let r = ResizeGesture::begin(&g, &mut h, NodeId(1), Handle::SE).unwrap();
        let (_, _, w, hh) = r.update(&mut g, &mut h, 33.0, 1.0, true).unwrap();
        assert!((w / hh - 2.0).abs() < 1e-12);
        let r2 = ResizeGesture::begin(&g, &mut h, NodeId(1), Handle::E).unwrap();
        let (_, _, w, hh) = r2.update(&mut g, &mut h, 10.0, 0.0, true).unwrap();
        assert!((w / hh - 2.0).abs() < 1e-12);
    }

    #[test]
    fn marquee_selects_intersecting_in_any_direction_and_skips_locked() {
        let (mut g, _) = setup();
        let ids = marquee_select(&g, Point::new(50.0, 50.0), Point::new(0.0, 0.0));
        assert_eq!(ids, vec![NodeId(1)]);
        g.apply(Op::SetProps { id: NodeId(1), props: PropPatch { locked: Some(true), ..Default::default() } }).unwrap();
        assert!(marquee_select(&g, Point::new(0.0, 0.0), Point::new(50.0, 50.0)).is_empty());
    }
}
