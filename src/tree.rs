//! Arena-allocated file tree produced by a scan.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::path::PathBuf;

use crate::theme::Category;

pub type NodeId = u32;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    File,
    Dir,
    /// Pseudo node representing unused space on the volume.
    Free,
}

pub struct Node {
    pub name: Box<str>,
    pub size: u64,
    /// Number of files in this subtree (1 for a file).
    pub files: u64,
    /// Number of folders below this one (not counting itself).
    pub dirs: u64,
    /// Last modification, unix seconds (0 = unknown).
    pub modified: u64,
    pub parent: Option<NodeId>,
    /// Sorted by size, largest first.
    pub children: Vec<NodeId>,
    pub kind: Kind,
    pub category: Category,
}

pub struct Tree {
    pub nodes: Vec<Node>,
    pub root: NodeId,
    pub root_path: PathBuf,
    /// Free-space pseudo node (only when a whole drive was scanned).
    pub free: Option<NodeId>,
    /// Folders that could not be read.
    pub errors: u64,
}

impl Tree {
    #[inline]
    pub fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id as usize]
    }

    pub fn path(&self, id: NodeId) -> PathBuf {
        let mut names = Vec::new();
        let mut cur = id;
        while let Some(p) = self.node(cur).parent {
            names.push(&*self.node(cur).name);
            cur = p;
        }
        let mut path = self.root_path.clone();
        for n in names.iter().rev() {
            path.push(n);
        }
        path
    }

    /// Root first, `id` last.
    pub fn chain(&self, id: NodeId) -> Vec<NodeId> {
        let mut v = vec![id];
        let mut cur = id;
        while let Some(p) = self.node(cur).parent {
            v.push(p);
            cur = p;
        }
        v.reverse();
        v
    }

    /// True if `id` equals `ancestor` or lies below it.
    pub fn is_within(&self, id: NodeId, ancestor: NodeId) -> bool {
        let mut cur = Some(id);
        while let Some(c) = cur {
            if c == ancestor {
                return true;
            }
            cur = self.node(c).parent;
        }
        false
    }

    /// Path of `id` relative to `base` (for display), e.g. `Windows\Installer`.
    pub fn relative(&self, id: NodeId, base: NodeId) -> String {
        let chain = self.chain(id);
        let start = chain.iter().position(|&c| c == base).map(|i| i + 1).unwrap_or(1);
        chain[start.min(chain.len())..]
            .iter()
            .map(|&c| &*self.node(c).name)
            .collect::<Vec<_>>()
            .join("\\")
    }

    /// The `n` largest files below `under`, largest first.
    pub fn largest_files(&self, under: NodeId, n: usize) -> Vec<NodeId> {
        let mut heap: BinaryHeap<Reverse<(u64, NodeId)>> = BinaryHeap::with_capacity(n + 1);
        let mut stack = vec![under];
        while let Some(id) = stack.pop() {
            let node = self.node(id);
            let min = if heap.len() >= n { heap.peek().map(|r| r.0.0) } else { None };
            match node.kind {
                Kind::File => match min {
                    None => heap.push(Reverse((node.size, id))),
                    Some(m) if node.size > m => {
                        heap.pop();
                        heap.push(Reverse((node.size, id)));
                    }
                    _ => {}
                },
                Kind::Dir => {
                    // A folder smaller than the current minimum can't contain a candidate.
                    if min.is_none_or(|m| node.size > m) {
                        stack.extend(&node.children);
                    }
                }
                Kind::Free => {}
            }
        }
        let mut v: Vec<(u64, NodeId)> = heap.into_iter().map(|Reverse(x)| x).collect();
        v.sort_unstable_by(|a, b| b.cmp(a));
        v.into_iter().map(|(_, id)| id).collect()
    }

    /// Detach a node (after it was deleted on disk) and fix up ancestor totals.
    pub fn remove(&mut self, id: NodeId) {
        let node = self.node(id);
        let Some(parent) = node.parent else { return };
        if node.kind == Kind::Free {
            return;
        }
        let (size, files) = (node.size, node.files);
        let dirs = if node.kind == Kind::Dir { node.dirs + 1 } else { 0 };

        self.nodes[parent as usize].children.retain(|&c| c != id);
        let mut cur = Some(parent);
        while let Some(a) = cur {
            let n = &mut self.nodes[a as usize];
            n.size = n.size.saturating_sub(size);
            n.files = n.files.saturating_sub(files);
            n.dirs = n.dirs.saturating_sub(dirs);
            cur = n.parent;
        }
        // Sizes changed, so sibling order may have too.
        let mut cur = Some(parent);
        while let Some(a) = cur {
            let mut ch = std::mem::take(&mut self.nodes[a as usize].children);
            ch.sort_by_key(|&c| Reverse(self.nodes[c as usize].size));
            self.nodes[a as usize].children = ch;
            cur = self.nodes[a as usize].parent;
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn node(name: &str, size: u64, kind: Kind, parent: Option<NodeId>) -> Node {
        Node {
            name: name.into(),
            size,
            files: if kind == Kind::File { 1 } else { 0 },
            dirs: 0,
            modified: 0,
            parent,
            children: vec![],
            kind,
            category: Category::Other,
        }
    }

    /// root(60) -> a(50) -> [x(30), y(20)], z(10)
    pub fn sample() -> Tree {
        let mut nodes = vec![
            node("C:\\", 60, Kind::Dir, None),
            node("a", 50, Kind::Dir, Some(0)),
            node("x", 30, Kind::File, Some(1)),
            node("y", 20, Kind::File, Some(1)),
            node("z", 10, Kind::File, Some(0)),
        ];
        nodes[0].children = vec![1, 4];
        nodes[1].children = vec![2, 3];
        nodes[0].files = 3;
        nodes[0].dirs = 1;
        nodes[1].files = 2;
        Tree { nodes, root: 0, root_path: PathBuf::from("C:\\"), free: None, errors: 0 }
    }

    #[test]
    fn paths_and_largest() {
        let t = sample();
        assert_eq!(t.path(2), PathBuf::from("C:\\a\\x"));
        assert_eq!(t.relative(2, 0), "a\\x");
        assert_eq!(t.largest_files(0, 2), vec![2, 3]);
        assert!(t.is_within(3, 1));
        assert!(!t.is_within(4, 1));
    }

    #[test]
    fn remove_updates_totals_and_order() {
        let mut t = sample();
        t.remove(2); // a drops to 20 -> z(10) still smaller
        assert_eq!(t.node(0).size, 30);
        assert_eq!(t.node(1).size, 20);
        assert_eq!(t.node(0).files, 2);
        t.remove(3); // a drops to 0 -> z first
        assert_eq!(t.node(0).children, vec![4, 1]);
    }
}
