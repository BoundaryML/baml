use std::sync::Arc;

use js_sys::Uint8Array;
use sys_ops::io::{self, BexExternalValue, CallId, SysOpContext, SysOpOutput, VmBamlError, owned};
use sys_types::{BexHeap, VmInternalError, VmPanic};

use crate::{send_wrapper::SendWrapper, wasm_vfs::WasmVfs};

pub(crate) struct WasmIoFs {
    vfs: SendWrapper<Arc<WasmVfs>>,
}

impl WasmIoFs {
    pub(crate) fn new(vfs: Arc<WasmVfs>) -> Self {
        Self {
            vfs: SendWrapper::new(vfs),
        }
    }

    fn vfs(&self) -> &WasmVfs {
        self.vfs.as_ref()
    }
}

fn join_path(parent: &str, name: &str) -> String {
    if parent == "/" {
        format!("/{name}")
    } else {
        format!("{}/{}", parent.trim_end_matches('/'), name)
    }
}

fn parent_path(path: &str) -> Option<String> {
    let trimmed = path.trim_end_matches('/');
    let (parent, _) = trimmed.rsplit_once('/')?;
    if parent.is_empty() {
        Some("/".to_string())
    } else {
        Some(parent.to_string())
    }
}

fn ancestor_paths(path: &str) -> Vec<String> {
    let absolute = path.starts_with('/');
    let parts: Vec<&str> = path
        .trim_matches('/')
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    let mut ancestors = Vec::new();
    for len in 1..parts.len() {
        let joined = parts[..len].join("/");
        ancestors.push(if absolute {
            format!("/{joined}")
        } else {
            joined
        });
    }
    ancestors
}

fn js_err(e: &wasm_bindgen::JsValue) -> VmBamlError {
    VmBamlError::Io {
        message: e.as_string().unwrap_or_else(|| format!("{e:?}")),
    }
}

struct RemoveChild {
    path: String,
    is_dir: bool,
}

fn dir_children(vfs: &WasmVfs, path: &str) -> Result<Vec<RemoveChild>, VmBamlError> {
    if let Ok(arr) = vfs.vfs_read_dir_entries(path) {
        let mut out = Vec::with_capacity(arr.length() as usize);
        for v in arr.iter() {
            let entry: crate::wasm_vfs::WasmVfsDirEntry = serde_wasm_bindgen::from_value(v)
                .map_err(|e| VmBamlError::Io {
                    message: format!("Invalid readDirEntries payload for '{path}': {e}"),
                })?;
            out.push(RemoveChild {
                path: join_path(path, &entry.name),
                is_dir: entry.file_type == "directory" && !entry.is_symlink,
            });
        }
        return Ok(out);
    }

    let arr = vfs.vfs_read_dir(path).map_err(|e| js_err(&e))?;
    let mut out = Vec::with_capacity(arr.length() as usize);
    for v in arr.iter() {
        let Some(name) = v.as_string() else {
            return Err(VmBamlError::Io {
                message: format!("Invalid readDir payload for '{path}': entry was not a string"),
            });
        };
        let full = join_path(path, &name);
        let is_dir = vfs.vfs_metadata(&full).map_err(|e| js_err(&e))?.file_type == "directory";
        out.push(RemoveChild { path: full, is_dir });
    }
    Ok(out)
}

const MAX_REMOVE_DEPTH: u32 = 1024;

fn remove_tree(vfs: &WasmVfs, path: &str, depth: u32) -> Result<(), VmBamlError> {
    if depth > MAX_REMOVE_DEPTH {
        return Err(VmBamlError::Io {
            message: format!(
                "Failed to remove directory '{path}': exceeded max recursion depth {MAX_REMOVE_DEPTH} (possible symlink cycle)"
            ),
        });
    }
    for child in dir_children(vfs, path)? {
        if child.is_dir {
            remove_tree(vfs, &child.path, depth + 1)?;
        } else {
            vfs.vfs_remove_file(&child.path).map_err(|e| js_err(&e))?;
        }
    }
    vfs.vfs_remove_dir(path).map_err(|e| js_err(&e))
}

fn remove_dir_all_recursive(vfs: &WasmVfs, path: &str) -> Result<(), VmBamlError> {
    match vfs.vfs_exists(path) {
        Ok(false) => return Ok(()),
        Ok(true) => {}
        Err(e) => return Err(js_err(&e)),
    }
    if vfs.vfs_metadata(path).map_err(|e| js_err(&e))?.file_type != "directory" {
        return Err(VmBamlError::Io {
            message: format!("Failed to remove directory '{path}': not a directory"),
        });
    }
    remove_tree(vfs, path, 0)
}

impl io::IoNamespaceFs for WasmIoFs {
    fn metadata(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::fs::Metadata> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".into(),
            message: "Native installation operations are not supported by this host".into(),
        })
    }
    fn rename(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _source: String,
        _destination: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".into(),
            message: "Native installation operations are not supported by this host".into(),
        })
    }
    fn canonicalize(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".into(),
            message: "Native installation operations are not supported by this host".into(),
        })
    }
    fn write_atomic(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _path: String,
        _content: Vec<u8>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".into(),
            message: "Native installation operations are not supported by this host".into(),
        })
    }
    fn make_temp_dir(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _prefix: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".into(),
            message: "Native installation operations are not supported by this host".into(),
        })
    }
    fn lock(
        &self,
        _heap: &Arc<BexHeap>,
        _call_id: CallId,
        _path: String,
        _timeout_ms: i64,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<io::owned::fs::Lock> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".into(),
            message: "Native installation operations are not supported by this host".into(),
        })
    }

    fn open(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _mode: BexExternalValue,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<owned::fs::File> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Operation not supported on this platform".to_string(),
        })
    }

    fn exists(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<bool> {
        match self.vfs().vfs_exists(&path) {
            Ok(v) => SysOpOutput::ok(v),
            Err(e) => SysOpOutput::err(VmBamlError::Io {
                message: format!("{e:?}"),
            }),
        }
    }

    fn remove(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        match self.vfs().vfs_remove_file(&path) {
            Ok(()) => SysOpOutput::ok(()),
            Err(e) => {
                if matches!(self.vfs().vfs_metadata(&path), Ok(m) if m.file_type == "directory") {
                    return SysOpOutput::err(VmBamlError::Io {
                        message: format!(
                            "Failed to remove '{path}': it is a directory; use baml.fs.remove_dir or baml.fs.remove_dir_all to delete directories"
                        ),
                    });
                }
                SysOpOutput::err(VmBamlError::Io {
                    message: format!("{e:?}"),
                })
            }
        }
    }

    fn remove_dir(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        match self.vfs().vfs_remove_dir(&path) {
            Ok(()) => SysOpOutput::ok(()),
            Err(e) => SysOpOutput::err(VmBamlError::Io {
                message: format!("{e:?}"),
            }),
        }
    }

    fn remove_dir_all(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        match remove_dir_all_recursive(self.vfs(), &path) {
            Ok(()) => SysOpOutput::ok(()),
            Err(e) => SysOpOutput::err(e),
        }
    }

    fn size(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<i64> {
        match self.vfs().vfs_metadata(&path) {
            Ok(meta) => match i64::try_from(meta.len) {
                Ok(n) => SysOpOutput::ok(n),
                Err(_) => SysOpOutput::err(VmBamlError::Io {
                    message: format!("File '{path}' size exceeds i64::MAX"),
                }),
            },
            Err(e) => SysOpOutput::err(VmBamlError::Io {
                message: format!("{e:?}"),
            }),
        }
    }

    fn read(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<String> {
        match self.vfs().vfs_read_file(&path) {
            Ok(bytes) => match String::from_utf8(bytes.to_vec()) {
                Ok(s) => SysOpOutput::ok(s),
                Err(e) => SysOpOutput::err(VmBamlError::ParseError {
                    message: format!("UTF-8 error: {e}"),
                }),
            },
            Err(e) => SysOpOutput::err(VmBamlError::Io {
                message: format!("{e:?}"),
            }),
        }
    }

    fn write_bytes(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        path: String,
        content: Vec<u8>,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<i64> {
        let Ok(len) = i64::try_from(content.len()) else {
            return SysOpOutput::err(VmInternalError::BridgeFailure {
                message: format!("write size {} exceeds i64::MAX", content.len()),
            });
        };
        let uint8 = Uint8Array::from(content.as_slice());
        match self.vfs().vfs_write_file(&path, &uint8) {
            Ok(()) => SysOpOutput::ok(len),
            Err(e) => SysOpOutput::err(VmBamlError::Io {
                message: format!("{e:?}"),
            }),
        }
    }

    fn read_dir(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<Vec<owned::fs::DirEntry>> {
        match self.vfs().vfs_read_dir_entries(&path) {
            Ok(arr) => {
                let mut entries = Vec::with_capacity(arr.length() as usize);
                for v in arr.iter() {
                    let entry: crate::wasm_vfs::WasmVfsDirEntry =
                        match serde_wasm_bindgen::from_value(v) {
                            Ok(e) => e,
                            Err(e) => {
                                return SysOpOutput::err(VmPanic::HostContractViolation {
                                    message: format!(
                                        "readDirEntries returned an invalid entry: {e}"
                                    ),
                                    class_name: None,
                                    language: None,
                                });
                            }
                        };
                    entries.push(owned::fs::DirEntry {
                        is_dir: entry.file_type == "directory",
                        is_file: entry.file_type == "file",
                        name: entry.name,
                        is_symlink: entry.is_symlink,
                    });
                }
                return SysOpOutput::ok(entries);
            }
            Err(_) => {  }
        }

        match self.vfs().vfs_read_dir(&path) {
            Ok(arr) => {
                let mut entries = Vec::with_capacity(arr.length() as usize);
                for v in arr.iter() {
                    let Some(name) = v.as_string() else {
                        return SysOpOutput::err(VmPanic::HostContractViolation {
                            message: "readDir returned an entry that is not a string".to_string(),
                            class_name: None,
                            language: None,
                        });
                    };
                    let full = join_path(&path, &name);
                    let (is_dir, is_file) = match self.vfs().vfs_metadata(&full) {
                        Ok(meta) => (meta.file_type == "directory", meta.file_type == "file"),
                        Err(e) => return SysOpOutput::err(js_err(&e)),
                    };
                    entries.push(owned::fs::DirEntry {
                        name,
                        is_dir,
                        is_file,
                        is_symlink: false,
                    });
                }
                SysOpOutput::ok(entries)
            }
            Err(e) => SysOpOutput::err(VmBamlError::Io {
                message: format!("{e:?}"),
            }),
        }
    }

    fn mkdir(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        path: String,
        options: owned::fs::MkdirOptions,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        if !options.recursive {
            match self.vfs().vfs_exists(&path) {
                Ok(true) => {
                    return SysOpOutput::err(VmBamlError::Io {
                        message: format!("Directory already exists: {path}"),
                    });
                }
                Ok(false) => {}
                Err(e) => return SysOpOutput::err(js_err(&e)),
            }

            if let Some(parent) = parent_path(&path) {
                match self.vfs().vfs_exists(&parent) {
                    Ok(true) => {}
                    Ok(false) => {
                        return SysOpOutput::err(VmBamlError::Io {
                            message: format!("Parent directory does not exist: {parent}"),
                        });
                    }
                    Err(e) => return SysOpOutput::err(js_err(&e)),
                }
            }

            return match self.vfs().vfs_create_dir(&path) {
                Ok(()) => SysOpOutput::ok(()),
                Err(e) => SysOpOutput::err(js_err(&e)),
            };
        }

        match self.vfs().vfs_exists(&path) {
            Ok(true) => match self.vfs().vfs_metadata(&path) {
                Ok(meta) if meta.file_type == "directory" => return SysOpOutput::ok(()),
                Ok(_) => {
                    return SysOpOutput::err(VmBamlError::Io {
                        message: format!("Path exists and is not a directory: {path}"),
                    });
                }
                Err(e) => return SysOpOutput::err(js_err(&e)),
            },
            Ok(false) => {}
            Err(e) => return SysOpOutput::err(js_err(&e)),
        }

        for ancestor in ancestor_paths(&path) {
            match self.vfs().vfs_exists(&ancestor) {
                Ok(true) => continue,
                Ok(false) => {}
                Err(e) => return SysOpOutput::err(js_err(&e)),
            }
            if let Err(e) = self.vfs().vfs_create_dir(&ancestor) {
                return SysOpOutput::err(js_err(&e));
            }
        }

        match self.vfs().vfs_create_dir(&path) {
            Ok(()) => SysOpOutput::ok(()),
            Err(e) => {
                match self.vfs().vfs_metadata(&path) {
                    Ok(meta) if meta.file_type == "directory" => SysOpOutput::ok(()),
                    _ => SysOpOutput::err(js_err(&e)),
                }
            }
        }
    }

    fn chmod(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _path: String,
        _mode: i64,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "File permissions are not supported by the JavaScript filesystem".to_string(),
        })
    }

    fn symlink(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        _target: String,
        _path: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<()> {
        SysOpOutput::err(VmPanic::HostUnavailable {
            resource: "filesystem".to_string(),
            message: "Symbolic links are not supported by the JavaScript filesystem".to_string(),
        })
    }
}
