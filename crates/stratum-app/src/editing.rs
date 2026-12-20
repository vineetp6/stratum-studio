//! Canvas editing logic behind the creation tools, gestures and viewport commands.
//!
//! Everything here works on a [`Session`] or a [`SceneGraph`] and has no Tauri
//! dependency, so it can be unit tested. `commands.rs` wires it to the command layer.

use serde::{Deserialize, Serialize};
use specta::Type;
use stratum_core::document::{new_node_id, Session};
use stratum_core::gesture::{is_locked, marquee_select, GestureError, Handle, MoveGesture, ResizeGesture};
use stratum_core::scene::{NodeData, NodeId, NodeKind, Op, Paint, PropPatch, Rgba, SceneGraph, Stroke, TextAlign, TextProps};
use stratum_render::text::FontLibrary;
use stratum_core::snap::GuideAxis;
use stratum_core::vector::{PathCmd, VectorPath};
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
    // A plain click makes auto-width text; a drag makes a fixed-width box.
    let clicked = w < 1.0 && h < 1.0;
    if clicked {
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
        // Vector nodes are built by `build_create_vector`, which supplies the path.
        NodeKind::Vector => node.name = "Vector".into(),
        NodeKind::Text => {
            node.name = "Text".into();
            node.fills = vec![solid(0.0, 0.0, 0.0)];
            node.text = Some(TextProps {
                string: String::new(),
                family: "Noto Sans".into(),
                size: 16.0,
                weight: 400,
                line_height: 1.2,
                letter_spacing: 0.0,
                align: TextAlign::Left,
                auto_width: clicked,
            });
        }
    }
    let index = graph.children(parent).len();
    (Op::Create { node, parent, index }, id)
}

/// One command of a path on the wire, in world coordinates.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type")]
pub enum PathSegment {
    MoveTo { x: f64, y: f64 },
    LineTo { x: f64, y: f64 },
    /// Cubic Bézier with control points `(x1, y1)` and `(x2, y2)` ending at `(x, y)`.
    CubicTo { x1: f64, y1: f64, x2: f64, y2: f64, x: f64, y: f64 },
    Close,
}

impl From<PathSegment> for PathCmd {
    fn from(s: PathSegment) -> Self {
        match s {
            PathSegment::MoveTo { x, y } => PathCmd::MoveTo((x, y)),
            PathSegment::LineTo { x, y } => PathCmd::LineTo((x, y)),
            PathSegment::CubicTo { x1, y1, x2, y2, x, y } => PathCmd::CubicTo((x1, y1), (x2, y2), (x, y)),
            PathSegment::Close => PathCmd::Close,
        }
    }
}

/// Builds the `Create` op for a vector node from path commands in world coordinates. The node
/// bounds are the tight bounding box of the curve and the path is stored relative to it. With
/// `closed`, a `Close` is appended unless the path already ends with one. The node goes into
/// `parent`, else the frame under the path start, else the page root. `stroke` defaults to
/// black 2px and `fill` to light grey for closed paths and none for open ones.
pub fn build_create_vector(
    graph: &SceneGraph,
    segments: &[PathSegment],
    closed: bool,
    stroke: Option<Stroke>,
    fill: Option<Paint>,
    parent: Option<NodeId>,
) -> CommandResult<(Op, NodeId)> {
    let mut cmds: Vec<PathCmd> = segments.iter().copied().map(PathCmd::from).collect();
    if closed && cmds.last() != Some(&PathCmd::Close) {
        cmds.push(PathCmd::Close);
    }
    if cmds.len() < 2 {
        return Err(failed("a path needs at least two commands"));
    }
    let (path, (bx, by, bw, bh)) = VectorPath::from_world(&cmds).map_err(failed)?;
    let start = match cmds[0] {
        PathCmd::MoveTo(p) => p,
        _ => (bx, by),
    };
    let has_area = path.has_closed_subpath();
    let parent = parent.filter(|p| graph.contains(*p)).or_else(|| frame_at(graph, start.0, start.1)).unwrap_or(graph.root());
    let (ox, oy) = graph.world_origin(parent).unwrap_or((0.0, 0.0));
    let id = new_node_id();
    let mut node = NodeData::new(id, NodeKind::Vector, bx - ox, by - oy, bw, bh);
    node.name = "Vector".into();
    node.path = Some(path);
    node.strokes = vec![stroke.unwrap_or(Stroke { paint: solid(0.0, 0.0, 0.0), width: stratum_core::shape::DEFAULT_LINE_WIDTH })];
    node.fills = match fill {
        Some(f) => vec![f],
        None if has_area => vec![solid(0.85, 0.85, 0.85)],
        None => Vec::new(),
    };
    let index = graph.children(parent).len();
    Ok((Op::Create { node, parent, index }, id))
}

/// Fonts used to measure text. Built once; the renderer has its own copy.
pub fn fonts() -> &'static FontLibrary {
    static FONTS: std::sync::OnceLock<FontLibrary> = std::sync::OnceLock::new();
    FONTS.get_or_init(FontLibrary::default)
}

/// Font families the renderer can draw. Noto Sans is bundled as a variable font with a `wght`
/// axis (100 to 900), so every weight is a real face and none is synthesised. Other family
/// names fall back to it, so `set_props` rejects them instead of pretending to apply them.
pub const BUNDLED_FAMILIES: &[&str] = &["Noto Sans"];

/// Keys of a props patch that change how text looks or lays out.
pub const TEXT_STYLE_KEYS: &[&str] = &["font_family", "font_size", "font_weight", "line_height", "letter_spacing", "text_align"];

/// Applies the text-style keys in `style` (see `TEXT_STYLE_KEYS`) and an optional new string to
/// text node `id`, validating each value, and fits the node to the result: auto-width text takes
/// the measured width and height, fixed-width text keeps its width, wraps at it and takes the
/// measured height. Everything lands in `patch`, so it is one undo step.
pub fn apply_text_edit(
    graph: &SceneGraph,
    id: NodeId,
    string: Option<&str>,
    style: &serde_json::Map<String, serde_json::Value>,
    patch: &mut PropPatch,
) -> CommandResult<()> {
    let node = graph.get(id).ok_or_else(|| failed(format!("no node {}", format_id(id))))?;
    let mut props = node.text.clone().filter(|_| node.kind == NodeKind::Text).ok_or_else(|| failed("text properties are only valid for text nodes"))?;
    if let Some(s) = string {
        props.string = s.to_string();
    }
    for (k, v) in style {
        let num = || v.as_f64().filter(|n| n.is_finite()).ok_or_else(|| failed(format!("`{k}` must be a finite number")));
        match k.as_str() {
            "font_family" => {
                let f = v.as_str().ok_or_else(|| failed("`font_family` must be a string"))?;
                if !BUNDLED_FAMILIES.contains(&f) {
                    return Err(failed(format!("font family `{f}` is not available; available: {}", BUNDLED_FAMILIES.join(", "))));
                }
                props.family = f.to_string();
            }
            "font_size" => {
                let n = num()?;
                if !(n > 0.0 && n <= 1000.0) {
                    return Err(failed("`font_size` must be greater than 0 and at most 1000"));
                }
                props.size = n;
            }
            "font_weight" => {
                let n = num()?;
                if n.fract() != 0.0 || !(100.0..=900.0).contains(&n) || (n as u32) % 100 != 0 {
                    return Err(failed("`font_weight` must be 100, 200, ... or 900"));
                }
                props.weight = n as u16;
            }
            "line_height" => {
                let n = num()?;
                if n <= 0.0 {
                    return Err(failed("`line_height` must be greater than 0"));
                }
                props.line_height = n;
            }
            "letter_spacing" => props.letter_spacing = num()?,
            "text_align" => {
                props.align = match v.as_str() {
                    Some("left") => TextAlign::Left,
                    Some("center") => TextAlign::Center,
                    Some("right") => TextAlign::Right,
                    _ => return Err(failed("`text_align` must be `left`, `center` or `right`")),
                }
            }
            other => return Err(failed(format!("unsupported text property `{other}`"))),
        }
    }
    let wrap_w = patch.w.unwrap_or(node.w);
    let (mw, mh) = fonts().measure(&props, (!props.auto_width).then_some(wrap_w));
    if mh > 0.0 {
        patch.h = Some(mh);
        if props.auto_width {
            patch.w = Some(mw.max(1.0));
        }
    }
    patch.text = Some(Some(props));
    Ok(())
}

/// Sets the string of text node `id` in `patch` and fits the node to the new content.
pub fn apply_text_string(graph: &SceneGraph, id: NodeId, string: &str, patch: &mut PropPatch) -> CommandResult<()> {
    apply_text_edit(graph, id, Some(string), &serde_json::Map::new(), patch)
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
    /// Moves the selection. With duplicate (Alt held), the selection is first copied and the
    /// copies are moved; the copy and the move form one history entry. The copies stay even if
    /// the gesture ends without movement, and they are created unlocked.
    Move {
        #[serde(default)]
        duplicate: bool,
    },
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

/// Applies `op` inside the open history gesture and queues it for autosave.
fn apply_in_gesture(session: &mut Session, op: Op) -> CommandResult<()> {
    let inverse = session.graph.apply(op.clone()).map_err(|e| failed(format!("{e:?}")))?;
    session.history.commit(op, inverse);
    session.persist_gesture_step();
    Ok(())
}

/// Opens the history gesture and copies `ids` into it, unlocking the top-level copies so they
/// can be moved. Returns the copies. Fails without changing anything if an ancestor of a
/// selected node is locked (its copy could not be moved).
fn duplicate_in_gesture(session: &mut Session, ids: &[NodeId]) -> CommandResult<Vec<NodeId>> {
    for &id in ids {
        if let Some(p) = session.graph.parent(id) {
            if is_locked(&session.graph, p) {
                return Err(failed("gesture rejected: node is inside a locked parent"));
            }
        }
    }
    session.begin_gesture();
    let (ops, copies) = stratum_core::scene::duplicate_ops(&session.graph, ids, (0.0, 0.0), new_node_id);
    if ops.is_empty() {
        session.end_gesture();
        return Err(failed("nothing to duplicate"));
    }
    apply_in_gesture(session, Op::Batch(ops))?;
    for &c in &copies {
        if session.graph.get(c).is_some_and(|d| d.locked) {
            apply_in_gesture(session, Op::SetProps { id: c, props: PropPatch { locked: Some(false), ..Default::default() } })?;
        }
    }
    Ok(copies)
}

/// Starts a gesture over `selection`. Locked nodes are rejected without changing anything.
pub fn begin_gesture(
    session: &mut Session,
    selection: &[NodeIdString],
    start: GestureStart,
) -> CommandResult<ActiveGesture> {
    match start {
        GestureStart::Move { duplicate } => {
            let mut ids = selection.iter().map(|s| parse_id(s)).collect::<CommandResult<Vec<_>>>()?;
            if duplicate {
                ids = duplicate_in_gesture(session, &ids)?;
            }
            let g = MoveGesture::begin(&session.graph, &mut session.history, &ids).map_err(gesture_err)?;
            let ids = if duplicate { ids.into_iter().map(format_id).collect() } else { selection.to_vec() };
            Ok(ActiveGesture::Move(g, ids))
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
        let g = begin_gesture(&mut s, &[id.clone()], GestureStart::Move { duplicate: false }).unwrap();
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
    fn alt_move_gesture_moves_unlocked_copies_in_one_undo_entry() {
        let (mut s, dir) = session();
        let r = create(&mut s, NodeKind::Rectangle, (10.0, 10.0, 50.0, 50.0));
        s.apply(Op::SetProps { id: r, props: PropPatch { locked: Some(true), ..Default::default() } }).unwrap();
        let before = s.graph.clone();
        let entries = s.history.undo_entries().len();

        let g = begin_gesture(&mut s, &[format_id(r)], GestureStart::Move { duplicate: true }).unwrap();
        let copy_ids = match &g {
            ActiveGesture::Move(_, ids) => ids.clone(),
            _ => unreachable!(),
        };
        assert_eq!(copy_ids.len(), 1);
        let copy = parse_id(&copy_ids[0]).unwrap();
        assert_ne!(copy, r);
        let u = GestureUpdate { dx: 30.0, dy: 5.0, x: 0.0, y: 0.0, zoom: 1.0, disable_snap: true, constrain: false };
        update_gesture(&mut s, &g, u).unwrap();
        end_gesture(&mut s);

        assert_eq!(s.history.undo_entries().len(), entries + 1);
        let (o, c) = (s.graph.get(r).unwrap(), s.graph.get(copy).unwrap());
        assert_eq!((o.x, o.y, o.locked), (10.0, 10.0, true));
        assert_eq!((c.x, c.y, c.locked), (40.0, 15.0, false));
        let after = s.graph.clone();
        assert!(s.undo());
        assert_eq!(s.graph, before);
        assert!(s.redo());
        assert_eq!(s.graph, after);
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn move_snaps_and_reports_guides_and_locked_is_rejected() {
        let (mut s, dir) = session();
        let a = create(&mut s, NodeKind::Rectangle, (0.0, 0.0, 100.0, 100.0));
        let b = create(&mut s, NodeKind::Rectangle, (300.0, 300.0, 50.0, 50.0));
        let g = begin_gesture(&mut s, &[format_id(b)], GestureStart::Move { duplicate: false }).unwrap();
        let u = GestureUpdate { dx: -197.0, dy: -150.0, x: 0.0, y: 0.0, zoom: 1.0, disable_snap: false, constrain: false };
        let fb = update_gesture(&mut s, &g, u).unwrap();
        assert!(fb.guides.iter().any(|g| g.vertical && g.position == 100.0));
        assert_eq!(s.graph.get(b).unwrap().x, 100.0);
        end_gesture(&mut s);
        s.apply(Op::SetProps { id: a, props: stratum_core::scene::PropPatch { locked: Some(true), ..Default::default() } })
            .unwrap();
        assert!(begin_gesture(&mut s, &[format_id(a)], GestureStart::Move { duplicate: false }).is_err());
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

    #[test]
    fn create_vector_uses_tight_bounds_defaults_and_is_one_undo() {
        let (mut s, dir) = session();
        let frame = create(&mut s, NodeKind::Frame, (100.0, 100.0, 200.0, 200.0));
        let before = s.graph.clone();
        // Cubic from (110, 110) to (130, 110) bulging down to y = 185 (control points at 210).
        let segs = [
            PathSegment::MoveTo { x: 110.0, y: 110.0 },
            PathSegment::CubicTo { x1: 110.0, y1: 210.0, x2: 130.0, y2: 210.0, x: 130.0, y: 110.0 },
        ];
        let (op, id) = build_create_vector(&s.graph, &segs, false, None, None, None).unwrap();
        s.apply(op).unwrap();
        let n = s.graph.get(id).unwrap();
        assert_eq!(s.graph.parent(id), Some(frame), "goes into the frame under the start point");
        assert_eq!((n.x, n.y, n.w), (10.0, 10.0, 20.0));
        assert!((n.h - 75.0).abs() < 1e-6, "tight bounds, not control points: {}", n.h);
        assert!(n.fills.is_empty() && n.strokes.len() == 1 && n.strokes[0].width == 2.0, "open path: black 2px, no fill");
        assert_eq!(n.path.as_ref().unwrap().cmds[0], PathCmd::MoveTo((0.0, 0.0)));
        assert!(s.undo());
        assert_eq!(s.graph, before);

        // Closed paths get a grey fill and a trailing Close; bad input is rejected.
        let tri = [
            PathSegment::MoveTo { x: 500.0, y: 500.0 },
            PathSegment::LineTo { x: 540.0, y: 500.0 },
            PathSegment::LineTo { x: 520.0, y: 530.0 },
        ];
        let (op, id) = build_create_vector(&s.graph, &tri, true, None, None, None).unwrap();
        s.apply(op).unwrap();
        let n = s.graph.get(id).unwrap();
        assert_eq!((s.graph.parent(id), n.fills.len()), (Some(s.graph.root()), 1));
        assert_eq!(n.path.as_ref().unwrap().cmds.last(), Some(&PathCmd::Close));
        assert!(build_create_vector(&s.graph, &tri[..1], false, None, None, None).is_err());
        let nan = [PathSegment::MoveTo { x: f64::NAN, y: 0.0 }, PathSegment::LineTo { x: 1.0, y: 1.0 }];
        assert!(build_create_vector(&s.graph, &nan, false, None, None, None).is_err());
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }
}