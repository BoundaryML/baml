//! Runs macros ([`baml_macros`]) in executables of their own, which are kept.

use std::{
    cell::OnceCell,
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use anyhow::Context as _;
use baml_db::{
    CheckedWorld, ProjectDatabase, SourceRoot, SourceRootKind,
    baml_compiler2_hir::package::visible_packages,
};
use baml_macros::{Answers, Entry, Host};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

use crate::{
    native_build::{NativeBuildConfig, NativeBuildProfile},
    project_session::CLI_OPT_LEVEL,
    reporter::Reporter,
    rust,
};

mod process;

/// The function that an executable runs.
const MAIN: &str = "_baml_macro_process";

/// The folder in the cache with the packages of the programs. Only one that uses
/// Rust has files in it.
const PACKAGES: &str = "packages";

/// What the name of a folder in the cache starts with in which a program is built.
const BUILD: &str = "build-";

/// How the command line says to build the programs.
#[derive(Clone, Copy, Default)]
struct Options {
    rust: rust::RustOptions,
    is_cross: bool,
}

static OPTIONS: OnceLock<Options> = OnceLock::new();

/// Builds the programs of this command with `rust`. `is_cross` says that the command
/// builds for another machine, so the tools and libraries that the environment names
/// are not for the macros, which run here. A command calls this before it loads a
/// program: it can load several, in many places, and each runs its macros.
pub(crate) fn configure(rust: rust::RustOptions, is_cross: bool) {
    let rust = rust::RustOptions {
        // The macros can be used while the Rust of the program is unfinished.
        strict: false,
        ..rust
    };
    let _ = OPTIONS.set(Options { rust, is_cross });
}

/// Runs the macros of every package in `db`. A macro that fails is reported with
/// the other errors of its file.
pub(crate) fn expand(db: &mut ProjectDatabase) {
    expand_until(db, &AtomicBool::new(false));
}

/// [`expand`], which stops when `is_cancelled`, also in a macro that never ends. The
/// database is then not fit to be used.
pub(crate) fn expand_until(db: &mut ProjectDatabase, is_cancelled: &AtomicBool) {
    baml_macros::expand(db, &mut Processes::new(is_cancelled));
}

/// Runs each program as a process.
struct Processes<'a> {
    /// Made for the first program: most projects use no macro.
    cache: OnceCell<Cache>,
    is_cancelled: &'a AtomicBool,
}

/// Where the programs are kept.
struct Cache {
    folder: PathBuf,
    /// `folder`, when it is deleted with this.
    _temporary: Option<TempDir>,
    compiler: String,
}

impl Cache {
    fn open() -> Self {
        let folder = baml_release::baml_home().join("cache").join("macros");
        // Without a folder to keep the programs in, they are made each time.
        let is_writable = std::fs::create_dir_all(&folder)
            .and_then(|()| tempfile::tempfile_in(&folder))
            .is_ok();
        let temporary = (!is_writable).then(tempfile::tempdir).and_then(Result::ok);
        Self {
            folder: (temporary.as_ref()).map_or(folder, |folder| folder.path().to_path_buf()),
            _temporary: temporary,
            compiler: compiler_id(),
        }
    }
}

struct Program {
    path: PathBuf,
    /// The folder of a program that is not kept, which is deleted with this.
    _folder: Option<TempDir>,
}

impl<'a> Processes<'a> {
    fn new(is_cancelled: &'a AtomicBool) -> Self {
        Self {
            cache: OnceCell::new(),
            is_cancelled,
        }
    }

    fn cache(&self) -> &Path {
        &self.cache.get_or_init(Cache::open).folder
    }

    /// Where the program for `key` is kept.
    fn path(&self, key: &str) -> PathBuf {
        let cache = self.cache.get_or_init(Cache::open);
        let name = hex::encode(Sha256::digest(format!("{} {key}", cache.compiler)));
        (cache.folder).join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
    }
}

impl Host for Processes<'_> {
    type Program = Program;

    /// The program is a package of its own, so that nothing is written into the
    /// folder of the user's.
    fn entry(&self, db: &ProjectDatabase, package: SourceRoot) -> Option<Entry> {
        let folder = db.root_directory(package).as_os_str().as_encoded_bytes();
        let name = &hex::encode(Sha256::digest(folder))[..16];
        Some(Entry {
            folder: self.cache().join(PACKAGES).join(name),
            code: format!(
                "function {MAIN}() -> null {{ ast._serve(root.{}) }}\n",
                baml_macros::MAIN
            ),
        })
    }

    fn kept(&mut self, key: &str) -> Option<Program> {
        let path = self.path(key);
        if !path.is_file() {
            return None;
        }
        // Half a file, or one for another machine, is made again. This runs no
        // macro, so one that stops the program does not get here.
        let ran = process::start(&path, self.cache())
            .map_err(|error| error.to_string())
            .and_then(|child| process::run(child, "[]", self.is_cancelled));
        if !matches!(ran, Ok(Answers { error: None, .. })) && !self.is_stopped() {
            let _ = std::fs::remove_file(&path);
            return None;
        }
        // Programs that nothing has used for long are removed. That this one is
        // used matters only for that, so a failure does not.
        let _ = set_used(&path);
        Some(Program {
            path,
            _folder: None,
        })
    }

    fn build(
        &mut self,
        db: &ProjectDatabase,
        package: SourceRoot,
        world: &CheckedWorld<'_>,
        key: &str,
    ) -> Result<Program, String> {
        let mut folder = tempfile::Builder::new();
        let folder = folder
            .prefix(BUILD)
            .tempdir_in(self.cache())
            .map_err(|error| format!("cannot make a folder: {error}"))?;
        let path = folder
            .path()
            .join(format!("macros{}", std::env::consts::EXE_SUFFIX));
        let has_rust = build(db, package, world, &path).map_err(|error| format!("{error:#}"))?;
        remove_unused(self.cache());
        remove_unused(&self.cache().join(PACKAGES));
        // The key does not cover Rust code. The move is one step, so no other
        // process sees half a program.
        let kept = self.path(key);
        // Windows writes only what is open to write.
        let is_whole = || {
            let mut file = std::fs::OpenOptions::new();
            file.read(true).write(cfg!(windows));
            file.open(&path)?.sync_all()
        };
        if !has_rust
            && is_whole()
                .and_then(|()| std::fs::rename(&path, &kept))
                .is_ok()
        {
            return Ok(Program {
                path: kept,
                _folder: None,
            });
        }
        Ok(Program {
            path,
            _folder: Some(folder),
        })
    }

    fn run(&mut self, program: &Program, folder: &Path, requests: &str) -> Result<Answers, String> {
        let child = process::start(&program.path, folder)
            .map_err(|error| format!("cannot start {}: {error}", program.path.display()))?;
        process::run(child, requests, self.is_cancelled)
    }

    fn is_stopped(&self) -> bool {
        self.is_cancelled.load(Ordering::Relaxed)
    }
}

/// What says which build of the compiler this is: another one can make another
/// program.
fn compiler_id() -> String {
    let Ok(path) = std::env::current_exe() else {
        return String::new();
    };
    let meta = path.metadata().ok();
    let modified = meta
        .as_ref()
        .and_then(|meta| meta.modified().ok()?.duration_since(UNIX_EPOCH).ok())
        .unwrap_or_default();
    let len = meta.map_or(0, |meta| meta.len());
    format!("{} {len} {}", path.display(), modified.as_nanos())
}

/// Says that the file or folder at `path` is used now.
fn set_used(path: &Path) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new();
    // Not to write: Linux does not run a file that is open for that.
    file.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_WRITE_ATTRIBUTES, and FILE_FLAG_BACKUP_SEMANTICS to open a folder.
        file.access_mode(0x100).custom_flags(0x0200_0000);
    }
    file.open(path)?.set_modified(SystemTime::now())
}

/// Removes what no command has used for two weeks from the cache at `folder`, and
/// what a build that was killed left there after a day. A file that cannot be
/// removed stays.
fn remove_unused(folder: &Path) {
    const DAY: Duration = Duration::from_hours(24);
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let is_build = (entry.file_name().as_encoded_bytes()).starts_with(BUILD.as_bytes());
        let kept = if is_build { DAY } else { 14 * DAY };
        let is_old = entry
            .metadata()
            .and_then(|meta| meta.modified())
            .is_ok_and(|time| time.elapsed().is_ok_and(|age| age > kept));
        if is_old && entry.file_name() != PACKAGES {
            let path = entry.path();
            let _ = if path.is_dir() {
                std::fs::remove_dir_all(path)
            } else {
                std::fs::remove_file(path)
            };
        }
    }
}

/// Compiles the package at `root` to an executable at `output`. Returns whether it
/// has Rust code of the user's.
fn build(
    db: &ProjectDatabase,
    root: SourceRoot,
    world: &CheckedWorld<'_>,
    output: &Path,
) -> anyhow::Result<bool> {
    let mut linked = world.compile_linked_mir(baml_bcu::mir::OptLevel::Zero)?;
    let callables = crate::pack_command::collect_native_callables(&linked);
    let main = crate::pack_command::find_native_callable(&callables, MAIN)?
        .ok_or_else(|| anyhow::anyhow!("`{MAIN}` was not compiled"))?;
    let roots = baml_cranelift::CompileRoots {
        funcs: vec![main.func_id],
        types: Vec::new(),
        globals: Vec::new(),
    };
    let has_rust = baml_native_plan::reach::analyze_program(&linked, &roots)
        .user_rust_packages()
        .next()
        .is_some();
    if has_rust {
        write_manifest(db, root)?;
        start_rust(db, root)?;
    }
    crate::native_build::optimize_for_roots(&mut linked, &roots, CLI_OPT_LEVEL);
    let mode = baml_cranelift::PackMode::Single {
        func: main.func_id,
        display_name: main.display_name,
    };
    let target_triple = crate::native_link::host_target_triple();
    let Options { rust, is_cross } = OPTIONS.get().copied().unwrap_or_default();
    crate::native_build::build_native_artifact(
        db,
        root,
        &linked,
        &roots,
        Some(&mode),
        output,
        crate::native_link::NativeOutputKind::Executable,
        &NativeBuildConfig {
            target_triple: &target_triple,
            profile: NativeBuildProfile::Dev,
            opt_level: CLI_OPT_LEVEL,
            runtime_lib: None,
            std_lib_dir: None,
            rust,
            for_macros: true,
            ignore_env: is_cross,
            reporter: &Reporter::quiet(),
        },
    )?;
    Ok(has_rust)
}

/// Makes the package at `root` one on disk. The Rust of the packages that it uses
/// is then compiled as for any project that uses them: in its folder, not in theirs.
fn write_manifest(db: &ProjectDatabase, root: SourceRoot) -> anyhow::Result<()> {
    let folder = db.root_directory(root);
    let mut dependencies = toml::Table::new();
    for edge in root.dependencies(db) {
        if edge.root.kind(db) == SourceRootKind::Stdlib {
            continue;
        }
        let path = db.root_directory(edge.root).to_string_lossy().into_owned();
        let source = toml::Table::from_iter([("path".to_string(), path.into())]);
        dependencies.insert(edge.name.to_string(), source.into());
    }
    let mut manifest = toml::toml! {
        [package]
        name = "macro_program"
    };
    manifest.insert("dependencies".to_string(), dependencies.into());
    std::fs::create_dir_all(folder)
        .and_then(|()| std::fs::write(folder.join("baml.toml"), manifest.to_string()))
        .and_then(|()| match users_lockfile(db, root) {
            Some(path) => std::fs::copy(path, folder.join("Cargo.lock")).map(drop),
            None => Ok(()),
        })
        // What nothing has used for long is removed.
        .and_then(|()| set_used(folder))
        .with_context(|| format!("cannot write to {}", folder.display()))
}

/// The `Cargo.lock` with the versions that the user has for the Rust libraries of the
/// package whose macros are in the program at `root`: its own, or that of a project
/// which uses it.
fn users_lockfile(db: &ProjectDatabase, root: SourceRoot) -> Option<PathBuf> {
    let used = root.dependencies(db);
    let own = used.iter().map(|edge| edge.root);
    let all = db.source_roots();
    let users = (all.into_iter()).filter(|other| {
        let visible = visible_packages(db, *other);
        *other != root && (used.iter()).any(|edge| visible.contains(&edge.root))
    });
    own.chain(users)
        .filter(|package| package.kind(db) == SourceRootKind::Workspace)
        .map(|package| rust::home_of(db, package).dir.join("Cargo.lock"))
        .find(|path| path.is_file())
}

/// Creates the Rust files of the user's packages that `root` depends on and that
/// have none yet. `baml check` creates them when there are no errors, and until
/// their Rust is written the macros that need it fail.
fn start_rust(db: &ProjectDatabase, root: SourceRoot) -> anyhow::Result<()> {
    for edge in root.dependencies(db) {
        let is_new = !db.root_directory(edge.root).join("Cargo.toml").exists();
        if edge.root.kind(db) == SourceRootKind::Workspace && is_new {
            rust::sync_all(db, &[edge.root], &rust::home_of(db, edge.root))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_session::ProjectSession;

    #[test]
    fn a_project_without_macros_does_not_touch_the_cache() {
        let project = tempfile::tempdir().unwrap();
        let source = project.path().join("baml_src");
        std::fs::create_dir(&source).unwrap();
        std::fs::write(source.join("main.baml"), "function main() -> int { 1 }\n").unwrap();
        let session = ProjectSession::open(Some(project.path()), None, "baml check").unwrap();
        let mut db = session.db;
        let is_cancelled = AtomicBool::new(false);
        let mut processes = Processes::new(&is_cancelled);
        baml_macros::expand(&mut db, &mut processes);
        assert!(processes.cache.get().is_none());
    }
}
