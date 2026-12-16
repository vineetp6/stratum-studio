//! Integration tests for offline operation (requirements 1.3, 14.5) and for exporting into a
//! Git repository (requirements 12.10, 14.5).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use stratum_core::document::{new_document_dir_name, Session};
use stratum_core::scene::{NodeData, NodeId, NodeKind, Op, PropPatch};

struct Temp(PathBuf);

impl Temp {
    fn new(tag: &str) -> Self {
        let p = std::env::temp_dir().join(format!("stratum-it-{tag}-{}-{}", std::process::id(), new_document_dir_name()));
        fs::create_dir_all(&p).unwrap();
        Temp(p)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn rect(id: u128, x: f64) -> NodeData {
    let mut n = NodeData::new(NodeId(id), NodeKind::Rectangle, x, 2.0, 30.0, 20.0);
    n.name = format!("Rect {id}");
    n
}

fn png(w: u32, h: u32) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    v.extend_from_slice(&w.to_be_bytes());
    v.extend_from_slice(&h.to_be_bytes());
    v.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
    v
}

fn create_op(id: u128, x: f64) -> Op {
    Op::Create { node: rect(id, x), parent: NodeId(0), index: 0 }
}

fn rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            rs_files(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Requirement 1.3 / 14.5: the core crate has no network dependency and no socket use.
#[test]
fn core_crate_has_no_network_code_or_dependencies() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let manifest = fs::read_to_string(root.join("Cargo.toml")).unwrap();
    let deps = manifest.split("[dependencies]").nth(1).unwrap_or("");
    for krate in [
        "reqwest", "hyper", "ureq", "curl", "isahc", "surf", "attohttpc", "tokio", "async-std", "mio", "socket2",
        "tungstenite", "websocket", "openssl", "native-tls", "rustls", "tonic", "h2",
    ] {
        assert!(
            !deps.lines().any(|l| l.trim_start().starts_with(&format!("{krate} ")) || l.trim_start().starts_with(&format!("{krate}="))),
            "network crate `{krate}` in stratum-core dependencies"
        );
    }
    let mut files = Vec::new();
    rs_files(&root.join("src"), &mut files);
    assert!(!files.is_empty());
    for f in files {
        let text = fs::read_to_string(&f).unwrap();
        for needle in ["std::net", "TcpStream", "TcpListener", "UdpSocket", "ToSocketAddrs"] {
            assert!(!text.contains(needle), "{} uses `{needle}`", f.display());
        }
    }
}

/// Requirement 1.3 / 14.5: the whole lifecycle works with every proxy variable pointing at
/// an unreachable address, and only touches the local file system.
#[test]
fn lifecycle_works_offline() {
    for k in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"] {
        std::env::set_var(k, "http://127.0.0.1:9");
    }
    let tmp = Temp::new("offline");
    let doc = tmp.0.join("doc");
    let mut s = Session::create(&doc, |e| panic!("save error: {e:?}")).unwrap();

    s.apply(create_op(1, 0.0)).unwrap();
    s.apply(create_op(2, 50.0)).unwrap();
    s.apply(Op::SetProps { id: NodeId(1), props: PropPatch { x: Some(7.0), ..Default::default() } }).unwrap();
    let img = tmp.0.join("pic.png");
    fs::write(&img, png(8, 4)).unwrap();
    let img_id = s.import_image(&img).unwrap();

    // Undo/redo, persisted.
    assert!(s.history.undo(&mut s.graph));
    let entry = s.history.redo_entries().last().unwrap().clone();
    s.store().commit_undo(&s.graph, &entry);
    assert!(!s.graph.contains(img_id));
    assert!(s.history.redo(&mut s.graph));
    assert!(s.graph.contains(img_id));
    let redo_entry = s.history.undo_entries().last().unwrap().clone();
    s.store().commit_redo(&s.graph, &redo_entry);

    // Save, then open.
    s.flush().unwrap();
    let before = s.graph.clone();
    drop(s);
    let s = Session::open(&doc, |e| panic!("save error: {e:?}")).unwrap();
    assert_eq!(s.graph, before);

    // Export, then import.
    let out_dir = tmp.0.join("out");
    let file = out_dir.join("design.stratum.json");
    let report = s.export_stratum(&file).unwrap();
    assert_eq!(report.blobs_written, 1);
    assert!(report.missing_blobs.is_empty());
    let imported = Session::import_stratum(&file, tmp.0.join("imported"), |e| panic!("save error: {e:?}")).unwrap();
    assert_eq!(imported.graph, s.graph);
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=Test", "-c", "user.email=test@example.com", "-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
        .args(args)
        .output()
        .ok()?;
    assert!(out.status.success(), "git {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn git_available() -> bool {
    Command::new("git").arg("--version").output().map(|o| o.status.success()).unwrap_or(false)
}

fn snapshot(dir: &Path, base: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            snapshot(&p, base, out);
        } else {
            out.insert(p.strip_prefix(base).unwrap().to_path_buf(), fs::read(&p).unwrap());
        }
    }
}

/// Requirements 12.10, 14.5: a single property edit changes one line in the Git diff and
/// exporting never touches `.git`.
#[test]
fn export_into_git_repo_gives_minimal_diff_and_leaves_git_untouched() {
    if !git_available() {
        eprintln!("skipping: git is not available");
        return;
    }
    let tmp = Temp::new("git");
    let repo = tmp.0.join("repo");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]).unwrap();

    let mut s = Session::create(tmp.0.join("doc"), |e| panic!("save error: {e:?}")).unwrap();
    for i in 1..=3u128 {
        s.apply(create_op(i, i as f64 * 10.0)).unwrap();
    }
    let file = repo.join("design.stratum.json");
    s.export_stratum(&file).unwrap();
    git(&repo, &["add", "design.stratum.json"]).unwrap();
    git(&repo, &["commit", "-q", "-m", "initial"]).unwrap();
    let committed = fs::read_to_string(&file).unwrap();

    let git_dir = repo.join(".git");
    let mut before = BTreeMap::new();
    snapshot(&git_dir, &git_dir, &mut before);

    s.apply(Op::SetProps { id: NodeId(2), props: PropPatch { x: Some(123.5), ..Default::default() } }).unwrap();
    s.export_stratum(&file).unwrap();

    let mut after = BTreeMap::new();
    snapshot(&git_dir, &git_dir, &mut after);
    assert!(before == after, ".git contents changed during export");

    let updated = fs::read_to_string(&file).unwrap();
    assert_ne!(committed, updated);
    let changed_old: Vec<&str> = committed.lines().filter(|l| !updated.lines().any(|u| u == *l)).collect();
    let changed_new: Vec<&str> = updated.lines().filter(|l| !committed.lines().any(|c| c == *l)).collect();
    assert_eq!(changed_old.len(), 1, "removed lines: {changed_old:?}");
    assert_eq!(changed_new.len(), 1, "added lines: {changed_new:?}");
    assert!(changed_new[0].contains("123.5"), "added line: {}", changed_new[0]);

    let diff = git(&repo, &["diff", "-U0", "--", "design.stratum.json"]).unwrap();
    let removed = diff.lines().filter(|l| l.starts_with('-') && !l.starts_with("---")).count();
    let added = diff.lines().filter(|l| l.starts_with('+') && !l.starts_with("+++")).count();
    assert_eq!((removed, added), (1, 1), "diff was:\n{diff}");
    assert!(diff.contains("123.5"));
}
