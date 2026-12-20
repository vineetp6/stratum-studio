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
        if node.text.is_some() != (node.kind == NodeKind::Text) || !path_is_valid(node.kind, node.path.as_ref()) {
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
        if p.page.is_some() && id != self.root {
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
        // A position change moves all descendants; a size change affects only this node.
        if inv.x.is_some() || inv.y.is_some() || inv.w.is_some() || inv.h.is_some() || (inv.strokes.is_some() && d.kind == NodeKind::Vector) {
            self.reindex_subtree(id);
        }
        Ok(Op::SetProps { id, props: inv })
    }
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
            ops.push(Op::Create { node: data, parent: new_parent, index: idx });
            for (i, c) in graph.children(src).iter().enumerate().rev() {
                stack.push((*c, copy_id, i, false));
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
}
