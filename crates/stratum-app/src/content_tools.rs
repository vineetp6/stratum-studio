//! Content tools: rename layers, group and ungroup, placeholder text and export of all frames.
//!
//! The logic works on a `SceneGraph` and returns an `Op`, so it is unit tested without Tauri.
//! The commands apply that op as one batch (one undo step) on the current selection.
//!
//! The scene has no "clip contents" switch, so a group is a frame with no fill and no stroke.
//! Like every frame it clips its children to its bounds, which is the union of their bounds
//! at the time of grouping.

use std::path::Path;

use serde::Deserialize;
use specta::Type;
use stratum_core::blob::BlobStore;
use stratum_core::document::new_node_id;
use stratum_core::gesture::is_locked;
use stratum_core::scene::{NodeData, NodeId, NodeKind, Op, PropPatch, SceneGraph};
use tauri::{AppHandle, State};
use tauri_specta::Event;

use crate::commands::{failed, format_id, lock_selection, lock_session, parse_id, AppState, CommandResult, NodeIdString};
use crate::editing::apply_text_string;
use crate::events::{SceneChanged, SelectionChanged};
use crate::export::export_graph_image;

// ---------------------------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------------------------

/// `ids` without the root, unknown ids, duplicates and nodes whose ancestor is also listed,
/// in layer order (depth-first, bottom to top, as in the layers panel).
fn layer_order(g: &SceneGraph, ids: &[NodeId]) -> Vec<NodeId> {
    let mut out = Vec::new();
    let mut stack: Vec<NodeId> = g.children(g.root()).iter().rev().copied().collect();
    while let Some(id) = stack.pop() {
        if ids.contains(&id) {
            out.push(id);
        }
        stack.extend(g.children(id).iter().rev().copied());
    }
    out
}

fn has_listed_ancestor(g: &SceneGraph, ids: &[NodeId], id: NodeId) -> bool {
    let mut cur = g.parent(id);
    while let Some(p) = cur {
        if ids.contains(&p) {
            return true;
        }
        cur = g.parent(p);
    }
    false
}

/// The result of a content tool: the edit to apply, the new selection (if it changes) and
/// the nodes touched.
struct Plan<T> {
    op: Option<Op>,
    select: Option<Vec<NodeId>>,
    changed: Vec<NodeId>,
    value: T,
}

/// Runs `tool` over the selection, applies its op as one history entry and announces the
/// change. A plan without an op is not recorded.
fn run<T>(
    app: &AppHandle,
    state: &State<'_, AppState>,
    tool: impl FnOnce(&SceneGraph, &[NodeId]) -> CommandResult<Plan<T>>,
) -> CommandResult<T> {
    let (value, root, changed, selection) = {
        let mut guard = lock_session(state);
        let session = guard.as_mut().ok_or_else(|| failed("no document is open"))?;
        let ids = lock_selection(state).iter().map(|s| parse_id(s)).collect::<CommandResult<Vec<_>>>()?;
        let plan = tool(&session.graph, &ids)?;
        if let Some(op) = plan.op {
            session.apply(op).map_err(failed)?;
        }
        let mut sel = lock_selection(state);
        let before = sel.clone();
        match plan.select {
            Some(ids) => *sel = ids.into_iter().map(format_id).collect(),
            None => sel.retain(|s| parse_id(s).is_ok_and(|id| session.graph.contains(id))),
        }
        let selection = (*sel != before).then(|| sel.clone());
        (plan.value, format_id(session.graph.root()), plan.changed, selection)
    };
    let mut changed_ids: Vec<NodeIdString> = changed.into_iter().map(format_id).collect();
    changed_ids.push(root);
    let _ = SceneChanged { changed_ids }.emit(app);
    if let Some(selected_ids) = selection {
        let _ = SelectionChanged { selected_ids }.emit(app);
    }
    crate::render::redraw(app);
    Ok(value)
}

// ---------------------------------------------------------------------------------------------
// Rename
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Deserialize, Type)]
#[serde(tag = "type")]
pub enum RenameMode {
    /// Replaces every occurrence of `find` (plain text, not a pattern).
    Replace { find: String, replace: String, case_sensitive: bool },
    Prefix { prefix: String },
    Suffix { suffix: String },
    /// Names the layers `pattern` with `{n}` replaced by `start`, `start + 1`, ... in layer order.
    Number { pattern: String, start: u32 },
}

fn chars_eq_ci(a: char, b: char) -> bool {
    a == b || a.to_lowercase().eq(b.to_lowercase())
}

fn replace_all(s: &str, find: &str, with: &str, case_sensitive: bool) -> String {
    if case_sensitive {
        return s.replace(find, with);
    }
    let hay: Vec<char> = s.chars().collect();
    let needle: Vec<char> = find.chars().collect();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < hay.len() {
        if i + needle.len() <= hay.len() && (0..needle.len()).all(|j| chars_eq_ci(hay[i + j], needle[j])) {
            out.push_str(with);
            i += needle.len();
        } else {
            out.push(hay[i]);
            i += 1;
        }
    }
    out
}

/// A batch renaming the nodes of `ids` (in layer order) as `mode` says. Nodes whose name does
/// not change get no op. Fails, changing nothing, if any new name would be empty.
/// Returns the batch and the number of renamed nodes.
pub fn rename_ops(g: &SceneGraph, ids: &[NodeId], mode: &RenameMode) -> CommandResult<(Op, u32)> {
    if let RenameMode::Replace { find, .. } = mode {
        if find.is_empty() {
            return Err(failed("enter the text to find"));
        }
    }
    let ordered: Vec<NodeId> = layer_order(g, ids);
    let mut ops = Vec::new();
    for (i, id) in ordered.iter().enumerate() {
        let old = &g.get(*id).expect("listed ids exist").name;
        let new = match mode {
            RenameMode::Replace { find, replace, case_sensitive } => replace_all(old, find, replace, *case_sensitive),
            RenameMode::Prefix { prefix } => format!("{prefix}{old}"),
            RenameMode::Suffix { suffix } => format!("{old}{suffix}"),
            RenameMode::Number { pattern, start } => pattern.replace("{n}", &(u64::from(*start) + i as u64).to_string()),
        };
        if new.trim().is_empty() {
            return Err(failed("a layer name cannot be empty"));
        }
        if &new != old {
            ops.push(Op::SetProps { id: *id, props: PropPatch { name: Some(new), ..Default::default() } });
        }
    }
    let count = ops.len() as u32;
    Ok((Op::Batch(ops), count))
}

/// Renames the selected layers. Returns how many names changed.
#[tauri::command]
#[specta::specta]
pub fn rename_layers(app: AppHandle, state: State<'_, AppState>, mode: RenameMode) -> CommandResult<u32> {
    run(&app, &state, |g, ids| {
        if layer_order(g, ids).is_empty() {
            return Err(failed("select at least one layer"));
        }
        let (op, count) = rename_ops(g, ids, &mode)?;
        let changed = match &op {
            Op::Batch(ops) => ops.iter().filter_map(|o| if let Op::SetProps { id, .. } = o { Some(*id) } else { None }).collect(),
            _ => Vec::new(),
        };
        Ok(Plan { op: (count > 0).then_some(op), select: None, changed, value: count })
    })
}

// ---------------------------------------------------------------------------------------------
// Group and ungroup
// ---------------------------------------------------------------------------------------------

/// Wraps `ids` (which must share a parent) in a new frame named "Group" that has no fill or
/// stroke and the union bounds of the nodes. The frame takes the place of the topmost node;
/// the children keep their relative order and world positions. Returns the op and the frame.
pub fn group_ops(g: &SceneGraph, ids: &[NodeId]) -> CommandResult<(Op, NodeId)> {
    let nodes: Vec<NodeId> = layer_order(g, ids).into_iter().filter(|n| !has_listed_ancestor(g, ids, *n)).collect();
    if nodes.is_empty() {
        return Err(failed("select at least one layer to group"));
    }
    let parent = g.parent(nodes[0]).expect("non-root node has a parent");
    if nodes.iter().any(|n| g.parent(*n) != Some(parent)) {
        return Err(failed("the selected layers must have the same parent to be grouped"));
    }
    if nodes.iter().any(|n| is_locked(g, *n)) {
        return Err(failed("locked layers cannot be grouped"));
    }
    let mut indices: Vec<(usize, NodeId)> =
        nodes.iter().map(|n| (g.children(parent).iter().position(|c| c == n).expect("child listed"), *n)).collect();
    indices.sort_by_key(|(i, _)| *i);
    let top = indices.last().expect("not empty").0;

    let (mut x0, mut y0, mut x1, mut y1) = (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for n in &nodes {
        let (x, y, w, h) = g.world_bounds(*n).expect("exists");
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + w), y1.max(y + h));
    }
    let (px, py) = g.world_origin(parent).expect("exists");
    let id = new_node_id();
    let mut frame = NodeData::new(id, NodeKind::Frame, x0 - px, y0 - py, x1 - x0, y1 - y0);
    frame.name = "Group".into();
    // Created above the topmost node; once every member has moved inside, it sits where that
    // node was.
    let mut ops = vec![Op::Create { node: frame, parent, index: top + 1 }];
    for (k, (_, n)) in indices.iter().enumerate() {
        ops.push(Op::Reparent { id: *n, new_parent: id, index: k });
    }
    Ok((Op::Batch(ops), id))
}

/// Groups the selection into a frame and selects the frame.
#[tauri::command]
#[specta::specta]
pub fn group_selection(app: AppHandle, state: State<'_, AppState>) -> CommandResult<()> {
    run(&app, &state, |g, ids| {
        let (op, frame) = group_ops(g, ids)?;
        Ok(Plan { op: Some(op), select: Some(vec![frame]), changed: vec![frame], value: () })
    })
}

/// Dissolves each plain frame (not a component, instance or locked) of `ids`: its children move
/// into the frame's parent at the frame's position, keeping their world positions, and the frame
/// is deleted. Returns the op and the moved children.
pub fn ungroup_ops(g: &SceneGraph, ids: &[NodeId]) -> CommandResult<(Op, Vec<NodeId>)> {
    let frames: Vec<NodeId> = layer_order(g, ids)
        .into_iter()
        .filter(|f| {
            let d = g.get(*f).expect("exists");
            d.kind == NodeKind::Frame && !d.is_component && !is_locked(g, *f)
        })
        .collect();
    if frames.is_empty() {
        return Err(failed("select a frame to ungroup"));
    }
    // Apply each step to a copy so that later indices see the earlier moves.
    let mut work = g.clone();
    let mut ops = Vec::new();
    let mut moved = Vec::new();
    for f in &frames {
        let parent = work.parent(*f).expect("non-root node has a parent");
        let at = work.children(parent).iter().position(|c| c == f).expect("child listed");
        for (k, c) in work.children(*f).to_vec().into_iter().enumerate() {
            let op = Op::Reparent { id: c, new_parent: parent, index: at + k };
            work.apply(op.clone()).map_err(|e| failed(format!("{e:?}")))?;
            ops.push(op);
            moved.push(c);
        }
    }
    match stratum_core::scene::delete_with_cleanup(&work, &frames) {
        Op::Batch(del) => ops.extend(del),
        op => ops.push(op),
    }
    moved.retain(|c| !frames.contains(c));
    Ok((Op::Batch(ops), moved))
}

/// Ungroups the selected frames and selects their children.
#[tauri::command]
#[specta::specta]
pub fn ungroup_selection(app: AppHandle, state: State<'_, AppState>) -> CommandResult<()> {
    run(&app, &state, |g, ids| {
        let (op, moved) = ungroup_ops(g, ids)?;
        Ok(Plan { op: Some(op), select: Some(moved.clone()), changed: moved, value: () })
    })
}

// ---------------------------------------------------------------------------------------------
// Placeholder text
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Type)]
#[serde(rename_all = "lowercase")]
pub enum PlaceholderKind {
    Sentence,
    Paragraph,
    Name,
    Number,
}

const WORDS: &[&str] = &[
    "lorem", "ipsum", "dolor", "sit", "amet", "consectetur", "adipiscing", "elit", "sed", "do", "eiusmod", "tempor",
    "incididunt", "ut", "labore", "et", "dolore", "magna", "aliqua", "enim", "minim", "veniam", "quis", "nostrud",
];
const FIRST_NAMES: &[&str] = &["Ava", "Liam", "Noah", "Mia", "Ethan", "Zoe", "Lucas", "Nora", "Omar", "Priya", "Sofia", "Kai"];
const LAST_NAMES: &[&str] = &["Smith", "Chen", "Garcia", "Patel", "Novak", "Kim", "Silva", "Brown", "Haddad", "Rossi"];
const PARAGRAPH_SENTENCES: [usize; 3] = [9, 6, 11];

fn sentence(start: usize, words: usize) -> String {
    let mut s = String::new();
    for k in 0..words {
        let w = WORDS[(start + k) % WORDS.len()];
        if k == 0 {
            let mut cs = w.chars();
            s.extend(cs.next().map(|c| c.to_ascii_uppercase()));
            s.push_str(cs.as_str());
        } else {
            s.push(' ');
            s.push_str(w);
        }
    }
    s.push('.');
    s
}

/// The placeholder for the `n`th text node. Depends only on the arguments.
pub fn placeholder_text(kind: PlaceholderKind, seed: u32, n: usize) -> String {
    let k = seed as usize + n;
    match kind {
        PlaceholderKind::Sentence => sentence(k * 5, 8),
        PlaceholderKind::Paragraph => {
            let mut at = k * 5;
            let mut parts = Vec::new();
            for len in PARAGRAPH_SENTENCES {
                parts.push(sentence(at, len));
                at += len;
            }
            parts.join(" ")
        }
        PlaceholderKind::Name => format!("{} {}", FIRST_NAMES[k % FIRST_NAMES.len()], LAST_NAMES[(k * 3 + 1) % LAST_NAMES.len()]),
        PlaceholderKind::Number => (100 + (k * 7919) % 9900).to_string(),
    }
}

/// A batch setting the text of every unlocked text node of `ids` (in layer order) and refitting
/// its size. Returns the batch and the changed nodes.
pub fn placeholder_ops(g: &SceneGraph, ids: &[NodeId], kind: PlaceholderKind, seed: u32) -> CommandResult<(Op, Vec<NodeId>)> {
    let texts: Vec<NodeId> =
        layer_order(g, ids).into_iter().filter(|n| g.get(*n).is_some_and(|d| d.kind == NodeKind::Text) && !is_locked(g, *n)).collect();
    if texts.is_empty() {
        return Err(failed("select at least one unlocked text layer"));
    }
    let mut ops = Vec::new();
    for (i, id) in texts.iter().enumerate() {
        let mut patch = PropPatch::default();
        apply_text_string(g, *id, &placeholder_text(kind, seed, i), &mut patch)?;
        ops.push(Op::SetProps { id: *id, props: patch });
    }
    Ok((Op::Batch(ops), texts))
}

/// Fills the selected text layers with deterministic placeholder text. Returns how many changed.
#[tauri::command]
#[specta::specta]
pub fn fill_placeholder_text(
    app: AppHandle,
    state: State<'_, AppState>,
    kind: PlaceholderKind,
    seed: Option<u32>,
) -> CommandResult<u32> {
    run(&app, &state, |g, ids| {
        let (op, changed) = placeholder_ops(g, ids, kind, seed.unwrap_or(0))?;
        let value = changed.len() as u32;
        Ok(Plan { op: Some(op), select: None, changed, value })
    })
}

// ---------------------------------------------------------------------------------------------
// Export all frames
// ---------------------------------------------------------------------------------------------

/// Largest export scale accepted.
const MAX_SCALE: f64 = 16.0;

/// A file-name stem from a layer name: characters Windows forbids become `_`, trailing dots and
/// spaces go, reserved device names get a `_` suffix, and an empty result becomes "Frame".
pub fn sanitize_file_stem(name: &str) -> String {
    let cleaned: String =
        name.chars().map(|c| if c.is_control() || "\\/:*?\"<>|".contains(c) { '_' } else { c }).take(100).collect();
    let cleaned = cleaned.trim().trim_end_matches('.').trim_end().to_string();
    if cleaned.is_empty() {
        return "Frame".into();
    }
    let base = cleaned.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || ((base.starts_with("COM") || base.starts_with("LPT")) && base.len() == 4 && base.as_bytes()[3].is_ascii_digit());
    if reserved {
        format!("{cleaned}_")
    } else {
        cleaned
    }
}

/// File names `<name>@<scale>x.png` for `names`: sanitised and made unique (ignoring case) by
/// appending ` 2`, ` 3`, ... to repeated names.
pub fn export_file_names(names: &[String], scale: f64) -> Vec<String> {
    let mut used = std::collections::HashSet::new();
    names
        .iter()
        .map(|n| {
            let stem = sanitize_file_stem(n);
            let mut candidate = format!("{stem}@{scale}x.png");
            let mut k = 2;
            while !used.insert(candidate.to_lowercase()) {
                candidate = format!("{stem} {k}@{scale}x.png");
                k += 1;
            }
            candidate
        })
        .collect()
}

/// Writes every top-level frame as a PNG into `folder` (created if missing). Returns the count.
pub fn export_frames_to_folder(graph: &SceneGraph, blobs: Option<BlobStore>, folder: &Path, scale: f64) -> CommandResult<u32> {
    if !(scale.is_finite() && scale > 0.0 && scale <= MAX_SCALE) {
        return Err(failed(format!("scale must be greater than 0 and at most {MAX_SCALE}")));
    }
    let frames: Vec<NodeId> =
        graph.children(graph.root()).iter().copied().filter(|f| graph.get(*f).is_some_and(|d| d.kind == NodeKind::Frame)).collect();
    if frames.is_empty() {
        return Err(failed("there are no top-level frames to export"));
    }
    std::fs::create_dir_all(folder).map_err(failed)?;
    let names: Vec<String> = frames.iter().map(|f| graph.get(*f).expect("exists").name.clone()).collect();
    for (frame, file) in frames.iter().zip(export_file_names(&names, scale)) {
        export_graph_image(graph, blobs.clone(), &folder.join(file), "png", scale, None, Some(vec![format_id(*frame)]))?;
    }
    Ok(frames.len() as u32)
}

/// Exports every top-level frame as `<name>@<scale>x.png` into `folder`. Returns how many files
/// were written. Fails if no GPU is available. Rendering runs off the UI thread.
#[tauri::command]
#[specta::specta]
pub async fn export_all_frames(app: AppHandle, state: State<'_, AppState>, folder: String, scale: f64) -> CommandResult<u32> {
    crate::export::ensure_gpu(&app)?;
    let (graph, blobs) = {
        let guard = lock_session(&state);
        let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
        (session.graph.clone(), session.blobs().clone())
    };
    tauri::async_runtime::spawn_blocking(move || export_frames_to_folder(&graph, Some(blobs), Path::new(&folder), scale))
        .await
        .map_err(failed)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editing::{build_create, fonts};
    use stratum_core::document::{new_document_dir_name, Session};

    fn session() -> (Session, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("stratum-content-{}-{}", std::process::id(), new_document_dir_name()));
        (Session::create(&dir, |_| {}).unwrap(), dir)
    }

    fn add(s: &mut Session, id: u128, kind: NodeKind, parent: u128, name: &str, rect: (f64, f64, f64, f64)) {
        let mut n = NodeData::new(NodeId(id), kind, rect.0, rect.1, rect.2, rect.3);
        n.name = name.into();
        let index = s.graph.children(NodeId(parent)).len();
        s.apply(Op::Create { node: n, parent: NodeId(parent), index }).unwrap();
    }

    fn ids(v: &[u128]) -> Vec<NodeId> {
        v.iter().map(|i| NodeId(*i)).collect()
    }

    fn names(s: &Session, v: &[u128]) -> Vec<String> {
        v.iter().map(|i| s.graph.get(NodeId(*i)).unwrap().name.clone()).collect()
    }

    fn cleanup(s: Session, dir: std::path::PathBuf) {
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rename_modes_and_one_undo() {
        let (mut s, dir) = session();
        add(&mut s, 1, NodeKind::Rectangle, 0, "Button A", (0.0, 0.0, 10.0, 10.0));
        add(&mut s, 2, NodeKind::Rectangle, 0, "button B", (0.0, 0.0, 10.0, 10.0));
        add(&mut s, 3, NodeKind::Rectangle, 0, "Card", (0.0, 0.0, 10.0, 10.0));
        // Selection order differs from layer order; numbering follows layer order.
        let sel = ids(&[3, 1, 2]);
        let before = s.history.undo_entries().len();

        let replace = |cs| RenameMode::Replace { find: "button".into(), replace: "Btn".into(), case_sensitive: cs };
        let (op, n) = rename_ops(&s.graph, &sel, &replace(false)).unwrap();
        assert_eq!(n, 2);
        s.apply(op).unwrap();
        assert_eq!(names(&s, &[1, 2, 3]), ["Btn A", "Btn B", "Card"]);
        assert_eq!(s.history.undo_entries().len(), before + 1);
        assert!(s.undo());
        assert_eq!(names(&s, &[1, 2, 3]), ["Button A", "button B", "Card"]);

        let (_, n) = rename_ops(&s.graph, &sel, &replace(true)).unwrap();
        assert_eq!(n, 1);

        let (op, n) = rename_ops(&s.graph, &sel, &RenameMode::Prefix { prefix: "x-".into() }).unwrap();
        s.apply(op).unwrap();
        assert_eq!(n, 3);
        assert_eq!(names(&s, &[1, 3]), ["x-Button A", "x-Card"]);
        let (op, _) = rename_ops(&s.graph, &sel, &RenameMode::Suffix { suffix: "!".into() }).unwrap();
        s.apply(op).unwrap();
        assert_eq!(names(&s, &[2]), ["x-button B!"]);

        let (op, _) = rename_ops(&s.graph, &sel, &RenameMode::Number { pattern: "Item {n}".into(), start: 5 }).unwrap();
        s.apply(op).unwrap();
        assert_eq!(names(&s, &[1, 2, 3]), ["Item 5", "Item 6", "Item 7"]);
        cleanup(s, dir);
    }

    #[test]
    fn rename_rejects_empty_results_and_empty_find() {
        let (mut s, dir) = session();
        add(&mut s, 1, NodeKind::Rectangle, 0, "A", (0.0, 0.0, 10.0, 10.0));
        add(&mut s, 2, NodeKind::Rectangle, 0, "AB", (0.0, 0.0, 10.0, 10.0));
        let mode = RenameMode::Replace { find: "A".into(), replace: String::new(), case_sensitive: true };
        assert!(rename_ops(&s.graph, &ids(&[1, 2]), &mode).is_err());
        let empty = RenameMode::Replace { find: String::new(), replace: "x".into(), case_sensitive: true };
        assert!(rename_ops(&s.graph, &ids(&[2]), &empty).is_err());
        assert!(rename_ops(&s.graph, &ids(&[2]), &RenameMode::Number { pattern: " ".into(), start: 1 }).is_err());
        cleanup(s, dir);
    }

    #[test]
    fn group_wraps_nodes_preserving_world_positions_and_undoes() {
        let (mut s, dir) = session();
        add(&mut s, 10, NodeKind::Frame, 0, "Page", (100.0, 100.0, 500.0, 500.0));
        add(&mut s, 1, NodeKind::Rectangle, 10, "a", (10.0, 20.0, 30.0, 30.0));
        add(&mut s, 2, NodeKind::Rectangle, 10, "other", (0.0, 0.0, 5.0, 5.0));
        add(&mut s, 3, NodeKind::Rectangle, 10, "b", (100.0, 80.0, 40.0, 20.0));
        let world = |s: &Session, i: u128| s.graph.world_bounds(NodeId(i)).unwrap();
        let (wa, wb) = (world(&s, 1), world(&s, 3));
        let before = s.graph.clone();
        let undo_len = s.history.undo_entries().len();

        let (op, group) = group_ops(&s.graph, &ids(&[3, 1])).unwrap();
        s.apply(op).unwrap();
        assert_eq!(s.history.undo_entries().len(), undo_len + 1);
        let gd = s.graph.get(group).unwrap();
        assert_eq!((gd.name.as_str(), gd.kind), ("Group", NodeKind::Frame));
        assert!(gd.fills.is_empty() && gd.strokes.is_empty());
        assert_eq!(s.graph.world_bounds(group).unwrap(), (110.0, 120.0, 130.0, 80.0));
        assert_eq!((world(&s, 1), world(&s, 3)), (wa, wb));
        assert_eq!(s.graph.children(group), &ids(&[1, 3])[..]);
        // The group sits where the topmost member (index 2) was, after "other".
        assert_eq!(s.graph.children(NodeId(10)), &[NodeId(2), group][..]);

        assert!(s.undo());
        assert_eq!(s.graph, before);
        cleanup(s, dir);
    }

    #[test]
    fn group_requires_one_parent_and_unlocked_nodes() {
        let (mut s, dir) = session();
        add(&mut s, 10, NodeKind::Frame, 0, "F", (0.0, 0.0, 100.0, 100.0));
        add(&mut s, 1, NodeKind::Rectangle, 10, "in", (0.0, 0.0, 5.0, 5.0));
        add(&mut s, 2, NodeKind::Rectangle, 0, "out", (0.0, 0.0, 5.0, 5.0));
        assert!(group_ops(&s.graph, &ids(&[1, 2])).is_err());
        assert!(group_ops(&s.graph, &[]).is_err());
        s.apply(Op::SetProps { id: NodeId(2), props: PropPatch { locked: Some(true), ..Default::default() } }).unwrap();
        assert!(group_ops(&s.graph, &ids(&[2])).is_err());
        cleanup(s, dir);
    }

    #[test]
    fn ungroup_moves_children_up_preserving_positions_and_undoes() {
        let (mut s, dir) = session();
        add(&mut s, 5, NodeKind::Rectangle, 0, "below", (0.0, 0.0, 5.0, 5.0));
        add(&mut s, 10, NodeKind::Frame, 0, "G", (50.0, 60.0, 200.0, 200.0));
        add(&mut s, 1, NodeKind::Rectangle, 10, "a", (10.0, 20.0, 30.0, 30.0));
        add(&mut s, 2, NodeKind::Rectangle, 10, "b", (70.0, 80.0, 30.0, 30.0));
        add(&mut s, 6, NodeKind::Rectangle, 0, "above", (0.0, 0.0, 5.0, 5.0));
        let world = |s: &Session, i: u128| s.graph.world_bounds(NodeId(i)).unwrap();
        let (wa, wb) = (world(&s, 1), world(&s, 2));
        let before = s.graph.clone();

        let (op, moved) = ungroup_ops(&s.graph, &ids(&[10])).unwrap();
        s.apply(op).unwrap();
        assert_eq!(moved, ids(&[1, 2]));
        assert!(!s.graph.contains(NodeId(10)));
        assert_eq!(s.graph.children(s.graph.root()), &ids(&[5, 1, 2, 6])[..]);
        assert_eq!((world(&s, 1), world(&s, 2)), (wa, wb));

        assert!(s.undo());
        assert_eq!(s.graph, before);
        // A rectangle is not ungroupable.
        assert!(ungroup_ops(&s.graph, &ids(&[5])).is_err());
        cleanup(s, dir);
    }

    #[test]
    fn ungroup_skips_components() {
        let (mut s, dir) = session();
        add(&mut s, 10, NodeKind::Frame, 0, "C", (0.0, 0.0, 10.0, 10.0));
        s.apply(Op::SetProps { id: NodeId(10), props: PropPatch { is_component: Some(true), ..Default::default() } }).unwrap();
        assert!(ungroup_ops(&s.graph, &ids(&[10])).is_err());
        cleanup(s, dir);
    }

    #[test]
    fn placeholder_text_is_deterministic_and_refits() {
        for kind in [PlaceholderKind::Sentence, PlaceholderKind::Paragraph, PlaceholderKind::Name, PlaceholderKind::Number] {
            assert_eq!(placeholder_text(kind, 3, 1), placeholder_text(kind, 3, 1));
            assert!(!placeholder_text(kind, 0, 0).is_empty());
        }
        assert_ne!(placeholder_text(PlaceholderKind::Name, 0, 0), placeholder_text(PlaceholderKind::Name, 0, 1));
        assert_ne!(placeholder_text(PlaceholderKind::Sentence, 0, 0), placeholder_text(PlaceholderKind::Sentence, 1, 0));
        assert!(placeholder_text(PlaceholderKind::Number, 7, 2).chars().all(|c| c.is_ascii_digit()));

        let (mut s, dir) = session();
        let mut text_ids = Vec::new();
        for i in 0..2 {
            let (op, id) = build_create(&s.graph, NodeKind::Text, (i as f64 * 300.0, 0.0, 0.0, 0.0), None);
            s.apply(op).unwrap();
            text_ids.push(id);
        }
        add(&mut s, 1, NodeKind::Rectangle, 0, "rect", (0.0, 0.0, 5.0, 5.0));
        let mut sel = text_ids.clone();
        sel.push(NodeId(1));
        let (op, changed) = placeholder_ops(&s.graph, &sel, PlaceholderKind::Sentence, 0).unwrap();
        assert_eq!(changed, text_ids);
        s.apply(op).unwrap();
        for (i, id) in text_ids.iter().enumerate() {
            let d = s.graph.get(*id).unwrap();
            let props = d.text.as_ref().unwrap();
            assert_eq!(props.string, placeholder_text(PlaceholderKind::Sentence, 0, i));
            let (mw, mh) = fonts().measure(props, None);
            assert_eq!((d.w, d.h), (mw.max(1.0), mh), "auto-width text is refitted");
        }
        assert!(s.undo());
        assert_eq!(s.graph.get(text_ids[0]).unwrap().text.as_ref().unwrap().string, "");
        assert!(placeholder_ops(&s.graph, &ids(&[1]), PlaceholderKind::Name, 0).is_err());
        cleanup(s, dir);
    }

    #[test]
    fn export_file_names_are_sanitised_and_unique() {
        let n = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(
            export_file_names(&n(&["Home", "home", "a/b:c", "", "CON", "Home"]), 2.0),
            ["Home@2x.png", "home 2@2x.png", "a_b_c@2x.png", "Frame@2x.png", "CON_@2x.png", "Home 3@2x.png"]
        );
        assert_eq!(export_file_names(&n(&["x"]), 1.5), ["x@1.5x.png"]);
        assert_eq!(sanitize_file_stem("end. "), "end");
    }

    #[test]
    fn export_all_frames_writes_one_png_per_top_level_frame() {
        let (mut s, dir) = session();
        let out = dir.join("out");
        assert!(export_frames_to_folder(&s.graph, None, &out, 1.0).is_err(), "no frames");
        add(&mut s, 1, NodeKind::Frame, 0, "Home", (0.0, 0.0, 40.0, 30.0));
        add(&mut s, 2, NodeKind::Frame, 0, "Home", (100.0, 0.0, 20.0, 20.0));
        add(&mut s, 3, NodeKind::Frame, 1, "Nested", (0.0, 0.0, 5.0, 5.0));
        add(&mut s, 4, NodeKind::Rectangle, 0, "Loose", (0.0, 0.0, 5.0, 5.0));
        assert!(export_frames_to_folder(&s.graph, None, &out, 0.0).is_err());
        if stratum_render::gpu::GpuContext::new_headless().is_err() {
            eprintln!("skipping GPU test: no adapter");
            return cleanup(s, dir);
        }
        let n = export_frames_to_folder(&s.graph, None, &out, 2.0).unwrap();
        assert_eq!(n, 2);
        let mut files: Vec<String> =
            std::fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        files.sort();
        assert_eq!(files, ["Home 2@2x.png", "Home@2x.png"]);
        cleanup(s, dir);
    }
}
