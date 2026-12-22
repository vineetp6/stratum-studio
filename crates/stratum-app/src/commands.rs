//! Command_Layer skeleton: typed Tauri commands exposed to the frontend.
//!
//! Every command is a stub that returns `CommandError::NotImplemented` until the
//! feature that owns it lands. Signatures use plain serializable types so the
//! generated TypeScript bindings stay stable while `stratum-core` evolves.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use serde::{Deserialize, Serialize};
use specta::Type;
use stratum_core::document::{new_document_dir_name, Session};
use stratum_core::scene::{NodeId, Op, PropPatch};
use stratum_core::store::SaveError;
use tauri::{AppHandle, Manager, State};
use tauri_specta::Event;

use crate::editing::{self, ActiveGesture, GestureFeedback, GestureStart, GestureUpdate, NodeBounds};
use crate::events::{GpuUnavailable, SaveFailed, SceneChanged, SelectionChanged};

/// Identifier of a node, as a string on the wire.
pub type NodeIdString = String;

#[derive(Debug, thiserror::Error, Serialize, Type)]
#[serde(tag = "type", content = "message")]
pub enum CommandError {
    #[error("command `{0}` is not implemented yet")]
    NotImplemented(String),
    #[error("{0}")]
    Failed(String),
}

pub type CommandResult<T> = Result<T, CommandError>;

/// Camera state sent by the frontend.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type)]
pub struct ViewportState {
    pub pan_x: f64,
    pub pan_y: f64,
    pub zoom: f64,
}

/// A partial property update for a node, as a JSON-encoded object.
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct PropsPatch {
    pub node_id: NodeIdString,
    pub json: String,
}

/// Returns the version of `stratum-core`.
#[tauri::command]
#[specta::specta]
pub fn core_version() -> String {
    stratum_core::version().to_string()
}

/// Returns the GPU startup failure, if any, so the frontend can show its banner even if
/// it missed the gpu-unavailable event.
#[tauri::command]
#[specta::specta]
pub fn gpu_status(render: State<'_, crate::render::RenderState>) -> Option<GpuUnavailable> {
    render.gpu_error.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// Application state: the currently open document, if any.
#[derive(Default)]
pub struct AppState {
    pub session: Mutex<Option<Session>>,
    /// Selected node ids. Lock order: `session` before `selection`.
    pub selection: Mutex<Vec<NodeIdString>>,
    /// The gesture in progress, if any. Lock order: `session`, then `gesture`, then `selection`.
    pub gesture: Mutex<Option<ActiveGesture>>,
    /// Text node being edited in the overlay editor. The renderer skips it so the text is
    /// not drawn twice, and Edit > Undo/Redo go to the editor instead of the document.
    pub editing_text: Mutex<Option<NodeId>>,
}

pub(crate) fn failed(e: impl std::fmt::Display) -> CommandError {
    CommandError::Failed(e.to_string())
}

pub(crate) fn lock_session<'a>(state: &'a State<'_, AppState>) -> MutexGuard<'a, Option<Session>> {
    state.session.lock().unwrap_or_else(|p| p.into_inner())
}

pub(crate) fn lock_selection<'a>(state: &'a State<'_, AppState>) -> MutexGuard<'a, Vec<NodeIdString>> {
    state.selection.lock().unwrap_or_else(|p| p.into_inner())
}

pub(crate) fn format_id(id: NodeId) -> NodeIdString {
    format!("{:032x}", id.0)
}

pub(crate) fn parse_id(s: &str) -> CommandResult<NodeId> {
    u128::from_str_radix(s, 16).map(NodeId).map_err(|_| failed(format!("invalid node id `{s}`")))
}

/// Drops selected ids that no longer exist. Returns the new selection if it changed.
fn prune_selection(state: &State<'_, AppState>, graph: &stratum_core::scene::SceneGraph) -> Option<Vec<NodeIdString>> {
    let mut sel = lock_selection(state);
    let before = sel.len();
    sel.retain(|s| parse_id(s).map(|id| graph.contains(id)).unwrap_or(false));
    (sel.len() != before).then(|| sel.clone())
}

/// Shared edit path for commands that apply one `Op` to the open document: applies it
/// (recording history and autosave), prunes the selection, emits `scene-changed` (and
/// `selection-changed` if needed) and redraws. Later edit commands should use this.
pub(crate) fn apply_edit(
    app: &AppHandle,
    state: &State<'_, AppState>,
    op: Op,
    changed_ids: Vec<NodeIdString>,
) -> CommandResult<()> {
    let pruned = {
        let mut guard = lock_session(state);
        let session = guard.as_mut().ok_or_else(|| failed("no document is open"))?;
        session.apply(op).map_err(failed)?;
        prune_selection(state, &session.graph)
    };
    let _ = SceneChanged { changed_ids }.emit(app);
    if let Some(selected_ids) = pruned {
        let _ = SelectionChanged { selected_ids }.emit(app);
    }
    crate::render::redraw(app);
    Ok(())
}

/// Directory for a new app-managed document.
fn new_document_dir(app: &AppHandle) -> CommandResult<PathBuf> {
    let base = app.path().app_data_dir().map_err(failed)?;
    Ok(base.join("documents").join(new_document_dir_name()))
}

/// Autosave failure handler: reports the failed save to the frontend.
fn save_failed_handler(app: &AppHandle) -> impl Fn(&SaveError) + Send + 'static {
    let app = app.clone();
    move |e| {
        let _ = SaveFailed { message: e.to_string() }.emit(&app);
    }
}

fn announce_scene_changed(app: &AppHandle, session: &Session) {
    let _ = SceneChanged { changed_ids: vec![format!("{:032x}", session.graph.root().0)] }.emit(app);
}

/// Replaces the open document. The previous session is dropped after the new one exists,
/// which also flushes its pending autosave writes.
fn install(app: &AppHandle, state: &State<'_, AppState>, session: Session) {
    announce_scene_changed(app, &session);
    lock_selection(state).clear();
    *state.gesture.lock().unwrap_or_else(|p| p.into_inner()) = None;
    let _ = SelectionChanged { selected_ids: Vec::new() }.emit(app);
    crate::render::attach_document(app, &session);
    let old = lock_session(state).replace(session);
    drop(old);
}

/// File that marks a document directory.
const DOCUMENT_FILE: &str = stratum_core::document::STORE_FILE;

/// The most recently modified document directory under `documents_dir`, if any.
pub(crate) fn most_recent_document(documents_dir: &std::path::Path) -> Option<PathBuf> {
    std::fs::read_dir(documents_dir)
        .ok()?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter_map(|dir| {
            let modified = std::fs::metadata(dir.join(DOCUMENT_FILE)).and_then(|m| m.modified()).ok()?;
            Some((modified, dir))
        })
        .max_by_key(|(modified, _)| *modified)
        .map(|(_, dir)| dir)
}

/// Opens the most recent document from the app data directory, or creates a new one when
/// none exists or the latest cannot be opened. Called once during setup.
pub fn open_startup_document(app: &AppHandle) -> CommandResult<()> {
    let state = app.state::<AppState>();
    let documents = app.path().app_data_dir().map_err(failed)?.join("documents");
    if let Some(dir) = most_recent_document(&documents) {
        if let Ok(session) = Session::open(dir, save_failed_handler(app)) {
            install(app, &state, session);
            return Ok(());
        }
    }
    let session = Session::create(new_document_dir(app)?, save_failed_handler(app)).map_err(failed)?;
    install(app, &state, session);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn new_document(app: AppHandle, state: State<'_, AppState>) -> CommandResult<()> {
    let dir = new_document_dir(&app)?;
    let session = Session::create(dir, save_failed_handler(&app)).map_err(failed)?;
    install(&app, &state, session);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn open_document(app: AppHandle, state: State<'_, AppState>, path: String) -> CommandResult<()> {
    let session = Session::open(path, save_failed_handler(&app)).map_err(failed)?;
    install(&app, &state, session);
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn export_stratum(state: State<'_, AppState>, path: String) -> CommandResult<()> {
    let guard = lock_session(&state);
    let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
    session.export_stratum(path).map_err(failed)?;
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn import_stratum(app: AppHandle, state: State<'_, AppState>, path: String) -> CommandResult<()> {
    let dir = new_document_dir(&app)?;
    let session = Session::import_stratum(path, dir, save_failed_handler(&app)).map_err(failed)?;
    install(&app, &state, session);
    Ok(())
}

/// Starts a move, resize or marquee gesture. Move and resize act on the current selection and
/// fail (changing nothing) if a selected node is locked. A gesture left open is finished first.
#[tauri::command]
#[specta::specta]
pub fn begin_gesture(app: AppHandle, state: State<'_, AppState>, start: GestureStart) -> CommandResult<()> {
    let mut guard = lock_session(&state);
    let session = guard.as_mut().ok_or_else(|| failed("no document is open"))?;
    let mut gesture = state.gesture.lock().unwrap_or_else(|p| p.into_inner());
    if gesture.take().is_some() {
        editing::end_gesture(session);
    }
    let selection = lock_selection(&state).clone();
    let active = editing::begin_gesture(session, &selection, start)?;
    // An Alt-drag move works on the copies: they become the selection.
    let copies = match (&active, start) {
        (editing::ActiveGesture::Move(_, ids), GestureStart::Move { duplicate: true }) => Some(ids.clone()),
        _ => None,
    };
    *gesture = Some(active);
    drop(gesture);
    if let Some(selected_ids) = copies {
        let mut changed_ids = selected_ids.clone();
        changed_ids.push(format!("{:032x}", session.graph.root().0));
        *lock_selection(&state) = selected_ids.clone();
        drop(guard);
        let _ = SceneChanged { changed_ids }.emit(&app);
        let _ = SelectionChanged { selected_ids }.emit(&app);
        crate::render::redraw(&app);
    }
    Ok(())
}

/// Offset of the copies made by [duplicate_selection], in world units.
const DUPLICATE_OFFSET: (f64, f64) = (10.0, 10.0);

/// Duplicates the selection (with subtrees) 10 world units down and right as one undo entry,
/// and selects the copies. Does nothing with an empty selection.
#[tauri::command]
#[specta::specta]
pub fn duplicate_selection(app: AppHandle, state: State<'_, AppState>) -> CommandResult<()> {
    let selected_ids: Vec<NodeIdString> = {
        let mut guard = lock_session(&state);
        let session = guard.as_mut().ok_or_else(|| failed("no document is open"))?;
        let ids = lock_selection(&state).iter().map(|s| parse_id(s)).collect::<CommandResult<Vec<_>>>()?;
        let copies = session.duplicate(&ids, DUPLICATE_OFFSET).map_err(failed)?;
        if copies.is_empty() {
            return Ok(());
        }
        copies.into_iter().map(format_id).collect()
    };
    *lock_selection(&state) = selected_ids.clone();
    let mut changed_ids = selected_ids.clone();
    changed_ids.push(format!("{:032x}", lock_session(&state).as_ref().map_or(0, |s| s.graph.root().0)));
    let _ = SceneChanged { changed_ids }.emit(&app);
    let _ = SelectionChanged { selected_ids }.emit(&app);
    crate::render::redraw(&app);
    Ok(())
}

/// Applies one pointer update to the open gesture and returns what to draw (guides, marquee).
#[tauri::command]
#[specta::specta]
pub fn update_gesture(
    app: AppHandle,
    state: State<'_, AppState>,
    update: GestureUpdate,
) -> CommandResult<GestureFeedback> {
    let (feedback, selection_changed) = {
        let mut guard = lock_session(&state);
        let session = guard.as_mut().ok_or_else(|| failed("no document is open"))?;
        let gesture = state.gesture.lock().unwrap_or_else(|p| p.into_inner());
        let active = gesture.as_ref().ok_or_else(|| failed("no gesture in progress"))?;
        let fb = editing::update_gesture(session, active, update)?;
        let changed = match &fb.selection {
            Some(ids) => {
                let mut sel = lock_selection(&state);
                (*sel != *ids).then(|| {
                    *sel = ids.clone();
                    ids.clone()
                })
            }
            None => None,
        };
        (fb, changed)
    };
    if !feedback.changed_ids.is_empty() {
        let _ = SceneChanged { changed_ids: feedback.changed_ids.clone() }.emit(&app);
        crate::render::redraw(&app);
    }
    if let Some(selected_ids) = selection_changed {
        let _ = SelectionChanged { selected_ids }.emit(&app);
    }
    Ok(feedback)
}

/// Finishes the open gesture. All its edits become one undo entry.
#[tauri::command]
#[specta::specta]
pub fn end_gesture(state: State<'_, AppState>) -> CommandResult<()> {
    let mut guard = lock_session(&state);
    let Some(session) = guard.as_mut() else { return Ok(()) };
    let mut gesture = state.gesture.lock().unwrap_or_else(|p| p.into_inner());
    if gesture.take().is_some() {
        editing::end_gesture(session);
    }
    Ok(())
}

/// Creates a node of `kind` (`frame`, `rectangle`, `ellipse`, `text`, `line`, `arrow`,
/// `polygon` or `star`) whose world-space rectangle is `(x, y, w, h)`. For `line` and `arrow`
/// the signs of `w` and `h` give the drag direction (the start point is `(x, y)`). Without `parent` it goes into the frame under `(x, y)`, else
/// the page root. The new node becomes the selection.
#[tauri::command]
#[specta::specta]
pub fn create_node(
    app: AppHandle,
    state: State<'_, AppState>,
    kind: String,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    parent: Option<NodeIdString>,
) -> CommandResult<NodeIdString> {
    let kind = editing::parse_kind(&kind).ok_or_else(|| failed(format!("unknown node kind `{kind}`")))?;
    let parent = parent.as_deref().map(parse_id).transpose()?;
    let (op, id) = {
        let guard = lock_session(&state);
        let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
        editing::build_create(&session.graph, kind, (x, y, w, h), parent)
    };
    let id = format_id(id);
    apply_edit(&app, &state, op, vec![id.clone()])?;
    *lock_selection(&state) = vec![id.clone()];
    let _ = SelectionChanged { selected_ids: vec![id.clone()] }.emit(&app);
    Ok(id)
}

/// Creates a vector node from path commands in world coordinates (see
/// `editing::build_create_vector`) as one undoable edit and selects it. `stroke` and `fill` are
/// `#rrggbb` or `#rrggbbaa` colours; `stroke_width` defaults to 2. Without `parent` the node goes
/// into the frame under the path start, else the page root.
#[tauri::command]
#[specta::specta]
pub fn create_vector(
    app: AppHandle,
    state: State<'_, AppState>,
    segments: Vec<editing::PathSegment>,
    closed: bool,
    stroke: Option<String>,
    stroke_width: Option<f64>,
    fill: Option<String>,
    parent: Option<NodeIdString>,
) -> CommandResult<NodeIdString> {
    let parent = parent.as_deref().map(parse_id).transpose()?;
    let width = stroke_width.unwrap_or(stratum_core::shape::DEFAULT_LINE_WIDTH);
    if !width.is_finite() || width < 0.0 {
        return Err(failed("`stroke_width` must be non-negative"));
    }
    let stroke = stroke
        .as_deref()
        .map(|c| crate::inspector::parse_hex(c).map(|c| stratum_core::scene::Stroke { paint: stratum_core::scene::Paint::Solid(c), width }))
        .transpose()?;
    let fill = fill.as_deref().map(|c| crate::inspector::parse_hex(c).map(stratum_core::scene::Paint::Solid)).transpose()?;
    let (op, id) = {
        let guard = lock_session(&state);
        let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
        editing::build_create_vector(&session.graph, &segments, closed, stroke, fill, parent)?
    };
    let id = format_id(id);
    apply_edit(&app, &state, op, vec![id.clone()])?;
    *lock_selection(&state) = vec![id.clone()];
    let _ = SelectionChanged { selected_ids: vec![id.clone()] }.emit(&app);
    Ok(id)
}

/// Deletes the nodes and their descendants.
#[tauri::command]
#[specta::specta]
pub fn delete_nodes(app: AppHandle, state: State<'_, AppState>, ids: Vec<NodeIdString>) -> CommandResult<()> {
    let ids = ids.iter().map(|s| parse_id(s)).collect::<CommandResult<Vec<_>>>()?;
    let op = {
        let guard = lock_session(&state);
        let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
        editing::build_delete(&session.graph, &ids)
    };
    match op {
        Some(op) => apply_edit(&app, &state, op, ids.into_iter().map(format_id).collect()),
        None => Ok(()),
    }
}

/// World-space bounds of the selected nodes, for drawing selection handles.
#[tauri::command]
#[specta::specta]
pub fn selection_bounds(state: State<'_, AppState>) -> Vec<NodeBounds> {
    let guard = lock_session(&state);
    let Some(session) = guard.as_ref() else { return Vec::new() };
    let sel = lock_selection(&state).clone();
    editing::bounds_of(&session.graph, &sel)
}

/// Builds the op for a set of property patches. Supported keys: `name`, `x`, `y`, `w`, `h`,
/// `opacity`, `corner_radius`, `text` (string, text nodes), `point_count`, `inner_ratio`, `visible`, `locked`, `fills`, `strokes` (wire format in
/// `inspector.rs`). Anything else is rejected.
pub(crate) fn props_op(patches: &[PropsPatch]) -> CommandResult<Op> {
    let mut ops = Vec::with_capacity(patches.len());
    for p in patches {
        let id = parse_id(&p.node_id)?;
        let v: serde_json::Value = serde_json::from_str(&p.json).map_err(failed)?;
        let obj = v.as_object().ok_or_else(|| failed("props patch must be a JSON object"))?;
        let mut patch = PropPatch::default();
        let num = |k: &str, v: &serde_json::Value| v.as_f64().ok_or_else(|| failed(format!("`{k}` must be a number")));
        let flag = |k: &str, v: &serde_json::Value| v.as_bool().ok_or_else(|| failed(format!("`{k}` must be a boolean")));
        for (k, v) in obj {
            match k.as_str() {
                "name" => patch.name = Some(v.as_str().ok_or_else(|| failed("`name` must be a string"))?.to_string()),
                "x" => patch.x = Some(num(k, v)?),
                "y" => patch.y = Some(num(k, v)?),
                "w" => patch.w = Some(num(k, v)?),
                "h" => patch.h = Some(num(k, v)?),
                "opacity" => patch.opacity = Some(num(k, v)?),
                "corner_radius" => patch.corner_radius = Some(num(k, v)?),
                "point_count" => {
                    let n = num(k, v)?;
                    let (lo, hi) = (f64::from(stratum_core::shape::MIN_POINTS), f64::from(stratum_core::shape::MAX_POINTS));
                    if n.fract() != 0.0 || !(lo..=hi).contains(&n) {
                        return Err(failed(format!("`point_count` must be an integer from {lo} to {hi}")));
                    }
                    patch.point_count = Some(n as u32);
                }
                "inner_ratio" => {
                    let n = num(k, v)?;
                    if !(n > 0.0 && n < 1.0) {
                        return Err(failed("`inner_ratio` must be between 0 and 1"));
                    }
                    patch.inner_ratio = Some(n);
                }
                "visible" => patch.visible = Some(flag(k, v)?),
                "locked" => patch.locked = Some(flag(k, v)?),
                "fills" => patch.fills = Some(crate::inspector::parse_fills(v)?),
                "strokes" => patch.strokes = Some(crate::inspector::parse_strokes(v)?),
                other => return Err(failed(format!("unsupported property `{other}`"))),
            }
        }
        ops.push(Op::SetProps { id, props: patch });
    }
    Ok(Op::Batch(ops))
}

/// Like `props_op`, and also accepts `text` (a string) for text nodes. The node is fitted to the
/// new content (see `editing::apply_text_string`), and an empty string deletes the node.
pub(crate) fn props_op_in(graph: &stratum_core::scene::SceneGraph, patches: &[PropsPatch]) -> CommandResult<Op> {
    let mut ops = Vec::with_capacity(patches.len());
    for p in patches {
        let mut v: serde_json::Value = serde_json::from_str(&p.json).map_err(failed)?;
        let text = v.as_object_mut().and_then(|o| o.remove("text"));
        let mut style = serde_json::Map::new();
        if let Some(o) = v.as_object_mut() {
            for k in editing::TEXT_STYLE_KEYS {
                if let Some(val) = o.remove(*k) {
                    style.insert((*k).to_string(), val);
                }
            }
        }
        if text.is_none() && style.is_empty() {
            ops.push(props_op(std::slice::from_ref(p))?);
            continue;
        }
        let string = match &text {
            Some(t) => Some(t.as_str().ok_or_else(|| failed("`text` must be a string"))?),
            None => None,
        };
        let id = parse_id(&p.node_id)?;
        if string == Some("") {
            if graph.get(id).map(|n| n.kind) != Some(stratum_core::scene::NodeKind::Text) {
                return Err(failed("`text` is only valid for text nodes"));
            }
            match stratum_core::scene::delete_with_cleanup(graph, &[id]) {
                Op::Batch(b) => ops.extend(b),
                other => ops.push(other),
            }
            continue;
        }
        let rest = PropsPatch { node_id: p.node_id.clone(), json: v.to_string() };
        let Some(Op::SetProps { mut props, .. }) = (match props_op(&[rest])? {
            Op::Batch(mut b) => b.pop(),
            other => Some(other),
        }) else {
            return Err(failed("invalid props patch"));
        };
        editing::apply_text_edit(graph, id, string, &style, &mut props)?;
        ops.push(Op::SetProps { id, props });
    }
    Ok(Op::Batch(ops))
}
#[tauri::command]
#[specta::specta]
pub fn set_props(app: AppHandle, state: State<'_, AppState>, patches: Vec<PropsPatch>) -> CommandResult<()> {
    if patches.is_empty() {
        return Ok(());
    }
    let op = {
        let guard = lock_session(&state);
        let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
        props_op_in(&session.graph, &patches)?
    };
    let changed = patches.iter().map(|p| p.node_id.clone()).collect();
    apply_edit(&app, &state, op, changed)
}

#[tauri::command]
#[specta::specta]
pub fn reparent(
    app: AppHandle,
    state: State<'_, AppState>,
    id: NodeIdString,
    new_parent: NodeIdString,
    index: u32,
) -> CommandResult<()> {
    let op = Op::Reparent { id: parse_id(&id)?, new_parent: parse_id(&new_parent)?, index: index as usize };
    apply_edit(&app, &state, op, vec![id, new_parent])
}

/// `index` is the node's position among its siblings after it is removed from its old slot.
#[tauri::command]
#[specta::specta]
pub fn reorder(app: AppHandle, state: State<'_, AppState>, id: NodeIdString, index: u32) -> CommandResult<()> {
    let op = Op::Reorder { id: parse_id(&id)?, index: index as usize };
    apply_edit(&app, &state, op, vec![id])
}

/// Runs `f` (an undo or redo) on the open document and announces the change. An empty
/// stack is a no-op.
fn history_step(app: &AppHandle, state: &State<'_, AppState>, f: impl FnOnce(&mut Session) -> bool) -> CommandResult<()> {
    let (done, root, pruned) = {
        let mut guard = lock_session(state);
        let session = guard.as_mut().ok_or_else(|| failed("no document is open"))?;
        let done = f(session);
        let pruned = if done { prune_selection(state, &session.graph) } else { None };
        (done, format_id(session.graph.root()), pruned)
    };
    if done {
        let _ = SceneChanged { changed_ids: vec![root] }.emit(app);
        if let Some(selected_ids) = pruned {
            let _ = SelectionChanged { selected_ids }.emit(app);
        }
        crate::render::redraw(app);
    }
    Ok(())
}

#[tauri::command]
#[specta::specta]
pub fn undo(app: AppHandle, state: State<'_, AppState>) -> CommandResult<()> {
    history_step(&app, &state, Session::undo)
}

#[tauri::command]
#[specta::specta]
pub fn redo(app: AppHandle, state: State<'_, AppState>) -> CommandResult<()> {
    history_step(&app, &state, Session::redo)
}

/// Sets the camera used for rendering.
#[tauri::command]
#[specta::specta]
pub fn set_viewport(
    app: AppHandle,
    render: State<'_, crate::render::RenderState>,
    viewport: ViewportState,
) -> CommandResult<()> {
    if ![viewport.pan_x, viewport.pan_y, viewport.zoom].iter().all(|v| v.is_finite()) {
        return Err(failed("viewport values must be finite"));
    }
    render.view.lock().unwrap_or_else(|p| p.into_inner()).0 = editing::to_viewport(viewport);
    crate::render::redraw(&app);
    Ok(())
}

/// Reports the canvas size in CSS pixels and the device pixel ratio. Resizes the render
/// target to the matching pixel size and redraws.
#[tauri::command]
#[specta::specta]
pub fn set_canvas_size(app: AppHandle, width: f64, height: f64, dpr: f64) -> CommandResult<()> {
    crate::render::set_canvas_size(&app, width, height, dpr);
    Ok(())
}

/// Returns the newest rendered frame (8-byte header of little-endian width and height,
/// then RGBA8 rows), or an empty body if none is pending.
#[tauri::command]
#[specta::specta]
pub fn take_frame(render: State<'_, crate::render::RenderState>) -> tauri::ipc::Response {
    let frame = render.latest.lock().unwrap_or_else(|p| p.into_inner()).take();
    tauri::ipc::Response::new(frame.map(|f| crate::render::encode_frame(&f)).unwrap_or_default())
}

/// Computes and applies the viewport that shows every node on a canvas of the given size.
#[tauri::command]
#[specta::specta]
pub fn zoom_to_fit(
    app: AppHandle,
    state: State<'_, AppState>,
    render: State<'_, crate::render::RenderState>,
    screen_w: f64,
    screen_h: f64,
) -> CommandResult<ViewportState> {
    let v = {
        let guard = lock_session(&state);
        let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
        editing::fit_viewport(&session.graph, screen_w, screen_h)
    };
    render.view.lock().unwrap_or_else(|p| p.into_inner()).0 = editing::to_viewport(v);
    crate::render::redraw(&app);
    Ok(v)
}

#[tauri::command]
#[specta::specta]
pub fn import_image(app: AppHandle, state: State<'_, AppState>, path: String) -> CommandResult<NodeIdString> {
    let mut guard = lock_session(&state);
    let session = guard.as_mut().ok_or_else(|| failed("no document is open"))?;
    let id = session.import_image(path).map_err(failed)?;
    let id = format!("{:032x}", id.0);
    let _ = SceneChanged { changed_ids: vec![id.clone()] }.emit(&app);
    Ok(id)
}

#[cfg(test)]
mod startup_tests {
    use super::most_recent_document;
    use std::time::{Duration, SystemTime};

    fn make_doc(base: &std::path::Path, name: &str, age_secs: u64) {
        let dir = base.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let f = std::fs::File::create(dir.join(super::DOCUMENT_FILE)).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(age_secs)).unwrap();
    }

    #[test]
    fn picks_newest_document_or_none() {
        let base = std::env::temp_dir().join(format!("stratum-startup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        assert!(most_recent_document(&base).is_none());
        std::fs::create_dir_all(base.join("empty-dir")).unwrap();
        assert!(most_recent_document(&base).is_none());
        make_doc(&base, "old", 100);
        make_doc(&base, "new", 10);
        assert_eq!(most_recent_document(&base).unwrap(), base.join("new"));
        let _ = std::fs::remove_dir_all(&base);
    }
}
