//! Components and instances.
//!
//! A main component is a frame with `is_component` set. An instance is a linked deep copy of
//! its subtree (`NodeKind::Instance`). Copies record the main node they mirror in `source`, and
//! local edits inside an instance are recorded as `overrides`, which "Update instances" keeps
//! (see `stratum_core::scene::update_instances_ops` for the exact rule). Every command is one
//! undoable edit.

use serde::Serialize;
use specta::Type;
use stratum_core::document::new_node_id;
use stratum_core::scene::{
    create_instance_ops, detach_ops, update_instances_ops, NodeData, NodeId, NodeKind, Op, PropPatch, SceneGraph,
};
use tauri::{AppHandle, State};
use tauri_specta::Event;

use crate::commands::{apply_edit, failed, format_id, lock_selection, lock_session, parse_id, AppState, CommandResult, NodeIdString};
use crate::events::SelectionChanged;

/// A main component as listed in the Assets panel.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct ComponentInfo {
    pub id: NodeIdString,
    pub name: String,
    pub w: f64,
    pub h: f64,
    pub instance_count: u32,
}

/// All main components in document (depth-first) order.
pub fn components_of(graph: &SceneGraph) -> Vec<ComponentInfo> {
    graph
        .subtree_ids(graph.root())
        .into_iter()
        .filter_map(|id| graph.get(id).filter(|d| d.is_component && d.kind == NodeKind::Frame))
        .map(|d| ComponentInfo {
            id: format_id(d.id),
            name: d.name.clone(),
            w: d.w,
            h: d.h,
            instance_count: graph.instances_of(d.id).len() as u32,
        })
        .collect()
}

/// Drops unknown ids, the root, and ids with a selected ancestor; returns the rest in paint order.
fn top_level(graph: &SceneGraph, ids: &[NodeId]) -> Vec<NodeId> {
    let wanted: std::collections::HashSet<NodeId> = ids.iter().copied().filter(|i| *i != graph.root() && graph.contains(*i)).collect();
    graph
        .subtree_ids(graph.root())
        .into_iter()
        .filter(|id| wanted.contains(id))
        .filter(|id| {
            let mut cur = graph.parent(*id);
            while let Some(p) = cur {
                if wanted.contains(&p) {
                    return false;
                }
                cur = graph.parent(p);
            }
            true
        })
        .collect()
}

/// Makes the selection a component. A single frame is marked in place; anything else is wrapped
/// in a new frame named "Component" that covers the selection's bounds. Returns the op and the
/// component's id.
pub fn build_create_component(graph: &SceneGraph, ids: &[NodeId]) -> Result<(Op, NodeId), String> {
    let tops = top_level(graph, ids);
    let Some(&first) = tops.first() else { return Err("select something to turn into a component".into()) };
    if let [only] = tops[..] {
        let d = graph.get(only).expect("exists");
        if d.is_component {
            return Err("the selection is already a component".into());
        }
        if d.kind == NodeKind::Frame {
            let props = PropPatch { is_component: Some(true), ..Default::default() };
            return Ok((Op::SetProps { id: only, props }, only));
        }
    }

    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for id in &tops {
        let (x, y, w, h) = graph.world_bounds(*id).expect("exists");
        x0 = x0.min(x);
        y0 = y0.min(y);
        x1 = x1.max(x + w);
        y1 = y1.max(y + h);
    }
    let first_parent = graph.parent(first).expect("non-root has a parent");
    let common = tops.iter().all(|t| graph.parent(*t) == Some(first_parent));
    let (parent, index) = if common {
        let idx = tops.iter().filter_map(|t| graph.children(first_parent).iter().position(|c| c == t)).min().unwrap_or(0);
        (first_parent, idx)
    } else {
        (graph.root(), graph.children(graph.root()).len())
    };
    let (ox, oy) = graph.world_origin(parent).unwrap_or((0.0, 0.0));
    let id = new_node_id();
    let mut frame = NodeData::new(id, NodeKind::Frame, x0 - ox, y0 - oy, (x1 - x0).max(1.0), (y1 - y0).max(1.0));
    frame.name = "Component".into();
    frame.is_component = true;
    let mut ops = vec![Op::Create { node: frame, parent, index }];
    ops.extend(tops.iter().enumerate().map(|(i, t)| Op::Reparent { id: *t, new_parent: id, index: i }));
    Ok((Op::Batch(ops), id))
}

/// Creates an instance of `component` with its top-left corner at world `(x, y)`. Without
/// `parent` it goes into the frame under the point, or the page root when that frame is the
/// component itself (or would otherwise make the instance contain itself).
pub fn build_create_instance(
    graph: &SceneGraph,
    component: NodeId,
    (x, y): (f64, f64),
    parent: Option<NodeId>,
) -> Result<(Op, NodeId), String> {
    if !graph.get(component).is_some_and(|d| d.is_component) {
        return Err("not a main component".into());
    }
    let explicit = parent.filter(|p| graph.contains(*p));
    let parent = match explicit {
        Some(p) => p,
        None => {
            let p = crate::editing::frame_at(graph, x, y).unwrap_or(graph.root());
            if graph.instance_cycle(component, p) { graph.root() } else { p }
        }
    };
    let (ox, oy) = graph.world_origin(parent).unwrap_or((0.0, 0.0));
    let index = graph.children(parent).len();
    let (ops, id) = create_instance_ops(graph, component, parent, index, (x - ox, y - oy), new_node_id)
        .map_err(|e| format!("cannot create the instance: {e:?}"))?;
    Ok((Op::Batch(ops), id))
}

/// Re-syncs every instance of `component`. `None` when nothing would change.
pub fn build_update_instances(graph: &SceneGraph, component: NodeId) -> Result<Option<Op>, String> {
    if !graph.get(component).is_some_and(|d| d.is_component) {
        return Err("not a main component".into());
    }
    let ops = update_instances_ops(graph, component, new_node_id);
    Ok((!ops.is_empty()).then_some(Op::Batch(ops)))
}

/// Turns the instance `id` into a plain frame.
pub fn build_detach(graph: &SceneGraph, id: NodeId) -> Result<Op, String> {
    let ops = detach_ops(graph, id);
    if ops.is_empty() {
        return Err("not an instance".into());
    }
    Ok(Op::Batch(ops))
}

fn select(app: &AppHandle, state: &State<'_, AppState>, ids: Vec<NodeIdString>) {
    *lock_selection(state) = ids.clone();
    let _ = SelectionChanged { selected_ids: ids }.emit(app);
}

fn with_graph<T>(state: &State<'_, AppState>, f: impl FnOnce(&SceneGraph) -> CommandResult<T>) -> CommandResult<T> {
    let guard = lock_session(state);
    let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
    f(&session.graph)
}

/// Turns `ids` (default: the selection) into a main component and selects it.
#[tauri::command]
#[specta::specta]
pub fn create_component(app: AppHandle, state: State<'_, AppState>, ids: Option<Vec<NodeIdString>>) -> CommandResult<NodeIdString> {
    let ids = match ids {
        Some(v) => v,
        None => lock_selection(&state).clone(),
    };
    let ids = ids.iter().map(|s| parse_id(s)).collect::<CommandResult<Vec<_>>>()?;
    let (op, id) = with_graph(&state, |g| build_create_component(g, &ids).map_err(failed))?;
    let id = format_id(id);
    apply_edit(&app, &state, op, vec![id.clone()])?;
    select(&app, &state, vec![id.clone()]);
    Ok(id)
}

/// Creates an instance of a component with its top-left corner at world `(x, y)` and selects it.
#[tauri::command]
#[specta::specta]
pub fn create_instance(app: AppHandle, state: State<'_, AppState>, component_id: NodeIdString, x: f64, y: f64) -> CommandResult<NodeIdString> {
    let component = parse_id(&component_id)?;
    let (op, id) = with_graph(&state, |g| build_create_instance(g, component, (x, y), None).map_err(failed))?;
    let id = format_id(id);
    apply_edit(&app, &state, op, vec![id.clone()])?;
    select(&app, &state, vec![id.clone()]);
    Ok(id)
}

/// Re-syncs all instances of a component from the main component, keeping overridden properties.
#[tauri::command]
#[specta::specta]
pub fn update_instances(app: AppHandle, state: State<'_, AppState>, component_id: NodeIdString) -> CommandResult<()> {
    let component = parse_id(&component_id)?;
    match with_graph(&state, |g| build_update_instances(g, component).map_err(failed))? {
        Some(op) => apply_edit(&app, &state, op, vec![component_id]),
        None => Ok(()),
    }
}

/// Turns an instance into a normal frame.
#[tauri::command]
#[specta::specta]
pub fn detach_instance(app: AppHandle, state: State<'_, AppState>, id: NodeIdString) -> CommandResult<()> {
    let node = parse_id(&id)?;
    let op = with_graph(&state, |g| build_detach(g, node).map_err(failed))?;
    apply_edit(&app, &state, op, vec![id])
}

/// The main components of the open document.
#[tauri::command]
#[specta::specta]
pub fn list_components(state: State<'_, AppState>) -> Vec<ComponentInfo> {
    lock_session(&state).as_ref().map(|s| components_of(&s.graph)).unwrap_or_default()
}

/// Selects the main component of an instance and returns its id.
#[tauri::command]
#[specta::specta]
pub fn go_to_main(app: AppHandle, state: State<'_, AppState>, instance_id: NodeIdString) -> CommandResult<NodeIdString> {
    let node = parse_id(&instance_id)?;
    let main = with_graph(&state, |g| {
        let c = g.get(node).and_then(|d| d.component).ok_or_else(|| failed("not an instance"))?;
        g.get(c).filter(|d| d.is_component).map(|_| c).ok_or_else(|| failed("the main component no longer exists"))
    })?;
    let main = format_id(main);
    select(&app, &state, vec![main.clone()]);
    Ok(main)
}

#[cfg(test)]
mod tests {
    use super::*;
    use stratum_core::document::{new_document_dir_name, Session};

    fn session() -> (Session, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("stratum-components-{}-{}", std::process::id(), new_document_dir_name()));
        (Session::create(&dir, |_| {}).unwrap(), dir)
    }

    fn add(s: &mut Session, kind: NodeKind, parent: NodeId, rect: (f64, f64, f64, f64)) -> NodeId {
        let id = new_node_id();
        let node = NodeData::new(id, kind, rect.0, rect.1, rect.2, rect.3);
        let index = s.graph.children(parent).len();
        s.apply(Op::Create { node, parent, index }).unwrap();
        id
    }

    #[test]
    fn create_component_marks_a_frame_or_wraps_the_selection_and_undoes() {
        let (mut s, dir) = session();
        let root = s.graph.root();
        let frame = add(&mut s, NodeKind::Frame, root, (0.0, 0.0, 50.0, 50.0));
        let (op, id) = build_create_component(&s.graph, &[frame]).unwrap();
        assert_eq!(id, frame);
        s.apply(op).unwrap();
        assert!(s.graph.get(frame).unwrap().is_component);
        assert!(build_create_component(&s.graph, &[frame]).is_err(), "already a component");
        assert!(s.undo());
        assert!(!s.graph.get(frame).unwrap().is_component);

        let a = add(&mut s, NodeKind::Rectangle, root, (100.0, 100.0, 20.0, 20.0));
        let b = add(&mut s, NodeKind::Ellipse, root, (150.0, 130.0, 30.0, 10.0));
        let (op, wrapper) = build_create_component(&s.graph, &[a, b]).unwrap();
        s.apply(op).unwrap();
        let w = s.graph.get(wrapper).unwrap();
        assert_eq!((w.name.as_str(), w.is_component, w.x, w.y, w.w, w.h), ("Component", true, 100.0, 100.0, 80.0, 40.0));
        assert_eq!(s.graph.children(wrapper), &[a, b]);
        assert_eq!(s.graph.world_bounds(b).unwrap(), (150.0, 130.0, 30.0, 10.0));
        assert!(build_create_component(&s.graph, &[]).is_err());
        assert_eq!(components_of(&s.graph).len(), 1);
        assert!(s.undo());
        assert!(!s.graph.contains(wrapper));
        assert_eq!(s.graph.parent(a), Some(root));
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn instance_update_detach_and_go_to_main_work_through_the_session() {
        let (mut s, dir) = session();
        let root = s.graph.root();
        let main = add(&mut s, NodeKind::Frame, root, (0.0, 0.0, 60.0, 60.0));
        let rect = add(&mut s, NodeKind::Rectangle, main, (5.0, 5.0, 10.0, 10.0));
        s.apply(build_create_component(&s.graph, &[main]).unwrap().0).unwrap();

        // Dropping on the component itself falls back to the page root.
        let (op, inst) = build_create_instance(&s.graph, main, (30.0, 30.0), None).unwrap();
        s.apply(op).unwrap();
        assert_eq!(s.graph.parent(inst), Some(root));
        assert_eq!(components_of(&s.graph)[0].instance_count, 1);
        assert!(build_create_instance(&s.graph, main, (0.0, 0.0), Some(main)).is_err());
        assert!(build_create_instance(&s.graph, rect, (0.0, 0.0), None).is_err());

        assert_eq!(build_update_instances(&s.graph, main).unwrap(), None);
        let red = vec![stratum_core::scene::Paint::Solid(stratum_core::scene::Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 })];
        s.apply(Op::SetProps { id: rect, props: PropPatch { fills: Some(red.clone()), ..Default::default() } }).unwrap();
        s.apply(build_update_instances(&s.graph, main).unwrap().unwrap()).unwrap();
        let copy = s.graph.children(inst)[0];
        assert_eq!(s.graph.get(copy).unwrap().fills, red);
        assert!(s.undo());
        assert!(s.graph.get(copy).unwrap().fills.is_empty());
        assert!(s.redo());

        s.apply(build_detach(&s.graph, inst).unwrap()).unwrap();
        assert_eq!(s.graph.get(inst).unwrap().kind, NodeKind::Frame);
        assert!(build_detach(&s.graph, inst).is_err());
        assert!(s.undo());
        assert_eq!(s.graph.get(inst).unwrap().component, Some(main));

        s.delete(&[main]).unwrap();
        assert_eq!(s.graph.get(inst).unwrap().kind, NodeKind::Frame);
        assert!(s.undo());
        assert_eq!(s.graph.get(inst).unwrap().component, Some(main));
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }
}
