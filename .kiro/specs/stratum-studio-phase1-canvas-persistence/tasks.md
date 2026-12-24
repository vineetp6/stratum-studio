# Implementation Plan: Stratum Studio Phase 1 (Canvas, Scene Graph and Persistence)

## Overview

Build the pure Rust `stratum-core` crate first (scene graph, ops, spatial index, viewport, snapping, history, serializer), then persistence and the blob store, then the `vello`/`wgpu` renderer, the React frontend and the document lifecycle, and finally the large-file performance work. Property tests use `proptest` (Rust) and are marked optional.

## Notes

- Tasks marked `*` are optional property-based tests and can be skipped for a faster MVP.
- Each property test runs at least 100 cases and is tagged with its design property number.

## Tasks

- [x] 1. Scaffold the project
  - [x] 1.1 Create the Tauri v2 app with a Cargo workspace (`stratum-core`, `stratum-app`), React 18 + TypeScript + Tailwind frontend, and CI for Windows, macOS and Linux
    - _Requirements: 1.1, 1.2_
  - [x] 1.2 Add `tauri-specta` and the typed Command_Layer skeleton with event channels (`scene-changed`, `selection-changed`, `save-failed`, `gpu-unavailable`, `missing-asset`)
    - _Requirements: 1.5_

- [x] 2. Implement the scene graph and operations in `stratum-core`
  - [x] 2.1 Implement `NodeId`, `NodeData`, `NodeKind`, `SceneGraph`, and `Op` with inverse generation for create, delete, set-props and move
    - Enforce unique ids and the rule that only frames and the root have children
    - _Requirements: 4.1, 4.2, 4.3, 4.4, 4.5, 4.9_
  - [ ]* 2.2 Write property test for structural invariants
    - **Property 4: Scene graph structural invariants**
    - **Validates: Requirements 4.2, 4.3, 4.7**
  - [ ]* 2.3 Write property test for delete
    - **Property 5: Delete removes exactly the subtree**
    - **Validates: Requirements 4.5**
  - [x] 2.4 Implement `Reparent` (world-position preserving, cycle rejection) and `Reorder`
    - _Requirements: 4.6, 4.7, 4.8_
  - [ ]* 2.5 Write property test for reparent
    - **Property 6: Reparent preserves world bounds**
    - **Validates: Requirements 4.6**
  - [ ]* 2.6 Write property test for invalid reparent
    - **Property 7: Invalid reparent leaves graph unchanged**
    - **Validates: Requirements 4.7**
  - [ ]* 2.7 Write property test for reorder
    - **Property 8: Reorder sets sibling position**
    - **Validates: Requirements 4.8, 8.5**

- [x] 3. Implement the spatial index and hit testing
  - [x] 3.1 Implement `SpatialIndex` with `rstar`, updated inside `SceneGraph::apply`, including subtree updates when a frame moves
    - _Requirements: 5.7, 7.1, 7.4_
  - [ ]* 3.2 Write property test for spatial queries
    - **Property 9: Spatial queries match brute force**
    - **Validates: Requirements 2.3, 5.3, 7.2, 7.3**
  - [x] 3.3 Implement `hit_test` and `query_rect` honoring draw order, visibility and lock
    - _Requirements: 5.1, 5.3, 7.2, 7.3, 8.7_
  - [ ]* 3.4 Write property test for hit testing
    - **Property 10: Hit test returns topmost**
    - **Validates: Requirements 5.1**
  - [ ]* 3.5 Write property test for index consistency
    - **Property 11: Index consistency after edits**
    - **Validates: Requirements 5.7, 7.4**

- [x] 4. Implement viewport math and snapping
  - [x] 4.1 Implement `Viewport` with `pan`, `zoom_at` (clamped to 0.02 to 256) and `fit`
    - _Requirements: 3.1, 3.2, 3.3, 3.4_
  - [ ]* 4.2 Write property test for pan
    - **Property 1: Viewport pan translation**
    - **Validates: Requirements 3.1**
  - [ ]* 4.3 Write property test for zoom
    - **Property 2: Zoom anchors the pointer and clamps**
    - **Validates: Requirements 3.2, 3.3**
  - [ ]* 4.4 Write property test for zoom to fit
    - **Property 3: Zoom to fit contains all nodes**
    - **Validates: Requirements 3.4**
  - [x] 4.5 Implement `snap` (6 screen px threshold converted to world units, edges and centers, disable modifier, guide output)
    - _Requirements: 6.1, 6.2, 6.3_
  - [ ]* 4.6 Write property test for snapping
    - **Property 15: Snapping picks nearest candidate within threshold**
    - **Validates: Requirements 6.1**

- [x] 5. Implement direct manipulation logic
  - [x] 5.1 Implement gesture handlers for move, resize (with proportional constraint) and marquee selection, with lock enforcement and f64 coordinates without rounding
    - _Requirements: 5.3, 5.4, 5.5, 5.6, 6.4, 8.7, 9.1, 9.2_
  - [ ]* 5.2 Write property test for move
    - **Property 12: Move applies delta to selection**
    - **Validates: Requirements 5.4**
  - [ ]* 5.3 Write property test for proportional resize
    - **Property 13: Proportional resize preserves aspect ratio**
    - **Validates: Requirements 5.6**
  - [ ]* 5.4 Write property test for locked nodes
    - **Property 14: Locked nodes are immutable under manipulation**
    - **Validates: Requirements 8.7**
  - [ ]* 5.5 Write property test for fractional preservation
    - **Property 16: Fractional coordinates are preserved**
    - **Validates: Requirements 6.4**

- [x] 6. Implement history
  - [x] 6.1 Implement `History` with commit, gesture grouping, undo, redo, redo-discard on new edit and empty-stack no-op
    - _Requirements: 11.1, 11.2, 11.3, 11.4, 11.7_
  - [ ]* 6.2 Write property test for undo
    - **Property 17: Undo inverts an edit**
    - **Validates: Requirements 11.1**
  - [ ]* 6.3 Write property test for redo
    - **Property 18: Redo restores an undone edit**
    - **Validates: Requirements 11.2, 11.5**

- [x] 7. Checkpoint: core logic
  - Ensure all `stratum-core` tests pass, ask the user if questions arise.

- [x] 8. Implement the canonical serializer
  - [x] 8.1 Implement `to_canonical_json` (sorted keys, flat node map, LF, two-space indent, trailing newline, canonical numbers, `formatVersion`) and `from_json` with schema validation, path-and-reason errors and newer-version rejection
    - _Requirements: 12.1, 12.2, 12.3, 12.4, 12.5, 12.9, 12.11, 12.12, 13.3_
  - [ ]* 8.2 Write property test for round trip
    - **Property 20: Serialization round trip**
    - **Validates: Requirements 12.7**
  - [ ]* 8.3 Write property test for idempotence
    - **Property 21: Canonical form is idempotent**
    - **Validates: Requirements 12.8**
  - [ ]* 8.4 Write property test for determinism
    - **Property 22: Serialization is deterministic and construction-order independent**
    - **Validates: Requirements 12.2, 12.6**
  - [ ]* 8.5 Write property test for formatting rules
    - **Property 23: Canonical formatting rules**
    - **Validates: Requirements 12.1, 12.3, 12.4**
  - [ ]* 8.6 Write property test for minimal diffs
    - **Property 24: Single property change yields minimal diff**
    - **Validates: Requirements 12.10**
  - [ ]* 8.7 Write property test for malformed input
    - **Property 25: Malformed input is rejected without side effects**
    - **Validates: Requirements 12.11**

- [x] 9. Implement the Document_Store
  - [x] 9.1 Implement the SQLite schema, WAL mode, schema version check, transactional edit-plus-history writes, persistence thread (500 ms flush) and the save-failure retry queue
    - _Requirements: 10.1, 10.2, 10.3, 10.4, 10.6, 10.7, 10.8_
  - [ ]* 9.2 Write property test for persistence
    - **Property 19: Persistence round trip**
    - **Validates: Requirements 10.4**
  - [x] 9.3 Persist and restore history; add crash-recovery (child process kill), fault-injection and newer-schema integration tests
    - _Requirements: 10.3, 10.5, 10.6, 10.7, 11.6_

- [x] 10. Implement the Blob_Store
  - [x] 10.1 Implement `put`/`get` at `blobs/sha256/<hash>` with atomic temp-and-rename, dedup and hash verification on read
    - _Requirements: 13.1, 13.2, 13.6_
  - [ ]* 10.2 Write property test for the blob store
    - **Property 26: Blob store is content-addressed and deduplicating**
    - **Validates: Requirements 13.1, 13.2**

- [x] 11. Checkpoint: serialization and persistence
  - Ensure all serializer, store and blob tests pass, ask the user if questions arise.

- [x] 12. Implement the renderer
  - [x] 12.1 Implement `RenderBackend` with `vello` on `wgpu`, render thread, `RenderSnapshot` built from `query_rect`, and drawing of frames, shapes and text with fill, stroke, radius, opacity and sub-pixel positions
    - _Requirements: 2.1, 2.2, 2.3, 2.4, 2.6_
  - [x] 12.2 Implement the async image loader (Blob_Store read, mip chain, GPU upload) and the missing-asset placeholder and event
    - _Requirements: 13.4, 13.5_
  - [x] 12.3 Handle adapter failure with a `gpu-unavailable` event and UI error banner while keeping the app open
    - _Requirements: 2.5_
  - [x] 12.4 Add headless golden-image tests for rendering properties and sub-pixel placement
    - _Requirements: 2.2, 2.6_

- [x] 13. Build the frontend
  - [x] 13.1 Implement `CanvasHost` forwarding pointer, wheel and key events as gesture commands, plus pan, zoom and zoom-to-fit controls
    - _Requirements: 1.4, 3.1, 3.2, 3.4, 5.1, 5.2_
  - [x] 13.2 Implement the virtualized `LayersPanel` with selection sync, rename, drag reparent/reorder, visibility and lock toggles
    - _Requirements: 8.1, 8.2, 8.3, 8.4, 8.5, 8.6_
  - [x] 13.3 Implement the `Inspector` for position, size, fill, stroke, corner radius and opacity
    - _Requirements: 5.8_
  - [x] 13.4 Implement creation tools (frame, rectangle, ellipse, text), scratchpad root placement, alignment-guide overlay and undo/redo shortcuts
    - _Requirements: 4.4, 6.2, 6.3, 9.1, 9.2, 11.1, 11.2_

- [x] 14. Implement the document lifecycle
  - [x] 14.1 Implement `new_document`, `open_document`, `export_stratum`, `import_stratum`, `import_image` and autosave wiring, writing the Stratum_File and blobs without touching Git metadata
    - _Requirements: 10.2, 10.4, 13.3, 14.1, 14.2, 14.3, 14.4, 14.5_
  - [x] 14.2 Add integration tests for offline operation and for export into a Git repository (clean diff after a single edit, `.git` untouched)
    - _Requirements: 1.3, 12.10, 14.5_

- [x] 15. Large-file paging and performance
  - [x] 15.1 Implement the compact resident node table with an LRU cache of full node data loaded from SQLite off the UI thread
    - _Requirements: 15.3, 15.5_
  - [x] 15.2 Build the 50,000-node benchmark harness (`criterion` for cull and hit-test, frame-time and RSS measurement for pan and open time) and record results against the targets
    - _Requirements: 15.1, 15.2, 15.4_

- [x] 16. Final checkpoint
  - Ensure all tests pass and benchmarks meet the targets on the Reference_Machine, ask the user if questions arise.

- [x] 17. Make the desktop app usable end to end
  - [x] 17.1 Open a document at startup and surface command errors
    - On launch, reopen the most recent document from the app data directory, or create a new one if none exists, so edit commands no longer fail with "no document is open"
    - Show failed commands in the UI (status bar or toast) instead of silently swallowing them in `safe()`
    - Confirm that creating a frame, rectangle, ellipse or text node adds it to the LayersPanel and Inspector
    - _Requirements: 4.4, 8.1, 10.2, 14.1_
  - [x] 17.2 Show rendered frames in the window
    - The renderer currently draws to a headless target that is never displayed; present each frame on the canvas behind the selection overlay
    - Resize the render target to the canvas size and device pixel ratio, and redraw on scene, viewport and resize changes
    - _Requirements: 1.4, 2.1, 2.2, 3.1, 3.2_
  - [x] 17.3 Add the application menu
    - File: New, Open, Import .stratum, Export .stratum, Import image, using native file dialogs
    - Edit: Undo, Redo, Delete; View: Zoom in, Zoom out, Zoom to fit
    - _Requirements: 3.4, 11.1, 11.2, 13.3, 14.1, 14.2, 14.3, 14.4_

- [x] 18. Checkpoint: usable app
  - Ensure all tests pass and the app draws, lists layers and shows the menu when run with `tauri dev`, ask the user if questions arise.

- [x] 19. Figma-style toolbar and design panel
  - [x] 19.1 Add the new shape kinds: line, arrow, polygon and star
    - Extend `NodeKind` in `stratum-core` with serializer and schema support, rendering in `stratum-render`, hit testing and creation through `create_node`
    - Polygon and star store a point count (and star an inner radius ratio); line and arrow are created by dragging between two points
    - _Requirements: 2.1, 4.4, 12.1, 12.7_
  - [x] 19.2 Replace the top toolbar with a floating bottom toolbar
    - Groups: Move/Hand dropdown, Frame, Shape dropdown (Rectangle, Line, Arrow, Ellipse, Polygon, Star) that remembers the last shape, Text
    - Icon buttons with tooltips and keyboard shortcuts (V, H, F, R, L, Shift+L, O, T), active tool highlighted
    - _Requirements: 4.4, 9.1_
  - [x] 19.3 Add page settings to the document
    - Page background colour and opacity, a visibility toggle, and a "Show in exports" flag, stored in the scene root, persisted, undoable, serialized in the `.stratum` file and used by the renderer as the canvas background
    - _Requirements: 2.1, 10.4, 11.1, 12.1_
  - [x] 19.4 Restructure the right panel as a Design tab
    - Header with a Design tab and a zoom percentage dropdown (Zoom in, Zoom out, Zoom to fit, 50%, 100%, 200%)
    - With nothing selected, show the Page section (hex colour and swatch, opacity %, eye toggle, "Show in exports" checkbox); with a selection, show the existing Inspector
    - _Requirements: 3.2, 3.4, 5.8_

- [x] 20. Checkpoint: toolbar and design panel
  - Ensure all tests pass, ask the user if questions arise.

- [x] 21. Fix the text tool
  - [x] 21.1 Edit text in place on the canvas
    - Confirm the renderer draws text glyphs from `TextProps` (font loading, size, colour, wrapping); implement glyph drawing if it is missing
    - After a click or drag with the Text tool, open an editor overlay on the new node that matches its position, font, size and zoom, and focus it
    - Commit the string through `set_props` on blur, Escape or Ctrl+Enter as one undoable edit; delete the node if the committed string is empty
    - A click creates auto-width text; a drag creates a fixed-width box that wraps
    - Double-click an existing text node, or press Enter with one selected, to edit it again
    - Canvas shortcuts (tool keys, Delete, Backspace) must not fire while the editor is focused
    - _Requirements: 2.1, 4.4, 5.8, 11.1_
  - [x] 21.2 Add text properties to the Inspector
    - Font family, size, weight, line height, letter spacing and alignment, each undoable
    - _Requirements: 5.8, 11.1_

- [x] 22. Pen and pencil tools
  - [x] 22.1 Add a vector path node kind
    - `NodeKind::Vector` with path data (move, line, cubic and close commands) in node-local coordinates, plus a closed flag
    - Serializer and schema support with old files still loading, SQLite store support, fill and stroke rendering, and hit testing by stroke distance for open paths and containment for closed ones
    - Resizing a vector node scales its path to the new bounds
    - _Requirements: 2.1, 4.4, 5.1, 5.5, 12.1, 12.7_
  - [ ]* 22.2 Write property test for vector path serialization
    - **Property 27: Vector path serialization round trip**
    - **Validates: Requirements 12.7**
  - [x] 22.3 Implement the Pen tool
    - Click adds a corner point; click and drag adds a point with mirrored Bezier handles
    - Clicking the first point closes the path; Enter or Escape finishes an open path; Backspace removes the last point
    - Show a live preview of the path and the next segment while drawing; the finished path is one undoable edit
    - _Requirements: 4.4, 11.1_
  - [x] 22.4 Implement the Pencil tool
    - Capture the pointer path while dragging, simplify it (Ramer-Douglas-Peucker) and fit smooth cubic segments, then create an open stroked vector node
    - Show the stroke live while drawing; the finished stroke is one undoable edit
    - _Requirements: 4.4, 11.1_
  - [x] 22.5 Add the tools to the toolbar
    - Pen dropdown in the bottom toolbar with Pen (P) and Pencil (Shift+P), remembering the last choice
    - A Draw/Design mode toggle at the right end of the toolbar: Design mode shows the current tools; Draw mode shows Move, Pencil, a stroke colour picker and a stroke width picker
    - _Requirements: 4.4, 9.1_

- [x] 23. Duplicate with Alt-drag
  - [x] 23.1 Implement duplication in `stratum-core`
    - Deep-copy the selected nodes and their subtrees with fresh ids, placed directly above each original under the same parent
    - _Requirements: 4.2, 4.4_
  - [ ]* 23.2 Write property test for duplication
    - **Property 28: Duplicate copies the subtree with fresh ids**
    - **Validates: Requirements 4.2, 4.4**
  - [x] 23.3 Duplicate on Alt-drag and add Duplicate commands
    - Holding Alt when a move starts duplicates the selection, selects the copies and moves them; the original stays in place, and undo removes the copies in one step
    - Show a duplicate cursor while Alt is held over a selected node
    - Add Edit > Duplicate (Ctrl+D), which duplicates the selection with a small offset
    - _Requirements: 5.4, 11.1, 11.3_

- [x] 24. Checkpoint: text, pen, pencil and duplicate
  - Ensure all tests pass, ask the user if questions arise.

- [x] 25. Export to image and vector formats
  - [x] 25.1 Render nodes to raster images
    - Render a node subtree (or the whole page) offscreen at a chosen scale (0.5x, 1x, 2x, 3x, 4x) and encode PNG (with transparency) and JPEG (with quality, flattened on the page colour)
    - Use the page background only when "Show in exports" is set; otherwise PNG is transparent
    - _Requirements: 2.1, 2.2_
  - [x] 25.2 Write an SVG exporter
    - Convert frames, rectangles (corner radius), ellipses, lines, arrows, polygons, stars, vectors, text and images to SVG elements with fills, strokes and opacity; frames become groups with clip paths; images are embedded as data URIs
    - Output must open in Figma, Illustrator and Inkscape
    - _Requirements: 2.1, 12.1_
  - [x] 25.3 Write a PDF exporter
    - One page per exported frame, vector shapes and embedded text glyphs, using a Rust PDF library
    - _Requirements: 2.1_
  - [x] 25.4 Add the export UI
    - File > Export submenu: PNG, JPEG, SVG, PDF and the existing .stratum (JSON)
    - An Export section in the Design panel for the selection (format, scale, Export button), exporting the whole page when nothing is selected; native save dialog, or a folder picker when several frames are exported
    - _Requirements: 14.1_

- [x] 26. Design and Prototype tabs
  - [x] 26.1 Add the prototype data model
    - Interactions on nodes: trigger (on click, on hover, while pressing, after delay), action (navigate to frame, back, open URL, scroll to), and transition (instant, dissolve, slide in/out with direction, push) with duration and easing
    - Flows on the page: name and starting frame
    - Serializer, SQLite store and undo support; deleting a frame removes interactions that target it
    - _Requirements: 4.4, 10.4, 11.1, 12.1, 12.7_
  - [x] 26.2 Switch the right panel between Design and Prototype tabs
    - Tabs in the panel header like Figma; Shift+E toggles; the tab is kept in view state
    - Prototype tab with a selection shows its interactions (add, edit, remove); with nothing selected shows the flow list (add, rename, set starting frame, delete) and device/background settings
    - _Requirements: 5.8_
  - [x] 26.3 Draw and edit connections on the canvas in Prototype mode
    - Selecting a node shows a connection handle; dragging it onto a frame creates a click-to-navigate interaction
    - Draw existing connections as arrows from node to target frame and flow-start markers on starting frames; clicking an arrow selects the interaction
    - Design-only editing (resize handles, creation tools) is hidden while in Prototype mode
    - _Requirements: 5.1, 11.1_
  - [x] 26.4 Add the prototype player
    - A Present button (play icon) in the panel header with a flow dropdown, opening the starting frame in a player window or full-screen view
    - Run interactions with the chosen transitions; support back navigation, a restart key (R) and Escape to exit
    - _Requirements: 2.1_

- [x] 27. Checkpoint: export and prototype
  - Ensure all tests pass, ask the user if questions arise.

- [x] 28. Left sidebar with Assets, Tools and Variables
  - [x] 28.1 Add the left icon rail and panel switching
    - A narrow rail on the far left with icon-and-label buttons: Layers, Assets, Tools and Variables (Figma style, active item highlighted)
    - The panel beside it shows the selected section; Layers is the default; the section is kept in view state; Alt+2, Alt+3 and Alt+4 switch sections
    - _Requirements: 8.1_
  - [x] 28.2 Add flow-start controls on the canvas
    - In Prototype mode, a selected top-level frame shows a "Set as flow starting point" button above its top-left corner; clicking it creates a flow; frames that already start a flow show the flow tag with a remove button
    - _Requirements: 4.4, 11.1_

- [x] 29. Assets: components and styles
  - [x] 29.1 Add components and instances to the document model
    - Mark a frame as a component (`is_component`) and add `NodeKind::Instance` referencing a main component; an instance is a linked deep copy of the component subtree with local overrides allowed
    - "Update instances" re-syncs instances from the main component, keeping overridden properties; "Detach instance" turns it into a normal frame; deleting a main component detaches its instances in the same undoable edit
    - Serializer and store support with old files loading
    - _Requirements: 4.2, 4.4, 10.4, 11.1, 12.1, 12.7_
  - [x] 29.2 Add colour and text styles
    - Named colour styles (solid fill) and text styles (family, size, weight, line height, letter spacing) stored on the root; a node can reference a style, and editing the style updates every node that uses it in one undoable edit
    - Serializer and store support with old files loading
    - _Requirements: 5.8, 11.1, 12.1_
  - [x] 29.3 Build the Assets panel
    - Search box, a Components section with thumbnails grouped by name prefix, a Colour styles section and a Text styles section
    - Click or drag a component to insert an instance at the viewport centre or drop point; right-click for Rename, Update instances, Go to main component and Delete
    - "Create component" (Ctrl+Alt+K) and "Create style" buttons from the current selection; apply a style from the Inspector fill and text sections
    - _Requirements: 4.4, 8.1_

- [x] 30. Variables
  - [x] 30.1 Add the variables model
    - Collections with named modes (for example Light and Dark) and variables of type colour, number, string or boolean, each holding one value per mode; stored on the root with serializer and store support and old files loading
    - Per-document active mode for each collection
    - _Requirements: 10.4, 11.1, 12.1, 12.7_
  - [x] 30.2 Bind node properties to variables
    - A node can bind fill colour, stroke colour, opacity, corner radius, text content, visibility and size to a variable of the matching type
    - Changing a variable value or switching the active mode resolves every bound property in one undoable edit; deleting a variable unbinds it, keeping the last value
    - _Requirements: 5.8, 11.1_
  - [x] 30.3 Build the Variables panel and bindings UI
    - Collections list with a modes table (rows are variables, columns are modes), add and rename collections, modes and variables, type selector, colour picker, and a mode switcher in the panel header
    - Inspector controls to bind and unbind a variable beside fill, stroke, opacity, corner radius, text content and visibility
    - _Requirements: 5.8_

- [x] 31. Tools panel
  - [x] 31.1 Add layout tools to the core and command layer
    - Align left, centre, right, top, middle and bottom to the selection bounds or to the parent frame; distribute horizontally and vertically; flip horizontally and vertically; tidy up into an evenly spaced row or grid
    - Each tool is one undoable edit and respects locked nodes
    - _Requirements: 5.4, 8.7, 11.1_
  - [x] 31.2 Add content tools
    - Rename layers with find and replace, prefix and numbering; group the selection into a frame and ungroup a frame; fill selected text nodes with placeholder text; export all frames as PNG into a folder
    - _Requirements: 4.4, 8.4, 11.1_
  - [x] 31.3 Build the Tools panel
    - Sectioned lists of the tools from 31.1 and 31.2 with icons, enabled and disabled states by selection, and a search box
    - _Requirements: 5.8_

- [x] 32. Checkpoint: left sidebar
  - Ensure all tests pass, ask the user if questions arise.

## Task Dependency Graph

```json
{
  "waves": [
    { "id": 0, "tasks": ["1.1"] },
    { "id": 1, "tasks": ["1.2", "2.1", "10.1"] },
    { "id": 2, "tasks": ["2.2", "2.3", "2.4", "3.1", "4.1", "4.5", "8.1", "10.2"] },
    { "id": 3, "tasks": ["2.5", "2.6", "2.7", "3.2", "3.3", "3.5", "4.2", "4.3", "4.4", "4.6", "5.1", "6.1", "8.2", "8.3", "8.4", "8.5", "8.6", "8.7", "9.1"] },
    { "id": 4, "tasks": ["3.4", "5.2", "5.3", "5.4", "5.5", "6.2", "6.3", "9.2", "9.3", "12.1"] },
    { "id": 5, "tasks": ["7", "11"] },
    { "id": 6, "tasks": ["12.2", "12.3", "13.1", "14.1"] },
    { "id": 7, "tasks": ["12.4", "13.2", "13.3", "13.4", "14.2", "15.1"] },
    { "id": 8, "tasks": ["15.2"] },
    { "id": 9, "tasks": ["16"] },
    { "id": 10, "tasks": ["17.1"] },
    { "id": 11, "tasks": ["17.2"] },
    { "id": 12, "tasks": ["17.3"] },
    { "id": 13, "tasks": ["18"] },
    { "id": 14, "tasks": ["19.1"] },
    { "id": 15, "tasks": ["19.2"] },
    { "id": 16, "tasks": ["19.3"] },
    { "id": 17, "tasks": ["19.4"] },
    { "id": 18, "tasks": ["20"] },
    { "id": 19, "tasks": ["21.1"] },
    { "id": 20, "tasks": ["21.2"] },
    { "id": 21, "tasks": ["22.1"] },
    { "id": 22, "tasks": ["22.2", "22.3"] },
    { "id": 23, "tasks": ["22.4"] },
    { "id": 24, "tasks": ["22.5"] },
    { "id": 25, "tasks": ["23.1"] },
    { "id": 26, "tasks": ["23.2", "23.3"] },
    { "id": 27, "tasks": ["24"] },
    { "id": 28, "tasks": ["25.1"] },
    { "id": 29, "tasks": ["25.2"] },
    { "id": 30, "tasks": ["25.3"] },
    { "id": 31, "tasks": ["25.4"] },
    { "id": 32, "tasks": ["26.1"] },
    { "id": 33, "tasks": ["26.2"] },
    { "id": 34, "tasks": ["26.3"] },
    { "id": 35, "tasks": ["26.4"] },
    { "id": 36, "tasks": ["27"] },
    { "id": 37, "tasks": ["28.1", "28.2"] },
    { "id": 38, "tasks": ["29.1", "29.2", "30.1", "31.1"] },
    { "id": 39, "tasks": ["29.3", "30.2", "31.2"] },
    { "id": 40, "tasks": ["30.3", "31.3"] },
    { "id": 41, "tasks": ["32"] }
  ]
}
```
