# Design Document

## Overview

Phase 1 delivers a Tauri desktop app with a `wgpu` canvas, an in-memory scene graph with an R-tree, SQLite (WAL) persistence with undo/redo, and a canonical `.stratum.json` serializer.

Key decisions:

- **Core logic in a pure Rust crate (`stratum-core`)** with no GPU, UI or I/O dependencies. It holds the scene graph, operations, spatial index, viewport math, snapping and serializer. This makes the correctness properties testable with property-based tests.
- **Operation-based edits.** Every edit is an `Op` with an inverse. The same `Op` log drives undo/redo and persistence, and gives Phase 4 a natural CRDT mapping.
- **Rust owns the document.** The React frontend holds only view state (selection, tool, panel state) and a lightweight projection of the layer tree, and talks to Rust through typed Tauri commands (`specta`/`tauri-specta` generates the TypeScript types).
- **Renderer: `vello` on `wgpu`.** `vello` is chosen over `skia-safe` to avoid a C++ build chain and to stay pure Rust. The renderer sits behind a `RenderBackend` trait so `skia-safe` stays possible. It runs on a dedicated render thread and draws into a surface shared with the window.
- **Paged scene data.** SQLite is the source of truth. Resident memory holds a compact node table (id, parent, bounds, type, draw order) for all nodes plus full property data for an LRU cache of nodes near the viewport. This is how the 350 MB budget for 50,000 nodes is met.
- **Canonical JSON is custom-written**, not delegated to a generic serializer, so key order, number format and node order are fully controlled.

## Architecture

```mermaid
flowchart LR
  subgraph WebView
    UI[React UI: Inspector, Layers_Panel, toolbar]
  end
  subgraph Rust backend
    CMD[Command_Layer - tauri commands]
    CORE[stratum-core: SceneGraph, Ops, History, SpatialIndex, Viewport, Snap]
    SER[Serializer - .stratum.json]
    STORE[Document_Store - rusqlite WAL]
    BLOB[Blob_Store]
    REND[Renderer thread - vello + wgpu]
  end
  UI -- invoke / events --> CMD
  CMD --> CORE
  CORE --> STORE
  CORE --> SER
  CORE --> REND
  REND --> BLOB
  STORE --> CORE
  SER --> FS[(.stratum.json + blobs/)]
  BLOB --> FS
```

Threads: UI thread (WebView), command/core thread (owns `SceneGraph`), render thread (consumes immutable `RenderSnapshot` of visible nodes), and a persistence thread (batches committed ops into transactions).

Input path: pointer events are captured by the WebView overlay on the canvas region, forwarded to Rust as gesture commands (`begin_gesture`, `update_gesture`, `end_gesture`). Rust performs hit-testing, snapping and updates, then pushes a new `RenderSnapshot`.

## Components and Interfaces

### stratum-core

```rust
pub struct NodeId(u128);                        // UUID, stable for life of node

pub enum NodeKind { Frame, Rectangle, Ellipse, Text }

pub struct SceneGraph { /* node table, root, children order */ }

impl SceneGraph {
    pub fn apply(&mut self, op: Op) -> Result<Op /* inverse */, OpError>;
    pub fn world_bounds(&self, id: NodeId) -> Rect;
    pub fn hit_test(&self, p: Point) -> Option<NodeId>;          // topmost, unlocked, visible
    pub fn query_rect(&self, r: Rect) -> Vec<NodeId>;
}

pub enum Op {
    Create { node: NodeData, parent: NodeId, index: usize },
    Delete { id: NodeId },
    SetProps { id: NodeId, props: PropPatch },
    Move { id: NodeId, dx: f64, dy: f64 },
    Reparent { id: NodeId, new_parent: NodeId, index: usize },  // preserves world position
    Reorder { id: NodeId, index: usize },
    Batch(Vec<Op>),
}

pub struct History { /* undo stack, redo stack, open gesture */ }
impl History {
    pub fn commit(&mut self, forward: Op, inverse: Op);
    pub fn begin_gesture(&mut self);
    pub fn end_gesture(&mut self);       // collapses to one entry
    pub fn undo(&mut self, g: &mut SceneGraph) -> bool;
    pub fn redo(&mut self, g: &mut SceneGraph) -> bool;
}

pub struct SpatialIndex { /* rstar::RTree<IndexedBox> */ }
pub struct Viewport { pub offset: Vec2, pub zoom: f64 }
impl Viewport {
    pub fn pan(&mut self, delta: Vec2);
    pub fn zoom_at(&mut self, pointer_screen: Point, factor: f64);   // clamps to [0.02, 256.0]
    pub fn fit(bounds: Rect, screen: Size) -> Viewport;
}
pub fn snap(moving: Rect, candidates: &[Rect], threshold_world: f64) -> SnapResult;
```

The spatial index uses the `rstar` crate and is updated inside `apply` so it can never lag the graph. A frame move updates descendants through a subtree walk.

### Serializer

```rust
pub fn to_canonical_json(doc: &Document) -> String;
pub fn from_json(s: &str) -> Result<Document, ParseError>;   // ParseError { path, reason }
```

Canonical rules: UTF-8, LF, two-space indent, trailing newline, keys sorted lexicographically, nodes emitted as a flat map keyed by node id plus each parent's ordered `children` array (so a property edit changes one line and reparenting changes only the affected arrays), numbers formatted with the shortest round-tripping decimal (`ryu`-style) without exponent and without trailing zeros, and negative zero normalized to `0`. No timestamps or paths are written. The top-level object contains `formatVersion`.

### Document_Store (rusqlite)

Tables:

- `meta(key TEXT PRIMARY KEY, value TEXT)` including `schema_version`
- `nodes(id BLOB PRIMARY KEY, parent BLOB, sort_key INTEGER, kind TEXT, x REAL, y REAL, w REAL, h REAL, props TEXT)`; `props` is canonical JSON of the remaining properties
- `history(seq INTEGER PRIMARY KEY, forward BLOB, inverse BLOB, undone INTEGER)`

On open: `PRAGMA journal_mode=WAL`, `synchronous=NORMAL`, schema version check. Each committed edit plus its history row is one transaction. The persistence thread flushes within 500 ms of commit.

### Blob_Store

`blobs/sha256/<hex>` under the workspace directory. `put(bytes) -> Hash` writes to a temp file then renames; if the target exists it is reused. `get(hash)` re-hashes the bytes and returns `HashMismatch` if they differ.

### Renderer

`RenderBackend::draw(snapshot, viewport)`. The snapshot is built by `query_rect(viewport_world_rect)` and sorted by draw order. Image fills request textures from an async loader that reads the Blob_Store, builds a mip chain, and uploads to the GPU. A missing blob draws a placeholder and emits a `missing-asset` event. On startup adapter failure the app emits a `gpu-unavailable` event naming the attempted backends and keeps the window open.

### Command_Layer (selected commands)

`open_document`, `new_document`, `export_stratum(path)`, `import_stratum(path)`, `begin_gesture`, `update_gesture`, `end_gesture`, `create_node`, `delete_nodes`, `set_props`, `reparent`, `reorder`, `undo`, `redo`, `set_viewport`, `zoom_to_fit`, `import_image`. Events: `scene-changed`, `selection-changed`, `save-failed`, `gpu-unavailable`, `missing-asset`.

### Frontend

- `LayersPanel`: virtualized tree (react-window) driven by the layer projection.
- `Inspector`: form bound to the selected node props; edits call `set_props`.
- `CanvasHost`: transparent region that forwards pointer, wheel and key events.
- State: Zustand store for view state only.

## Data Models

```rust
pub struct NodeData {
    pub id: NodeId,
    pub name: String,
    pub kind: NodeKind,
    pub x: f64, pub y: f64, pub w: f64, pub h: f64,   // parent-relative
    pub visible: bool, pub locked: bool, pub opacity: f64,
    pub fills: Vec<Paint>,     // Solid(Rgba) | Image{ hash }
    pub strokes: Vec<Stroke>,
    pub corner_radius: f64,
    pub text: Option<TextProps>,   // string, family, size, weight, line_height, letter_spacing, align
}
```

`.stratum.json` shape:

```json
{
  "formatVersion": 1,
  "nodes": { "<id>": { "children": ["<id>"], "h": 100, "kind": "frame", "name": "Card", "w": 200, "x": 0, "y": 0 } },
  "pages": [{ "id": "<id>", "name": "Page 1", "root": "<id>" }]
}
```

## Error Handling

| Condition | Behavior |
| --- | --- |
| No GPU adapter | `gpu-unavailable` event, error banner, app stays open (2.5) |
| Cycle-creating reparent | `OpError::WouldCreateCycle`, graph unchanged (4.7) |
| Edit on locked node | `OpError::Locked`, graph unchanged (8.7) |
| SQLite write failure | Transaction rolled back, `save-failed` event, op stays in an in-memory retry queue (10.6) |
| Newer schema or format version | Open or import refused with version message (10.7, 12.12) |
| Malformed `.stratum.json` | `ParseError{path, reason}`, open document untouched (12.11) |
| Missing blob | Placeholder drawn, `missing-asset` event (13.5) |
| Blob hash mismatch | `HashMismatch` error, asset treated as missing (13.6) |
| Crash | WAL replay on next open restores last committed transaction (10.5) |
| Undo/redo with empty stack | No-op, returns `false` (11.7) |

## Testing Strategy

**Property-based tests** use `proptest` (Rust core, at least 100 cases each, configured via `ProptestConfig::with_cases(256)`). Generators produce random scene trees, random op sequences (invalid ops included), random viewports and random JSON mutations. Each test is tagged `// Feature: stratum-studio-phase1-canvas-persistence, Property N: <title>`. Frontend logic (view store reducers) uses `fast-check` only where pure logic exists.

**Example and integration tests:**
- Rendering (2.2, 2.6, 6.2): golden-image tests on the headless `wgpu` adapter with a tolerance.
- UI (5.8, 8.x): React Testing Library for the Inspector and Layers_Panel.
- Persistence (10.1 to 10.8, 11.6, 14.x): integration tests using temp directories, fault injection through a failing `Connection` wrapper, and a child-process kill test for crash recovery.
- Offline (1.3): run lifecycle with network disabled in CI.
- Smoke: Tauri build on Windows, macOS and Linux CI matrix (1.1, 1.2, 1.5, 2.1).
- Performance (15.x): `criterion` benchmarks for index query and cull, plus a 50,000-node harness measuring frame time and RSS on the Reference_Machine. These are benchmark gates, not property tests.

## Correctness Properties

*A property is a characteristic that must hold for all valid inputs. It links the requirements to machine-verifiable behavior.*

### Property 1: Viewport pan translation
*For any* viewport and delta, panning SHALL translate the offset by exactly the delta and leave zoom unchanged.
**Validates: Requirements 3.1**

### Property 2: Zoom anchors the pointer and clamps
*For any* viewport, pointer position and zoom factor, after `zoom_at` the world point under the pointer SHALL equal its value before (when the zoom is not clamped), and the zoom SHALL be within 0.02 to 256.
**Validates: Requirements 3.2, 3.3**

### Property 3: Zoom to fit contains all nodes
*For any* non-empty set of node bounds and screen size, the viewport from `fit` SHALL contain every node's world bounds.
**Validates: Requirements 3.4**

### Property 4: Scene graph structural invariants
*For any* sequence of operations (valid or invalid), the scene graph SHALL have unique node ids, only frames and the root as parents of children, no cycles, and every node reachable from the root.
**Validates: Requirements 4.2, 4.3, 4.7**

### Property 5: Delete removes exactly the subtree
*For any* scene graph and node, deleting the node SHALL remove that node and all its descendants and no other nodes.
**Validates: Requirements 4.5**

### Property 6: Reparent preserves world bounds
*For any* scene graph, node and valid new parent, reparenting SHALL leave the node's world bounds unchanged.
**Validates: Requirements 4.6**

### Property 7: Invalid reparent leaves graph unchanged
*For any* scene graph and a reparent that targets the node or one of its descendants, the operation SHALL be rejected and the graph SHALL equal its prior state.
**Validates: Requirements 4.7**

### Property 8: Reorder sets sibling position
*For any* scene graph, node and valid index, after reorder the node SHALL be at that index among its siblings and the relative order of other siblings SHALL be preserved.
**Validates: Requirements 4.8, 8.5**

### Property 9: Spatial queries match brute force
*For any* scene graph and query rectangle or point, the R-tree results SHALL equal the set found by scanning all nodes' world bounds, and viewport culling SHALL select exactly the nodes intersecting the viewport.
**Validates: Requirements 2.3, 5.3, 7.2, 7.3**

### Property 10: Hit test returns topmost
*For any* scene graph and point, `hit_test` SHALL return the visible, unlocked node containing the point with the highest draw order, or none if there is no such node.
**Validates: Requirements 5.1**

### Property 11: Index consistency after edits
*For any* sequence of operations, the incrementally maintained spatial index SHALL equal an index rebuilt from the scene graph, including after a frame move.
**Validates: Requirements 5.7, 7.4**

### Property 12: Move applies delta to selection
*For any* scene graph, selection and delta, moving SHALL shift each selected node's world position by the delta and leave unselected nodes unchanged.
**Validates: Requirements 5.4**

### Property 13: Proportional resize preserves aspect ratio
*For any* node with nonzero size and resize drag with the constrain modifier, the resulting width-to-height ratio SHALL equal the original within floating point tolerance.
**Validates: Requirements 5.6**

### Property 14: Locked nodes are immutable under manipulation
*For any* scene graph with a locked node and any move or resize, the locked node SHALL be unchanged.
**Validates: Requirements 8.7**

### Property 15: Snapping picks nearest candidate within threshold
*For any* moving rectangle, candidate set and threshold, each axis SHALL snap to the nearest candidate edge or center within the threshold, and SHALL be unchanged if none is within it.
**Validates: Requirements 6.1**

### Property 16: Fractional coordinates are preserved
*For any* node with fractional coordinates, storing, undoing, and persisting SHALL NOT alter the values.
**Validates: Requirements 6.4**

### Property 17: Undo inverts an edit
*For any* scene graph and valid edit, applying the edit and then undo SHALL return a scene graph equal to the original.
**Validates: Requirements 11.1**

### Property 18: Redo restores an undone edit
*For any* scene graph and valid edit, apply, undo, redo SHALL yield a scene graph equal to the one after the edit.
**Validates: Requirements 11.2, 11.5**

### Property 19: Persistence round trip
*For any* scene graph built by committed operations, closing and reopening the Document_Store SHALL load a scene graph equal to the original.
**Validates: Requirements 10.4**

### Property 20: Serialization round trip
*For any* valid document, `from_json(to_canonical_json(d))` SHALL equal `d`.
**Validates: Requirements 12.7**

### Property 21: Canonical form is idempotent
*For any* canonical output `s`, `to_canonical_json(from_json(s))` SHALL equal `s` byte for byte.
**Validates: Requirements 12.8**

### Property 22: Serialization is deterministic and construction-order independent
*For any* document built through different insertion orders of the same final content, the serialized output SHALL be byte-identical.
**Validates: Requirements 12.2, 12.6**

### Property 23: Canonical formatting rules
*For any* document, the output SHALL be valid UTF-8 with sorted keys, two-space indentation, LF endings, a trailing newline, and numbers with no exponent and no trailing zeros.
**Validates: Requirements 12.1, 12.3, 12.4**

### Property 24: Single property change yields minimal diff
*For any* document and single scalar property change, the line diff between outputs SHALL touch only the line of that property.
**Validates: Requirements 12.10**

### Property 25: Malformed input is rejected without side effects
*For any* generated malformed or schema-invalid input, `from_json` SHALL return an error with a path and reason, and the open document SHALL be unchanged.
**Validates: Requirements 12.11**

### Property 26: Blob store is content-addressed and deduplicating
*For any* byte sequence, `put` SHALL store it at `blobs/sha256/<SHA-256 of bytes>`, and putting the same bytes again SHALL not create a second file.
**Validates: Requirements 13.1, 13.2**
