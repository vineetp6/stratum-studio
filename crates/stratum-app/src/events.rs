//! Backend-to-frontend event channels. Event names are the kebab-case form of
//! the struct name (e.g. `SceneChanged` is `scene-changed`).

use serde::{Deserialize, Serialize};
use specta::Type;

/// The Scene_Graph changed; the frontend should refresh its layer projection.
#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct SceneChanged {
    pub changed_ids: Vec<String>,
}

/// The selection changed.
#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct SelectionChanged {
    pub selected_ids: Vec<String>,
}

/// An autosave or explicit save failed.
#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct SaveFailed {
    pub message: String,
}

/// No usable GPU adapter was found.
#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct GpuUnavailable {
    pub attempted_backends: Vec<String>,
    pub message: String,
}

/// A blob referenced by a node is missing from the Blob_Store.
#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct MissingAsset {
    pub node_id: String,
    pub hash: String,
}

/// A new frame is ready; fetch it with the `take_frame` command.
#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct FrameReady {
    pub width: u32,
    pub height: u32,
}

/// A menu action failed (for example a file dialog command); show the message to the user.
#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct CommandFailed {
    pub message: String,
}

/// A menu action that needs view state; the frontend performs it. `action` is `zoom-in`,
/// `zoom-out` or `zoom-to-fit`.
#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
pub struct MenuAction {
    pub action: String,
}
