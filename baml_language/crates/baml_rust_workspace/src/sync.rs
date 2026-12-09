//! Idempotent filesystem synchronization for a [`GeneratedWorkspace`].

use std::{
    collections::BTreeSet,
    fs,
    path::{Path, PathBuf},
};

use crate::{GeneratedWorkspace, SyncReport};

/// Synchronize a [`GeneratedWorkspace`] into `native_dir` (typically `<pkg>/baml_native`).
///
/// Ownership rules (BEP-092):
/// - `Cargo.toml`: written only if missing (preserves author workspace customizations).
/// - `generated/**`: 100% compiler-owned. Unchanged files are skipped (preserving mtimes
///   for Cargo / rust-analyzer), modified or new files are written, and stale files or
///   removed `generated/bindings_*` / `generated/glue_*` directories are pruned.
/// - `crates/**`: author-owned scaffolds. Written only if missing; never overwritten.
pub fn sync_workspace_to_disk(
    native_dir: &Path,
    workspace: &GeneratedWorkspace,
) -> Result<SyncReport, std::io::Error> {
    let mut report = SyncReport::default();
    fs::create_dir_all(native_dir)?;

    // 1. Workspace Cargo.toml (write only if absent).
    let root_manifest_rel = PathBuf::from("Cargo.toml");
    let root_manifest_abs = native_dir.join(&root_manifest_rel);
    if root_manifest_abs.exists() {
        report.unchanged.push(root_manifest_rel);
    } else {
        fs::write(&root_manifest_abs, &workspace.workspace_manifest)?;
        report.scaffolded.push(root_manifest_rel);
    }

    // 2. Compiler-owned `generated/**` files.
    let expected_generated: BTreeSet<&Path> = workspace
        .generated_files
        .keys()
        .map(PathBuf::as_path)
        .collect();

    for (rel, content) in &workspace.generated_files {
        let abs = native_dir.join(rel);
        if let Some(parent) = abs.parent() {
            fs::create_dir_all(parent)?;
        }
        if abs.exists() && fs::read_to_string(&abs).ok().as_deref() == Some(content.as_str()) {
            report.unchanged.push(rel.clone());
        } else {
            fs::write(&abs, content)?;
            report.written.push(rel.clone());
        }
    }

    // Prune stale files/dirs inside `generated/`.
    let gen_root = native_dir.join("generated");
    if gen_root.exists() {
        prune_stale_under(native_dir, &gen_root, &expected_generated, &mut report)?;
    }

    // 3. Author-owned `crates/**` scaffolds (write only if absent).
    for (rel, content) in &workspace.scaffold_files {
        let abs = native_dir.join(rel);
        if abs.exists() {
            report.unchanged.push(rel.clone());
        } else {
            if let Some(parent) = abs.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&abs, content)?;
            report.scaffolded.push(rel.clone());
        }
    }

    Ok(report)
}

fn prune_stale_under(
    native_dir: &Path,
    dir: &Path,
    expected: &BTreeSet<&Path>,
    report: &mut SyncReport,
) -> Result<bool, std::io::Error> {
    let mut has_live_children = false;
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<Result<Vec<_>, _>>()?;
    entries.sort();

    for path in entries {
        let meta = fs::symlink_metadata(&path)?;
        if meta.file_type().is_dir() {
            let child_live = prune_stale_under(native_dir, &path, expected, report)?;
            if child_live {
                has_live_children = true;
            } else {
                fs::remove_dir(&path)?;
            }
        } else {
            let rel = path.strip_prefix(native_dir).unwrap_or(&path);
            if expected.contains(rel) {
                has_live_children = true;
            } else {
                fs::remove_file(&path)?;
                report.removed.push(rel.to_path_buf());
            }
        }
    }

    Ok(has_live_children)
}
