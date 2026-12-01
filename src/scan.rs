//! Parallel directory scanner.

use std::fs;
use std::os::windows::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, UNIX_EPOCH};

use rayon::prelude::*;

use crate::drives;
use crate::theme::{Category, categorize};
use crate::tree::{Kind, Node, NodeId, Tree};

const ATTR_DIRECTORY: u32 = 0x10;
const ATTR_REPARSE_POINT: u32 = 0x400;

/// Live counters, shared between the scanner and the UI.
#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub dirs: AtomicU64,
    pub bytes: AtomicU64,
    pub errors: AtomicU64,
    pub cancel: AtomicBool,
    pub current: Mutex<String>,
}

pub struct ScanResult {
    pub tree: Tree,
    pub elapsed: Duration,
}

/// Temporary owned tree built in parallel, flattened into the arena afterwards.
struct TNode {
    name: Box<str>,
    size: u64,
    files: u64,
    dirs: u64,
    modified: u64,
    is_dir: bool,
    children: Vec<TNode>,
}

/// `C:` -> `C:\` so we scan the drive root, not the current dir on that drive.
pub fn normalize(path: PathBuf) -> PathBuf {
    let s = path.to_string_lossy();
    if s.len() == 2 && s.ends_with(':') {
        PathBuf::from(format!("{s}\\"))
    } else {
        path
    }
}

/// Start scanning on a background thread. Sends `None` if cancelled.
pub fn spawn(root: PathBuf, progress: Arc<Progress>) -> mpsc::Receiver<Option<ScanResult>> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("scanner".into())
        .stack_size(64 << 20)
        .spawn(move || {
            let start = Instant::now();
            let tree = scan(&root, &progress);
            let _ = tx.send(tree.map(|tree| ScanResult { tree, elapsed: start.elapsed() }));
        })
        .expect("failed to spawn scanner thread");
    rx
}

pub fn scan(root: &Path, p: &Progress) -> Option<Tree> {
    let children = scan_dir(root, p);
    if p.cancel.load(Relaxed) {
        return None;
    }
    let root_t = TNode {
        name: root.to_string_lossy().into(),
        size: children.iter().map(|c| c.size).sum(),
        files: children.iter().map(|c| c.files).sum(),
        dirs: children.iter().map(|c| c.dirs + c.is_dir as u64).sum(),
        modified: 0,
        is_dir: true,
        children,
    };
    let mut nodes = Vec::with_capacity((root_t.files + root_t.dirs + 2) as usize);
    let root_id = flatten(&mut nodes, root_t, None);

    // Whole drive scanned? Add a free-space pseudo node.
    let mut free = None;
    if root.parent().is_none() {
        if let Some((_, free_bytes)) = drives::space(&root.to_string_lossy()) {
            free = Some(nodes.len() as NodeId);
            nodes.push(Node {
                name: "Free space".into(),
                size: free_bytes,
                files: 0,
                dirs: 0,
                modified: 0,
                parent: Some(root_id),
                children: Vec::new(),
                kind: Kind::Free,
                category: Category::Other,
            });
        }
    }

    Some(Tree {
        nodes,
        root: root_id,
        root_path: root.to_path_buf(),
        free,
        errors: p.errors.load(Relaxed),
    })
}

fn scan_dir(path: &Path, p: &Progress) -> Vec<TNode> {
    if p.cancel.load(Relaxed) {
        return Vec::new();
    }
    let rd = match fs::read_dir(path) {
        Ok(rd) => rd,
        Err(_) => {
            p.errors.fetch_add(1, Relaxed);
            return Vec::new();
        }
    };

    let mut nodes = Vec::new();
    let mut subdirs = Vec::new();
    let (mut bytes, mut files) = (0u64, 0u64);
    for entry in rd.flatten() {
        // On Windows this comes straight from the directory listing, no extra syscall.
        let Ok(md) = entry.metadata() else { continue };
        let attrs = md.file_attributes();
        let name: Box<str> = entry.file_name().to_string_lossy().into();
        let modified = md
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs());
        if attrs & ATTR_DIRECTORY != 0 {
            // Junctions / directory symlinks point elsewhere: don't count twice.
            if attrs & ATTR_REPARSE_POINT == 0 {
                subdirs.push((entry.path(), name, modified));
            }
        } else {
            let size = md.len();
            bytes += size;
            files += 1;
            nodes.push(TNode { name, size, files: 1, dirs: 0, modified, is_dir: false, children: Vec::new() });
        }
    }
    p.files.fetch_add(files, Relaxed);
    p.bytes.fetch_add(bytes, Relaxed);
    if p.dirs.fetch_add(1, Relaxed) % 128 == 0 {
        if let Ok(mut cur) = p.current.try_lock() {
            *cur = path.display().to_string();
        }
    }

    let dirs: Vec<TNode> = subdirs
        .into_par_iter()
        .map(|(sub, name, modified)| {
            let children = scan_dir(&sub, p);
            TNode {
                name,
                size: children.iter().map(|c| c.size).sum(),
                files: children.iter().map(|c| c.files).sum(),
                dirs: children.iter().map(|c| c.dirs + c.is_dir as u64).sum(),
                modified,
                is_dir: true,
                children,
            }
        })
        .collect();
    nodes.extend(dirs);
    nodes
}

fn flatten(nodes: &mut Vec<Node>, t: TNode, parent: Option<NodeId>) -> NodeId {
    let id = nodes.len() as NodeId;
    let category = if t.is_dir { Category::Other } else { categorize(&t.name) };
    nodes.push(Node {
        name: t.name,
        size: t.size,
        files: t.files,
        dirs: t.dirs,
        modified: t.modified,
        parent,
        children: Vec::new(),
        kind: if t.is_dir { Kind::Dir } else { Kind::File },
        category,
    });
    let mut kids = t.children;
    kids.sort_unstable_by(|a, b| b.size.cmp(&a.size));
    let ids: Vec<NodeId> = kids.into_iter().map(|k| flatten(nodes, k, Some(id))).collect();
    nodes[id as usize].children = ids;
    id
}
