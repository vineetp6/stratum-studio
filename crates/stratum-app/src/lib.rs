//! Stratum Studio desktop shell (Tauri v2).

pub mod commands;
pub mod editing;
pub mod events;
pub mod export;
pub mod inspector;
pub mod layers;
pub mod menu;
pub mod page;
pub mod player;
pub mod prototype;
pub mod render;
pub mod text;

use specta_typescript::Typescript;
use tauri_specta::{collect_commands, collect_events, Builder};

/// Builds the typed command/event registry used both at runtime and for binding export.
pub fn builder() -> Builder<tauri::Wry> {
    Builder::<tauri::Wry>::new()
        .commands(collect_commands![
            commands::core_version,
            commands::gpu_status,
            commands::new_document,
            commands::open_document,
            commands::export_stratum,
            commands::import_stratum,
            commands::begin_gesture,
            commands::update_gesture,
            commands::end_gesture,
            commands::create_node,
            commands::create_vector,
            commands::delete_nodes,
        commands::duplicate_selection,
            commands::selection_bounds,
            commands::set_props,
            commands::reparent,
            commands::reorder,
            commands::undo,
            commands::redo,
            commands::set_viewport,
            commands::zoom_to_fit,
            commands::set_canvas_size,
            commands::take_frame,
            commands::import_image,
            export::export_image,
            export::export_svg_file,
            export::export_pdf_file,
            export::pick_save_path,
            export::pick_folder,
            layers::layer_tree,
            layers::get_selection,
            layers::set_selection,
            layers::select_at,
            inspector::get_node_props,
            inspector::selected_props,
            page::get_page_settings,
            page::set_page_settings,
            prototype::get_interactions,
            prototype::set_interactions,
            prototype::get_prototype,
            prototype::set_prototype,
            prototype::prototype_overlay,
            prototype::frame_at,
            player::player_hotspots,
            player::render_frame_png,
            player::open_url,
            text::get_text_edit_info,
            text::set_editing_text,
        ])
        .events(collect_events![
            events::SceneChanged,
            events::SelectionChanged,
            events::SaveFailed,
            events::GpuUnavailable,
            events::MissingAsset,
            events::FrameReady,
            events::CommandFailed,
            events::MenuAction,
        ])
}

/// Path of the generated TypeScript bindings.
fn bindings_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../frontend/src/bindings.ts")
}

/// Writes the TypeScript bindings to `frontend/src/bindings.ts`.
pub fn export_bindings(builder: &Builder<tauri::Wry>) {
    builder
        .export(Typescript::default(), bindings_path())
        .expect("failed to export TypeScript bindings");
}

pub fn run() {
    let builder = builder();

    #[cfg(debug_assertions)]
    export_bindings(&builder);

    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(builder.invoke_handler())
        .setup(move |app| {
            builder.mount_events(app);
            menu::install(app.handle())?;
            tauri::Manager::manage(app, commands::AppState::default());
            // A GPU failure is reported through gpu-unavailable; the app keeps running.
            let render = render::start_app_render(app.handle());
            tauri::Manager::manage(app, render);
            // Without an open document every edit command fails, so open one now.
            if let Err(e) = commands::open_startup_document(app.handle()) {
                eprintln!("could not open a document at startup: {e:?}");
            }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running Stratum Studio");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_bindings_to_disk() {
        export_bindings(&builder());
        let ts = std::fs::read_to_string(bindings_path()).unwrap();
        for name in [
            "scene-changed",
            "selection-changed",
            "save-failed",
            "gpu-unavailable",
            "missing-asset",
        ] {
            assert!(ts.contains(name), "bindings missing event {name}");
        }
    }
}
