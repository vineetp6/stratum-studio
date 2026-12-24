//! Inspector support: a read command returning the selected nodes' properties, and the
//! wire format for fills and strokes accepted by `set_props` (see `commands::props_op`).
//!
//! Wire format of a paint: `{"kind":"solid","color":"#rrggbb"}` (or `#rrggbbaa`) or
//! `{"kind":"image","hash":"..."}`. A stroke is `{"paint": <paint>, "width": <number>}`.

use serde::Serialize;
use specta::Type;
use stratum_core::scene::{NodeData, NodeKind, Paint, Rgba, Stroke, TextAlign, Variables};
use tauri::State;

use crate::commands::{failed, format_id, lock_selection, lock_session, parse_id, AppState, CommandResult, NodeIdString};

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct PaintInfo {
    /// `"solid"` or `"image"`.
    pub kind: String,
    /// `#rrggbbaa` for solid paints.
    pub color: Option<String>,
    /// Blob hash for image paints.
    pub hash: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct StrokeInfo {
    pub paint: PaintInfo,
    pub width: f64,
}

/// Text style of a text node. `text_align` is `left`, `center` or `right`.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct TextStyleInfo {
    pub font_family: String,
    pub font_size: f64,
    pub font_weight: u32,
    /// Line height as a multiple of the size.
    pub line_height: f64,
    pub letter_spacing: f64,
    pub text_align: String,
}

/// The variable a node property is bound to.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct BindingInfo {
    pub variable_id: String,
    pub name: String,
}

/// The Inspector-visible properties of one node.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct NodeProps {
    pub id: NodeIdString,
    pub kind: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub opacity: f64,
    pub corner_radius: f64,
    /// Polygon vertex count or star point count; 0 for other kinds.
    pub point_count: u32,
    /// Star inner radius divided by outer radius.
    pub inner_ratio: f64,
    pub fills: Vec<PaintInfo>,
    pub strokes: Vec<StrokeInfo>,
    /// Present for text nodes.
    pub text: Option<TextStyleInfo>,
    /// Id of the colour style the first fill follows.
    pub fill_style: Option<String>,
    /// Id of the colour style the first stroke follows.
    pub stroke_style: Option<String>,
    /// Id of the text style a text node follows.
    pub text_style: Option<String>,
    /// Bound properties (`fill`, `stroke`, `opacity`, `corner_radius`, `width`, `height`,
    /// `visible`, `text`) and the variable each follows.
    pub bindings: std::collections::BTreeMap<String, BindingInfo>,
}

fn channel(v: f64) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0).round() as u8
}

fn paint_info(p: &Paint) -> PaintInfo {
    match p {
        Paint::Solid(c) => PaintInfo {
            kind: "solid".into(),
            color: Some(format!("#{:02x}{:02x}{:02x}{:02x}", channel(c.r), channel(c.g), channel(c.b), channel(c.a))),
            hash: None,
        },
        Paint::Image { hash } => PaintInfo { kind: "image".into(), color: None, hash: Some(hash.clone()) },
    }
}

pub fn node_props(d: &NodeData, vars: &Variables) -> NodeProps {
    NodeProps {
        id: format_id(d.id),
        kind: match d.kind {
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
        .into(),
        x: d.x,
        y: d.y,
        w: d.w,
        h: d.h,
        opacity: d.opacity,
        corner_radius: d.corner_radius,
        point_count: d.point_count,
        inner_ratio: d.inner_ratio,
        fills: d.fills.iter().map(paint_info).collect(),
        strokes: d.strokes.iter().map(|s| StrokeInfo { paint: paint_info(&s.paint), width: s.width }).collect(),
        text: d.text.as_ref().filter(|_| d.kind == NodeKind::Text).map(|t| TextStyleInfo {
            font_family: t.family.clone(),
            font_size: t.size,
            font_weight: u32::from(t.weight),
            line_height: t.line_height,
            letter_spacing: t.letter_spacing,
            text_align: match t.align {
                TextAlign::Left => "left",
                TextAlign::Center => "center",
                TextAlign::Right => "right",
            }
            .into(),
        }),
        fill_style: d.fill_style.clone(),
        stroke_style: d.stroke_style.clone(),
        text_style: d.text_style.clone(),
        bindings: d
            .bindings
            .iter()
            .filter_map(|(p, id)| vars.find_variable(id).map(|(_, v)| (p.clone(), BindingInfo { variable_id: id.clone(), name: v.name.clone() })))
            .collect(),
    }
}

/// Properties of the given nodes, skipping ids that no longer exist.
#[tauri::command]
#[specta::specta]
pub fn get_node_props(state: State<'_, AppState>, ids: Vec<NodeIdString>) -> CommandResult<Vec<NodeProps>> {
    let guard = lock_session(&state);
    let Some(session) = guard.as_ref() else { return Ok(Vec::new()) };
    let mut out = Vec::new();
    for s in &ids {
        if let Some(d) = session.graph.get(parse_id(s)?) {
            out.push(node_props(d, session.graph.variables()));
        }
    }
    Ok(out)
}

/// Properties of the currently selected nodes.
#[tauri::command]
#[specta::specta]
pub fn selected_props(state: State<'_, AppState>) -> CommandResult<Vec<NodeProps>> {
    let ids = lock_selection(&state).clone();
    get_node_props(state, ids)
}

pub(crate) fn parse_hex(s: &str) -> CommandResult<Rgba> {
    let h = s.strip_prefix('#').ok_or_else(|| failed(format!("invalid color `{s}`")))?;
    if !(h.len() == 6 || h.len() == 8) || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(failed(format!("invalid color `{s}`")));
    }
    let byte = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).map(|v| f64::from(v) / 255.0).map_err(failed);
    let a = if h.len() == 8 { byte(6)? } else { 1.0 };
    Ok(Rgba { r: byte(0)?, g: byte(2)?, b: byte(4)?, a })
}

fn parse_paint(v: &serde_json::Value) -> CommandResult<Paint> {
    let kind = v.get("kind").and_then(|k| k.as_str()).ok_or_else(|| failed("paint needs a `kind`"))?;
    match kind {
        "solid" => {
            let c = v.get("color").and_then(|c| c.as_str()).ok_or_else(|| failed("solid paint needs a `color`"))?;
            Ok(Paint::Solid(parse_hex(c)?))
        }
        "image" => {
            let h = v.get("hash").and_then(|c| c.as_str()).ok_or_else(|| failed("image paint needs a `hash`"))?;
            Ok(Paint::Image { hash: h.to_string() })
        }
        other => Err(failed(format!("unknown paint kind `{other}`"))),
    }
}

/// Parses the `fills` value of a props patch.
pub(crate) fn parse_fills(v: &serde_json::Value) -> CommandResult<Vec<Paint>> {
    v.as_array().ok_or_else(|| failed("`fills` must be an array"))?.iter().map(parse_paint).collect()
}

/// Parses the `strokes` value of a props patch.
pub(crate) fn parse_strokes(v: &serde_json::Value) -> CommandResult<Vec<Stroke>> {
    v.as_array()
        .ok_or_else(|| failed("`strokes` must be an array"))?
        .iter()
        .map(|s| {
            let paint = parse_paint(s.get("paint").ok_or_else(|| failed("stroke needs a `paint`"))?)?;
            let width = s.get("width").and_then(|w| w.as_f64()).ok_or_else(|| failed("stroke `width` must be a number"))?;
            if !width.is_finite() || width < 0.0 {
                return Err(failed("stroke `width` must be non-negative"));
            }
            Ok(Stroke { paint, width })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{props_op, PropsPatch};
    use stratum_core::document::{new_document_dir_name, Session};
    use stratum_core::scene::{NodeId, Op};

    #[test]
    fn hex_round_trips() {
        let c = parse_hex("#ff8000").unwrap();
        assert_eq!((c.r, c.a), (1.0, 1.0));
        let p = paint_info(&Paint::Solid(parse_hex("#12345680").unwrap()));
        assert_eq!(p.color.as_deref(), Some("#12345680"));
        assert!(parse_hex("red").is_err());
        assert!(parse_hex("#12345").is_err());
    }

    #[test]
    fn fills_and_strokes_apply_through_props_op() {
        let dir = std::env::temp_dir().join(new_document_dir_name());
        let mut s = Session::create(dir, |_| {}).unwrap();
        let id = NodeId(7);
        let root = s.graph.root();
        s.apply(Op::Create {
            node: NodeData::new(id, NodeKind::Rectangle, 0.0, 0.0, 10.0, 10.0),
            parent: root,
            index: 0,
        })
        .unwrap();
        let json = r##"{"fills":[{"kind":"solid","color":"#ff0000"}],"strokes":[{"paint":{"kind":"solid","color":"#000000"},"width":2}],"corner_radius":4,"opacity":0.5}"##;
        let op = props_op(&[PropsPatch { node_id: format_id(id), json: json.into() }]).unwrap();
        s.apply(op).unwrap();
        let p = node_props(s.graph.get(id).unwrap(), s.graph.variables());
        assert_eq!(p.fills[0].color.as_deref(), Some("#ff0000ff"));
        assert_eq!(p.strokes[0].width, 2.0);
        assert_eq!((p.corner_radius, p.opacity), (4.0, 0.5));

        let bad = |j: &str| props_op(&[PropsPatch { node_id: format_id(id), json: j.into() }]).is_err();
        assert!(bad(r#"{"fills":[{"kind":"solid","color":"nope"}]}"#));
        assert!(bad(r#"{"strokes":[{"paint":{"kind":"image","hash":"h"},"width":-1}]}"#));
        assert!(bad(r#"{"fills":3}"#));
    }
}
