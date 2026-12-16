# Requirements Document

## Introduction

Stratum Studio is an open-source, local-first UI/UX design workbench. This spec covers Phase 1 of the MVP roadmap: a Tauri desktop shell with a GPU-rendered infinite canvas, an in-memory scene graph with spatial indexing, basic frame, shape and text primitives, SQLite (WAL) persistence with undo/redo history, and deterministic `.stratum.json` serialization suitable for Git diffs.

Out of scope for this spec (later phases): auto-layout solver, design tokens, components and variants, prototyping, accessibility inspector, CRDT sync, dev handoff, Boolean operations, pen/bezier editing, SVG import/export, and the WebAssembly/WebGPU browser build.

## Glossary

- **Stratum_Studio**: The Tauri desktop application, comprising the Rust backend, the native WebView frontend and the Renderer.
- **Canvas**: The infinite 2D workspace in which nodes are displayed and edited.
- **Viewport**: The visible rectangular region of the Canvas, defined by a pan offset and a zoom factor.
- **Renderer**: The Rust `wgpu`-based component that draws the visible portion of the Scene_Graph to the Canvas.
- **Scene_Graph**: The in-memory tree of Nodes that represents a document.
- **Node**: An element of the Scene_Graph with a unique identifier, a type, a parent, an ordered list of children and type-specific properties.
- **Frame**: A Node of type `frame` that is a container of child Nodes and clips or groups them.
- **Shape**: A Node of type `rectangle` or `ellipse`.
- **Text_Node**: A Node of type `text` holding a string and text style properties.
- **Spatial_Index**: The R-tree that maps Node bounding boxes to Nodes for hit-testing and viewport culling.
- **Document**: A single design file consisting of one Scene_Graph, its metadata and its referenced assets.
- **Document_Store**: The SQLite database, opened in WAL mode via `rusqlite`, that persists a Document.
- **History**: The persisted ordered list of edit operations used for undo and redo.
- **Serializer**: The component that converts a Document to and from the `.stratum.json` format.
- **Stratum_File**: A `.stratum.json` file produced by the Serializer.
- **Blob_Store**: The content-addressable directory `blobs/sha256/` holding raster assets keyed by SHA-256 hash.
- **Command_Layer**: The Tauri IPC boundary through which the frontend invokes Rust operations.
- **Inspector**: The React panel that displays and edits properties of the selected Nodes.
- **Layers_Panel**: The React panel that displays the Scene_Graph as a tree.
- **Reference_Machine**: A machine with an 8-core CPU, 16 GB RAM and a discrete or integrated GPU supporting Vulkan, Metal or DX12, used for performance acceptance.

## Requirements

### Requirement 1: Application shell

**User Story:** As a designer, I want to run Stratum Studio as a native desktop application, so that I can work without a browser tab or network connection.

#### Acceptance Criteria

1. THE Stratum_Studio SHALL run as a Tauri application on Windows, macOS and Linux.
2. THE Stratum_Studio SHALL render the Inspector and Layers_Panel using React, TypeScript and Tailwind CSS.
3. THE Stratum_Studio SHALL perform all Document create, open, edit, save and history operations without network access.
4. WHEN the user starts Stratum_Studio, THE Stratum_Studio SHALL display the Canvas with an empty or last-opened Document.
5. THE Command_Layer SHALL expose Scene_Graph, persistence and serialization operations to the frontend through typed Tauri commands.

### Requirement 2: GPU canvas rendering

**User Story:** As a designer, I want a fast GPU-rendered canvas, so that large documents stay responsive.

#### Acceptance Criteria

1. THE Renderer SHALL draw the Scene_Graph using `wgpu` on the Vulkan, Metal or DX12 backend available on the host.
2. THE Renderer SHALL draw frames, rectangles, ellipses and text with fill, stroke, corner radius and opacity properties.
3. WHEN the Viewport changes, THE Renderer SHALL redraw only Nodes whose bounding boxes intersect the Viewport.
4. WHILE the Renderer is drawing, THE Stratum_Studio SHALL keep the user interface thread free from rendering work.
5. IF no compatible GPU backend is available, THEN THE Stratum_Studio SHALL display an error message naming the missing backend and SHALL remain open.
6. THE Renderer SHALL draw a Node geometry with sub-pixel positioning at fractional coordinates.

### Requirement 3: Pan and zoom navigation

**User Story:** As a designer, I want to pan and zoom the infinite canvas, so that I can work at any scale.

#### Acceptance Criteria

1. WHEN the user drags with the pan input or scrolls, THE Stratum_Studio SHALL translate the Viewport by the input delta.
2. WHEN the user performs a zoom input at a pointer position, THE Stratum_Studio SHALL change the zoom factor and keep the Canvas point under the pointer fixed on screen.
3. THE Stratum_Studio SHALL clamp the zoom factor to the range 2% to 25600%.
4. WHEN the user selects "zoom to fit", THE Stratum_Studio SHALL set the Viewport so that all Nodes of the Document are visible.

### Requirement 4: Scene graph primitives

**User Story:** As a designer, I want frames, shapes and text, so that I can compose layouts.

#### Acceptance Criteria

1. THE Scene_Graph SHALL support Nodes of type `frame`, `rectangle`, `ellipse` and `text`.
2. THE Scene_Graph SHALL assign each Node a unique identifier that stays unchanged for the life of the Node.
3. THE Scene_Graph SHALL allow only Frame Nodes and the root Node to have child Nodes.
4. WHEN the user creates a Node with a creation tool, THE Scene_Graph SHALL add the Node to the Frame under the pointer, or to the page root if no Frame is under the pointer.
5. WHEN the user deletes a Node, THE Scene_Graph SHALL remove the Node and all of its descendants.
6. WHEN the user reparents a Node, THE Scene_Graph SHALL preserve the Node's absolute position on the Canvas.
7. IF an operation would make a Node its own ancestor, THEN THE Scene_Graph SHALL reject the operation and leave the Scene_Graph unchanged.
8. WHEN the user reorders a Node among its siblings, THE Scene_Graph SHALL update the draw order to match.
9. THE Text_Node SHALL store a string, font family, font size, font weight, line height, letter spacing and horizontal alignment.

### Requirement 5: Selection and direct manipulation

**User Story:** As a designer, I want to select, move and resize nodes, so that I can arrange my design.

#### Acceptance Criteria

1. WHEN the user clicks on the Canvas, THE Stratum_Studio SHALL select the topmost Node under the pointer using the Spatial_Index.
2. WHEN the user clicks empty Canvas space, THE Stratum_Studio SHALL clear the selection.
3. WHEN the user drags a marquee over the Canvas, THE Stratum_Studio SHALL select all Nodes intersecting the marquee.
4. WHEN the user drags a selection, THE Stratum_Studio SHALL move all selected Nodes by the drag delta.
5. WHEN the user drags a resize handle, THE Stratum_Studio SHALL update the width and height of the selected Node.
6. WHEN the user holds the constrain-proportions modifier during a resize, THE Stratum_Studio SHALL preserve the Node's aspect ratio.
7. WHEN a Node is created, moved, resized or deleted, THE Spatial_Index SHALL update to reflect the new bounding boxes before the next frame is drawn.
8. THE Inspector SHALL display and edit the position, size, fill, stroke, corner radius and opacity of the selected Node.

### Requirement 6: Snapping and alignment guides

**User Story:** As a designer, I want snapping and smart guides, so that I can align elements precisely.

#### Acceptance Criteria

1. WHILE the user drags or resizes a Node, THE Stratum_Studio SHALL snap the Node edges and centers to edges and centers of nearby sibling Nodes and parent Frame within a snap threshold of 6 screen pixels.
2. WHILE a snap is active, THE Stratum_Studio SHALL draw an alignment guide along the snapped axis.
3. WHERE the user holds the disable-snapping modifier, THE Stratum_Studio SHALL apply no snapping.
4. THE Stratum_Studio SHALL store Node coordinates and dimensions as 64-bit floating point values and SHALL NOT round them to whole pixels unless the user enters a rounded value.

### Requirement 7: Spatial indexing and culling

**User Story:** As a designer, I want large files to stay responsive, so that selection and panning remain fast.

#### Acceptance Criteria

1. THE Spatial_Index SHALL be an R-tree keyed on the world-space bounding box of each Node.
2. WHEN queried with a rectangle, THE Spatial_Index SHALL return exactly the set of Nodes whose bounding boxes intersect the rectangle.
3. WHEN queried with a point, THE Spatial_Index SHALL return exactly the set of Nodes whose bounding boxes contain the point.
4. WHEN a Frame is moved, THE Spatial_Index SHALL update the bounding boxes of the Frame and all of its descendants.

### Requirement 8: Layers panel

**User Story:** As a designer, I want a layers tree, so that I can see and organize the document structure.

#### Acceptance Criteria

1. THE Layers_Panel SHALL display the Scene_Graph as a tree reflecting parent-child relationships and draw order.
2. WHEN the user selects a Node in the Layers_Panel, THE Stratum_Studio SHALL select the same Node on the Canvas.
3. WHEN the user selects a Node on the Canvas, THE Layers_Panel SHALL highlight the same Node.
4. WHEN the user renames a Node in the Layers_Panel, THE Scene_Graph SHALL update the Node name.
5. WHEN the user drags a Node in the Layers_Panel, THE Scene_Graph SHALL reparent or reorder the Node according to the drop position.
6. WHEN the user toggles Node visibility or lock, THE Scene_Graph SHALL update the visibility or lock state, and THE Renderer SHALL omit hidden Nodes.
7. WHILE a Node is locked, THE Stratum_Studio SHALL reject Canvas selection, move and resize of that Node.

### Requirement 9: Scratchpad mode

**User Story:** As a designer, I want to sketch loose wireframes freely, so that I can explore ideas before structuring them.

#### Acceptance Criteria

1. THE Stratum_Studio SHALL allow Shapes and Text_Nodes to exist at the page root outside any Frame.
2. WHEN the user creates a Node on empty Canvas space, THE Stratum_Studio SHALL place the Node at the page root without adding any layout constraints.

### Requirement 10: SQLite persistence and autosave

**User Story:** As a designer, I want my work saved automatically and locally, so that I never lose changes.

#### Acceptance Criteria

1. THE Document_Store SHALL be an SQLite database opened in WAL journal mode through `rusqlite`.
2. WHEN a Scene_Graph edit is committed, THE Document_Store SHALL persist the change within 500 milliseconds.
3. THE Document_Store SHALL write each edit and its History entry in a single transaction.
4. WHEN the user opens a Document, THE Document_Store SHALL load the Scene_Graph exactly as of the last committed transaction.
5. IF the application terminates unexpectedly, THEN THE Document_Store SHALL recover on the next open to the last committed transaction without corruption.
6. IF a write to the Document_Store fails, THEN THE Stratum_Studio SHALL display an error identifying the failed save and SHALL keep the in-memory edit available for retry.
7. IF the Document_Store has a schema version newer than the Stratum_Studio supports, THEN THE Stratum_Studio SHALL refuse to open it and SHALL report the version mismatch.
8. THE Document_Store SHALL store a schema version number.

### Requirement 11: Undo and redo history

**User Story:** As a designer, I want undo and redo, so that I can experiment safely.

#### Acceptance Criteria

1. WHEN the user triggers undo, THE Stratum_Studio SHALL revert the most recent undoable edit.
2. WHEN the user triggers redo, THE Stratum_Studio SHALL reapply the most recently undone edit.
3. WHEN the user makes a new edit after an undo, THE History SHALL discard the redo entries.
4. THE History SHALL group the many intermediate updates of one continuous drag or resize gesture into a single undoable entry.
5. WHEN an undo is followed by a redo of the same entry, THE Scene_Graph SHALL equal its state before the undo.
6. THE History SHALL persist in the Document_Store so that undo and redo remain available after the Document is closed and reopened.
7. IF undo or redo is triggered with no entries available, THEN THE Stratum_Studio SHALL leave the Scene_Graph unchanged.

### Requirement 12: Deterministic .stratum.json serialization

**User Story:** As a team member, I want a canonical, human-readable file, so that Git diffs and merges are clean.

#### Acceptance Criteria

1. WHEN the user exports or saves a Document as a Stratum_File, THE Serializer SHALL produce UTF-8 JSON with object keys in lexicographic order.
2. THE Serializer SHALL order Node entries by a stable rule derived from the Scene_Graph hierarchy and sibling order, independent of insertion time.
3. THE Serializer SHALL write each number in a single canonical text form, with no trailing zeros and no exponent notation for values within ordinary design ranges.
4. THE Serializer SHALL use a fixed indentation of two spaces and a trailing newline, and line endings of LF.
5. THE Serializer SHALL NOT write timestamps, machine paths or other volatile data into the Stratum_File body.
6. WHEN the same Scene_Graph is serialized twice, THE Serializer SHALL produce byte-identical output.
7. WHEN a Scene_Graph is serialized and then parsed, THE Serializer SHALL produce a Scene_Graph equal to the original.
8. WHEN a Stratum_File is parsed and then serialized, THE Serializer SHALL produce output byte-identical to the canonical form of the input.
9. THE Stratum_File SHALL contain a format version field.
10. WHEN a single Node property changes, THE Serializer SHALL produce output differing from the previous output only in the lines for that property.
11. IF a Stratum_File is malformed or fails schema validation, THEN THE Serializer SHALL reject it with an error naming the location and reason, and SHALL leave the open Document unchanged.
12. IF a Stratum_File has a format version newer than supported, THEN THE Serializer SHALL reject it and report the version mismatch.

### Requirement 13: Content-addressable asset storage

**User Story:** As a designer, I want images stored efficiently on disk, so that large assets do not bloat memory.

#### Acceptance Criteria

1. WHEN the user imports a raster image, THE Blob_Store SHALL store the file at `blobs/sha256/<hash>` where `<hash>` is the SHA-256 hash of the file bytes.
2. WHEN the user imports an image whose hash already exists in the Blob_Store, THE Blob_Store SHALL reuse the existing file and SHALL NOT write a duplicate.
3. THE Scene_Graph SHALL reference raster assets by hash and SHALL NOT embed image bytes in the Stratum_File.
4. WHEN a Node with an image fill enters the Viewport, THE Renderer SHALL load the asset from the Blob_Store on demand.
5. IF a referenced hash is missing from the Blob_Store, THEN THE Renderer SHALL draw a placeholder and THE Stratum_Studio SHALL report the missing asset.
6. WHEN a Blob_Store file's bytes are read, THE Blob_Store SHALL verify that their SHA-256 hash equals the file name.

### Requirement 14: Document lifecycle and Git friendliness

**User Story:** As a designer, I want to create, open, save and export documents, so that I can manage my work alongside code.

#### Acceptance Criteria

1. WHEN the user creates a new Document, THE Stratum_Studio SHALL create an empty Document_Store with one page.
2. WHEN the user opens an existing Document, THE Stratum_Studio SHALL load the Scene_Graph from the Document_Store.
3. WHEN the user exports a Stratum_File, THE Stratum_Studio SHALL write the Stratum_File and referenced Blob_Store assets to the chosen workspace directory.
4. WHEN the user imports a Stratum_File, THE Stratum_Studio SHALL create a Document whose Scene_Graph equals the one in the file.
5. THE Stratum_Studio SHALL write the Stratum_File without modifying any Git metadata in the workspace directory.

### Requirement 15: Performance and memory

**User Story:** As a designer, I want large files to open and pan smoothly, so that big design systems are practical.

#### Acceptance Criteria

1. WHEN panning a Document of 50,000 Nodes on the Reference_Machine, THE Renderer SHALL sustain at least 60 frames per second.
2. WHILE a Document of 50,000 Nodes is open on the Reference_Machine, THE Stratum_Studio SHALL keep resident memory below 350 MB.
3. WHILE Nodes are outside the Viewport, THE Stratum_Studio SHALL keep their detailed data in the Document_Store rather than resident in the renderer heap.
4. WHEN the user opens a Document of 50,000 Nodes, THE Stratum_Studio SHALL display the first frame within 3 seconds on the Reference_Machine.
5. WHEN a Node outside the Viewport is required for hit-testing or entering the Viewport, THE Stratum_Studio SHALL load it from the Document_Store without blocking the user interface thread.
