//! Binding node properties to variables.
//!
//! A node keeps `bindings` (property name to variable id) and also carries the resolved value in
//! its normal fields, so rendering never looks a variable up. Changing a variable value, the
//! active mode or the bindings rewrites the affected nodes in the same batch, so each edit is one
//! undo step. Resolution ops always carry the node's bindings explicitly; that keeps the core from
//! treating them as manual edits that detach the binding.
//!
//! Bindable properties: `fill` and `stroke` (colour, first paint), `opacity` (0 to 1),
//! `corner_radius` (at least 0), `width` and `height` (at least 1), `visible` and `text`
//! (text nodes). Out-of-range numbers are clamped to those ranges when they are written.

use std::collections::BTreeMap;

use stratum_core::scene::{check_binding, NodeData, NodeId, NodeKind, Op, Paint, PropPatch, SceneGraph, Stroke, VarValue, Variables};
use tauri::{AppHandle, State};

use crate::commands::{apply_edit, failed, lock_session, parse_id, AppState, CommandResult, NodeIdString};
use crate::editing::apply_text_string;

/// The patch that writes the resolved value of every binding in `bindings` into `d` and records
/// `bindings` on the node. `None` when the node already has these values and bindings.
fn binding_patch(graph: &SceneGraph, d: &NodeData, bindings: &BTreeMap<String, String>, vars: &Variables) -> Option<PropPatch> {
    let mut p = PropPatch::default();
    let value = |prop: &str| bindings.get(prop).and_then(|v| vars.resolved_value(v));
    if let Some(VarValue::Color(c)) = value("fill") {
        let mut fills = d.fills.clone();
        match fills.first_mut() {
            Some(first) => *first = Paint::Solid(*c),
            None => fills.push(Paint::Solid(*c)),
        }
        p.fills = Some(fills);
    }
    if let Some(VarValue::Color(c)) = value("stroke") {
        let mut strokes = d.strokes.clone();
        match strokes.first_mut() {
            Some(first) => first.paint = Paint::Solid(*c),
            None => strokes.push(Stroke { paint: Paint::Solid(*c), width: 1.0 }),
        }
        p.strokes = Some(strokes);
    }
    if let Some(VarValue::Number(n)) = value("opacity") {
        p.opacity = Some(n.clamp(0.0, 1.0));
    }
    if let Some(VarValue::Number(n)) = value("corner_radius") {
        p.corner_radius = Some(n.max(0.0));
    }
    let size = |prop: &str| match value(prop) {
        Some(VarValue::Number(n)) => Some(n.max(1.0)),
        _ => None,
    };
    let (w, h) = (size("width"), size("height"));
    p.w = w;
    p.h = h;
    if let Some(VarValue::Bool(b)) = value("visible") {
        p.visible = Some(*b);
    }
    if let (Some(VarValue::Str(s)), NodeKind::Text) = (value("text"), d.kind) {
        // Refits the node to the new string (and the width set above); a bound size wins after.
        if apply_text_string(graph, d.id, s, &mut p).is_ok() {
            p.w = w.or(p.w);
            p.h = h.or(p.h);
        }
    }
    // Keep only what differs from the node.
    p.fills = p.fills.filter(|v| *v != d.fills);
    p.strokes = p.strokes.filter(|v| *v != d.strokes);
    p.opacity = p.opacity.filter(|v| *v != d.opacity);
    p.corner_radius = p.corner_radius.filter(|v| *v != d.corner_radius);
    p.w = p.w.filter(|v| *v != d.w);
    p.h = p.h.filter(|v| *v != d.h);
    p.visible = p.visible.filter(|v| *v != d.visible);
    p.text = p.text.filter(|v| *v != d.text);
    if p == PropPatch::default() && *bindings == d.bindings {
        return None;
    }
    p.bindings = Some(bindings.clone());
    // Resolving is not a local edit of an instance, so it must not mark overrides.
    if d.source.is_some() || d.component.is_some() {
        p.overrides = Some(d.overrides.clone());
    }
    Some(p)
}

/// Ops that write the resolved values of `vars` into every bound node of `graph`.
pub fn resolve_with(graph: &SceneGraph, vars: &Variables) -> Vec<Op> {
    graph
        .subtree_ids(graph.root())
        .into_iter()
        .filter_map(|id| {
            let d = graph.get(id).filter(|d| !d.bindings.is_empty())?;
            binding_patch(graph, d, &d.bindings, vars).map(|props| Op::SetProps { id, props })
        })
        .collect()
}

/// Ops that write the resolved value of every binding (under each collection's active mode)
/// into the bound nodes. Nodes that already match are skipped.
pub fn resolve_bindings_ops(graph: &SceneGraph) -> Vec<Op> {
    resolve_with(graph, graph.variables())
}

/// If `op` replaces the root's variables, a batch of `op` followed by the ops that resolve the
/// bound nodes against the new variables; otherwise `op` unchanged.
pub(crate) fn with_resolution(graph: &SceneGraph, op: Op) -> Op {
    let Op::SetProps { props, .. } = &op else { return op };
    let Some(vars) = &props.variables else { return op };
    let mut ops = resolve_with(graph, vars);
    if ops.is_empty() {
        return op;
    }
    ops.insert(0, op);
    Op::Batch(ops)
}

/// Ops that remove every binding to one of `variables`, keeping the nodes' current values.
pub(crate) fn unbind_ops(graph: &SceneGraph, variables: &[&str]) -> Vec<Op> {
    let mut ops = Vec::new();
    for id in graph.subtree_ids(graph.root()) {
        let d = graph.get(id).expect("listed node exists");
        let mut kept = d.bindings.clone();
        kept.retain(|_, v| !variables.contains(&v.as_str()));
        if kept.len() != d.bindings.len() {
            ops.push(Op::SetProps { id, props: PropPatch { bindings: Some(kept), ..Default::default() } });
        }
    }
    ops
}

/// Binds `property` of each node to `variable` and writes the resolved value, as one batch.
pub fn build_bind_variable(graph: &SceneGraph, ids: &[NodeId], property: &str, variable: &str) -> Result<Option<Op>, String> {
    let mut ops = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for &id in ids.iter().filter(|n| seen.insert(**n)) {
        let d = graph.get(id).ok_or("the node does not exist")?;
        if id == graph.root() {
            return Err("the page cannot be bound to a variable".into());
        }
        check_binding(graph.variables(), d.kind, property, variable)?;
        let mut bindings = d.bindings.clone();
        bindings.insert(property.to_string(), variable.to_string());
        if let Some(props) = binding_patch(graph, d, &bindings, graph.variables()) {
            ops.push(Op::SetProps { id, props });
        }
    }
    Ok((!ops.is_empty()).then_some(Op::Batch(ops)))
}

/// Removes the binding of `property` from each node, keeping the current value.
pub fn build_unbind_variable(graph: &SceneGraph, ids: &[NodeId], property: &str) -> Result<Option<Op>, String> {
    let mut ops = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for &id in ids.iter().filter(|n| seen.insert(**n)) {
        let d = graph.get(id).ok_or("the node does not exist")?;
        if d.bindings.contains_key(property) {
            let mut bindings = d.bindings.clone();
            bindings.remove(property);
            ops.push(Op::SetProps { id, props: PropPatch { bindings: Some(bindings), ..Default::default() } });
        }
    }
    Ok((!ops.is_empty()).then_some(Op::Batch(ops)))
}

fn parse_ids(ids: &[NodeIdString]) -> CommandResult<Vec<NodeId>> {
    ids.iter().map(|s| parse_id(s)).collect()
}

fn run(app: &AppHandle, state: &State<'_, AppState>, build: impl FnOnce(&SceneGraph) -> Result<Option<Op>, String>) -> CommandResult<()> {
    let op = {
        let guard = lock_session(state);
        let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
        build(&session.graph).map_err(failed)?
    };
    let Some(op) = op else { return Ok(()) };
    let mut ids = Vec::new();
    crate::styles::changed_ids(&op, &mut ids);
    ids.dedup();
    apply_edit(app, state, op, ids)
}

/// Binds a property (`fill`, `stroke`, `opacity`, `corner_radius`, `width`, `height`, `visible`
/// or `text`) of the nodes to a variable of the matching type and applies its current value.
#[tauri::command]
#[specta::specta]
pub fn bind_variable(app: AppHandle, state: State<'_, AppState>, node_ids: Vec<NodeIdString>, property: String, variable_id: String) -> CommandResult<()> {
    let ids = parse_ids(&node_ids)?;
    run(&app, &state, |g| build_bind_variable(g, &ids, &property, &variable_id))
}

/// Removes the binding of a property from the nodes; they keep their current value.
#[tauri::command]
#[specta::specta]
pub fn unbind_variable(app: AppHandle, state: State<'_, AppState>, node_ids: Vec<NodeIdString>, property: String) -> CommandResult<()> {
    let ids = parse_ids(&node_ids)?;
    run(&app, &state, |g| build_unbind_variable(g, &ids, &property))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{format_id, props_op_in, PropsPatch};
    use crate::variables::{
        build_add_mode, build_create_collection, build_create_variable, build_delete_collection, build_delete_mode, build_delete_variable,
        build_set_active_mode, build_set_variable_value,
    };
    use stratum_core::document::{new_document_dir_name, new_node_id, Session};
    use stratum_core::scene::{Rgba, TextAlign, TextProps, VarKind};

    fn session() -> (Session, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("stratum-bindings-{}-{}", std::process::id(), new_document_dir_name()));
        (Session::create(&dir, |_| {}).unwrap(), dir)
    }

    fn node(s: &mut Session, kind: NodeKind, w: f64) -> NodeId {
        let id = new_node_id();
        let mut d = NodeData::new(id, kind, 0.0, 0.0, w, 20.0);
        if kind == NodeKind::Text {
            d.text = Some(TextProps {
                string: "hi".into(),
                family: "Noto Sans".into(),
                size: 16.0,
                weight: 400,
                line_height: 1.2,
                letter_spacing: 0.0,
                align: TextAlign::Left,
                auto_width: true,
            });
        }
        let root = s.graph.root();
        let index = s.graph.children(root).len();
        s.apply(Op::Create { node: d, parent: root, index }).unwrap();
        id
    }

    /// A collection with Light (active) and Dark modes and one variable of `kind`, holding
    /// `light` and `dark`.
    fn var(s: &mut Session, name: &str, kind: VarKind, light: VarValue, dark: VarValue) -> (String, String, String, String) {
        let existing = s.graph.variables().collections.first().map(|c| c.id.clone());
        let (c, light_id, dark_id) = match existing {
            Some(c) => {
                let ids = s.graph.variables().collection(&c).unwrap().modes.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
                (c, ids[0].clone(), ids[1].clone())
            }
            None => {
                let (op, c) = build_create_collection(&s.graph, "Theme").unwrap();
                s.apply(op).unwrap();
                let (op, dark) = build_add_mode(&s.graph, &c, "Dark").unwrap();
                s.apply(op).unwrap();
                let light = s.graph.variables().collection(&c).unwrap().modes[0].id.clone();
                (c, light, dark)
            }
        };
        let (op, v) = build_create_variable(&s.graph, &c, name, kind).unwrap();
        s.apply(op).unwrap();
        for (m, val) in [(&light_id, light), (&dark_id, dark)] {
            if let Some(op) = build_set_variable_value(&s.graph, &c, &v, m, val).unwrap() {
                s.apply(op).unwrap();
            }
        }
        (c, v, light_id, dark_id)
    }

    fn rgb(r: f64, g: f64, b: f64) -> Rgba {
        Rgba { r, g, b, a: 1.0 }
    }

    fn bind(s: &mut Session, ids: &[NodeId], prop: &str, var: &str) {
        s.apply(build_bind_variable(&s.graph, ids, prop, var).unwrap().unwrap()).unwrap();
    }

    #[test]
    fn bind_sets_value_and_binding_and_unbind_keeps_the_value() {
        let (mut s, dir) = session();
        let a = node(&mut s, NodeKind::Rectangle, 10.0);
        let (_, v, ..) = var(&mut s, "brand", VarKind::Color, VarValue::Color(rgb(1.0, 0.0, 0.0)), VarValue::Color(rgb(0.0, 0.0, 1.0)));
        bind(&mut s, &[a], "fill", &v);
        let d = s.graph.get(a).unwrap();
        assert_eq!(d.fills, vec![Paint::Solid(rgb(1.0, 0.0, 0.0))]);
        assert_eq!(d.bindings.get("fill"), Some(&v));
        assert!(build_bind_variable(&s.graph, &[a], "fill", &v).unwrap().is_none(), "already bound");

        s.apply(build_unbind_variable(&s.graph, &[a], "fill").unwrap().unwrap()).unwrap();
        let d = s.graph.get(a).unwrap();
        assert_eq!((d.fills.clone(), d.bindings.is_empty()), (vec![Paint::Solid(rgb(1.0, 0.0, 0.0))], true));
        assert!(build_unbind_variable(&s.graph, &[a], "fill").unwrap().is_none());
        assert!(s.undo());
        assert_eq!(s.graph.get(a).unwrap().bindings.get("fill"), Some(&v));
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rejects_mismatched_unknown_and_root_bindings() {
        let (mut s, dir) = session();
        let a = node(&mut s, NodeKind::Rectangle, 10.0);
        let (_, color, ..) = var(&mut s, "c", VarKind::Color, VarValue::Color(rgb(1.0, 0.0, 0.0)), VarValue::Color(rgb(0.0, 0.0, 1.0)));
        let (_, num, ..) = var(&mut s, "n", VarKind::Number, VarValue::Number(0.5), VarValue::Number(1.0));
        let g = &s.graph;
        assert!(build_bind_variable(g, &[a], "opacity", &color).is_err(), "number property, colour variable");
        assert!(build_bind_variable(g, &[a], "fill", &num).is_err(), "colour property, number variable");
        assert!(build_bind_variable(g, &[a], "visible", &num).is_err());
        assert!(build_bind_variable(g, &[a], "colour", &color).is_err(), "unknown property");
        assert!(build_bind_variable(g, &[a], "fill", "nope").is_err(), "unknown variable");
        assert!(build_bind_variable(g, &[a], "text", &color).is_err());
        assert!(build_bind_variable(g, &[g.root()], "opacity", &num).is_err(), "root");
        assert!(g.get(a).unwrap().bindings.is_empty());
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn value_change_propagates_to_all_bound_nodes_in_one_undo() {
        let (mut s, dir) = session();
        let (a, b, c) = (node(&mut s, NodeKind::Rectangle, 10.0), node(&mut s, NodeKind::Rectangle, 10.0), node(&mut s, NodeKind::Rectangle, 10.0));
        let (col, v, light, _) = var(&mut s, "brand", VarKind::Color, VarValue::Color(rgb(1.0, 0.0, 0.0)), VarValue::Color(rgb(0.0, 0.0, 1.0)));
        bind(&mut s, &[a, b], "fill", &v);
        bind(&mut s, &[b], "stroke", &v);
        let green = rgb(0.0, 1.0, 0.0);
        s.apply(build_set_variable_value(&s.graph, &col, &v, &light, VarValue::Color(green)).unwrap().unwrap()).unwrap();
        for n in [a, b] {
            assert_eq!(s.graph.get(n).unwrap().fills, vec![Paint::Solid(green)]);
        }
        assert_eq!(s.graph.get(b).unwrap().strokes[0].paint, Paint::Solid(green));
        assert!(s.graph.get(c).unwrap().fills.is_empty(), "unbound nodes are untouched");
        assert!(s.undo());
        assert_eq!(s.graph.get(a).unwrap().fills, vec![Paint::Solid(rgb(1.0, 0.0, 0.0))]);
        assert_eq!(s.graph.get(b).unwrap().strokes[0].paint, Paint::Solid(rgb(1.0, 0.0, 0.0)));
        assert_eq!(s.graph.get(a).unwrap().bindings.get("fill"), Some(&v), "undo keeps the binding");
        assert!(s.redo());
        assert_eq!(s.graph.get(a).unwrap().fills, vec![Paint::Solid(green)]);
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn switching_the_mode_rewrites_colours_numbers_and_visibility() {
        let (mut s, dir) = session();
        let a = node(&mut s, NodeKind::Rectangle, 10.0);
        let (col, fill, _, dark) = var(&mut s, "bg", VarKind::Color, VarValue::Color(rgb(1.0, 1.0, 1.0)), VarValue::Color(rgb(0.0, 0.0, 0.0)));
        let (_, op, ..) = var(&mut s, "alpha", VarKind::Number, VarValue::Number(1.0), VarValue::Number(0.4));
        let (_, rad, ..) = var(&mut s, "r", VarKind::Number, VarValue::Number(2.0), VarValue::Number(8.0));
        let (_, w, ..) = var(&mut s, "w", VarKind::Number, VarValue::Number(10.0), VarValue::Number(50.0));
        let (_, vis, ..) = var(&mut s, "show", VarKind::Boolean, VarValue::Bool(true), VarValue::Bool(false));
        for (p, v) in [("fill", &fill), ("opacity", &op), ("corner_radius", &rad), ("width", &w), ("visible", &vis)] {
            bind(&mut s, &[a], p, v);
        }
        s.apply(build_set_active_mode(&s.graph, &col, &dark).unwrap().unwrap()).unwrap();
        let d = s.graph.get(a).unwrap();
        assert_eq!(d.fills, vec![Paint::Solid(rgb(0.0, 0.0, 0.0))]);
        assert_eq!((d.opacity, d.corner_radius, d.w, d.visible), (0.4, 8.0, 50.0, false));
        assert_eq!(d.bindings.len(), 5, "switching modes keeps the bindings");
        assert!(s.undo());
        let d = s.graph.get(a).unwrap();
        assert_eq!((d.opacity, d.corner_radius, d.w, d.visible), (1.0, 2.0, 10.0, true));
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn out_of_range_numbers_are_clamped() {
        let (mut s, dir) = session();
        let a = node(&mut s, NodeKind::Rectangle, 10.0);
        let (_, v, ..) = var(&mut s, "n", VarKind::Number, VarValue::Number(7.0), VarValue::Number(-3.0));
        bind(&mut s, &[a], "opacity", &v);
        bind(&mut s, &[a], "width", &v);
        let d = s.graph.get(a).unwrap();
        assert_eq!((d.opacity, d.w), (1.0, 7.0));
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn deleting_a_variable_mode_or_collection_unbinds_keeping_values() {
        let (mut s, dir) = session();
        let a = node(&mut s, NodeKind::Rectangle, 10.0);
        let (col, v, _, dark) = var(&mut s, "n", VarKind::Number, VarValue::Number(0.25), VarValue::Number(0.75));
        let (_, keep, ..) = var(&mut s, "k", VarKind::Number, VarValue::Number(4.0), VarValue::Number(5.0));
        bind(&mut s, &[a], "opacity", &v);
        bind(&mut s, &[a], "corner_radius", &keep);

        s.apply(build_delete_variable(&s.graph, &col, &v).unwrap()).unwrap();
        let d = s.graph.get(a).unwrap();
        assert_eq!((d.opacity, d.bindings.keys().cloned().collect::<Vec<_>>()), (0.25, vec!["corner_radius".to_string()]));
        assert!(s.undo(), "one undo restores the variable and the binding");
        assert_eq!(s.graph.get(a).unwrap().bindings.get("opacity"), Some(&v));
        assert!(s.graph.variables().find_variable(&v).is_some());

        s.apply(build_set_active_mode(&s.graph, &col, &dark).unwrap().unwrap()).unwrap();
        assert_eq!(s.graph.get(a).unwrap().opacity, 0.75);
        // Deleting the active mode falls back to the first mode and re-resolves.
        s.apply(build_delete_mode(&s.graph, &col, &dark).unwrap()).unwrap();
        assert_eq!((s.graph.get(a).unwrap().opacity, s.graph.get(a).unwrap().corner_radius), (0.25, 4.0));

        s.apply(build_delete_collection(&s.graph, &col).unwrap()).unwrap();
        let d = s.graph.get(a).unwrap();
        assert_eq!((d.opacity, d.corner_radius, d.bindings.is_empty()), (0.25, 4.0, true));
        assert!(s.undo());
        assert_eq!(s.graph.get(a).unwrap().bindings.len(), 2);
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn manual_edit_detaches_only_the_edited_property() {
        let (mut s, dir) = session();
        let a = node(&mut s, NodeKind::Rectangle, 10.0);
        let (col, c, light, _) = var(&mut s, "c", VarKind::Color, VarValue::Color(rgb(1.0, 0.0, 0.0)), VarValue::Color(rgb(0.0, 0.0, 1.0)));
        let (_, n, ..) = var(&mut s, "n", VarKind::Number, VarValue::Number(0.5), VarValue::Number(1.0));
        bind(&mut s, &[a], "fill", &c);
        bind(&mut s, &[a], "opacity", &n);
        let set = |s: &mut Session, json: &str| {
            let op = props_op_in(&s.graph, &[PropsPatch { node_id: format_id(a), json: json.into() }]).unwrap();
            s.apply(op).unwrap();
        };
        set(&mut s, r##"{"x":5}"##);
        assert_eq!(s.graph.get(a).unwrap().bindings.len(), 2, "unrelated edits keep bindings");
        set(&mut s, r##"{"opacity":0.5}"##);
        assert_eq!(s.graph.get(a).unwrap().bindings.len(), 2, "same value keeps the binding");
        set(&mut s, r##"{"opacity":0.9}"##);
        let keys: Vec<_> = s.graph.get(a).unwrap().bindings.keys().cloned().collect();
        assert_eq!(keys, vec!["fill".to_string()]);
        assert!(s.undo());
        assert_eq!(s.graph.get(a).unwrap().bindings.len(), 2, "undo restores the binding");
        assert!(s.redo());
        // The detached property no longer follows the variable.
        s.apply(build_set_variable_value(&s.graph, &col, &n, &light, VarValue::Number(0.1)).unwrap().unwrap()).unwrap();
        assert_eq!(s.graph.get(a).unwrap().opacity, 0.9);
        set(&mut s, r##"{"fills":[{"kind":"solid","color":"#123456"}]}"##);
        assert!(s.graph.get(a).unwrap().bindings.is_empty());
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn text_binding_refits_and_manual_text_edit_detaches() {
        let (mut s, dir) = session();
        let t = node(&mut s, NodeKind::Text, 20.0);
        let r = node(&mut s, NodeKind::Rectangle, 10.0);
        let (col, v, light, _) = var(&mut s, "label", VarKind::String, VarValue::Str("a much longer label".into()), VarValue::Str("x".into()));
        assert!(build_bind_variable(&s.graph, &[r], "text", &v).is_err(), "text on a non-text node");
        let w0 = s.graph.get(t).unwrap().w;
        bind(&mut s, &[t], "text", &v);
        let d = s.graph.get(t).unwrap();
        assert_eq!(d.text.as_ref().unwrap().string, "a much longer label");
        assert!(d.w > w0, "auto-width text grows with the string");
        let wide = d.w;
        s.apply(build_set_variable_value(&s.graph, &col, &v, &light, VarValue::Str("ab".into())).unwrap().unwrap()).unwrap();
        let d = s.graph.get(t).unwrap();
        assert_eq!(d.text.as_ref().unwrap().string, "ab");
        assert!(d.w < wide);
        let op = props_op_in(&s.graph, &[PropsPatch { node_id: format_id(t), json: r#"{"text":"manual"}"#.into() }]).unwrap();
        s.apply(op).unwrap();
        assert!(s.graph.get(t).unwrap().bindings.is_empty());
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn duplicate_keeps_bindings_and_info_lists_them() {
        let (mut s, dir) = session();
        let a = node(&mut s, NodeKind::Rectangle, 10.0);
        let (_, v, ..) = var(&mut s, "brand/primary", VarKind::Color, VarValue::Color(rgb(1.0, 0.0, 0.0)), VarValue::Color(rgb(0.0, 0.0, 1.0)));
        bind(&mut s, &[a], "fill", &v);
        let copies = s.duplicate(&[a], (10.0, 10.0)).unwrap();
        assert_eq!(s.graph.get(copies[0]).unwrap().bindings.get("fill"), Some(&v));
        let info = crate::inspector::node_props(s.graph.get(a).unwrap(), s.graph.variables());
        assert_eq!(info.bindings["fill"].variable_id, v);
        assert_eq!(info.bindings["fill"].name, "brand/primary");
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }
}
