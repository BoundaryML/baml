use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use baml_db::{ProjectDatabase, SourceRootSpec, baml_compiler_diagnostics::Severity};
use baml_sdkgen_types::{GeneratedOutputFile, SymbolPool, write_generated_output};

pub mod cpp;
pub mod csharp;
pub mod go;
pub mod java;
pub mod python_pydantic2;
pub mod rust;
pub mod swift;
pub mod typescript;
pub mod typescript_web;

pub struct CodegenCtx {
    pub fixtures_root: PathBuf,
    pub crate_dir: PathBuf,
}

impl CodegenCtx {
    pub fn new(sdk_tests_root: &Path, generator: &str) -> Self {
        let fixtures_root = sdk_tests_root.join("fixtures");
        let crate_dir = sdk_tests_root.join("crates").join(generator);
        assert!(
            fixtures_root.is_dir(),
            "no fixtures corpus at {} — is {} an sdk_tests root?",
            fixtures_root.display(),
            sdk_tests_root.display()
        );
        assert!(
            crate_dir.is_dir(),
            "no `{generator}` generator crate at {}",
            crate_dir.display()
        );
        Self {
            fixtures_root,
            crate_dir,
        }
    }
}

pub(crate) fn write_codegen_output<C>(
    output_directory: &Path,
    output: impl IntoIterator<Item = (PathBuf, C)>,
    fixture: &str,
) where
    C: AsRef<[u8]>,
{
    if let Err(error) = install(output_directory, output) {
        panic!(
            "fixture `{fixture}`: failed to install generated output in {}: {error}",
            output_directory.display()
        );
    }
}

fn install<C>(
    output_directory: &Path,
    output: impl IntoIterator<Item = (PathBuf, C)>,
) -> Result<(), baml_sdkgen_types::OutputWriterError>
where
    C: AsRef<[u8]>,
{
    let files = output
        .into_iter()
        .map(|(relative_path, contents)| {
            GeneratedOutputFile::new(relative_path, contents.as_ref().to_vec())
        })
        .collect();
    write_generated_output(output_directory, files).map(|_| ())
}

pub type UserBamlFile = (PathBuf, String);

pub struct LoadedFixture {
    pub baml_src: PathBuf,
    pub pool: SymbolPool,
    pub user_baml_files: Vec<UserBamlFile>,
    pub baml_bytecode: Vec<u8>,
}

pub fn load_fixture(fixtures_root: &Path, fixture: &str) -> LoadedFixture {
    let baml_src = fixtures_root.join(fixture).join("baml_src");
    let canonical = fs::canonicalize(&baml_src)
        .unwrap_or_else(|_| panic!("baml_src not found at {}", baml_src.display()));

    let mut db = ProjectDatabase::new();
    db.ensure_stdlib_sources();
    let root = db
        .add_source_root(SourceRootSpec::new(
            canonical.clone(),
            baml_db::SourceRootKind::Workspace,
        ))
        .unwrap_or_else(|e| panic!("fixture `{fixture}`: cannot add workspace root: {e}"));
    let baml_files = baml_db::discover_baml_files(&canonical);
    assert!(
        !baml_files.is_empty(),
        "fixture `{fixture}`: no .baml files under {}",
        canonical.display()
    );
    for file_path in &baml_files {
        let content = fs::read_to_string(file_path)
            .unwrap_or_else(|_| panic!("failed to read {}", file_path.display()));
        db.add_or_update_file_in(root, file_path, &content).unwrap();
    }

    let source_files = db.workspace_files();
    let diagnostics = baml_db::collect_diagnostics(&db);
    let errors: Vec<_> = diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    if !errors.is_empty() {
        let messages: Vec<String> = errors.iter().map(|d| format!("{d:?}")).collect();
        panic!(
            "fixture `{fixture}`: baml_src has compile errors:\n{}",
            messages.join("\n")
        );
    }

    let pool = baml_ide::build_symbol_pool(&db, root);
    let program = db
        .get_bytecode(root)
        .unwrap_or_else(|e| panic!("fixture `{fixture}`: bytecode compilation failed: {e:?}"));
    let baml_bytecode = baml_artifact::encode(baml_artifact::ArtifactKind::Program, &program)
        .unwrap_or_else(|e| panic!("fixture `{fixture}`: bytecode serialization failed: {e}"));
    let user_baml_files: Vec<UserBamlFile> = source_files
        .iter()
        .map(|sf| {
            let path = db.file_location(*sf);
            let rel = path.strip_prefix(&canonical).unwrap_or(path).to_path_buf();
            (rel, sf.text(&db).to_string())
        })
        .collect();

    LoadedFixture {
        baml_src: canonical,
        pool,
        user_baml_files,
        baml_bytecode,
    }
}

pub fn symlink_customizable(customizable_dir: &Path, dst_dir: &Path) {
    for entry in fs::read_dir(customizable_dir).unwrap() {
        let entry = entry.unwrap();
        let src = entry.path();
        let file_name = entry.file_name();
        let dst = dst_dir.join(&file_name);

        if src.is_dir() {
            fs::create_dir_all(&dst).unwrap_or_else(|e| {
                panic!(
                    "Failed to create {} for customizable overlay: {e}",
                    dst.display()
                )
            });
            symlink_customizable(&src, &dst);
            continue;
        }
        if !src.is_file() {
            continue;
        }
        if dst.exists() || dst.symlink_metadata().is_ok() {
            let _ = fs::remove_file(&dst);
        }
        #[cfg(unix)]
        let symlink_result = std::os::unix::fs::symlink(&src, &dst);
        #[cfg(windows)]
        let symlink_result = std::os::windows::fs::symlink_file(&src, &dst);
        if symlink_result.is_err() {
            fs::copy(&src, &dst).unwrap_or_else(|e| {
                panic!(
                    "Failed to symlink or copy {} from {}: {e}",
                    file_name.to_string_lossy(),
                    src.display()
                )
            });
        }
    }
}

pub struct Overlay {
    root: PathBuf,
    manifest: PathBuf,
    entries: BTreeMap<String, Entry>,
}

enum Entry {
    Link(PathBuf),
    Content(Vec<u8>),
}

const OVERLAY_MANIFEST: &str = ".baml-overlay";

impl Overlay {
    pub fn new(fixture_root: &Path) -> Self {
        Self {
            root: fixture_root.join("generated"),
            manifest: fixture_root.join(OVERLAY_MANIFEST),
            entries: BTreeMap::new(),
        }
    }

    pub fn file(&mut self, relative: impl AsRef<Path>, contents: impl Into<Vec<u8>>) {
        self.insert(relative.as_ref(), Entry::Content(contents.into()));
    }

    pub fn link_tree(&mut self, source: &Path, prefix: impl AsRef<Path>) {
        for (relative, path) in tree_files(source) {
            self.insert(&prefix.as_ref().join(relative), Entry::Link(path));
        }
    }

    pub fn copy_tree(&mut self, source: &Path, prefix: impl AsRef<Path>) {
        for (relative, path) in tree_files(source) {
            let contents = fs::read(&path)
                .unwrap_or_else(|error| panic!("failed to read {}: {error}", path.display()));
            self.insert(&prefix.as_ref().join(relative), Entry::Content(contents));
        }
    }

    pub fn rewrite_content(&mut self, rewrite: impl Fn(&str, &[u8]) -> Option<Vec<u8>>) {
        for (relative, entry) in &mut self.entries {
            if let Entry::Content(contents) = entry {
                if let Some(rewritten) = rewrite(relative, contents) {
                    *contents = rewritten;
                }
            }
        }
    }

    pub fn any_path_ends_with(&self, suffix: &str) -> bool {
        self.entries.keys().any(|path| path.ends_with(suffix))
    }

    pub fn install(self) {
        let previous = self.previous();

        self.write_manifest(
            previous
                .iter()
                .map(String::as_str)
                .chain(self.entries.keys().map(String::as_str)),
        );

        for stale in previous
            .iter()
            .filter(|path| !self.entries.contains_key(path.as_str()))
        {
            let path = self.root.join(stale);
            if fs::symlink_metadata(&path).is_ok() {
                fs::remove_file(&path).unwrap_or_else(|error| {
                    panic!("failed to remove stale overlay {}: {error}", path.display())
                });
            }
            prune_empty_parents(&self.root, &path);
        }

        for (relative, entry) in &self.entries {
            let path = self.root.join(relative);
            if entry.matches(&path) {
                continue;
            }
            let parent = path
                .parent()
                .unwrap_or_else(|| unreachable!("an overlay path always has a parent"));
            fs::create_dir_all(parent)
                .unwrap_or_else(|error| panic!("failed to create {}: {error}", parent.display()));
            entry.materialize(&path);
        }

        self.write_manifest(self.entries.keys().map(String::as_str));
    }

    fn previous(&self) -> Vec<String> {
        match fs::read_to_string(&self.manifest) {
            Ok(listing) => listing
                .lines()
                .filter(|line| !line.is_empty())
                .map(str::to_string)
                .collect(),
            Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
            Err(error) => panic!(
                "failed to read overlay manifest {}: {error}",
                self.manifest.display()
            ),
        }
    }

    fn write_manifest<'a>(&self, paths: impl Iterator<Item = &'a str>) {
        let listing = paths
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        write_if_changed(
            &self.manifest,
            format!("{}\n", listing.join("\n")).as_bytes(),
        );
    }

    fn insert(&mut self, relative: &Path, entry: Entry) {
        let key = relative
            .to_str()
            .unwrap_or_else(|| panic!("overlay path is not UTF-8: {}", relative.display()))
            .replace('\\', "/");
        let clash = self.entries.insert(key.clone(), entry);
        assert!(clash.is_none(), "two overlay entries claim `{key}`");
    }
}

impl Entry {
    fn matches(&self, path: &Path) -> bool {
        match self {
            Self::Link(source) => {
                fs::read_link(path).is_ok_and(|target| target == *source)
                    || matches_content_of(path, source)
            }
            Self::Content(contents) => {
                fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
                    && fs::read(path).is_ok_and(|found| found == *contents)
            }
        }
    }

    fn materialize(&self, path: &Path) {
        if fs::symlink_metadata(path).is_ok() {
            let _ = fs::remove_file(path);
        }
        match self {
            Self::Link(source) => {
                #[cfg(unix)]
                let linked = std::os::unix::fs::symlink(source, path);
                #[cfg(windows)]
                let linked = std::os::windows::fs::symlink_file(source, path);
                if linked.is_err() {
                    fs::copy(source, path).unwrap_or_else(|error| {
                        panic!(
                            "failed to link or copy {} to {}: {error}",
                            source.display(),
                            path.display()
                        )
                    });
                }
            }
            Self::Content(contents) => fs::write(path, contents)
                .unwrap_or_else(|error| panic!("failed to write {}: {error}", path.display())),
        }
    }
}

fn matches_content_of(path: &Path, source: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|meta| meta.is_file())
        && match (fs::read(path), fs::read(source)) {
            (Ok(found), Ok(expected)) => found == expected,
            _ => false,
        }
}

fn tree_files(dir: &Path) -> Vec<(PathBuf, PathBuf)> {
    let mut found = Vec::new();
    collect_tree_files(dir, Path::new(""), &mut found);
    found.sort();
    found
}

fn collect_tree_files(dir: &Path, prefix: &Path, out: &mut Vec<(PathBuf, PathBuf)>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return,
        Err(error) => panic!("failed to read overlay source {}: {error}", dir.display()),
    };
    for entry in entries {
        let entry = entry.unwrap_or_else(|error| {
            panic!("failed to read an entry of {}: {error}", dir.display())
        });
        let path = entry.path();
        let relative = prefix.join(entry.file_name());
        if path.is_dir() {
            collect_tree_files(&path, &relative, out);
        } else if path.is_file() {
            out.push((relative, path));
        }
    }
}

fn prune_empty_parents(root: &Path, removed: &Path) {
    let mut parent = removed.parent();
    while let Some(dir) = parent {
        if dir == root || !dir.starts_with(root) {
            return;
        }
        if fs::remove_dir(dir).is_err() {
            return;
        }
        parent = dir.parent();
    }
}

pub fn write_if_changed(path: &Path, contents: &[u8]) {
    if fs::read(path).is_ok_and(|found| found == contents) {
        return;
    }
    fs::write(path, contents)
        .unwrap_or_else(|error| panic!("failed to write {}: {error}", path.display()));
}
