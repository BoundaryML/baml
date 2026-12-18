//! File discovery utilities.

use std::{
    collections::HashSet,
    ffi::OsStr,
    path::{Path, PathBuf},
};

use baml_project_root::BAML_TOML;
use ignore::WalkBuilder;

/// Discover the BAML files of the package at `root`. A folder inside it that
/// has its own `baml.toml` is another package, so nothing in it is returned.
///
/// Standard ignore files and hidden entries are respected, directory links are
/// followed, and individual traversal errors are skipped. The returned paths
/// are sorted for deterministic ordering.
pub fn discover_baml_files(root: &Path) -> Vec<PathBuf> {
    let mut builder = walker(root);
    stop_at_packages(&mut builder);
    collect_baml_files(&builder)
}

/// Discover every BAML file below `dir`, whichever package it belongs to.
/// Walks like [`discover_baml_files`] otherwise.
pub fn discover_baml_files_in_tree(dir: &Path) -> Vec<PathBuf> {
    collect_baml_files(&walker(dir))
}

/// Discover every Rust file of the package whose source folder is `root`.
/// Walks like [`discover_baml_files`].
pub fn discover_rust_files(root: &Path) -> Vec<PathBuf> {
    let mut builder = walker(root);
    stop_at_packages(&mut builder);
    collect_files(&builder, is_rust_file)
}

/// Discover every Rust file below `dir`, whichever package it belongs to.
/// Walks like [`discover_baml_files`] otherwise.
pub fn discover_rust_files_in_tree(dir: &Path) -> Vec<PathBuf> {
    collect_files(&walker(dir), is_rust_file)
}

pub fn is_rust_file(path: &Path) -> bool {
    path.extension() == Some(OsStr::new("rs"))
}

/// The BAML files that [`discover_baml_files`] leaves out of `root` only because
/// of an ignore file. Hidden ones are not among them.
pub fn ignored_baml_files(root: &Path) -> Vec<PathBuf> {
    let mut builder = walker(root);
    builder.standard_filters(false).hidden(true);
    stop_at_packages(&mut builder);
    let read: HashSet<PathBuf> = discover_baml_files(root).into_iter().collect();
    let mut files = collect_baml_files(&builder);
    files.retain(|file| !read.contains(file));
    files
}

/// Leave out every folder with its own `baml.toml`.
fn stop_at_packages(builder: &mut WalkBuilder) {
    builder.filter_entry(|entry| {
        entry.depth() == 0 || !entry.path().is_dir() || !entry.path().join(BAML_TOML).is_file()
    });
}

/// Every file below `dir` that the layout of a project depends on, without
/// looking in folders called like one of `skip`. Walks like
/// [`discover_baml_files`], except that links to folders are not followed (what
/// they lead to is checked where it is) and that errors are returned.
#[cfg(not(target_arch = "wasm32"))]
pub fn project_files_below(dir: &Path, skip: &'static [&'static str]) -> crate::workspace::Walked {
    let mut builder = walker(dir);
    builder.follow_links(false).filter_entry(move |entry| {
        let is_skipped = skip.iter().any(|name| entry.file_name() == *name);
        entry.depth() == 0 || !is_skipped || !entry.path().is_dir()
    });
    walked(dir, &builder, |entry| {
        crate::workspace::is_project_file(entry.path()) && entry.path().is_file()
    })
}

/// Cargo's build folder in a package's Rust, which is no part of its source.
#[cfg(not(target_arch = "wasm32"))]
const NATIVE_BUILD_DIR: [&str; 2] = ["baml_native", "target"];

/// Every file of the package at `root`, for a tool that sends the package
/// whole, as a publish does: whatever is there, and not only what a compiler
/// reads. Standard ignore files and hidden entries are respected and a folder
/// with its own `baml.toml` is another package, as in [`discover_baml_files`].
///
/// Unlike it, errors are returned, since a file that went missing unseen
/// would be sent as absent; and no link is followed. A link is returned as it
/// is, for the caller to refuse or read: what it leads to may be outside the
/// package.
#[cfg(not(target_arch = "wasm32"))]
pub fn package_files(root: &Path) -> crate::workspace::Walked {
    let mut builder = walker(root);
    builder.follow_links(false).filter_entry(|entry| {
        let path = entry.path();
        let is_build_dir = entry.depth() == NATIVE_BUILD_DIR.len()
            && path.ends_with(NATIVE_BUILD_DIR.iter().collect::<PathBuf>());
        entry.depth() == 0 || !path.is_dir() || !(is_build_dir || path.join(BAML_TOML).is_file())
    });
    walked(root, &builder, |entry| {
        entry.file_type().is_some_and(|kind| !kind.is_dir())
    })
}

/// The entries of `builder`'s walk below `dir` that are `wanted`, and where it
/// could not look.
#[cfg(not(target_arch = "wasm32"))]
fn walked(
    dir: &Path,
    builder: &WalkBuilder,
    wanted: impl Fn(&ignore::DirEntry) -> bool,
) -> crate::workspace::Walked {
    let mut walked = crate::workspace::Walked::default();
    for entry in builder.build() {
        match entry {
            Ok(entry) => {
                if wanted(&entry) {
                    walked.files.push(entry.into_path());
                }
            }
            // Deleted while the walk was running.
            Err(error)
                if error
                    .io_error()
                    .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound) => {}
            Err(error) => {
                let place = match &error {
                    ignore::Error::WithPath { path, .. } => path.clone(),
                    ignore::Error::WithDepth { err, .. } => match &**err {
                        ignore::Error::WithPath { path, .. } => path.clone(),
                        _ => dir.to_path_buf(),
                    },
                    _ => dir.to_path_buf(),
                };
                walked.unreadable.push((place, error.to_string()));
            }
        }
    }
    walked.files.sort();
    walked
}

fn walker(root: &Path) -> WalkBuilder {
    let mut builder = WalkBuilder::new(root);
    builder.standard_filters(true).follow_links(true);
    builder
}

fn collect_baml_files(builder: &WalkBuilder) -> Vec<PathBuf> {
    collect_files(builder, |path| path.extension() == Some(OsStr::new("baml")))
}

fn collect_files(builder: &WalkBuilder, wanted: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = builder
        .build()
        .filter_map(Result::ok)
        .filter(|entry| wanted(entry.path()) && entry.path().is_file())
        .map(ignore::DirEntry::into_path)
        .collect();
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use std::{fs, io, path::Path};

    use super::*;

    fn write(path: &Path) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "// test\n").unwrap();
    }

    #[test]
    fn discovers_baml_files_in_deterministic_order() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let nested = root.join("nested/a.baml");
        let top_level = root.join("z.baml");
        write(&top_level);
        write(&nested);
        write(&root.join("not-baml.txt"));

        assert_eq!(discover_baml_files(root), vec![nested, top_level]);
    }

    #[test]
    fn ignored_files_are_known_and_hidden_ones_are_not() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        for file in ["main.baml", "env/a.baml", ".env/b.baml", "inner/c.baml"] {
            write(&root.join(file));
        }
        fs::write(root.join("inner/baml.toml"), "").unwrap();
        fs::write(root.join(".ignore"), "env/\n").unwrap();
        assert_eq!(discover_baml_files(root), [root.join("main.baml")]);
        assert_eq!(ignored_baml_files(root), [root.join("env/a.baml")]);
    }

    #[test]
    fn stops_at_a_folder_with_its_own_manifest() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let main = root.join("main.baml");
        let own = root.join("packages/own.baml");
        let inner = root.join("packages/inner/a/inner.baml");
        for path in [&main, &own, &inner] {
            write(path);
        }
        fs::write(root.join("baml.toml"), "").unwrap();
        fs::write(root.join("packages/inner/baml.toml"), "").unwrap();

        assert_eq!(discover_baml_files(root), vec![main.clone(), own.clone()]);
        assert_eq!(
            discover_baml_files(&root.join("packages/inner")),
            vec![inner.clone()]
        );
        assert_eq!(discover_baml_files_in_tree(root), vec![main, inner, own]);
    }

    #[test]
    fn respects_standard_ignores_and_gitignore_negation() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join(".git")).unwrap();
        fs::write(
            root.join(".gitignore"),
            concat!(
                "node_modules/\n",
                "target/\n",
                "generated/*\n",
                "!generated/keep.baml\n",
                "!main.baml\n",
            ),
        )
        .unwrap();
        fs::write(root.join(".ignore"), "local/\n").unwrap();

        let main = root.join("main.baml");
        let kept = root.join("generated/keep.baml");
        for path in [
            &main,
            &kept,
            &root.join(".hidden/hidden.baml"),
            &root.join("generated/drop.baml"),
            &root.join("local/ignored.baml"),
            &root.join("node_modules/pkg/ignored.baml"),
            &root.join("target/debug/ignored.baml"),
        ] {
            write(path);
        }

        assert_eq!(discover_baml_files(root), vec![kept, main]);
    }

    #[test]
    fn applies_gitignore_in_a_jj_repository() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        fs::create_dir(root.join(".jj")).unwrap();
        fs::write(root.join(".gitignore"), "ignored/\n!main.baml\n").unwrap();

        let main = root.join("main.baml");
        write(&main);
        write(&root.join("ignored/ignored.baml"));

        assert_eq!(discover_baml_files(root), vec![main]);
    }

    #[test]
    fn missing_roots_are_empty() {
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("missing");

        assert!(discover_baml_files(&missing).is_empty());
    }

    #[cfg(any(unix, windows))]
    fn link_directory(original: &Path, link: &Path) -> io::Result<()> {
        #[cfg(unix)]
        return std::os::unix::fs::symlink(original, link);

        #[cfg(windows)]
        return std::os::windows::fs::symlink_dir(original, link);
    }

    #[test]
    #[cfg(any(unix, windows))]
    fn follows_linked_directories() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        let outside = temp.path().join("outside");
        fs::create_dir(&root).unwrap();
        write(&root.join("main.baml"));
        write(&outside.join("linked.baml"));

        if let Err(error) = link_directory(&outside, &root.join("linked")) {
            #[cfg(windows)]
            if error.raw_os_error() == Some(1314) {
                // Windows requires Developer Mode or symlink privileges.
                return;
            }
            panic!("failed to create directory link: {error}");
        }

        assert_eq!(
            discover_baml_files(&root),
            vec![root.join("linked/linked.baml"), root.join("main.baml")]
        );
    }

    #[test]
    #[cfg(any(unix, windows))]
    fn skips_link_errors_and_keeps_discovered_files() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("root");
        let main = root.join("main.baml");
        write(&main);

        if let Err(error) = link_directory(&root, &root.join("loop")) {
            #[cfg(windows)]
            if error.raw_os_error() == Some(1314) {
                // Windows requires Developer Mode or symlink privileges.
                return;
            }
            panic!("failed to create directory loop: {error}");
        }

        assert_eq!(discover_baml_files(&root), vec![main]);
    }
}
