//! In-memory virtual file system.
//!
//! The VFS is the file system of the wasm build: `std_fs` and `std_glob` use it
//! instead of the operating system, and the host reads and writes it through
//! the `baml_wasm_vfs_*` exports (see [`host_api`]). On native targets the same
//! code is compiled and tested, but the `std_*` natives use the operating
//! system.
//!
//! Paths are slash-separated. Absolute paths start at the root `/`; relative
//! paths resolve against the working directory ([`Vfs::cwd`], `/` by default).
//! `.` and `..` are resolved component by component, and `..` requires the
//! path before it to be an existing directory, as POSIX path resolution does.
//! A trailing slash, `/.`, or `/..` requires the path to name a directory.
//! There are no symbolic or hard links. The working directory is tracked by
//! identity, as on POSIX: renaming one of its ancestors moves it, and once it
//! is removed relative paths fail with `NotFound`.
//!
//! Operations mirror `std::fs` and return [`std::io::Error`]s whose
//! [`ErrorKind`] is what `std::fs` returns on Linux for the same situation, with
//! the corresponding `strerror` text as the message.
//!
//! Modification times come from [`crate::host::wall_time_ns`]. Program writes
//! are recorded in a change log ([`Vfs::drain_changes`]) so a host can mirror
//! them; changes made through [`host_api`] are not recorded.

use std::{
    collections::BTreeMap,
    io::{self, ErrorKind, SeekFrom},
    sync::{LazyLock, Mutex, MutexGuard, PoisonError},
    task::Waker,
};

/// Inode number. Never reused within one [`Vfs`].
type Ino = u64;

const ROOT: Ino = 1;

/// Directory used by [`Vfs::make_temp_dir`]. It exists in a new VFS and after
/// [`Vfs::clear`].
pub const TEMP_DIR: &str = "/tmp";

/// Mode of a newly created file.
pub const DEFAULT_FILE_MODE: u32 = 0o644;
/// Mode of a newly created directory.
pub const DEFAULT_DIR_MODE: u32 = 0o755;

/// Change-log capacity. Further changes are dropped and one
/// [`ChangeKind::Overflow`] entry is recorded until the log is drained.
pub const MAX_CHANGES: usize = 65_536;

/// Whether a path names a file or a directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileType {
    File,
    Dir,
}

/// Result of [`Vfs::metadata`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub file_type: FileType,
    /// File length in bytes; 0 for directories.
    pub len: u64,
    /// Permission bits as set by [`Vfs::set_mode`].
    pub mode: u32,
    /// Last modification, in nanoseconds since the Unix epoch.
    pub modified_ns: i64,
}

impl Metadata {
    pub fn is_file(&self) -> bool {
        self.file_type == FileType::File
    }

    pub fn is_dir(&self) -> bool {
        self.file_type == FileType::Dir
    }
}

/// One entry of [`Vfs::read_dir`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub file_type: FileType,
}

/// Kind of a change-log entry. The numeric values are the host encoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ChangeKind {
    /// A file was created or its contents changed.
    Write = 1,
    /// A file or directory (with everything under it) was removed.
    Remove = 2,
    /// A directory was created.
    Mkdir = 3,
    /// `path` was renamed to `to`.
    Rename = 4,
    /// Changes were dropped because the log was full; the host should rescan.
    Overflow = 5,
}

/// One change-log entry. Paths are absolute and normalised.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Change {
    pub kind: ChangeKind,
    pub path: String,
    /// Destination of a rename.
    pub to: Option<String>,
}

/// Open flags, with the meaning of `std::fs::OpenOptions`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct OpenOptions {
    pub read: bool,
    pub write: bool,
    pub append: bool,
    pub truncate: bool,
    pub create: bool,
    pub create_new: bool,
}

impl OpenOptions {
    pub const fn new() -> Self {
        Self {
            read: false,
            write: false,
            append: false,
            truncate: false,
            create: false,
            create_new: false,
        }
    }

    #[must_use]
    pub const fn read(mut self, v: bool) -> Self {
        self.read = v;
        self
    }

    #[must_use]
    pub const fn write(mut self, v: bool) -> Self {
        self.write = v;
        self
    }

    #[must_use]
    pub const fn append(mut self, v: bool) -> Self {
        self.append = v;
        self
    }

    #[must_use]
    pub const fn truncate(mut self, v: bool) -> Self {
        self.truncate = v;
        self
    }

    #[must_use]
    pub const fn create(mut self, v: bool) -> Self {
        self.create = v;
        self
    }

    #[must_use]
    pub const fn create_new(mut self, v: bool) -> Self {
        self.create_new = v;
        self
    }

    /// The same checks `std::fs::OpenOptions::open` makes (`EINVAL`).
    fn validate(self) -> io::Result<()> {
        let writes = self.write || self.append;
        if !self.read && !writes {
            return Err(invalid_input());
        }
        if !writes && (self.truncate || self.create || self.create_new) {
            return Err(invalid_input());
        }
        if self.append && self.truncate && !self.create_new {
            return Err(invalid_input());
        }
        Ok(())
    }
}

/// An open file handle in a [`Vfs`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct FileId(u64);

/// A held advisory lock in a [`Vfs`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LockId(u64);

enum Node {
    File(Vec<u8>),
    Dir(BTreeMap<String, Ino>),
}

struct Inode {
    node: Node,
    mode: u32,
    mtime_ns: i64,
    /// Directory entries naming this inode (0 or 1; there are no hard links).
    links: u32,
    /// Open handles on this inode.
    opens: u32,
}

struct OpenFile {
    ino: Ino,
    pos: u64,
    read: bool,
    write: bool,
    append: bool,
    /// Path the file was opened with, for the change log.
    path: String,
}

/// A path after resolving `.`, `..`, and the working directory.
struct Resolved {
    comps: Vec<String>,
    /// The path ended in `/`, `/.`, or `/..`, so it must name a directory.
    dir_hint: bool,
}

fn os_error(kind: ErrorKind) -> io::Error {
    let msg = match kind {
        ErrorKind::NotFound => "No such file or directory",
        ErrorKind::AlreadyExists => "File exists",
        ErrorKind::NotADirectory => "Not a directory",
        ErrorKind::IsADirectory => "Is a directory",
        ErrorKind::DirectoryNotEmpty => "Directory not empty",
        ErrorKind::InvalidInput => "Invalid argument",
        ErrorKind::ResourceBusy => "Device or resource busy",
        ErrorKind::WouldBlock => "Resource temporarily unavailable",
        ErrorKind::PermissionDenied => "Bad file descriptor",
        _ => "Input/output error",
    };
    io::Error::new(kind, msg)
}

fn invalid_input() -> io::Error {
    os_error(ErrorKind::InvalidInput)
}

/// Reading or writing a handle that was not opened for it (`EBADF`).
fn bad_descriptor() -> io::Error {
    os_error(ErrorKind::PermissionDenied)
}

fn path_string(comps: &[String]) -> String {
    if comps.is_empty() {
        return "/".to_owned();
    }
    let mut s = String::new();
    for c in comps {
        s.push('/');
        s.push_str(c);
    }
    s
}

fn usize_len(n: u64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

/// The in-memory file system. Most code uses the process-wide instance from
/// [`global`]; separate instances are for tests.
pub struct Vfs {
    inodes: BTreeMap<Ino, Inode>,
    next_ino: Ino,
    files: BTreeMap<FileId, OpenFile>,
    next_file: u64,
    locks: BTreeMap<Ino, LockId>,
    lock_owners: BTreeMap<LockId, Ino>,
    next_lock: u64,
    lock_waiters: Vec<Waker>,
    changes: Vec<Change>,
    overflowed: bool,
    /// While set, operations are not recorded in the change log.
    quiet: bool,
    /// Path of the working directory. Kept current when an ancestor is renamed.
    cwd: Vec<String>,
    /// Inode of the working directory. When `cwd` no longer names it, the
    /// working directory was removed.
    cwd_ino: Ino,
    clock: fn() -> i64,
    random: fn(&mut [u8]),
}

impl Default for Vfs {
    fn default() -> Self {
        Self::new()
    }
}

impl Vfs {
    /// A VFS holding only `/` and [`TEMP_DIR`], using the host clock and
    /// random source.
    pub fn new() -> Self {
        Self::with_sources(crate::host::wall_time_ns, crate::host::random_fill)
    }

    /// A VFS with an explicit clock (for modification times) and random
    /// source (for temporary directory names).
    pub fn with_sources(clock: fn() -> i64, random: fn(&mut [u8])) -> Self {
        let mut vfs = Self {
            inodes: BTreeMap::new(),
            next_ino: ROOT + 1,
            files: BTreeMap::new(),
            next_file: 1,
            locks: BTreeMap::new(),
            lock_owners: BTreeMap::new(),
            next_lock: 1,
            lock_waiters: Vec::new(),
            changes: Vec::new(),
            overflowed: false,
            quiet: false,
            cwd: Vec::new(),
            cwd_ino: ROOT,
            clock,
            random,
        };
        vfs.reset_tree();
        vfs
    }

    fn reset_tree(&mut self) {
        let now = (self.clock)();
        self.inodes.insert(
            ROOT,
            Inode {
                node: Node::Dir(BTreeMap::new()),
                mode: DEFAULT_DIR_MODE,
                mtime_ns: now,
                links: 1,
                opens: 0,
            },
        );
        let quiet = std::mem::replace(&mut self.quiet, true);
        let _ = self.create_dir(TEMP_DIR);
        self.quiet = quiet;
    }

    // ── Path resolution ──────────────────────────────────────────────────

    fn inode(&self, ino: Ino) -> &Inode {
        &self.inodes[&ino]
    }

    fn inode_mut(&mut self, ino: Ino) -> &mut Inode {
        self.inodes
            .get_mut(&ino)
            .unwrap_or_else(|| unreachable!("directory entry names a freed inode"))
    }

    fn dir_entries(&self, ino: Ino) -> Option<&BTreeMap<String, Ino>> {
        match &self.inode(ino).node {
            Node::Dir(entries) => Some(entries),
            Node::File(_) => None,
        }
    }

    fn dir_entries_mut(&mut self, ino: Ino) -> &mut BTreeMap<String, Ino> {
        match &mut self.inode_mut(ino).node {
            Node::Dir(entries) => entries,
            Node::File(_) => unreachable!("caller checked that the inode is a directory"),
        }
    }

    fn child(&self, dir: Ino, name: &str) -> Option<Ino> {
        self.dir_entries(dir).and_then(|e| e.get(name).copied())
    }

    fn is_dir(&self, ino: Ino) -> bool {
        matches!(self.inode(ino).node, Node::Dir(_))
    }

    fn lookup_comps(&self, comps: &[String]) -> io::Result<Ino> {
        let mut cur = ROOT;
        for comp in comps {
            let entries = self
                .dir_entries(cur)
                .ok_or_else(|| os_error(ErrorKind::NotADirectory))?;
            cur = *entries
                .get(comp)
                .ok_or_else(|| os_error(ErrorKind::NotFound))?;
        }
        Ok(cur)
    }

    fn normalize(&self, path: &str) -> io::Result<Resolved> {
        if path.is_empty() {
            return Err(os_error(ErrorKind::NotFound));
        }
        if path.contains('\0') {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "file name contained an unexpected NUL byte",
            ));
        }
        let mut comps = if path.starts_with('/') {
            Vec::new()
        } else {
            self.cwd_comps()?
        };
        let mut dir_hint = false;
        for part in path.split('/') {
            dir_hint = matches!(part, "" | "." | "..");
            match part {
                "" | "." => {}
                ".." => {
                    let ino = self.lookup_comps(&comps)?;
                    if !self.is_dir(ino) {
                        return Err(os_error(ErrorKind::NotADirectory));
                    }
                    comps.pop();
                }
                name => comps.push(name.to_owned()),
            }
        }
        Ok(Resolved { comps, dir_hint })
    }

    /// The working directory's components, or `NotFound` if it was removed.
    fn cwd_comps(&self) -> io::Result<Vec<String>> {
        match self.lookup_comps(&self.cwd) {
            Ok(ino) if ino == self.cwd_ino => Ok(self.cwd.clone()),
            _ => Err(os_error(ErrorKind::NotFound)),
        }
    }

    /// Resolves an existing path.
    fn resolve(&self, path: &str) -> io::Result<(Resolved, Ino)> {
        let res = self.normalize(path)?;
        let ino = self.lookup_comps(&res.comps)?;
        if res.dir_hint && !self.is_dir(ino) {
            return Err(os_error(ErrorKind::NotADirectory));
        }
        Ok((res, ino))
    }

    /// The directory that holds the last component of `res`. `res` must not
    /// be the root.
    fn parent_dir(&self, res: &Resolved) -> io::Result<Ino> {
        let parent_comps = &res.comps[..res.comps.len() - 1];
        let parent = self.lookup_comps(parent_comps)?;
        if !self.is_dir(parent) {
            return Err(os_error(ErrorKind::NotADirectory));
        }
        Ok(parent)
    }

    fn last_name(res: &Resolved) -> &str {
        res.comps.last().map_or("", String::as_str)
    }

    // ── Inode management ─────────────────────────────────────────────────

    fn alloc_inode(&mut self, node: Node, mode: u32) -> Ino {
        let ino = self.next_ino;
        self.next_ino += 1;
        let now = (self.clock)();
        self.inodes.insert(
            ino,
            Inode {
                node,
                mode,
                mtime_ns: now,
                links: 0,
                opens: 0,
            },
        );
        ino
    }

    fn touch(&mut self, ino: Ino) {
        let now = (self.clock)();
        self.inode_mut(ino).mtime_ns = now;
    }

    fn link(&mut self, dir: Ino, name: &str, ino: Ino) {
        self.dir_entries_mut(dir).insert(name.to_owned(), ino);
        self.inode_mut(ino).links += 1;
        self.touch(dir);
    }

    /// Removes the entry `name` from `dir` and releases the inode it named,
    /// recursively for directories.
    fn unlink(&mut self, dir: Ino, name: &str) {
        if let Some(ino) = self.dir_entries_mut(dir).remove(name) {
            self.touch(dir);
            self.release_tree(ino);
        }
    }

    fn release_tree(&mut self, ino: Ino) {
        // Iterative, so that a deep tree cannot overflow the call stack.
        let mut pending = vec![ino];
        while let Some(ino) = pending.pop() {
            if let Node::Dir(entries) = &mut self.inode_mut(ino).node {
                pending.extend(std::mem::take(entries).into_values());
            }
            let inode = self.inode_mut(ino);
            inode.links = inode.links.saturating_sub(1);
            self.maybe_free(ino);
        }
    }

    /// The current path of `ino`, given the path it was last known by, or
    /// `None` if no directory entry names it (it was removed or replaced).
    fn current_path(&self, ino: Ino, known: &str) -> Option<String> {
        if self.inode(ino).links == 0 {
            return None;
        }
        if self.resolve(known).is_ok_and(|(_, found)| found == ino) {
            return Some(known.to_owned());
        }
        // Renamed, or an ancestor was: search the tree.
        let mut pending = vec![(ROOT, String::new())];
        while let Some((dir, path)) = pending.pop() {
            let Some(entries) = self.dir_entries(dir) else {
                continue;
            };
            for (name, &child) in entries {
                let child_path = format!("{path}/{name}");
                if child == ino {
                    return Some(child_path);
                }
                pending.push((child, child_path));
            }
        }
        None
    }

    fn maybe_free(&mut self, ino: Ino) {
        let inode = self.inode(ino);
        if inode.links == 0 && inode.opens == 0 && ino != ROOT {
            self.inodes.remove(&ino);
        }
    }

    // ── Change log ───────────────────────────────────────────────────────

    /// Whether [`Self::log`] can record another entry. Callers that build
    /// paths only for the log check this first.
    fn logging(&self) -> bool {
        !self.quiet && !self.overflowed
    }

    fn log(&mut self, kind: ChangeKind, path: String, to: Option<String>) {
        if self.quiet {
            return;
        }
        if kind == ChangeKind::Write
            && let Some(last) = self.changes.last()
            && last.kind == ChangeKind::Write
            && last.path == path
        {
            return;
        }
        if self.changes.len() >= MAX_CHANGES {
            if !self.overflowed {
                self.overflowed = true;
                self.changes.push(Change {
                    kind: ChangeKind::Overflow,
                    path: String::new(),
                    to: None,
                });
            }
            return;
        }
        self.changes.push(Change { kind, path, to });
    }

    /// Returns and clears the change log.
    pub fn drain_changes(&mut self) -> Vec<Change> {
        self.overflowed = false;
        std::mem::take(&mut self.changes)
    }

    /// Runs `f` without recording changes. Used for host-initiated changes.
    pub fn quietly<R>(&mut self, f: impl FnOnce(&mut Self) -> R) -> R {
        let prev = std::mem::replace(&mut self.quiet, true);
        let out = f(self);
        self.quiet = prev;
        out
    }

    // ── Whole-tree operations ────────────────────────────────────────────

    /// Removes every file and directory, then recreates [`TEMP_DIR`], resets
    /// the working directory to `/`, and empties the change log. Open handles
    /// and locks stay valid and keep the contents they refer to.
    pub fn clear(&mut self) {
        let children = std::mem::take(self.dir_entries_mut(ROOT));
        for child in children.into_values() {
            self.release_tree(child);
        }
        self.cwd.clear();
        self.cwd_ino = ROOT;
        self.changes.clear();
        self.overflowed = false;
        let quiet = std::mem::replace(&mut self.quiet, true);
        let _ = self.create_dir(TEMP_DIR);
        self.quiet = quiet;
        self.touch(ROOT);
    }

    /// The working directory used for relative paths.
    pub fn cwd(&self) -> String {
        path_string(&self.cwd)
    }

    /// Sets the working directory. `path` must name an existing directory.
    pub fn set_cwd(&mut self, path: &str) -> io::Result<()> {
        let (res, ino) = self.resolve(path)?;
        if !self.is_dir(ino) {
            return Err(os_error(ErrorKind::NotADirectory));
        }
        self.cwd = res.comps;
        self.cwd_ino = ino;
        Ok(())
    }

    /// The absolute, normalised form of an existing path.
    pub fn canonicalize(&self, path: &str) -> io::Result<String> {
        let (res, _) = self.resolve(path)?;
        Ok(path_string(&res.comps))
    }

    /// The absolute, normalised form of `path`, which need not exist. Fails
    /// only for paths `normalize` rejects (empty, NUL, `..` through a missing
    /// directory).
    pub fn absolute(&self, path: &str) -> io::Result<String> {
        Ok(path_string(&self.normalize(path)?.comps))
    }

    // ── Queries ──────────────────────────────────────────────────────────

    pub fn metadata(&self, path: &str) -> io::Result<Metadata> {
        let (_, ino) = self.resolve(path)?;
        Ok(self.inode_metadata(ino))
    }

    fn inode_metadata(&self, ino: Ino) -> Metadata {
        let inode = self.inode(ino);
        let (file_type, len) = match &inode.node {
            Node::File(data) => (FileType::File, data.len() as u64),
            Node::Dir(_) => (FileType::Dir, 0),
        };
        Metadata {
            file_type,
            len,
            mode: inode.mode,
            modified_ns: inode.mtime_ns,
        }
    }

    /// `Ok(false)` if the path does not exist; other resolution errors (for
    /// example a file used as a directory) are returned, as `std::fs::exists`
    /// does.
    pub fn exists(&self, path: &str) -> io::Result<bool> {
        match self.metadata(path) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    pub fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        let (_, ino) = self.resolve(path)?;
        match &self.inode(ino).node {
            Node::File(data) => Ok(data.clone()),
            Node::Dir(_) => Err(os_error(ErrorKind::IsADirectory)),
        }
    }

    /// Directory entries sorted by name.
    pub fn read_dir(&self, path: &str) -> io::Result<Vec<DirEntry>> {
        let (_, ino) = self.resolve(path)?;
        let entries = self
            .dir_entries(ino)
            .ok_or_else(|| os_error(ErrorKind::NotADirectory))?;
        Ok(entries
            .iter()
            .map(|(name, &child)| DirEntry {
                name: name.clone(),
                file_type: if self.is_dir(child) {
                    FileType::Dir
                } else {
                    FileType::File
                },
            })
            .collect())
    }

    // ── Files ────────────────────────────────────────────────────────────

    /// Creates or truncates the file at `path` and writes `data`.
    pub fn write(&mut self, path: &str, data: &[u8]) -> io::Result<()> {
        let id = self.open(
            path,
            OpenOptions::new().write(true).create(true).truncate(true),
        )?;
        let res = self.file_write(id, data).map(|_| ());
        self.close(id);
        res
    }

    /// Replaces the file at `path` with `data` in one step, as writing a
    /// temporary file and renaming it over `path` does: handles open on the
    /// old file keep its old contents.
    pub fn write_atomic(&mut self, path: &str, data: &[u8]) -> io::Result<()> {
        let res = self.normalize(path)?;
        if res.comps.is_empty() {
            return Err(os_error(ErrorKind::IsADirectory));
        }
        let parent = self.parent_dir(&res)?;
        let name = Self::last_name(&res).to_owned();
        if let Some(existing) = self.child(parent, &name)
            && self.is_dir(existing)
        {
            return Err(os_error(ErrorKind::IsADirectory));
        }
        if res.dir_hint {
            return Err(os_error(ErrorKind::IsADirectory));
        }
        let ino = self.alloc_inode(Node::File(data.to_vec()), DEFAULT_FILE_MODE);
        self.unlink(parent, &name);
        self.link(parent, &name, ino);
        self.log(ChangeKind::Write, path_string(&res.comps), None);
        Ok(())
    }

    pub fn remove_file(&mut self, path: &str) -> io::Result<()> {
        let res = self.normalize(path)?;
        if res.comps.is_empty() {
            return Err(os_error(ErrorKind::IsADirectory));
        }
        let parent = self.parent_dir(&res)?;
        let name = Self::last_name(&res).to_owned();
        let ino = self
            .child(parent, &name)
            .ok_or_else(|| os_error(ErrorKind::NotFound))?;
        if self.is_dir(ino) {
            return Err(os_error(ErrorKind::IsADirectory));
        }
        if res.dir_hint {
            return Err(os_error(ErrorKind::NotADirectory));
        }
        self.unlink(parent, &name);
        self.log(ChangeKind::Remove, path_string(&res.comps), None);
        Ok(())
    }

    /// Sets the permission bits (masked to `0o7777`).
    pub fn set_mode(&mut self, path: &str, mode: u32) -> io::Result<()> {
        let (_, ino) = self.resolve(path)?;
        self.inode_mut(ino).mode = mode & 0o7777;
        Ok(())
    }

    // ── Directories ──────────────────────────────────────────────────────

    pub fn create_dir(&mut self, path: &str) -> io::Result<()> {
        self.create_dir_with_mode(path, DEFAULT_DIR_MODE)
    }

    fn create_dir_with_mode(&mut self, path: &str, mode: u32) -> io::Result<()> {
        let res = self.normalize(path)?;
        if res.comps.is_empty() {
            return Err(os_error(ErrorKind::AlreadyExists));
        }
        let parent = self.parent_dir(&res)?;
        let name = Self::last_name(&res).to_owned();
        if self.child(parent, &name).is_some() {
            return Err(os_error(ErrorKind::AlreadyExists));
        }
        let ino = self.alloc_inode(Node::Dir(BTreeMap::new()), mode);
        self.link(parent, &name, ino);
        self.log(ChangeKind::Mkdir, path_string(&res.comps), None);
        Ok(())
    }

    /// Creates `path` and any missing parents. An existing directory is not an
    /// error; an existing file is (`AlreadyExists` at the end of the path,
    /// `NotADirectory` before it). As `std::fs::create_dir_all` does, a `..`
    /// component steps out of a directory this call may just have created, so
    /// `a/b/../c` creates `a/b` and `a/c`.
    pub fn create_dir_all(&mut self, path: &str) -> io::Result<()> {
        // Rejects an empty path or a NUL byte; resolution happens below.
        if path.is_empty() || path.contains('\0') {
            return self.normalize(path).map(drop);
        }
        let mut comps = if path.starts_with('/') {
            Vec::new()
        } else {
            self.cwd_comps()?
        };
        // The directories enclosing `cur`, for `..`.
        let mut parents = Vec::with_capacity(comps.len());
        let mut cur = ROOT;
        for comp in &comps {
            parents.push(cur);
            cur = self
                .child(cur, comp)
                .ok_or_else(|| os_error(ErrorKind::NotFound))?;
        }
        let parts: Vec<&str> = path
            .split('/')
            .filter(|part| !matches!(*part, "" | "."))
            .collect();
        for (i, &part) in parts.iter().enumerate() {
            if part == ".." {
                if let Some(parent) = parents.pop() {
                    cur = parent;
                    comps.pop();
                }
                continue;
            }
            let ino = match self.child(cur, part) {
                Some(ino) if self.is_dir(ino) => ino,
                Some(_) if i + 1 == parts.len() => {
                    return Err(os_error(ErrorKind::AlreadyExists));
                }
                Some(_) => return Err(os_error(ErrorKind::NotADirectory)),
                None => {
                    let ino = self.alloc_inode(Node::Dir(BTreeMap::new()), DEFAULT_DIR_MODE);
                    self.link(cur, part, ino);
                    if self.logging() {
                        let mut logged = path_string(&comps);
                        if !comps.is_empty() {
                            logged.push('/');
                        }
                        logged.push_str(part);
                        self.log(ChangeKind::Mkdir, logged, None);
                    }
                    ino
                }
            };
            parents.push(cur);
            comps.push(part.to_owned());
            cur = ino;
        }
        Ok(())
    }

    pub fn remove_dir(&mut self, path: &str) -> io::Result<()> {
        let res = self.normalize(path)?;
        if res.comps.is_empty() {
            return Err(os_error(ErrorKind::ResourceBusy));
        }
        let parent = self.parent_dir(&res)?;
        let name = Self::last_name(&res).to_owned();
        let ino = self
            .child(parent, &name)
            .ok_or_else(|| os_error(ErrorKind::NotFound))?;
        let entries = self
            .dir_entries(ino)
            .ok_or_else(|| os_error(ErrorKind::NotADirectory))?;
        if !entries.is_empty() {
            return Err(os_error(ErrorKind::DirectoryNotEmpty));
        }
        self.unlink(parent, &name);
        self.log(ChangeKind::Remove, path_string(&res.comps), None);
        Ok(())
    }

    /// Removes a directory and everything under it. Fails with
    /// `NotADirectory` for a file and `ResourceBusy` for `/` (which is left
    /// untouched).
    pub fn remove_dir_all(&mut self, path: &str) -> io::Result<()> {
        let (res, ino) = self.resolve(path)?;
        if !self.is_dir(ino) {
            return Err(os_error(ErrorKind::NotADirectory));
        }
        if res.comps.is_empty() {
            return Err(os_error(ErrorKind::ResourceBusy));
        }
        let parent = self.parent_dir(&res)?;
        self.unlink(parent, Self::last_name(&res));
        self.log(ChangeKind::Remove, path_string(&res.comps), None);
        Ok(())
    }

    /// Renames `from` to `to`, replacing `to` as POSIX `rename` does: a file
    /// replaces a file, a directory replaces an empty directory.
    pub fn rename(&mut self, from: &str, to: &str) -> io::Result<()> {
        let src = self.normalize(from)?;
        let dst = self.normalize(to)?;
        if src.comps.is_empty() || dst.comps.is_empty() {
            return Err(os_error(ErrorKind::ResourceBusy));
        }
        let src_parent = self.parent_dir(&src)?;
        let src_name = Self::last_name(&src).to_owned();
        let ino = self
            .child(src_parent, &src_name)
            .ok_or_else(|| os_error(ErrorKind::NotFound))?;
        let src_is_dir = self.is_dir(ino);
        if src.dir_hint && !src_is_dir {
            return Err(os_error(ErrorKind::NotADirectory));
        }
        let dst_parent = self.parent_dir(&dst)?;
        let dst_name = Self::last_name(&dst).to_owned();
        if src_parent == dst_parent && src_name == dst_name {
            return Ok(());
        }
        if src_is_dir && dst.comps.starts_with(&src.comps) {
            return Err(invalid_input());
        }
        if !src_is_dir && dst.dir_hint {
            return Err(os_error(ErrorKind::NotADirectory));
        }
        if let Some(existing) = self.child(dst_parent, &dst_name) {
            match (src_is_dir, self.dir_entries(existing)) {
                (false, Some(_)) => return Err(os_error(ErrorKind::IsADirectory)),
                (true, None) => return Err(os_error(ErrorKind::NotADirectory)),
                (true, Some(entries)) if !entries.is_empty() => {
                    return Err(os_error(ErrorKind::DirectoryNotEmpty));
                }
                _ => {}
            }
            self.unlink(dst_parent, &dst_name);
        }
        self.dir_entries_mut(src_parent).remove(&src_name);
        self.touch(src_parent);
        self.dir_entries_mut(dst_parent).insert(dst_name, ino);
        self.touch(dst_parent);
        // The working directory moves with a renamed ancestor (or itself).
        if src_is_dir && self.cwd.starts_with(&src.comps) {
            self.cwd
                .splice(..src.comps.len(), dst.comps.iter().cloned());
        }
        self.log(
            ChangeKind::Rename,
            path_string(&src.comps),
            Some(path_string(&dst.comps)),
        );
        Ok(())
    }

    /// Creates a new directory named `prefix` plus six random characters
    /// under [`TEMP_DIR`] with mode `0o700`, and returns its path.
    pub fn make_temp_dir(&mut self, prefix: &str) -> io::Result<String> {
        const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
        if prefix.contains(['/', '\0']) {
            return Err(invalid_input());
        }
        self.create_dir_all(TEMP_DIR)?;
        for _ in 0..64 {
            let mut suffix = [0u8; 6];
            (self.random)(&mut suffix);
            let mut path = format!("{TEMP_DIR}/{prefix}");
            path.extend(
                suffix
                    .iter()
                    .map(|b| char::from(ALPHABET[usize::from(*b) % ALPHABET.len()])),
            );
            match self.create_dir_with_mode(&path, 0o700) {
                Ok(()) => return Ok(path),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(os_error(ErrorKind::AlreadyExists))
    }

    // ── Handles ──────────────────────────────────────────────────────────

    /// Opens a file with `std::fs::OpenOptions` semantics. A directory can be
    /// opened read-only; reading it fails with `IsADirectory`.
    pub fn open(&mut self, path: &str, opts: OpenOptions) -> io::Result<FileId> {
        opts.validate()?;
        let writes = opts.write || opts.append;
        let res = self.normalize(path)?;
        let ino = if res.comps.is_empty() {
            if opts.create_new {
                return Err(os_error(ErrorKind::AlreadyExists));
            }
            if writes {
                return Err(os_error(ErrorKind::IsADirectory));
            }
            ROOT
        } else {
            let parent = self.parent_dir(&res)?;
            let name = Self::last_name(&res).to_owned();
            match self.child(parent, &name) {
                Some(_) if opts.create_new => return Err(os_error(ErrorKind::AlreadyExists)),
                Some(ino) if self.is_dir(ino) => {
                    if writes {
                        return Err(os_error(ErrorKind::IsADirectory));
                    }
                    ino
                }
                Some(_) if res.dir_hint => return Err(os_error(ErrorKind::NotADirectory)),
                Some(ino) => {
                    if opts.truncate {
                        if let Node::File(data) = &mut self.inode_mut(ino).node
                            && !data.is_empty()
                        {
                            data.clear();
                        }
                        self.touch(ino);
                        self.log(ChangeKind::Write, path_string(&res.comps), None);
                    }
                    ino
                }
                None if !(opts.create || opts.create_new) => {
                    return Err(os_error(ErrorKind::NotFound));
                }
                None if res.dir_hint => return Err(os_error(ErrorKind::IsADirectory)),
                None => {
                    let ino = self.alloc_inode(Node::File(Vec::new()), DEFAULT_FILE_MODE);
                    self.link(parent, &name, ino);
                    self.log(ChangeKind::Write, path_string(&res.comps), None);
                    ino
                }
            }
        };
        self.inode_mut(ino).opens += 1;
        let id = FileId(self.next_file);
        self.next_file += 1;
        self.files.insert(
            id,
            OpenFile {
                ino,
                pos: 0,
                read: opts.read,
                write: opts.write,
                append: opts.append,
                path: path_string(&res.comps),
            },
        );
        Ok(id)
    }

    fn open_file(&self, id: FileId) -> io::Result<&OpenFile> {
        self.files.get(&id).ok_or_else(bad_descriptor)
    }

    /// Reads up to `max` bytes at the handle's position. An empty result means
    /// end of file (or `max == 0`).
    pub fn file_read(&mut self, id: FileId, max: usize) -> io::Result<Vec<u8>> {
        let file = self.open_file(id)?;
        if !file.read {
            return Err(bad_descriptor());
        }
        let (ino, pos) = (file.ino, file.pos);
        let Node::File(data) = &self.inode(ino).node else {
            return Err(os_error(ErrorKind::IsADirectory));
        };
        let start = usize_len(pos).min(data.len());
        let end = start.saturating_add(max).min(data.len());
        let out = data[start..end].to_vec();
        if let Some(file) = self.files.get_mut(&id) {
            file.pos = pos + out.len() as u64;
        }
        Ok(out)
    }

    /// Reads from the handle's position to the end of the file.
    pub fn file_read_to_end(&mut self, id: FileId) -> io::Result<Vec<u8>> {
        self.file_read(id, usize::MAX)
    }

    /// Writes all of `data` at the handle's position (at the end in append
    /// mode), zero-filling any gap left by a seek past the end.
    pub fn file_write(&mut self, id: FileId, data: &[u8]) -> io::Result<usize> {
        let file = self.open_file(id)?;
        if !file.write && !file.append {
            return Err(bad_descriptor());
        }
        let (ino, append, path) = (file.ino, file.append, file.path.clone());
        let mut pos = file.pos;
        let Node::File(content) = &mut self.inode_mut(ino).node else {
            return Err(os_error(ErrorKind::IsADirectory));
        };
        // Writing nothing changes nothing, even past the end of the file.
        if data.is_empty() {
            return Ok(0);
        }
        if append {
            pos = content.len() as u64;
        }
        let start = usize::try_from(pos).map_err(|_| invalid_input())?;
        let end = start.checked_add(data.len()).ok_or_else(invalid_input)?;
        if content.len() < end {
            content
                .try_reserve(end - content.len())
                .map_err(|_| io::Error::from(ErrorKind::OutOfMemory))?;
            content.resize(end, 0);
        }
        content[start..end].copy_from_slice(data);
        if let Some(file) = self.files.get_mut(&id) {
            file.pos = end as u64;
        }
        self.touch(ino);
        // Log the file under the path that names it now: it may have been
        // renamed, or removed (then nothing visible changed).
        if !self.quiet
            && let Some(current) = self.current_path(ino, &path)
        {
            if current != path
                && let Some(file) = self.files.get_mut(&id)
            {
                file.path.clone_from(&current);
            }
            self.log(ChangeKind::Write, current, None);
        }
        Ok(data.len())
    }

    /// Moves the handle's position. Seeking before the start fails with
    /// `InvalidInput`; seeking past the end is allowed.
    pub fn file_seek(&mut self, id: FileId, to: SeekFrom) -> io::Result<u64> {
        let file = self.open_file(id)?;
        let len = match &self.inode(file.ino).node {
            Node::File(data) => data.len() as u64,
            Node::Dir(_) => 0,
        };
        let new_pos = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(off) => len.checked_add_signed(off),
            SeekFrom::Current(off) => file.pos.checked_add_signed(off),
        };
        let new_pos = new_pos
            .filter(|p| i64::try_from(*p).is_ok())
            .ok_or_else(|| {
                io::Error::new(
                    ErrorKind::InvalidInput,
                    "invalid seek to a negative or overflowing position",
                )
            })?;
        if let Some(file) = self.files.get_mut(&id) {
            file.pos = new_pos;
        }
        Ok(new_pos)
    }

    /// Succeeds for an open handle; there is nothing to flush.
    pub fn file_flush(&self, id: FileId) -> io::Result<()> {
        self.open_file(id).map(|_| ())
    }

    /// Closes a handle. Closing an unknown handle does nothing.
    pub fn close(&mut self, id: FileId) {
        if let Some(file) = self.files.remove(&id) {
            let inode = self.inode_mut(file.ino);
            inode.opens = inode.opens.saturating_sub(1);
            self.maybe_free(file.ino);
        }
    }

    /// Number of open handles. Exposed for tests and diagnostics.
    pub fn open_file_count(&self) -> usize {
        self.files.len()
    }

    // ── Advisory locks ───────────────────────────────────────────────────

    /// Takes the advisory lock on `path`, creating the file and its parent
    /// directories if missing. Fails with `WouldBlock` while another lock on
    /// the same file is held.
    pub fn try_lock(&mut self, path: &str) -> io::Result<LockId> {
        let res = self.normalize(path)?;
        if res.comps.len() > 1 {
            self.create_dir_all(&path_string(&res.comps[..res.comps.len() - 1]))?;
        }
        let id = self.open(
            &path_string(&res.comps),
            OpenOptions::new().read(true).write(true).create(true),
        )?;
        let ino = self.files[&id].ino;
        self.close(id);
        if self.locks.contains_key(&ino) {
            return Err(os_error(ErrorKind::WouldBlock));
        }
        let lock = LockId(self.next_lock);
        self.next_lock += 1;
        self.locks.insert(ino, lock);
        self.lock_owners.insert(lock, ino);
        Ok(lock)
    }

    /// Releases a lock and wakes every task waiting for one. Unlocking twice
    /// does nothing.
    pub fn unlock(&mut self, lock: LockId) {
        if let Some(ino) = self.lock_owners.remove(&lock) {
            self.locks.remove(&ino);
            for waker in self.lock_waiters.drain(..) {
                waker.wake();
            }
        }
    }

    /// Registers a waker to be woken when any lock is released.
    pub fn wait_for_unlock(&mut self, waker: &Waker) {
        if !self.lock_waiters.iter().any(|w| w.will_wake(waker)) {
            self.lock_waiters.push(waker.clone());
        }
    }
}

static GLOBAL: LazyLock<Mutex<Vfs>> = LazyLock::new(|| Mutex::new(Vfs::new()));

/// The process-wide VFS shared by `std_fs`, `std_glob`, and the host exports.
///
/// On native targets each staticlib that links `baml_native_rt` has its own
/// copy of this instance; in the single wasm module there is exactly one.
pub fn global() -> MutexGuard<'static, Vfs> {
    GLOBAL.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Operations behind the `baml_wasm_vfs_*` exports, and the byte encodings
/// they use. None of them are recorded in the change log.
pub mod host_api {
    use std::io::{self, ErrorKind};

    use super::{Change, DirEntry, FileType, Metadata, global};

    /// Status code for success.
    pub const OK: i32 = 0;

    /// Maps an error to the negative status code the exports return.
    pub fn error_code(err: &io::Error) -> i32 {
        match err.kind() {
            ErrorKind::NotFound => -1,
            ErrorKind::AlreadyExists => -2,
            ErrorKind::NotADirectory => -3,
            ErrorKind::IsADirectory => -4,
            ErrorKind::DirectoryNotEmpty => -5,
            ErrorKind::InvalidInput | ErrorKind::InvalidData => -6,
            ErrorKind::ResourceBusy => -7,
            _ => -8,
        }
    }

    /// Writes a file, creating missing parent directories.
    pub fn write_file(path: &str, data: &[u8]) -> io::Result<()> {
        global().quietly(|vfs| {
            let abs = vfs.absolute(path)?;
            if let Some((parent, _)) = abs.rsplit_once('/')
                && !parent.is_empty()
            {
                vfs.create_dir_all(parent)?;
            }
            // `path`, not `abs`: a trailing slash must still name a directory.
            vfs.write(path, data)
        })
    }

    pub fn read_file(path: &str) -> io::Result<Vec<u8>> {
        global().read(path)
    }

    pub fn stat(path: &str) -> io::Result<Metadata> {
        global().metadata(path)
    }

    pub fn list_dir(path: &str) -> io::Result<Vec<DirEntry>> {
        global().read_dir(path)
    }

    /// Removes a file, an empty directory, or (with `recursive`) a directory
    /// tree.
    pub fn remove(path: &str, recursive: bool) -> io::Result<()> {
        global().quietly(|vfs| {
            if vfs.metadata(path)?.is_dir() {
                if recursive {
                    vfs.remove_dir_all(path)
                } else {
                    vfs.remove_dir(path)
                }
            } else {
                vfs.remove_file(path)
            }
        })
    }

    /// Creates a directory and any missing parents.
    pub fn mkdir(path: &str) -> io::Result<()> {
        global().quietly(|vfs| vfs.create_dir_all(path))
    }

    pub fn clear() {
        global().clear();
    }

    pub fn set_cwd(path: &str) -> io::Result<()> {
        global().set_cwd(path)
    }

    pub fn drain_changes() -> Vec<Change> {
        global().drain_changes()
    }

    const fn file_type_code(t: FileType) -> u8 {
        match t {
            FileType::File => 1,
            FileType::Dir => 2,
        }
    }

    fn push_str(out: &mut Vec<u8>, s: &str) {
        out.extend_from_slice(&u32::try_from(s.len()).unwrap_or(u32::MAX).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
    }

    fn push_count(out: &mut Vec<u8>, n: usize) {
        out.extend_from_slice(&u32::try_from(n).unwrap_or(u32::MAX).to_le_bytes());
    }

    /// 24 bytes: `u32` type (1 file, 2 directory), `u32` mode, `u64` length,
    /// `i64` modification time in nanoseconds since the epoch; little-endian.
    pub fn encode_stat(meta: &Metadata) -> [u8; 24] {
        let mut out = [0u8; 24];
        out[0..4].copy_from_slice(&u32::from(file_type_code(meta.file_type)).to_le_bytes());
        out[4..8].copy_from_slice(&meta.mode.to_le_bytes());
        out[8..16].copy_from_slice(&meta.len.to_le_bytes());
        out[16..24].copy_from_slice(&meta.modified_ns.to_le_bytes());
        out
    }

    /// `u32` count, then per entry: `u8` type (1 file, 2 directory), `u32`
    /// name length, name bytes (UTF-8). Little-endian.
    pub fn encode_dir_listing(entries: &[DirEntry]) -> Vec<u8> {
        let mut out = Vec::new();
        push_count(&mut out, entries.len());
        for e in entries {
            out.push(file_type_code(e.file_type));
            push_str(&mut out, &e.name);
        }
        out
    }

    /// `u32` count, then per change: `u8` kind (1 write, 2 remove, 3 mkdir,
    /// 4 rename, 5 overflow), `u32` path length, path bytes, and for a rename
    /// a second `u32` length and the destination path. Little-endian.
    pub fn encode_changes(changes: &[Change]) -> Vec<u8> {
        let mut out = Vec::new();
        push_count(&mut out, changes.len());
        for c in changes {
            out.push(c.kind as u8);
            push_str(&mut out, &c.path);
            if let Some(to) = &c.to {
                push_str(&mut out, to);
            }
        }
        out
    }
}

#[cfg(target_family = "wasm")]
mod exports {
    use super::host_api::{self, OK, error_code};
    use crate::host::{host_buffer_from, host_bytes};

    /// Status for a path that is not valid UTF-8 or a failed allocation.
    const INVALID: i32 = -6;
    const NO_MEMORY: i32 = -9;

    unsafe fn path_arg<'a>(ptr: *const u8, len: usize) -> Option<&'a str> {
        std::str::from_utf8(unsafe { host_bytes(ptr, len) }).ok()
    }

    /// Stores a result buffer's address and length at `out` (two `u32`s).
    unsafe fn return_buffer(out: *mut u32, bytes: &[u8]) -> i32 {
        let Some((ptr, len)) = host_buffer_from(bytes) else {
            return NO_MEMORY;
        };
        let (Ok(addr), Ok(len)) = (u32::try_from(ptr.addr()), u32::try_from(len)) else {
            return NO_MEMORY;
        };
        unsafe {
            out.write_unaligned(addr);
            out.add(1).write_unaligned(len);
        }
        OK
    }

    fn status(res: std::io::Result<()>) -> i32 {
        match res {
            Ok(()) => OK,
            Err(e) => error_code(&e),
        }
    }

    #[unsafe(no_mangle)]
    pub(crate) unsafe extern "C" fn baml_wasm_vfs_write_file(
        path_ptr: *const u8,
        path_len: usize,
        data_ptr: *const u8,
        data_len: usize,
    ) -> i32 {
        let Some(path) = (unsafe { path_arg(path_ptr, path_len) }) else {
            return INVALID;
        };
        let data = unsafe { host_bytes(data_ptr, data_len) };
        status(host_api::write_file(path, data))
    }

    #[unsafe(no_mangle)]
    pub(crate) unsafe extern "C" fn baml_wasm_vfs_read_file(
        path_ptr: *const u8,
        path_len: usize,
        out: *mut u32,
    ) -> i32 {
        let Some(path) = (unsafe { path_arg(path_ptr, path_len) }) else {
            return INVALID;
        };
        match host_api::read_file(path) {
            Ok(bytes) => unsafe { return_buffer(out, &bytes) },
            Err(e) => error_code(&e),
        }
    }

    #[unsafe(no_mangle)]
    pub(crate) unsafe extern "C" fn baml_wasm_vfs_stat(
        path_ptr: *const u8,
        path_len: usize,
        out: *mut u8,
    ) -> i32 {
        let Some(path) = (unsafe { path_arg(path_ptr, path_len) }) else {
            return INVALID;
        };
        match host_api::stat(path) {
            Ok(meta) => {
                let rec = host_api::encode_stat(&meta);
                unsafe { std::ptr::copy_nonoverlapping(rec.as_ptr(), out, rec.len()) };
                OK
            }
            Err(e) => error_code(&e),
        }
    }

    #[unsafe(no_mangle)]
    pub(crate) unsafe extern "C" fn baml_wasm_vfs_list_dir(
        path_ptr: *const u8,
        path_len: usize,
        out: *mut u32,
    ) -> i32 {
        let Some(path) = (unsafe { path_arg(path_ptr, path_len) }) else {
            return INVALID;
        };
        match host_api::list_dir(path) {
            Ok(entries) => unsafe { return_buffer(out, &host_api::encode_dir_listing(&entries)) },
            Err(e) => error_code(&e),
        }
    }

    #[unsafe(no_mangle)]
    pub(crate) unsafe extern "C" fn baml_wasm_vfs_remove(
        path_ptr: *const u8,
        path_len: usize,
        recursive: u32,
    ) -> i32 {
        let Some(path) = (unsafe { path_arg(path_ptr, path_len) }) else {
            return INVALID;
        };
        status(host_api::remove(path, recursive != 0))
    }

    #[unsafe(no_mangle)]
    pub(crate) unsafe extern "C" fn baml_wasm_vfs_mkdir(
        path_ptr: *const u8,
        path_len: usize,
    ) -> i32 {
        let Some(path) = (unsafe { path_arg(path_ptr, path_len) }) else {
            return INVALID;
        };
        status(host_api::mkdir(path))
    }

    #[unsafe(no_mangle)]
    pub(crate) extern "C" fn baml_wasm_vfs_clear() {
        host_api::clear();
    }

    #[unsafe(no_mangle)]
    pub(crate) unsafe extern "C" fn baml_wasm_vfs_set_cwd(
        path_ptr: *const u8,
        path_len: usize,
    ) -> i32 {
        let Some(path) = (unsafe { path_arg(path_ptr, path_len) }) else {
            return INVALID;
        };
        status(host_api::set_cwd(path))
    }

    #[unsafe(no_mangle)]
    pub(crate) unsafe extern "C" fn baml_wasm_vfs_drain_changes(out: *mut u32) -> i32 {
        let changes = host_api::drain_changes();
        unsafe { return_buffer(out, &host_api::encode_changes(&changes)) }
    }
}

#[cfg(test)]
#[path = "vfs_tests.rs"]
mod tests;
