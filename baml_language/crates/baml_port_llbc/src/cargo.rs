//! Translates a Cargo workspace and every crate it depends on into one LLBC crate.
//!
//! Each crate is translated as a local crate, so all of them get the same MIR and
//! all of their bodies; the versions are the ones `Cargo.lock` pins. The
//! members the port is of are translated with their unit tests, the rest
//! without, and a crate that stays in Rust whole is not translated: the
//! translations of the crates that use it declare what they use of it.
//!
//! One build of the workspace, with Charon's driver as the compiler, compiles
//! every crate for its metadata and records how; `cargo` keeps what is still
//! current from one port to the next. The driver is run again, as recorded,
//! for each crate to translate that has no translation yet, so a crate is
//! translated once, whichever crates are translated beside it.
//!
//! Which crates those are can depend on the translations: `--max-depth` goes
//! by what ported code names (see `Unit::depth`). So a crate is translated
//! when the build has compiled it and a translation is found to name it, the
//! members first, while the build compiles the rest (see [`translate`]).
//!
//! The crate the translations merge into is kept too (see [`Kept`]): a port
//! whose build leaves every translation as it was reads that one.

use anyhow::{Context, Result, bail};
use cargo_metadata::{
    Artifact, DependencyKind, Message, Metadata, MetadataCommand, Package, PackageId, Target,
};
use charon_lib::ast::{
    AstVisitable, File, FileId, FileName, FunSource, GenericArgs, IndexVec, ItemId, Name, PathElem,
    TraitDeclId, TranslatedCrate,
};
use charon_lib::errors::ErrorCtx;
use charon_lib::export::CrateData;
use charon_lib::formatter::IntoFormatter;
use charon_lib::options::{CliOpts, SerializationFormat, TranslateOptions};
use charon_lib::pretty::Pretty;
use charon_lib::transform::add_missing_info::compute_short_names;
use charon_lib::transform::ctx::{TransformCtx, TransformPass};
use charon_lib::transform::simplify_output::{remove_unused_clauses, unbind_item_vars};
use clap::Parser;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Sender;

use crate::Stages;
use crate::kept::{self, Kept, Part};
use crate::merge::{self, Counts, LeftOut};
use crate::patch::ScriptCfgs;
use crate::prune::{self, Outline};
use crate::units::{self, Unit, units};

/// Options for every translation.
const CHARON_FLAGS: &[&str] = &[
    "--mir",
    "elaborated",
    "--reconstruct-matches",
    "--reconstruct-fallible-operations",
    "--reconstruct-panic-calls",
    "--reconstruct-asserts",
    "--resugar-drops",
    "--hide-marker-traits",
    "--hide-allocator",
    "--treat-box-as-builtin",
    "--inline-anon-consts",
    "--erase-body-lifetimes",
    "--no-code-duplication",
];

/// Options that only fit a whole program. A crate that calls a function of
/// another does not see which bounds the function's body uses, so if each
/// crate left out the unused ones, caller and callee would number the rest
/// differently. `--unbind-item-vars` is for merged output only (see `charon`'s
/// `options_for_merging`).
const WHOLE_PROGRAM_FLAGS: &[&str] = &[
    "--remove-unused-self-clauses",
    "--remove-unused-clauses",
    "--unbind-item-vars",
];

/// Extra options for a translation whose output is merged.
const PER_CRATE_FLAGS: &[&str] = &["--translate-all-methods", "--format", "postcard"];

#[derive(Parser)]
struct Opts {
    #[command(flatten)]
    charon: CliOpts,
}

fn charon_options<'a>(flags: impl IntoIterator<Item = &'a str>) -> CliOpts {
    Opts::parse_from(std::iter::once("charon").chain(flags)).charon
}

/// Merges the crates, then does what `WHOLE_PROGRAM_FLAGS` ask for.
fn merge(
    krates: Vec<CrateData>,
    name: String,
    left_out: &[LeftOut],
    stages: &mut Stages,
) -> CrateData {
    let mut all = merge::concatenate(krates);
    keep_overrides(&mut all.data.translated);
    let mut merged = all.link(name, left_out);
    stages.part("link");
    let mut errors = ErrorCtx::new();
    let whole = charon_options(single_crate_flags());
    let mut ctx = TransformCtx {
        options: TranslateOptions::new(&mut errors, &whole),
        translated: merged.translated,
        errors: RefCell::new(errors),
    };
    compute_short_names::Transform.transform_ctx(&mut ctx);
    remove_unused_clauses::Transform.transform_ctx(&mut ctx);
    unbind_item_vars::Check.transform_ctx(&mut ctx);
    merged.translated = ctx.translated;
    merged
}

/// The flags for a single-file `charon rustc` run, whose output is not merged.
pub(crate) fn single_crate_flags() -> impl Iterator<Item = &'static str> {
    CHARON_FLAGS.iter().chain(WHOLE_PROGRAM_FLAGS).copied()
}

/// What a port covers: the workspace members it was asked for, the members
/// they depend on, and the crates all of those need at run time on the host.
pub(crate) struct Workspace {
    pub meta: Metadata,
    pub graph: Graph,
    /// The options that select the same packages for `cargo`.
    pub selection: Vec<String>,
    /// What the port is called: its package, or the workspace's root one.
    pub name: String,
    /// Whether the unit tests of the members the port is of are ported,
    /// which needs their dev-dependencies to build under Charon.
    pub tests: bool,
    /// The crates the user keeps in Rust, by their names in Rust.
    leaves: BTreeSet<String>,
    /// See the `--max-depth` option.
    max_depth: Option<usize>,
}

/// What of a workspace to port.
pub(crate) struct Scope<'a> {
    pub package: Option<&'a str>,
    pub tests: bool,
    /// The `--leaf` options.
    pub leaves: &'a [String],
    pub max_depth: Option<usize>,
}

impl Workspace {
    /// The workspace at `dir`, or the part of it that `package` and the
    /// members it depends on are, as `cargo -p` would build.
    pub(crate) fn load(dir: &Path, scope: &Scope) -> Result<Workspace> {
        let package = scope.package;
        let meta = MetadataCommand::new()
            .current_dir(dir)
            .other_options(vec![
                "--locked".to_owned(),
                "--filter-platform".to_owned(),
                target_lexicon::HOST.to_string(),
            ])
            .exec()
            .context("running `cargo metadata`")?;
        let selection = match package {
            Some(p) => vec!["--package".to_owned(), p.to_owned()],
            None => vec!["--workspace".to_owned()],
        };
        let roots: Vec<&PackageId> = match package {
            Some(name) => {
                let mut members = meta.workspace_members.iter();
                let root = members.find(|id| meta[*id].name.as_str() == name);
                vec![root.with_context(|| format!("no workspace member is named `{name}`"))?]
            }
            // A proc macro runs in the compiler, so the port is of none.
            None => {
                let runs = |id: &&PackageId| !meta[*id].targets.iter().any(Target::is_proc_macro);
                meta.workspace_members.iter().filter(runs).collect()
            }
        };
        let graph = graph(&meta, &roots, &selection)?;
        let named = match package {
            Some(_) => roots.first().map(|id| &meta[*id]),
            None => meta.root_package().or_else(|| {
                let first = graph.members.first()?;
                meta.packages.iter().find(|p| p.id == *first)
            }),
        };
        let name = named.map_or_else(|| "workspace".to_owned(), |p| p.name.replace('-', "_"));
        Ok(Workspace {
            meta,
            graph,
            selection,
            name,
            tests: scope.tests,
            leaves: scope.leaves.iter().map(|l| l.replace('-', "_")).collect(),
            max_depth: scope.max_depth,
        })
    }

    /// Whether all of `unit` stays in Rust, so that the port has no use for
    /// the bodies of its functions. With `--max-depth`, a unit whose depth is
    /// not known yet stays until a translation names it.
    fn keeps_in_rust(&self, unit: &Unit) -> bool {
        self.keeps_at(unit, unit.depth)
    }

    /// Whether all of `unit` would stay in Rust if its depth were `depth`.
    fn keeps_at(&self, unit: &Unit, depth: Option<usize>) -> bool {
        let deep = (self.max_depth).is_some_and(|max| depth.is_none_or(|d| d > max));
        let mapped = unit.name == crate::tokio_table::CRATE;
        !unit.selected && (deep || mapped || self.leaves.contains(&unit.name))
    }

    /// How many dependencies away from the members of the workspace each of
    /// `units` is: the depth it would have if every crate named the crates
    /// it depends on, and no other.
    fn dependencies_away(&self, units: &[Unit]) -> Vec<Option<usize>> {
        let nodes = self.meta.resolve.iter().flat_map(|r| &r.nodes);
        let nodes: BTreeMap<&PackageId, _> = nodes.map(|n| (&n.id, n)).collect();
        let mut away: BTreeMap<&PackageId, usize> = BTreeMap::new();
        let mut queue: VecDeque<&PackageId> = VecDeque::new();
        for u in units.iter().filter(|u| u.member) {
            if away.insert(&u.package, 0).is_none() {
                queue.push_back(&u.package);
            }
        }
        while let Some(id) = queue.pop_front() {
            let below = away[id] + 1;
            let deps = nodes.get(id).into_iter().flat_map(|n| &n.deps);
            let normal =
                deps.filter(|d| d.dep_kinds.iter().any(|k| k.kind == DependencyKind::Normal));
            for dep in normal {
                if !away.contains_key(&dep.pkg) {
                    away.insert(&dep.pkg, below);
                    queue.push_back(&dep.pkg);
                }
            }
        }
        units
            .iter()
            .map(|u| away.get(&u.package).copied())
            .collect()
    }
}

/// The members and the crates they need at run time on the host, in
/// lock-file order.
pub(crate) struct Graph {
    /// The members the port is of: those asked for, or every one.
    pub selected: Vec<PackageId>,
    pub members: Vec<PackageId>,
    pub deps: Vec<PackageId>,
}

/// The packages a build compiles, as `name v1.2.3`. `cargo metadata` also
/// lists optional dependencies that no feature turns on.
fn built(meta: &Metadata, selection: &[String]) -> Result<BTreeSet<String>> {
    let output = Command::new("cargo")
        .current_dir(&meta.workspace_root)
        .args(["tree", "--locked", "--edges", "normal"])
        .args(selection)
        .args(["--prefix", "none", "--format", "{p}", "--target"])
        .arg(target_lexicon::HOST.to_string())
        .output()
        .context("running `cargo tree`")?;
    if !output.status.success() {
        bail!(
            "`cargo tree` failed:\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let text = String::from_utf8(output.stdout).context("reading the output of `cargo tree`")?;
    // A path dependency has its path after the version.
    let package = |l: &str| l.split(' ').take(2).collect::<Vec<_>>().join(" ");
    Ok(text.lines().map(package).collect())
}

/// `roots` and what they need, the members among them first.
fn graph(meta: &Metadata, roots: &[&PackageId], selection: &[String]) -> Result<Graph> {
    let resolve = meta
        .resolve
        .as_ref()
        .context("`cargo metadata` gave no dependency resolution")?;
    let nodes: BTreeMap<&PackageId, _> = resolve.nodes.iter().map(|n| (&n.id, n)).collect();
    let pkg: BTreeMap<&PackageId, &Package> = meta.packages.iter().map(|p| (&p.id, p)).collect();
    let is_proc_macro = |id: &PackageId| {
        pkg[id]
            .targets
            .iter()
            .any(cargo_metadata::Target::is_proc_macro)
    };
    let built = built(meta, selection)?;
    let in_workspace: BTreeSet<&PackageId> = meta.workspace_members.iter().collect();
    let mut reached: BTreeSet<&PackageId> = roots.iter().copied().collect();
    let mut work: Vec<&PackageId> = roots.to_vec();
    while let Some(id) = work.pop() {
        for dep in &nodes[id].deps {
            // A crate reached only through dev- or build-dependencies is not
            // part of the program; proc macros run in the compiler.
            let normal = dep
                .dep_kinds
                .iter()
                .any(|k| k.kind == DependencyKind::Normal);
            let name = format!("{} v{}", pkg[&dep.pkg].name, pkg[&dep.pkg].version);
            let runs = normal && !is_proc_macro(&dep.pkg) && built.contains(&name);
            if runs && reached.insert(&dep.pkg) {
                work.push(&dep.pkg);
            }
        }
    }
    let (members, deps): (Vec<&PackageId>, Vec<&PackageId>) = reached
        .into_iter()
        .partition(|id| in_workspace.contains(*id));
    Ok(Graph {
        selected: roots.iter().map(|id| (*id).clone()).collect(),
        members: members.into_iter().cloned().collect(),
        deps: deps.into_iter().cloned().collect(),
    })
}

/// What runs `cargo` so that the compiler is Charon's driver: the toolchain
/// the driver was built for, and the standard library that has its MIR.
struct Driver {
    path: PathBuf,
    toolchain: Option<String>,
    sysroot: String,
}

impl Driver {
    /// The driver that `charon` runs, as `charon` would run it.
    fn of(charon: &Path) -> Result<Driver> {
        let ask = |args: &[&str]| -> Result<String> {
            let output = Command::new(charon)
                .args(args)
                .stderr(Stdio::inherit())
                .output()
                .with_context(|| format!("running {}", charon.display()))?;
            if !output.status.success() {
                bail!("`{} {}` failed", charon.display(), args.join(" "));
            }
            Ok(String::from_utf8(output.stdout)?.trim().to_owned())
        };
        // Charon's own name for an environment that has the toolchain on `PATH`.
        let in_path = std::env::var_os("CHARON_TOOLCHAIN_IS_IN_PATH").is_some();
        let which = which_charon(charon)?;
        Ok(Driver {
            path: which.with_file_name(format!("charon-driver{}", std::env::consts::EXE_SUFFIX)),
            toolchain: (!in_path)
                .then(|| ask(&["toolchain-version"]))
                .transpose()?,
            sysroot: ask(&["print-sysroot"])?,
        })
    }

    fn cargo(&self) -> Command {
        match &self.toolchain {
            Some(toolchain) => {
                let mut cmd = Command::new("rustup");
                cmd.args(["run", toolchain, "cargo"]);
                cmd
            }
            None => Command::new("cargo"),
        }
    }

    /// What changes when the driver may translate a crate differently.
    fn id(&self) -> Result<String> {
        let built = std::fs::metadata(&self.path).and_then(|m| m.modified());
        let built = built.with_context(|| format!("finding {}", self.path.display()))?;
        Ok(format!("{built:?} {}", self.sysroot))
    }

    /// The driver run as `record` says `cargo` ran it, but to translate the
    /// unit, with `options`, and make nothing else of it.
    fn translation(&self, record: &Path, options: &str) -> Result<Command> {
        let file =
            std::fs::File::open(record).with_context(|| format!("opening {}", record.display()))?;
        let Record { dir, args, env } = serde_json::from_reader(std::io::BufReader::new(file))
            .with_context(|| format!("reading {}", record.display()))?;
        // `cargo` asks for diagnostics in a form only it reads, and it has
        // shown those of this crate once.
        let for_cargo =
            |arg: &String| arg.starts_with("--error-format") || arg.starts_with("--json");
        let capped = args.iter().any(|arg| arg.starts_with("--cap-lints"));
        let mut cmd = Command::new(&self.path);
        cmd.args(args.iter().filter(|arg| !for_cargo(arg)))
            .args((!capped).then_some("--cap-lints=allow"))
            .current_dir(dir)
            .env_clear()
            .envs(env)
            .env("CHARON_TRANSLATE_UNIT", "1")
            .env("CHARON_ARGS", options);
        // The build's job server is gone with the build.
        for var in ["CARGO_MAKEFLAGS", "MAKEFLAGS", "MFLAGS"] {
            cmd.env_remove(var);
        }
        Ok(cmd)
    }
}

/// The file `charon` names: itself, or the one of that name on `PATH`.
fn which_charon(charon: &Path) -> Result<PathBuf> {
    if charon.components().count() > 1 {
        return Ok(std::path::absolute(charon)?);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    let found = std::env::split_paths(&path)
        .map(|dir| dir.join(charon))
        .find(|file| file.is_file());
    found.with_context(|| format!("`{}` is not on `PATH`", charon.display()))
}

/// How `cargo` ran the compiler for a unit, as Charon's driver records it
/// (patch 0009 of the fork, `UnitRecord`).
#[derive(Deserialize)]
struct Record {
    dir: PathBuf,
    /// The arguments, the compiler first.
    args: Vec<String>,
    env: BTreeMap<String, String>,
}

const RECORD_EXTENSION: &str = ".unit.json";
const TRANSLATION_EXTENSION: &str = ".llbc.postcard";

/// What tells one compilation of a build from the others. Charon's driver
/// (patch 0006 of the fork, `CargoUnit`) makes the same key of what `cargo`
/// passes it, and names the record and the translation of a unit by it.
fn unit_key(u: &Unit) -> String {
    let kind = match (u.bin.is_some(), u.tested) {
        (false, false) => "lib",
        (true, false) => "bin",
        (false, true) => "lib_test",
        (true, true) => "bin_test",
    };
    format!("{}-{}-{}-{kind}", u.package_name, u.version, u.rustc_name)
}

/// Charon's options for a translation written to `dest`, as its driver reads
/// them.
fn charon_args(dest: &Path) -> Result<String> {
    let flags = CHARON_FLAGS.iter().chain(PER_CRATE_FLAGS).copied();
    let mut options = charon_options(flags);
    options.apply_preset();
    options.validate()?;
    options.dest_dir = Some(dest.to_owned());
    Ok(serde_json::to_string(&options)?)
}

/// Leaves in `dest` only translations that `driver` makes with `options`:
/// those of another driver or of other options are of no use anymore.
fn keep_current(dest: &Path, driver: &Driver, options: &str) -> Result<()> {
    let mut state = std::hash::DefaultHasher::new();
    (driver.id()?, options).hash(&mut state);
    let state = format!("{:016x}", state.finish());
    let stamp = dest.join("state");
    if std::fs::read_to_string(&stamp).is_ok_and(|kept| kept == state) {
        return Ok(());
    }
    for entry in std::fs::read_dir(dest)? {
        let entry = entry?;
        if (entry.file_name().to_string_lossy()).contains(TRANSLATION_EXTENSION) {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(std::fs::write(stamp, state)?)
}

/// Starts a build of the workspace with Charon's driver as the compiler,
/// which compiles each crate for its metadata alone and records in `dest` how
/// `cargo` had it compiled. `cargo` decides what to compile. To it, the record
/// of a crate is a file the crate was made from, so it compiles a crate again
/// when the record is gone, as it does when a source file is not what it was.
/// The driver takes the translation of a crate it compiles out of `dest`:
/// that is of what the crate was before. The compilations take their turns
/// from `jobs`.
fn start_build(
    driver: &Driver,
    ws: &Workspace,
    units: &[Unit],
    dest: &Path,
    jobs: &jobserver::Client,
) -> Result<Child> {
    let mut cmd = driver.cargo();
    cmd.current_dir(&ws.meta.workspace_root)
        .env("RUSTC_WRAPPER", &driver.path)
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env("CHARON_USING_CARGO", "1")
        .env("CHARON_SELECT_UNITS", dest)
        .env("CHARON_RESOLVED_MIRI_SYSROOT", &driver.sysroot)
        // Nothing of this build runs but build scripts and macros.
        .env("CARGO_INCREMENTAL", "0")
        .env("CARGO_PROFILE_DEV_DEBUG", "0")
        .env("CARGO_PROFILE_TEST_DEBUG", "0");
    // The driver takes a compiler that has what `cargo` sets for build
    // scripts to be one that a build script runs, and leaves it alone.
    for (var, _) in std::env::vars_os() {
        if var.to_string_lossy().starts_with("CARGO_CFG_") {
            cmd.env_remove(var);
        }
    }
    if ws.tests {
        cmd.args(["test", "--no-run"]);
    } else {
        cmd.arg("build");
    }
    cmd.args(&ws.selection);
    // Cargo rejects `--lib` when no package it is given has a library.
    if units.iter().any(|u| u.selected && u.bin.is_none()) {
        cmd.arg("--lib");
    }
    cmd.args(["--bins", "--locked", "--target"])
        .arg(target_lexicon::HOST.to_string())
        .args(["--message-format", "json-render-diagnostics"])
        .stdout(Stdio::piped());
    jobs.configure(&mut cmd);
    cmd.spawn().context("running `cargo`")
}

/// What happens while the workspace is built and its units are translated.
enum Event {
    /// `cargo` has a unit compiled: it compiled it, or found it `fresh`.
    Compiled { unit: usize, fresh: bool },
    /// The build ended, with the `--cfg`s of its build scripts if it went
    /// well.
    Built(Result<ScriptCfgs>),
    /// A unit has its translation.
    Translated(usize, Result<Box<Translated>>),
}

/// The translation of a unit, read alone.
struct Translated {
    part: Part,
    listing: Listing,
    /// Whether the driver made it for this port.
    now: bool,
    /// What the driver said of the unit on its standard error.
    said: Vec<u8>,
}

/// The unit among `units` that `artifact` is of, if `cargo` made it for the
/// target: what it makes for build scripts and macros to use is of no unit.
fn unit_of(units: &[Unit], artifact: &Artifact) -> Option<usize> {
    let triple = target_lexicon::HOST.to_string();
    let files = &artifact.filenames;
    if !(files.iter()).any(|f| f.components().any(|c| c.as_str() == triple)) {
        return None;
    }
    units.iter().position(|u| {
        u.package == artifact.package_id
            && u.tested == artifact.profile.test
            && u.is_built_from(&artifact.target)
    })
}

/// Follows `build`, a build of `ws` that [`start_build`] started, to its end:
/// tells `events` of each of `units` that it has compiled, and returns the
/// `--cfg`s its build scripts pass to rustc.
fn watch(
    mut build: Child,
    ws: &Workspace,
    units: &[Unit],
    events: &Sender<Event>,
) -> Result<ScriptCfgs> {
    let messages = build.stdout.take().context("`cargo` has no output")?;
    let mut cfgs = ScriptCfgs::new();
    for message in Message::parse_stream(std::io::BufReader::new(messages)) {
        match message? {
            Message::BuildScriptExecuted(script) => {
                cfgs.insert(script.package_id, script.cfgs);
            }
            Message::CompilerArtifact(artifact) => {
                if let Some(unit) = unit_of(units, &artifact) {
                    let fresh = artifact.fresh;
                    // Nobody listens once the translations have failed.
                    let _ = events.send(Event::Compiled { unit, fresh });
                }
            }
            _ => {}
        }
    }
    if !build.wait()?.success() {
        let hint = if ws.tests {
            "; with `--no-tests` the members' dev-dependencies need not build"
        } else {
            ""
        };
        bail!(
            "the build under Charon failed in {}{hint}",
            ws.meta.workspace_root
        );
    }
    Ok(cfgs)
}

/// The records the build left in `dest`, each by its name before the
/// extension. The driver names the record of a unit by its key and, after a
/// `-`, by the hash `cargo` has for the way it compiles the unit, if it has
/// one; it leaves none of another way.
fn records(dest: &Path) -> Result<Vec<String>> {
    let mut stems = vec![];
    for entry in std::fs::read_dir(dest)? {
        let name = entry?.file_name();
        if let Some(stem) = name.to_str().and_then(|n| n.strip_suffix(RECORD_EXTENSION)) {
            stems.push(stem.to_owned());
        }
    }
    stems.sort_unstable();
    Ok(stems)
}

/// The one of `records` that is of `u`.
fn record_of<'r>(records: &'r [String], u: &Unit) -> Result<&'r str> {
    let key = unit_key(u);
    let is_of_unit = |stem: &&String| {
        let way = stem.strip_prefix(&key);
        let hash = way.map(|w| w.strip_prefix('-').unwrap_or(w));
        hash.is_some_and(|h| h.bytes().all(|c| c.is_ascii_alphanumeric()))
    };
    let mut found = records.iter().filter(is_of_unit);
    match (found.next(), found.next()) {
        (Some(stem), None) => Ok(stem),
        (Some(_), Some(_)) => bail!("the build left several records of `{}`", u.name),
        (None, _) => bail!(
            "the build left no record of how `{}` is compiled; Charon's driver must be built \
             with the patches this crate has for it, and a target directory that another \
             driver built in must be removed",
            u.name
        ),
    }
}

/// Gives each of `units` its depth, going by what the translations so far
/// name: `named` has the crates each translated unit names, by its number.
/// What a unit deeper than `max_depth` names is not ported code's to name.
fn set_depths(
    units: &mut [Unit],
    named: &BTreeMap<usize, &BTreeSet<String>>,
    max_depth: Option<usize>,
) {
    let numbers: BTreeMap<String, usize> = (units.iter().enumerate())
        .map(|(i, u)| (u.name.clone(), i))
        .collect();
    let mut queue: VecDeque<usize> = (0..units.len()).filter(|&i| units[i].member).collect();
    for u in units.iter_mut() {
        u.depth = u.member.then_some(0);
    }
    while let Some(i) = queue.pop_front() {
        if max_depth.is_some_and(|max| units[i].depth.is_some_and(|d| d > max)) {
            continue;
        }
        let below = units[i].depth.map(|d| d + 1);
        let names = named.get(&i).into_iter().flat_map(|names| names.iter());
        for &j in names.filter_map(|name| numbers.get(name)) {
            if units[j].depth.is_none() {
                units[j].depth = below;
                queue.push_back(j);
            }
        }
    }
}

/// The translations of a build's crates.
pub(crate) struct Translations {
    units: Vec<Unit>,
    made: Made,
    kept: Kept,
}

/// What there is of the merged crate of a build's translations.
enum Made {
    /// The file of the one an earlier port kept, which is of the same
    /// translations.
    Before(PathBuf),
    Apart(Apart),
}

/// The translations of a build's crates, yet to be merged.
struct Apart {
    /// The numbers, among the units, of the units that were translated.
    translated: Vec<usize>,
    /// The translation of each of `translated`.
    files: Vec<PathBuf>,
    /// What the merged crate of the translations is kept as being of.
    parts: Vec<Part>,
    /// What each of `translated` tells, read alone.
    listings: Vec<Listing>,
    /// Where the files that every translation is read with are.
    scratch: tempfile::TempDir,
}

/// Translates the crates of `ws`, each on its own. Charon's translations are
/// kept in `kept`, or with what the build under Charon leaves in the target
/// directory. Also gives the `--cfg`s of the build scripts of that build.
///
/// A crate kept in Rust is not translated: what the others use of it is in
/// their translations, without the bodies. Which crates are kept can depend
/// on the translations, so a crate is translated once the build has compiled
/// it and the translations so far show that it is not kept, while the build
/// goes on: the compilations and the translations share the cores through
/// one job server.
///
/// The translation that names a crate can be of one the build compiles
/// last, and the named crate would wait for it. Most crates are named by
/// the ones that depend on them, so a crate that would not be kept if those
/// were all that named it is translated ahead, when the build has compiled
/// it, and its translation is left unread if no translation names it.
pub(crate) fn translate(
    charon: &Path,
    ws: &Workspace,
    kept: Option<&Path>,
    stages: &mut Stages,
) -> Result<(Translations, ScriptCfgs)> {
    let began = std::time::Instant::now();
    let mut units = units(ws)?;
    let in_target = ws
        .meta
        .target_directory
        .as_std_path()
        .join("baml-port-llbc");
    let dest = kept.unwrap_or(&in_target);
    std::fs::create_dir_all(dest)?;
    // The driver names its files from where `cargo` runs it.
    let dest = &dest.canonicalize()?;
    let driver = Driver::of(charon)?;
    let options = charon_args(dest)?;
    keep_current(dest, &driver, &options)?;
    let covers = (
        &ws.meta.workspace_root,
        &ws.name,
        &ws.selection,
        ws.tests,
        &ws.leaves,
        ws.max_depth,
    );
    let kept = Kept::new(dest, &covers, &units)?;
    let scratch = tempfile::tempdir().context("creating a scratch directory")?;
    let units_path = scratch.path().join("units.json");
    let to = std::io::BufWriter::new(std::fs::File::create(&units_path)?);
    // Read for what the units are and how they are named, which is settled.
    serde_json::to_writer(to, &units)?;
    let exe = std::env::current_exe().context("locating this executable")?;
    let cores = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
    let jobs = jobserver::Client::new(cores).context("making a job server")?;
    let translation = |stem: &str| dest.join(format!("{stem}{TRANSLATION_EXTENSION}"));
    // The translation of the unit numbered `own` and named `name`, which the
    // driver makes as the record named by `stem` says if there is none.
    let translated = |own: usize, name: &str, stem: &str| -> Result<Translated> {
        let _turn = jobs.acquire()?;
        let file = translation(stem);
        let now = !file.exists();
        let mut said = vec![];
        if now {
            let record = dest.join(format!("{stem}{RECORD_EXTENSION}"));
            let mut cmd = driver.translation(&record, &options)?;
            jobs.configure(&mut cmd);
            let output = cmd
                .output()
                .with_context(|| format!("running {}", driver.path.display()))?;
            said = output.stderr;
            if !output.status.success() {
                let said = String::from_utf8_lossy(&said);
                bail!("charon failed to translate `{name}`:\n{said}");
            }
        }
        Ok(Translated {
            part: (own, stem.to_owned(), kept::hash(&file)?),
            listing: list(&exe, &file, own, &units_path, scratch.path())?,
            now,
            said,
        })
    };
    let (send, events) = std::sync::mpsc::channel();
    let away = ws.dependencies_away(&units);
    let build = start_build(&driver, ws, &units, dest, &jobs)?;
    let found = std::thread::scope(|s| -> Result<_> {
        let built = units.clone();
        let watching = send.clone();
        s.spawn(move || {
            let cfgs = watch(build, ws, &built, &watching);
            let _ = watching.send(Event::Built(cfgs));
        });
        let mut cfgs = None;
        // Why the build failed, and why each unit that has no translation
        // has none: that only matters for a unit that is not kept in Rust.
        let mut failed = None;
        let mut untranslated: BTreeMap<usize, anyhow::Error> = BTreeMap::new();
        // The units `cargo` has compiled, and those whose translations were
        // asked for.
        let mut compiled = BTreeSet::new();
        let mut asked = BTreeSet::new();
        let mut found: BTreeMap<usize, Translated> = BTreeMap::new();
        // A build that compiles nothing may leave the translations that the
        // merged crate an earlier port kept is of, so that none is read.
        let mut reads = false;
        loop {
            let built = cfgs.is_some() || failed.is_some();
            let needed = |i: &usize| !ws.keeps_in_rust(&units[*i]);
            let fails = failed.is_some() || untranslated.keys().any(needed);
            if reads && !fails {
                let ahead = |i: &usize| !ws.keeps_at(&units[*i], away[*i]);
                let ready: Vec<usize> = (0..units.len())
                    .filter(|i| cfgs.is_some() || compiled.contains(i))
                    .filter(|i| !asked.contains(i) && (needed(i) || ahead(i)))
                    .collect();
                let records = if ready.is_empty() {
                    vec![]
                } else {
                    records(dest)?
                };
                for i in ready {
                    let stem = record_of(&records, &units[i])?.to_owned();
                    let name = units[i].name.clone();
                    let (send, translated) = (send.clone(), &translated);
                    asked.insert(i);
                    s.spawn(move || {
                        let found = translated(i, &name, &stem).map(Box::new);
                        // Nobody listens once another translation has failed.
                        let _ = send.send(Event::Translated(i, found));
                    });
                }
            }
            if built && found.len() + untranslated.len() == asked.len() {
                break;
            }
            match events.recv()? {
                Event::Compiled { unit, fresh } => {
                    compiled.insert(unit);
                    reads |= !fresh;
                }
                Event::Built(Ok(of_scripts)) => {
                    stages.part("cargo");
                    let records = records(dest)?;
                    let current = |unit: usize| {
                        let stem = record_of(&records, units.get(unit)?).ok()?;
                        Some(stem.to_owned())
                    };
                    if let Some(kept) = kept.find(&current, &translation)? {
                        stages.part("find the merged crate");
                        return Ok((of_scripts, Err(kept)));
                    }
                    cfgs = Some(of_scripts);
                    reads = true;
                }
                Event::Built(Err(e)) => failed = failed.or(Some(e)),
                Event::Translated(i, Ok(translated)) => {
                    found.insert(i, *translated);
                    let named = found.iter().map(|(i, t)| (*i, &t.listing.named));
                    set_depths(&mut units, &named.collect(), ws.max_depth);
                }
                Event::Translated(i, Err(e)) => {
                    untranslated.insert(i, e);
                }
            }
        }
        let needed = |i: &usize| !ws.keeps_in_rust(&units[*i]);
        let untranslated = untranslated.into_iter().find(|(i, _)| needed(i));
        match (cfgs, failed.or(untranslated.map(|(_, e)| e))) {
            (Some(cfgs), None) => {
                found.retain(|i, _| needed(i));
                Ok((cfgs, Ok(found)))
            }
            (_, Some(e)) => Err(e),
            (None, None) => bail!("the build under Charon did not end"),
        }
    });
    let (cfgs, found) = found?;
    let found = match found {
        Ok(found) => {
            let mut stderr = std::io::stderr().lock();
            for translated in found.values() {
                stderr.write_all(&translated.said)?;
            }
            found
        }
        Err((merged, depths)) => {
            for (unit, depth) in units.iter_mut().zip(depths) {
                unit.depth = depth;
            }
            let made = Made::Before(merged);
            return Ok((Translations { units, made, kept }, cfgs));
        }
    };
    let now = found.values().filter(|t| t.now).count();
    let all = format!(
        "charon ({} of {} crates, {now} of them now)",
        found.len(),
        units.len()
    );
    stages.part("charon after cargo");
    stages.beside(&all, began.elapsed());
    let file = |t: &Translated| translation(&t.part.1);
    let made = Made::Apart(Apart {
        translated: found.keys().copied().collect(),
        files: found.values().map(file).collect(),
        parts: found.values().map(|t| t.part.clone()).collect(),
        listings: found.into_values().map(|t| t.listing).collect(),
        scratch,
    });
    Ok((Translations { units, made, kept }, cfgs))
}

/// What the translation `file` of the unit numbered `own` tells, which a
/// process of its own reads; `exe` is this program.
fn list(exe: &Path, file: &Path, own: usize, units: &Path, scratch: &Path) -> Result<Listing> {
    let list = scratch.join(format!("files_{own}.json"));
    let status = Command::new(exe)
        .arg("list-files")
        .args([file, Path::new(&own.to_string()), units, &list])
        .status()
        .with_context(|| format!("running {}", exe.display()))?;
    if !status.success() {
        bail!("reading {} failed", file.display());
    }
    let list = std::fs::File::open(&list).with_context(|| format!("opening {}", list.display()))?;
    Ok(serde_json::from_reader(std::io::BufReader::new(list))?)
}

impl Translations {
    /// One crate of what the crates the port is of reach in all of them.
    pub(crate) fn merge(self, ws: &Workspace, stages: &mut Stages) -> Result<CrateData> {
        let Translations { units, made, kept } = self;
        let mut apart = match made {
            Made::Before(merged) => {
                let merged = kept::read(&merged)?;
                stages.part("read the merged crate");
                return Ok(merged);
            }
            Made::Apart(apart) => apart,
        };
        let listings = std::mem::take(&mut apart.listings);
        let tmp = apart.scratch.path();
        let listed = apart.file_table(&units, listings, tmp)?;
        stages.part("file table");
        let roots: BTreeSet<String> = (units.iter().filter(|u| u.selected))
            .map(|u| u.name.clone())
            .collect();
        let in_rust: Vec<&Unit> = units.iter().filter(|u| ws.keeps_in_rust(u)).collect();
        // The bodies that the roots cannot reach, going by what each crate
        // says alone, are not read. Only the merged crate tells what is
        // reached: if that is one of those bodies after all, the crates are
        // read whole.
        let mut reached = Some(prune::may_reach(&listed.outlines));
        loop {
            let (files, left_out) = apart.renumber(&listed, reached.as_deref(), tmp)?;
            stages.part("renumber");
            let krates = files
                .iter()
                .map(|f| {
                    CrateData::deserialize_from_file(f, SerializationFormat::Postcard)
                        .with_context(|| format!("reading {}", f.display()))
                })
                .collect::<Result<Vec<_>>>()?;
            stages.part("read");
            let mut merged = merge(krates, ws.name.clone(), &left_out, stages);
            stages.part("whole-program passes");
            let k = &mut merged.translated;
            own_items(k, &in_rust);
            let before = k.all_items().count();
            prune::to_roots(k, &roots);
            let after = k.all_items().count();
            stages.part(&format!("prune (kept {after} of {before} items)"));
            if left_out.iter().all(|o| k.fun_decls.get(o.fun).is_none()) {
                k.files = listed.table.into_iter().collect();
                let depths = units.iter().map(|u| u.depth).collect();
                kept.keep(&merged, &apart.parts, depths)?;
                stages.part("keep the merged crate");
                return Ok(merged);
            }
            reached = None;
        }
    }
}

/// Marks the items of `in_rust`, crates of the build that were not
/// translated, as the build's own, like those of the crates that were: to a
/// translation, an item of another crate is as foreign as one of `std`.
/// What of tokio BAML has a form for stays foreign, as std is.
fn own_items(k: &mut TranslatedCrate, in_rust: &[&Unit]) {
    let names: BTreeSet<&str> = in_rust.iter().map(|u| u.name.as_str()).collect();
    let cx = crate::cx::Cx::new(k);
    let ids: Vec<ItemId> = k
        .item_names
        .iter()
        .filter(|(id, name)| {
            matches!(name.first(), Some(PathElem::Ident(krate, _)) if names.contains(krate.as_str()))
                && !crate::tokio_table::maps(&cx, **id)
        })
        .map(|(id, _)| *id)
        .collect();
    drop(cx);
    for id in ids {
        if let Some(mut item) = k.get_item_mut(id) {
            item.item_meta().is_local = true;
        }
    }
}

/// Leaves the proofs of their bounds out of the types that impls are named by.
/// The merge tells by the names which items of two crates are the same, and
/// only the crate a type is from has the proofs.
fn plain_impl_names(k: &mut TranslatedCrate) {
    let plain = |name: &mut Name| {
        name.map_elems(&mut |elem| {
            if let PathElem::Impl(of) = elem {
                of.dyn_visit_mut(|g: &mut GenericArgs| g.trait_refs = IndexVec::default());
            }
        });
    };
    k.item_names.values_mut().for_each(plain);
}

/// Makes the methods of std's traits that an impl of some crate overrides look
/// as if they had no default: the merge drops a method with one that nothing
/// calls, the overrides included, and what calls `Read::read` may be std. `k`
/// is the crates one after the other, so each crate's impls still name its own
/// copy of a trait.
fn keep_overrides(k: &mut TranslatedCrate) {
    let fmt = k.into_fmt();
    let named = k.trait_decls.iter().map(|d| {
        let name = d.item_meta.name.to_string_with_ctx(&fmt);
        (d.def_id, name)
    });
    let of_std: BTreeMap<TraitDeclId, String> = named
        .filter(|(_, name)| matches!(name.split("::").next(), Some("core" | "alloc" | "std")))
        .collect();
    let mut overridden: BTreeSet<(&str, String)> = BTreeSet::new();
    for imp in k.trait_impls.iter().filter(|i| i.item_meta.is_local) {
        let Some(of) = of_std.get(&imp.impl_trait.id) else {
            continue;
        };
        for (id, m) in imp.methods.iter_enumerated() {
            let own = k.fun_decls.get(m.skip_binder.id).is_some_and(|f| {
                matches!(
                    f.src,
                    FunSource::TraitImpl {
                        reuses_default: false,
                        ..
                    }
                )
            });
            if own && let Some(m) = k.trait_decls[imp.impl_trait.id].methods.get(id) {
                overridden.insert((of, m.skip_binder.name.to_string()));
            }
        }
    }
    let defaults: Vec<(TraitDeclId, Vec<bool>)> = of_std
        .iter()
        .map(|(id, of)| {
            let methods = k.trait_decls[*id].methods.iter();
            let kept = |name: String| overridden.contains(&(of.as_str(), name));
            (
                *id,
                methods
                    .map(|m| kept(m.skip_binder.name.to_string()))
                    .collect(),
            )
        })
        .collect();
    for (id, overridden) in defaults {
        for (m, overridden) in k.trait_decls[id].methods.iter_mut().zip(overridden) {
            if overridden {
                m.skip_binder.default = None;
            }
        }
    }
}

// Reading several crates into one process and then renumbering them does not
// work: values are interned process-wide and `TraitParam` equality ignores its
// span, so a crate can end up holding another crate's interned value, spans
// and file ids included. So every crate is renumbered alone in its own
// process, to one shared file table and to the item numbers the merge gives
// it, and the merge only has to put the crates one after the other.

/// What the translations tell, each read alone.
struct Listed {
    /// The files of all of them, with their text.
    table: Vec<File>,
    /// Where the `Shared` that each is rewritten with is.
    shared: PathBuf,
    /// What the items of each mention.
    outlines: Vec<Outline>,
}

impl Translations {
    /// The units of the build, each with its depth.
    pub(crate) fn units(&self) -> &[Unit] {
        &self.units
    }
}

impl Apart {
    /// The unit each translation is of, by its number among all units.
    fn numbered(&self) -> impl Iterator<Item = (usize, &PathBuf)> {
        self.translated.iter().copied().zip(&self.files)
    }

    /// Makes one file table of those of the translations of `units`, whose
    /// `listings` are in their order.
    fn file_table(&self, units: &[Unit], listings: Vec<Listing>, scratch: &Path) -> Result<Listed> {
        let mut before = BTreeMap::new();
        let mut so_far = Counts::default();
        let mut lists = vec![];
        let mut outlines = vec![];
        for (own, l) in self.translated.iter().zip(listings) {
            before.insert(*own, so_far);
            so_far = so_far.plus(l.counts);
            lists.push((&units[*own], l.files));
            outlines.push(l.outline);
        }
        let mut table: BTreeMap<FileName, File> = BTreeMap::new();
        // The libraries come first, so what one of them holds is not taken
        // for a file of a program in its package.
        lists.sort_by_key(|(own, _)| own.bin.is_some());
        for (own, list) in lists {
            for mut f in list {
                units::rename_file(&mut f, own, units);
                match table.entry(f.name.clone()) {
                    Entry::Vacant(e) => {
                        e.insert(f);
                    }
                    // Prefer a copy that kept the source text.
                    Entry::Occupied(mut e) if e.get().contents.is_none() => {
                        e.get_mut().contents = f.contents;
                    }
                    Entry::Occupied(_) => {}
                }
            }
        }
        let table: Vec<File> = table
            .into_values()
            .enumerate()
            .map(|(i, mut f)| {
                f.id = FileId::from_usize(i);
                f
            })
            .collect();
        let shared = scratch.join("files.json");
        let without_text = |f: &File| File {
            contents: None,
            ..f.clone()
        };
        let to = std::io::BufWriter::new(std::fs::File::create(&shared)?);
        serde_json::to_writer(
            to,
            &Shared {
                files: table.iter().map(without_text).collect(),
                units: units.to_vec(),
                before,
            },
        )?;
        Ok(Listed {
            table,
            shared,
            outlines,
        })
    }

    /// Renumbers the translations to the file table and the item numbers of
    /// `listed`, and gives the crates their names in the port; returns the
    /// rewritten files, in the same order. With `reached`, the items of each
    /// that may be reached, the bodies of the other functions are left out,
    /// and what the merge needs of them is returned.
    fn renumber(
        &self,
        listed: &Listed,
        reached: Option<&[Vec<u32>]>,
        scratch: &Path,
    ) -> Result<(Vec<PathBuf>, Vec<LeftOut>)> {
        let exe = std::env::current_exe().context("locating this executable")?;
        let of = |what: &str, own: usize| scratch.join(format!("{what}_{own}.json"));
        if let Some(reached) = reached {
            (self.translated.par_iter().zip(reached)).try_for_each(|(own, r)| {
                let to = std::io::BufWriter::new(std::fs::File::create(of("reached", *own))?);
                serde_json::to_writer(to, r).map_err(anyhow::Error::from)
            })?;
        }
        let outs: Vec<PathBuf> = (self.numbered())
            .map(|(own, f)| {
                let name = f
                    .file_name()
                    .map_or_else(|| own.to_string(), |n| n.to_string_lossy().into_owned());
                scratch.join(format!("renumbered_{own}_{name}"))
            })
            .collect();
        let jobs: Vec<Vec<std::ffi::OsString>> = (self.numbered().zip(&outs))
            .map(|((own, f), o)| {
                let mut args: Vec<std::ffi::OsString> = vec![
                    "renumber".into(),
                    f.into(),
                    own.to_string().into(),
                    listed.shared.clone().into(),
                    o.into(),
                    of("left_out", own).into(),
                ];
                if reached.is_some() {
                    args.extend(["--reached".into(), of("reached", own).into()]);
                }
                args
            })
            .collect();
        run_parallel(&exe, &jobs)?;
        let read = |own: &usize| -> Result<Vec<LeftOut>> {
            let file = std::fs::File::open(of("left_out", *own))?;
            Ok(serde_json::from_reader(std::io::BufReader::new(file))?)
        };
        let left_out: Vec<Vec<LeftOut>> = (self.translated.par_iter())
            .map(read)
            .collect::<Result<_>>()?;
        Ok((outs, left_out.into_iter().flatten().collect()))
    }
}

/// Runs `exe` once per argument list, as many at a time as there are cores.
fn run_parallel(exe: &Path, jobs: &[Vec<std::ffi::OsString>]) -> Result<()> {
    jobs.par_iter().try_for_each(|args| {
        let status = Command::new(exe)
            .args(args)
            .status()
            .with_context(|| format!("running {}", exe.display()))?;
        if !status.success() {
            bail!("{} {:?} failed", exe.display(), args);
        }
        Ok(())
    })
}

/// What `list-files` tells of a per-crate translation.
#[derive(Serialize, Deserialize)]
struct Listing {
    files: Vec<File>,
    counts: Counts,
    outline: Outline,
    /// See `units::named`.
    named: BTreeSet<String>,
}

/// Writes to `out`, as JSON, the file table of the per-crate translation
/// `file` of the unit numbered `own` of `units`, how many items it has, what
/// they mention, and the crates its own name.
pub(crate) fn list_files(file: &Path, own: usize, units: &Path, out: &Path) -> Result<()> {
    let k = CrateData::deserialize_from_file(file, SerializationFormat::Postcard)
        .with_context(|| format!("reading {}", file.display()))?;
    let mut k = alone(k);
    let units: Vec<Unit> =
        serde_json::from_reader(std::io::BufReader::new(std::fs::File::open(units)?))?;
    let files = k.translated.files.iter().cloned().collect();
    name_for_merge(&mut k.translated, &units[own], &units)?;
    // Each crate has its own; the merged crate gets those of the whole.
    k.translated.short_names.clear();
    let roots = units.iter().filter(|u| u.selected);
    let listing = Listing {
        counts: Counts::of(&k.translated),
        files,
        outline: prune::outline(&k.translated, &roots.map(|u| u.name.clone()).collect()),
        named: units::named(&k.translated, &units[own], &units),
    };
    let to = std::io::BufWriter::new(std::fs::File::create(out)?);
    serde_json::to_writer(to, &listing)?;
    Ok(())
}

/// Gives the items of `k`, the translation of `own`, the names the merge
/// tells by which items of two crates are the same.
fn name_for_merge(k: &mut TranslatedCrate, own: &Unit, units: &[Unit]) -> Result<()> {
    units::rename(k, own, units)?;
    plain_impl_names(k);
    Ok(())
}

/// A crate that is all its process is for: taking it apart piece by piece
/// when the process is about to end anyway is time spent for nothing.
fn alone(k: CrateData) -> std::mem::ManuallyDrop<CrateData> {
    std::mem::ManuallyDrop::new(k)
}

/// What every translation is rewritten with.
#[derive(Serialize, Deserialize)]
struct Shared {
    files: Vec<File>,
    units: Vec<Unit>,
    /// How many items the crates before each translated unit have, by the
    /// number of the unit.
    before: BTreeMap<usize, Counts>,
}

/// Rewrites `file`, the translation of the unit numbered `own`, to use the
/// file table, the crate names and the item numbers in `shared`. With
/// `reached`, the items of it that may be reached, the bodies of the other
/// functions are left out; what the merge needs of them goes to `left_out`.
pub(crate) fn renumber(
    file: &Path,
    own: usize,
    shared: &Path,
    out: &Path,
    left_out: &Path,
    reached: Option<&Path>,
) -> Result<()> {
    let k = CrateData::deserialize_from_file(file, SerializationFormat::Postcard)
        .with_context(|| format!("reading {}", file.display()))?;
    let mut k = alone(k);
    let Shared {
        files: table,
        units,
        before,
    } = serde_json::from_reader(std::io::BufReader::new(std::fs::File::open(shared)?))?;
    name_for_merge(&mut k.translated, &units[own], &units)?;
    let ids: BTreeMap<&FileName, FileId> = table.iter().map(|f| (&f.name, f.id)).collect();
    let map: Vec<FileId> = k
        .translated
        .files
        .iter()
        .map(|f| {
            ids.get(&f.name)
                .copied()
                .with_context(|| format!("{:?} is missing from the file table", f.name))
        })
        .collect::<Result<_>>()?;
    let before = before
        .get(&own)
        .with_context(|| format!("unit {own} has no place in the merge"))?;
    let mut bodies = match reached {
        Some(reached) => {
            let reached: Vec<u32> =
                serde_json::from_reader(std::io::BufReader::new(std::fs::File::open(reached)?))?;
            let unreached = prune::unreached(&k.translated, &reached);
            merge::leave_out(&mut k.translated, &unreached)
        }
        None => vec![],
    };
    merge::renumber(&mut k.translated, &mut bodies, &map, *before);
    let to = std::io::BufWriter::new(std::fs::File::create(left_out)?);
    serde_json::to_writer(to, &bodies)?;
    k.serialize_to_files(vec![(out.to_owned(), SerializationFormat::Postcard)], true)
        .map_err(|()| anyhow::anyhow!("writing {}", out.display()))
}
