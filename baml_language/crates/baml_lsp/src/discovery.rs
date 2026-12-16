//! Project discovery and disk reads, off the owner thread.
//!
//! The owner never touches the filesystem: it posts a job to the executor
//! that calls the host's [`ProjectFs`] and reports back through
//! [`OwnerEvent::RootsLoaded`] / [`OwnerEvent::FilesReloaded`]. What a
//! package and a workspace *are* lives in `baml_db::workspace`, so the server
//! and `baml check` load the same packages for the same directory.

use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    ffi::OsStr,
    path::{Path, PathBuf},
    sync::Arc,
};

use baml_base::{ClaimedIdentity, Name, SourceRootKind};
use baml_db::{
    project_resolution::{BAML_SRC_DIR, BAML_TOML, BAML_WORKSPACE_TOML, project_source_root},
    workspace::{self, ProjectFiles},
};

use crate::{
    mutation::RootSpec,
    state::{GlobalState, OwnerEvent},
};

/// A package, with the source files it owns. Paths are the host's spelling;
/// the owner canonicalizes nothing here because the folder it passed in was
/// already canonical.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredRoot {
    pub spec: RootSpec,
    pub files: Vec<PathBuf>,
}

/// Something about a project's files that has to change, or looks like a
/// mistake. `baml check` refuses to run or warns; the editor shows it and serves
/// what it can.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct LayoutProblem {
    /// The manifest to show it on. `None` if the problem is about another
    /// file, or one that doesn't exist.
    pub manifest: Option<PathBuf>,
    pub message: String,
    /// Whether `baml check` only warns about it.
    pub is_warning: bool,
}

/// What a folder leads to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Discovery {
    /// In path order.
    pub roots: Vec<DiscoveredRoot>,
    pub problems: Vec<LayoutProblem>,
    /// The folders of dependencies that can't be used. Something appearing
    /// there can change that.
    pub missing: BTreeSet<PathBuf>,
}

/// A discovered root with its file contents read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedRoot {
    pub spec: RootSpec,
    /// On-disk text of every file that was read.
    pub files: Vec<(PathBuf, String)>,
    /// Files deliberately not read because an editor buffer was open for
    /// them when the job started: the buffer is authoritative and disk is
    /// never consulted for an open document. The owner substitutes the
    /// overlay (or, if the buffer closed meanwhile, the database's current
    /// text) so the file stays in the root.
    pub unread: Vec<PathBuf>,
}

/// The host's filesystem, called only from executor jobs.
pub trait ProjectFs: Send + Sync {
    fn read_to_string(&self, path: &Path) -> std::io::Result<String>;

    /// Everything relevant to `folder`; see [`discover`].
    fn discover_roots(&self, folder: &Path) -> Discovery;
}

/// The `Workspace` root spec for a package that declares no name, such as one
/// with only a `baml_src/`, or one minted for a document that lies outside
/// every package.
pub fn workspace_root_spec(path: PathBuf) -> RootSpec {
    RootSpec {
        path,
        kind: SourceRootKind::Workspace,
        self_name: None,
        claim: ClaimedIdentity::default(),
        dependencies: Vec::new(),
    }
}

/// The packages `folder` leads to: the one it is in, those below it, every
/// package of a workspace that it is in or that is below it, and everything
/// these depend on.
///
/// Discovery is lenient where the CLI loader is strict: a package whose
/// manifest has a mistake is still served, as well as the rest of the manifest
/// allows. Refusing to would take the editor down over the very thing it
/// exists to help fix.
pub fn discover(files: &dyn ProjectFiles, folder: &Path) -> Discovery {
    let here = workspace::locate(files, folder);
    // Where this can't look matters only in a workspace, whose loader says so.
    let below = files.project_files_below(folder).files;
    let folders_with = |name: &'static str| {
        below
            .iter()
            .filter(move |path| path.file_name() == Some(OsStr::new(name)))
            .filter_map(|path| path.parent().map(Path::to_path_buf))
    };
    let mut pending: BTreeSet<PathBuf> = here
        .package
        .iter()
        .cloned()
        .chain(folders_with(BAML_TOML))
        .collect();
    // Without a `baml.toml` a `baml_src/` makes a package by itself, but not
    // inside another one.
    let without_manifest: BTreeSet<PathBuf> = below
        .iter()
        .flat_map(|path| path.ancestors().skip(1))
        .filter(|dir| dir.starts_with(folder) && dir.file_name() == Some(OsStr::new(BAML_SRC_DIR)))
        .filter_map(|dir| dir.parent().map(Path::to_path_buf))
        .filter(|root| workspace::locate(files, root).package.as_ref() == Some(root))
        .collect();
    pending.extend(without_manifest);
    let mut problems: BTreeSet<LayoutProblem> = BTreeSet::new();
    let mut add = |problem: workspace::Problem, is_warning: bool| {
        let on_manifest = problem
            .path
            .file_name()
            .is_some_and(|name| name == BAML_TOML || name == BAML_WORKSPACE_TOML)
            && files.is_file(&problem.path);
        problems.insert(LayoutProblem {
            manifest: on_manifest.then_some(problem.path),
            message: problem.message,
            is_warning,
        });
    };

    // A workspace inside another one is a problem of the outer one, which
    // reports it.
    let tops: BTreeSet<PathBuf> = here
        .workspace
        .iter()
        .cloned()
        .chain(folders_with(BAML_WORKSPACE_TOML))
        .collect();
    let tops: Vec<&PathBuf> = tops
        .iter()
        .filter(|top| !top.ancestors().skip(1).any(|above| tops.contains(above)))
        .collect();
    // The packages whose problems the loader of their workspace reports.
    let mut checked: HashSet<PathBuf> = HashSet::new();
    for top in &tops {
        for package in workspace::package_folders(files, top) {
            pending.insert(files.real_path(&package).unwrap_or_else(|| package.clone()));
            checked.insert(package);
        }
        let loaded = workspace::load_workspace(files, top);
        loaded
            .problems
            .into_iter()
            .chain(loaded.dependency_problems)
            .for_each(|problem| add(problem, false));
        loaded
            .warnings
            .into_iter()
            .for_each(|problem| add(problem, true));
    }

    let mut missing: BTreeSet<PathBuf> = BTreeSet::new();
    let mut roots: BTreeMap<PathBuf, DiscoveredRoot> = BTreeMap::new();
    while let Some(root) = pending.pop_first() {
        if roots.contains_key(&root) {
            continue;
        }
        // The loader of a workspace stops at what is wrong with a package
        // itself, before its dependencies.
        let mut dependencies_checked = checked.contains(&root);
        let manifest = match workspace::load_package(files, &root) {
            Ok(package) => Some(package.manifest),
            Err(reported) => {
                dependencies_checked = false;
                if !checked.contains(&root) {
                    reported
                        .0
                        .into_iter()
                        .for_each(|problem| add(problem, false));
                }
                workspace::manifest_as_written(files, &root)
            }
        };
        let mut spec = workspace_root_spec(root.clone());
        if let Some(manifest) = manifest {
            spec.claim = baml_db::manifest::claimed_identity(&manifest);
            spec.self_name = spec.claim.name.as_deref().map(Name::new);
            for (key, dependency) in &manifest.dependencies {
                match workspace::dependency_root(files, &root, key, dependency) {
                    Ok(target) => {
                        pending.insert(target.clone());
                        spec.dependencies.push((Name::new(key), target));
                    }
                    Err(problem) => {
                        missing.extend(workspace::dependency_target(files, &root, key, dependency));
                        if !dependencies_checked {
                            add(problem, false);
                        }
                    }
                }
            }
        }
        if let Some(problem) = workspace::ignored_sources(files, &root) {
            add(problem, true);
        }
        let files = files.package_files(&project_source_root(&root));
        roots.insert(root, DiscoveredRoot { spec, files });
    }
    Discovery {
        roots: roots.into_values().collect(),
        problems: problems.into_iter().collect(),
        missing,
    }
}

/// A filesystem-less host: reads fail with `Unsupported` and discovery finds
/// nothing. Documents are still served from their editor buffers.
#[derive(Debug, Default, Clone, Copy)]
pub struct NoFs;

impl ProjectFs for NoFs {
    fn read_to_string(&self, path: &Path) -> std::io::Result<String> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            format!(
                "no filesystem is attached to this server ({})",
                path.display()
            ),
        ))
    }

    fn discover_roots(&self, _folder: &Path) -> Discovery {
        Discovery::default()
    }
}

/// The real filesystem, for native hosts.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Default, Clone, Copy)]
pub struct NativeFs;

#[cfg(not(target_arch = "wasm32"))]
impl ProjectFiles for NativeFs {
    fn is_file(&self, path: &Path) -> bool {
        workspace::NativeFiles.is_file(path)
    }

    fn is_dir(&self, path: &Path) -> bool {
        workspace::NativeFiles.is_dir(path)
    }

    fn read_to_string(&self, path: &Path) -> std::io::Result<String> {
        workspace::NativeFiles.read_to_string(path)
    }

    fn real_path(&self, path: &Path) -> Option<PathBuf> {
        workspace::NativeFiles.real_path(path)
    }

    fn folders_in(&self, dir: &Path) -> std::io::Result<Vec<PathBuf>> {
        workspace::NativeFiles.folders_in(dir)
    }

    /// An editor may open any folder, so this never descends into folders
    /// that are large and never hold projects, even when no `.gitignore`
    /// names them.
    fn project_files_below(&self, dir: &Path) -> workspace::Walked {
        baml_db::project_files_below(dir, |path| {
            path.file_name()
                .and_then(OsStr::to_str)
                .is_some_and(|name| matches!(name, "node_modules" | "target" | "dist"))
                && path.is_dir()
        })
    }

    fn package_files(&self, dir: &Path) -> Vec<PathBuf> {
        workspace::NativeFiles.package_files(dir)
    }

    fn ignored_package_files(&self, dir: &Path) -> Vec<PathBuf> {
        workspace::NativeFiles.ignored_package_files(dir)
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl ProjectFs for NativeFs {
    fn read_to_string(&self, path: &Path) -> std::io::Result<String> {
        std::fs::read_to_string(path)
    }

    fn discover_roots(&self, folder: &Path) -> Discovery {
        discover(self, folder)
    }
}

/// Read a discovered root's files, skipping documents that are open (their
/// buffers are authoritative). Unreadable files are dropped with a warning:
/// a file the server cannot read is not part of the project.
fn load_root(fs: &dyn ProjectFs, root: DiscoveredRoot, open: &HashSet<PathBuf>) -> LoadedRoot {
    let mut files = Vec::with_capacity(root.files.len());
    let mut unread = Vec::new();
    for path in root.files {
        if open.contains(&path) {
            unread.push(path);
            continue;
        }
        match fs.read_to_string(&path) {
            Ok(text) => files.push((path, text)),
            Err(error) => {
                tracing::warn!(path = %path.display(), %error, "skipping unreadable source file");
            }
        }
    }
    LoadedRoot {
        spec: root.spec,
        files,
        unread,
    }
}

impl GlobalState {
    /// Discover the projects relevant to `folder` on the executor and post
    /// [`OwnerEvent::RootsLoaded`] with their contents. Files that are open
    /// right now are not read (see [`LoadedRoot::unread`]). It replaces a
    /// discovery of `folder` that is still running, whose result may be from
    /// before what this one was started for.
    pub fn spawn_discovery(&mut self, folder: PathBuf) {
        let run = self.start_discovery(&folder);
        let fs = Arc::clone(self.fs());
        let handle = self.handle();
        let open: HashSet<PathBuf> = self.open_documents().keys().cloned().collect();
        self.io_executor().spawn_job(Box::new(move || {
            let Discovery {
                roots,
                problems,
                missing,
            } = fs.discover_roots(&folder);
            let roots = roots
                .into_iter()
                .map(|root| load_root(fs.as_ref(), root, &open))
                .collect();
            handle.post(OwnerEvent::RootsLoaded {
                folder,
                run,
                roots,
                problems,
                missing,
            });
        }));
    }

    /// Re-read `paths` from disk on the executor and post
    /// [`OwnerEvent::FilesReloaded`]: `Some(text)` for a readable file,
    /// `None` for one that no longer exists. Files that exist but cannot be
    /// read are reported neither way (their database text stands).
    pub fn spawn_reload(&self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        let fs = Arc::clone(self.fs());
        let handle = self.handle();
        self.io_executor().spawn_job(Box::new(move || {
            let files = paths
                .into_iter()
                .filter_map(|path| match fs.read_to_string(&path) {
                    Ok(text) => Some((path, Some(text))),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        Some((path, None))
                    }
                    Err(error) => {
                        tracing::warn!(path = %path.display(), %error, "reload failed; keeping the current text");
                        None
                    }
                })
                .collect();
            handle.post(OwnerEvent::FilesReloaded { files });
        }));
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    struct Tree(tempfile::TempDir);

    impl Tree {
        fn new(files: &[(&str, &str)]) -> Self {
            let tree = Self(tempfile::tempdir().unwrap());
            for (path, text) in files {
                let path = tree.at(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            tree
        }

        fn at(&self, path: &str) -> PathBuf {
            let root = self.0.path().canonicalize().unwrap();
            if path.is_empty() {
                root
            } else {
                root.join(path)
            }
        }

        /// The packages `folder` leads to, as `path: files`, and the messages
        /// of the problems.
        fn discover(&self, folder: &str) -> (Vec<String>, Vec<String>) {
            let Discovery {
                roots, problems, ..
            } = NativeFs.discover_roots(&self.at(folder));
            let top = self.at("");
            let within = |path: &Path| {
                path.strip_prefix(&top)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
            };
            let roots = roots
                .iter()
                .map(|root| {
                    let files: Vec<String> = root.files.iter().map(|file| within(file)).collect();
                    format!("{}: {}", within(&root.spec.path), files.join(" "))
                })
                .collect();
            (
                roots,
                problems
                    .into_iter()
                    .map(|problem| problem.message)
                    .collect(),
            )
        }
    }

    fn named(name: &str) -> String {
        format!("[package]\nname = \"{name}\"\n")
    }

    #[test]
    fn a_folder_leads_to_the_package_around_it_and_those_below() {
        let tree = Tree::new(&[
            ("baml.toml", &named("p")),
            ("baml_src/a.baml", ""),
            ("baml_src/nested/b.baml", ""),
            // A file outside the source folder is not one of the package's.
            ("stray.baml", ""),
            // Neither is one of a package inside it.
            ("baml_src/inner/baml.toml", &named("inner")),
            ("baml_src/inner/baml_src/c.baml", ""),
            // A folder with only a `baml_src/` is none of its own in here.
            ("tools/baml_src/d.baml", ""),
            // Skipped folders are never scanned.
            ("node_modules/pkg/baml.toml", &named("pkg")),
            ("node_modules/old/baml_src/e.baml", ""),
        ]);
        let p = ": baml_src/a.baml baml_src/nested/b.baml".to_string();
        assert_eq!(tree.discover("baml_src/nested"), (vec![p.clone()], vec![]));
        assert_eq!(
            tree.discover(""),
            (
                vec![
                    p,
                    "baml_src/inner: baml_src/inner/baml_src/c.baml".to_string()
                ],
                vec![]
            )
        );

        let spec = NativeFs.discover_roots(&tree.at("")).roots.remove(0).spec;
        assert_eq!(
            spec,
            RootSpec {
                self_name: Some(Name::new("p")),
                claim: ClaimedIdentity {
                    name: Some("p".to_owned()),
                    ..ClaimedIdentity::default()
                },
                ..workspace_root_spec(tree.at(""))
            },
        );
    }

    #[test]
    fn a_folder_in_a_workspace_leads_to_all_of_it() {
        let identity = "[package]\nname = \"identity\"\n";
        let tree = Tree::new(&[
            (
                "desk/baml.workspace.toml",
                "[dependencies]\nid = { path = \"packages/identity\" }\n",
            ),
            (
                "desk/apps/bot/baml.toml",
                "[package]\nname = \"bot\"\n[dependencies]\nid = { workspace = true }\nshared = { path = \"../../../shared\" }\n",
            ),
            ("desk/apps/bot/baml_src/main.baml", ""),
            ("desk/packages/identity/baml.toml", identity),
            ("desk/packages/identity/baml_src/user.baml", ""),
            ("shared/baml.toml", &named("shared")),
            ("shared/baml_src/x.baml", ""),
        ]);
        let all = vec![
            "desk/apps/bot: desk/apps/bot/baml_src/main.baml".to_string(),
            "desk/packages/identity: desk/packages/identity/baml_src/user.baml".to_string(),
            "shared: shared/baml_src/x.baml".to_string(),
        ];
        for folder in ["desk", "desk/packages/identity", "desk/apps"] {
            assert_eq!(tree.discover(folder), (all.clone(), vec![]), "{folder}");
        }
        let bot = NativeFs.discover_roots(&tree.at("desk")).roots.remove(0);
        assert_eq!(
            bot.spec.dependencies,
            vec![
                (Name::new("id"), tree.at("desk/packages/identity")),
                (Name::new("shared"), tree.at("shared")),
            ]
        );
    }

    /// `baml check` refuses these projects. The editor shows why and serves
    /// what it can.
    #[test]
    fn mistakes_are_reported_and_everything_readable_is_served() {
        let tree = Tree::new(&[
            ("broken/baml.toml", "[package\nname = broken"),
            ("broken/baml_src/a.baml", ""),
            ("old/baml.toml", "[package]\nname = \"my-app\"\n"),
            ("old/baml_src/a.baml", ""),
            ("unnamed/baml.toml", "[package]\n"),
            ("unnamed/baml_src/a.baml", ""),
        ]);
        let (roots, problems) = tree.discover("broken");
        assert_eq!(roots, vec!["broken: broken/baml_src/a.baml"]);
        assert!(problems[0].contains("failed to parse"), "{problems:?}");

        let (roots, problems) = tree.discover("old");
        assert_eq!(roots, vec!["old: old/baml_src/a.baml"]);
        let [problem] = problems.as_slice() else {
            panic!("{problems:?}");
        };
        assert!(problem.ends_with("name = \"my_app\""), "{problem}");

        let found = NativeFs.discover_roots(&tree.at("unnamed"));
        assert_eq!(found.roots[0].spec.self_name, None);
        assert_eq!(
            found.problems[0].manifest,
            Some(tree.at("unnamed/baml.toml"))
        );
    }

    #[test]
    fn layout_problems_of_a_workspace_are_reported_once() {
        let tree = Tree::new(&[
            ("baml.workspace.toml", ""),
            ("main.baml", ""),
            (
                "apps/bot/baml.toml",
                "[package]\nname = \"bot\"\n[dependencies]\ngone = { path = \"../gone\" }\n",
            ),
            ("apps/bot/baml_src/main.baml", ""),
        ]);
        let found = NativeFs.discover_roots(&tree.at(""));
        assert_eq!(found.roots.len(), 1);
        let problems: Vec<(Option<PathBuf>, bool)> = found
            .problems
            .iter()
            .map(|problem| {
                let stray = problem.message.contains("`main.baml` is in no package");
                (problem.manifest.clone(), stray)
            })
            .collect();
        assert_eq!(
            problems,
            vec![(None, true), (Some(tree.at("apps/bot/baml.toml")), false)]
        );
    }

    #[test]
    fn files_that_are_not_read_are_warnings_on_the_manifest() {
        let tree = Tree::new(&[
            ("baml.workspace.toml", ""),
            ("packages/auth/baml.toml", "[package]\nname = \"auth\"\n"),
            ("packages/auth/baml_src/a.baml", ""),
            ("packages/auth/baml_src/env/b.baml", ""),
            ("packages/auth/extra.baml", ""),
            (".ignore", "env/\n"),
        ]);
        let problems = NativeFs.discover_roots(&tree.at("")).problems;
        assert_eq!(problems.len(), 2, "{problems:?}");
        for problem in &problems {
            assert!(problem.is_warning, "{problem:?}");
            assert_eq!(
                problem.manifest.as_deref(),
                Some(tree.at("packages/auth/baml.toml").as_path())
            );
        }
    }

    #[test]
    fn a_baml_src_without_a_manifest_is_a_package_outside_workspaces() {
        let tree = Tree::new(&[
            ("scratch/a.baml", ""),
            ("old/baml_src/x/a.baml", ""),
            ("notes/a.md", ""),
            ("desk/baml.workspace.toml", ""),
            ("desk/packages/auth/baml_src/a.baml", ""),
        ]);
        let old = vec!["old: old/baml_src/x/a.baml".to_string()];
        for folder in ["old", "old/baml_src/x"] {
            assert_eq!(tree.discover(folder), (old.clone(), vec![]));
        }
        for folder in ["notes", "scratch"] {
            assert_eq!(tree.discover(folder), (vec![], vec![]));
        }
        let (roots, problems) = tree.discover("");
        assert_eq!(roots, old);
        assert!(
            matches!(problems.as_slice(), [problem] if problem.contains("has no `baml.toml`")),
            "{problems:?}"
        );
        assert_eq!(
            NativeFs.discover_roots(&tree.at("old")).roots[0].spec,
            workspace_root_spec(tree.at("old"))
        );
    }
}
