//! Canvas editing logic behind the creation tools, gestures and viewport commands.
//!
//! Everything here works on a [`Session`] or a [`SceneGraph`] and has no Tauri
//! dependency, so it can be unit tested. `commands.rs` wires it to the command layer.

use serde::{Deserialize, Serialize};
use specta::Type;
use stratum_core::document::{new_node_id, Session};
use stratum_core::gesture::{is_locked, marquee_select, GestureError, Handle, MoveGesture, ResizeGesture};
use stratum_core::scene::{NodeData, NodeId, NodeKind, Op, Paint, Rgba, SceneGraph, Stroke, TextAlign, TextProps};
use stratum_core::snap::GuideAxis;
use stratum_core::viewport::{Point, Rect, Size, Viewport};

use crate::commands::{failed, format_id, parse_id, CommandResult, NodeIdString, ViewportState};

/// Default size of a node created by a click without a drag.
const DEFAULT_SIZE: (f64, f64) = (100.0, 100.0);
const DEFAULT_TEXT_SIZE: (f64, f64) = (100.0, 24.0);
/// Default size of a line or arrow created by a click: horizontal, 100 long.
const DEFAULT_LINE_SIZE: (f64, f64) = (100.0, 0.0);
/// Fraction of the content size added as margin by zoom-to-fit.
const FIT_MARGIN: f64 = 0.05;

pub fn parse_kind(s: &str) -> Option<NodeKind> {
    match s {
        "frame" => Some(NodeKind::Frame),
        "rectangle" => Some(NodeKind::Rectangle),
        "ellipse" => Some(NodeKind::Ellipse),
        "text" => Some(NodeKind::Text),
        "line" => Some(NodeKind::Line),
        "arrow" => Some(NodeKind::Arrow),
        "polygon" => Some(NodeKind::Polygon),
        "star" => Some(NodeKind::Star),
        _ => None,
    }
}

fn solid(r: f64, g: f64, b: f64) -> Paint {
    Paint::Solid(Rgba { r, g, b, a: 1.0 })
}

/// The topmost visible, unlocked frame whose bounds contain the world point, preferring the
/// deepest one. `None` means the page root (the point is over empty canvas).
pub fn frame_at(graph: &SceneGraph, x: f64, y: f64) -> Option<NodeId> {
    fn search(g: &SceneGraph, parent: NodeId, x: f64, y: f64) -> Option<NodeId> {
        for &c in g.children(parent).iter().rev() {
            let Some(d) = g.get(c) else { continue };
            if d.kind != NodeKind::Frame || !d.visible || is_locked(g, c) {
                continue;
            }
            let Some((wx, wy, w, h)) = g.world_bounds(c) else { continue };
            if x >= wx && x <= wx + w && y >= wy && y <= wy + h {
                return search(g, c, x, y).or(Some(c));
            }
        }
        None
    }
    search(graph, graph.root(), x, y)
}

/// Builds the `Create` op for a new node whose world-space rectangle is `(x, y, w, h)`.
/// Negative sizes (dragging up or left) are normalised. A zero-sized rectangle, as from a
/// plain click, gets a default size. For lines and arrows the signs of `w` and `h` give the
/// direction: dragging up-right or down-left (opposite signs) sets `flip`. With `parent` of `None` the node goes into the frame
/// under `(x, y)`, else the page root, with no layout constraints.
pub fn build_create(
    graph: &SceneGraph,
    kind: NodeKind,
    rect: (f64, f64, f64, f64),
    parent: Option<NodeId>,
) -> (Op, NodeId) {
    let (mut x, mut y, mut w, mut h) = rect;
    let is_line = matches!(kind, NodeKind::Line | NodeKind::Arrow);
    let flip = is_line && (w < 0.0) != (h < 0.0) && w != 0.0 && h != 0.0;
    if w < 0.0 {
        x += w;
        w = -w;
    }
    if h < 0.0 {
        y += h;
        h = -h;
    }
    let (dw, dh) = match kind {
        NodeKind::Text => DEFAULT_TEXT_SIZE,
        NodeKind::Line | NodeKind::Arrow => DEFAULT_LINE_SIZE,
        _ => DEFAULT_SIZE,
    };
    if w < 1.0 && h < 1.0 {
        w = dw;
        h = dh;
    } else if is_line {
        // A perfectly horizontal or vertical line has a zero-sized axis.
        w = if w < 1.0 { 0.0 } else { w };
        h = if h < 1.0 { 0.0 } else { h };
    } else {
        w = w.max(1.0);
        h = h.max(1.0);
    }
    let parent = parent.filter(|p| graph.contains(*p)).or_else(|| frame_at(graph, rect.0, rect.1)).unwrap_or(graph.root());
    let (ox, oy) = graph.world_origin(parent).unwrap_or((0.0, 0.0));
    let id = new_node_id();
    let mut node = NodeData::new(id, kind, x - ox, y - oy, w, h);
    node.flip = flip;
    match kind {
        NodeKind::Line | NodeKind::Arrow => {
            node.name = if kind == NodeKind::Line { "Line" } else { "Arrow" }.into();
            node.strokes = vec![Stroke { paint: solid(0.0, 0.0, 0.0), width: stratum_core::shape::DEFAULT_LINE_WIDTH }];
        }
        NodeKind::Polygon | NodeKind::Star => {
            node.name = if kind == NodeKind::Polygon { "Polygon" } else { "Star" }.into();
            node.fills = vec![solid(0.85, 0.85, 0.85)];
        }
        NodeKind::Frame => {
            node.name = "Frame".into();
            node.fills = vec![solid(1.0, 1.0, 1.0)];
        }
        NodeKind::Rectangle => {
            node.name = "Rectangle".into();
            node.fills = vec![solid(0.85, 0.85, 0.85)];
        }
        NodeKind::Ellipse => {
            node.name = "Ellipse".into();
            node.fills = vec![solid(0.85, 0.85, 0.85)];
        }
        NodeKind::Text => {
            node.name = "Text".into();
            node.fills = vec![solid(0.0, 0.0, 0.0)];
            node.text = Some(TextProps {
                string: "Text".into(),
                family: "Noto Sans".into(),
                size: 16.0,
                weight: 400,
                line_height: 1.2,
                letter_spacing: 0.0,
                align: TextAlign::Left,
            });
        }
    }
    let index = graph.children(parent).len();
    (Op::Create { node, parent, index }, id)
}

/// A batch deleting `ids`. The root is skipped, and so is any node whose ancestor is also
/// listed (it goes with the ancestor). Returns `None` when nothing is left to delete.
pub fn build_delete(graph: &SceneGraph, ids: &[NodeId]) -> Option<Op> {
    let ids: Vec<NodeId> = ids.iter().copied().filter(|&i| i != graph.root()).collect();
    let mut keep: Vec<NodeId> = Vec::new();
    for &id in &ids {
        if !graph.contains(id) || keep.contains(&id) {
            continue;
        }
        let mut cur = graph.parent(id);
        let mut covered = false;
        while let Some(p) = cur {
            if ids.contains(&p) {
                covered = true;
                break;
            }
            cur = graph.parent(p);
        }
        if !covered {
            keep.push(id);
        }
    }
    (!keep.is_empty()).then(|| Op::Batch(keep.into_iter().map(|id| Op::Delete { id }).collect()))
}

/// The viewport that shows every node, or the default viewport for an empty page.
pub fn fit_viewport(graph: &SceneGraph, screen_w: f64, screen_h: f64) -> ViewportState {
    let mut u: Option<(f64, f64, f64, f64)> = None;
    let mut stack = graph.children(graph.root()).to_vec();
    while let Some(id) = stack.pop() {
        stack.extend_from_slice(graph.children(id));
        if let Some((x, y, w, h)) = graph.world_bounds(id) {
            u = Some(match u {
                None => (x, y, x + w, y + h),
                Some((a, b, c, d)) => (a.min(x), b.min(y), c.max(x + w), d.max(y + h)),
            });
        }
    }
    let Some((x0, y0, x1, y1)) = u else { return ViewportState { pan_x: 0.0, pan_y: 0.0, zoom: 1.0 } };
    let (mx, my) = ((x1 - x0) * FIT_MARGIN, (y1 - y0) * FIT_MARGIN);
    let bounds = Rect::new(x0 - mx, y0 - my, x1 - x0 + 2.0 * mx, y1 - y0 + 2.0 * my);
    let v = Viewport::fit(bounds, Size::new(screen_w.max(1.0), screen_h.max(1.0)));
    ViewportState { pan_x: v.offset.x, pan_y: v.offset.y, zoom: v.zoom }
}

pub fn to_viewport(v: ViewportState) -> Viewport {
    Viewport {
        offset: stratum_core::viewport::Vec2::new(v.pan_x, v.pan_y),
        zoom: v.zoom.clamp(stratum_core::viewport::MIN_ZOOM, stratum_core::viewport::MAX_ZOOM),
    }
}

/// World-space bounds of a node, for drawing selection handles.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct NodeBounds {
    pub id: NodeIdString,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub locked: bool,
}

pub fn bounds_of(graph: &SceneGraph, ids: &[NodeIdString]) -> Vec<NodeBounds> {
    ids.iter()
        .filter_map(|s| {
            let id = parse_id(s).ok()?;
            let (x, y, w, h) = graph.world_bounds(id)?;
            Some(NodeBounds { id: s.clone(), x, y, w, h, locked: is_locked(graph, id) })
        })
        .collect()
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
pub enum ResizeHandle {
    N,
    S,
    E,
    W,
    NE,
    NW,
    SE,
    SW,
}

impl From<ResizeHandle> for Handle {
    fn from(h: ResizeHandle) -> Self {
        match h {
            ResizeHandle::N => Handle::N,
            ResizeHandle::S => Handle::S,
            ResizeHandle::E => Handle::E,
            ResizeHandle::W => Handle::W,
            ResizeHandle::NE => Handle::NE,
            ResizeHandle::NW => Handle::NW,
            ResizeHandle::SE => Handle::SE,
            ResizeHandle::SW => Handle::SW,
        }
    }
}

/// What a gesture does. Move and Resize act on the current selection.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
#[serde(tag = "type")]
pub enum GestureStart {
    Move,
    Resize { handle: ResizeHandle },
    /// Marquee selection starting at a world point.
    Marquee { x: f64, y: f64 },
}

/// Pointer state sent with every gesture update. `dx`/`dy` are total world-space deltas since
/// the gesture began; `x`/`y` is the current world-space pointer position.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
pub struct GestureUpdate {
    pub dx: f64,
    pub dy: f64,
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
    /// The disable-snapping modifier is held.
    pub disable_snap: bool,
    /// Keep the aspect ratio while resizing.
    pub constrain: bool,
}

/// An alignment guide in world space: a vertical line at x, or a horizontal line at y.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct GuideLine {
    pub vertical: bool,
    pub position: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct MarqueeRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// What the frontend draws while a gesture runs.
#[derive(Debug, Clone, PartialEq, Serialize, Type, Default)]
pub struct GestureFeedback {
    pub guides: Vec<GuideLine>,
    pub marquee: Option<MarqueeRect>,
    /// New selection, set by marquee gestures.
    pub selection: Option<Vec<NodeIdString>>,
    /// Ids of nodes the gesture edited.
    pub changed_ids: Vec<NodeIdString>,
}

/// A gesture in progress.
pub enum ActiveGesture {
    Move(MoveGesture, Vec<NodeIdString>),
    Resize(ResizeGesture, NodeIdString),
    Marquee(Point),
}

fn gesture_err(e: GestureError) -> crate::commands::CommandError {
    failed(format!("gesture rejected: {e:?}"))
}

/// Starts a gesture over `selection`. Locked nodes are rejected without changing anything.
pub fn begin_gesture(
    session: &mut Session,
    selection: &[NodeIdString],
    start: GestureStart,
) -> CommandResult<ActiveGesture> {
    match start {
        GestureStart::Move => {
            let ids = selection.iter().map(|s| parse_id(s)).collect::<CommandResult<Vec<_>>>()?;
            let g = MoveGesture::begin(&session.graph, &mut session.history, &ids).map_err(gesture_err)?;
            Ok(ActiveGesture::Move(g, selection.to_vec()))
        }
        GestureStart::Resize { handle } => {
            let first = selection.first().ok_or_else(|| failed("nothing selected"))?;
            let id = parse_id(first)?;
            let g = ResizeGesture::begin(&session.graph, &mut session.history, id, handle.into()).map_err(gesture_err)?;
            Ok(ActiveGesture::Resize(g, first.clone()))
        }
        GestureStart::Marquee { x, y } => Ok(ActiveGesture::Marquee(Point::new(x, y))),
    }
}

/// Applies one pointer update. Edits are persisted as part of the open gesture.
pub fn update_gesture(session: &mut Session, gesture: &ActiveGesture, u: GestureUpdate) -> CommandResult<GestureFeedback> {
    match gesture {
        ActiveGesture::Move(g, ids) => {
            let r = g
                .update(&mut session.graph, &mut session.history, u.dx, u.dy, u.zoom.max(f64::MIN_POSITIVE), u.disable_snap)
                .map_err(gesture_err)?;
            session.persist_gesture_step();
            let guides = r
                .guides
                .iter()
                .map(|g| GuideLine { vertical: g.axis == GuideAxis::Vertical, position: g.position })
                .collect();
            Ok(GestureFeedback { guides, changed_ids: ids.clone(), ..Default::default() })
        }
        ActiveGesture::Resize(g, id) => {
            g.update(&mut session.graph, &mut session.history, u.dx, u.dy, u.constrain).map_err(gesture_err)?;
            session.persist_gesture_step();
            Ok(GestureFeedback { changed_ids: vec![id.clone()], ..Default::default() })
        }
        ActiveGesture::Marquee(start) => {
            let end = Point::new(u.x, u.y);
            let ids = marquee_select(&session.graph, *start, end).into_iter().map(format_id).collect();
            let marquee = MarqueeRect {
                x: start.x.min(end.x),
                y: start.y.min(end.y),
                w: (start.x - end.x).abs(),
                h: (start.y - end.y).abs(),
            };
            Ok(GestureFeedback { marquee: Some(marquee), selection: Some(ids), ..Default::default() })
        }
    }
}

/// Finishes a gesture, collapsing its edits into one undo entry.
pub fn end_gesture(session: &mut Session) {
    session.end_gesture();
}

#[cfg(test)]
mod tests {
    use super::*;
    use stratum_core::document::new_document_dir_name;

    fn session() -> (Session, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("stratum-editing-{}-{}", std::process::id(), new_document_dir_name()));
        (Session::create(&dir, |_| {}).unwrap(), dir)
    }

    #[test]
    fn new_shapes_get_defaults_and_line_direction() {
        let g = SceneGraph::new(NodeId(0));
        let node = |kind, rect| match build_create(&g, kind, rect, None).0 {
            Op::Create { node, .. } => node,
            _ => unreachable!(),
        };
        let p = node(NodeKind::Polygon, (0.0, 0.0, 50.0, 50.0));
        assert_eq!((p.point_count, p.fills.len()), (3, 1));
        let s = node(NodeKind::Star, (0.0, 0.0, 50.0, 50.0));
        assert_eq!((s.point_count, s.inner_ratio), (5, 0.382));
        // Drag down-right: no flip. Up-right (negative height) and down-left: flip.
        let l = node(NodeKind::Line, (10.0, 10.0, 40.0, 30.0));
        assert!(!l.flip && l.strokes.len() == 1 && l.fills.is_empty());
        let up_right = node(NodeKind::Arrow, (10.0, 40.0, 40.0, -30.0));
        assert!(up_right.flip);
        assert_eq!((up_right.x, up_right.y, up_right.w, up_right.h), (10.0, 10.0, 40.0, 30.0));
        let down_left = node(NodeKind::Line, (50.0, 10.0, -40.0, 30.0));
        assert!(down_left.flip);
        let up_left = node(NodeKind::Line, (50.0, 40.0, -40.0, -30.0));
        assert!(!up_left.flip);
        // Horizontal drag keeps a zero height; a click gives a default horizontal line.
        let flat = node(NodeKind::Line, (0.0, 5.0, 30.0, 0.0));
        assert_eq!((flat.w, flat.h), (30.0, 0.0));
        let click = node(NodeKind::Line, (0.0, 5.0, 0.0, 0.0));
        assert_eq!((click.w, click.h), (100.0, 0.0));
    }

    fn create(s: &mut Session, kind: NodeKind, rect: (f64, f64, f64, f64)) -> NodeId {
        let (op, id) = build_create(&s.graph, kind, rect, None);
        s.apply(op).unwrap();
        id
    }

    #[test]
    fn creates_each_kind_at_root_on_empty_canvas() {
        let (mut s, dir) = session();
        for (i, k) in [NodeKind::Frame, NodeKind::Rectangle, NodeKind::Ellipse, NodeKind::Text].into_iter().enumerate() {
            let id = create(&mut s, k, (i as f64 * 200.0 + 0.5, 10.25, 50.0, 40.0));
            assert_eq!(s.graph.parent(id), Some(s.graph.root()));
            let d = s.graph.get(id).unwrap();
            assert_eq!((d.kind, d.x, d.y, d.w, d.h), (k, i as f64 * 200.0 + 0.5, 10.25, 50.0, 40.0));
            assert_eq!(d.text.is_some(), k == NodeKind::Text);
        }
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn creation_goes_into_frame_under_pointer_with_relative_coordinates() {
        let (mut s, dir) = session();
        let outer = create(&mut s, NodeKind::Frame, (100.0, 100.0, 400.0, 400.0));
        let inner = create(&mut s, NodeKind::Frame, (150.0, 150.0, 100.0, 100.0));
        assert_eq!(s.graph.parent(inner), Some(outer));
        let r = create(&mut s, NodeKind::Rectangle, (160.0, 170.0, 10.0, 10.0));
        assert_eq!(s.graph.parent(r), Some(inner));
        let d = s.graph.get(r).unwrap();
        assert_eq!((d.x, d.y), (10.0, 20.0));
        assert_eq!(s.graph.world_bounds(r).unwrap(), (160.0, 170.0, 10.0, 10.0));
        // Outside every frame goes to the root.
        let free = create(&mut s, NodeKind::Rectangle, (900.0, 900.0, 10.0, 10.0));
        assert_eq!(s.graph.parent(free), Some(s.graph.root()));
        // A locked frame is skipped.
        s.apply(Op::SetProps { id: outer, props: stratum_core::scene::PropPatch { locked: Some(true), ..Default::default() } })
            .unwrap();
        let skipped = create(&mut s, NodeKind::Rectangle, (300.0, 300.0, 10.0, 10.0));
        assert_eq!(s.graph.parent(skipped), Some(s.graph.root()));
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn click_uses_default_size_and_negative_drag_is_normalised() {
        let (mut s, dir) = session();
        let a = create(&mut s, NodeKind::Rectangle, (5.0, 6.0, 0.0, 0.0));
        let d = s.graph.get(a).unwrap();
        assert_eq!((d.w, d.h), (100.0, 100.0));
        let b = create(&mut s, NodeKind::Rectangle, (50.0, 50.0, -20.0, -10.0));
        let d = s.graph.get(b).unwrap();
        assert_eq!((d.x, d.y, d.w, d.h), (30.0, 40.0, 20.0, 10.0));
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delete_removes_subtree_and_undo_redo_round_trip() {
        let (mut s, dir) = session();
        let f = create(&mut s, NodeKind::Frame, (0.0, 0.0, 100.0, 100.0));
        let c = create(&mut s, NodeKind::Rectangle, (10.0, 10.0, 10.0, 10.0));
        assert_eq!(s.graph.parent(c), Some(f));
        let before = s.graph.clone();
        // The child is listed too; it must not be deleted twice.
        let op = build_delete(&s.graph, &[f, c, s.graph.root()]).unwrap();
        s.apply(op).unwrap();
        assert!(!s.graph.contains(f) && !s.graph.contains(c));
        assert!(s.undo());
        assert_eq!(s.graph, before);
        assert!(s.redo());
        assert!(!s.graph.contains(f));
        assert!(s.undo() && s.undo() && s.undo() && !s.undo());
        assert_eq!(s.graph.children(s.graph.root()).len(), 0);
        assert!(build_delete(&s.graph, &[s.graph.root()]).is_none());
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn move_gesture_is_one_undo_entry_and_persists_across_reopen() {
        let (mut s, dir) = session();
        let r = create(&mut s, NodeKind::Rectangle, (10.0, 10.0, 50.0, 50.0));
        let id = format_id(r);
        let g = begin_gesture(&mut s, &[id.clone()], GestureStart::Move).unwrap();
        for i in 1..=5 {
            let u = GestureUpdate { dx: i as f64 * 3.0, dy: 0.5, x: 0.0, y: 0.0, zoom: 1.0, disable_snap: true, constrain: false };
            let fb = update_gesture(&mut s, &g, u).unwrap();
            assert_eq!(fb.changed_ids, vec![id.clone()]);
        }
        end_gesture(&mut s);
        assert_eq!(s.history.undo_entries().len(), 2); // create + one move
        let d = s.graph.get(r).unwrap();
        assert_eq!((d.x, d.y), (25.0, 10.5));
        drop(s); // flushes pending writes
        let mut s = Session::open(&dir, |_| {}).unwrap();
        let d = s.graph.get(r).unwrap();
        assert_eq!((d.x, d.y), (25.0, 10.5));
        assert_eq!(s.history.undo_entries().len(), 2);
        assert!(s.undo());
        assert_eq!(s.graph.get(r).unwrap().x, 10.0);
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn move_snaps_and_reports_guides_and_locked_is_rejected() {
        let (mut s, dir) = session();
        let a = create(&mut s, NodeKind::Rectangle, (0.0, 0.0, 100.0, 100.0));
        let b = create(&mut s, NodeKind::Rectangle, (300.0, 300.0, 50.0, 50.0));
        let g = begin_gesture(&mut s, &[format_id(b)], GestureStart::Move).unwrap();
        let u = GestureUpdate { dx: -197.0, dy: -150.0, x: 0.0, y: 0.0, zoom: 1.0, disable_snap: false, constrain: false };
        let fb = update_gesture(&mut s, &g, u).unwrap();
        assert!(fb.guides.iter().any(|g| g.vertical && g.position == 100.0));
        assert_eq!(s.graph.get(b).unwrap().x, 100.0);
        end_gesture(&mut s);
        s.apply(Op::SetProps { id: a, props: stratum_core::scene::PropPatch { locked: Some(true), ..Default::default() } })
            .unwrap();
        assert!(begin_gesture(&mut s, &[format_id(a)], GestureStart::Move).is_err());
        assert!(!s.history.in_gesture());
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn resize_and_marquee_gestures() {
        let (mut s, dir) = session();
        let r = create(&mut s, NodeKind::Rectangle, (10.0, 10.0, 100.0, 50.0));
        let g = begin_gesture(&mut s, &[format_id(r)], GestureStart::Resize { handle: ResizeHandle::SE }).unwrap();
        let u = GestureUpdate { dx: 20.5, dy: 4.0, x: 0.0, y: 0.0, zoom: 1.0, disable_snap: true, constrain: false };
        update_gesture(&mut s, &g, u).unwrap();
        end_gesture(&mut s);
        let d = s.graph.get(r).unwrap();
        assert_eq!((d.w, d.h), (120.5, 54.0));

        let m = begin_gesture(&mut s, &[], GestureStart::Marquee { x: 200.0, y: 200.0 }).unwrap();
        let u = GestureUpdate { dx: 0.0, dy: 0.0, x: 0.0, y: 0.0, zoom: 1.0, disable_snap: false, constrain: false };
        let fb = update_gesture(&mut s, &m, u).unwrap();
        assert_eq!(fb.selection, Some(vec![format_id(r)]));
        assert_eq!(fb.marquee, Some(MarqueeRect { x: 0.0, y: 0.0, w: 200.0, h: 200.0 }));
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn fit_viewport_contains_all_nodes() {
        let (mut s, dir) = session();
        assert_eq!(fit_viewport(&s.graph, 800.0, 600.0).zoom, 1.0);
        let a = create(&mut s, NodeKind::Rectangle, (-500.0, -300.0, 100.0, 100.0));
        let b = create(&mut s, NodeKind::Rectangle, (2000.0, 900.0, 100.0, 100.0));
        let v = fit_viewport(&s.graph, 800.0, 600.0);
        let vp = to_viewport(v);
        for id in [a, b] {
            let (x, y, w, h) = s.graph.world_bounds(id).unwrap();
            let tl = vp.world_to_screen(Point::new(x, y));
            let br = vp.world_to_screen(Point::new(x + w, y + h));
            assert!(tl.x >= 0.0 && tl.y >= 0.0 && br.x <= 800.0 && br.y <= 600.0);
        }
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }
}
