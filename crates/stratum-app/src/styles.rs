//! Colour and text styles.
//!
//! The styles live on the scene root (`Styles`). A node that uses a style carries the concrete
//! values and also the style's id (`fill_style`, `stroke_style`, `text_style`), so rendering
//! never looks a style up. Applying a style writes the values and the reference. Editing a style
//! updates its entry and re-applies it to every node that refers to it, as one undoable batch.
//! Changing a node's fill colour or text properties by hand clears the reference in the same op
//! (see `SceneGraph`'s `SetProps`). Deleting a style keeps the values and clears the references.

use serde::{Deserialize, Serialize};
use specta::Type;
use stratum_core::document::new_node_id;
use stratum_core::scene::{
    check_styles_shape, ColorStyle, NodeData, NodeId, NodeKind, Op, Paint, PropPatch, Rgba, SceneGraph, Stroke, Styles, TextAlign,
    TextStyle,
};
use tauri::{AppHandle, State};

use crate::commands::{apply_edit, failed, format_id, lock_session, parse_id, AppState, CommandResult, NodeIdString};
use crate::editing::{apply_text_edit, BUNDLED_FAMILIES};
use crate::inspector::parse_hex;

/// A colour style as sent to the frontend.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct ColorStyleInfo {
    pub id: String,
    pub name: String,
    /// `#rrggbbaa`.
    pub color: String,
}

/// A text style as sent to the frontend. Field names match `TextStyleInfo` of node props.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct TextStyleEntry {
    pub id: String,
    pub name: String,
    pub font_family: String,
    pub font_size: f64,
    pub font_weight: u32,
    /// Line height as a multiple of the size.
    pub line_height: f64,
    pub letter_spacing: f64,
    /// `left`, `center` or `right`.
    pub text_align: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct StylesInfo {
    pub colors: Vec<ColorStyleInfo>,
    pub texts: Vec<TextStyleEntry>,
}

/// Which node property a style reference controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum StyleKind {
    Fill,
    Stroke,
    Text,
}

/// Partial update of a colour style. Absent fields stay unchanged.
#[derive(Debug, Clone, Default, Deserialize, Type)]
pub struct ColorStylePatch {
    pub name: Option<String>,
    /// `#rrggbb` or `#rrggbbaa`; the alpha channel is the style's opacity.
    pub color: Option<String>,
}

/// Partial update of a text style. Absent fields stay unchanged.
#[derive(Debug, Clone, Default, Deserialize, Type)]
pub struct TextStylePatch {
    pub name: Option<String>,
    pub font_family: Option<String>,
    pub font_size: Option<f64>,
    pub font_weight: Option<u32>,
    pub line_height: Option<f64>,
    pub letter_spacing: Option<f64>,
    pub text_align: Option<String>,
}

fn align_name(a: TextAlign) -> &'static str {
    match a {
        TextAlign::Left => "left",
        TextAlign::Center => "center",
        TextAlign::Right => "right",
    }
}

fn parse_align(s: &str) -> CommandResult<TextAlign> {
    match s {
        "left" => Ok(TextAlign::Left),
        "center" => Ok(TextAlign::Center),
        "right" => Ok(TextAlign::Right),
        _ => Err(failed("`text_align` must be `left`, `center` or `right`")),
    }
}

pub(crate) fn hex8(c: &Rgba) -> String {
    let ch = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02x}{:02x}{:02x}{:02x}", ch(c.r), ch(c.g), ch(c.b), ch(c.a))
}

pub(crate) fn styles_info(s: &Styles) -> StylesInfo {
    StylesInfo {
        colors: s.colors.iter().map(|c| ColorStyleInfo { id: c.id.clone(), name: c.name.clone(), color: hex8(&c.color) }).collect(),
        texts: s
            .texts
            .iter()
            .map(|t| TextStyleEntry {
                id: t.id.clone(),
                name: t.name.clone(),
                font_family: t.family.clone(),
                font_size: t.size,
                font_weight: u32::from(t.weight),
                line_height: t.line_height,
                letter_spacing: t.letter_spacing,
                text_align: align_name(t.align).into(),
            })
            .collect(),
    }
}

/// The text-style keys of a props patch (see `editing::TEXT_STYLE_KEYS`) for `t`.
fn text_style_map(t: &TextStyle) -> serde_json::Map<String, serde_json::Value> {
    let mut m = serde_json::Map::new();
    m.insert("font_family".into(), t.family.clone().into());
    m.insert("font_size".into(), t.size.into());
    m.insert("font_weight".into(), u32::from(t.weight).into());
    m.insert("line_height".into(), t.line_height.into());
    m.insert("letter_spacing".into(), t.letter_spacing.into());
    m.insert("text_align".into(), align_name(t.align).into());
    m
}

fn root_op(graph: &SceneGraph, styles: Styles) -> Op {
    Op::SetProps { id: graph.root(), props: PropPatch { styles: Some(styles), ..Default::default() } }
}

fn validate(styles: &Styles) -> Result<(), String> {
    check_styles_shape(styles)?;
    if let Some(t) = styles.texts.iter().find(|t| !BUNDLED_FAMILIES.contains(&t.family.as_str())) {
        return Err(format!("font family `{}` is not available; available: {}", t.family, BUNDLED_FAMILIES.join(", ")));
    }
    Ok(())
}

fn new_style_id() -> String {
    format_id(new_node_id())
}

fn clean_name(name: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("a style needs a name".into());
    }
    Ok(n.to_string())
}

fn first_solid(paint: Option<&Paint>) -> Option<Rgba> {
    match paint {
        Some(Paint::Solid(c)) => Some(*c),
        _ => None,
    }
}

/// Creates a colour style named `name`. Its colour is the first fill of `from_node` when that is
/// a solid colour (the node is then linked to the style), otherwise black.
pub fn build_create_color_style(graph: &SceneGraph, name: &str, from_node: Option<NodeId>) -> Result<(Op, String), String> {
    let mut styles = graph.styles().clone();
    let id = new_style_id();
    let node = match from_node {
        Some(n) => Some(graph.get(n).ok_or("the node does not exist")?),
        None => None,
    };
    let from = node.and_then(|d| first_solid(d.fills.first()));
    let color = from.unwrap_or(Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 });
    styles.colors.push(ColorStyle { id: id.clone(), name: clean_name(name)?, color });
    validate(&styles)?;
    let mut ops = vec![root_op(graph, styles)];
    if let (Some(d), Some(_)) = (node, from) {
        ops.push(Op::SetProps { id: d.id, props: PropPatch { fill_style: Some(Some(id.clone())), ..Default::default() } });
    }
    Ok((Op::Batch(ops), id))
}

/// Creates a text style named `name` from the text properties of `from_node` (linking the node
/// to it), or with default values when there is no such node.
pub fn build_create_text_style(graph: &SceneGraph, name: &str, from_node: Option<NodeId>) -> Result<(Op, String), String> {
    let mut styles = graph.styles().clone();
    let id = new_style_id();
    let node = match from_node {
        Some(n) => Some(graph.get(n).ok_or("the node does not exist")?),
        None => None,
    };
    let props = node.and_then(|d| d.text.as_ref()).filter(|_| node.is_some_and(|d| d.kind == NodeKind::Text));
    let style = match props {
        Some(t) => TextStyle {
            id: id.clone(),
            name: clean_name(name)?,
            family: t.family.clone(),
            size: t.size,
            weight: t.weight,
            line_height: t.line_height,
            letter_spacing: t.letter_spacing,
            align: t.align,
        },
        None => TextStyle {
            id: id.clone(),
            name: clean_name(name)?,
            family: BUNDLED_FAMILIES[0].to_string(),
            size: 16.0,
            weight: 400,
            line_height: 1.2,
            letter_spacing: 0.0,
            align: TextAlign::Left,
        },
    };
    styles.texts.push(style);
    validate(&styles)?;
    let mut ops = vec![root_op(graph, styles)];
    if let (Some(d), Some(_)) = (node, props) {
        ops.push(Op::SetProps { id: d.id, props: PropPatch { text_style: Some(Some(id.clone())), ..Default::default() } });
    }
    Ok((Op::Batch(ops), id))
}

/// The patch that writes colour style `s` into the fill or stroke of `d` and records the
/// reference, or `None` when the node already matches.
fn color_patch(d: &NodeData, s: &ColorStyle, slot: StyleKind) -> Option<PropPatch> {
    let paint = Paint::Solid(s.color);
    if slot == StyleKind::Stroke {
        let mut strokes = d.strokes.clone();
        match strokes.first_mut() {
            Some(first) => first.paint = paint,
            None => strokes.push(Stroke { paint, width: 1.0 }),
        }
        if d.stroke_style.as_deref() == Some(&s.id) && strokes == d.strokes {
            return None;
        }
        Some(PropPatch { strokes: Some(strokes), stroke_style: Some(Some(s.id.clone())), ..Default::default() })
    } else {
        let mut fills = d.fills.clone();
        match fills.first_mut() {
            Some(first) => *first = paint,
            None => fills.push(paint),
        }
        if d.fill_style.as_deref() == Some(&s.id) && fills == d.fills {
            return None;
        }
        Some(PropPatch { fills: Some(fills), fill_style: Some(Some(s.id.clone())), ..Default::default() })
    }
}

/// The patch that writes text style `s` into text node `id` (refitting the node like a text
/// edit) and records the reference, or `None` when the node already matches.
fn text_patch(graph: &SceneGraph, id: NodeId, s: &TextStyle) -> CommandResult<Option<PropPatch>> {
    let d = graph.get(id).ok_or_else(|| failed("the node does not exist"))?;
    if d.kind != NodeKind::Text {
        return Ok(None);
    }
    let mut patch = PropPatch::default();
    apply_text_edit(graph, id, None, &text_style_map(s), &mut patch)?;
    patch.text_style = Some(Some(s.id.clone()));
    let same = d.text_style.as_deref() == Some(&s.id)
        && patch.text.as_ref() == Some(&d.text)
        && patch.w.is_none_or(|w| w == d.w)
        && patch.h.is_none_or(|h| h == d.h);
    Ok((!same).then_some(patch))
}

/// Ops that bring every user of the colour style `s` up to date.
fn color_user_ops(graph: &SceneGraph, s: &ColorStyle) -> Vec<Op> {
    let mut ops = Vec::new();
    for n in graph.style_users(&s.id) {
        let d = graph.get(n).expect("listed node exists");
        for (slot, referenced) in [(StyleKind::Fill, &d.fill_style), (StyleKind::Stroke, &d.stroke_style)] {
            if referenced.as_deref() == Some(&s.id) {
                if let Some(props) = color_patch(d, s, slot) {
                    ops.push(Op::SetProps { id: n, props });
                }
            }
        }
    }
    ops
}

fn text_user_ops(graph: &SceneGraph, s: &TextStyle) -> CommandResult<Vec<Op>> {
    let mut ops = Vec::new();
    for n in graph.style_users(&s.id) {
        if let Some(props) = text_patch(graph, n, s)? {
            ops.push(Op::SetProps { id: n, props });
        }
    }
    Ok(ops)
}

/// Updates a colour style and re-applies it to every node that uses it. `None` when nothing changes.
pub fn build_update_color_style(graph: &SceneGraph, id: &str, patch: &ColorStylePatch) -> CommandResult<Option<Op>> {
    let mut styles = graph.styles().clone();
    let s = styles.colors.iter_mut().find(|c| c.id == id).ok_or_else(|| failed("colour style not found"))?;
    if let Some(n) = &patch.name {
        s.name = clean_name(n).map_err(failed)?;
    }
    if let Some(c) = &patch.color {
        s.color = parse_hex(c)?;
    }
    let s = s.clone();
    if styles == *graph.styles() {
        return Ok(None);
    }
    validate(&styles).map_err(failed)?;
    let mut ops = vec![root_op(graph, styles)];
    ops.extend(color_user_ops(graph, &s));
    Ok(Some(Op::Batch(ops)))
}

/// Updates a text style and refits every text node that uses it. `None` when nothing changes.
pub fn build_update_text_style(graph: &SceneGraph, id: &str, patch: &TextStylePatch) -> CommandResult<Option<Op>> {
    let mut styles = graph.styles().clone();
    let s = styles.texts.iter_mut().find(|t| t.id == id).ok_or_else(|| failed("text style not found"))?;
    if let Some(n) = &patch.name {
        s.name = clean_name(n).map_err(failed)?;
    }
    if let Some(f) = &patch.font_family {
        s.family = f.clone();
    }
    if let Some(v) = patch.font_size {
        s.size = v;
    }
    if let Some(v) = patch.font_weight {
        s.weight = u16::try_from(v).map_err(|_| failed("`font_weight` must be 100, 200, ... or 900"))?;
    }
    if let Some(v) = patch.line_height {
        s.line_height = v;
    }
    if let Some(v) = patch.letter_spacing {
        s.letter_spacing = v;
    }
    if let Some(a) = &patch.text_align {
        s.align = parse_align(a)?;
    }
    let s = s.clone();
    if styles == *graph.styles() {
        return Ok(None);
    }
    validate(&styles).map_err(failed)?;
    let mut ops = vec![root_op(graph, styles)];
    ops.extend(text_user_ops(graph, &s)?);
    Ok(Some(Op::Batch(ops)))
}

/// Renames a colour or text style.
pub fn build_rename_style(graph: &SceneGraph, id: &str, name: &str) -> CommandResult<Option<Op>> {
    let mut styles = graph.styles().clone();
    let name = clean_name(name).map_err(failed)?;
    if let Some(c) = styles.colors.iter_mut().find(|c| c.id == id) {
        c.name = name;
    } else if let Some(t) = styles.texts.iter_mut().find(|t| t.id == id) {
        t.name = name;
    } else {
        return Err(failed("style not found"));
    }
    if styles == *graph.styles() {
        return Ok(None);
    }
    validate(&styles).map_err(failed)?;
    Ok(Some(root_op(graph, styles)))
}

/// Deletes a style. Nodes that used it keep their values and lose the reference; the detaching
/// ops come first so that undo restores the style before the references.
pub fn build_delete_style(graph: &SceneGraph, id: &str) -> CommandResult<Op> {
    let mut styles = graph.styles().clone();
    let (nc, nt) = (styles.colors.len(), styles.texts.len());
    styles.colors.retain(|c| c.id != id);
    styles.texts.retain(|t| t.id != id);
    if (nc, nt) == (styles.colors.len(), styles.texts.len()) {
        return Err(failed("style not found"));
    }
    let mut ops = Vec::new();
    for n in graph.style_users(id) {
        let d = graph.get(n).expect("listed node exists");
        let is = |r: &Option<String>| r.as_deref() == Some(id);
        let props = PropPatch {
            fill_style: is(&d.fill_style).then_some(None),
            stroke_style: is(&d.stroke_style).then_some(None),
            text_style: is(&d.text_style).then_some(None),
            ..Default::default()
        };
        ops.push(Op::SetProps { id: n, props });
    }
    ops.push(root_op(graph, styles));
    Ok(Op::Batch(ops))
}

/// Applies a style to nodes. A colour style goes to the first fill, or to the first stroke when
/// `slot` is `Stroke`; a text style goes to text nodes. Nodes that cannot take the style are
/// skipped. `None` when every node already matches.
pub fn build_apply_style(graph: &SceneGraph, ids: &[NodeId], style_id: &str, slot: Option<StyleKind>) -> CommandResult<Option<Op>> {
    let styles = graph.styles();
    let mut ops = Vec::new();
    let mut applicable = 0;
    let mut seen = std::collections::HashSet::new();
    for &n in ids.iter().filter(|n| **n != graph.root() && seen.insert(**n)) {
        let Some(d) = graph.get(n) else { continue };
        let props = if let Some(s) = styles.color(style_id) {
            applicable += 1;
            color_patch(d, s, if slot == Some(StyleKind::Stroke) { StyleKind::Stroke } else { StyleKind::Fill })
        } else if let Some(s) = styles.text(style_id) {
            if d.kind != NodeKind::Text {
                continue;
            }
            applicable += 1;
            text_patch(graph, n, s)?
        } else {
            return Err(failed("style not found"));
        };
        ops.extend(props.map(|props| Op::SetProps { id: n, props }));
    }
    if applicable == 0 {
        return Err(failed(if styles.text(style_id).is_some() { "select a text layer to apply a text style" } else { "no node to apply the style to" }));
    }
    Ok((!ops.is_empty()).then_some(Op::Batch(ops)))
}

/// Clears style references of one kind, keeping the values. `None` when nothing is attached.
pub fn build_detach_style(graph: &SceneGraph, ids: &[NodeId], kind: StyleKind) -> Option<Op> {
    let mut seen = std::collections::HashSet::new();
    let ops: Vec<Op> = ids
        .iter()
        .filter(|n| seen.insert(**n))
        .filter_map(|&n| {
            let d = graph.get(n)?;
            let props = match kind {
                StyleKind::Fill => PropPatch { fill_style: d.fill_style.is_some().then_some(None), ..Default::default() },
                StyleKind::Stroke => PropPatch { stroke_style: d.stroke_style.is_some().then_some(None), ..Default::default() },
                StyleKind::Text => PropPatch { text_style: d.text_style.is_some().then_some(None), ..Default::default() },
            };
            (props != PropPatch::default()).then_some(Op::SetProps { id: n, props })
        })
        .collect();
    (!ops.is_empty()).then_some(Op::Batch(ops))
}

/// Ids of the nodes an op touches, as strings for the scene-changed event.
pub(crate) fn changed_ids(op: &Op, out: &mut Vec<NodeIdString>) {
    match op {
        Op::SetProps { id, .. } => out.push(format_id(*id)),
        Op::Batch(ops) => ops.iter().for_each(|o| changed_ids(o, out)),
        _ => {}
    }
}

fn run(app: &AppHandle, state: &State<'_, AppState>, op: Op) -> CommandResult<()> {
    let mut ids = Vec::new();
    changed_ids(&op, &mut ids);
    ids.dedup();
    apply_edit(app, state, op, ids)
}

fn with_graph<T>(state: &State<'_, AppState>, f: impl FnOnce(&SceneGraph) -> CommandResult<T>) -> CommandResult<T> {
    let guard = lock_session(state);
    let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
    f(&session.graph)
}

fn parse_ids(ids: &[NodeIdString]) -> CommandResult<Vec<NodeId>> {
    ids.iter().map(|s| parse_id(s)).collect()
}

/// The colour and text styles of the open document.
#[tauri::command]
#[specta::specta]
pub fn get_styles(state: State<'_, AppState>) -> StylesInfo {
    lock_session(&state).as_ref().map(|s| styles_info(s.graph.styles())).unwrap_or_else(|| styles_info(&Styles::default()))
}

/// Creates a colour style from the first fill of `from_node` (default black) and returns its id.
#[tauri::command]
#[specta::specta]
pub fn create_color_style(app: AppHandle, state: State<'_, AppState>, name: String, from_node: Option<NodeIdString>) -> CommandResult<String> {
    let from = from_node.as_deref().map(parse_id).transpose()?;
    let (op, id) = with_graph(&state, |g| build_create_color_style(g, &name, from).map_err(failed))?;
    run(&app, &state, op)?;
    Ok(id)
}

/// Creates a text style from the text properties of `from_node` and returns its id.
#[tauri::command]
#[specta::specta]
pub fn create_text_style(app: AppHandle, state: State<'_, AppState>, name: String, from_node: Option<NodeIdString>) -> CommandResult<String> {
    let from = from_node.as_deref().map(parse_id).transpose()?;
    let (op, id) = with_graph(&state, |g| build_create_text_style(g, &name, from).map_err(failed))?;
    run(&app, &state, op)?;
    Ok(id)
}

/// Edits a colour style and updates every node that uses it, as one undoable edit.
#[tauri::command]
#[specta::specta]
pub fn update_color_style(app: AppHandle, state: State<'_, AppState>, id: String, patch: ColorStylePatch) -> CommandResult<()> {
    match with_graph(&state, |g| build_update_color_style(g, &id, &patch))? {
        Some(op) => run(&app, &state, op),
        None => Ok(()),
    }
}

/// Edits a text style and refits every text node that uses it, as one undoable edit.
#[tauri::command]
#[specta::specta]
pub fn update_text_style(app: AppHandle, state: State<'_, AppState>, id: String, patch: TextStylePatch) -> CommandResult<()> {
    match with_graph(&state, |g| build_update_text_style(g, &id, &patch))? {
        Some(op) => run(&app, &state, op),
        None => Ok(()),
    }
}

#[tauri::command]
#[specta::specta]
pub fn rename_style(app: AppHandle, state: State<'_, AppState>, id: String, name: String) -> CommandResult<()> {
    match with_graph(&state, |g| build_rename_style(g, &id, &name))? {
        Some(op) => run(&app, &state, op),
        None => Ok(()),
    }
}

/// Deletes a style; nodes that used it keep their values.
#[tauri::command]
#[specta::specta]
pub fn delete_style(app: AppHandle, state: State<'_, AppState>, id: String) -> CommandResult<()> {
    let op = with_graph(&state, |g| build_delete_style(g, &id))?;
    run(&app, &state, op)
}

/// Applies a style to nodes. `slot` picks `fill` (default) or `stroke` for a colour style.
#[tauri::command]
#[specta::specta]
pub fn apply_style(
    app: AppHandle,
    state: State<'_, AppState>,
    node_ids: Vec<NodeIdString>,
    style_id: String,
    slot: Option<StyleKind>,
) -> CommandResult<()> {
    let ids = parse_ids(&node_ids)?;
    match with_graph(&state, |g| build_apply_style(g, &ids, &style_id, slot))? {
        Some(op) => run(&app, &state, op),
        None => Ok(()),
    }
}

/// Clears the style reference of `kind` on nodes, keeping their values.
#[tauri::command]
#[specta::specta]
pub fn detach_style(app: AppHandle, state: State<'_, AppState>, node_ids: Vec<NodeIdString>, kind: StyleKind) -> CommandResult<()> {
    let ids = parse_ids(&node_ids)?;
    match with_graph(&state, |g| Ok(build_detach_style(g, &ids, kind)))? {
        Some(op) => run(&app, &state, op),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{props_op_in, PropsPatch};
    use stratum_core::document::{new_document_dir_name, Session};
    use stratum_core::scene::TextProps;

    fn session() -> (Session, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("stratum-styles-{}-{}", std::process::id(), new_document_dir_name()));
        (Session::create(&dir, |_| {}).unwrap(), dir)
    }

    fn red() -> Paint {
        Paint::Solid(Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 })
    }

    fn rect(s: &mut Session, fill: Option<Paint>) -> NodeId {
        let id = new_node_id();
        let mut d = NodeData::new(id, NodeKind::Rectangle, 0.0, 0.0, 10.0, 10.0);
        d.fills = fill.into_iter().collect();
        let root = s.graph.root();
        let index = s.graph.children(root).len();
        s.apply(Op::Create { node: d, parent: root, index }).unwrap();
        id
    }

    fn text(s: &mut Session, string: &str, w: f64) -> NodeId {
        let id = new_node_id();
        let mut d = NodeData::new(id, NodeKind::Text, 0.0, 0.0, w, 20.0);
        d.text = Some(TextProps {
            string: string.into(),
            family: "Noto Sans".into(),
            size: 16.0,
            weight: 400,
            line_height: 1.2,
            letter_spacing: 0.0,
            align: TextAlign::Left,
            auto_width: false,
        });
        let root = s.graph.root();
        let index = s.graph.children(root).len();
        s.apply(Op::Create { node: d, parent: root, index }).unwrap();
        id
    }

    fn set(s: &mut Session, id: NodeId, json: &str) {
        let op = props_op_in(&s.graph, &[PropsPatch { node_id: format_id(id), json: json.into() }]).unwrap();
        s.apply(op).unwrap();
    }

    fn color(c: &str) -> ColorStylePatch {
        ColorStylePatch { color: Some(c.into()), ..Default::default() }
    }

    #[test]
    fn create_apply_and_update_propagate_to_every_user_in_one_undo() {
        let (mut s, dir) = session();
        let a = rect(&mut s, Some(red()));
        let b = rect(&mut s, None);
        let c = rect(&mut s, Some(red()));

        let (op, id) = build_create_color_style(&s.graph, "Brand", Some(a)).unwrap();
        s.apply(op).unwrap();
        assert_eq!(s.graph.styles().colors[0].color, Rgba { r: 1.0, g: 0.0, b: 0.0, a: 1.0 });
        assert_eq!(s.graph.get(a).unwrap().fill_style.as_deref(), Some(id.as_str()), "source node is linked");
        assert!(build_create_color_style(&s.graph, "Brand", None).is_err(), "duplicate name");
        assert!(build_create_color_style(&s.graph, "  ", None).is_err(), "empty name");

        s.apply(build_apply_style(&s.graph, &[b, a], &id, None).unwrap().unwrap()).unwrap();
        assert_eq!(s.graph.get(b).unwrap().fills, vec![red()]);
        assert_eq!(s.graph.get(b).unwrap().fill_style.as_deref(), Some(id.as_str()));
        assert!(build_apply_style(&s.graph, &[a, b], &id, None).unwrap().is_none(), "already applied");
        assert!(build_apply_style(&s.graph, &[a], "nope", None).is_err());

        let blue = Paint::Solid(Rgba { r: 0.0, g: 0.0, b: 1.0, a: 1.0 });
        s.apply(build_update_color_style(&s.graph, &id, &color("#0000ff")).unwrap().unwrap()).unwrap();
        for n in [a, b] {
            assert_eq!((s.graph.get(n).unwrap().fills.clone(), s.graph.get(n).unwrap().fill_style.clone()), (vec![blue.clone()], Some(id.clone())));
        }
        assert_eq!(s.graph.get(c).unwrap().fills, vec![red()], "non-users are untouched");
        assert!(build_update_color_style(&s.graph, &id, &color("#0000ff")).unwrap().is_none());

        assert!(s.undo(), "one undo reverts the style and all its users");
        assert_eq!(s.graph.styles().colors[0].color.b, 0.0);
        assert_eq!(s.graph.get(a).unwrap().fills, vec![red()]);
        assert_eq!(s.graph.get(b).unwrap().fills, vec![red()]);
        assert!(s.redo());
        assert_eq!(s.graph.get(b).unwrap().fills, vec![blue]);
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn stroke_slot_applies_to_the_first_stroke() {
        let (mut s, dir) = session();
        let a = rect(&mut s, None);
        let (op, id) = build_create_color_style(&s.graph, "Line", None).unwrap();
        s.apply(op).unwrap();
        s.apply(build_apply_style(&s.graph, &[a], &id, Some(StyleKind::Stroke)).unwrap().unwrap()).unwrap();
        let d = s.graph.get(a).unwrap();
        assert_eq!((d.strokes.len(), d.stroke_style.as_deref(), d.fill_style.as_deref()), (1, Some(id.as_str()), None));
        s.apply(build_update_color_style(&s.graph, &id, &color("#00ff00")).unwrap().unwrap()).unwrap();
        assert_eq!(s.graph.get(a).unwrap().strokes[0].paint, Paint::Solid(Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 }));
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn manual_edit_detaches_in_the_same_op_and_undo_restores_the_reference() {
        let (mut s, dir) = session();
        let a = rect(&mut s, Some(red()));
        let (op, id) = build_create_color_style(&s.graph, "Brand", Some(a)).unwrap();
        s.apply(op).unwrap();

        set(&mut s, a, r##"{"opacity":0.5}"##);
        assert!(s.graph.get(a).unwrap().fill_style.is_some(), "unrelated edits keep the reference");
        set(&mut s, a, r##"{"fills":[{"kind":"solid","color":"#ff0000"}]}"##);
        assert!(s.graph.get(a).unwrap().fill_style.is_some(), "same colour keeps the reference");
        set(&mut s, a, r##"{"fills":[{"kind":"solid","color":"#123456"}]}"##);
        assert_eq!(s.graph.get(a).unwrap().fill_style, None);
        // The style no longer reaches the node.
        s.apply(build_update_color_style(&s.graph, &id, &color("#00ff00")).unwrap().unwrap()).unwrap();
        assert_ne!(s.graph.get(a).unwrap().fills, vec![Paint::Solid(Rgba { r: 0.0, g: 1.0, b: 0.0, a: 1.0 })]);
        assert!(s.undo());
        assert!(s.undo());
        assert_eq!(s.graph.get(a).unwrap().fill_style.as_deref(), Some(id.as_str()));
        assert_eq!(s.graph.get(a).unwrap().fills, vec![red()]);
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn delete_style_detaches_users_keeps_values_and_undoes_in_one_step() {
        let (mut s, dir) = session();
        let a = rect(&mut s, Some(red()));
        let t = text(&mut s, "Hi", 100.0);
        let (op, cid) = build_create_color_style(&s.graph, "Brand", Some(a)).unwrap();
        s.apply(op).unwrap();
        let (op, tid) = build_create_text_style(&s.graph, "Body", Some(t)).unwrap();
        s.apply(op).unwrap();

        s.apply(build_delete_style(&s.graph, &cid).unwrap()).unwrap();
        assert!(s.graph.styles().colors.is_empty() && s.graph.styles().texts.len() == 1);
        let d = s.graph.get(a).unwrap();
        assert_eq!((d.fill_style.clone(), d.fills.clone()), (None, vec![red()]));
        assert!(build_delete_style(&s.graph, &cid).is_err());
        assert!(s.undo());
        assert_eq!(s.graph.get(a).unwrap().fill_style.as_deref(), Some(cid.as_str()));
        assert_eq!(s.graph.styles().colors.len(), 1);

        s.apply(build_delete_style(&s.graph, &tid).unwrap()).unwrap();
        assert_eq!(s.graph.get(t).unwrap().text_style, None);
        assert!(s.graph.get(t).unwrap().text.is_some());
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn text_style_update_refits_users_and_manual_text_edit_detaches() {
        let (mut s, dir) = session();
        let t1 = text(&mut s, "Hello world, wrapped text", 60.0);
        let t2 = text(&mut s, "Hello", 200.0);
        let r = rect(&mut s, None);
        let (op, id) = build_create_text_style(&s.graph, "Body", Some(t1)).unwrap();
        s.apply(op).unwrap();
        assert!(build_apply_style(&s.graph, &[r], &id, None).is_err(), "a text style needs a text layer");
        s.apply(build_apply_style(&s.graph, &[r, t2], &id, None).unwrap().unwrap()).unwrap();
        assert_eq!(s.graph.get(t2).unwrap().text_style.as_deref(), Some(id.as_str()));

        let (h1, h2) = (s.graph.get(t1).unwrap().h, s.graph.get(t2).unwrap().h);
        let patch = TextStylePatch { font_size: Some(40.0), font_weight: Some(700), ..Default::default() };
        s.apply(build_update_text_style(&s.graph, &id, &patch).unwrap().unwrap()).unwrap();
        for n in [t1, t2] {
            let d = s.graph.get(n).unwrap();
            let p = d.text.as_ref().unwrap();
            assert_eq!((p.size, p.weight, d.text_style.as_deref()), (40.0, 700, Some(id.as_str())));
        }
        assert!(s.graph.get(t1).unwrap().h > h1 && s.graph.get(t2).unwrap().h > h2, "nodes are refitted");
        assert_eq!(s.graph.get(t1).unwrap().w, 60.0, "fixed-width text keeps its width");

        let bad = TextStylePatch { font_family: Some("Comic".into()), ..Default::default() };
        assert!(build_update_text_style(&s.graph, &id, &bad).is_err());
        let bad = TextStylePatch { font_size: Some(0.0), ..Default::default() };
        assert!(build_update_text_style(&s.graph, &id, &bad).is_err());

        set(&mut s, t2, r##"{"text":"Hello again"}"##);
        assert!(s.graph.get(t2).unwrap().text_style.is_some(), "editing the string keeps the style");
        set(&mut s, t2, r##"{"font_size":20}"##);
        assert_eq!(s.graph.get(t2).unwrap().text_style, None);
        assert!(s.graph.get(t1).unwrap().text_style.is_some());

        assert!(s.undo());
        assert!(s.undo());
        assert!(s.undo());
        assert_eq!(s.graph.get(t1).unwrap().text.as_ref().unwrap().size, 16.0);
        assert_eq!(s.graph.get(t1).unwrap().h, h1);
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn detach_and_rename_work() {
        let (mut s, dir) = session();
        let a = rect(&mut s, Some(red()));
        let (op, id) = build_create_color_style(&s.graph, "Brand", Some(a)).unwrap();
        s.apply(op).unwrap();
        let (op, _) = build_create_color_style(&s.graph, "Other", None).unwrap();
        s.apply(op).unwrap();
        assert!(build_rename_style(&s.graph, &id, "Other").is_err(), "names stay unique");
        s.apply(build_rename_style(&s.graph, &id, "Primary").unwrap().unwrap()).unwrap();
        assert_eq!(s.graph.styles().colors[0].name, "Primary");

        assert!(build_detach_style(&s.graph, &[a], StyleKind::Stroke).is_none());
        s.apply(build_detach_style(&s.graph, &[a], StyleKind::Fill).unwrap()).unwrap();
        let d = s.graph.get(a).unwrap();
        assert_eq!((d.fill_style.clone(), d.fills.clone()), (None, vec![red()]));
        assert!(s.undo());
        assert_eq!(s.graph.get(a).unwrap().fill_style.as_deref(), Some(id.as_str()));
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn duplicate_keeps_references_and_info_lists_styles() {
        let (mut s, dir) = session();
        let a = rect(&mut s, Some(red()));
        let (op, id) = build_create_color_style(&s.graph, "Brand", Some(a)).unwrap();
        s.apply(op).unwrap();
        let (ops, new) = stratum_core::scene::duplicate_ops(&s.graph, &[a], (10.0, 0.0), new_node_id);
        s.apply(Op::Batch(ops)).unwrap();
        assert_eq!(s.graph.get(new[0]).unwrap().fill_style.as_deref(), Some(id.as_str()));
        let info = styles_info(s.graph.styles());
        assert_eq!((info.colors[0].name.as_str(), info.colors[0].color.as_str()), ("Brand", "#ff0000ff"));
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }
}
