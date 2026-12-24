//! Layout tools: align, distribute, flip and tidy up.
//!
//! Each function is pure. It reads the graph and returns the `Op`s to apply, which the caller
//! applies as one `Op::Batch` so the whole tool is a single undo step. Geometry is computed in
//! world coordinates and converted to parent-relative moves: a node's local offset changes by
//! the same amount as its world offset, because ancestors only translate. Coordinates are `f64`
//! and never rounded (Requirement 6.4).
//!
//! Locked nodes, and nodes under a locked ancestor, are skipped (Requirement 8.7); they take no
//! part in the selection bounds either. If every selected node is skipped the tool fails with
//! `LayoutError::AllLocked`. A node whose ancestor is also selected is skipped too, since it
//! travels with that ancestor. A tool that would change nothing returns an empty list.
//!
//! Limits of flip: a flipped frame or group moves as a whole and its children are not mirrored.
//! A line or arrow only stores which diagonal it follows (`NodeData::flip`), not its direction,
//! so flipping toggles the diagonal and may leave an arrowhead at the opposite end of the
//! segment compared with a true mirror image.

use std::fmt;

use crate::gesture::is_locked;
use crate::scene::{NodeId, NodeKind, Op, PropPatch, SceneGraph};
use crate::vector::{PathCmd, VectorPath};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    CenterH,
    Right,
    Top,
    CenterV,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignTo {
    /// The union bounds of the selection. With one node this falls back to its parent frame.
    Selection,
    /// Each node's own parent frame.
    Parent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LayoutError {
    /// Nothing is selected.
    Empty,
    NotFound(NodeId),
    /// Every selected node is locked (or under a locked ancestor).
    AllLocked,
    /// Distribute needs at least this many unlocked nodes.
    TooFew { needed: usize },
    /// Aligning to a parent needs a frame; the page root has no bounds.
    NoParentFrame(NodeId),
    /// Tidy up needs all nodes under the same parent.
    MixedParents,
}

impl fmt::Display for LayoutError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LayoutError::Empty => write!(f, "nothing is selected"),
            LayoutError::NotFound(id) => write!(f, "node {:032x} not found", id.0),
            LayoutError::AllLocked => write!(f, "all selected layers are locked"),
            LayoutError::TooFew { needed } => write!(f, "select at least {needed} unlocked layers"),
            LayoutError::NoParentFrame(id) => write!(f, "layer {:032x} is not inside a frame", id.0),
            LayoutError::MixedParents => write!(f, "tidy up needs layers that share the same parent"),
        }
    }
}

impl std::error::Error for LayoutError {}

/// World bounds as edges.
#[derive(Debug, Clone, Copy)]
struct Bounds {
    id: NodeId,
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
}

impl Bounds {
    fn w(&self) -> f64 {
        self.x1 - self.x0
    }
    fn h(&self) -> f64 {
        self.y1 - self.y0
    }
}

fn has_selected_ancestor(g: &SceneGraph, ids: &[NodeId], id: NodeId) -> bool {
    let mut cur = g.parent(id);
    while let Some(p) = cur {
        if ids.contains(&p) {
            return true;
        }
        cur = g.parent(p);
    }
    false
}

/// Validates `ids` and returns the nodes the tools may change, in selection order.
fn movable(g: &SceneGraph, ids: &[NodeId]) -> Result<Vec<Bounds>, LayoutError> {
    if ids.is_empty() {
        return Err(LayoutError::Empty);
    }
    let mut out: Vec<Bounds> = Vec::new();
    for &id in ids {
        if !g.contains(id) {
            return Err(LayoutError::NotFound(id));
        }
        if id == g.root() || out.iter().any(|b| b.id == id) || has_selected_ancestor(g, ids, id) || is_locked(g, id) {
            continue;
        }
        let (x, y, w, h) = g.world_bounds(id).ok_or(LayoutError::NotFound(id))?;
        out.push(Bounds { id, x0: x, y0: y, x1: x + w, y1: y + h });
    }
    if out.is_empty() {
        return Err(LayoutError::AllLocked);
    }
    Ok(out)
}

fn union(bs: &[Bounds]) -> Bounds {
    let mut u = bs[0];
    for b in &bs[1..] {
        u.x0 = u.x0.min(b.x0);
        u.y0 = u.y0.min(b.y0);
        u.x1 = u.x1.max(b.x1);
        u.y1 = u.y1.max(b.y1);
    }
    u
}

/// A move of `id` by a world-space delta, written as absolute parent-relative values for the
/// axes that change. `None` when the node does not move.
fn shift(g: &SceneGraph, id: NodeId, dx: f64, dy: f64) -> Option<Op> {
    let d = g.get(id)?;
    let mut props = PropPatch::default();
    if dx != 0.0 {
        props.x = Some(d.x + dx);
    }
    if dy != 0.0 {
        props.y = Some(d.y + dy);
    }
    (props.x.is_some() || props.y.is_some()).then_some(Op::SetProps { id, props })
}

fn parent_frame(g: &SceneGraph, id: NodeId) -> Result<Bounds, LayoutError> {
    let p = g.parent(id).filter(|&p| p != g.root()).ok_or(LayoutError::NoParentFrame(id))?;
    let (x, y, w, h) = g.world_bounds(p).ok_or(LayoutError::NoParentFrame(id))?;
    Ok(Bounds { id: p, x0: x, y0: y, x1: x + w, y1: y + h })
}

/// Aligns `ids` to the selection bounds or to their parent frames.
pub fn align(g: &SceneGraph, ids: &[NodeId], how: Align, to: AlignTo) -> Result<Vec<Op>, LayoutError> {
    let nodes = movable(g, ids)?;
    let selection_target = (to == AlignTo::Selection && nodes.len() > 1).then(|| union(&nodes));
    let mut ops = Vec::new();
    for b in &nodes {
        let t = match selection_target {
            Some(t) => t,
            None => parent_frame(g, b.id)?,
        };
        let (mut dx, mut dy) = (0.0, 0.0);
        match how {
            Align::Left => dx = t.x0 - b.x0,
            Align::CenterH => dx = (t.x0 + t.x1) / 2.0 - (b.x0 + b.x1) / 2.0,
            Align::Right => dx = t.x1 - b.x1,
            Align::Top => dy = t.y0 - b.y0,
            Align::CenterV => dy = (t.y0 + t.y1) / 2.0 - (b.y0 + b.y1) / 2.0,
            Align::Bottom => dy = t.y1 - b.y1,
        }
        ops.extend(shift(g, b.id, dx, dy));
    }
    Ok(ops)
}

/// Spreads three or more nodes so the gaps between neighbours (sorted by position) are equal.
/// The first and last stay where they are.
pub fn distribute(g: &SceneGraph, ids: &[NodeId], axis: Axis) -> Result<Vec<Op>, LayoutError> {
    let mut nodes = movable(g, ids)?;
    if nodes.len() < 3 {
        return Err(LayoutError::TooFew { needed: 3 });
    }
    let (start, size): (fn(&Bounds) -> f64, fn(&Bounds) -> f64) = match axis {
        Axis::Horizontal => (|b| b.x0, Bounds::w),
        Axis::Vertical => (|b| b.y0, Bounds::h),
    };
    nodes.sort_by(|a, b| start(a).total_cmp(&start(b)));
    let n = nodes.len();
    let first = start(&nodes[0]);
    let last = start(&nodes[n - 1]);
    let sizes: f64 = nodes[..n - 1].iter().map(size).sum();
    let gap = (last - first - sizes) / (n - 1) as f64;
    let mut ops = Vec::new();
    let mut pos = first;
    for b in &nodes[..n - 1] {
        let d = pos - start(b);
        let (dx, dy) = if axis == Axis::Horizontal { (d, 0.0) } else { (0.0, d) };
        ops.extend(shift(g, b.id, dx, dy));
        pos += size(b) + gap;
    }
    Ok(ops)
}

fn mirror_path(p: &VectorPath, axis: Axis) -> VectorPath {
    let m = |(x, y): (f64, f64)| match axis {
        Axis::Horizontal => (p.width - x, y),
        Axis::Vertical => (x, p.height - y),
    };
    let cmds = p
        .cmds
        .iter()
        .map(|c| match *c {
            PathCmd::MoveTo(a) => PathCmd::MoveTo(m(a)),
            PathCmd::LineTo(a) => PathCmd::LineTo(m(a)),
            PathCmd::CubicTo(a, b, c) => PathCmd::CubicTo(m(a), m(b), m(c)),
            PathCmd::Close => PathCmd::Close,
        })
        .collect();
    VectorPath { cmds, width: p.width, height: p.height }
}

/// Mirrors nodes within the selection bounds. Lines and arrows also switch diagonal, and vector
/// paths are mirrored inside their natural size. Other kinds only change position.
pub fn flip(g: &SceneGraph, ids: &[NodeId], axis: Axis) -> Result<Vec<Op>, LayoutError> {
    let nodes = movable(g, ids)?;
    let u = union(&nodes);
    let mut ops = Vec::new();
    for b in &nodes {
        let d = g.get(b.id).ok_or(LayoutError::NotFound(b.id))?;
        let mut props = PropPatch::default();
        match axis {
            Axis::Horizontal => {
                let dx = (u.x0 + u.x1 - b.x1) - b.x0;
                if dx != 0.0 {
                    props.x = Some(d.x + dx);
                }
            }
            Axis::Vertical => {
                let dy = (u.y0 + u.y1 - b.y1) - b.y0;
                if dy != 0.0 {
                    props.y = Some(d.y + dy);
                }
            }
        }
        match d.kind {
            // A line with a zero extent on either axis is its own mirror image.
            NodeKind::Line | NodeKind::Arrow if d.w != 0.0 && d.h != 0.0 => props.flip = Some(!d.flip),
            NodeKind::Vector => {
                if let Some(path) = &d.path {
                    props.path = Some(mirror_path(path, axis));
                }
            }
            _ => {}
        }
        if props != PropPatch::default() {
            ops.push(Op::SetProps { id: b.id, props });
        }
    }
    Ok(ops)
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        (v[n / 2 - 1] + v[n / 2]) / 2.0
    }
}

/// Gap used by `tidy_up` when there is nothing to measure.
pub const DEFAULT_TIDY_GAP: f64 = 20.0;

/// Arranges same-parent nodes into rows, left to right, wrapping at the selection width. Nodes
/// keep their reading order (top to bottom, then left to right). The spacing is the median gap
/// between neighbours in that order, or 20 for fewer than two nodes. The block stays anchored at
/// the selection's top-left corner.
pub fn tidy_up(g: &SceneGraph, ids: &[NodeId]) -> Result<Vec<Op>, LayoutError> {
    let mut nodes = movable(g, ids)?;
    let parent = g.parent(nodes[0].id);
    if nodes.iter().any(|b| g.parent(b.id) != parent) {
        return Err(LayoutError::MixedParents);
    }
    nodes.sort_by(|a, b| a.y0.total_cmp(&b.y0).then(a.x0.total_cmp(&b.x0)));
    let u = union(&nodes);
    let gap = if nodes.len() < 2 {
        DEFAULT_TIDY_GAP
    } else {
        median(
            nodes
                .windows(2)
                .map(|p| (p[1].x0 - p[0].x1).max(p[1].y0 - p[0].y1).max(0.0))
                .collect(),
        )
    };
    let widest = nodes.iter().map(Bounds::w).fold(0.0, f64::max);
    let limit = u.w().max(widest);
    let mut ops = Vec::new();
    let (mut x, mut y, mut row_h) = (u.x0, u.y0, 0.0_f64);
    for b in &nodes {
        if x > u.x0 && (x - u.x0) + b.w() > limit + 1e-9 {
            x = u.x0;
            y += row_h + gap;
            row_h = 0.0;
        }
        ops.extend(shift(g, b.id, x - b.x0, y - b.y0));
        x += b.w() + gap;
        row_h = row_h.max(b.h());
    }
    Ok(ops)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use crate::scene::NodeData;

    fn add(g: &mut SceneGraph, id: u128, kind: NodeKind, parent: u128, x: f64, y: f64, w: f64, h: f64) {
        let index = g.children(NodeId(parent)).len();
        g.apply(Op::Create { node: NodeData::new(NodeId(id), kind, x, y, w, h), parent: NodeId(parent), index })
            .unwrap();
    }

    fn ids(v: &[u128]) -> Vec<NodeId> {
        v.iter().map(|&i| NodeId(i)).collect()
    }

    fn lock(g: &mut SceneGraph, id: u128) {
        g.apply(Op::SetProps { id: NodeId(id), props: PropPatch { locked: Some(true), ..Default::default() } }).unwrap();
    }

    /// Applies ops as one batch with undo history, returning the history.
    fn run(g: &mut SceneGraph, ops: Vec<Op>) -> History {
        let mut h = History::new();
        let op = Op::Batch(ops);
        let inv = g.apply(op.clone()).unwrap();
        h.commit(op, inv);
        h
    }

    fn wb(g: &SceneGraph, id: u128) -> (f64, f64, f64, f64) {
        g.world_bounds(NodeId(id)).unwrap()
    }

    #[test]
    fn align_to_selection_keeps_fractions_and_undoes_in_one_step() {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, NodeKind::Rectangle, 0, 10.25, 0.0, 20.5, 10.0);
        add(&mut g, 2, NodeKind::Rectangle, 0, 100.5, 40.0, 30.25, 10.0);
        let before = g.clone();
        let ops = align(&g, &ids(&[1, 2]), Align::Right, AlignTo::Selection).unwrap();
        assert_eq!(ops.len(), 1);
        let mut h = run(&mut g, ops);
        assert_eq!(wb(&g, 1).0 + wb(&g, 1).2, 100.5 + 30.25);
        assert_eq!(g.get(NodeId(2)).unwrap().x, 100.5);
        assert_eq!(h.undo_entries().len(), 1);
        assert!(h.undo(&mut g));
        assert_eq!(g, before);
    }

    #[test]
    fn align_centers_and_edges() {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, NodeKind::Rectangle, 0, 0.0, 0.0, 10.0, 10.0);
        add(&mut g, 2, NodeKind::Rectangle, 0, 50.0, 30.0, 10.0, 20.0);
        let ops = align(&g, &ids(&[1, 2]), Align::CenterV, AlignTo::Selection).unwrap();
        run(&mut g, ops);
        assert_eq!(wb(&g, 1).1, 20.0);
        assert_eq!(wb(&g, 2).1, 15.0);
        let ops = align(&g, &ids(&[1, 2]), Align::Left, AlignTo::Selection).unwrap();
        run(&mut g, ops);
        assert_eq!(wb(&g, 2).0, 0.0);
        let ops = align(&g, &ids(&[1, 2]), Align::Bottom, AlignTo::Selection).unwrap();
        run(&mut g, ops);
        assert_eq!(wb(&g, 1).1 + 10.0, wb(&g, 2).1 + 20.0);
    }

    #[test]
    fn single_node_aligns_to_parent_frame_in_nested_frames() {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, NodeKind::Frame, 0, 100.0, 200.0, 300.0, 100.0);
        add(&mut g, 2, NodeKind::Frame, 1, 50.5, 10.0, 100.0, 80.0);
        add(&mut g, 3, NodeKind::Rectangle, 2, 3.0, 4.0, 20.0, 10.0);
        let ops = align(&g, &ids(&[3]), Align::Right, AlignTo::Selection).unwrap();
        run(&mut g, ops);
        // Local x is relative to frame 2 (width 100), not to world.
        assert_eq!(g.get(NodeId(3)).unwrap().x, 80.0);
        assert_eq!(g.get(NodeId(3)).unwrap().y, 4.0);
        assert_eq!(wb(&g, 3).0, 100.0 + 50.5 + 80.0);
        let ops = align(&g, &ids(&[3]), Align::CenterV, AlignTo::Parent).unwrap();
        run(&mut g, ops);
        assert_eq!(g.get(NodeId(3)).unwrap().y, 35.0);
    }

    #[test]
    fn align_across_parents_uses_world_coordinates() {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, NodeKind::Frame, 0, 100.0, 0.0, 100.0, 100.0);
        add(&mut g, 2, NodeKind::Rectangle, 1, 10.0, 0.0, 10.0, 10.0);
        add(&mut g, 3, NodeKind::Rectangle, 0, 0.0, 50.0, 10.0, 10.0);
        let ops = align(&g, &ids(&[2, 3]), Align::Left, AlignTo::Selection).unwrap();
        run(&mut g, ops);
        assert_eq!(wb(&g, 2).0, 0.0);
        // Selection left edge is node 3 at world 0, so node 2 moves to world 0 (local -100).
        assert_eq!(g.get(NodeId(2)).unwrap().x, -100.0);
        assert_eq!(g.get(NodeId(3)).unwrap().x, 0.0);
    }

    #[test]
    fn align_to_page_root_parent_is_an_error() {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, NodeKind::Rectangle, 0, 0.0, 0.0, 10.0, 10.0);
        assert_eq!(
            align(&g, &ids(&[1]), Align::Left, AlignTo::Selection).unwrap_err(),
            LayoutError::NoParentFrame(NodeId(1))
        );
    }

    #[test]
    fn locked_nodes_are_skipped_and_all_locked_is_an_error() {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, NodeKind::Rectangle, 0, 0.0, 0.0, 10.0, 10.0);
        add(&mut g, 2, NodeKind::Rectangle, 0, 50.0, 0.0, 10.0, 10.0);
        add(&mut g, 3, NodeKind::Frame, 0, 100.0, 100.0, 50.0, 50.0);
        add(&mut g, 4, NodeKind::Rectangle, 3, 0.0, 0.0, 10.0, 10.0);
        add(&mut g, 5, NodeKind::Rectangle, 0, 20.0, 0.0, 10.0, 10.0);
        lock(&mut g, 2);
        lock(&mut g, 3);
        let ops = align(&g, &ids(&[1, 2, 4, 5]), Align::Right, AlignTo::Selection).unwrap();
        // Only nodes 1 and 5 move; locked 2 and 4 are neither moved nor part of the bounds.
        assert_eq!(ops.len(), 1);
        run(&mut g, ops);
        assert_eq!((wb(&g, 1).0, g.get(NodeId(2)).unwrap().x, g.get(NodeId(4)).unwrap().x), (20.0, 50.0, 0.0));
        assert_eq!(align(&g, &ids(&[2, 4]), Align::Left, AlignTo::Selection).unwrap_err(), LayoutError::AllLocked);
        assert_eq!(flip(&g, &ids(&[2]), Axis::Horizontal).unwrap_err(), LayoutError::AllLocked);
        assert_eq!(align(&g, &[], Align::Left, AlignTo::Selection).unwrap_err(), LayoutError::Empty);
    }

    #[test]
    fn distribute_makes_gaps_equal_and_fixes_ends() {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, NodeKind::Rectangle, 0, 0.0, 0.0, 10.0, 10.0);
        add(&mut g, 2, NodeKind::Rectangle, 0, 15.0, 0.0, 30.0, 10.0);
        add(&mut g, 3, NodeKind::Rectangle, 0, 50.0, 0.0, 5.5, 10.0);
        add(&mut g, 4, NodeKind::Rectangle, 0, 100.0, 0.0, 10.0, 10.0);
        let before = g.clone();
        // Pass ids out of order: sorting is by position.
        let ops = distribute(&g, &ids(&[4, 2, 1, 3]), Axis::Horizontal).unwrap();
        let mut h = run(&mut g, ops);
        let gap1 = wb(&g, 2).0 - (wb(&g, 1).0 + wb(&g, 1).2);
        let gap2 = wb(&g, 3).0 - (wb(&g, 2).0 + wb(&g, 2).2);
        let gap3 = wb(&g, 4).0 - (wb(&g, 3).0 + wb(&g, 3).2);
        assert!((gap1 - gap2).abs() < 1e-12 && (gap2 - gap3).abs() < 1e-12);
        assert_eq!((wb(&g, 1).0, wb(&g, 4).0), (0.0, 100.0));
        assert!(h.undo(&mut g));
        assert_eq!(g, before);
    }

    #[test]
    fn distribute_vertical_and_too_few() {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, NodeKind::Rectangle, 0, 0.0, 0.0, 10.0, 10.0);
        add(&mut g, 2, NodeKind::Rectangle, 0, 0.0, 12.0, 10.0, 10.0);
        add(&mut g, 3, NodeKind::Rectangle, 0, 0.0, 90.0, 10.0, 10.0);
        let ops = distribute(&g, &ids(&[1, 2, 3]), Axis::Vertical).unwrap();
        run(&mut g, ops);
        assert_eq!(wb(&g, 2).1, 45.0);
        assert_eq!(distribute(&g, &ids(&[1, 2]), Axis::Vertical).unwrap_err(), LayoutError::TooFew { needed: 3 });
        lock(&mut g, 3);
        assert_eq!(distribute(&g, &ids(&[1, 2, 3]), Axis::Vertical).unwrap_err(), LayoutError::TooFew { needed: 3 });
    }

    #[test]
    fn flip_mirrors_positions_inside_selection_bounds() {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, NodeKind::Rectangle, 0, 0.5, 0.0, 10.0, 10.0);
        add(&mut g, 2, NodeKind::Rectangle, 0, 40.0, 20.0, 20.25, 10.0);
        let before = g.clone();
        let ops = flip(&g, &ids(&[1, 2]), Axis::Horizontal).unwrap();
        let mut h = run(&mut g, ops);
        assert_eq!(g.get(NodeId(1)).unwrap().x, 60.25 - 10.0);
        assert_eq!(g.get(NodeId(2)).unwrap().x, 0.5);
        assert_eq!(g.get(NodeId(1)).unwrap().y, 0.0);
        assert!(h.undo(&mut g));
        assert_eq!(g, before);
        let ops = flip(&g, &ids(&[1, 2]), Axis::Vertical).unwrap();
        run(&mut g, ops);
        assert_eq!(g.get(NodeId(1)).unwrap().y, 20.0);
        assert_eq!(g.get(NodeId(2)).unwrap().y, 0.0);
    }

    #[test]
    fn flip_toggles_line_diagonal_and_mirrors_vector_path() {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, NodeKind::Line, 0, 0.0, 0.0, 10.0, 10.0);
        add(&mut g, 2, NodeKind::Line, 0, 0.0, 20.0, 10.0, 0.0);
        let mut v = NodeData::new(NodeId(3), NodeKind::Vector, 30.0, 0.0, 20.0, 10.0);
        v.path = Some(VectorPath {
            cmds: vec![PathCmd::MoveTo((1.5, 2.0)), PathCmd::CubicTo((3.0, 4.0), (5.0, 6.0), (7.25, 8.0)), PathCmd::Close],
            width: 10.0,
            height: 10.0,
        });
        g.apply(Op::Create { node: v, parent: NodeId(0), index: 2 }).unwrap();
        let ops = flip(&g, &ids(&[1, 2, 3]), Axis::Horizontal).unwrap();
        run(&mut g, ops);
        assert!(g.get(NodeId(1)).unwrap().flip);
        assert!(!g.get(NodeId(2)).unwrap().flip, "a flat line is its own mirror image");
        let p = g.get(NodeId(3)).unwrap().path.clone().unwrap();
        assert_eq!(p.cmds[0], PathCmd::MoveTo((8.5, 2.0)));
        assert_eq!(p.cmds[1], PathCmd::CubicTo((7.0, 4.0), (5.0, 6.0), (2.75, 8.0)));
        assert_eq!(g.get(NodeId(3)).unwrap().x, 0.0);
        assert!(p.validate().is_ok());
    }

    #[test]
    fn tidy_up_wraps_into_rows_in_reading_order() {
        let mut g = SceneGraph::new(NodeId(0));
        // Scattered; selection bounds are 100 wide, so two 40-wide nodes fit per row at gap 10.
        add(&mut g, 1, NodeKind::Rectangle, 0, 0.0, 0.0, 40.0, 10.0);
        add(&mut g, 2, NodeKind::Rectangle, 0, 50.0, 0.5, 40.0, 20.0);
        add(&mut g, 3, NodeKind::Rectangle, 0, 10.0, 60.0, 40.0, 10.0);
        add(&mut g, 4, NodeKind::Rectangle, 0, 60.0, 61.0, 40.0, 10.0);
        let before = g.clone();
        let ops = tidy_up(&g, &ids(&[4, 3, 2, 1])).unwrap();
        let mut h = run(&mut g, ops);
        // Gaps in reading order: 10, 39.5 (v gap 60-20.5), 10 -> median 10.
        assert_eq!((wb(&g, 1).0, wb(&g, 1).1), (0.0, 0.0));
        assert_eq!((wb(&g, 2).0, wb(&g, 2).1), (50.0, 0.0));
        // Row 1 height is 20 (node 2), so row 2 starts at 20 + 10.
        assert_eq!((wb(&g, 3).0, wb(&g, 3).1), (0.0, 30.0));
        assert_eq!((wb(&g, 4).0, wb(&g, 4).1), (50.0, 30.0));
        assert!(h.undo(&mut g));
        assert_eq!(g, before);
    }

    #[test]
    fn tidy_up_single_node_and_mixed_parents() {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, NodeKind::Frame, 0, 100.0, 100.0, 200.0, 200.0);
        add(&mut g, 2, NodeKind::Rectangle, 1, 5.5, 5.5, 10.0, 10.0);
        add(&mut g, 3, NodeKind::Rectangle, 0, 0.0, 0.0, 10.0, 10.0);
        assert!(tidy_up(&g, &ids(&[2])).unwrap().is_empty());
        assert_eq!(tidy_up(&g, &ids(&[2, 3])).unwrap_err(), LayoutError::MixedParents);
    }

    #[test]
    fn tidy_up_nested_converts_to_local_coordinates() {
        let mut g = SceneGraph::new(NodeId(0));
        add(&mut g, 1, NodeKind::Frame, 0, 100.0, 100.0, 400.0, 400.0);
        add(&mut g, 2, NodeKind::Rectangle, 1, 10.0, 10.0, 20.0, 20.0);
        add(&mut g, 3, NodeKind::Rectangle, 1, 70.0, 12.0, 20.0, 20.0);
        add(&mut g, 4, NodeKind::Rectangle, 1, 130.0, 40.0, 20.0, 20.0);
        lock(&mut g, 4);
        let ops = tidy_up(&g, &ids(&[2, 3, 4])).unwrap();
        run(&mut g, ops);
        // Gap between 2 and 3 is 40; anchor is node 2's top-left.
        assert_eq!((g.get(NodeId(2)).unwrap().x, g.get(NodeId(2)).unwrap().y), (10.0, 10.0));
        assert_eq!((g.get(NodeId(3)).unwrap().x, g.get(NodeId(3)).unwrap().y), (70.0, 10.0));
        assert_eq!(g.get(NodeId(4)).unwrap().x, 130.0);
    }
}
