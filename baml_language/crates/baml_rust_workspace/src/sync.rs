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

    // 1. Workspace Cargo.toml and .gitignore (write only if absent).
    let root_manifest_rel = PathBuf::from("Cargo.toml");
    let root_manifest_abs = native_dir.join(&root_manifest_rel);
    if root_manifest_abs.exists() {
        report.unchanged.push(root_manifest_rel);
    } else {
        fs::write(&root_manifest_abs, &workspace.workspace_manifest)?;
        report.scaffolded.push(root_manifest_rel);
    }

    let gitignore_rel = PathBuf::from(".gitignore");
    let gitignore_abs = native_dir.join(&gitignore_rel);
    if gitignore_abs.exists() {
        report.unchanged.push(gitignore_rel);
    } else {
        fs::write(&gitignore_abs, &workspace.gitignore)?;
        report.scaffolded.push(gitignore_rel);
    }

    // 2. Compiler-owned `generated/**` files (+ optional `generated/.sdk` symlink).
    let mut expected_generated: BTreeSet<&Path> = workspace
        .generated_files
        .keys()
        .map(PathBuf::as_path)
        .collect();

    let sdk_link_rel = PathBuf::from("generated/.sdk");
    if let Some(sdk_target) = &workspace.sdk_crates_dir {
        let resolved_target = if sdk_target.is_absolute() {
            sdk_target.clone()
        } else {
            let abs = std::env::current_dir()?.join(sdk_target);
            fs::canonicalize(&abs).unwrap_or(abs)
        };
        expected_generated.insert(sdk_link_rel.as_path());
        let sdk_link_abs = native_dir.join(&sdk_link_rel);
        if let Some(parent) = sdk_link_abs.parent() {
            fs::create_dir_all(parent)?;
        }
        let already_matches =
            fs::read_link(&sdk_link_abs).is_ok_and(|existing| existing == resolved_target);
        if already_matches {
            report.unchanged.push(sdk_link_rel.clone());
        } else {
            if let Ok(meta) = fs::symlink_metadata(&sdk_link_abs) {
                if meta.file_type().is_dir() && !meta.file_type().is_symlink() {
                    fs::remove_dir_all(&sdk_link_abs)?;
                } else {
                    remove_symlink_or_file(&sdk_link_abs, &meta)?;
                }
            }
            create_dir_symlink(&resolved_target, &sdk_link_abs)?;
            report.written.push(sdk_link_rel.clone());
        }
    }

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
                remove_symlink_or_file(&path, &meta)?;
                report.removed.push(rel.to_path_buf());
            }
        }
    }

    Ok(has_live_children)
}

fn remove_symlink_or_file(path: &Path, meta: &fs::Metadata) -> Result<(), std::io::Error> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        if meta.file_type().is_symlink_dir() {
            return fs::remove_dir(path);
        }
    }
    let _ = meta;
    fs::remove_file(path)
}

fn create_dir_symlink(target: &Path, link: &Path) -> Result<(), std::io::Error> {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_dir(target, link)
    }
}
