//! Integration tests for the Document_Store: history persistence, crash recovery,
//! fault injection and newer-schema refusal.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::Connection;
use stratum_core::history::History;
use stratum_core::scene::{NodeData, NodeId, NodeKind, Op, SceneGraph};
use stratum_core::store::{SaveError, Store, StoreError, SCHEMA_VERSION};

static COUNTER: AtomicU32 = AtomicU32::new(0);

struct TempDb(PathBuf);

impl TempDb {
    fn new() -> Self {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("stratum-it-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        TempDb(dir.join("doc.sqlite"))
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
    }
}

fn rect(id: u128) -> NodeData {
    NodeData::new(NodeId(id), NodeKind::Rectangle, 0.5, 1.5, 10.0, 10.0)
}

fn create(id: u128) -> Op {
    Op::Create { node: rect(id), parent: NodeId(0), index: 0 }
}

/// Applies `op`, records it in `h` and persists it.
fn edit(s: &Store, h: &mut History, g: &mut SceneGraph, op: Op) {
    let inv = g.apply(op.clone()).unwrap();
    h.commit(op.clone(), inv.clone());
    s.commit(g, op, inv);
}

/// Like `edit`, for a commit inside an open gesture.
fn gesture_edit(s: &Store, h: &mut History, g: &mut SceneGraph, op: Op) {
    let inv = g.apply(op.clone()).unwrap();
    h.commit(op.clone(), inv.clone());
    s.commit_in_gesture(g, op, inv);
}

fn undo(s: &Store, h: &mut History, g: &mut SceneGraph) {
    assert!(h.undo(g));
    let entry = h.redo_entries().last().unwrap().clone();
    s.commit_undo(g, &entry);
}

fn redo(s: &Store, h: &mut History, g: &mut SceneGraph) {
    assert!(h.redo(g));
    let entry = h.undo_entries().last().unwrap().clone();
    s.commit_redo(g, &entry);
}

#[test]
fn history_survives_close_and_reopen() {
    let db = TempDb::new();
    let mut g = SceneGraph::new(NodeId(0));
    let mut h = History::new();
    {
        let s = Store::open(&db.0).unwrap();
        s.init_document(&g).unwrap();
        for i in 1..=4 {
            edit(&s, &mut h, &mut g, create(i));
        }
        // Gesture entry: one batch for several moves.
        h.begin_gesture();
        for _ in 0..3 {
            gesture_edit(&s, &mut h, &mut g, Op::Move { id: NodeId(1), dx: 1.5, dy: 0.0 });
        }
        let entry = h.end_gesture().unwrap().clone();
        s.commit_gesture_end(&entry);
        undo(&s, &mut h, &mut g);
        undo(&s, &mut h, &mut g);
        redo(&s, &mut h, &mut g);
        s.flush().unwrap();
    }
    let s = Store::open(&db.0).unwrap();
    let mut g2 = s.load_graph().unwrap().unwrap();
    let mut h2 = s.load_history().unwrap();
    assert_eq!(g2, g);
    assert_eq!(h2.undo_entries(), h.undo_entries());
    assert_eq!(h2.redo_entries(), h.redo_entries());

    // Undo and redo keep working across the reopen and match the in-memory history.
    assert!(h2.undo(&mut g2) && h.undo(&mut g));
    assert_eq!(g2, g);
    assert!(h2.redo(&mut g2) && h.redo(&mut g));
    assert_eq!(g2, g);
    assert!(h2.redo(&mut g2) && h.redo(&mut g));
    assert_eq!(g2, g);
    assert!(!h2.can_redo());
}

#[test]
fn new_edit_after_undo_discards_persisted_redo() {
    let db = TempDb::new();
    let mut g = SceneGraph::new(NodeId(0));
    let mut h = History::new();
    let s = Store::open(&db.0).unwrap();
    s.init_document(&g).unwrap();
    edit(&s, &mut h, &mut g, create(1));
    edit(&s, &mut h, &mut g, create(2));
    undo(&s, &mut h, &mut g);
    edit(&s, &mut h, &mut g, create(3));
    s.flush().unwrap();
    let loaded = s.load_history().unwrap();
    assert_eq!(loaded.undo_entries(), h.undo_entries());
    assert!(loaded.redo_entries().is_empty());
    assert_eq!(s.load_graph().unwrap().unwrap(), g);
}

#[test]
fn undo_state_is_written_atomically_with_node_changes() {
    let db = TempDb::new();
    let errors: Arc<Mutex<Vec<SaveError>>> = Arc::default();
    let sink = errors.clone();
    let s = Store::open_with_handler(&db.0, move |e| sink.lock().unwrap().push(e.clone())).unwrap();
    let mut g = SceneGraph::new(NodeId(0));
    let mut h = History::new();
    s.init_document(&g).unwrap();
    edit(&s, &mut h, &mut g, create(1));
    s.flush().unwrap();

    // The undo write fails and rolls back: nodes and the undone flag both stay as before.
    // Two failures: the write triggered by the commit and the explicit flush below.
    s.inject_write_failures(2);
    undo(&s, &mut h, &mut g);
    assert!(s.flush().is_err());
    assert_eq!(s.pending(), 1);
    assert!(!errors.lock().unwrap().is_empty());
    let loaded = s.load_history().unwrap();
    assert_eq!(loaded.undo_entries().len(), 1);
    assert!(loaded.redo_entries().is_empty());
    assert!(s.load_graph().unwrap().unwrap().contains(NodeId(1)));

    // Retry succeeds and applies both together.
    s.flush().unwrap();
    assert_eq!(s.pending(), 0);
    let loaded = s.load_history().unwrap();
    assert!(loaded.undo_entries().is_empty());
    assert_eq!(loaded.redo_entries().len(), 1);
    assert_eq!(s.load_graph().unwrap().unwrap(), g);
}

#[test]
fn fault_injection_keeps_edits_queued_in_order_and_loses_nothing() {
    let db = TempDb::new();
    let errors: Arc<Mutex<Vec<SaveError>>> = Arc::default();
    let sink = errors.clone();
    let mut g = SceneGraph::new(NodeId(0));
    let mut h = History::new();
    {
        let s = Store::open_with_handler(&db.0, move |e| sink.lock().unwrap().push(e.clone())).unwrap();
        s.init_document(&g).unwrap();
        s.inject_write_failures(3);
        for i in 1..=3 {
            edit(&s, &mut h, &mut g, create(i));
        }
        // The failure is reported once, identifying the failed save.
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while s.pending() > 0 && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(s.pending(), 0, "queue should drain once injected failures are exhausted");
        let errs = errors.lock().unwrap();
        assert!(!errs.is_empty());
        assert!(errs[0].seq.is_some());
        assert!(errs[0].to_string().contains("failed to save"));
    }
    let s = Store::open(&db.0).unwrap();
    assert_eq!(s.load_graph().unwrap().unwrap(), g);
    assert_eq!(s.load_history().unwrap().undo_entries(), h.undo_entries());
}

#[test]
fn newer_schema_is_refused_and_file_left_untouched() {
    let db = TempDb::new();
    drop(Store::open(&db.0).unwrap());
    {
        let conn = Connection::open(&db.0).unwrap();
        conn.execute("UPDATE meta SET value = ?1 WHERE key = 'schema_version'", [(SCHEMA_VERSION + 1).to_string()])
            .unwrap();
    }
    match Store::open(&db.0) {
        Err(e @ StoreError::NewerSchema { .. }) => {
            let StoreError::NewerSchema { found, supported } = &e else { unreachable!() };
            assert_eq!((*found, *supported), (SCHEMA_VERSION + 1, SCHEMA_VERSION));
            assert!(e.to_string().contains("newer"));
        }
        other => panic!("expected NewerSchema, got {:?}", other.map(|_| ())),
    }
    let conn = Connection::open(&db.0).unwrap();
    let v: String = conn.query_row("SELECT value FROM meta WHERE key = 'schema_version'", [], |r| r.get(0)).unwrap();
    assert_eq!(v, (SCHEMA_VERSION + 1).to_string());
}

// ---------------------------------------------------------------------------------------------
// Crash recovery: this test binary re-runs itself as a child that commits edits and is killed.
// ---------------------------------------------------------------------------------------------

const CHILD_ENV: &str = "STRATUM_CRASH_CHILD_DB";
const DURABLE_EDITS: u128 = 5;

/// Child half of the crash test. A no-op unless spawned by `crash_recovery_after_process_kill`.
#[test]
fn crash_child() {
    let Ok(path) = std::env::var(CHILD_ENV) else { return };
    let s = Store::open(&path).unwrap();
    let mut g = SceneGraph::new(NodeId(0));
    let mut h = History::new();
    s.init_document(&g).unwrap();
    for i in 1..=DURABLE_EDITS {
        edit(&s, &mut h, &mut g, create(i));
    }
    s.flush().unwrap();
    println!("COMMITTED {DURABLE_EDITS}");
    // Keep writing until the parent kills this process mid-stream.
    loop {
        edit(&s, &mut h, &mut g, Op::Move { id: NodeId(1), dx: 1.0, dy: 0.0 });
        std::thread::sleep(Duration::from_micros(200));
    }
}

#[test]
fn crash_recovery_after_process_kill() {
    let db = TempDb::new();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["crash_child", "--exact", "--nocapture", "--test-threads=1"])
        .env(CHILD_ENV, &db.0)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut committed = false;
    for line in lines.by_ref() {
        if line.unwrap().contains("COMMITTED ") {
            committed = true;
            break;
        }
    }
    assert!(committed, "child exited before committing");
    std::thread::sleep(Duration::from_millis(20));
    child.kill().unwrap();
    child.wait().unwrap();

    // Reopen: no corruption, and everything up to the last committed transaction is present.
    {
        let conn = Connection::open(&db.0).unwrap();
        let check: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(check, "ok");
    }
    let s = Store::open(&db.0).unwrap();
    let graph = s.load_graph().unwrap().unwrap();
    let history = s.load_history().unwrap();
    assert!(history.undo_entries().len() as u128 >= DURABLE_EDITS);
    // The graph equals the replay of the committed history: edit and history row are atomic.
    let mut replay = SceneGraph::new(NodeId(0));
    for e in history.undo_entries() {
        replay.apply(e.forward.clone()).unwrap();
    }
    assert_eq!(graph, replay);
    for i in 1..=DURABLE_EDITS {
        assert!(graph.contains(NodeId(i)));
    }
}
