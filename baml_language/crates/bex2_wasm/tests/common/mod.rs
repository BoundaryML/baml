//! Shared helpers for the runtime-module tests.

#![allow(dead_code)]

use std::{
    path::{Path, PathBuf},
    process::Command,
};

/// The workspace's `crates` directory.
pub(crate) fn crates_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates directory")
        .to_path_buf()
}

/// This crate's directory.
pub(crate) fn crate_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn target_dir() -> PathBuf {
    let root = crates_dir().parent().expect("workspace root").to_path_buf();
    match std::env::var_os("CARGO_TARGET_DIR") {
        Some(dir) => {
            let dir = PathBuf::from(dir);
            if dir.is_absolute() {
                dir
            } else {
                root.join(dir)
            }
        }
        None => root.join("target"),
    }
}

/// Path of the built runtime module of `flavor` (`full` or `lite`). For
/// `full`, `BAML_WASM_RUNTIME` overrides the path.
pub(crate) fn runtime_module_path(flavor: &str) -> PathBuf {
    if flavor == "full"
        && let Some(p) = std::env::var_os("BAML_WASM_RUNTIME")
    {
        return PathBuf::from(p);
    }
    target_dir()
        .join("wasm-runtime")
        .join(flavor)
        .join("runtime.wasm")
}

/// Reads the runtime module of `flavor`, failing with build instructions when
/// it is missing.
pub(crate) fn runtime_module(flavor: &str) -> (PathBuf, Vec<u8>) {
    let path = runtime_module_path(flavor);
    match std::fs::read(&path) {
        Ok(bytes) => (path, bytes),
        Err(e) => panic!(
            "the wasm runtime module is missing ({}: {e}). Build it with \
             `crates/bex2_wasm/build-runtime.sh` (nextest runs it as the setup \
             script `bex2_wasm_runtime`), or point BAML_WASM_RUNTIME at a built \
             runtime.wasm.",
            path.display()
        ),
    }
}

/// The `node` executable, failing with a clear message when Node is missing
/// or older than 22.
pub(crate) fn node() -> PathBuf {
    let node = std::env::var_os("NODE").map_or_else(|| PathBuf::from("node"), PathBuf::from);
    let out = Command::new(&node)
        .arg("--version")
        .output()
        .unwrap_or_else(|e| {
            panic!(
                "these tests run the runtime module in Node 22 or later, but `{}` could not be \
             started: {e}. Install Node or set NODE to its path.",
                node.display()
            )
        });
    let version = String::from_utf8_lossy(&out.stdout);
    let major: u32 = version
        .trim()
        .trim_start_matches('v')
        .split('.')
        .next()
        .and_then(|m| m.parse().ok())
        .unwrap_or(0);
    assert!(
        major >= 22,
        "these tests need Node 22 or later, found {}",
        version.trim()
    );
    node
}
