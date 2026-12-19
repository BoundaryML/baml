use std::sync::Arc;

use sys_glob::GlobPattern;
use sys_ops::io::{self, CallId, SysOpContext, SysOpOutput, VmBamlError, owned};
use sys_types::{
    BexHeap, OpOutput, VmPanic,
    resource::{GlobResource, GlobScanStart},
};

use crate::{send_wrapper::SendWrapper, wasm_vfs::WasmVfs};

pub(crate) struct WasmIoGlob {
    vfs: SendWrapper<Arc<WasmVfs>>,
}

impl WasmIoGlob {
    pub(crate) fn new(vfs: Arc<WasmVfs>) -> Self {
        Self {
            vfs: SendWrapper::new(vfs),
        }
    }
}

struct WasmGlobHandle {
    pattern: GlobPattern,
    vfs: SendWrapper<Arc<WasmVfs>>,
}

impl io::IoNamespaceGlob for WasmIoGlob {
    fn new(
        &self,
        _h: &Arc<BexHeap>,
        _c: CallId,
        pattern: String,
        _ctx: &SysOpContext,
    ) -> SysOpOutput<owned::glob::Glob> {
        match GlobPattern::new(&pattern) {
            Ok(pattern) => SysOpOutput::ok(Arc::new(WasmGlobHandle {
                pattern,
                vfs: self.vfs.clone(),
            })),
            Err(e) => SysOpOutput::err(VmBamlError::ParseError { message: e }),
        }
    }
}

impl GlobResource for WasmGlobHandle {
    fn scan(self: Arc<Self>, start: GlobScanStart) -> OpOutput<Vec<String>> {
        let scan_args = match ScanArgs::from_start(start) {
            Ok(args) => args,
            Err(message) => {
                return OpOutput::err(VmPanic::HostUnavailable {
                    resource: "filesystem".to_string(),
                    message,
                });
            }
        };

        let mut scanned_paths = Vec::new();
        if let Err(e) = collect_scan_paths(
            self.vfs.as_ref(),
            &scan_args.cwd,
            scan_args.dot,
            scan_args.only_files,
            &mut scanned_paths,
        ) {
            return OpOutput::err(VmBamlError::Io { message: e });
        }

        let mut paths = Vec::new();
        for path in scanned_paths {
            let Some(rel_path) = relative_to_root(&path, &scan_args.cwd) else {
                continue;
            };
            if rel_path.is_empty() {
                continue;
            }
            if !scan_args.dot && rel_path.split('/').any(|seg| seg.starts_with('.')) {
                continue;
            }

            if !self.pattern.is_match_entry(&rel_path, &path) {
                continue;
            }

            if scan_args.absolute {
                paths.push(absolute_path(&scan_args.cwd, &path));
            } else {
                paths.push(rel_path);
            }
        }
        OpOutput::ok(paths)
    }

    fn matches(self: Arc<Self>, path: String) -> OpOutput<bool> {
        OpOutput::ok(self.pattern.is_match(&path))
    }

    fn measure(&self, _: &mut sys_types::Meter) {
    }
}

struct ScanArgs {
    cwd: String,
    dot: bool,
    absolute: bool,
    only_files: bool,
}

impl ScanArgs {
    fn from_start(start: GlobScanStart) -> Result<Self, String> {
        match start {
            GlobScanStart::String(cwd) => Ok(Self {
                cwd: normalize_cwd(&cwd),
                dot: false,
                absolute: false,
                only_files: true,
            }),
            GlobScanStart::ScanOptions(options) => {
                if options.follow_symlinks.unwrap_or(false) {
                    return Err(
                        "ScanOptions.follow_symlinks is not supported in the WASM bridge".into(),
                    );
                }
                if options.throw_error_on_broken_symlink.unwrap_or(false) {
                    return Err(
                        "ScanOptions.throw_error_on_broken_symlink is not supported in the WASM bridge"
                            .into(),
                    );
                }
                Ok(Self {
                    cwd: normalize_cwd(options.cwd.as_deref().unwrap_or(".")),
                    dot: options.dot.unwrap_or(false),
                    absolute: options.absolute.unwrap_or(false),
                    only_files: options.only_files.unwrap_or(true),
                })
            }
        }
    }
}

fn normalize_cwd(cwd: &str) -> String {
    if cwd == "." || cwd.is_empty() {
        "/".to_string()
    } else {
        cwd.to_string()
    }
}

fn join_path(parent: &str, name: &str) -> String {
    if parent == "/" {
        format!("/{name}")
    } else {
        format!("{}/{}", parent.trim_end_matches('/'), name)
    }
}

fn js_err(e: &wasm_bindgen::JsValue) -> String {
    e.as_string().unwrap_or_else(|| format!("{e:?}"))
}

fn collect_scan_paths(
    vfs: &WasmVfs,
    path: &str,
    dot: bool,
    only_files: bool,
    out: &mut Vec<String>,
) -> Result<(), String> {
    if let Ok(entries) = vfs.vfs_read_dir_entries(path) {
        for v in entries.iter() {
            let entry: crate::wasm_vfs::WasmVfsDirEntry = serde_wasm_bindgen::from_value(v)
                .map_err(|e| format!("readDirEntries returned invalid entry: {e}"))?;
            if !dot && entry.name.starts_with('.') {
                continue;
            }
            let full_path = join_path(path, &entry.name);
            match entry.file_type.as_str() {
                "file" => out.push(full_path),
                "directory" => {
                    if !only_files {
                        out.push(full_path.clone());
                    }
                    collect_scan_paths(vfs, &full_path, dot, only_files, out)?;
                }
                _ => {}
            }
        }
        return Ok(());
    }

    let entries = vfs.vfs_read_dir(path).map_err(|e| js_err(&e))?;
    for entry in entries.iter() {
        let name = entry
            .as_string()
            .ok_or_else(|| "readDir entry is not a string".to_string())?;
        if !dot && name.starts_with('.') {
            continue;
        }

        let full_path = join_path(path, &name);
        let meta = vfs.vfs_metadata(&full_path).map_err(|e| js_err(&e))?;
        match meta.file_type.as_str() {
            "file" => out.push(full_path),
            "directory" => {
                if !only_files {
                    out.push(full_path.clone());
                }
                collect_scan_paths(vfs, &full_path, dot, only_files, out)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn normalize_path(path: &str) -> String {
    let path = path.replace('\\', "/");
    if path == "/" {
        path
    } else {
        path.trim_end_matches('/').to_string()
    }
}

fn relative_to_root(path: &str, root: &str) -> Option<String> {
    let path = normalize_path(path);
    let root = normalize_path(root);

    if root == "." || root.is_empty() {
        return Some(path.strip_prefix("./").unwrap_or(&path).to_string());
    }
    if root == "/" {
        return Some(path.strip_prefix('/').unwrap_or(&path).to_string());
    }
    if path == root {
        return Some(String::new());
    }

    let prefix = format!("{root}/");
    path.strip_prefix(&prefix).map(ToString::to_string)
}

fn absolute_path(root: &str, path: &str) -> String {
    let path = normalize_path(path);
    if path.starts_with('/') {
        return path;
    }

    let root = normalize_path(root);
    if root.starts_with('/') {
        if root == "/" {
            format!("/{path}")
        } else {
            format!("{root}/{path}")
        }
    } else {
        format!("/{path}")
    }
}
