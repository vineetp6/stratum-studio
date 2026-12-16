//! Undo/redo history built on invertible operations.

use crate::scene::{Op, SceneGraph};

/// One undoable edit: the op that was applied and the op that reverts it.
/// Public so persistence can store and restore entries.
#[derive(Debug, Clone, PartialEq)]
pub struct HistoryEntry {
    pub forward: Op,
    pub inverse: Op,
}

/// Forward/inverse ops collected while a gesture is open, in commit order.
#[derive(Debug, Default)]
struct OpenGesture {
    forwards: Vec<Op>,
    inverses: Vec<Op>,
}

/// Undo and redo stacks plus an optional open gesture.
///
/// `commit` records an edit that has already been applied to the graph.
#[derive(Debug, Default)]
pub struct History {
    undo: Vec<HistoryEntry>,
    redo: Vec<HistoryEntry>,
    gesture: Option<OpenGesture>,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuilds a history from persisted entries (oldest first). Any open gesture is empty.
    pub fn from_entries(undo: Vec<HistoryEntry>, redo: Vec<HistoryEntry>) -> Self {
        History { undo, redo, gesture: None }
    }

    /// Undo entries, oldest first.
    pub fn undo_entries(&self) -> &[HistoryEntry] {
        &self.undo
    }

    /// Redo entries; the last one is the next to be redone.
    pub fn redo_entries(&self) -> &[HistoryEntry] {
        &self.redo
    }

    pub fn can_undo(&self) -> bool {
        self.gesture.is_none() && !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        self.gesture.is_none() && !self.redo.is_empty()
    }

    pub fn in_gesture(&self) -> bool {
        self.gesture.is_some()
    }

    /// Records an applied edit. Discards the redo entries. Inside a gesture the edit
    /// is held until `end_gesture` collapses it with the others into one entry.
    pub fn commit(&mut self, forward: Op, inverse: Op) {
        self.redo.clear();
        match &mut self.gesture {
            Some(g) => {
                g.forwards.push(forward);
                g.inverses.push(inverse);
            }
            None => self.undo.push(HistoryEntry { forward, inverse }),
        }
    }

    /// Starts grouping commits into one entry. No-op if a gesture is already open.
    pub fn begin_gesture(&mut self) {
        if self.gesture.is_none() {
            self.gesture = Some(OpenGesture::default());
        }
    }

    /// The most recent edit committed inside the open gesture, as `(forward, inverse)`.
    /// Used to persist each gesture step.
    pub fn last_gesture_commit(&self) -> Option<(Op, Op)> {
        let g = self.gesture.as_ref()?;
        Some((g.forwards.last()?.clone(), g.inverses.last()?.clone()))
    }

    /// Closes the gesture and pushes a single entry (`Op::Batch`) for all its commits.
    /// A gesture with no commits adds no entry.
    pub fn end_gesture(&mut self) -> Option<&HistoryEntry> {
        let g = self.gesture.take()?;
        if g.forwards.is_empty() {
            return None;
        }
        let mut inverses = g.inverses;
        inverses.reverse();
        self.undo.push(HistoryEntry { forward: Op::Batch(g.forwards), inverse: Op::Batch(inverses) });
        self.undo.last()
    }

    /// Reverts the latest entry. Returns false and leaves the graph unchanged when
    /// there is nothing to undo, a gesture is open, or the inverse fails to apply.
    pub fn undo(&mut self, g: &mut SceneGraph) -> bool {
        if self.gesture.is_some() {
            return false;
        }
        let Some(entry) = self.undo.last() else { return false };
        if g.apply(entry.inverse.clone()).is_err() {
            return false;
        }
        let entry = self.undo.pop().expect("checked");
        self.redo.push(entry);
        true
    }

    /// Reapplies the most recently undone entry. Same failure behavior as `undo`.
    pub fn redo(&mut self, g: &mut SceneGraph) -> bool {
        if self.gesture.is_some() {
            return false;
        }
        let Some(entry) = self.redo.last() else { return false };
        if g.apply(entry.forward.clone()).is_err() {
            return false;
        }
        let entry = self.redo.pop().expect("checked");
        self.undo.push(entry);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{NodeData, NodeId, NodeKind, PropPatch};

    /// Applies `op` to the graph and commits it to the history.
    fn edit(h: &mut History, g: &mut SceneGraph, op: Op) {
        let inv = g.apply(op.clone()).unwrap();
        h.commit(op, inv);
    }

    fn create(i: u128) -> Op {
        Op::Create { node: NodeData::new(NodeId(i), NodeKind::Rectangle, 0.0, 0.0, 10.0, 10.0), parent: NodeId(0), index: 0 }
    }

    fn mv(dx: f64) -> Op {
        Op::Move { id: NodeId(1), dx, dy: 0.0 }
    }

    #[test]
    fn undo_then_redo_round_trips() {
        let mut g = SceneGraph::new(NodeId(0));
        let mut h = History::new();
        let empty = g.clone();
        edit(&mut h, &mut g, create(1));
        let after = g.clone();
        assert!(h.undo(&mut g));
        assert_eq!(g, empty);
        assert!(h.redo(&mut g));
        assert_eq!(g, after);
    }

    #[test]
    fn empty_stacks_are_noops() {
        let mut g = SceneGraph::new(NodeId(0));
        let mut h = History::new();
        let before = g.clone();
        assert!(!h.undo(&mut g));
        assert!(!h.redo(&mut g));
        assert_eq!(g, before);
    }

    #[test]
    fn new_edit_discards_redo() {
        let mut g = SceneGraph::new(NodeId(0));
        let mut h = History::new();
        edit(&mut h, &mut g, create(1));
        assert!(h.undo(&mut g));
        assert!(h.can_redo());
        edit(&mut h, &mut g, create(2));
        assert!(!h.can_redo());
        let before = g.clone();
        assert!(!h.redo(&mut g));
        assert_eq!(g, before);
    }

    #[test]
    fn gesture_collapses_to_one_entry() {
        let mut g = SceneGraph::new(NodeId(0));
        let mut h = History::new();
        edit(&mut h, &mut g, create(1));
        let before_drag = g.clone();
        h.begin_gesture();
        for _ in 0..5 {
            edit(&mut h, &mut g, mv(1.5));
        }
        assert_eq!(h.undo_entries().len(), 1);
        assert!(h.end_gesture().is_some());
        assert_eq!(h.undo_entries().len(), 2);
        let after_drag = g.clone();
        assert!(h.undo(&mut g));
        assert_eq!(g, before_drag);
        assert!(h.redo(&mut g));
        assert_eq!(g, after_drag);
    }

    #[test]
    fn empty_gesture_adds_no_entry_and_undo_blocked_while_open() {
        let mut g = SceneGraph::new(NodeId(0));
        let mut h = History::new();
        edit(&mut h, &mut g, create(1));
        h.begin_gesture();
        assert!(!h.undo(&mut g));
        assert!(h.end_gesture().is_none());
        assert_eq!(h.undo_entries().len(), 1);
        // Unrelated no-op: SetProps entry exposes forward/inverse.
        let op = Op::SetProps { id: NodeId(1), props: PropPatch { x: Some(3.0), ..Default::default() } };
        edit(&mut h, &mut g, op.clone());
        assert_eq!(h.undo_entries()[1].forward, op);
    }
}
