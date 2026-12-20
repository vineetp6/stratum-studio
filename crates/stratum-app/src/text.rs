//! Support for the on-canvas text editor: what the overlay needs to match a text node, and
//! the "editing" mark that hides the node in the renderer while its overlay is open.

use serde::Serialize;
use specta::Type;
use stratum_core::scene::{NodeKind, Paint, SceneGraph, TextAlign};
use tauri::{AppHandle, State};

use crate::commands::{failed, format_id, lock_session, parse_id, AppState, CommandResult, NodeIdString};

/// A text node as the editor overlay needs it. Position and size are in world space.
#[derive(Debug, Clone, PartialEq, Serialize, Type)]
pub struct TextEditInfo {
    pub id: NodeIdString,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    pub string: String,
    pub family: String,
    pub size: f64,
    pub weight: u16,
    /// Line height as a multiple of the size.
    pub line_height: f64,
    pub letter_spacing: f64,
    /// `left`, `center` or `right`.
    pub align: String,
    pub auto_width: bool,
    /// CSS colour of the first solid fill, opacity included.
    pub color: String,
}

/// The editor info for `id`, or `None` when it is not a text node.
pub fn edit_info(graph: &SceneGraph, id: stratum_core::scene::NodeId) -> Option<TextEditInfo> {
    let d = graph.get(id)?;
    let t = d.text.as_ref().filter(|_| d.kind == NodeKind::Text)?;
    let (x, y, w, h) = graph.world_bounds(id)?;
    let c = d
        .fills
        .iter()
        .find_map(|f| match f {
            Paint::Solid(c) => Some(*c),
            Paint::Image { .. } => None,
        })
        .unwrap_or(stratum_core::scene::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 });
    let ch = |v: f64| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let alpha = (c.a * d.opacity).clamp(0.0, 1.0);
    Some(TextEditInfo {
        id: format_id(id),
        x,
        y,
        w,
        h,
        string: t.string.clone(),
        family: t.family.clone(),
        size: t.size,
        weight: t.weight,
        line_height: t.line_height,
        letter_spacing: t.letter_spacing,
        align: match t.align {
            TextAlign::Left => "left",
            TextAlign::Center => "center",
            TextAlign::Right => "right",
        }
        .into(),
        auto_width: t.auto_width,
        color: format!("rgba({}, {}, {}, {})", ch(c.r), ch(c.g), ch(c.b), alpha),
    })
}

/// Returns what the editor overlay needs for text node `id`, or `None` if it is not a text node.
#[tauri::command]
#[specta::specta]
pub fn get_text_edit_info(state: State<'_, AppState>, id: NodeIdString) -> CommandResult<Option<TextEditInfo>> {
    let id = parse_id(&id)?;
    let guard = lock_session(&state);
    let session = guard.as_ref().ok_or_else(|| failed("no document is open"))?;
    Ok(edit_info(&session.graph, id))
}

/// Marks text node `id` as being edited (or clears the mark with `None`). While marked, the
/// renderer skips the node and Edit > Undo/Redo are sent to the editor.
#[tauri::command]
#[specta::specta]
pub fn set_editing_text(app: AppHandle, state: State<'_, AppState>, id: Option<NodeIdString>) -> CommandResult<()> {
    let id = id.as_deref().map(parse_id).transpose()?;
    *state.editing_text.lock().unwrap_or_else(|p| p.into_inner()) = id;
    crate::render::redraw(&app);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::{props_op_in, PropsPatch};
    use crate::editing::build_create;
    use stratum_core::document::Session;
    use stratum_core::scene::{NodeKind, Op};

    fn session() -> (Session, std::path::PathBuf) {
        let dir = std::env::temp_dir()
            .join(format!("stratum-text-{}-{}", std::process::id(), stratum_core::document::new_document_dir_name()));
        (Session::create(&dir, |_| {}).unwrap(), dir)
    }

    fn text_patch(id: stratum_core::scene::NodeId, json: &str) -> PropsPatch {
        PropsPatch { node_id: format_id(id), json: json.into() }
    }

    #[test]
    fn click_makes_auto_width_text_and_drag_makes_fixed_width() {
        let (mut s, dir) = session();
        let (op, click) = build_create(&s.graph, NodeKind::Text, (5.0, 5.0, 0.0, 0.0), None);
        s.apply(op).unwrap();
        let (op, drag) = build_create(&s.graph, NodeKind::Text, (5.0, 50.0, 120.0, 40.0), None);
        s.apply(op).unwrap();
        let info = edit_info(&s.graph, click).unwrap();
        assert!(info.auto_width && info.string.is_empty());
        assert_eq!(info.color, "rgba(0, 0, 0, 1)");
        let info = edit_info(&s.graph, drag).unwrap();
        assert!(!info.auto_width);
        assert_eq!((info.w, info.h), (120.0, 40.0));
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn committing_text_sets_string_fits_bounds_and_undoes_in_one_step() {
        let (mut s, dir) = session();
        let (op, id) = build_create(&s.graph, NodeKind::Text, (5.0, 5.0, 0.0, 0.0), None);
        s.apply(op).unwrap();
        let before = s.history.undo_entries().len();
        let op = props_op_in(&s.graph, &[text_patch(id, r#"{"text":"hello world"}"#)]).unwrap();
        s.apply(op).unwrap();
        let d = s.graph.get(id).unwrap();
        assert_eq!(d.text.as_ref().unwrap().string, "hello world");
        // 16px text: auto width follows the content, height is one 1.2 line.
        assert!(d.w > 40.0 && d.w < 140.0 && d.w != 100.0, "w = {}", d.w);
        assert!((d.h - 16.0 * 1.2).abs() < 1e-6);
        assert_eq!(s.history.undo_entries().len(), before + 1);
        assert!(s.undo());
        let d = s.graph.get(id).unwrap();
        assert_eq!((d.text.as_ref().unwrap().string.as_str(), d.w, d.h), ("", 100.0, 24.0));
        assert!(s.redo());
        assert_eq!(s.graph.get(id).unwrap().text.as_ref().unwrap().string, "hello world");
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn fixed_width_text_keeps_width_and_grows_height_when_wrapping() {
        let (mut s, dir) = session();
        let (op, id) = build_create(&s.graph, NodeKind::Text, (0.0, 0.0, 60.0, 30.0), None);
        s.apply(op).unwrap();
        let op = props_op_in(&s.graph, &[text_patch(id, r#"{"text":"one two three four five six"}"#)]).unwrap();
        s.apply(op).unwrap();
        let d = s.graph.get(id).unwrap();
        assert_eq!(d.w, 60.0);
        assert!(d.h > 16.0 * 1.2 * 2.5, "h = {}", d.h);
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn style_changes_validate_refit_and_undo_in_one_step() {
        let (mut s, dir) = session();
        let (op, id) = build_create(&s.graph, NodeKind::Text, (5.0, 5.0, 0.0, 0.0), None);
        s.apply(op).unwrap();
        let op = props_op_in(&s.graph, &[text_patch(id, r#"{"text":"hello"}"#)]).unwrap();
        s.apply(op).unwrap();
        let (w0, h0) = { let d = s.graph.get(id).unwrap(); (d.w, d.h) };
        let before = s.history.undo_entries().len();
        let json = r#"{"font_size":32,"font_weight":700,"line_height":1.5,"letter_spacing":2,"text_align":"center"}"#;
        s.apply(props_op_in(&s.graph, &[text_patch(id, json)]).unwrap()).unwrap();
        let d = s.graph.get(id).unwrap();
        let t = d.text.as_ref().unwrap();
        assert_eq!((t.size, t.weight, t.line_height, t.letter_spacing, t.align), (32.0, 700, 1.5, 2.0, TextAlign::Center));
        assert_eq!(t.string, "hello");
        assert!(d.w > w0 * 1.8, "auto width follows size: {} vs {w0}", d.w);
        assert!((d.h - 48.0).abs() < 1e-6 && d.h > h0);
        assert_eq!(s.history.undo_entries().len(), before + 1);
        assert!(s.undo());
        let d = s.graph.get(id).unwrap();
        assert_eq!((d.w, d.h, d.text.as_ref().unwrap().size), (w0, h0, 16.0));
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn style_changes_keep_fixed_width_and_reject_bad_values() {
        let (mut s, dir) = session();
        let (op, id) = build_create(&s.graph, NodeKind::Text, (0.0, 0.0, 60.0, 30.0), None);
        s.apply(op).unwrap();
        s.apply(props_op_in(&s.graph, &[text_patch(id, r#"{"text":"one two three"}"#)]).unwrap()).unwrap();
        let h0 = s.graph.get(id).unwrap().h;
        s.apply(props_op_in(&s.graph, &[text_patch(id, r#"{"font_size":30}"#)]).unwrap()).unwrap();
        let d = s.graph.get(id).unwrap();
        assert_eq!(d.w, 60.0);
        assert!(d.h > h0);
        let bad = |j: &str| props_op_in(&s.graph, &[text_patch(id, j)]).is_err();
        for j in [
            r#"{"font_size":0}"#,
            r#"{"font_size":1001}"#,
            r#"{"font_weight":450}"#,
            r#"{"font_weight":0}"#,
            r#"{"font_weight":1000}"#,
            r#"{"line_height":0}"#,
            r#"{"letter_spacing":"x"}"#,
            r#"{"text_align":"justify"}"#,
            r#"{"font_family":"Comic Sans"}"#,
        ] {
            assert!(bad(j), "{j}");
        }
        assert!(!bad(r#"{"font_family":"Noto Sans","font_size":1000,"font_weight":900}"#));
        let (op, rect) = build_create(&s.graph, NodeKind::Rectangle, (0.0, 0.0, 10.0, 10.0), None);
        s.apply(op).unwrap();
        assert!(props_op_in(&s.graph, &[text_patch(rect, r#"{"font_size":12}"#)]).is_err());
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_text_deletes_the_node_and_rejects_non_text() {
        let (mut s, dir) = session();
        let (op, id) = build_create(&s.graph, NodeKind::Text, (0.0, 0.0, 0.0, 0.0), None);
        s.apply(op).unwrap();
        let op = props_op_in(&s.graph, &[text_patch(id, r#"{"text":""}"#)]).unwrap();
        assert!(matches!(&op, Op::Batch(v) if matches!(v[0], Op::Delete { .. })));
        s.apply(op).unwrap();
        assert!(!s.graph.contains(id));
        assert!(s.undo());
        assert!(s.graph.contains(id));
        let (op, rect) = build_create(&s.graph, NodeKind::Rectangle, (0.0, 0.0, 10.0, 10.0), None);
        s.apply(op).unwrap();
        assert!(props_op_in(&s.graph, &[text_patch(rect, r#"{"text":""}"#)]).is_err());
        assert!(props_op_in(&s.graph, &[text_patch(rect, r#"{"text":"x"}"#)]).is_err());
        assert!(props_op_in(&s.graph, &[text_patch(id, r#"{"text":5}"#)]).is_err());
        drop(s);
        let _ = std::fs::remove_dir_all(dir);
    }
}
