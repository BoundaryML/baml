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
use cargo_metadata::{
    DependencyKind, Message, Metadata, MetadataCommand, Package, PackageId, Target,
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
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::Stages;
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
    /// the bodies of its functions.
    fn keeps_in_rust(&self, unit: &Unit) -> bool {
        let deep = self.max_depth.is_some_and(|max| unit.depth > max);
        let mapped = unit.name == crate::tokio_table::CRATE;
        !unit.selected && (deep || mapped || self.leaves.contains(&unit.name))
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

/// What the build under Charon wrote.
pub(crate) struct Translations {
    units: Vec<Unit>,
    /// The numbers, among `units`, of the units that were translated.
    translated: Vec<usize>,
    /// The translation of each of `translated`.
    files: Vec<PathBuf>,
}

/// Translates the crates of `ws`, each on its own. Charon's translations are
/// kept in `kept`, or with what the build under Charon leaves in the target
/// directory. Also gives the `--cfg`s of the build scripts of that build.
pub(crate) fn translate(
    charon: &Path,
    ws: &Workspace,
    kept: Option<&Path>,
    stages: &mut Stages,
) -> Result<(Translations, ScriptCfgs)> {
    let units = units(ws)?;
    let in_target = ws
        .meta
        .target_directory
        .as_std_path()
        .join("baml-port-llbc");
    let dest = kept.unwrap_or(&in_target);
    // A crate kept in Rust is not translated: what the others use of it is
    // in their translations, without the bodies.
    let translated: Vec<usize> = (0..units.len())
        .filter(|&i| !ws.keeps_in_rust(&units[i]))
        .collect();
    let of_translated: Vec<&Unit> = translated.iter().map(|&i| &units[i]).collect();
    let (files, cfgs) = charon_files(charon, ws, &of_translated, dest)?;
    stages.part(&format!(
        "charon ({} of {} crates)",
        translated.len(),
        units.len()
    ));
    let translations = Translations {
        units,
        translated,
        files,
    };
    Ok((translations, cfgs))
}

impl Translations {
    /// One crate of what the crates the port is of reach in all of them.
    pub(crate) fn merge(&self, ws: &Workspace, stages: &mut Stages) -> Result<CrateData> {
        let tmp = tempfile::tempdir().context("creating a scratch directory")?;
        let listed = self.list(tmp.path())?;
        stages.part("list files");
        let roots: BTreeSet<String> = (self.units.iter().filter(|u| u.selected))
            .map(|u| u.name.clone())
            .collect();
        let in_rust: Vec<&Unit> = (self.units.iter())
            .filter(|u| ws.keeps_in_rust(u))
            .collect();
        // The bodies that the roots cannot reach, going by what each crate
        // says alone, are not read. Only the merged crate tells what is
        // reached: if that is one of those bodies after all, the crates are
        // read whole.
        let mut reached = Some(prune::may_reach(&listed.outlines));
        loop {
            let (files, left_out) = self.renumber(&listed, reached.as_deref(), tmp.path())?;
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
    /// The unit each translation is of, by its number among all units.
    fn numbered(&self) -> impl Iterator<Item = (usize, &PathBuf)> {
        self.translated.iter().copied().zip(&self.files)
    }

    /// Reads each translation in a process of its own, and makes one file
    /// table of theirs.
    fn list(&self, scratch: &Path) -> Result<Listed> {
        let units = &self.units;
        let exe = std::env::current_exe().context("locating this executable")?;
        let units_path = scratch.join("units.json");
        let to = std::io::BufWriter::new(std::fs::File::create(&units_path)?);
        serde_json::to_writer(to, units)?;
        let lists: Vec<PathBuf> = (self.translated.iter())
            .map(|own| scratch.join(format!("files_{own}.json")))
            .collect();
        let jobs: Vec<Vec<std::ffi::OsString>> = (self.numbered().zip(&lists))
            .map(|((own, f), l)| {
                vec![
                    "list-files".into(),
                    f.into(),
                    own.to_string().into(),
                    units_path.clone().into(),
                    l.into(),
                ]
            })
            .collect();
        run_parallel(&exe, &jobs)?;
        let read = |l: &PathBuf| -> Result<Listing> {
            let file =
                std::fs::File::open(l).with_context(|| format!("opening {}", l.display()))?;
            Ok(serde_json::from_reader(std::io::BufReader::new(file))?)
        };
        let listings: Vec<Listing> = lists.par_iter().map(read).collect::<Result<_>>()?;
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
                units: units.clone(),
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
}

/// Writes to `out`, as JSON, the file table of the per-crate translation
/// `file` of the unit numbered `own` of `units`, how many items it has, and
/// what they mention.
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
