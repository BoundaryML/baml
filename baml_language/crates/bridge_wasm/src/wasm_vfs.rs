//! The browser's filesystem, and the [`ProjectFs`] the language server reads
//! it through.
//!
//! [`WasmVfs`] is the JS object the host hands to
//! [`crate::BamlWasmRuntime::create`] — an in-memory or origin-private file
//! system living on the JS side. Calls into it are synchronous by contract:
//! the runtime is single-threaded and the server's discovery jobs run inline
//! on the executor, so there is nothing to await into.
//!
//! [`WasmProjectFs`] is the thin adapter the LSP needs: read a file, and find
//! the projects a folder leads to. What a project *is* is not re-decided here —
//! [`baml_db::workspace`] owns that and takes this filesystem's answers, so the
//! browser and `baml check` agree.

use std::path::{Path, PathBuf};

use baml_db::{
    project_resolution::BAML_TOML,
    workspace::{ProjectFiles, Walked, is_project_file},
};
use baml_lsp::{Discovery, ProjectFs, discovery::discover};
use js_sys::{Array, Uint8Array};
use serde::{Deserialize, Serialize};
use sys_wasm::SendWrapper;
use wasm_bindgen::{JsValue, prelude::*};

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(typescript_type = r#"{
        readDir: (path: string) => string[];
        readDirEntries: (path: string) => WasmVfsDirEntry[];
        createDir: (path: string) => void;
        exists: (path: string) => boolean;
        readFile: (path: string) => Uint8Array;
        writeFile: (path: string, data: Uint8Array) => void;
        metadata: (path: string) => WasmVfsMetadata;
        removeFile: (path: string) => void;
        removeDir: (path: string) => void;
        setTime: (type_: "creation" | "modification" | "access", path: string, time: number) => void;
        copyFile: (src: string, dest: string) => void;
        moveFile: (src: string, dest: string) => void;
        moveDir: (src: string, dest: string) => void;
        readMany: (glob: string) => [string, Uint8Array][];
    }"#)]
    pub type WasmVfs;

    #[wasm_bindgen(method, catch, structural, js_name = readDir)]
    fn read_dir(this: &WasmVfs, path: &str) -> Result<Array, JsValue>;

    /// Directory entries with their type attached, so a listing costs one
    /// round-trip instead of N+1. Hosts that predate this method make the
    /// `Result` an error and the caller falls back to `readDir` + `metadata`.
    #[wasm_bindgen(method, catch, structural, js_name = readDirEntries)]
    fn read_dir_entries(this: &WasmVfs, path: &str) -> Result<Array, JsValue>;

    #[wasm_bindgen(method, catch, structural, js_name = createDir)]
    fn create_dir(this: &WasmVfs, path: &str) -> Result<(), JsValue>;

    #[wasm_bindgen(method, catch, structural, js_name = exists)]
    fn exists(this: &WasmVfs, path: &str) -> Result<bool, JsValue>;

    #[wasm_bindgen(method, catch, structural, js_name = readFile)]
    fn read_file(this: &WasmVfs, path: &str) -> Result<Uint8Array, JsValue>;

    #[wasm_bindgen(method, catch, structural, js_name = writeFile)]
    fn write_file(this: &WasmVfs, path: &str, data: &Uint8Array) -> Result<(), JsValue>;

    #[wasm_bindgen(method, catch, structural, js_name = removeFile)]
    fn remove_file(this: &WasmVfs, path: &str) -> Result<(), JsValue>;

    #[wasm_bindgen(method, catch, structural, js_name = removeDir)]
    fn remove_dir(this: &WasmVfs, path: &str) -> Result<(), JsValue>;

    #[wasm_bindgen(method, catch, structural, js_name = metadata)]
    fn metadata(this: &WasmVfs, path: &str) -> Result<WasmVfsMetadata, JsValue>;

}

#[derive(tsify::Tsify, Serialize, Deserialize)]
#[tsify(into_wasm_abi, from_wasm_abi)]
pub struct WasmVfsMetadata {
    pub file_type: String,
    pub len: u64,
    pub created: Option<u64>,
    pub modified: Option<u64>,
    pub accessed: Option<u64>,
}

/// One entry of a `readDirEntries` listing.
#[derive(tsify::Tsify, Serialize, Deserialize)]
#[tsify(into_wasm_abi, from_wasm_abi)]
pub struct WasmVfsDirEntry {
    pub name: String,
    /// `"file"`, `"directory"`, or any host-specific string; only those two
    /// cases are interpreted.
    pub file_type: String,
    pub is_symlink: bool,
}

/// The `extern` bindings above are private to this module; these expose the
/// operations the rest of the crate needs (`baml.fs` and `baml.glob` reach
/// the host filesystem through them).
impl WasmVfs {
    pub(crate) fn vfs_read_dir(&self, path: &str) -> Result<Array, JsValue> {
        self.read_dir(path)
    }

    pub(crate) fn vfs_read_dir_entries(&self, path: &str) -> Result<Array, JsValue> {
        self.read_dir_entries(path)
    }

    pub(crate) fn vfs_create_dir(&self, path: &str) -> Result<(), JsValue> {
        self.create_dir(path)
    }

    pub(crate) fn vfs_exists(&self, path: &str) -> Result<bool, JsValue> {
        self.exists(path)
    }

    pub(crate) fn vfs_read_file(&self, path: &str) -> Result<Uint8Array, JsValue> {
        self.read_file(path)
    }

    pub(crate) fn vfs_write_file(&self, path: &str, data: &Uint8Array) -> Result<(), JsValue> {
        self.write_file(path, data)
    }

    pub(crate) fn vfs_remove_file(&self, path: &str) -> Result<(), JsValue> {
        self.remove_file(path)
    }

    pub(crate) fn vfs_remove_dir(&self, path: &str) -> Result<(), JsValue> {
        self.remove_dir(path)
    }

    pub(crate) fn vfs_metadata(&self, path: &str) -> Result<WasmVfsMetadata, JsValue> {
        self.metadata(path)
    }
}

/// How deep discovery walks below a folder looking for projects.
///
/// The browser filesystem has no ignore files to prune with (`.gitignore`,
/// which `NativeFs` honours through `ignore::WalkBuilder`), so an unbounded
/// walk of a large mounted tree would block the single JS thread. Editable
/// browser projects are shallow; a project further down than this is not
/// discovered, and opening a file inside it still mints a root for it.
const DISCOVERY_DEPTH: usize = 8;

/// The LSP's view of [`WasmVfs`].
///
/// `Send + Sync` is a trait requirement this target cannot honour natively —
/// `js_sys` values are `!Send` — and does not need to: wasm is
/// single-threaded and the server runs its jobs inline on the same thread.
/// [`SendWrapper`] is the crate-wide way that is spelled.
pub(crate) struct WasmProjectFs {
    vfs: SendWrapper<std::sync::Arc<WasmVfs>>,
}

impl WasmProjectFs {
    pub(crate) fn new(vfs: std::sync::Arc<WasmVfs>) -> Self {
        Self {
            vfs: SendWrapper::new(vfs),
        }
    }

    fn vfs(&self) -> &WasmVfs {
        self.vfs.inner()
    }

    fn is(&self, file_type: &str, path: &Path) -> bool {
        self.vfs()
            .vfs_metadata(&path.to_string_lossy())
            .is_ok_and(|metadata| metadata.file_type == file_type)
    }

    /// Names of `dir`'s entries paired with whether each is a directory.
    fn entries(&self, dir: &Path) -> Vec<(PathBuf, bool)> {
        let path = dir.to_string_lossy();
        if let Ok(entries) = self.vfs().vfs_read_dir_entries(&path) {
            return entries
                .iter()
                .filter_map(|entry| {
                    let entry: WasmVfsDirEntry = serde_wasm_bindgen::from_value(entry).ok()?;
                    (!entry.is_symlink)
                        .then(|| (dir.join(&entry.name), entry.file_type == "directory"))
                })
                .collect();
        }
        // Older hosts: one listing plus a metadata call per entry.
        let Ok(names) = self.vfs().vfs_read_dir(&path) else {
            return Vec::new();
        };
        names
            .iter()
            .filter_map(|name| name.as_string())
            .map(|name| {
                let child = dir.join(name);
                let is_dir = self.is_dir(&child);
                (child, is_dir)
            })
            .collect()
    }

    /// The files below `dir` that `wanted` accepts, sorted. `enter` says for
    /// each folder, and how deep below `dir` it is, whether to look inside.
    fn walk(
        &self,
        dir: &Path,
        wanted: impl Fn(&Path) -> bool,
        enter: impl Fn(&Path, usize) -> bool,
    ) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let mut frontier = vec![(dir.to_path_buf(), 0usize)];
        while let Some((dir, depth)) = frontier.pop() {
            for (child, is_dir) in self.entries(&dir) {
                if !is_dir {
                    if wanted(&child) {
                        files.push(child);
                    }
                } else if enter(&child, depth + 1) {
                    frontier.push((child, depth + 1));
                }
            }
        }
        files.sort();
        files
    }
}

/// Folders the machine's filesystem would hide: tools keep their own copies of
/// BAML files in them.
fn is_hidden(dir: &Path) -> bool {
    dir.file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with('.'))
}

/// Folders of packages and builds, which an ignore file leaves out on a disk.
fn is_build_output(dir: &Path) -> bool {
    dir.file_name()
        .is_some_and(|name| name == "node_modules" || name == "target" || name == "dist")
}

impl ProjectFiles for WasmProjectFs {
    fn is_file(&self, path: &Path) -> bool {
        self.is("file", path)
    }

    fn is_dir(&self, path: &Path) -> bool {
        self.is("directory", path)
    }

    fn read_to_string(&self, path: &Path) -> std::io::Result<String> {
        ProjectFs::read_to_string(self, path)
    }

    fn real_path(&self, path: &Path) -> Option<PathBuf> {
        let real = baml_db::workspace::without_dots(path);
        (self.is_file(&real) || self.is_dir(&real)).then_some(real)
    }

    fn folders_in(&self, dir: &Path) -> std::io::Result<Vec<PathBuf>> {
        let mut folders: Vec<PathBuf> = self
            .entries(dir)
            .into_iter()
            .filter(|(_, is_dir)| *is_dir)
            .map(|(folder, _)| folder)
            .collect();
        folders.sort();
        Ok(folders)
    }

    fn project_files_below(&self, dir: &Path) -> Walked {
        let files = self.walk(dir, is_project_file, |folder, depth| {
            depth <= DISCOVERY_DEPTH && !is_hidden(folder) && !is_build_output(folder)
        });
        Walked {
            files,
            unreadable: Vec::new(),
        }
    }

    fn package_files(&self, dir: &Path) -> Vec<PathBuf> {
        self.walk(
            dir,
            |file| file.extension().is_some_and(|ext| ext == "baml"),
            |folder, _| !is_hidden(folder) && !self.is_file(&folder.join(BAML_TOML)),
        )
    }
}

impl ProjectFs for WasmProjectFs {
    fn read_to_string(&self, path: &Path) -> std::io::Result<String> {
        let bytes = self
            .vfs()
            .vfs_read_file(&path.to_string_lossy())
            .map_err(|error| std::io::Error::other(format!("{}: {error:?}", path.display())))?;
        String::from_utf8(bytes.to_vec()).map_err(|error| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{}: {error}", path.display()),
            )
        })
    }

    fn discover_roots(&self, folder: &Path) -> Discovery {
        discover(self, folder)
    }
}
