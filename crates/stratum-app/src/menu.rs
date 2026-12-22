//! Native application menu. File and Edit actions run here; zoom actions need view state, so
//! they are forwarded to the frontend as a `menu-action` event.

use std::path::PathBuf;

use tauri::menu::{MenuBuilder, MenuEvent, MenuItemBuilder, SubmenuBuilder};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, FilePath};
use tauri_specta::Event;

use crate::commands::{self, AppState, CommandResult};
use crate::events::{CommandFailed, MenuAction};

/// An action chosen from the menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    New,
    Open,
    ImportStratum,
    ExportStratum,
    ExportPng,
    ExportJpeg,
    ExportSvg,
    ExportPdf,
    ImportImage,
    Undo,
    Redo,
    Delete,
    Duplicate,
    ZoomIn,
    ZoomOut,
    ZoomToFit,
}

const ITEMS: &[(&str, Action)] = &[
    ("file-new", Action::New),
    ("file-open", Action::Open),
    ("file-import-stratum", Action::ImportStratum),
    ("file-export-stratum", Action::ExportStratum),
    ("file-export-png", Action::ExportPng),
    ("file-export-jpeg", Action::ExportJpeg),
    ("file-export-svg", Action::ExportSvg),
    ("file-export-pdf", Action::ExportPdf),
    ("file-import-image", Action::ImportImage),
    ("edit-undo", Action::Undo),
    ("edit-redo", Action::Redo),
    ("edit-delete", Action::Delete),
    ("edit-duplicate", Action::Duplicate),
    ("view-zoom-in", Action::ZoomIn),
    ("view-zoom-out", Action::ZoomOut),
    ("view-zoom-to-fit", Action::ZoomToFit),
];

/// Maps a menu item id to its action.
pub fn action_for(id: &str) -> Option<Action> {
    ITEMS.iter().find(|(i, _)| *i == id).map(|(_, a)| *a)
}

/// The event payload the frontend handles for a view action.
pub fn view_action_name(a: Action) -> Option<&'static str> {
    match a {
        Action::ZoomIn => Some("zoom-in"),
        Action::ZoomOut => Some("zoom-out"),
        Action::ZoomToFit => Some("zoom-to-fit"),
        _ => None,
    }
}

/// Builds the menu, attaches it to the app and routes its events.
///
/// `Delete` and `Shift+1` have no accelerator here: as menu accelerators they would swallow
/// those keys in text fields, so the frontend keeps handling them (skipping editable targets).
pub fn install(app: &AppHandle) -> tauri::Result<()> {
    let item = |id: &str, text: &str, accel: Option<&str>| {
        let b = MenuItemBuilder::with_id(id, text);
        match accel {
            Some(a) => b.accelerator(a).build(app),
            None => b.build(app),
        }
    };
    let export = SubmenuBuilder::new(app, "Export")
        .item(&item("file-export-png", "PNG...", Some("CmdOrCtrl+Shift+E"))?)
        .item(&item("file-export-jpeg", "JPEG...", None)?)
        .item(&item("file-export-svg", "SVG...", None)?)
        .item(&item("file-export-pdf", "PDF...", None)?)
        .item(&item("file-export-stratum", "Stratum (.stratum.json)...", None)?)
        .build()?;
    let file = SubmenuBuilder::new(app, "File")
        .item(&item("file-new", "New", Some("CmdOrCtrl+N"))?)
        .item(&item("file-open", "Open...", Some("CmdOrCtrl+O"))?)
        .separator()
        .item(&item("file-import-stratum", "Import .stratum...", None)?)
        .item(&export)
        .item(&item("file-import-image", "Import image...", None)?)
        .separator()
        .quit()
        .build()?;
    let edit = SubmenuBuilder::new(app, "Edit")
        .item(&item("edit-undo", "Undo", Some("CmdOrCtrl+Z"))?)
        .item(&item("edit-redo", "Redo", Some("CmdOrCtrl+Shift+Z"))?)
        .separator()
        .item(&item("edit-duplicate", "Duplicate", Some("CmdOrCtrl+D"))?)
        .item(&item("edit-delete", "Delete", None)?)
        .build()?;
    let view = SubmenuBuilder::new(app, "View")
        .item(&item("view-zoom-in", "Zoom in", Some("CmdOrCtrl+="))?)
        .item(&item("view-zoom-out", "Zoom out", Some("CmdOrCtrl+-"))?)
        .item(&item("view-zoom-to-fit", "Zoom to fit", None)?)
        .build()?;
    let menu = MenuBuilder::new(app).items(&[&file, &edit, &view]).build()?;
    app.set_menu(menu)?;
    app.on_menu_event(|app, event: MenuEvent| {
        if let Some(action) = action_for(event.id().as_ref()) {
            run(app, action);
        }
    });
    Ok(())
}

/// Runs an action. Dialogs block, so file actions run on a worker thread.
fn run(app: &AppHandle, action: Action) {
    if let Some(name) = view_action_name(action) {
        let _ = MenuAction { action: name.to_string() }.emit(app);
        return;
    }
    // While the text editor is open, Undo and Redo belong to its text, not the document.
    if matches!(action, Action::Undo | Action::Redo) && editing_text(app) {
        let name = if action == Action::Undo { "text-undo" } else { "text-redo" };
        let _ = MenuAction { action: name.to_string() }.emit(app);
        return;
    }
    let app = app.clone();
    std::thread::spawn(move || {
        if let Err(e) = perform(&app, action) {
            let _ = CommandFailed { message: e.to_string() }.emit(&app);
        }
    });
}

fn editing_text(app: &AppHandle) -> bool {
    app.try_state::<AppState>().is_some_and(|s| s.editing_text.lock().unwrap_or_else(|p| p.into_inner()).is_some())
}

fn path_of(p: Option<FilePath>) -> CommandResult<Option<String>> {
    match p {
        None => Ok(None),
        Some(p) => {
            let p: PathBuf = p.into_path().map_err(commands::failed)?;
            Ok(Some(p.to_string_lossy().into_owned()))
        }
    }
}

/// Dialog filter label and file extension for an image/vector export action.
pub fn export_kind(a: Action) -> Option<(&'static str, &'static str)> {
    match a {
        Action::ExportPng => Some(("PNG", "png")),
        Action::ExportJpeg => Some(("JPEG", "jpg")),
        Action::ExportSvg => Some(("SVG", "svg")),
        Action::ExportPdf => Some(("PDF", "pdf")),
        _ => None,
    }
}

/// The name of the first exported node, or "Untitled" for the whole page.
fn suggested_name(state: &tauri::State<'_, AppState>, node_ids: Option<&[String]>) -> String {
    let name = node_ids.and_then(|ids| ids.first()).and_then(|id| {
        let id = commands::parse_id(id).ok()?;
        let guard = commands::lock_session(state);
        let name = guard.as_ref()?.graph.get(id)?.name.clone();
        Some(name)
    });
    match name {
        Some(n) if !n.trim().is_empty() => n,
        _ => "Untitled".to_string(),
    }
}

fn perform(app: &AppHandle, action: Action) -> CommandResult<()> {
    let state = app.state::<AppState>();
    let dialog = app.dialog().file();
    match action {
        Action::New => commands::new_document(app.clone(), state),
        Action::Open => match path_of(dialog.blocking_pick_folder())? {
            Some(p) => commands::open_document(app.clone(), state, p),
            None => Ok(()),
        },
        Action::ImportStratum => {
            match path_of(dialog.add_filter("Stratum file", &["json"]).blocking_pick_file())? {
                Some(p) => commands::import_stratum(app.clone(), state, p),
                None => Ok(()),
            }
        }
        Action::ExportStratum => {
            let picked = dialog
                .add_filter("Stratum file", &["json"])
                .set_file_name("design.stratum.json")
                .blocking_save_file();
            match path_of(picked)? {
                Some(p) => commands::export_stratum(state, p),
                None => Ok(()),
            }
        }
        Action::ExportPng | Action::ExportJpeg | Action::ExportSvg | Action::ExportPdf => {
            let (label, ext) = export_kind(action).unwrap_or(("PNG", "png"));
            let ids = crate::layers::get_selection(app.state::<AppState>());
            let node_ids = if ids.is_empty() { None } else { Some(ids) };
            let name = suggested_name(&state, node_ids.as_deref());
            let picked = dialog.add_filter(label, &[ext]).set_file_name(format!("{name}.{ext}")).blocking_save_file();
            let Some(path) = path_of(picked)? else { return Ok(()) };
            match action {
                Action::ExportPng => crate::export::export_image(app.clone(), state, path, "png".into(), 1.0, Some(90), node_ids),
                Action::ExportJpeg => crate::export::export_image(app.clone(), state, path, "jpeg".into(), 1.0, Some(90), node_ids),
                Action::ExportSvg => crate::export::export_svg_file(state, path, node_ids),
                _ => crate::export::export_pdf_file(state, path, node_ids),
            }
        }
        Action::ImportImage => {
            let picked = dialog
                .add_filter("Images", &["png", "jpg", "jpeg", "gif", "webp"])
                .blocking_pick_file();
            match path_of(picked)? {
                Some(p) => commands::import_image(app.clone(), state, p).map(|_| ()),
                None => Ok(()),
            }
        }
        Action::Undo => commands::undo(app.clone(), state),
        Action::Redo => commands::redo(app.clone(), state),
        Action::Delete => {
            let ids = crate::layers::get_selection(app.state::<AppState>());
            if ids.is_empty() {
                return Ok(());
            }
            commands::delete_nodes(app.clone(), state, ids)
        }
        Action::Duplicate => commands::duplicate_selection(app.clone(), state),
        Action::ZoomIn | Action::ZoomOut | Action::ZoomToFit => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_item_id_maps_to_its_action() {
        assert_eq!(action_for("file-new"), Some(Action::New));
        assert_eq!(action_for("edit-redo"), Some(Action::Redo));
        assert_eq!(action_for("edit-duplicate"), Some(Action::Duplicate));
        assert_eq!(action_for("view-zoom-to-fit"), Some(Action::ZoomToFit));
        assert_eq!(action_for("file-export-png"), Some(Action::ExportPng));
        assert_eq!(action_for("file-export-jpeg"), Some(Action::ExportJpeg));
        assert_eq!(action_for("file-export-svg"), Some(Action::ExportSvg));
        assert_eq!(action_for("file-export-pdf"), Some(Action::ExportPdf));
        assert_eq!(action_for("file-export-stratum"), Some(Action::ExportStratum));
        assert_eq!(export_kind(Action::ExportJpeg), Some(("JPEG", "jpg")));
        assert_eq!(export_kind(Action::Open), None);
        assert_eq!(action_for("nope"), None);
        let mut ids: Vec<_> = ITEMS.iter().map(|(i, _)| *i).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), ITEMS.len());
    }

    #[test]
    fn only_zoom_actions_go_to_the_frontend() {
        assert_eq!(view_action_name(Action::ZoomIn), Some("zoom-in"));
        assert_eq!(view_action_name(Action::ZoomOut), Some("zoom-out"));
        assert_eq!(view_action_name(Action::ZoomToFit), Some("zoom-to-fit"));
        assert_eq!(view_action_name(Action::Undo), None);
        assert_eq!(view_action_name(Action::Open), None);
    }
}
