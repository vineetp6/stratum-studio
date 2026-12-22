//! Scene graph, node data and invertible operations.

use std::collections::HashMap;

use crate::spatial::SpatialIndex;
use crate::viewport::{Point, Rect};

/// Unique node identifier, stable for the life of the node.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct NodeId(pub u128);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    Frame,
    Rectangle,
    Ellipse,
    Text,
    /// Straight segment between two corners of its bounds (see NodeData::flip).
    Line,
    /// A line with an arrowhead at its end point.
    Arrow,
    /// Regular polygon with NodeData::point_count vertices.
    Polygon,
    /// Star with NodeData::point_count points and NodeData::inner_ratio.
    Star,
    /// Free-form path (pen and pencil tools); see NodeData::path.
    Vector,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f64,
    pub g: f64,
    pub b: f64,
    pub a: f64,
}

/// Canvas (page) settings. Stored on the scene root node and meaningful only there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PageSettings {
    /// Background colour; the alpha channel is ignored (use `opacity`).
    pub color: Rgba,
    /// Background opacity, 0..=1.
    pub opacity: f64,
    /// Whether the background is shown. When hidden the renderer paints `PageSettings::default().color`.
    pub visible: bool,
    /// "Show in exports" flag. Stored and serialized only; there is no image export yet.
    pub show_in_exports: bool,
}

impl Default for PageSettings {
    /// Figma's defaults: E5E5E5 at 100%, visible, not shown in exports.
    fn default() -> Self {
        let c = 229.0 / 255.0;
        PageSettings { color: Rgba { r: c, g: c, b: c, a: 1.0 }, opacity: 1.0, visible: true, show_in_exports: false }
    }
}

/// Largest delay or transition duration, in milliseconds.
pub const MAX_PROTOTYPE_MS: u32 = 60_000;

/// What starts an interaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Trigger {
    #[default]
    OnClick,
    OnHover,
    WhilePressing,
    AfterDelay { ms: u32 },
}

/// What an interaction does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    /// Opens a frame. The target must be a frame other than the root.
    Navigate { target: NodeId },
    Back,
    /// `http`, `https` or `mailto` only.
    OpenUrl { url: String },
    /// Scrolls to any existing node.
    ScrollTo { target: NodeId },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TransitionKind {
    #[default]
    Instant,
    Dissolve,
    SlideIn { dir: Direction },
    SlideOut { dir: Direction },
    Push { dir: Direction },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Easing {
    Linear,
    EaseIn,
    #[default]
    EaseOut,
    EaseInOut,
}

/// How the player moves to the target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Transition {
    pub kind: TransitionKind,
    pub duration_ms: u32,
    pub easing: Easing,
}

impl Default for Transition {
    /// Instant, 300 ms, ease out.
    fn default() -> Self {
        Transition { kind: TransitionKind::Instant, duration_ms: 300, easing: Easing::EaseOut }
    }
}

/// A prototype interaction stored on a node (any node except the root).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Interaction {
    /// Unique among the interactions of one node.
    pub id: String,
    pub trigger: Trigger,
    pub action: Action,
    pub transition: Transition,
}

impl Action {
    /// The node this action points at, if any.
    pub fn target(&self) -> Option<NodeId> {
        match self {
            Action::Navigate { target } | Action::ScrollTo { target } => Some(*target),
            Action::Back | Action::OpenUrl { .. } => None,
        }
    }
}

/// A named prototype entry point.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Flow {
    /// Unique among the flows.
    pub id: String,
    pub name: String,
    /// The frame the flow starts at.
    pub start: NodeId,
}

/// A device preset for the prototype player.
#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub preset: String,
    pub w: f64,
    pub h: f64,
}

/// Prototype settings. Stored on the scene root node and meaningful only there.
#[derive(Debug, Clone, PartialEq)]
pub struct PrototypeSettings {
    pub flows: Vec<Flow>,
    pub device: Option<Device>,
    /// Player background; the alpha channel is ignored.
    pub background: Rgba,
}

impl Default for PrototypeSettings {
    /// No flows, no device, #1e1e1e.
    fn default() -> Self {
        let c = 30.0 / 255.0;
        PrototypeSettings { flows: Vec::new(), device: None, background: Rgba { r: c, g: c, b: c, a: 1.0 } }
    }
}

macro_rules! name_enum {
    ($t:ty { $($v:path => $s:literal),+ $(,)? }) => {
        impl $t {
            pub fn name(&self) -> &'static str {
                match self { $($v => $s),+ }
            }
            pub fn from_name(s: &str) -> Option<Self> {
                match s { $($s => Some($v)),+, _ => None }
            }
        }
    };
}

name_enum!(Direction {
    Direction::Left => "left", Direction::Right => "right", Direction::Up => "up", Direction::Down => "down",
});
name_enum!(Easing {
    Easing::Linear => "linear", Easing::EaseIn => "easeIn", Easing::EaseOut => "easeOut",
    Easing::EaseInOut => "easeInOut",
});

impl TransitionKind {
    pub fn name(&self) -> &'static str {
        match self {
            TransitionKind::Instant => "instant",
            TransitionKind::Dissolve => "dissolve",
            TransitionKind::SlideIn { .. } => "slideIn",
            TransitionKind::SlideOut { .. } => "slideOut",
            TransitionKind::Push { .. } => "push",
        }
    }

    pub fn direction(&self) -> Option<Direction> {
        match self {
            TransitionKind::SlideIn { dir } | TransitionKind::SlideOut { dir } | TransitionKind::Push { dir } => Some(*dir),
            _ => None,
        }
    }

    /// Builds a kind from its name; `dir` is required for the sliding kinds only.
    pub fn from_name(s: &str, dir: Option<Direction>) -> Option<Self> {
        Some(match (s, dir) {
            ("instant", None) => TransitionKind::Instant,
            ("dissolve", None) => TransitionKind::Dissolve,
            ("slideIn", Some(dir)) => TransitionKind::SlideIn { dir },
            ("slideOut", Some(dir)) => TransitionKind::SlideOut { dir },
            ("push", Some(dir)) => TransitionKind::Push { dir },
            _ => return None,
        })
    }
}

fn is_valid_url(url: &str) -> bool {
    if url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return false;
    }
    let lower = url.to_ascii_lowercase();
    ["http://", "https://", "mailto:"].iter().any(|p| lower.starts_with(p) && lower.len() > p.len())
}

/// Checks a node's interactions without looking at the graph: unique non-empty ids, delays and
/// durations within 0..=60000 ms, and http, https or mailto URLs.
pub fn check_interactions_shape(list: &[Interaction]) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    for (i, it) in list.iter().enumerate() {
        if it.id.is_empty() || !seen.insert(it.id.as_str()) {
            return Err(format!("interactions[{i}]: id must be non-empty and unique"));
        }
        if let Trigger::AfterDelay { ms } = it.trigger {
            if ms > MAX_PROTOTYPE_MS {
                return Err(format!("interactions[{i}]: delay must be 0 to {MAX_PROTOTYPE_MS} ms"));
            }
        }
        if it.transition.duration_ms > MAX_PROTOTYPE_MS {
            return Err(format!("interactions[{i}]: duration must be 0 to {MAX_PROTOTYPE_MS} ms"));
        }
        if let Action::OpenUrl { url } = &it.action {
            if !is_valid_url(url) {
                return Err(format!("interactions[{i}]: URL must start with http://, https:// or mailto:"));
            }
        }
    }
    Ok(())
}

/// Checks prototype settings without looking at the graph.
pub fn check_prototype_shape(p: &PrototypeSettings) -> Result<(), String> {
    let mut seen = std::collections::HashSet::new();
    for (i, f) in p.flows.iter().enumerate() {
        if f.id.is_empty() || !seen.insert(f.id.as_str()) {
            return Err(format!("flows[{i}]: id must be non-empty and unique"));
        }
    }
    if let Some(d) = &p.device {
        if !(d.w.is_finite() && d.h.is_finite() && d.w > 0.0 && d.h > 0.0) {
            return Err("device: width and height must be positive numbers".into());
        }
    }
    let c = p.background;
    if ![c.r, c.g, c.b].iter().all(|v| (0.0..=1.0).contains(v)) {
        return Err("background: channels must be between 0 and 1".into());
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub enum Paint {
    Solid(Rgba),
    /// Content hash of an image in the blob store.
    Image { hash: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Stroke {
    pub paint: Paint,
    pub width: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextProps {
    pub string: String,
    pub family: String,
    pub size: f64,
    pub weight: u16,
    pub line_height: f64,
    pub letter_spacing: f64,
    pub align: TextAlign,
    /// Auto-width: the node's size follows the text and nothing wraps. Otherwise the text
    /// wraps at the node width.
    pub auto_width: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NodeData {
    pub id: NodeId,
    pub name: String,
    pub kind: NodeKind,
    /// Parent-relative position and size.
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub visible: bool,
    pub locked: bool,
    pub opacity: f64,
    pub fills: Vec<Paint>,
    pub strokes: Vec<Stroke>,
    pub corner_radius: f64,
    pub text: Option<TextProps>,
    /// Vertex count of a polygon or number of star points; 0 for other kinds.
    pub point_count: u32,
    /// Inner radius divided by outer radius of a star.
    pub inner_ratio: f64,
    /// Line and arrow: run from the bottom-left to the top-right corner instead of
    /// top-left to bottom-right.
    pub flip: bool,
    /// Path of a vector node (always Some for NodeKind::Vector, None otherwise).
    pub path: Option<crate::vector::VectorPath>,
    /// Page settings; only the root node's value is used.
    pub page: PageSettings,
    /// Prototype interactions; never on the root.
    pub interactions: Vec<Interaction>,
    /// Prototype settings; only the root node's value is used.
    pub prototype: PrototypeSettings,
}

impl NodeData {
    /// A visible, unlocked node with no paint, at the given bounds.
    pub fn new(id: NodeId, kind: NodeKind, x: f64, y: f64, w: f64, h: f64) -> Self {
        NodeData {
            id,
            name: String::new(),
            kind,
            x,
            y,
            w,
            h,
            visible: true,
            locked: false,
            opacity: 1.0,
            fills: Vec::new(),
            strokes: Vec::new(),
            corner_radius: 0.0,
            text: None,
            point_count: crate::shape::default_point_count(kind),
            inner_ratio: crate::shape::DEFAULT_INNER_RATIO,
            flip: false,
            path: None,
            page: PageSettings::default(),
            interactions: Vec::new(),
            prototype: PrototypeSettings::default(),
        }
    }
}

/// Partial update of a node's properties. `None` leaves a field unchanged.
/// `kind` and `id` are immutable.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PropPatch {
    pub name: Option<String>,
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub w: Option<f64>,
    pub h: Option<f64>,
    pub visible: Option<bool>,
    pub locked: Option<bool>,
    pub opacity: Option<f64>,
    pub fills: Option<Vec<Paint>>,
    pub strokes: Option<Vec<Stroke>>,
    pub corner_radius: Option<f64>,
    /// `Some(None)` clears the text properties.
    pub text: Option<Option<TextProps>>,
    pub point_count: Option<u32>,
    pub inner_ratio: Option<f64>,
    /// Replaces the path of a vector node.
    pub path: Option<crate::vector::VectorPath>,
    /// Root node only.
    pub page: Option<PageSettings>,
    /// Replaces the node's interactions. Not allowed on the root.
    pub interactions: Option<Vec<Interaction>>,
    /// Root node only.
    pub prototype: Option<PrototypeSettings>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    Create { node: NodeData, parent: NodeId, index: usize },
    Delete { id: NodeId },
    SetProps { id: NodeId, props: PropPatch },
    Move { id: NodeId, dx: f64, dy: f64 },
    /// Moves a node under `new_parent` at `index` (position among the new parent's
    /// children once the node has been removed from its old position), keeping its
    /// world position.
    Reparent { id: NodeId, new_parent: NodeId, index: usize },
    /// Moves a node to `index` among its siblings (index after removal from its old slot).
    Reorder { id: NodeId, index: usize },
    Batch(Vec<Op>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpError {
    DuplicateId(NodeId),
    NotFound(NodeId),
    /// Target parent is neither a frame nor the root.
    NotAContainer(NodeId),
    IndexOutOfRange { index: usize, len: usize },
    CannotDeleteRoot,
    /// Text properties set on a non-text node, or a text node left without them.
    InvalidProps(NodeId),
    /// The operation would make a node its own ancestor.
    WouldCreateCycle,
    /// The root cannot be reparented or reordered.
    CannotMoveRoot,
}

/// World-space slack around a vector node's curve for picking and for its index bounds: half the
/// widest stroke, at least LINE_HIT_PAD (the same tolerance lines get).
fn vector_hit_slack(d: &NodeData) -> f64 {
    let w = d.strokes.iter().map(|s| s.width).filter(|w| w.is_finite()).fold(0.0, f64::max);
    (w / 2.0).max(crate::shape::LINE_HIT_PAD)
}

/// A vector node must carry a valid path and no other kind may carry one.
fn path_is_valid(kind: NodeKind, path: Option<&crate::vector::VectorPath>) -> bool {
    match (kind == NodeKind::Vector, path) {
        (true, Some(p)) => p.validate().is_ok(),
        (false, None) => true,
        _ => false,
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Entry {
    data: NodeData,
    parent: Option<NodeId>,
    children: Vec<NodeId>,
}

/// The node tree. The root is a container node that can never be deleted.
#[derive(Debug, Clone, PartialEq)]
pub struct SceneGraph {
    nodes: HashMap<NodeId, Entry>,
    root: NodeId,
    /// World bounds of every non-root node. Only mutated inside `apply`.
    index: SpatialIndex,
}

impl SceneGraph {
    pub fn new(root: NodeId) -> Self {
        let data = NodeData::new(root, NodeKind::Frame, 0.0, 0.0, 0.0, 0.0);
        let mut nodes = HashMap::new();
        nodes.insert(root, Entry { data, parent: None, children: Vec::new() });
        SceneGraph { nodes, root, index: SpatialIndex::new() }
    }

    /// Read-only view of the spatial index, always consistent with the graph.
    pub fn spatial_index(&self) -> &SpatialIndex {
        &self.index
    }

    /// Recomputes index entries for `id` and all its descendants from current node data.
    fn reindex_subtree(&mut self, id: NodeId) {
        let (ox, oy) = match self.nodes[&id].parent {
            Some(p) => self.world_origin(p).expect("parent exists"),
            None => (0.0, 0.0),
        };
        let mut updates = Vec::new();
        let mut stack = vec![(id, ox, oy)];
        while let Some((nid, px, py)) = stack.pop() {
            let e = &self.nodes[&nid];
            let (x, y) = (px + e.data.x, py + e.data.y);
            if nid != self.root {
                // Lines and arrows get slack so a zero-width or zero-height one is still pickable.
                let pad = match e.data.kind {
                    NodeKind::Line | NodeKind::Arrow => crate::shape::LINE_HIT_PAD,
                    NodeKind::Vector => vector_hit_slack(&e.data),
                    _ => 0.0,
                };
                updates.push((nid, Rect::new(x - pad, y - pad, e.data.w + 2.0 * pad, e.data.h + 2.0 * pad)));
            }
            for c in &e.children {
                stack.push((*c, x, y));
            }
        }
        for (nid, r) in updates {
            self.index.upsert(nid, r);
        }
    }

    pub fn root(&self) -> NodeId {
        self.root
    }

    /// Page settings stored on the root node.
    pub fn page_settings(&self) -> PageSettings {
        self.nodes[&self.root].data.page
    }

    /// Prototype settings stored on the root node.
    pub fn prototype_settings(&self) -> &PrototypeSettings {
        &self.nodes[&self.root].data.prototype
    }

    fn is_frame_target(&self, id: NodeId) -> bool {
        id != self.root && self.get(id).is_some_and(|d| d.kind == NodeKind::Frame)
    }

    /// Checks `list` against this graph: shape rules, Navigate targets must be frames (not the
    /// root) and ScrollTo targets must exist.
    pub fn check_interactions(&self, list: &[Interaction]) -> Result<(), String> {
        check_interactions_shape(list)?;
        for (i, it) in list.iter().enumerate() {
            match &it.action {
                Action::Navigate { target } if !self.is_frame_target(*target) => {
                    return Err(format!("interactions[{i}]: navigate target must be an existing frame"));
                }
                Action::ScrollTo { target } if *target == self.root || !self.contains(*target) => {
                    return Err(format!("interactions[{i}]: scroll target must be an existing node"));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Checks `p` against this graph: shape rules and every flow must start at an existing frame.
    pub fn check_prototype_settings(&self, p: &PrototypeSettings) -> Result<(), String> {
        check_prototype_shape(p)?;
        for (i, f) in p.flows.iter().enumerate() {
            if !self.is_frame_target(f.start) {
                return Err(format!("flows[{i}]: start must be an existing frame"));
            }
        }
        Ok(())
    }

    /// Validates every node's interactions and the root's prototype settings.
    /// Returns the offending node and the reason.
    pub fn check_prototype(&self) -> Result<(), (NodeId, String)> {
        let mut stack = vec![self.root];
        while let Some(id) = stack.pop() {
            let e = &self.nodes[&id];
            if id == self.root {
                if !e.data.interactions.is_empty() {
                    return Err((id, "the root cannot have interactions".into()));
                }
                self.check_prototype_settings(&e.data.prototype).map_err(|m| (id, m))?;
            } else {
                self.check_interactions(&e.data.interactions).map_err(|m| (id, m))?;
            }
            stack.extend_from_slice(&e.children);
        }
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        false
    }

    pub fn contains(&self, id: NodeId) -> bool {
        self.nodes.contains_key(&id)
    }

    pub fn get(&self, id: NodeId) -> Option<&NodeData> {
        self.nodes.get(&id).map(|e| &e.data)
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.nodes.get(&id).and_then(|e| e.parent)
    }

    pub fn children(&self, id: NodeId) -> &[NodeId] {
        self.nodes.get(&id).map_or(&[], |e| &e.children)
    }

    /// True if the node can be picked on the canvas. Visibility and lock are inherited:
    /// a node is pickable only if neither it nor any ancestor (other than the root, which
    /// is never hidden or locked by the user) is hidden or locked. A hidden or locked
    /// frame therefore hides or locks its whole subtree (Requirements 5.1, 8.6, 8.7).
    fn is_pickable(&self, id: NodeId) -> bool {
        let mut cur = self.nodes.get(&id);
        while let Some(e) = cur {
            if !e.data.visible || e.data.locked {
                return false;
            }
            cur = e.parent.and_then(|p| self.nodes.get(&p));
        }
        true
    }

    /// Paint-order key: child indices from the root down. Comparing keys
    /// lexicographically gives depth-first paint order (a parent paints before its
    /// children, earlier siblings before later ones), so a greater key is drawn on top.
    fn paint_key(&self, id: NodeId) -> Vec<usize> {
        let mut key = Vec::new();
        let mut cur = id;
        while let Some(p) = self.nodes[&cur].parent {
            key.push(self.nodes[&p].children.iter().position(|c| *c == cur).expect("child listed"));
            cur = p;
        }
        key.reverse();
        key
    }

    /// Shape-accurate hit test for lines, arrows, polygons and stars; other kinds match
    /// their whole bounds.
    fn hits_shape(&self, id: NodeId, p: Point) -> bool {
        let Some(e) = self.nodes.get(&id) else { return false };
        let d = &e.data;
        let Some((x, y)) = self.world_origin(id) else { return false };
        let pt = (p.x, p.y);
        match d.kind {
            NodeKind::Line | NodeKind::Arrow => {
                let (a, b) = crate::shape::line_endpoints(x, y, d.w, d.h, d.flip);
                let slack = (d.strokes.iter().map(|s| s.width).fold(0.0, f64::max) / 2.0).max(crate::shape::LINE_HIT_PAD);
                crate::shape::distance_to_segment(pt, a, b) <= slack
            }
            NodeKind::Polygon | NodeKind::Star => {
                let v = crate::shape::node_vertices(d, x, y);
                crate::shape::point_in_polygon(pt, &v)
                    || v.iter().zip(v.iter().cycle().skip(1)).any(|(a, b)| crate::shape::distance_to_segment(pt, *a, *b) <= 1e-9)
            }
            NodeKind::Vector => match &d.path {
                Some(path) => path.hit(x, y, d.w, d.h, pt, !d.fills.is_empty() && path.has_closed_subpath(), vector_hit_slack(d)),
                None => true,
            },
            _ => true,
        }
    }

    /// Topmost pickable node whose world bounds contain `p` (edges inclusive), or `None`.
    /// "Topmost" is the last node in depth-first paint order. Hidden or locked nodes, and
    /// all descendants of a hidden or locked node, are skipped, so a click falls through
    /// to whatever is painted beneath them.
    pub fn hit_test(&self, p: Point) -> Option<NodeId> {
        self.index
            .query_point(p)
            .into_iter()
            .filter(|id| self.is_pickable(*id) && self.hits_shape(*id, p))
            .map(|id| (self.paint_key(id), id))
            .max_by(|a, b| a.0.cmp(&b.0))
            .map(|(_, id)| id)
    }

    /// Pickable nodes whose world bounds intersect `r` (edges touching counts), in paint
    /// order from bottom to top. Used for marquee selection; hidden and locked nodes
    /// (including those under a hidden or locked ancestor) are excluded. For culling
    /// regardless of lock state, use `spatial_index().query_rect`.
    pub fn query_rect(&self, r: Rect) -> Vec<NodeId> {
        let mut hits: Vec<(Vec<usize>, NodeId)> = self
            .index
            .query_rect(r)
            .into_iter()
            .filter(|id| self.is_pickable(*id))
            .map(|id| (self.paint_key(id), id))
            .collect();
        hits.sort_by(|a, b| a.0.cmp(&b.0));
        hits.into_iter().map(|(_, id)| id).collect()
    }

    /// Applies `op` atomically and returns its inverse. On error the graph is unchanged.
    pub fn apply(&mut self, op: Op) -> Result<Op, OpError> {
        match op {
            Op::Create { node, parent, index } => self.create(node, parent, index),
            Op::Delete { id } => self.delete(id),
            Op::SetProps { id, props } => self.set_props(id, props),
            Op::Move { id, dx, dy } => {
                let e = self.nodes.get(&id).ok_or(OpError::NotFound(id))?;
                let (ox, oy) = (e.data.x, e.data.y);
                self.set_props(id, PropPatch { x: Some(ox + dx), y: Some(oy + dy), ..Default::default() })?;
                // Restoring the exact old values avoids floating point drift on undo.
                Ok(Op::SetProps { id, props: PropPatch { x: Some(ox), y: Some(oy), ..Default::default() } })
            }
            Op::Reparent { id, new_parent, index } => self.reparent(id, new_parent, index),
            Op::Reorder { id, index } => self.reorder(id, index),
            Op::Batch(ops) => {
                let mut inverses: Vec<Op> = Vec::with_capacity(ops.len());
                for op in ops {
                    match self.apply(op) {
                        Ok(inv) => inverses.push(inv),
                        Err(e) => {
                            for inv in inverses.into_iter().rev() {
                                self.apply(inv).expect("inverse of an applied op must apply");
                            }
                            return Err(e);
                        }
                    }
                }
                inverses.reverse();
                Ok(Op::Batch(inverses))
            }
        }
    }

    /// Absolute (canvas) position of a node's origin: the sum of its own and all
    /// ancestors' parent-relative offsets.
    pub fn world_origin(&self, id: NodeId) -> Option<(f64, f64)> {
        let mut cur = self.nodes.get(&id)?;
        let (mut x, mut y) = (cur.data.x, cur.data.y);
        while let Some(p) = cur.parent {
            cur = &self.nodes[&p];
            x += cur.data.x;
            y += cur.data.y;
        }
        Some((x, y))
    }

    /// Absolute bounds `(x, y, w, h)` of a node on the canvas.
    pub fn world_bounds(&self, id: NodeId) -> Option<(f64, f64, f64, f64)> {
        let (x, y) = self.world_origin(id)?;
        let d = &self.nodes[&id].data;
        Some((x, y, d.w, d.h))
    }

    fn reparent(&mut self, id: NodeId, new_parent: NodeId, index: usize) -> Result<Op, OpError> {
        if id == self.root {
            return Err(OpError::CannotMoveRoot);
        }
        let entry = self.nodes.get(&id).ok_or(OpError::NotFound(id))?;
        let np = self.nodes.get(&new_parent).ok_or(OpError::NotFound(new_parent))?;
        if np.data.kind != NodeKind::Frame {
            return Err(OpError::NotAContainer(new_parent));
        }
        // Reject if `new_parent` is `id` or one of its descendants.
        let mut cur = Some(new_parent);
        while let Some(c) = cur {
            if c == id {
                return Err(OpError::WouldCreateCycle);
            }
            cur = self.nodes[&c].parent;
        }
        let old_parent = entry.parent.expect("non-root has a parent");
        let old_index = self.nodes[&old_parent].children.iter().position(|c| *c == id).expect("child listed");
        let len_after = np.children.len() - usize::from(old_parent == new_parent);
        if index > len_after {
            return Err(OpError::IndexOutOfRange { index, len: len_after });
        }
        let (old_x, old_y) = (entry.data.x, entry.data.y);
        let (wx, wy) = self.world_origin(id).expect("exists");
        let (px, py) = self.world_origin(new_parent).expect("exists");

        self.nodes.get_mut(&old_parent).expect("exists").children.remove(old_index);
        self.nodes.get_mut(&new_parent).expect("exists").children.insert(index, id);
        let e = self.nodes.get_mut(&id).expect("exists");
        e.parent = Some(new_parent);
        if old_parent != new_parent {
            e.data.x = wx - px;
            e.data.y = wy - py;
        }
        self.reindex_subtree(id);
        // Restoring the exact old local position avoids floating point drift on undo.
        Ok(Op::Batch(vec![
            Op::Reparent { id, new_parent: old_parent, index: old_index },
            Op::SetProps { id, props: PropPatch { x: Some(old_x), y: Some(old_y), ..Default::default() } },
        ]))
    }

    fn reorder(&mut self, id: NodeId, index: usize) -> Result<Op, OpError> {
        if id == self.root {
            return Err(OpError::CannotMoveRoot);
        }
        let parent = self.nodes.get(&id).ok_or(OpError::NotFound(id))?.parent.expect("non-root has a parent");
        let siblings = &mut self.nodes.get_mut(&parent).expect("exists").children;
        if index >= siblings.len() {
            return Err(OpError::IndexOutOfRange { index, len: siblings.len() });
        }
        let old_index = siblings.iter().position(|c| *c == id).expect("child listed");
        siblings.remove(old_index);
        siblings.insert(index, id);
        Ok(Op::Reorder { id, index: old_index })
    }

    fn create(&mut self, node: NodeData, parent: NodeId, index: usize) -> Result<Op, OpError> {
        if self.nodes.contains_key(&node.id) {
            return Err(OpError::DuplicateId(node.id));
        }
        let p = self.nodes.get(&parent).ok_or(OpError::NotFound(parent))?;
        if p.data.kind != NodeKind::Frame {
            return Err(OpError::NotAContainer(parent));
        }
        if index > p.children.len() {
            return Err(OpError::IndexOutOfRange { index, len: p.children.len() });
        }
        if node.text.is_some() != (node.kind == NodeKind::Text)
            || !path_is_valid(node.kind, node.path.as_ref())
            || check_interactions_shape(&node.interactions).is_err()
            || node.prototype != PrototypeSettings::default()
        {
            return Err(OpError::InvalidProps(node.id));
        }
        let id = node.id;
        self.nodes.insert(id, Entry { data: node, parent: Some(parent), children: Vec::new() });
        self.nodes.get_mut(&parent).expect("checked").children.insert(index, id);
        self.reindex_subtree(id);
        Ok(Op::Delete { id })
    }

    fn delete(&mut self, id: NodeId) -> Result<Op, OpError> {
        if id == self.root {
            return Err(OpError::CannotDeleteRoot);
        }
        let entry = self.nodes.get(&id).ok_or(OpError::NotFound(id))?;
        let parent = entry.parent.expect("non-root has a parent");
        let index = self.nodes[&parent].children.iter().position(|c| *c == id).expect("child listed");

        // Preorder snapshot: parents are recreated before their children.
        let mut inverse = Vec::new();
        let mut stack = vec![(id, parent, index)];
        while let Some((nid, pid, idx)) = stack.pop() {
            let e = &self.nodes[&nid];
            inverse.push(Op::Create { node: e.data.clone(), parent: pid, index: idx });
            for (i, c) in e.children.iter().enumerate().rev() {
                stack.push((*c, nid, i));
            }
        }

        let mut doomed = vec![id];
        let mut i = 0;
        while i < doomed.len() {
            doomed.extend_from_slice(&self.nodes[&doomed[i]].children);
            i += 1;
        }
        for d in doomed {
            self.nodes.remove(&d);
            self.index.remove(d);
        }
        self.nodes.get_mut(&parent).expect("parent exists").children.retain(|c| *c != id);
        Ok(Op::Batch(inverse))
    }

    fn set_props(&mut self, id: NodeId, p: PropPatch) -> Result<Op, OpError> {
        if !self.nodes.contains_key(&id) {
            return Err(OpError::NotFound(id));
        }
        if (p.page.is_some() || p.prototype.is_some()) && id != self.root {
            return Err(OpError::InvalidProps(id));
        }
        if let Some(list) = &p.interactions {
            if id == self.root || check_interactions_shape(list).is_err() {
                return Err(OpError::InvalidProps(id));
            }
        }
        if p.prototype.as_ref().is_some_and(|v| check_prototype_shape(v).is_err()) {
            return Err(OpError::InvalidProps(id));
        }
        let e = self.nodes.get_mut(&id).ok_or(OpError::NotFound(id))?;
        if let Some(t) = &p.text {
            if t.is_some() != (e.data.kind == NodeKind::Text) {
                return Err(OpError::InvalidProps(id));
            }
        }
        if let Some(v) = &p.path {
            if !path_is_valid(e.data.kind, Some(v)) || e.data.kind != NodeKind::Vector {
                return Err(OpError::InvalidProps(id));
            }
        }
        let d = &mut e.data;
        let mut inv = PropPatch::default();
        if let Some(v) = p.name { inv.name = Some(std::mem::replace(&mut d.name, v)); }
        if let Some(v) = p.x { inv.x = Some(std::mem::replace(&mut d.x, v)); }
        if let Some(v) = p.y { inv.y = Some(std::mem::replace(&mut d.y, v)); }
        if let Some(v) = p.w { inv.w = Some(std::mem::replace(&mut d.w, v)); }
        if let Some(v) = p.h { inv.h = Some(std::mem::replace(&mut d.h, v)); }
        if let Some(v) = p.visible { inv.visible = Some(std::mem::replace(&mut d.visible, v)); }
        if let Some(v) = p.locked { inv.locked = Some(std::mem::replace(&mut d.locked, v)); }
        if let Some(v) = p.opacity { inv.opacity = Some(std::mem::replace(&mut d.opacity, v)); }
        if let Some(v) = p.fills { inv.fills = Some(std::mem::replace(&mut d.fills, v)); }
        if let Some(v) = p.strokes { inv.strokes = Some(std::mem::replace(&mut d.strokes, v)); }
        if let Some(v) = p.corner_radius { inv.corner_radius = Some(std::mem::replace(&mut d.corner_radius, v)); }
        if let Some(v) = p.text { inv.text = Some(std::mem::replace(&mut d.text, v)); }
        if let Some(v) = p.point_count { inv.point_count = Some(std::mem::replace(&mut d.point_count, v)); }
        if let Some(v) = p.inner_ratio { inv.inner_ratio = Some(std::mem::replace(&mut d.inner_ratio, v)); }
        if let Some(v) = p.path { inv.path = d.path.replace(v); }
        if let Some(v) = p.page { inv.page = Some(std::mem::replace(&mut d.page, v)); }
        if let Some(v) = p.interactions { inv.interactions = Some(std::mem::replace(&mut d.interactions, v)); }
        if let Some(v) = p.prototype { inv.prototype = Some(std::mem::replace(&mut d.prototype, v)); }
        // A position change moves all descendants; a size change affects only this node.
        if inv.x.is_some() || inv.y.is_some() || inv.w.is_some() || inv.h.is_some() || (inv.strokes.is_some() && d.kind == NodeKind::Vector) {
            self.reindex_subtree(id);
        }
        Ok(Op::SetProps { id, props: inv })
    }
}

/// A batch that deletes `ids` with their subtrees and removes everything in the prototype that
/// points at them: interactions targeting a deleted node and flows starting at one. The cleanup
/// ops come first, so undoing the batch recreates the nodes and then restores the references.
///
/// The root, unknown ids and ids with a listed ancestor are skipped. The batch is empty when
/// nothing is left to delete.
pub fn delete_with_cleanup(graph: &SceneGraph, ids: &[NodeId]) -> Op {
    let ids: Vec<NodeId> = ids.iter().copied().filter(|&i| i != graph.root()).collect();
    let mut keep: Vec<NodeId> = Vec::new();
    for &id in &ids {
        if id == graph.root() || !graph.contains(id) || keep.contains(&id) {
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
    if keep.is_empty() {
        return Op::Batch(Vec::new());
    }

    let mut doomed: std::collections::HashSet<NodeId> = std::collections::HashSet::new();
    let mut stack = keep.clone();
    while let Some(id) = stack.pop() {
        doomed.insert(id);
        stack.extend_from_slice(graph.children(id));
    }

    let mut ops = Vec::new();
    let mut stack = vec![graph.root()];
    while let Some(id) = stack.pop() {
        if doomed.contains(&id) {
            continue;
        }
        stack.extend_from_slice(graph.children(id));
        let d = graph.get(id).expect("listed node exists");
        if id == graph.root() {
            if d.prototype.flows.iter().any(|f| doomed.contains(&f.start)) {
                let mut p = d.prototype.clone();
                p.flows.retain(|f| !doomed.contains(&f.start));
                ops.push(Op::SetProps { id, props: PropPatch { prototype: Some(p), ..Default::default() } });
            }
        } else if d.interactions.iter().any(|i| i.action.target().is_some_and(|t| doomed.contains(&t))) {
            let mut list = d.interactions.clone();
            list.retain(|i| !i.action.target().is_some_and(|t| doomed.contains(&t)));
            ops.push(Op::SetProps { id, props: PropPatch { interactions: Some(list), ..Default::default() } });
        }
    }
    ops.extend(keep.into_iter().map(|id| Op::Delete { id }));
    Op::Batch(ops)
}

/// Builds the ops that deep-copy `ids` (with their subtrees) under fresh ids from `new_id`.
///
/// The selection is normalised: unknown ids, the root and ids with a selected ancestor are
/// dropped. Each copy lands directly above its original (sibling index + 1) under the same
/// parent; siblings keep their relative order. Top-level copies are shifted by `offset`;
/// descendants keep their parent-relative position. Names, flags and blob references are
/// copied as they are. Returns the ops (parents before children) and the new top-level ids
/// in draw order of the originals.
pub fn duplicate_ops(
    graph: &SceneGraph,
    ids: &[NodeId],
    offset: (f64, f64),
    mut new_id: impl FnMut() -> NodeId,
) -> (Vec<Op>, Vec<NodeId>) {
    let selected: std::collections::HashSet<NodeId> =
        ids.iter().copied().filter(|i| *i != graph.root() && graph.contains(*i)).collect();
    let mut tops: Vec<(Vec<usize>, NodeId)> = selected
        .iter()
        .copied()
        .filter(|id| {
            let mut cur = graph.parent(*id);
            while let Some(p) = cur {
                if selected.contains(&p) {
                    return false;
                }
                cur = graph.parent(p);
            }
            true
        })
        .map(|id| (graph.paint_key(id), id))
        .collect();
    tops.sort();

    let mut ops = Vec::new();
    let mut new_tops = Vec::new();
    // Original id -> copy id, to point copied interactions at the copies.
    let mut remap: HashMap<NodeId, NodeId> = HashMap::new();
    // Copies already inserted under each parent; each shifts later siblings up by one.
    let mut inserted: HashMap<NodeId, usize> = HashMap::new();
    for (key, id) in tops {
        let parent = graph.parent(id).expect("non-root has a parent");
        let shift = inserted.entry(parent).or_insert(0);
        let index = key.last().copied().unwrap_or(0) + 1 + *shift;
        *shift += 1;

        let mut stack = vec![(id, parent, index, true)];
        while let Some((src, new_parent, idx, top)) = stack.pop() {
            let mut data = graph.get(src).expect("exists").clone();
            data.id = new_id();
            if top {
                data.x += offset.0;
                data.y += offset.1;
                new_tops.push(data.id);
            }
            let copy_id = data.id;
            remap.insert(src, copy_id);
            ops.push(Op::Create { node: data, parent: new_parent, index: idx });
            for (i, c) in graph.children(src).iter().enumerate().rev() {
                stack.push((*c, copy_id, i, false));
            }
        }
    }
    // Targets inside the copied subtrees move to the copies; all others stay as they are.
    for op in &mut ops {
        if let Op::Create { node, .. } = op {
            for it in &mut node.interactions {
                if let Action::Navigate { target } | Action::ScrollTo { target } = &mut it.action {
                    if let Some(n) = remap.get(target) {
                        *target = *n;
                    }
                }
            }
        }
    }
    (ops, new_tops)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(i: u128, kind: NodeKind) -> NodeData {
        let mut d = NodeData::new(NodeId(i), kind, 1.5, 2.5, 10.0, 10.0);
        if kind == NodeKind::Text {
            d.text = Some(TextProps {
                string: "hi".into(),
                family: "Inter".into(),
                size: 12.0,
                weight: 400,
                line_height: 1.2,
                letter_spacing: 0.0,
                align: TextAlign::Left,
                auto_width: false,
            });
        }
        d
    }

    fn create(g: &mut SceneGraph, i: u128, kind: NodeKind, parent: u128, index: usize) -> Result<Op, OpError> {
        g.apply(Op::Create { node: n(i, kind), parent: NodeId(parent), index })
    }

    #[test]
    fn create_inverse_restores_graph() {
        let mut g = SceneGraph::new(NodeId(0));
        let before = g.clone();
        let inv = create(&mut g, 1, NodeKind::Frame, 0, 0).unwrap();
        assert_eq!(g.children(NodeId(0)), &[NodeId(1)]);
        g.apply(inv).unwrap();
        assert_eq!(g, before);
    }

    #[test]
    fn rejects_duplicate_ids_and_non_container_parents() {
        let mut g = SceneGraph::new(NodeId(0));
        create(&mut g, 1, NodeKind::Rectangle, 0, 0).unwrap();
        let before = g.clone();
        assert_eq!(create(&mut g, 1, NodeKind::Frame, 0, 0), Err(OpError::DuplicateId(NodeId(1))));
        assert_eq!(create(&mut g, 0, NodeKind::Frame, 0, 0), Err(OpError::DuplicateId(NodeId(0))));
        assert_eq!(create(&mut g, 2, NodeKind::Text, 1, 0), Err(OpError::NotAContainer(NodeId(1))));
        assert_eq!(create(&mut g, 2, NodeKind::Text, 9, 0), Err(OpError::NotFound(NodeId(9))));
        assert!(matches!(create(&mut g, 2, NodeKind::Text, 0, 5), Err(OpError::IndexOutOfRange { .. })));
        assert_eq!(g, before);
    }

    #[test]
    fn delete_removes_subtree_and_inverse_restores_it() {
        let mut g = SceneGraph::new(NodeId(0));
        create(&mut g, 1, NodeKind::Frame, 0, 0).unwrap();
        create(&mut g, 2, NodeKind::Frame, 0, 1).unwrap();
        create(&mut g, 3, NodeKind::Frame, 1, 0).unwrap();
        create(&mut g, 4, NodeKind::Text, 3, 0).unwrap();
        create(&mut g, 5, NodeKind::Ellipse, 1, 1).unwrap();
        let before = g.clone();
        let inv = g.apply(Op::Delete { id: NodeId(1) }).unwrap();
        assert_eq!(g.len(), 2);
        assert!(g.contains(NodeId(2)));
        g.apply(inv).unwrap();
        assert_eq!(g, before);
    }

    #[test]
    fn root_cannot_be_deleted() {
        let mut g = SceneGraph::new(NodeId(0));
        assert_eq!(g.apply(Op::Delete { id: NodeId(0) }), Err(OpError::CannotDeleteRoot));
    }

    #[test]
    fn set_props_and_move_invert_exactly() {
        let mut g = SceneGraph::new(NodeId(0));
        create(&mut g, 1, NodeKind::Rectangle, 0, 0).unwrap();
        let before = g.clone();
        let inv = g
            .apply(Op::SetProps {
                id: NodeId(1),
                props: PropPatch { name: Some("a".into()), opacity: Some(0.5), ..Default::default() },
            })
            .unwrap();
        assert_eq!(g.get(NodeId(1)).unwrap().opacity, 0.5);
        g.apply(inv).unwrap();
        assert_eq!(g, before);

        let inv = g.apply(Op::Move { id: NodeId(1), dx: 0.1, dy: 0.7 }).unwrap();
        assert_ne!(g, before);
        g.apply(inv).unwrap();
        assert_eq!(g, before);
    }

    #[test]
    fn failed_batch_rolls_back() {
        let mut g = SceneGraph::new(NodeId(0));
        let before = g.clone();
        let r = g.apply(Op::Batch(vec![
            Op::Create { node: n(1, NodeKind::Frame), parent: NodeId(0), index: 0 },
            Op::Delete { id: NodeId(42) },
        ]));
        assert_eq!(r, Err(OpError::NotFound(NodeId(42))));
        assert_eq!(g, before);
    }

    #[test]
    fn reparent_preserves_world_bounds_and_inverts() {
        let mut g = SceneGraph::new(NodeId(0));
        create(&mut g, 1, NodeKind::Frame, 0, 0).unwrap();
        create(&mut g, 2, NodeKind::Frame, 0, 1).unwrap();
        create(&mut g, 3, NodeKind::Rectangle, 1, 0).unwrap();
        let before = g.clone();
        let wb = g.world_bounds(NodeId(3)).unwrap();
        let inv = g.apply(Op::Reparent { id: NodeId(3), new_parent: NodeId(2), index: 0 }).unwrap();
        assert_eq!(g.parent(NodeId(3)), Some(NodeId(2)));
        assert_eq!(g.world_bounds(NodeId(3)).unwrap(), wb);
        g.apply(inv).unwrap();
        assert_eq!(g, before);
    }

    #[test]
    fn reparent_rejects_cycles_and_leaves_graph_unchanged() {
        let mut g = SceneGraph::new(NodeId(0));
        create(&mut g, 1, NodeKind::Frame, 0, 0).unwrap();
        create(&mut g, 2, NodeKind::Frame, 1, 0).unwrap();
        let before = g.clone();
        assert_eq!(
            g.apply(Op::Reparent { id: NodeId(1), new_parent: NodeId(2), index: 0 }),
            Err(OpError::WouldCreateCycle)
        );
        assert_eq!(
            g.apply(Op::Reparent { id: NodeId(1), new_parent: NodeId(1), index: 0 }),
            Err(OpError::WouldCreateCycle)
        );
        assert_eq!(g, before);
    }

    #[test]
    fn reorder_updates_draw_order_and_inverts() {
        let mut g = SceneGraph::new(NodeId(0));
        for i in 1..=3 {
            create(&mut g, i, NodeKind::Rectangle, 0, (i - 1) as usize).unwrap();
        }
        let before = g.clone();
        let inv = g.apply(Op::Reorder { id: NodeId(1), index: 2 }).unwrap();
        assert_eq!(g.children(NodeId(0)), &[NodeId(2), NodeId(3), NodeId(1)]);
        g.apply(inv).unwrap();
        assert_eq!(g, before);
        assert!(matches!(
            g.apply(Op::Reorder { id: NodeId(1), index: 3 }),
            Err(OpError::IndexOutOfRange { .. })
        ));
    }

    fn assert_index_consistent(g: &SceneGraph) {
        let idx = g.spatial_index();
        assert_eq!(idx.len(), g.len() - 1, "every non-root node is indexed");
        for (id, _) in g.nodes.iter().filter(|(id, _)| **id != g.root) {
            let (x, y, w, h) = g.world_bounds(*id).unwrap();
            assert_eq!(idx.bounds(*id), Some(Rect::new(x, y, w, h)), "node {id:?}");
        }
    }

    #[test]
    fn index_follows_create_move_resize_reparent_delete_and_undo() {
        let mut g = SceneGraph::new(NodeId(0));
        create(&mut g, 1, NodeKind::Frame, 0, 0).unwrap();
        create(&mut g, 2, NodeKind::Frame, 0, 1).unwrap();
        create(&mut g, 3, NodeKind::Rectangle, 1, 0).unwrap();
        assert_index_consistent(&g);

        // Moving a frame moves its descendants in the index.
        let inv = g.apply(Op::Move { id: NodeId(1), dx: 100.0, dy: 50.0 }).unwrap();
        assert_index_consistent(&g);
        assert_eq!(g.spatial_index().bounds(NodeId(3)), Some(Rect::new(103.0, 55.0, 10.0, 10.0)));
        g.apply(inv).unwrap();
        assert_index_consistent(&g);

        // Resize.
        g.apply(Op::SetProps { id: NodeId(3), props: PropPatch { w: Some(40.0), ..Default::default() } }).unwrap();
        assert_index_consistent(&g);

        // Reparent (inverse is a batch).
        let inv = g.apply(Op::Reparent { id: NodeId(3), new_parent: NodeId(2), index: 0 }).unwrap();
        assert_index_consistent(&g);
        g.apply(inv).unwrap();
        assert_index_consistent(&g);

        // Reparenting a frame with children.
        g.apply(Op::Move { id: NodeId(2), dx: 7.0, dy: 9.0 }).unwrap();
        g.apply(Op::Reparent { id: NodeId(1), new_parent: NodeId(2), index: 0 }).unwrap();
        assert_index_consistent(&g);

        // Delete removes the whole subtree; undo restores it.
        let inv = g.apply(Op::Delete { id: NodeId(2) }).unwrap();
        assert_index_consistent(&g);
        assert!(g.spatial_index().is_empty());
        g.apply(inv).unwrap();
        assert_index_consistent(&g);

        // A failed batch rolls the index back too.
        let before = g.clone();
        let r = g.apply(Op::Batch(vec![
            Op::Move { id: NodeId(2), dx: 5.0, dy: 5.0 },
            Op::Delete { id: NodeId(42) },
        ]));
        assert!(r.is_err());
        assert_eq!(g, before);
        assert_index_consistent(&g);
    }

    fn set(g: &mut SceneGraph, i: u128, p: PropPatch) {
        g.apply(Op::SetProps { id: NodeId(i), props: p }).unwrap();
    }

    #[test]
    fn hit_test_honors_paint_order_visibility_and_lock() {
        let mut g = SceneGraph::new(NodeId(0));
        // Frame 1 (children 2, 3), then sibling rectangle 4 painted above frame 1's subtree.
        create(&mut g, 1, NodeKind::Frame, 0, 0).unwrap();
        create(&mut g, 2, NodeKind::Rectangle, 1, 0).unwrap();
        create(&mut g, 3, NodeKind::Rectangle, 1, 1).unwrap();
        create(&mut g, 4, NodeKind::Rectangle, 0, 1).unwrap();
        let p = Point::new(5.0, 5.0);
        assert_eq!(g.hit_test(p), Some(NodeId(4)));
        assert_eq!(g.hit_test(Point::new(500.0, 500.0)), None);

        set(&mut g, 4, PropPatch { visible: Some(false), ..Default::default() });
        assert_eq!(g.hit_test(p), Some(NodeId(3)));
        set(&mut g, 3, PropPatch { locked: Some(true), ..Default::default() });
        assert_eq!(g.hit_test(p), Some(NodeId(2)));
        // A locked ancestor locks its subtree; the frame itself is also unpickable.
        set(&mut g, 1, PropPatch { locked: Some(true), ..Default::default() });
        assert_eq!(g.hit_test(p), None);
        set(&mut g, 1, PropPatch { locked: Some(false), visible: Some(false), ..Default::default() });
        assert_eq!(g.hit_test(p), None);
    }

    #[test]
    fn query_rect_returns_pickable_nodes_in_paint_order() {
        let mut g = SceneGraph::new(NodeId(0));
        create(&mut g, 1, NodeKind::Frame, 0, 0).unwrap();
        create(&mut g, 2, NodeKind::Rectangle, 1, 0).unwrap();
        create(&mut g, 3, NodeKind::Rectangle, 0, 1).unwrap();
        create(&mut g, 4, NodeKind::Rectangle, 0, 2).unwrap();
        let r = Rect::new(0.0, 0.0, 20.0, 20.0);
        assert_eq!(g.query_rect(r), vec![NodeId(1), NodeId(2), NodeId(3), NodeId(4)]);
        set(&mut g, 3, PropPatch { locked: Some(true), ..Default::default() });
        set(&mut g, 4, PropPatch { visible: Some(false), ..Default::default() });
        assert_eq!(g.query_rect(r), vec![NodeId(1), NodeId(2)]);
        assert!(g.query_rect(Rect::new(100.0, 100.0, 5.0, 5.0)).is_empty());
    }

    #[test]
    fn text_props_only_on_text_nodes() {
        let mut g = SceneGraph::new(NodeId(0));
        let mut bad = n(1, NodeKind::Rectangle);
        bad.text = n(2, NodeKind::Text).text;
        assert_eq!(
            g.apply(Op::Create { node: bad, parent: NodeId(0), index: 0 }),
            Err(OpError::InvalidProps(NodeId(1)))
        );
    }

    #[test]
    fn hit_tests_follow_shape_geometry() {
        let mut g = SceneGraph::new(NodeId(0));
        // Horizontal line: zero height, still pickable near the segment.
        let line = NodeData::new(NodeId(1), NodeKind::Line, 0.0, 50.0, 100.0, 0.0);
        g.apply(Op::Create { node: line, parent: NodeId(0), index: 0 }).unwrap();
        // Flipped diagonal line: bottom-left to top-right.
        let mut diag = NodeData::new(NodeId(2), NodeKind::Arrow, 200.0, 0.0, 100.0, 100.0);
        diag.flip = true;
        g.apply(Op::Create { node: diag, parent: NodeId(0), index: 1 }).unwrap();
        let tri = NodeData::new(NodeId(3), NodeKind::Polygon, 400.0, 0.0, 100.0, 100.0);
        g.apply(Op::Create { node: tri, parent: NodeId(0), index: 2 }).unwrap();
        let star = NodeData::new(NodeId(4), NodeKind::Star, 600.0, 0.0, 100.0, 100.0);
        g.apply(Op::Create { node: star, parent: NodeId(0), index: 3 }).unwrap();

        assert_eq!(g.hit_test(Point::new(50.0, 52.0)), Some(NodeId(1)));
        assert_eq!(g.hit_test(Point::new(50.0, 60.0)), None);
        assert_eq!(g.hit_test(Point::new(250.0, 50.0)), Some(NodeId(2)));
        assert_eq!(g.hit_test(Point::new(210.0, 10.0)), None, "top-left corner is off the flipped diagonal");
        assert_eq!(g.hit_test(Point::new(450.0, 60.0)), Some(NodeId(3)));
        assert_eq!(g.hit_test(Point::new(402.0, 5.0)), None, "triangle corner area is empty");
        assert_eq!(g.hit_test(Point::new(650.0, 50.0)), Some(NodeId(4)));
        assert_eq!(g.hit_test(Point::new(603.0, 3.0)), None, "outside the star points");
    }

    fn vector(id: u128, closed: bool, filled: bool) -> NodeData {
        use crate::vector::{PathCmd, VectorPath};
        let mut cmds = vec![PathCmd::MoveTo((0.0, 0.0)), PathCmd::LineTo((100.0, 0.0)), PathCmd::LineTo((100.0, 100.0))];
        if closed {
            cmds.push(PathCmd::Close);
        }
        let mut d = NodeData::new(NodeId(id), NodeKind::Vector, 0.0, 0.0, 100.0, 100.0);
        d.path = Some(VectorPath { cmds, width: 100.0, height: 100.0 });
        d.strokes = vec![Stroke { paint: Paint::Solid(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }), width: 2.0 }];
        if filled {
            d.fills = vec![Paint::Solid(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 })];
        }
        d
    }

    #[test]
    fn vector_hit_tests_open_and_closed_paths() {
        let mut g = SceneGraph::new(NodeId(0));
        // Open path (top edge and right edge): the empty interior is not hit.
        g.apply(Op::Create { node: vector(1, false, false), parent: NodeId(0), index: 0 }).unwrap();
        assert_eq!(g.hit_test(Point::new(50.0, 2.0)), Some(NodeId(1)));
        assert_eq!(g.hit_test(Point::new(98.0, 50.0)), Some(NodeId(1)));
        assert_eq!(g.hit_test(Point::new(30.0, 60.0)), None, "interior of an open path");
        // Closed and filled: the triangle interior is hit, the far corner is not.
        let mut g = SceneGraph::new(NodeId(0));
        g.apply(Op::Create { node: vector(1, true, true), parent: NodeId(0), index: 0 }).unwrap();
        assert_eq!(g.hit_test(Point::new(80.0, 40.0)), Some(NodeId(1)));
        assert_eq!(g.hit_test(Point::new(10.0, 90.0)), None, "outside the triangle");
        // Closed but unfilled: only the outline is pickable.
        let mut g = SceneGraph::new(NodeId(0));
        g.apply(Op::Create { node: vector(1, true, false), parent: NodeId(0), index: 0 }).unwrap();
        assert_eq!(g.hit_test(Point::new(80.0, 40.0)), None);
        assert_eq!(g.hit_test(Point::new(50.0, 50.0)), Some(NodeId(1)), "on the closing diagonal");
    }

    #[test]
    fn vector_path_scales_with_bounds_and_edits_undo() {
        let mut g = SceneGraph::new(NodeId(0));
        g.apply(Op::Create { node: vector(1, false, false), parent: NodeId(0), index: 0 }).unwrap();
        let before = g.clone();
        let inv = g
            .apply(Op::SetProps { id: NodeId(1), props: PropPatch { w: Some(200.0), h: Some(50.0), ..Default::default() } })
            .unwrap();
        assert_eq!(g.hit_test(Point::new(150.0, 1.0)), Some(NodeId(1)), "top edge now spans 200");
        assert_eq!(g.hit_test(Point::new(198.0, 25.0)), Some(NodeId(1)), "right edge is at x = 200, half height");
        assert_eq!(g.hit_test(Point::new(98.0, 60.0)), None, "old right edge position is empty");
        g.apply(inv).unwrap();
        assert_eq!(g, before);
        // A path edit is undoable, and paths are rejected on other kinds.
        let mut p = g.get(NodeId(1)).unwrap().path.clone().unwrap();
        p.cmds.push(crate::vector::PathCmd::LineTo((0.0, 100.0)));
        let inv = g.apply(Op::SetProps { id: NodeId(1), props: PropPatch { path: Some(p), ..Default::default() } }).unwrap();
        assert_ne!(g, before);
        g.apply(inv).unwrap();
        assert_eq!(g, before);
        g.apply(Op::Create { node: n(2, NodeKind::Rectangle), parent: NodeId(0), index: 1 }).unwrap();
        let path = before.get(NodeId(1)).unwrap().path.clone();
        assert_eq!(
            g.apply(Op::SetProps { id: NodeId(2), props: PropPatch { path, ..Default::default() } }),
            Err(OpError::InvalidProps(NodeId(2)))
        );
        let mut no_path = vector(3, false, false);
        no_path.path = None;
        assert_eq!(g.apply(Op::Create { node: no_path, parent: NodeId(0), index: 2 }), Err(OpError::InvalidProps(NodeId(3))));
    }

    fn nav(id: &str, target: u128) -> Interaction {
        Interaction {
            id: id.into(),
            trigger: Trigger::OnClick,
            action: Action::Navigate { target: NodeId(target) },
            transition: Transition::default(),
        }
    }

    fn set_interactions(g: &mut SceneGraph, id: u128, list: Vec<Interaction>) -> Result<Op, OpError> {
        g.apply(Op::SetProps { id: NodeId(id), props: PropPatch { interactions: Some(list), ..Default::default() } })
    }

    /// Frames 1 and 2, rectangle 3 inside frame 1.
    fn proto_graph() -> SceneGraph {
        let mut g = SceneGraph::new(NodeId(0));
        create(&mut g, 1, NodeKind::Frame, 0, 0).unwrap();
        create(&mut g, 2, NodeKind::Frame, 0, 1).unwrap();
        create(&mut g, 3, NodeKind::Rectangle, 1, 0).unwrap();
        g
    }

    #[test]
    fn interaction_edit_undoes() {
        let mut g = proto_graph();
        let before = g.clone();
        let inv = set_interactions(&mut g, 3, vec![nav("a", 2)]).unwrap();
        assert_eq!(g.get(NodeId(3)).unwrap().interactions.len(), 1);
        g.check_prototype().unwrap();
        g.apply(inv).unwrap();
        assert_eq!(g, before);
        let proto = PrototypeSettings { flows: vec![Flow { id: "f".into(), name: "Main".into(), start: NodeId(1) }], ..Default::default() };
        let inv = g.apply(Op::SetProps { id: NodeId(0), props: PropPatch { prototype: Some(proto), ..Default::default() } }).unwrap();
        g.apply(inv).unwrap();
        assert_eq!(g, before);
    }

    #[test]
    fn invalid_interactions_and_placement_are_rejected() {
        let mut g = proto_graph();
        let bad_url = |u: &str| Interaction { action: Action::OpenUrl { url: u.into() }, ..nav("u", 1) };
        for list in [
            vec![nav("a", 2), nav("a", 1)],
            vec![nav("", 2)],
            vec![bad_url("javascript:alert(1)")],
            vec![bad_url("https://")],
            vec![Interaction { trigger: Trigger::AfterDelay { ms: 60_001 }, ..nav("a", 2) }],
            vec![Interaction { transition: Transition { duration_ms: 60_001, ..Default::default() }, ..nav("a", 2) }],
        ] {
            assert_eq!(set_interactions(&mut g, 3, list), Err(OpError::InvalidProps(NodeId(3))));
        }
        for url in ["http://x.y", "HTTPS://x.y/a", "mailto:a@b.c"] {
            set_interactions(&mut g, 3, vec![bad_url(url)]).unwrap();
        }
        assert_eq!(set_interactions(&mut g, 0, vec![nav("a", 2)]), Err(OpError::InvalidProps(NodeId(0))));
        let proto = PrototypeSettings::default();
        assert_eq!(
            g.apply(Op::SetProps { id: NodeId(1), props: PropPatch { prototype: Some(proto), ..Default::default() } }),
            Err(OpError::InvalidProps(NodeId(1)))
        );
    }

    #[test]
    fn targets_and_flow_starts_are_validated_against_the_graph() {
        let mut g = proto_graph();
        let flow = |start: u128| PrototypeSettings { flows: vec![Flow { id: "f".into(), name: "F".into(), start: NodeId(start) }], ..Default::default() };
        assert!(g.check_prototype_settings(&flow(1)).is_ok());
        assert!(g.check_prototype_settings(&flow(3)).is_err(), "not a frame");
        assert!(g.check_prototype_settings(&flow(99)).is_err(), "missing");
        assert!(g.check_prototype_settings(&flow(0)).is_err(), "root");
        assert!(g.check_interactions(&[nav("a", 2)]).is_ok());
        assert!(g.check_interactions(&[nav("a", 3)]).is_err());
        assert!(g.check_interactions(&[nav("a", 99)]).is_err());
        let scroll = |t: u128| Interaction { action: Action::ScrollTo { target: NodeId(t) }, ..nav("s", 1) };
        assert!(g.check_interactions(&[scroll(3)]).is_ok());
        assert!(g.check_interactions(&[scroll(99)]).is_err());
        // A dangling reference is reported by the whole-graph check.
        set_interactions(&mut g, 3, vec![nav("a", 99)]).unwrap();
        assert_eq!(g.check_prototype().unwrap_err().0, NodeId(3));
    }

    #[test]
    fn delete_cleans_up_references_and_undo_restores_them() {
        let mut g = proto_graph();
        set_interactions(&mut g, 3, vec![nav("a", 2), nav("b", 1)]).unwrap();
        let proto = PrototypeSettings {
            flows: vec![
                Flow { id: "f1".into(), name: "One".into(), start: NodeId(1) },
                Flow { id: "f2".into(), name: "Two".into(), start: NodeId(2) },
            ],
            ..Default::default()
        };
        g.apply(Op::SetProps { id: NodeId(0), props: PropPatch { prototype: Some(proto), ..Default::default() } }).unwrap();
        let before = g.clone();

        let op = delete_with_cleanup(&g, &[NodeId(2)]);
        let inv = g.apply(op).unwrap();
        assert!(!g.contains(NodeId(2)));
        assert_eq!(g.get(NodeId(3)).unwrap().interactions, vec![nav("b", 1)]);
        assert_eq!(g.prototype_settings().flows.len(), 1);
        g.check_prototype().unwrap();
        g.apply(inv).unwrap();
        assert_eq!(g, before);

        // Deleting the subtree that owns the interaction needs no cleanup of its own, and
        // listing a node together with its ancestor is fine.
        let op = delete_with_cleanup(&g, &[NodeId(1), NodeId(3), NodeId(0)]);
        let inv = g.apply(op).unwrap();
        g.check_prototype().unwrap();
        assert_eq!(g.prototype_settings().flows.len(), 1);
        g.apply(inv).unwrap();
        assert_eq!(g, before);
        assert_eq!(delete_with_cleanup(&g, &[NodeId(0), NodeId(77)]), Op::Batch(vec![]));
    }

    #[test]
    fn duplicate_remaps_targets_inside_the_copied_subtree() {
        let mut g = proto_graph();
        create(&mut g, 4, NodeKind::Frame, 1, 1).unwrap();
        set_interactions(&mut g, 3, vec![nav("in", 4), nav("out", 2)]).unwrap();
        let mut next = 100;
        let (ops, tops) = duplicate_ops(&g, &[NodeId(1)], (0.0, 0.0), || {
            next += 1;
            NodeId(next)
        });
        g.apply(Op::Batch(ops)).unwrap();
        assert_eq!(tops.len(), 1);
        let copy_rect = g.children(tops[0])[0];
        let copy_frame = g.children(tops[0])[1];
        let list = &g.get(copy_rect).unwrap().interactions;
        assert_eq!(list[0].action, Action::Navigate { target: copy_frame });
        assert_eq!(list[1].action, Action::Navigate { target: NodeId(2) });
        g.check_prototype().unwrap();
        assert_eq!(g.get(NodeId(3)).unwrap().interactions[0].action, Action::Navigate { target: NodeId(4) });
    }
}