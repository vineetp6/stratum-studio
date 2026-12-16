//! Paged scene: compact resident node table plus an LRU cache of full node data (requirements 15.3, 15.5).
//!
//! SQLite is the source of truth. For every node, memory holds only a [`NodeMeta`] (id, parent,
//! kind, world bounds, draw order, pickability). The spatial index is built from those bounds.
//! Full [`NodeData`] (fills, strokes, text, ...) lives in the `nodes` table and is cached in an
//! LRU keyed by [`NodeId`]. Cache misses are loaded by a worker thread with its own read-only
//! connection, so no call on [`PagedScene`] ever waits on SQLite after `open`/`reload`.
//!
//! Typical frame loop: `cull(viewport)` to get the ids to draw, `request` the ones whose
//! [`PagedScene::get`] returns `None`, and draw them on a later frame once they arrive.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags};

use crate::scene::{NodeData, NodeId, NodeKind};
use crate::spatial::SpatialIndex;
use crate::store::{kind_from_name, node_id_from_blob, read_node, StoreError};
use crate::viewport::{Point, Rect};

/// Default number of nodes whose full data is kept resident.
pub const DEFAULT_CACHE_CAPACITY: usize = 2048;

/// Everything the renderer heap keeps for a node outside the cache.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NodeMeta {
    pub id: NodeId,
    pub parent: Option<NodeId>,
    pub kind: NodeKind,
    /// World-space bounds (zero-sized for the root).
    pub bounds: Rect,
    /// Position in depth-first paint order; greater is drawn on top.
    pub draw_order: u32,
    /// False if the node or any ancestor is hidden or locked.
    pub pickable: bool,
}

#[derive(Debug, Clone)]
pub struct PagedConfig {
    /// Maximum number of cached full nodes (at least 1).
    pub cache_capacity: usize,
    /// Test hook: delay the worker adds before each load, to model a slow disk.
    pub load_delay: Duration,
}

impl Default for PagedConfig {
    fn default() -> Self {
        PagedConfig { cache_capacity: DEFAULT_CACHE_CAPACITY, load_delay: Duration::ZERO }
    }
}

// ---------------------------------------------------------------------------------------------
// LRU cache
// ---------------------------------------------------------------------------------------------

/// Least-recently-used cache. `get` and `insert` are O(log n).
#[derive(Debug)]
pub struct LruCache<V> {
    capacity: usize,
    tick: u64,
    map: HashMap<NodeId, (V, u64)>,
    order: BTreeMap<u64, NodeId>,
}

impl<V> LruCache<V> {
    pub fn new(capacity: usize) -> Self {
        LruCache { capacity: capacity.max(1), tick: 0, map: HashMap::new(), order: BTreeMap::new() }
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    pub fn capacity(&self) -> usize {
        self.capacity
    }

    pub fn contains(&self, id: NodeId) -> bool {
        self.map.contains_key(&id)
    }

    /// Returns the value and marks it most recently used.
    pub fn get(&mut self, id: NodeId) -> Option<&V> {
        self.tick += 1;
        let tick = self.tick;
        let entry = self.map.get_mut(&id)?;
        self.order.remove(&entry.1);
        entry.1 = tick;
        self.order.insert(tick, id);
        Some(&entry.0)
    }

    /// Inserts a value as most recently used. Returns the evicted id, if the cache was full.
    pub fn insert(&mut self, id: NodeId, value: V) -> Option<NodeId> {
        self.tick += 1;
        if let Some((_, old)) = self.map.insert(id, (value, self.tick)) {
            self.order.remove(&old);
        }
        self.order.insert(self.tick, id);
        if self.map.len() > self.capacity {
            let (&oldest, &victim) = self.order.iter().next().expect("non-empty");
            self.order.remove(&oldest);
            self.map.remove(&victim);
            return Some(victim);
        }
        None
    }

    pub fn remove(&mut self, id: NodeId) -> Option<V> {
        let (v, t) = self.map.remove(&id)?;
        self.order.remove(&t);
        Some(v)
    }

    pub fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
    }
}

// ---------------------------------------------------------------------------------------------
// Shared state with the loader thread
// ---------------------------------------------------------------------------------------------

struct Inner {
    cache: LruCache<Arc<NodeData>>,
    in_flight: HashSet<NodeId>,
}

struct Shared {
    inner: Mutex<Inner>,
    /// Bumped by `invalidate`/`reload`; loads started under an older epoch are discarded.
    epoch: AtomicU64,
}

fn lock(m: &Mutex<Inner>) -> MutexGuard<'_, Inner> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

struct LoadRequest {
    id: NodeId,
    epoch: u64,
}

fn open_reader(path: &Path) -> Result<Connection, StoreError> {
    Ok(Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)?)
}

fn loader_loop(conn: Connection, shared: Arc<Shared>, rx: mpsc::Receiver<LoadRequest>, delay: Duration) {
    while let Ok(req) = rx.recv() {
        if !delay.is_zero() {
            std::thread::sleep(delay);
        }
        // SQLite runs without the cache lock held, so readers are never blocked by I/O.
        let loaded = read_node(&conn, req.id).ok().flatten();
        let mut inner = lock(&shared.inner);
        if req.epoch == shared.epoch.load(Ordering::SeqCst) {
            inner.in_flight.remove(&req.id);
            if let Some(data) = loaded {
                inner.cache.insert(req.id, Arc::new(data));
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// PagedScene
// ---------------------------------------------------------------------------------------------

pub struct PagedScene {
    path: PathBuf,
    root: NodeId,
    meta: HashMap<NodeId, NodeMeta>,
    index: SpatialIndex,
    shared: Arc<Shared>,
    tx: Option<Sender<LoadRequest>>,
    thread: Option<JoinHandle<()>>,
}

struct RawRow {
    parent: Option<NodeId>,
    kind: NodeKind,
    rect: (f64, f64, f64, f64),
    hidden_or_locked: bool,
}

impl PagedScene {
    pub fn open(path: impl AsRef<Path>) -> Result<PagedScene, StoreError> {
        Self::open_with(path, PagedConfig::default())
    }

    /// Loads the compact table synchronously (this is the open step, not a frame-time call)
    /// and starts the loader thread.
    pub fn open_with(path: impl AsRef<Path>, config: PagedConfig) -> Result<PagedScene, StoreError> {
        let path = path.as_ref().to_path_buf();
        let conn = open_reader(&path)?;
        let (root, meta, index) = build_compact(&conn)?;
        let shared = Arc::new(Shared {
            inner: Mutex::new(Inner { cache: LruCache::new(config.cache_capacity), in_flight: HashSet::new() }),
            epoch: AtomicU64::new(0),
        });
        let (tx, rx) = mpsc::channel();
        let loader_shared = shared.clone();
        let delay = config.load_delay;
        let thread = std::thread::Builder::new()
            .name("stratum-paged-loader".into())
            .spawn(move || loader_loop(conn, loader_shared, rx, delay))
            .map_err(|e| StoreError::Corrupt(format!("cannot start loader thread: {e}")))?;
        Ok(PagedScene { path, root, meta, index, shared, tx: Some(tx), thread: Some(thread) })
    }

    /// Rebuilds the compact table from the database and drops all cached node data.
    /// Call after the persistence queue has been flushed. Blocks like `open`.
    pub fn reload(&mut self) -> Result<(), StoreError> {
        let conn = open_reader(&self.path)?;
        let (root, meta, index) = build_compact(&conn)?;
        self.root = root;
        self.meta = meta;
        self.index = index;
        self.invalidate_all();
        Ok(())
    }

    // --- SceneGraph-compatible queries on the compact table ---------------------------------

    pub fn root(&self) -> NodeId {
        self.root
    }

    pub fn len(&self) -> usize {
        self.meta.len()
    }

    pub fn is_empty(&self) -> bool {
        self.meta.is_empty()
    }

    pub fn contains(&self, id: NodeId) -> bool {
        self.meta.contains_key(&id)
    }

    pub fn meta(&self, id: NodeId) -> Option<&NodeMeta> {
        self.meta.get(&id)
    }

    pub fn parent(&self, id: NodeId) -> Option<NodeId> {
        self.meta.get(&id).and_then(|m| m.parent)
    }

    pub fn spatial_index(&self) -> &SpatialIndex {
        &self.index
    }

    /// Topmost pickable node whose world bounds contain `p`. Uses only the compact table.
    pub fn hit_test(&self, p: Point) -> Option<NodeId> {
        self.index
            .query_point(p)
            .into_iter()
            .filter_map(|id| self.meta.get(&id))
            .filter(|m| m.pickable)
            .max_by_key(|m| m.draw_order)
            .map(|m| m.id)
    }

    /// Pickable nodes intersecting `r`, bottom to top.
    pub fn query_rect(&self, r: Rect) -> Vec<NodeId> {
        self.sorted(r, true)
    }

    /// All nodes intersecting `r` (for rendering), bottom to top.
    pub fn cull(&self, r: Rect) -> Vec<NodeId> {
        self.sorted(r, false)
    }

    fn sorted(&self, r: Rect, pickable_only: bool) -> Vec<NodeId> {
        let mut hits: Vec<&NodeMeta> = self
            .index
            .query_rect(r)
            .into_iter()
            .filter_map(|id| self.meta.get(&id))
            .filter(|m| !pickable_only || m.pickable)
            .collect();
        hits.sort_by_key(|m| m.draw_order);
        hits.into_iter().map(|m| m.id).collect()
    }

    // --- Cached full node data --------------------------------------------------------------

    /// Cached data for `id`, marking it recently used. Never touches SQLite and never waits
    /// on I/O. On a miss, returns `None`; call [`PagedScene::request`] to load it.
    pub fn get(&self, id: NodeId) -> Option<Arc<NodeData>> {
        lock(&self.shared.inner).cache.get(id).cloned()
    }

    /// Schedules a background load if `id` is neither cached nor already loading.
    /// Returns immediately. Returns false for ids not in the document.
    pub fn request(&self, id: NodeId) -> bool {
        if !self.meta.contains_key(&id) {
            return false;
        }
        let epoch;
        {
            let mut inner = lock(&self.shared.inner);
            if inner.cache.get(id).is_some() || !inner.in_flight.insert(id) {
                return true;
            }
            epoch = self.shared.epoch.load(Ordering::SeqCst);
        }
        let sent = self.tx.as_ref().is_some_and(|tx| tx.send(LoadRequest { id, epoch }).is_ok());
        if !sent {
            lock(&self.shared.inner).in_flight.remove(&id);
        }
        true
    }

    /// Requests every node intersecting `r` that is not cached. Returns how many were missing.
    pub fn prefetch(&self, r: Rect) -> usize {
        let mut missing = 0;
        for id in self.cull(r) {
            if self.get(id).is_none() {
                missing += 1;
                self.request(id);
            }
        }
        missing
    }

    /// Drops cached data for `ids` (after the nodes changed in the store).
    pub fn invalidate(&self, ids: &[NodeId]) {
        self.shared.epoch.fetch_add(1, Ordering::SeqCst);
        let mut inner = lock(&self.shared.inner);
        for id in ids {
            inner.cache.remove(*id);
        }
        // Outstanding loads are now stale and will be discarded, so they no longer count.
        inner.in_flight.clear();
    }

    pub fn invalidate_all(&self) {
        self.shared.epoch.fetch_add(1, Ordering::SeqCst);
        let mut inner = lock(&self.shared.inner);
        inner.cache.clear();
        inner.in_flight.clear();
    }

    pub fn cached_len(&self) -> usize {
        lock(&self.shared.inner).cache.len()
    }

    pub fn is_cached(&self, id: NodeId) -> bool {
        lock(&self.shared.inner).cache.contains(id)
    }

    /// Number of loads requested but not yet finished.
    pub fn pending_loads(&self) -> usize {
        lock(&self.shared.inner).in_flight.len()
    }
}

impl Drop for PagedScene {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

type Compact = (NodeId, HashMap<NodeId, NodeMeta>, SpatialIndex);

/// Reads id, parent, kind, bounds and visible/locked flags of all nodes (not their props),
/// then computes world bounds, draw order and pickability by one depth-first walk.
fn build_compact(conn: &Connection) -> Result<Compact, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, parent, kind, x, y, w, h,
                COALESCE(json_extract(props, '$.visible'), 1), COALESCE(json_extract(props, '$.locked'), 0)
         FROM nodes ORDER BY parent, sort_key",
    )?;
    let mut rows = stmt.query([])?;
    let mut raw: HashMap<NodeId, RawRow> = HashMap::new();
    // Children in sort_key order, because of the ORDER BY.
    let mut children: HashMap<NodeId, Vec<NodeId>> = HashMap::new();
    let mut root = None;
    while let Some(r) = rows.next()? {
        let id = node_id_from_blob(&r.get::<_, Vec<u8>>(0)?)?;
        let parent = r.get::<_, Option<Vec<u8>>>(1)?.map(|b| node_id_from_blob(&b)).transpose()?;
        let kind = kind_from_name(&r.get::<_, String>(2)?)?;
        let visible: i64 = r.get(7)?;
        let locked: i64 = r.get(8)?;
        match parent {
            Some(p) => children.entry(p).or_default().push(id),
            None => {
                if root.replace(id).is_some() {
                    return Err(StoreError::Corrupt("more than one root node".into()));
                }
            }
        }
        raw.insert(
            id,
            RawRow {
                parent,
                kind,
                rect: (r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?),
                hidden_or_locked: visible == 0 || locked != 0,
            },
        );
    }
    let root = root.ok_or_else(|| StoreError::Corrupt("document has no root node".into()))?;

    let mut meta = HashMap::with_capacity(raw.len());
    let mut index = SpatialIndex::new();
    let mut order = 0u32;
    // (id, parent world origin, parent pickable)
    let mut stack = vec![(root, (0.0, 0.0), true)];
    while let Some((id, (ox, oy), parent_pickable)) = stack.pop() {
        let row = &raw[&id];
        let (x, y) = (ox + row.rect.0, oy + row.rect.1);
        // The root is never hidden or locked by the user.
        let pickable = parent_pickable && (id == root || !row.hidden_or_locked);
        let bounds = if id == root { Rect::new(0.0, 0.0, 0.0, 0.0) } else { Rect::new(x, y, row.rect.2, row.rect.3) };
        if id != root {
            index.upsert(id, bounds);
        }
        meta.insert(id, NodeMeta { id, parent: row.parent, kind: row.kind, bounds, draw_order: order, pickable });
        order += 1;
        if let Some(kids) = children.get(&id) {
            // Reverse so the first child is popped (and numbered) first.
            for c in kids.iter().rev() {
                stack.push((*c, (x, y), pickable));
            }
        }
    }
    if meta.len() != raw.len() {
        return Err(StoreError::Corrupt(format!("{} nodes unreachable from root", raw.len() - meta.len())));
    }
    Ok((root, meta, index))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Op, PropPatch, SceneGraph};
    use crate::store::Store;
    use std::sync::atomic::AtomicU32;
    use std::time::Instant;

    static COUNTER: AtomicU32 = AtomicU32::new(0);

    struct TempDb(PathBuf);

    impl TempDb {
        fn new() -> Self {
            let n = COUNTER.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!("stratum-paged-test-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            TempDb(dir.join("doc.sqlite"))
        }
    }

    impl Drop for TempDb {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    const ROOT: NodeId = NodeId(0);

    /// Root with `n` rectangles in a row (node i at x = 20*i, 10x10) on a store at `db`.
    fn fixture(db: &TempDb, n: u128) -> (Store, SceneGraph) {
        let store = Store::open(&db.0).unwrap();
        let mut g = SceneGraph::new(ROOT);
        for i in 1..=n {
            let mut d = NodeData::new(NodeId(i), NodeKind::Rectangle, 20.0 * i as f64, 0.0, 10.0, 10.0);
            d.name = format!("n{i}");
            g.apply(Op::Create { node: d, parent: ROOT, index: (i - 1) as usize }).unwrap();
        }
        store.init_document(&g).unwrap();
        (store, g)
    }

    fn wait_for(limit: Duration, mut f: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < limit {
            if f() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        f()
    }

    #[test]
    fn lru_evicts_least_recently_used() {
        let mut c = LruCache::new(2);
        assert_eq!(c.insert(NodeId(1), "a"), None);
        assert_eq!(c.insert(NodeId(2), "b"), None);
        // Touch 1 so that 2 becomes the oldest.
        assert_eq!(c.get(NodeId(1)), Some(&"a"));
        assert_eq!(c.insert(NodeId(3), "c"), Some(NodeId(2)));
        assert!(c.contains(NodeId(1)) && c.contains(NodeId(3)) && !c.contains(NodeId(2)));
        assert_eq!(c.len(), 2);
        // Re-inserting an existing key replaces it without evicting.
        assert_eq!(c.insert(NodeId(1), "a2"), None);
        assert_eq!(c.get(NodeId(1)), Some(&"a2"));
        assert_eq!(c.remove(NodeId(3)), Some("c"));
        assert_eq!(c.len(), 1);
    }

    #[test]
    fn compact_table_matches_scene_graph() {
        let db = TempDb::new();
        let (_store, g) = fixture(&db, 10);
        let p = PagedScene::open(&db.0).unwrap();
        assert_eq!(p.len(), g.len());
        assert_eq!(p.root(), ROOT);
        assert_eq!(p.parent(NodeId(3)), Some(ROOT));
        assert_eq!(p.meta(NodeId(3)).unwrap().kind, NodeKind::Rectangle);
        assert_eq!(p.spatial_index().len(), 10);
        let r = Rect::new(55.0, 0.0, 50.0, 5.0);
        assert_eq!(p.query_rect(r), g.query_rect(r));
        assert_eq!(p.hit_test(Point::new(45.0, 5.0)), g.hit_test(Point::new(45.0, 5.0)));
        assert_eq!(p.hit_test(Point::new(15.0, 5.0)), g.hit_test(Point::new(15.0, 5.0)));
    }

    #[test]
    fn hidden_and_locked_nodes_are_not_pickable_and_hit_test_uses_draw_order() {
        let db = TempDb::new();
        let (store, mut g) = fixture(&db, 0);
        // Frame 1 containing node 2; node 3 overlaps node 2 on top; node 4 is hidden on top of all.
        let frame = NodeData::new(NodeId(1), NodeKind::Frame, 0.0, 0.0, 100.0, 100.0);
        g.apply(Op::Create { node: frame, parent: ROOT, index: 0 }).unwrap();
        for (id, parent) in [(2u128, NodeId(1)), (3, ROOT), (4, ROOT)] {
            let d = NodeData::new(NodeId(id), NodeKind::Rectangle, 10.0, 10.0, 20.0, 20.0);
            let idx = g.children(parent).len();
            g.apply(Op::Create { node: d, parent, index: idx }).unwrap();
        }
        g.apply(Op::SetProps {
            id: NodeId(4),
            props: PropPatch { visible: Some(false), ..Default::default() },
        })
        .unwrap();
        store.init_document(&g).unwrap();
        let p = PagedScene::open(&db.0).unwrap();
        let pt = Point::new(15.0, 15.0);
        assert_eq!(p.hit_test(pt), Some(NodeId(3)));
        assert_eq!(p.hit_test(pt), g.hit_test(pt));
        assert!(!p.meta(NodeId(4)).unwrap().pickable);
        assert!(p.meta(NodeId(2)).unwrap().draw_order < p.meta(NodeId(3)).unwrap().draw_order);
        assert_eq!(p.cull(Rect::new(0.0, 0.0, 50.0, 50.0)), vec![NodeId(1), NodeId(2), NodeId(3), NodeId(4)]);
    }

    #[test]
    fn request_loads_full_data_in_background() {
        let db = TempDb::new();
        let (_store, g) = fixture(&db, 5);
        let p = PagedScene::open(&db.0).unwrap();
        assert!(p.get(NodeId(2)).is_none());
        assert!(p.request(NodeId(2)));
        assert!(wait_for(Duration::from_secs(5), || p.get(NodeId(2)).is_some()));
        assert_eq!(*p.get(NodeId(2)).unwrap(), *g.get(NodeId(2)).unwrap());
        assert_eq!(p.pending_loads(), 0);
        assert!(!p.request(NodeId(999)), "unknown ids are rejected");
    }

    #[test]
    fn cache_is_bounded_and_evicts_oldest() {
        let db = TempDb::new();
        let (_store, _g) = fixture(&db, 5);
        let cfg = PagedConfig { cache_capacity: 2, ..Default::default() };
        let p = PagedScene::open_with(&db.0, cfg).unwrap();
        for id in [1u128, 2] {
            p.request(NodeId(id));
            assert!(wait_for(Duration::from_secs(5), || p.is_cached(NodeId(id))));
        }
        // Touch 1 so 2 is the least recently used.
        assert!(p.get(NodeId(1)).is_some());
        p.request(NodeId(3));
        assert!(wait_for(Duration::from_secs(5), || p.is_cached(NodeId(3))));
        assert_eq!(p.cached_len(), 2);
        assert!(p.is_cached(NodeId(1)) && p.is_cached(NodeId(3)) && !p.is_cached(NodeId(2)));
        // The evicted node reloads on demand.
        p.request(NodeId(2));
        assert!(wait_for(Duration::from_secs(5), || p.is_cached(NodeId(2))));
        assert_eq!(p.cached_len(), 2);
    }

    #[test]
    fn requests_do_not_block_the_calling_thread() {
        let db = TempDb::new();
        let (_store, _g) = fixture(&db, 20);
        let delay = Duration::from_millis(100);
        let p = PagedScene::open_with(&db.0, PagedConfig { load_delay: delay, ..Default::default() }).unwrap();
        let start = Instant::now();
        let missing = p.prefetch(Rect::new(0.0, 0.0, 1000.0, 10.0));
        // Hit testing and lookups also stay responsive while loads are outstanding.
        let _ = p.hit_test(Point::new(25.0, 5.0));
        assert!(p.get(NodeId(1)).is_none());
        let elapsed = start.elapsed();
        assert!(missing >= 10);
        // Serving 10+ loads at 100 ms each would take over a second if the caller waited.
        assert!(elapsed < delay, "caller blocked for {elapsed:?}");
        assert!(p.pending_loads() > 0);
        assert!(wait_for(Duration::from_secs(10), || p.pending_loads() == 0));
        assert!(p.get(NodeId(1)).is_some());
    }

    #[test]
    fn duplicate_requests_load_once_and_invalidate_discards_stale_loads() {
        let db = TempDb::new();
        let (store, mut g) = fixture(&db, 3);
        let p = PagedScene::open_with(&db.0, PagedConfig { load_delay: Duration::from_millis(50), ..Default::default() })
            .unwrap();
        p.request(NodeId(1));
        p.request(NodeId(1));
        assert_eq!(p.pending_loads(), 1);
        // Invalidate while the load is in flight: the stale result must not enter the cache.
        p.invalidate(&[NodeId(1)]);
        assert_eq!(p.pending_loads(), 0);
        std::thread::sleep(Duration::from_millis(300));
        assert!(!p.is_cached(NodeId(1)));

        // After an edit is persisted, a reload sees the new data.
        let op = Op::SetProps { id: NodeId(1), props: PropPatch { name: Some("renamed".into()), ..Default::default() } };
        let inv = g.apply(op.clone()).unwrap();
        store.commit(&g, op, inv);
        store.flush().unwrap();
        p.request(NodeId(1));
        assert!(wait_for(Duration::from_secs(5), || p.get(NodeId(1)).is_some()));
        assert_eq!(p.get(NodeId(1)).unwrap().name, "renamed");
    }

    #[test]
    fn reload_picks_up_moved_nodes() {
        let db = TempDb::new();
        let (store, mut g) = fixture(&db, 2);
        let mut p = PagedScene::open(&db.0).unwrap();
        let op = Op::Move { id: NodeId(1), dx: 500.0, dy: 0.0 };
        let inv = g.apply(op.clone()).unwrap();
        store.commit(&g, op, inv);
        store.flush().unwrap();
        assert!(p.hit_test(Point::new(25.0, 5.0)).is_some());
        p.reload().unwrap();
        assert_eq!(p.hit_test(Point::new(25.0, 5.0)), None);
        assert_eq!(p.hit_test(Point::new(525.0, 5.0)), Some(NodeId(1)));
    }
}
