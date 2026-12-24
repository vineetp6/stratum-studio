//! Commands backing the Layers_Panel and canvas selection: the layer tree projection,
//! selection (by id and by canvas point). Edits (`set_props`, `reparent`, `reorder`) live
//! in `commands.rs` next to the other edit commands.

use serde::Serialize;
use specta::Type;
use stratum_core::scene::{NodeKind, SceneGraph};
use stratum_core::viewport::Point;
use tauri::{AppHandle, State};
use tauri_specta::Event;

use crate::commands::{
    failed, format_id, lock_selection, lock_session, parse_id, AppState, CommandResult, NodeIdString,
};
use crate::events::SelectionChanged;

/// One row of the layer tree projection. Rows come in depth-first order with each node's
/// children in scene-graph order (index 0 is painted first, so it is at the bottom).
/// Top-level nodes have the document root as `parent`.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct LayerNode {
    pub id: NodeIdString,
    pub parent: NodeIdString,
    /// Position among the parent's children.
    pub index: u32,
    pub depth: u32,
    pub name: String,
    pub kind: String,
    pub visible: bool,
    pub locked: bool,
    /// True for frames and instances, the only nodes that can have children.
    pub is_container: bool,
    /// True for frames marked as main components.
    pub is_component: bool,
    pub child_count: u32,
}

fn kind_name(k: NodeKind) -> &'static str {
    match k {
        NodeKind::Frame => "frame",
        NodeKind::Rectangle => "rectangle",
        NodeKind::Ellipse => "ellipse",
        NodeKind::Text => "text",
        NodeKind::Line => "line",
        NodeKind::Arrow => "arrow",
        NodeKind::Polygon => "polygon",
        NodeKind::Star => "star",
        NodeKind::Vector => "vector",
        NodeKind::Instance => "instance",
    }
}

/// Projects the graph below the root into a flat depth-first list.
pub fn build_layer_tree(graph: &SceneGraph) -> Vec<LayerNode> {
    let mut out = Vec::with_capacity(graph.len().saturating_sub(1));
    let root = graph.root();
    // Stack of (id, parent, index, depth); children are pushed in reverse for in-order pop.
    let mut stack: Vec<_> =
        graph.children(root).iter().enumerate().rev().map(|(i, c)| (*c, root, i, 0u32)).collect();
    while let Some((id, parent, index, depth)) = stack.pop() {
        let Some(d) = graph.get(id) else { continue };
        let children = graph.children(id);
        out.push(LayerNode {
            id: format_id(id),
            parent: format_id(parent),
            index: index as u32,
            depth,
            name: d.name.clone(),
            kind: kind_name(d.kind).to_string(),
            visible: d.visible,
            locked: d.locked,
            is_container: d.kind.is_container(),
            is_component: d.is_component,
            child_count: children.len() as u32,
        });
        stack.extend(children.iter().enumerate().rev().map(|(i, c)| (*c, id, i, depth + 1)));
    }
    out
}

/// The layer tree projection of the open document (empty when none is open).
#[tauri::command]
#[specta::specta]
pub fn layer_tree(state: State<'_, AppState>) -> Vec<LayerNode> {
    lock_session(&state).as_ref().map(|s| build_layer_tree(&s.graph)).unwrap_or_default()
}

/// The current selection.
#[tauri::command]
#[specta::specta]
pub fn get_selection(state: State<'_, AppState>) -> Vec<NodeIdString> {
    lock_selection(&state).clone()
}

fn store_selection(state: &State<'_, AppState>, app: &AppHandle, ids: Vec<NodeIdString>) {
    *lock_selection(state) = ids.clone();
    let _ = SelectionChanged { selected_ids: ids }.emit(app);
}

/// Keeps ids that exist in the graph, without duplicates, in the given order.
pub fn existing_ids(graph: &SceneGraph, ids: &[NodeIdString]) -> Vec<NodeIdString> {
    let mut out: Vec<NodeIdString> = Vec::new();
    for s in ids {
        if parse_id(s).map(|id| graph.contains(id) && id != graph.root()).unwrap_or(false) && !out.contains(s) {
            out.push(s.clone());
        }
    }
    out
}

/// Replaces the selection (used by the Layers_Panel). Unknown ids are dropped; locked
/// nodes may be selected here, since the lock only restricts canvas selection.
#[tauri::command]
#[specta::specta]
pub fn set_selection(app: AppHandle, state: State<'_, AppState>, ids: Vec<NodeIdString>) -> CommandResult<()> {
    let ids = {
        let guard = lock_session(&state);
        let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
        existing_ids(&session.graph, &ids)
    };
    store_selection(&state, &app, ids);
    Ok(())
}

/// Topmost selectable node at a world point, honoring draw order, visibility and lock.
pub fn pick(graph: &SceneGraph, x: f64, y: f64) -> Option<NodeIdString> {
    graph.hit_test(Point::new(x, y)).map(format_id)
}

/// Result of toggling `id` in a selection (shift-click).
pub fn toggled(selection: &[NodeIdString], id: &NodeIdString) -> Vec<NodeIdString> {
    if selection.contains(id) {
        selection.iter().filter(|s| *s != id).cloned().collect()
    } else {
        let mut v = selection.to_vec();
        v.push(id.clone());
        v
    }
}

/// Click-to-select on the canvas at a world-space point. A miss clears the selection unless
/// `additive` is set; an additive hit toggles the node. Returns the new selection.
#[tauri::command]
#[specta::specta]
pub fn select_at(
    app: AppHandle,
    state: State<'_, AppState>,
    x: f64,
    y: f64,
    additive: bool,
) -> CommandResult<Vec<NodeIdString>> {
    let hit = {
        let guard = lock_session(&state);
        let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
        pick(&session.graph, x, y)
    };
    let current = lock_selection(&state).clone();
    let next = match (hit, additive) {
        (Some(id), true) => toggled(&current, &id),
        (Some(id), false) => vec![id],
        (None, true) => current.clone(),
        (None, false) => Vec::new(),
    };
    if next != current {
        store_selection(&state, &app, next.clone());
    }
    Ok(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::props_op;
    use crate::commands::PropsPatch;
    use stratum_core::document::{new_document_dir_name, Session};
    use stratum_core::scene::{NodeData, NodeId, Op};

    fn session() -> (Session, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("stratum-layers-{}-{}", std::process::id(), new_document_dir_name()));
        (Session::create(&dir, |_| {}).unwrap(), dir)
    }

    fn add(s: &mut Session, id: u128, kind: NodeKind, parent: u128, name: &str) {
        let mut n = NodeData::new(NodeId(id), kind, 0.0, 0.0, 10.0, 10.0);
        n.name = name.into();
        let index = s.graph.children(NodeId(parent)).len();
        s.apply(Op::Create { node: n, parent: NodeId(parent), index }).unwrap();
    }

    #[test]
    fn layer_tree_is_depth_first_with_depths_and_indices() {
        let (mut s, dir) = session();
        add(&mut s, 1, NodeKind::Frame, 0, "A");
        add(&mut s, 2, NodeKind::Rectangle, 1, "A1");
        add(&mut s, 3, NodeKind::Ellipse, 1, "A2");
        add(&mut s, 4, NodeKind::Rectangle, 0, "B");
        let tree = build_layer_tree(&s.graph);
        let rows: Vec<_> = tree.iter().map(|n| (n.name.as_str(), n.depth, n.index)).collect();
        assert_eq!(rows, vec![("A", 0, 0), ("A1", 1, 0), ("A2", 1, 1), ("B", 0, 1)]);
        assert_eq!(tree[0].child_count, 2);
        assert!(tree[0].is_container && !tree[3].is_container);
        assert_eq!(tree[1].parent, format_id(NodeId(1)));
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn set_props_reparent_reorder_apply_and_reject() {
        let (mut s, dir) = session();
        add(&mut s, 1, NodeKind::Frame, 0, "F");
        add(&mut s, 2, NodeKind::Rectangle, 0, "R");
        add(&mut s, 3, NodeKind::Rectangle, 0, "S");
        let patch = |id: u128, json: &str| PropsPatch { node_id: format_id(NodeId(id)), json: json.into() };

        let op = props_op(&[patch(2, r#"{"name":"Renamed","visible":false,"locked":true}"#)]).unwrap();
        s.apply(op).unwrap();
        let d = s.graph.get(NodeId(2)).unwrap();
        assert_eq!((d.name.as_str(), d.visible, d.locked), ("Renamed", false, true));
        assert!(props_op(&[patch(2, r#"{"text":{}}"#)]).is_err());
        assert!(props_op(&[patch(2, r#"{"visible":1}"#)]).is_err());

        s.apply(Op::Reorder { id: NodeId(1), index: 2 }).unwrap();
        assert_eq!(s.graph.children(NodeId(0)), &[NodeId(2), NodeId(3), NodeId(1)]);
        s.apply(Op::Reparent { id: NodeId(2), new_parent: NodeId(1), index: 0 }).unwrap();
        assert_eq!(s.graph.parent(NodeId(2)), Some(NodeId(1)));
        // Reparenting into a non-container is rejected and the graph is unchanged.
        let before = s.graph.clone();
        assert!(s.apply(Op::Reparent { id: NodeId(3), new_parent: NodeId(2), index: 0 }).is_err());
        assert_eq!(s.graph, before);
        // A failing batch is atomic.
        let bad = props_op(&[patch(3, r#"{"name":"X"}"#), patch(99, r#"{"name":"Y"}"#)]).unwrap();
        assert!(s.apply(bad).is_err());
        assert_eq!(s.graph.get(NodeId(3)).unwrap().name, "S");
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pick_skips_locked_and_selection_helpers() {
        let (mut s, dir) = session();
        add(&mut s, 1, NodeKind::Rectangle, 0, "low");
        add(&mut s, 2, NodeKind::Rectangle, 0, "top");
        let id = |n: u128| format_id(NodeId(n));
        assert_eq!(pick(&s.graph, 5.0, 5.0), Some(id(2)));
        s.apply(props_op(&[PropsPatch { node_id: id(2), json: r#"{"locked":true}"#.into() }]).unwrap()).unwrap();
        assert_eq!(pick(&s.graph, 5.0, 5.0), Some(id(1)));
        assert_eq!(pick(&s.graph, 500.0, 5.0), None);

        assert_eq!(existing_ids(&s.graph, &[id(1), id(1), id(9), id(0), "zz".into()]), vec![id(1)]);
        assert_eq!(toggled(&[id(1)], &id(2)), vec![id(1), id(2)]);
        assert_eq!(toggled(&[id(1), id(2)], &id(1)), vec![id(2)]);
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }
}
