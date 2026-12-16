//! R-tree over node world bounds, used for viewport culling and hit testing.
//!
//! The index is owned by `SceneGraph` and updated inside `SceneGraph::apply`, so it
//! cannot lag the graph. The root node is not indexed (it has no extent).

use std::collections::HashMap;

use rstar::{RTree, RTreeObject, AABB};

use crate::scene::NodeId;
use crate::viewport::{Point, Rect};

#[derive(Debug, Clone, Copy, PartialEq)]
struct IndexedBox {
    id: NodeId,
    min: [f64; 2],
    max: [f64; 2],
}

impl IndexedBox {
    fn new(id: NodeId, r: Rect) -> Self {
        // Normalize so negative sizes still produce a valid envelope.
        let (x0, x1) = if r.w < 0.0 { (r.x + r.w, r.x) } else { (r.x, r.x + r.w) };
        let (y0, y1) = if r.h < 0.0 { (r.y + r.h, r.y) } else { (r.y, r.y + r.h) };
        IndexedBox { id, min: [x0, y0], max: [x1, y1] }
    }
}

impl RTreeObject for IndexedBox {
    type Envelope = AABB<[f64; 2]>;

    fn envelope(&self) -> Self::Envelope {
        AABB::from_corners(self.min, self.max)
    }
}

/// Maps node world-space bounding boxes to node ids.
#[derive(Debug, Clone, Default)]
pub struct SpatialIndex {
    tree: RTree<IndexedBox>,
    boxes: HashMap<NodeId, IndexedBox>,
}

impl PartialEq for SpatialIndex {
    fn eq(&self, other: &Self) -> bool {
        self.boxes == other.boxes
    }
}

impl SpatialIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn len(&self) -> usize {
        self.boxes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.boxes.is_empty()
    }

    pub fn contains(&self, id: NodeId) -> bool {
        self.boxes.contains_key(&id)
    }

    /// World bounds currently stored for `id`.
    pub fn bounds(&self, id: NodeId) -> Option<Rect> {
        self.boxes.get(&id).map(|b| Rect::new(b.min[0], b.min[1], b.max[0] - b.min[0], b.max[1] - b.min[1]))
    }

    /// Inserts a node or replaces its bounds.
    pub fn upsert(&mut self, id: NodeId, bounds: Rect) {
        let new = IndexedBox::new(id, bounds);
        if let Some(old) = self.boxes.insert(id, new) {
            if old == new {
                return;
            }
            self.tree.remove(&old);
        }
        self.tree.insert(new);
    }

    pub fn remove(&mut self, id: NodeId) {
        if let Some(old) = self.boxes.remove(&id) {
            self.tree.remove(&old);
        }
    }

    /// Ids of all nodes whose bounds intersect `r` (edges touching counts). Order is unspecified.
    pub fn query_rect(&self, r: Rect) -> Vec<NodeId> {
        let q = IndexedBox::new(NodeId(0), r);
        self.tree
            .locate_in_envelope_intersecting(AABB::from_corners(q.min, q.max))
            .map(|b| b.id)
            .collect()
    }

    /// Ids of all nodes whose bounds contain `p`. Order is unspecified.
    pub fn query_point(&self, p: Point) -> Vec<NodeId> {
        self.query_rect(Rect::new(p.x, p.y, 0.0, 0.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upsert_query_and_remove() {
        let mut i = SpatialIndex::new();
        i.upsert(NodeId(1), Rect::new(0.0, 0.0, 10.0, 10.0));
        i.upsert(NodeId(2), Rect::new(20.0, 20.0, 5.0, 5.0));
        let mut hit = i.query_rect(Rect::new(5.0, 5.0, 100.0, 100.0));
        hit.sort();
        assert_eq!(hit, vec![NodeId(1), NodeId(2)]);
        assert_eq!(i.query_point(Point::new(21.0, 21.0)), vec![NodeId(2)]);

        i.upsert(NodeId(2), Rect::new(100.0, 100.0, 5.0, 5.0));
        assert!(i.query_point(Point::new(21.0, 21.0)).is_empty());
        assert_eq!(i.query_point(Point::new(101.0, 101.0)), vec![NodeId(2)]);
        assert_eq!(i.len(), 2);

        i.remove(NodeId(1));
        assert!(i.query_rect(Rect::new(0.0, 0.0, 10.0, 10.0)).is_empty());
        assert_eq!(i.len(), 1);
    }
}
