//! Document lifecycle: create, open, export, import and image import.
//!
//! A document lives in a workspace directory:
//!
//! ```text
//! <dir>/document.sqlite      Document_Store (WAL), autosaved through the persistence thread
//! <dir>/blobs/sha256/<hash>  Blob_Store
//! ```
//!
//! A Stratum_File is exported next to its blobs (`<export dir>/blobs/sha256/<hash>`). Writing
//! it never reads or modifies Git metadata, and paths inside a `.git` directory are refused.

use std::collections::BTreeSet;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use crate::blob::{BlobError, BlobStore};
use crate::history::History;
use crate::scene::{NodeData, NodeId, NodeKind, Op, OpError, Paint, SceneGraph};
use crate::serializer::{from_json, to_canonical_json, Document, Page, ParseError};
use crate::store::{SaveError, Store, StoreError};

/// File name of the Document_Store inside a workspace directory.
pub const STORE_FILE: &str = "document.sqlite";

/// Largest image accepted by `import_image` (256 MiB).
const MAX_IMAGE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Debug)]
pub enum DocumentError {
    Io(io::Error),
    Store(StoreError),
    Blob(BlobError),
    Parse(ParseError),
    Op(OpError),
    /// The directory holds no Document_Store, or the store has no document.
    NotADocument(PathBuf),
    /// The path points into Git metadata.
    GitMetadata(PathBuf),
    /// The file is not a supported raster image.
    UnsupportedImage(String),
}

impl fmt::Display for DocumentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DocumentError::Io(e) => write!(f, "I/O error: {e}"),
            DocumentError::Store(e) => write!(f, "{e}"),
            DocumentError::Blob(e) => write!(f, "{e}"),
            DocumentError::Parse(e) => write!(f, "invalid Stratum file at {e}"),
            DocumentError::Op(e) => write!(f, "edit rejected: {e:?}"),
            DocumentError::NotADocument(p) => write!(f, "{} does not contain a Stratum document", p.display()),
            DocumentError::GitMetadata(p) => write!(f, "refusing to write into Git metadata: {}", p.display()),
            DocumentError::UnsupportedImage(m) => write!(f, "unsupported image: {m}"),
        }
    }
}

impl std::error::Error for DocumentError {}

impl From<io::Error> for DocumentError {
    fn from(e: io::Error) -> Self {
        DocumentError::Io(e)
    }
}
impl From<StoreError> for DocumentError {
    fn from(e: StoreError) -> Self {
        DocumentError::Store(e)
    }
}
impl From<BlobError> for DocumentError {
    fn from(e: BlobError) -> Self {
        DocumentError::Blob(e)
    }
}
impl From<ParseError> for DocumentError {
    fn from(e: ParseError) -> Self {
        DocumentError::Parse(e)
    }
}
impl From<OpError> for DocumentError {
    fn from(e: OpError) -> Self {
        DocumentError::Op(e)
    }
}

/// Result of an export: blobs referenced by the document that could not be copied.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ExportReport {
    pub blobs_written: usize,
    pub missing_blobs: Vec<String>,
}

static ID_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A fresh node id, unique across processes and calls.
pub fn new_node_id() -> NodeId {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let n = ID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let low = ((std::process::id() as u64) << 32) | (n & 0xffff_ffff);
    NodeId((nanos << 64) | low as u128)
}

/// A fresh directory name component for an app-managed document.
pub fn new_document_dir_name() -> String {
    format!("{:032x}", new_node_id().0)
}

/// An open document: scene graph, history, Document_Store and Blob_Store.
pub struct Session {
    dir: PathBuf,
    pub graph: SceneGraph,
    pub pages: Vec<Page>,
    pub history: History,
    store: Store,
    blobs: BlobStore,
}

type Handler = Box<dyn Fn(&SaveError) + Send + 'static>;

impl Session {
    /// Creates an empty document with one page in `dir`. An existing document there is replaced.
    pub fn create(dir: impl AsRef<Path>, on_save_error: impl Fn(&SaveError) + Send + 'static) -> Result<Session, DocumentError> {
        let graph = SceneGraph::new(NodeId(0));
        let pages = vec![Page { id: new_node_id(), name: "Page 1".into(), root: graph.root() }];
        Self::init(dir.as_ref(), graph, pages, Box::new(on_save_error))
    }

    /// Opens the document in `dir` (or, given the `document.sqlite` file, its directory),
    /// loading the scene graph as of the last committed transaction.
    pub fn open(dir: impl AsRef<Path>, on_save_error: impl Fn(&SaveError) + Send + 'static) -> Result<Session, DocumentError> {
        let mut dir = dir.as_ref().to_path_buf();
        if dir.is_file() {
            dir = dir.parent().map(Path::to_path_buf).unwrap_or_default();
        }
        if !dir.join(STORE_FILE).is_file() {
            return Err(DocumentError::NotADocument(dir));
        }
        let store = Store::open_with_handler(dir.join(STORE_FILE), on_save_error)?;
        let graph = store.load_graph()?.ok_or_else(|| DocumentError::NotADocument(dir.clone()))?;
        let history = store.load_history()?;
        let pages = load_pages(&store, &graph)?;
        let blobs = BlobStore::open(&dir)?;
        Ok(Session { dir, graph, pages, history, store, blobs })
    }

    /// Creates a new document in `dir` from a Stratum_File. Blobs found next to the file
    /// (`<file dir>/blobs/sha256`) are copied into the new document. The current document,
    /// if any, is not involved, so a malformed file leaves it untouched.
    pub fn import_stratum(
        file: impl AsRef<Path>,
        dir: impl AsRef<Path>,
        on_save_error: impl Fn(&SaveError) + Send + 'static,
    ) -> Result<Session, DocumentError> {
        let file = file.as_ref();
        let text = fs::read_to_string(file)?;
        let doc = from_json(&text)?;
        let session = Self::init(dir.as_ref(), doc.graph, doc.pages, Box::new(on_save_error))?;
        if let Some(src_root) = file.parent() {
            if src_root.join("blobs").join("sha256").is_dir() {
                let src = BlobStore::open(src_root)?;
                for hash in referenced_blobs(&session.graph) {
                    if let Ok(bytes) = src.get(&hash) {
                        session.blobs.put(&bytes)?;
                    }
                }
            }
        }
        Ok(session)
    }

    fn init(dir: &Path, graph: SceneGraph, pages: Vec<Page>, handler: Handler) -> Result<Session, DocumentError> {
        fs::create_dir_all(dir)?;
        let store = Store::open_with_handler(dir.join(STORE_FILE), handler)?;
        store.init_document(&graph)?;
        save_pages(&store, &pages)?;
        let blobs = BlobStore::open(dir)?;
        Ok(Session { dir: dir.to_path_buf(), graph, pages, history: History::new(), store, blobs })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn blobs(&self) -> &BlobStore {
        &self.blobs
    }

    /// Applies `op`, records it in the history and queues it for autosave.
    pub fn apply(&mut self, op: Op) -> Result<(), DocumentError> {
        let inverse = self.graph.apply(op.clone())?;
        self.history.commit(op.clone(), inverse.clone());
        self.store.commit(&self.graph, op, inverse);
        Ok(())
    }

    /// Duplicates `ids` with their subtrees as one history entry. Copies sit directly above
    /// their originals, shifted by `offset`. Returns the new top-level ids (empty, and no
    /// history entry, if nothing was duplicated).
    pub fn duplicate(&mut self, ids: &[NodeId], offset: (f64, f64)) -> Result<Vec<NodeId>, DocumentError> {
        let (ops, new_ids) = crate::scene::duplicate_ops(&self.graph, ids, offset, new_node_id);
        if ops.is_empty() {
            return Ok(Vec::new());
        }
        self.apply(Op::Batch(ops))?;
        Ok(new_ids)
    }

    /// Deletes `ids` with their subtrees as one history entry, also removing interactions and
    /// flows that point at them (see `scene::delete_with_cleanup`). No entry if nothing is deleted.
    pub fn delete(&mut self, ids: &[NodeId]) -> Result<(), DocumentError> {
        match crate::scene::delete_with_cleanup(&self.graph, ids) {
            Op::Batch(ops) if ops.is_empty() => Ok(()),
            op => self.apply(op),
        }
    }

    /// Opens a history gesture. Edits made through gesture handlers collapse to one entry.
    pub fn begin_gesture(&mut self) {
        self.history.begin_gesture();
    }

    /// Persists the node changes of the latest edit made by a gesture handler (which has
    /// already applied it to `graph` and `history`).
    pub fn persist_gesture_step(&mut self) {
        if let Some((forward, inverse)) = self.history.last_gesture_commit() {
            self.store.commit_in_gesture(&self.graph, forward, inverse);
        }
    }

    /// Closes the gesture and persists its single collapsed history entry.
    /// Returns true if an entry was added.
    pub fn end_gesture(&mut self) -> bool {
        match self.history.end_gesture().cloned() {
            Some(entry) => {
                self.store.commit_gesture_end(&entry);
                true
            }
            None => false,
        }
    }

    /// Reverts the latest edit and persists the undo. False if there is nothing to undo.
    pub fn undo(&mut self) -> bool {
        if !self.history.undo(&mut self.graph) {
            return false;
        }
        if let Some(entry) = self.history.redo_entries().last() {
            self.store.commit_undo(&self.graph, entry);
        }
        true
    }

    /// Reapplies the latest undone edit and persists the redo. False if there is nothing to redo.
    pub fn redo(&mut self) -> bool {
        if !self.history.redo(&mut self.graph) {
            return false;
        }
        if let Some(entry) = self.history.undo_entries().last() {
            self.store.commit_redo(&self.graph, entry);
        }
        true
    }

    /// Writes the Stratum_File to `file` and the referenced blobs to `<file dir>/blobs/sha256`.
    /// The file is replaced atomically. Nothing under `.git` is read or written.
    pub fn export_stratum(&self, file: impl AsRef<Path>) -> Result<ExportReport, DocumentError> {
        let file = file.as_ref();
        reject_git_path(file)?;
        let out_dir = match file.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        fs::create_dir_all(&out_dir)?;
        let doc = Document { graph: self.graph.clone(), pages: self.pages.clone() };
        let json = to_canonical_json(&doc);

        let mut report = ExportReport::default();
        let referenced = referenced_blobs(&self.graph);
        if !referenced.is_empty() {
            let dest = BlobStore::open(&out_dir)?;
            for hash in referenced {
                match self.blobs.get(&hash) {
                    Ok(bytes) => {
                        dest.put(&bytes)?;
                        report.blobs_written += 1;
                    }
                    Err(BlobError::Missing(_)) | Err(BlobError::HashMismatch { .. }) | Err(BlobError::InvalidHash(_)) => {
                        report.missing_blobs.push(hash)
                    }
                    Err(e) => return Err(e.into()),
                }
            }
        }
        write_atomic(file, json.as_bytes())?;
        Ok(report)
    }

    /// Stores the image at `path` in the Blob_Store and adds a rectangle node with an image
    /// fill (referenced by hash) to the first page. Returns the new node's id.
    pub fn import_image(&mut self, path: impl AsRef<Path>) -> Result<NodeId, DocumentError> {
        let path = path.as_ref();
        if fs::metadata(path)?.len() > MAX_IMAGE_BYTES {
            return Err(DocumentError::UnsupportedImage("file is larger than 256 MiB".into()));
        }
        let bytes = fs::read(path)?;
        let (w, h) = image_size(&bytes)
            .ok_or_else(|| DocumentError::UnsupportedImage("not a PNG, JPEG, GIF, WebP or BMP file".into()))?;
        let hash = self.blobs.put(&bytes)?;
        let mut node = NodeData::new(new_node_id(), NodeKind::Rectangle, 0.0, 0.0, w as f64, h as f64);
        node.name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Image".into());
        node.fills = vec![Paint::Image { hash }];
        let id = node.id;
        let parent = self.pages.first().map(|p| p.root).filter(|r| self.graph.contains(*r)).unwrap_or(self.graph.root());
        let index = self.graph.children(parent).len();
        self.apply(Op::Create { node, parent, index })?;
        Ok(id)
    }

    /// Blocks until all committed edits are written.
    pub fn flush(&self) -> Result<(), SaveError> {
        self.store.flush()
    }
}

/// Hashes of all images referenced by fills and strokes.
pub fn referenced_blobs(graph: &SceneGraph) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut stack = vec![graph.root()];
    while let Some(id) = stack.pop() {
        if let Some(d) = graph.get(id) {
            let strokes = d.strokes.iter().map(|s| &s.paint);
            for p in d.fills.iter().chain(strokes) {
                if let Paint::Image { hash } = p {
                    out.insert(hash.clone());
                }
            }
        }
        stack.extend_from_slice(graph.children(id));
    }
    out
}

fn reject_git_path(path: &Path) -> Result<(), DocumentError> {
    let is_git = path.components().any(|c| matches!(c, Component::Normal(n) if n.eq_ignore_ascii_case(".git")));
    if is_git {
        Err(DocumentError::GitMetadata(path.to_path_buf()))
    } else {
        Ok(())
    }
}

fn write_atomic(dest: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = dest.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = dest.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    let result = (|| {
        let mut f = fs::File::create(&tmp)?;
        io::Write::write_all(&mut f, bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, dest)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

fn save_pages(store: &Store, pages: &[Page]) -> Result<(), StoreError> {
    let v: Vec<Value> = pages
        .iter()
        .map(|p| json!({"id": format!("{:032x}", p.id.0), "name": p.name, "root": format!("{:032x}", p.root.0)}))
        .collect();
    let text = Value::Array(v).to_string();
    store.with_connection(|c| {
        c.execute("INSERT OR REPLACE INTO meta(key, value) VALUES ('pages', ?1)", [text])?;
        Ok::<(), rusqlite::Error>(())
    })?;
    Ok(())
}

fn load_pages(store: &Store, graph: &SceneGraph) -> Result<Vec<Page>, StoreError> {
    use rusqlite::OptionalExtension;
    let text: Option<String> = store.with_connection(|c| {
        c.query_row("SELECT value FROM meta WHERE key = 'pages'", [], |r| r.get(0)).optional()
    })?;
    let bad = |m: &str| StoreError::Corrupt(format!("bad pages metadata: {m}"));
    let Some(text) = text else {
        return Ok(vec![Page { id: new_node_id(), name: "Page 1".into(), root: graph.root() }]);
    };
    let v: Value = serde_json::from_str(&text).map_err(|e| bad(&e.to_string()))?;
    let id_of = |v: &Value, k: &str| -> Result<NodeId, StoreError> {
        let s = v.get(k).and_then(Value::as_str).ok_or_else(|| bad(k))?;
        u128::from_str_radix(s, 16).map(NodeId).map_err(|_| bad(k))
    };
    v.as_array()
        .ok_or_else(|| bad("not an array"))?
        .iter()
        .map(|p| {
            Ok(Page {
                id: id_of(p, "id")?,
                name: p.get("name").and_then(Value::as_str).ok_or_else(|| bad("name"))?.to_string(),
                root: id_of(p, "root")?,
            })
        })
        .collect()
}

/// Pixel size of a PNG, JPEG, GIF, WebP or BMP image, read from its header.
pub fn image_size(b: &[u8]) -> Option<(u32, u32)> {
    let be32 = |o: usize| b.get(o..o + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]));
    let le16 = |o: usize| b.get(o..o + 2).map(|s| u16::from_le_bytes([s[0], s[1]]) as u32);
    let le24 = |o: usize| b.get(o..o + 3).map(|s| s[0] as u32 | (s[1] as u32) << 8 | (s[2] as u32) << 16);
    let size = if b.starts_with(b"\x89PNG\r\n\x1a\n") {
        (be32(16)?, be32(20)?)
    } else if b.starts_with(b"GIF87a") || b.starts_with(b"GIF89a") {
        (le16(6)?, le16(8)?)
    } else if b.starts_with(b"BM") {
        let w = b.get(18..22).map(|s| i32::from_le_bytes([s[0], s[1], s[2], s[3]]))?;
        let h = b.get(22..26).map(|s| i32::from_le_bytes([s[0], s[1], s[2], s[3]]))?;
        (w.unsigned_abs(), h.unsigned_abs())
    } else if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        match b.get(12..16)? {
            b"VP8X" => (le24(24)? + 1, le24(27)? + 1),
            b"VP8 " => (le16(26)? & 0x3fff, le16(28)? & 0x3fff),
            b"VP8L" => {
                let s = b.get(21..25)?;
                let w = 1 + (s[0] as u32 | ((s[1] as u32 & 0x3f) << 8));
                let h = 1 + ((s[1] as u32 >> 6) | (s[2] as u32) << 2 | ((s[3] as u32 & 0x0f) << 10));
                (w, h)
            }
            _ => return None,
        }
    } else if b.starts_with(&[0xff, 0xd8]) {
        let mut i = 2;
        loop {
            while *b.get(i)? != 0xff {
                i += 1;
            }
            while *b.get(i)? == 0xff {
                i += 1;
            }
            let marker = *b.get(i)?;
            i += 1;
            match marker {
                0xd8 | 0x01 | 0xd0..=0xd7 => continue,
                0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf => {
                    let h = b.get(i + 3..i + 5).map(|s| u16::from_be_bytes([s[0], s[1]]))? as u32;
                    let w = b.get(i + 5..i + 7).map(|s| u16::from_be_bytes([s[0], s[1]]))? as u32;
                    break (w, h);
                }
                _ => {
                    let len = b.get(i..i + 2).map(|s| u16::from_be_bytes([s[0], s[1]]))? as usize;
                    i += len;
                }
            }
        }
    } else {
        return None;
    };
    (size.0 > 0 && size.1 > 0).then_some(size)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{PageSettings, PropPatch};

    fn temp_dir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("stratum-doc-{name}-{}-{}", std::process::id(), new_document_dir_name()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(&p).unwrap();
        p
    }

    /// Minimal valid PNG header (signature + IHDR) for a `w` x `h` image.
    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        v.extend_from_slice(&w.to_be_bytes());
        v.extend_from_slice(&h.to_be_bytes());
        v.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        v
    }

    #[test]
    fn new_document_has_one_page_and_reopens() {
        let dir = temp_dir("new");
        let s = Session::create(&dir, |_| {}).unwrap();
        assert_eq!(s.pages.len(), 1);
        assert_eq!(s.graph.len(), 1);
        drop(s);
        let s = Session::open(&dir, |_| {}).unwrap();
        assert_eq!(s.pages.len(), 1);
        assert_eq!(s.pages[0].root, s.graph.root());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn open_rejects_directory_without_document() {
        let dir = temp_dir("none");
        assert!(matches!(Session::open(&dir, |_| {}), Err(DocumentError::NotADocument(_))));
        assert!(!dir.join(STORE_FILE).exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_image_persists_and_exports_blob_without_touching_git() {
        let dir = temp_dir("img");
        let ws = temp_dir("ws");
        fs::create_dir_all(ws.join(".git")).unwrap();
        fs::write(ws.join(".git").join("HEAD"), "ref: refs/heads/main\n").unwrap();
        let img = ws.join("pic.png");
        fs::write(&img, png(40, 30)).unwrap();

        let mut s = Session::create(dir.join("doc"), |_| {}).unwrap();
        let id = s.import_image(&img).unwrap();
        let node = s.graph.get(id).unwrap();
        assert_eq!((node.w, node.h), (40.0, 30.0));
        let Paint::Image { hash } = node.fills[0].clone() else { panic!("expected image fill") };
        assert!(s.blobs().contains(&hash));

        let out = ws.join("design.stratum.json");
        let report = s.export_stratum(&out).unwrap();
        assert_eq!(report, ExportReport { blobs_written: 1, missing_blobs: vec![] });
        assert!(ws.join("blobs/sha256").join(&hash).is_file());
        assert_eq!(fs::read_to_string(ws.join(".git/HEAD")).unwrap(), "ref: refs/heads/main\n");
        let json = fs::read_to_string(&out).unwrap();
        assert!(json.contains(&hash) && !json.contains("PNG"));

        // Autosave: reopen sees the image node.
        s.flush().unwrap();
        drop(s);
        let s2 = Session::open(dir.join("doc"), |_| {}).unwrap();
        assert!(s2.graph.contains(id));
        assert_eq!(s2.history.undo_entries().len(), 1);
        drop(s2);

        // Import creates an equal scene graph and copies the blob.
        let imported = Session::import_stratum(&out, dir.join("imported"), |_| {}).unwrap();
        assert_eq!(imported.graph, Session::open(dir.join("doc"), |_| {}).unwrap().graph);
        assert!(imported.blobs().contains(&hash));
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::remove_dir_all(&ws);
    }

    #[test]
    fn export_refuses_git_directory() {
        let dir = temp_dir("git");
        let s = Session::create(dir.join("doc"), |_| {}).unwrap();
        let err = s.export_stratum(dir.join(".git").join("x.stratum.json")).unwrap_err();
        assert!(matches!(err, DocumentError::GitMetadata(_)));
        assert!(!dir.join(".git").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_rejects_malformed_file_and_non_images() {
        let dir = temp_dir("bad");
        let bad = dir.join("bad.stratum.json");
        fs::write(&bad, "{ not json").unwrap();
        assert!(matches!(Session::import_stratum(&bad, dir.join("new"), |_| {}), Err(DocumentError::Parse(_))));
        assert!(!dir.join("new").exists());

        let mut s = Session::create(dir.join("doc"), |_| {}).unwrap();
        let txt = dir.join("a.txt");
        fs::write(&txt, "hello").unwrap();
        assert!(matches!(s.import_image(&txt), Err(DocumentError::UnsupportedImage(_))));
        assert_eq!(s.graph.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    fn add(s: &mut Session, kind: NodeKind, parent: NodeId, x: f64) -> NodeId {
        let mut d = NodeData::new(new_node_id(), kind, x, 5.0, 20.0, 10.0);
        d.name = format!("n{x}");
        d.fills = vec![Paint::Image { hash: "abc".into() }];
        let id = d.id;
        let index = s.graph.children(parent).len();
        s.apply(Op::Create { node: d, parent, index }).unwrap();
        id
    }

    /// Structure of a subtree without ids: (data with id cleared, children).
    fn shape(g: &SceneGraph, id: NodeId) -> (NodeData, Vec<(NodeData, usize)>) {
        let mut out = Vec::new();
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            let mut d = g.get(n).unwrap().clone();
            d.id = NodeId(0);
            out.push((d, g.children(n).len()));
            stack.extend(g.children(n).iter().rev());
        }
        (out[0].0.clone(), out)
    }

    #[test]
    fn duplicate_copies_subtrees_above_originals_with_undo_and_reopen() {
        let dir = temp_dir("dup");
        let mut s = Session::create(dir.join("doc"), |_| {}).unwrap();
        let root = s.graph.root();
        let a = add(&mut s, NodeKind::Frame, root, 0.0);
        let a1 = add(&mut s, NodeKind::Rectangle, a, 1.0);
        let b = add(&mut s, NodeKind::Rectangle, root, 50.0);
        let c = add(&mut s, NodeKind::Ellipse, root, 80.0);
        let before = s.graph.clone();
        let entries = s.history.undo_entries().len();

        // Nested selection (a and a1) normalises to a; unknown ids and the root are skipped.
        let new = s.duplicate(&[a1, a, b, root, NodeId(999)], (10.0, 10.0)).unwrap();
        assert_eq!(new.len(), 2);
        assert_eq!(s.history.undo_entries().len(), entries + 1);
        let kids = s.graph.children(root).to_vec();
        assert_eq!(kids, vec![a, new[0], b, new[1], c]);
        assert_ne!(new[0], new[1]);
        assert_eq!(s.graph.len(), before.len() + 3);

        // Same data except ids and the offset of top-level copies.
        let (orig, copy) = (shape(&s.graph, a), shape(&s.graph, new[0]));
        assert_eq!(copy.1.len(), 2);
        assert_eq!((copy.0.x, copy.0.y), (orig.0.x + 10.0, orig.0.y + 10.0));
        assert_eq!(copy.1[1], orig.1[1]);
        assert_eq!(s.graph.children(new[0]).len(), 1);
        assert_ne!(s.graph.children(new[0])[0], a1);
        let mut o = orig.0.clone();
        o.x += 10.0;
        o.y += 10.0;
        assert_eq!(copy.0, o);

        let after = s.graph.clone();
        assert!(s.undo());
        assert_eq!(s.graph, before);
        assert!(s.redo());
        assert_eq!(s.graph, after);

        s.flush().unwrap();
        drop(s);
        let s = Session::open(dir.join("doc"), |_| {}).unwrap();
        assert_eq!(s.graph, after);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn duplicate_of_nothing_adds_no_history() {
        let dir = temp_dir("dup-none");
        let mut s = Session::create(dir.join("doc"), |_| {}).unwrap();
        let root = s.graph.root();
        assert!(s.duplicate(&[root], (1.0, 1.0)).unwrap().is_empty());
        assert!(s.history.undo_entries().is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn page_settings_are_undoable_persisted_and_exported() {
        let dir = temp_dir("page");
        let mut s = Session::create(dir.join("doc"), |_| {}).unwrap();
        let page = PageSettings { opacity: 0.3, show_in_exports: true, ..PageSettings::default() };
        let root = s.graph.root();
        s.apply(Op::SetProps { id: root, props: PropPatch { page: Some(page), ..Default::default() } }).unwrap();
        assert_eq!(s.graph.page_settings(), page);
        assert!(s.undo());
        assert_eq!(s.graph.page_settings(), PageSettings::default());
        assert!(s.redo());
        assert_eq!(s.graph.page_settings(), page);

        s.flush().unwrap();
        let out = dir.join("page.stratum.json");
        s.export_stratum(&out).unwrap();
        drop(s);
        let s = Session::open(dir.join("doc"), |_| {}).unwrap();
        assert_eq!(s.graph.page_settings(), page);
        assert_eq!(s.history.undo_entries().len(), 1);
        let imported = Session::import_stratum(&out, dir.join("imp"), |_| {}).unwrap();
        assert_eq!(imported.graph.page_settings(), page);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_cleans_prototype_references_and_survives_undo_redo_and_reopen() {
        use crate::scene::{Action, Flow, Interaction, PrototypeSettings, Transition, Trigger};
        let dir = temp_dir("proto_delete");
        let mut s = Session::create(dir.join("doc"), |_| {}).unwrap();
        let root = s.graph.root();
        let f1 = add(&mut s, NodeKind::Frame, root, 0.0);
        let f2 = add(&mut s, NodeKind::Frame, root, 200.0);
        let r = add(&mut s, NodeKind::Rectangle, f1, 1.0);
        let it = Interaction { id: "a".into(), trigger: Trigger::OnClick, action: Action::Navigate { target: f2 }, transition: Transition::default() };
        s.apply(Op::SetProps { id: r, props: PropPatch { interactions: Some(vec![it]), ..Default::default() } }).unwrap();
        let proto = PrototypeSettings { flows: vec![Flow { id: "f".into(), name: "F".into(), start: f2 }], ..Default::default() };
        s.apply(Op::SetProps { id: root, props: PropPatch { prototype: Some(proto), ..Default::default() } }).unwrap();
        let before = s.graph.clone();

        s.delete(&[f2]).unwrap();
        assert!(s.graph.get(r).unwrap().interactions.is_empty());
        assert!(s.graph.prototype_settings().flows.is_empty());
        let after = s.graph.clone();
        assert!(s.undo());
        assert_eq!(s.graph, before);
        assert!(s.redo());
        assert_eq!(s.graph, after);
        assert!(s.undo());

        s.flush().unwrap();
        drop(s);
        let s = Session::open(dir.join("doc"), |_| {}).unwrap();
        assert_eq!(s.graph, before);
        let _ = fs::remove_dir_all(&dir);
    }
}