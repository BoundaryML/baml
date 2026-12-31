//! Which names an archive may contain.

use std::{
    collections::HashMap,
    ffi::OsString,
    path::{Component, Path, PathBuf},
};

/// How much memory an archive's names may take up, counted roughly. Far above
/// any real archive, and low enough to fail with an error in 32-bit wasm.
const MAX_NAMES_BYTES: usize = 256 * 1024 * 1024;

/// `path` without `.` components. Rejects anything that could name a place
/// outside the folder it is extracted into, on any platform.
pub(crate) fn archive_path(path: &Path) -> Result<PathBuf, String> {
    let is_unsafe = || format!("Unsafe archive path: {}", path.display());
    let mut result = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => {
                let bytes = part.as_encoded_bytes();
                // On Windows, `\` separates and joining `C:` starts over.
                if bytes.contains(&b'\\') || bytes.get(1) == Some(&b':') {
                    return Err(is_unsafe());
                }
                result.push(part);
            }
            Component::CurDir => {}
            _ => return Err(is_unsafe()),
        }
    }
    Ok(result)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum NodeKind {
    ImplicitDir,
    ExplicitDir,
    File,
}

struct Node {
    parent: usize,
    name: OsString,
    kind: NodeKind,
    children: HashMap<OsString, usize>,
}

/// The tree of names seen so far. Holding each component once, at its place in
/// the tree, keeps memory linear for archives with deeply nested paths.
pub(crate) struct ArchivePaths {
    /// The root is its own parent.
    nodes: Vec<Node>,
    bytes: usize,
}

pub(crate) const ROOT: usize = 0;

impl ArchivePaths {
    pub(crate) fn new() -> Self {
        let mut paths = Self {
            nodes: Vec::new(),
            bytes: 0,
        };
        paths.push(ROOT, OsString::new(), NodeKind::ImplicitDir);
        paths
    }

    fn push(&mut self, parent: usize, name: OsString, kind: NodeKind) -> usize {
        self.nodes.push(Node {
            parent,
            name,
            kind,
            children: HashMap::new(),
        });
        self.nodes.len() - 1
    }

    /// Adds a member and returns its normalized path and its place in the
    /// tree. Rejects duplicate names and file/directory conflicts, including
    /// implicit parents.
    pub(crate) fn add(&mut self, path: &Path, is_dir: bool) -> Result<(PathBuf, usize), String> {
        let conflict = || format!("Conflicting archive path: {}", path.display());
        let normalized = archive_path(path)?;
        let added_kind = if is_dir {
            NodeKind::ExplicitDir
        } else {
            NodeKind::File
        };

        let mut node = ROOT;
        let mut parts = normalized.iter().peekable();
        while let Some(part) = parts.next() {
            if self.nodes[node].kind == NodeKind::File {
                return Err(conflict());
            }
            if let Some(&next) = self.nodes[node].children.get(part) {
                node = next;
                continue;
            }
            self.bytes += part.len() + 64;
            if self.bytes > MAX_NAMES_BYTES {
                return Err(format!(
                    "The names in the archive take up more than {MAX_NAMES_BYTES} bytes"
                ));
            }
            let is_last = parts.peek().is_none();
            let kind = if is_last {
                added_kind
            } else {
                NodeKind::ImplicitDir
            };
            let next = self.push(node, part.to_owned(), kind);
            self.nodes[node].children.insert(part.to_owned(), next);
            node = next;
            if is_last {
                return Ok((normalized, node));
            }
        }

        // The name was there already, or it is the root.
        match self.nodes[node].kind {
            NodeKind::ExplicitDir | NodeKind::File => {
                Err(format!("Duplicate archive path: {}", path.display()))
            }
            NodeKind::ImplicitDir if is_dir => {
                self.nodes[node].kind = NodeKind::ExplicitDir;
                Ok((normalized, node))
            }
            NodeKind::ImplicitDir => Err(conflict()),
        }
    }

    pub(crate) fn parent(&self, node: usize) -> usize {
        self.nodes[node].parent
    }

    /// The path of `node` below `base`.
    pub(crate) fn path_in(&self, base: &Path, mut node: usize) -> PathBuf {
        let mut names = Vec::new();
        while node != ROOT {
            names.push(&self.nodes[node].name);
            node = self.nodes[node].parent;
        }
        let mut path = base.to_path_buf();
        path.extend(names.into_iter().rev());
        path
    }
}
