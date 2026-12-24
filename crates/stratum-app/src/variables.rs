//! Variables: collections of named values with one value per mode.
//!
//! The collections live on the scene root (`Variables`). Every command builds the complete new
//! `Variables` value, validates it with `check_variables_shape` and replaces the old one with a
//! single `SetProps` on the root, so each command is one undoable edit. Ids are generated once
//! and never change, so later work can refer to a variable by id across renames and mode edits.
//! Binding nodes to variables is separate (see the node binding task).

use serde::{Deserialize, Serialize};
use specta::Type;
use stratum_core::document::new_node_id;
use stratum_core::scene::{check_variables_shape, Mode, Op, PropPatch, SceneGraph, VarCollection, VarKind, VarValue, Variable, Variables};
use tauri::{AppHandle, State};

use crate::bindings::{unbind_ops, with_resolution};
use crate::commands::{apply_edit, failed, format_id, lock_session, AppState, CommandResult};
use crate::inspector::parse_hex;
use crate::styles::hex8;

/// The type of a variable as sent to and from the frontend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum VariableKind {
    Color,
    Number,
    String,
    Boolean,
}

/// A variable value as sent to and from the frontend. Colours are `#rrggbb` or `#rrggbbaa`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(tag = "type", content = "value", rename_all = "camelCase")]
pub enum VariableValue {
    Color(String),
    Number(f64),
    String(String),
    Boolean(bool),
}

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct ModeInfo {
    pub id: String,
    pub name: String,
}

/// The value of a variable in one mode.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct ModeValueInfo {
    pub mode_id: String,
    pub value: VariableValue,
}

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct VariableInfo {
    pub id: String,
    pub name: String,
    pub kind: VariableKind,
    /// One entry per mode, in the order of the collection's modes.
    pub values: Vec<ModeValueInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct CollectionInfo {
    pub id: String,
    pub name: String,
    pub modes: Vec<ModeInfo>,
    pub active_mode: String,
    pub variables: Vec<VariableInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct VariablesInfo {
    pub collections: Vec<CollectionInfo>,
}

impl From<VariableKind> for VarKind {
    fn from(k: VariableKind) -> Self {
        match k {
            VariableKind::Color => VarKind::Color,
            VariableKind::Number => VarKind::Number,
            VariableKind::String => VarKind::String,
            VariableKind::Boolean => VarKind::Boolean,
        }
    }
}

impl From<VarKind> for VariableKind {
    fn from(k: VarKind) -> Self {
        match k {
            VarKind::Color => VariableKind::Color,
            VarKind::Number => VariableKind::Number,
            VarKind::String => VariableKind::String,
            VarKind::Boolean => VariableKind::Boolean,
        }
    }
}

fn value_info(v: &VarValue) -> VariableValue {
    match v {
        VarValue::Color(c) => VariableValue::Color(hex8(c)),
        VarValue::Number(n) => VariableValue::Number(*n),
        VarValue::Str(s) => VariableValue::String(s.clone()),
        VarValue::Bool(b) => VariableValue::Boolean(*b),
    }
}

fn parse_value(v: &VariableValue) -> CommandResult<VarValue> {
    Ok(match v {
        VariableValue::Color(c) => VarValue::Color(parse_hex(c)?),
        VariableValue::Number(n) => VarValue::Number(*n),
        VariableValue::String(s) => VarValue::Str(s.clone()),
        VariableValue::Boolean(b) => VarValue::Bool(*b),
    })
}

pub(crate) fn variables_info(v: &Variables) -> VariablesInfo {
    VariablesInfo {
        collections: v
            .collections
            .iter()
            .map(|c| CollectionInfo {
                id: c.id.clone(),
                name: c.name.clone(),
                modes: c.modes.iter().map(|m| ModeInfo { id: m.id.clone(), name: m.name.clone() }).collect(),
                active_mode: c.active_mode.clone(),
                variables: c
                    .variables
                    .iter()
                    .map(|var| VariableInfo {
                        id: var.id.clone(),
                        name: var.name.clone(),
                        kind: var.kind.into(),
                        values: c
                            .modes
                            .iter()
                            .filter_map(|m| var.values.get(&m.id).map(|val| ModeValueInfo { mode_id: m.id.clone(), value: value_info(val) }))
                            .collect(),
                    })
                    .collect(),
            })
            .collect(),
    }
}

fn new_id() -> String {
    format_id(new_node_id())
}

fn clean_name(name: &str, what: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err(format!("a {what} needs a name"));
    }
    Ok(n.to_string())
}

/// Runs `f` on a copy of the variables, validates the result and returns the op that replaces
/// the root's variables. `None` when `f` changes nothing.
fn edit(graph: &SceneGraph, f: impl FnOnce(&mut Variables) -> Result<(), String>) -> Result<Option<Op>, String> {
    let mut vars = graph.variables().clone();
    f(&mut vars)?;
    if vars == *graph.variables() {
        return Ok(None);
    }
    check_variables_shape(&vars)?;
    Ok(Some(Op::SetProps { id: graph.root(), props: PropPatch { variables: Some(vars), ..Default::default() } }))
}

/// `ops` followed by `last`; just `last` when `ops` is empty. Unbinding comes first so that undo
/// restores the variables before the bindings that refer to them.
fn batch_after(mut ops: Vec<Op>, last: Op) -> Op {
    if ops.is_empty() {
        return last;
    }
    ops.push(last);
    Op::Batch(ops)
}

fn collection_mut<'a>(vars: &'a mut Variables, id: &str) -> Result<&'a mut VarCollection, String> {
    vars.collections.iter_mut().find(|c| c.id == id).ok_or_else(|| "collection not found".to_string())
}

fn variable_mut<'a>(c: &'a mut VarCollection, id: &str) -> Result<&'a mut Variable, String> {
    c.variables.iter_mut().find(|v| v.id == id).ok_or_else(|| "variable not found".to_string())
}

/// Creates a collection with one mode named "Mode 1" and returns the op and the collection id.
pub fn build_create_collection(graph: &SceneGraph, name: &str) -> Result<(Op, String), String> {
    let id = new_id();
    let name = clean_name(name, "collection")?;
    let mode = Mode { id: new_id(), name: "Mode 1".into() };
    let op = edit(graph, |v| {
        v.collections.push(VarCollection { id: id.clone(), name, active_mode: mode.id.clone(), modes: vec![mode], variables: Vec::new() });
        Ok(())
    })?
    .expect("a new collection changes the variables");
    Ok((op, id))
}

pub fn build_rename_collection(graph: &SceneGraph, id: &str, name: &str) -> Result<Option<Op>, String> {
    let name = clean_name(name, "collection")?;
    edit(graph, |v| {
        collection_mut(v, id)?.name = name;
        Ok(())
    })
}

pub fn build_delete_collection(graph: &SceneGraph, id: &str) -> Result<Op, String> {
    let bound: Vec<&str> = graph.variables().collection(id).map(|c| c.variables.iter().map(|v| v.id.as_str()).collect()).unwrap_or_default();
    let unbind = unbind_ops(graph, &bound);
    let op = edit(graph, |v| {
        let n = v.collections.len();
        v.collections.retain(|c| c.id != id);
        if v.collections.len() == n {
            return Err("collection not found".into());
        }
        Ok(())
    })?
    .expect("deleting a collection changes the variables");
    Ok(batch_after(unbind, op))
}

/// Adds a mode that starts with a copy of the first mode's values; returns the op and the mode id.
pub fn build_add_mode(graph: &SceneGraph, collection: &str, name: &str) -> Result<(Op, String), String> {
    let id = new_id();
    let name = clean_name(name, "mode")?;
    let op = edit(graph, |v| {
        let c = collection_mut(v, collection)?;
        let default = c.modes.first().ok_or("the collection has no mode")?.id.clone();
        for var in &mut c.variables {
            let val = var.values.get(&default).cloned().unwrap_or_else(|| VarValue::default_for(var.kind));
            var.values.insert(id.clone(), val);
        }
        c.modes.push(Mode { id: id.clone(), name });
        Ok(())
    })?
    .expect("a new mode changes the variables");
    Ok((op, id))
}

pub fn build_rename_mode(graph: &SceneGraph, collection: &str, mode: &str, name: &str) -> Result<Option<Op>, String> {
    let name = clean_name(name, "mode")?;
    edit(graph, |v| {
        let m = collection_mut(v, collection)?.modes.iter_mut().find(|m| m.id == mode).ok_or("mode not found")?;
        m.name = name;
        Ok(())
    })
}

/// Deletes a mode and every variable's value for it. The last mode cannot be deleted; deleting
/// the active mode activates the first remaining one.
pub fn build_delete_mode(graph: &SceneGraph, collection: &str, mode: &str) -> Result<Op, String> {
    let op = edit(graph, |v| {
        let c = collection_mut(v, collection)?;
        if !c.modes.iter().any(|m| m.id == mode) {
            return Err("mode not found".into());
        }
        if c.modes.len() == 1 {
            return Err("a collection needs at least one mode".into());
        }
        c.modes.retain(|m| m.id != mode);
        for var in &mut c.variables {
            var.values.remove(mode);
        }
        if c.active_mode == mode {
            c.active_mode = c.modes[0].id.clone();
        }
        Ok(())
    })?
    .expect("deleting a mode changes the variables");
    Ok(with_resolution(graph, op))
}

/// Makes `mode` the active mode of the collection. `None` when it already is.
pub fn build_set_active_mode(graph: &SceneGraph, collection: &str, mode: &str) -> Result<Option<Op>, String> {
    let op = edit(graph, |v| {
        let c = collection_mut(v, collection)?;
        if !c.modes.iter().any(|m| m.id == mode) {
            return Err("mode not found".into());
        }
        c.active_mode = mode.to_string();
        Ok(())
    })?;
    Ok(op.map(|op| with_resolution(graph, op)))
}

/// Creates a variable holding the default value of `kind` in every mode; returns the op and the variable id.
pub fn build_create_variable(graph: &SceneGraph, collection: &str, name: &str, kind: VarKind) -> Result<(Op, String), String> {
    let id = new_id();
    let name = clean_name(name, "variable")?;
    let op = edit(graph, |v| {
        let c = collection_mut(v, collection)?;
        let values = c.modes.iter().map(|m| (m.id.clone(), VarValue::default_for(kind))).collect();
        c.variables.push(Variable { id: id.clone(), name, kind, values });
        Ok(())
    })?
    .expect("a new variable changes the variables");
    Ok((op, id))
}

pub fn build_rename_variable(graph: &SceneGraph, collection: &str, variable: &str, name: &str) -> Result<Option<Op>, String> {
    let name = clean_name(name, "variable")?;
    edit(graph, |v| {
        variable_mut(collection_mut(v, collection)?, variable)?.name = name;
        Ok(())
    })
}

pub fn build_delete_variable(graph: &SceneGraph, collection: &str, variable: &str) -> Result<Op, String> {
    let op = edit(graph, |v| {
        let c = collection_mut(v, collection)?;
        let n = c.variables.len();
        c.variables.retain(|x| x.id != variable);
        if c.variables.len() == n {
            return Err("variable not found".into());
        }
        Ok(())
    })?
    .expect("deleting a variable changes the variables");
    Ok(batch_after(unbind_ops(graph, &[variable]), op))
}

/// Sets the value of a variable in one mode. The value must have the variable's type.
pub fn build_set_variable_value(graph: &SceneGraph, collection: &str, variable: &str, mode: &str, value: VarValue) -> Result<Option<Op>, String> {
    let op = edit(graph, |v| {
        let c = collection_mut(v, collection)?;
        if !c.modes.iter().any(|m| m.id == mode) {
            return Err("mode not found".into());
        }
        let var = variable_mut(c, variable)?;
        if value.kind() != var.kind {
            return Err(format!("the value must be a {}", var.kind.name()));
        }
        if !value.is_valid() {
            return Err("the value is out of range".into());
        }
        var.values.insert(mode.to_string(), value);
        Ok(())
    })?;
    Ok(op.map(|op| with_resolution(graph, op)))
}

fn run(app: &AppHandle, state: &State<'_, AppState>, graph_root: String, op: Op) -> CommandResult<()> {
    // Bound nodes are rewritten in the same edit, so report them as changed too.
    let mut ids = vec![graph_root];
    crate::styles::changed_ids(&op, &mut ids);
    ids.dedup();
    apply_edit(app, state, op, ids)
}

/// Builds an op from the open document's graph and applies it as one edit. `None` is a no-op.
fn apply<T>(
    app: &AppHandle,
    state: &State<'_, AppState>,
    build: impl FnOnce(&SceneGraph) -> Result<(Option<Op>, T), String>,
) -> CommandResult<T> {
    let (built, root) = {
        let guard = lock_session(state);
        let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
        (build(&session.graph).map_err(failed)?, format_id(session.graph.root()))
    };
    let (op, out) = built;
    if let Some(op) = op {
        run(app, state, root, op)?;
    }
    Ok(out)
}

/// The variable collections of the open document.
#[tauri::command]
#[specta::specta]
pub fn get_variables(state: State<'_, AppState>) -> VariablesInfo {
    lock_session(&state).as_ref().map(|s| variables_info(s.graph.variables())).unwrap_or_else(|| variables_info(&Variables::default()))
}

/// Creates a collection with one mode named "Mode 1" and returns its id.
#[tauri::command]
#[specta::specta]
pub fn create_collection(app: AppHandle, state: State<'_, AppState>, name: String) -> CommandResult<String> {
    apply(&app, &state, |g| build_create_collection(g, &name).map(|(op, id)| (Some(op), id)))
}

#[tauri::command]
#[specta::specta]
pub fn rename_collection(app: AppHandle, state: State<'_, AppState>, collection: String, name: String) -> CommandResult<()> {
    apply(&app, &state, |g| build_rename_collection(g, &collection, &name).map(|op| (op, ())))
}

#[tauri::command]
#[specta::specta]
pub fn delete_collection(app: AppHandle, state: State<'_, AppState>, collection: String) -> CommandResult<()> {
    apply(&app, &state, |g| build_delete_collection(g, &collection).map(|op| (Some(op), ())))
}

/// Adds a mode that copies the first mode's values and returns its id.
#[tauri::command]
#[specta::specta]
pub fn add_mode(app: AppHandle, state: State<'_, AppState>, collection: String, name: String) -> CommandResult<String> {
    apply(&app, &state, |g| build_add_mode(g, &collection, &name).map(|(op, id)| (Some(op), id)))
}

#[tauri::command]
#[specta::specta]
pub fn rename_mode(app: AppHandle, state: State<'_, AppState>, collection: String, mode: String, name: String) -> CommandResult<()> {
    apply(&app, &state, |g| build_rename_mode(g, &collection, &mode, &name).map(|op| (op, ())))
}

/// Deletes a mode; the last mode of a collection cannot be deleted.
#[tauri::command]
#[specta::specta]
pub fn delete_mode(app: AppHandle, state: State<'_, AppState>, collection: String, mode: String) -> CommandResult<()> {
    apply(&app, &state, |g| build_delete_mode(g, &collection, &mode).map(|op| (Some(op), ())))
}

#[tauri::command]
#[specta::specta]
pub fn set_active_mode(app: AppHandle, state: State<'_, AppState>, collection: String, mode: String) -> CommandResult<()> {
    apply(&app, &state, |g| build_set_active_mode(g, &collection, &mode).map(|op| (op, ())))
}

/// Creates a variable with the default value of `kind` in every mode and returns its id.
#[tauri::command]
#[specta::specta]
pub fn create_variable(app: AppHandle, state: State<'_, AppState>, collection: String, name: String, kind: VariableKind) -> CommandResult<String> {
    apply(&app, &state, |g| build_create_variable(g, &collection, &name, kind.into()).map(|(op, id)| (Some(op), id)))
}

#[tauri::command]
#[specta::specta]
pub fn rename_variable(app: AppHandle, state: State<'_, AppState>, collection: String, variable: String, name: String) -> CommandResult<()> {
    apply(&app, &state, |g| build_rename_variable(g, &collection, &variable, &name).map(|op| (op, ())))
}

#[tauri::command]
#[specta::specta]
pub fn delete_variable(app: AppHandle, state: State<'_, AppState>, collection: String, variable: String) -> CommandResult<()> {
    apply(&app, &state, |g| build_delete_variable(g, &collection, &variable).map(|op| (Some(op), ())))
}

#[tauri::command]
#[specta::specta]
pub fn set_variable_value(
    app: AppHandle,
    state: State<'_, AppState>,
    collection: String,
    variable: String,
    mode: String,
    value: VariableValue,
) -> CommandResult<()> {
    let value = parse_value(&value)?;
    apply(&app, &state, |g| build_set_variable_value(g, &collection, &variable, &mode, value).map(|op| (op, ())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use stratum_core::document::{new_document_dir_name, Session};
    use stratum_core::scene::Rgba;

    fn session() -> (Session, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("stratum-variables-{}-{}", std::process::id(), new_document_dir_name()));
        (Session::create(&dir, |_| {}).unwrap(), dir)
    }

    fn collection(s: &mut Session, name: &str) -> String {
        let (op, id) = build_create_collection(&s.graph, name).unwrap();
        s.apply(op).unwrap();
        id
    }

    fn variable(s: &mut Session, c: &str, name: &str, kind: VarKind) -> String {
        let (op, id) = build_create_variable(&s.graph, c, name, kind).unwrap();
        s.apply(op).unwrap();
        id
    }

    fn mode_ids(s: &Session, c: &str) -> Vec<String> {
        s.graph.variables().collection(c).unwrap().modes.iter().map(|m| m.id.clone()).collect()
    }

    #[test]
    fn commands_create_rename_and_validate_names() {
        let (mut s, dir) = session();
        let c = collection(&mut s, " Theme ");
        let col = s.graph.variables().collection(&c).unwrap();
        assert_eq!((col.name.as_str(), col.modes.len(), col.modes[0].name.as_str()), ("Theme", 1, "Mode 1"));
        assert_eq!(col.active_mode, col.modes[0].id);
        assert!(build_create_collection(&s.graph, "Theme").is_err(), "duplicate collection name");
        assert!(build_create_collection(&s.graph, "  ").is_err(), "empty collection name");

        let v = variable(&mut s, &c, "brand/primary", VarKind::Color);
        assert!(build_create_variable(&s.graph, &c, "brand/primary", VarKind::Number).is_err(), "duplicate variable name");
        assert!(build_create_variable(&s.graph, &c, "", VarKind::Number).is_err());
        assert!(build_create_variable(&s.graph, "nope", "x", VarKind::Number).is_err());
        assert!(build_rename_variable(&s.graph, &c, &v, "brand/primary").unwrap().is_none(), "unchanged rename is a no-op");
        s.apply(build_rename_variable(&s.graph, &c, &v, "brand/secondary").unwrap().unwrap()).unwrap();
        let (found_c, found_v) = s.graph.variables().find_variable(&v).unwrap();
        assert_eq!((found_c.id.as_str(), found_v.name.as_str()), (c.as_str(), "brand/secondary"), "id is stable across renames");

        s.apply(build_rename_collection(&s.graph, &c, "Colours").unwrap().unwrap()).unwrap();
        assert_eq!(s.graph.variables().collection(&c).unwrap().name, "Colours");
        assert!(build_rename_collection(&s.graph, "nope", "X").is_err());
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn default_values_by_kind_and_value_setting_checks_the_type() {
        let (mut s, dir) = session();
        let c = collection(&mut s, "T");
        let mode = mode_ids(&s, &c).remove(0);
        let kinds = [VarKind::Color, VarKind::Number, VarKind::String, VarKind::Boolean];
        let ids: Vec<String> = kinds.iter().map(|k| variable(&mut s, &c, k.name(), *k)).collect();
        let expect = [
            VarValue::Color(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 }),
            VarValue::Number(0.0),
            VarValue::Str(String::new()),
            VarValue::Bool(false),
        ];
        for (id, want) in ids.iter().zip(&expect) {
            assert_eq!(s.graph.variables().resolved_value(id), Some(want));
        }

        let set = |s: &Session, var: &str, v: VarValue| build_set_variable_value(&s.graph, &c, var, &mode, v);
        assert!(set(&s, &ids[1], VarValue::Bool(true)).is_err(), "wrong type");
        assert!(set(&s, &ids[1], VarValue::Number(f64::NAN)).is_err(), "not finite");
        assert!(set(&s, &ids[0], VarValue::Color(Rgba { r: 2.0, g: 0.0, b: 0.0, a: 1.0 })).is_err(), "channel out of range");
        assert!(set(&s, &ids[1], VarValue::Number(0.0)).unwrap().is_none(), "unchanged value is a no-op");
        assert!(build_set_variable_value(&s.graph, &c, &ids[1], "nope", VarValue::Number(1.0)).is_err(), "unknown mode");
        s.apply(set(&s, &ids[1], VarValue::Number(12.5)).unwrap().unwrap()).unwrap();
        assert_eq!(s.graph.variables().resolved_value(&ids[1]), Some(&VarValue::Number(12.5)));
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn adding_a_mode_copies_values_and_the_active_mode_picks_the_resolved_value() {
        let (mut s, dir) = session();
        let c = collection(&mut s, "Theme");
        let light = mode_ids(&s, &c).remove(0);
        let bg = variable(&mut s, &c, "bg", VarKind::Color);
        let size = variable(&mut s, &c, "size", VarKind::Number);
        let white = VarValue::Color(Rgba { r: 1.0, g: 1.0, b: 1.0, a: 1.0 });
        s.apply(build_set_variable_value(&s.graph, &c, &bg, &light, white.clone()).unwrap().unwrap()).unwrap();
        s.apply(build_set_variable_value(&s.graph, &c, &size, &light, VarValue::Number(8.0)).unwrap().unwrap()).unwrap();

        let (op, dark) = build_add_mode(&s.graph, &c, "Dark").unwrap();
        s.apply(op).unwrap();
        let col = s.graph.variables().collection(&c).unwrap();
        assert_eq!(col.modes.len(), 2);
        assert_eq!(col.active_mode, light, "adding a mode keeps the active mode");
        for var in &col.variables {
            assert_eq!(var.values[&dark], var.values[&light], "new mode starts as a copy of the default mode");
        }
        assert!(build_add_mode(&s.graph, &c, "Dark").is_err(), "duplicate mode name");
        assert!(build_add_mode(&s.graph, &c, " ").is_err());

        let black = VarValue::Color(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 });
        s.apply(build_set_variable_value(&s.graph, &c, &bg, &dark, black.clone()).unwrap().unwrap()).unwrap();
        assert_eq!(s.graph.variables().resolved_value(&bg), Some(&white));
        s.apply(build_set_active_mode(&s.graph, &c, &dark).unwrap().unwrap()).unwrap();
        assert_eq!(s.graph.variables().resolved_value(&bg), Some(&black));
        assert_eq!(s.graph.variables().resolved_value(&size), Some(&VarValue::Number(8.0)));
        assert!(build_set_active_mode(&s.graph, &c, &dark).unwrap().is_none());
        assert!(build_set_active_mode(&s.graph, &c, "nope").is_err());

        s.apply(build_rename_mode(&s.graph, &c, &dark, "Night").unwrap().unwrap()).unwrap();
        assert!(build_rename_mode(&s.graph, &c, &dark, "Mode 1").is_err(), "duplicate mode name");
        assert!(s.graph.variables().collection(&c).unwrap().modes.iter().any(|m| m.id == dark && m.name == "Night"));
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn deleting_modes_keeps_at_least_one_and_reactivates_the_first() {
        let (mut s, dir) = session();
        let c = collection(&mut s, "Theme");
        let first = mode_ids(&s, &c).remove(0);
        let v = variable(&mut s, &c, "n", VarKind::Number);
        assert!(build_delete_mode(&s.graph, &c, &first).is_err(), "the last mode cannot be deleted");
        let (op, second) = build_add_mode(&s.graph, &c, "Dark").unwrap();
        s.apply(op).unwrap();
        s.apply(build_set_active_mode(&s.graph, &c, &second).unwrap().unwrap()).unwrap();

        s.apply(build_delete_mode(&s.graph, &c, &second).unwrap()).unwrap();
        let col = s.graph.variables().collection(&c).unwrap();
        assert_eq!((col.modes.len(), col.active_mode.as_str()), (1, first.as_str()));
        assert_eq!(col.variables[0].values.len(), 1, "values of the deleted mode are dropped");
        assert!(build_delete_mode(&s.graph, &c, &first).is_err());
        assert!(build_delete_mode(&s.graph, &c, "nope").is_err());

        assert!(s.undo());
        let col = s.graph.variables().collection(&c).unwrap();
        assert_eq!((col.modes.len(), col.active_mode.as_str(), col.variables[0].values.len()), (2, second.as_str(), 2));
        assert!(s.graph.variables().resolved_value(&v).is_some());
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delete_commands_undo_and_redo() {
        let (mut s, dir) = session();
        let c = collection(&mut s, "A");
        let v = variable(&mut s, &c, "x", VarKind::String);
        assert!(build_delete_variable(&s.graph, &c, "nope").is_err());
        s.apply(build_delete_variable(&s.graph, &c, &v).unwrap()).unwrap();
        assert!(s.graph.variables().find_variable(&v).is_none());
        assert!(s.undo());
        assert!(s.graph.variables().find_variable(&v).is_some());

        s.apply(build_delete_collection(&s.graph, &c).unwrap()).unwrap();
        assert_eq!(s.graph.variables(), &Variables::default());
        assert!(build_delete_collection(&s.graph, &c).is_err());
        assert!(s.undo());
        assert_eq!(s.graph.variables().collections.len(), 1);
        assert!(s.redo());
        assert!(s.graph.variables().collections.is_empty());
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn info_lists_values_in_mode_order_with_hex_colours() {
        let (mut s, dir) = session();
        let c = collection(&mut s, "T");
        let v = variable(&mut s, &c, "bg", VarKind::Color);
        let (op, dark) = build_add_mode(&s.graph, &c, "Dark").unwrap();
        s.apply(op).unwrap();
        s.apply(build_set_variable_value(&s.graph, &c, &v, &dark, parse_value(&VariableValue::Color("#ff000080".into())).unwrap()).unwrap().unwrap()).unwrap();
        let info = variables_info(s.graph.variables());
        let var = &info.collections[0].variables[0];
        assert_eq!(var.kind, VariableKind::Color);
        assert_eq!(var.values[0].value, VariableValue::Color("#000000ff".into()));
        assert_eq!((var.values[1].mode_id.as_str(), &var.values[1].value), (dark.as_str(), &VariableValue::Color("#ff000080".into())));
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }
}
