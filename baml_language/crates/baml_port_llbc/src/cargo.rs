//! Translates a Cargo workspace and every crate it depends on into one LLBC crate.
//!
//! Each crate is translated as a local crate, so all of them get the same MIR and
//! all of their bodies; the versions are the ones `Cargo.lock` pins. The
//! members the port is of are translated with their unit tests, the rest
//! without, and a crate that stays in Rust whole is not translated: the
//! translations of the crates that use it declare what they use of it. One
//! build of the workspace does it all, with Charon's driver as the compiler,
//! and `cargo` keeps what is still current from one port to the next.

use anyhow::{Context, Result, bail};
use cargo_metadata::{DependencyKind, Message, Metadata, MetadataCommand, Package, PackageId};
use charon_lib::ast::{
    AstVisitable, File, FileId, FileName, FunSource, GenericArgs, IndexVec, ItemId, Name, PathElem,
    TraitDeclId, TranslatedCrate,
};
use charon_lib::errors::ErrorCtx;
use charon_lib::export::{CrateData, multi_crate};
use charon_lib::formatter::IntoFormatter;
use charon_lib::options::{CliOpts, SerializationFormat, TranslateOptions};
use charon_lib::pretty::Pretty;
use charon_lib::transform::ctx::{TransformCtx, TransformPass};
use charon_lib::transform::simplify_output::{remove_unused_clauses, unbind_item_vars};
use clap::Parser;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::patch::ScriptCfgs;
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
fn merge(krates: Vec<CrateData>, name: String) -> CrateData {
    let per_crate = charon_options(CHARON_FLAGS.iter().copied());
    let mut merged = multi_crate::merge(per_crate, krates, name);
    let mut errors = ErrorCtx::new();
    let whole = charon_options(single_crate_flags());
    let mut ctx = TransformCtx {
        options: TranslateOptions::new(&mut errors, &whole),
        translated: merged.translated,
        errors: RefCell::new(errors),
    };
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
            None => meta.workspace_members.iter().collect(),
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
    /// the bodies of its functions.
    fn keeps_in_rust(&self, unit: &Unit) -> bool {
        let deep = self.max_depth.is_some_and(|max| unit.depth > max);
        !unit.selected && (deep || self.leaves.contains(&unit.name))
    }
}

/// The members and the crates they need at run time on the host, in
/// lock-file order.
pub(crate) struct Graph {
    /// The members the port is of: those asked for, or every one.
    pub selected: Vec<PackageId>,
    /// How many dependencies away each package is from the closest member:
    /// 0 for the members themselves.
    pub depths: BTreeMap<PackageId, usize>,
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
    let mut depths: BTreeMap<&PackageId, usize> = roots.iter().map(|id| (*id, 0)).collect();
    let mut queue: VecDeque<&PackageId> = roots.iter().copied().collect();
    while let Some(id) = queue.pop_front() {
        let depth = depths[id];
        for dep in &nodes[id].deps {
            // A crate reached only through dev- or build-dependencies is not
            // part of the program; proc macros run in the compiler.
            let normal = dep
                .dep_kinds
                .iter()
                .any(|k| k.kind == DependencyKind::Normal);
            let name = format!("{} v{}", pkg[&dep.pkg].name, pkg[&dep.pkg].version);
            if normal && !is_proc_macro(&dep.pkg) && built.contains(&name) {
                // A member is as close as what needs it, so it goes first.
                let member = in_workspace.contains(&dep.pkg);
                let (to, known) = (depth + usize::from(!member), depths.get(&dep.pkg));
                if known.is_none_or(|d| *d > to) {
                    depths.insert(&dep.pkg, to);
                    if member {
                        queue.push_front(&dep.pkg);
                    } else {
                        queue.push_back(&dep.pkg);
                    }
                }
            }
        }
    }
    let (members, deps): (Vec<&PackageId>, Vec<&PackageId>) =
        depths.keys().partition(|id| in_workspace.contains(*id));
    Ok(Graph {
        selected: roots.iter().map(|id| (*id).clone()).collect(),
        depths: depths.iter().map(|(id, n)| ((*id).clone(), *n)).collect(),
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

/// What tells one compilation of a build from the others. Charon's driver
/// (patch 0006 of the fork, `CargoUnit`) makes the same key of what `cargo`
/// passes it, and reads the variable named by it to know whether to translate.
fn unit_key(u: &Unit) -> String {
    let kind = match (u.bin.is_some(), u.tested) {
        (false, false) => "lib",
        (true, false) => "bin",
        (false, true) => "lib_test",
        (true, true) => "bin_test",
    };
    format!("{}-{}-{}-{kind}", u.package_name, u.version, u.rustc_name)
}

fn unit_var(u: &Unit) -> String {
    let key = unit_key(u);
    let name = key.replace(|c: char| !c.is_ascii_alphanumeric(), "_");
    format!("CHARON_UNIT_{name}")
}

/// Builds the workspace with Charon's driver as the compiler, which writes
/// a translation of each of `translated` to `dest`. `cargo` decides what to
/// compile. To it, the translation of a crate is a file the crate was made
/// from, and the variable that selects a crate one the crate reads, so it
/// compiles a crate again when either is no longer what it was, as it does
/// when a source file is not. A crate it finds unchanged keeps the
/// translation it has.
fn run_cargo(
    driver: &Driver,
    ws: &Workspace,
    translated: &[&Unit],
    dest: &Path,
) -> Result<ScriptCfgs> {
    let flags = CHARON_FLAGS.iter().chain(PER_CRATE_FLAGS).copied();
    let mut options = charon_options(flags);
    options.apply_preset();
    options.validate()?;
    options.dest_dir = Some(dest.to_owned());
    let options = serde_json::to_string(&options)?;
    let mut state = std::hash::DefaultHasher::new();
    (driver.id()?, &options).hash(&mut state);
    let state = format!("{:016x}", state.finish());

    let mut cmd = driver.cargo();
    cmd.current_dir(&ws.meta.workspace_root)
        .env("RUSTC_WRAPPER", &driver.path)
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .env("CHARON_USING_CARGO", "1")
        .env("CHARON_SELECT_UNITS", "1")
        .env("CHARON_RESOLVED_MIRI_SYSROOT", &driver.sysroot)
        .env("CHARON_ARGS", options)
        // Nothing of this build runs but build scripts and macros, and the
        // driver translates a crate whole each time it compiles it.
        .env("CARGO_INCREMENTAL", "0")
        .env("CARGO_PROFILE_DEV_DEBUG", "0")
        .env("CARGO_PROFILE_TEST_DEBUG", "0");
    for u in translated {
        cmd.env(unit_var(u), &state);
    }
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
    if translated.iter().any(|u| u.selected && u.bin.is_none()) {
        cmd.arg("--lib");
    }
    cmd.args(["--bins", "--locked", "--target"])
        .arg(target_lexicon::HOST.to_string())
        .args(["--message-format", "json-render-diagnostics"])
        .stdout(Stdio::piped());
    let mut child = cmd.spawn().context("running `cargo`")?;
    let messages = child.stdout.take().context("`cargo` has no output")?;
    let mut cfgs = ScriptCfgs::new();
    for message in Message::parse_stream(std::io::BufReader::new(messages)) {
        if let Message::BuildScriptExecuted(script) = message? {
            cfgs.insert(script.package_id, script.cfgs);
        }
    }
    if !child.wait()?.success() {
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

/// The translation in `dest` of each of `translated`. The driver names the
/// file of a unit by its key and, after a `-`, by the hash `cargo` has for the
/// way it compiles the unit, if it has one; it leaves none of another way.
fn translations(dest: &Path, translated: &[&Unit]) -> Result<Vec<PathBuf>> {
    let mut stems: Vec<(String, PathBuf)> = vec![];
    for entry in std::fs::read_dir(dest)? {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(stem) = name.to_str().and_then(|n| n.strip_suffix(".llbc.postcard")) {
            stems.push((stem.to_owned(), entry.path()));
        }
    }
    let file = |u: &&Unit| {
        let key = unit_key(u);
        let is_of_unit = |stem: &str| {
            let way = stem.strip_prefix(&key);
            let hash = way.map(|w| w.strip_prefix('-').unwrap_or(w));
            hash.is_some_and(|h| h.bytes().all(|c| c.is_ascii_alphanumeric()))
        };
        let mut found = stems.iter().filter(|(stem, _)| is_of_unit(stem));
        match (found.next(), found.next()) {
            (Some((_, file)), None) => Ok(file.clone()),
            (Some(_), Some(_)) => bail!("charon left several translations of `{}`", u.name),
            (None, _) => bail!(
                "charon wrote no translation of `{}`; its driver must be built with the \
                 patches this crate has for it",
                u.name
            ),
        }
    };
    translated.iter().map(file).collect()
}

/// Has Charon translate `translated`; gives the file of each, and what the
/// build scripts of the build told the compiler.
fn charon_files(
    charon: &Path,
    ws: &Workspace,
    translated: &[&Unit],
    dest: &Path,
) -> Result<(Vec<PathBuf>, ScriptCfgs)> {
    let driver = Driver::of(charon)?;
    std::fs::create_dir_all(dest)?;
    // The driver names its files from where `cargo` runs it.
    let dest = &dest.canonicalize()?;
    let cfgs = run_cargo(&driver, ws, translated, dest)?;
    Ok((translations(dest, translated)?, cfgs))
}

/// Translates the workspace at `dir` and its dependency closure into one crate.
/// Charon's translations are kept in `kept`, or with what the build under
/// Charon leaves in the target directory. Also gives the `--cfg`s of the
/// build scripts of that build.
pub(crate) fn translate(
    charon: &Path,
    ws: &Workspace,
    kept: Option<&Path>,
    stages: &mut crate::Stages,
) -> Result<(CrateData, ScriptCfgs)> {
    let units = units(ws)?;
    let tmp = tempfile::tempdir().context("creating a scratch directory")?;
    let in_target = ws
        .meta
        .target_directory
        .as_std_path()
        .join("baml-port-llbc");
    let dest = kept.unwrap_or(&in_target);
    // A crate kept in Rust is not translated: what the others use of it is
    // in their translations, without the bodies.
    let (translated, in_rust): (Vec<usize>, Vec<usize>) =
        (0..units.len()).partition(|&i| !ws.keeps_in_rust(&units[i]));
    let of = |ids: &[usize]| ids.iter().map(|&i| &units[i]).collect::<Vec<&Unit>>();
    let (files, cfgs) = charon_files(charon, ws, &of(&translated), dest)?;
    stages.part(&format!(
        "charon ({} of {} crates)",
        translated.len(),
        units.len()
    ));
    let (files, table) = renumber_all(&files, &translated, &units, tmp.path())?;
    let mut krates = files
        .iter()
        .map(|f| {
            CrateData::deserialize_from_file(f, SerializationFormat::Postcard)
                .with_context(|| format!("reading {}", f.display()))
        })
        .collect::<Result<Vec<_>>>()?;
    keep_overrides(&mut krates);
    plain_impl_names(&mut krates);
    let mut merged = merge(krates, ws.name.clone());
    // The merge keeps the file table, which is the same in every crate.
    for (file, read) in merged.translated.files.iter_mut().zip(table) {
        assert_eq!(file.name, read.name, "the merge changed the file table");
        file.contents = read.contents;
    }
    own_items(&mut merged.translated, &of(&in_rust));
    Ok((merged, cfgs))
}

/// Marks the items of `in_rust`, crates of the build that were not
/// translated, as the build's own, like those of the crates that were: to a
/// translation, an item of another crate is as foreign as one of `std`.
fn own_items(k: &mut TranslatedCrate, in_rust: &[&Unit]) {
    let names: BTreeSet<&str> = in_rust.iter().map(|u| u.name.as_str()).collect();
    let ids: Vec<ItemId> = k
        .item_names
        .iter()
        .filter(|(_, name)| {
            matches!(name.first(), Some(PathElem::Ident(krate, _)) if names.contains(krate.as_str()))
        })
        .map(|(id, _)| *id)
        .collect();
    for id in ids {
        if let Some(mut item) = k.get_item_mut(id) {
            item.item_meta().is_local = true;
        }
    }
}

/// Leaves the proofs of their bounds out of the types that impls are named by.
/// The merge tells by the names which items of two crates are the same, and
/// only the crate a type is from has the proofs.
fn plain_impl_names(krates: &mut [CrateData]) {
    let plain = |name: &mut Name| {
        name.map_elems(&mut |elem| {
            if let PathElem::Impl(of) = elem {
                of.dyn_visit_mut(|g: &mut GenericArgs| g.trait_refs = IndexVec::default());
            }
        });
    };
    for k in krates.iter_mut().map(|k| &mut k.translated) {
        k.item_names.values_mut().for_each(plain);
    }
}

/// Makes the methods of std's traits that an impl of some crate overrides look
/// as if they had no default: the merge drops a method with one that nothing
/// calls, the overrides included, and what calls `Read::read` may be std.
fn keep_overrides(krates: &mut [CrateData]) {
    let of_std = |k: &TranslatedCrate| -> BTreeMap<TraitDeclId, String> {
        let fmt = k.into_fmt();
        let named = k.trait_decls.iter().map(|d| {
            let name = d.item_meta.name.to_string_with_ctx(&fmt);
            (d.def_id, name)
        });
        named
            .filter(|(_, name)| matches!(name.split("::").next(), Some("core" | "alloc" | "std")))
            .collect()
    };
    let mut overridden: BTreeSet<(String, String)> = BTreeSet::new();
    for k in krates.iter().map(|k| &k.translated) {
        let names = of_std(k);
        for imp in k.trait_impls.iter().filter(|i| i.item_meta.is_local) {
            let Some(of) = names.get(&imp.impl_trait.id) else {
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
                    overridden.insert((of.clone(), m.skip_binder.name.to_string()));
                }
            }
        }
    }
    for k in krates.iter_mut().map(|k| &mut k.translated) {
        for (id, of) in of_std(k) {
            for m in &mut k.trait_decls[id].methods {
                let key = (of.clone(), m.skip_binder.name.to_string());
                if overridden.contains(&key) {
                    m.skip_binder.default = None;
                }
            }
        }
    }
}

// Charon's merge loads every crate into one process and then maps each crate's
// `FileId`s through that crate's own file table. But values are interned
// process-wide and `TraitParam` equality ignores its span, so a crate can end
// up holding another crate's interned value, spans and file ids included, and
// the remap then indexes past its table. So before merging, every crate is
// renumbered, alone in its own process, to one shared file table: shared
// values then carry valid ids, and the merge's remap is the identity.

/// Renumbers the translations in `files`, of the units numbered `own` among
/// `units`, to one file table, and gives the crates their names in the port;
/// returns the rewritten files, in the same order, and the table. The text of
/// the files is only in that, not in every crate.
fn renumber_all(
    files: &[PathBuf],
    own: &[usize],
    units: &[Unit],
    scratch: &Path,
) -> Result<(Vec<PathBuf>, Vec<File>)> {
    let exe = std::env::current_exe().context("locating this executable")?;
    let lists: Vec<PathBuf> = files
        .iter()
        .enumerate()
        .map(|(i, _)| scratch.join(format!("files_{i}.json")))
        .collect();
    let jobs: Vec<Vec<std::ffi::OsString>> = files
        .iter()
        .zip(&lists)
        .map(|(f, l)| vec!["list-files".into(), f.into(), l.into()])
        .collect();
    run_parallel(&exe, &jobs)?;
    let mut table: BTreeMap<FileName, File> = BTreeMap::new();
    // The libraries come first, so what one of them holds is not taken for a
    // file of a program in its package.
    let mut order: Vec<usize> = (0..files.len()).collect();
    order.sort_by_key(|&i| units[own[i]].bin.is_some());
    for i in order {
        let l = &lists[i];
        let list: Vec<File> = serde_json::from_reader(std::io::BufReader::new(
            std::fs::File::open(l).with_context(|| format!("opening {}", l.display()))?,
        ))?;
        for mut f in list {
            units::rename_file(&mut f, &units[own[i]], units);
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
    let table_path = scratch.join("files.json");
    let without_text = |f: &File| File {
        contents: None,
        ..f.clone()
    };
    let shared = Shared {
        files: table.iter().map(without_text).collect(),
        units: units.to_vec(),
    };
    serde_json::to_writer(std::fs::File::create(&table_path)?, &shared)?;
    let outs: Vec<PathBuf> = files
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let name = f
                .file_name()
                .map_or_else(|| i.to_string(), |n| n.to_string_lossy().into_owned());
            scratch.join(format!("renumbered_{i}_{name}"))
        })
        .collect();
    let jobs: Vec<Vec<std::ffi::OsString>> = files
        .iter()
        .zip(&outs)
        .enumerate()
        .map(|(i, (f, o))| {
            vec![
                "renumber".into(),
                f.into(),
                own[i].to_string().into(),
                table_path.clone().into(),
                o.into(),
            ]
        })
        .collect();
    run_parallel(&exe, &jobs)?;
    Ok((outs, table))
}

/// Runs `exe` once per argument list, as many at a time as there are cores.
fn run_parallel(exe: &Path, jobs: &[Vec<std::ffi::OsString>]) -> Result<()> {
    let width = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
    for chunk in jobs.chunks(width) {
        let mut children = vec![];
        for args in chunk {
            let child = Command::new(exe)
                .args(args)
                .spawn()
                .with_context(|| format!("running {}", exe.display()))?;
            children.push((args, child));
        }
        for (args, mut child) in children {
            if !child.wait()?.success() {
                bail!("{} {:?} failed", exe.display(), args);
            }
        }
    }
    Ok(())
}

/// Writes the file table of the per-crate translation `file` to `out` as JSON.
pub(crate) fn list_files(file: &Path, out: &Path) -> Result<()> {
    let k = CrateData::deserialize_from_file(file, SerializationFormat::Postcard)
        .with_context(|| format!("reading {}", file.display()))?;
    let files: Vec<&File> = k.translated.files.iter().collect();
    serde_json::to_writer(std::fs::File::create(out)?, &files)?;
    Ok(())
}

/// What every translation is rewritten with.
#[derive(Serialize, Deserialize)]
struct Shared {
    files: Vec<File>,
    units: Vec<Unit>,
}

/// Rewrites `file`, the translation of the unit numbered `own`, to use the
/// file table and the crate names in `shared`.
pub(crate) fn renumber(file: &Path, own: usize, shared: &Path, out: &Path) -> Result<()> {
    let mut k = CrateData::deserialize_from_file(file, SerializationFormat::Postcard)
        .with_context(|| format!("reading {}", file.display()))?;
    let Shared {
        files: table,
        units,
    } = serde_json::from_reader(std::io::BufReader::new(std::fs::File::open(shared)?))?;
    units::rename(&mut k.translated, &units[own], &units)?;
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
    k.translated.files = IndexVec::new();
    k.translated
        .dyn_visit_mut(|id: &mut FileId| *id = map[id.index()]);
    k.translated.files = table.into_iter().collect();
    k.serialize_to_files(vec![(out.to_owned(), SerializationFormat::Postcard)], true)
        .map_err(|()| anyhow::anyhow!("writing {}", out.display()))
}
