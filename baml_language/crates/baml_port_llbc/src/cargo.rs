//! Translates a Cargo workspace and every crate it depends on into one LLBC crate.
//!
//! Each crate is translated as a local crate, so all of them get the same MIR and
//! all of their bodies; the versions are the ones `Cargo.lock` pins. Workspace
//! members are translated with their unit tests, dependencies without (their
//! dev-dependencies are not in the lock file).

use anyhow::{Context, Result, bail};
use cargo_metadata::{DependencyKind, Metadata, MetadataCommand, Package, PackageId};
use charon_lib::ast::{
    AstVisitable, File, FileId, FileName, FunSource, GenericArgs, IndexVec, Name, PathElem,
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
use std::path::{Path, PathBuf};
use std::process::Command;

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
    /// Whether the members' unit tests are ported, which needs their
    /// dev-dependencies to build under Charon.
    pub tests: bool,
}

impl Workspace {
    /// The workspace at `dir`, or the part of it that `package` and the
    /// members it depends on are, as `cargo -p` would build.
    pub(crate) fn load(dir: &Path, package: Option<&str>, tests: bool) -> Result<Workspace> {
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
            tests,
        })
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

/// Runs `charon cargo` in `dir` with per-crate output in `dest`.
fn run_charon(
    charon: &Path,
    dir: &Path,
    dest: &Path,
    test: bool,
    cargo_args: &[String],
) -> Result<()> {
    let mut cmd = Command::new(charon);
    cmd.current_dir(dir)
        .arg("cargo")
        .args(CHARON_FLAGS)
        .args(PER_CRATE_FLAGS)
        .arg("--dest")
        .arg(dest);
    if test {
        cmd.arg("--test");
    }
    cmd.arg("--").args(cargo_args).arg("--locked");
    let status = cmd
        .status()
        .with_context(|| format!("running {}", charon.display()))?;
    if !status.success() {
        let hint = if test {
            "; with `--no-tests` the members' dev-dependencies need not build"
        } else {
            ""
        };
        bail!(
            "charon failed in {} for {}{hint}",
            dir.display(),
            cargo_args.join(" ")
        );
    }
    Ok(())
}

/// One run of Charon.
struct Batch {
    /// Indices of the units it is for.
    units: Vec<usize>,
    args: Vec<String>,
    test: bool,
}

/// The runs that translate `units`. Charon selects and writes crates by name,
/// so each crate that shares its name has a run of its own.
fn batches(units: &[Unit], tests: bool) -> Vec<Batch> {
    let mut names: BTreeMap<&str, usize> = BTreeMap::new();
    for u in units {
        *names.entry(&u.rustc_name).or_default() += 1;
    }
    let shared: BTreeSet<&PackageId> = units
        .iter()
        .filter(|u| names[u.rustc_name.as_str()] > 1)
        .map(|u| &u.package)
        .collect();
    let mut batches = vec![];
    for member in [true, false] {
        let of_group = || units.iter().enumerate().filter(|(_, u)| u.member == member);
        // A library other members need is compiled with and without its tests,
        // and Charon writes both to one file. One job at a time, the one that
        // nothing waits for, with the tests, comes last.
        let jobs = (member && tests).then(|| "--jobs=1".to_owned());
        let together: Vec<usize> = of_group()
            .filter(|(_, u)| !shared.contains(&u.package))
            .map(|(i, _)| i)
            .collect();
        if !together.is_empty() {
            let packages: BTreeSet<&str> = together.iter().map(|&i| &*units[i].spec).collect();
            let mut args: Vec<String> = packages
                .into_iter()
                .flat_map(|p| ["-p".to_owned(), p.to_owned()])
                .collect();
            // Cargo rejects `--lib` when no package given has a library.
            if together.iter().any(|&i| units[i].bin.is_none()) {
                args.push("--lib".to_owned());
            }
            if member {
                args.push("--bins".to_owned());
            }
            args.extend(jobs.clone());
            batches.push(Batch {
                units: together,
                args,
                test: member && tests,
            });
        }
        for (i, u) in of_group().filter(|(_, u)| shared.contains(&u.package)) {
            let mut args = vec!["-p".to_owned(), u.spec.clone()];
            match &u.bin {
                Some(bin) => args.extend(["--bin".to_owned(), bin.clone()]),
                None => args.push("--lib".to_owned()),
            }
            args.extend(jobs.clone());
            batches.push(Batch {
                units: vec![i],
                args,
                test: member && tests,
            });
        }
    }
    batches
}

/// Translates the workspace at `dir` and its dependency closure into one crate.
/// With `kept`, Charon's translations are kept there, and a batch whose
/// translation is there already is not run again.
pub(crate) fn translate(
    charon: &Path,
    dir: &Path,
    ws: &Workspace,
    kept: Option<&Path>,
) -> Result<CrateData> {
    let units = units(&ws.meta, &ws.graph)?;

    let tmp = tempfile::tempdir().context("creating a scratch directory")?;
    let out = kept.unwrap_or(tmp.path());
    let built = std::fs::metadata(charon).and_then(|m| m.modified());
    let charon_id = built.with_context(|| format!("finding {}", charon.display()))?;
    let mut files = vec![None; units.len()];
    for (n, batch) in batches(&units, ws.tests).iter().enumerate() {
        let dest = out.join(format!("batch_{n}"));
        let done = out.join(format!("batch_{n}.done"));
        // A kept batch is of the same crates when the same Charon was run with
        // the same arguments.
        let args = format!("{charon_id:?} {}", batch.args.join(" "));
        if std::fs::read_to_string(&done).ok().as_ref() != Some(&args) {
            if dest.exists() {
                std::fs::remove_dir_all(&dest)?;
            }
            run_charon(charon, dir, &dest, batch.test, &batch.args)?;
            std::fs::write(&done, args)?;
        }
        for entry in std::fs::read_dir(&dest)? {
            let entry = entry?;
            let file_name = entry.file_name().to_string_lossy().into_owned();
            let krate = file_name.split('.').next().unwrap_or_default();
            let own = batch.units.iter().find(|i| units[**i].rustc_name == krate);
            if let Some(&i) = own {
                files[i] = Some(entry.path());
            }
        }
    }
    let files = files
        .into_iter()
        .zip(&units)
        .map(|(f, u)| f.with_context(|| format!("charon wrote no translation of `{}`", u.name)))
        .collect::<Result<Vec<PathBuf>>>()?;
    let (files, table) = renumber_all(&files, &units, tmp.path())?;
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
    Ok(merged)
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

/// Renumbers the translations in `files`, one for each of `units`, to one file
/// table, and gives the crates their names in the port; returns the rewritten
/// files, in the same order, and the table. The text of the files is only in
/// that, not in every crate.
fn renumber_all(
    files: &[PathBuf],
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
    let mut order: Vec<usize> = (0..units.len()).collect();
    order.sort_by_key(|&i| units[i].bin.is_some());
    for i in order {
        let l = &lists[i];
        let list: Vec<File> = serde_json::from_reader(std::io::BufReader::new(
            std::fs::File::open(l).with_context(|| format!("opening {}", l.display()))?,
        ))?;
        for mut f in list {
            units::rename_file(&mut f, &units[i], units);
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
                i.to_string().into(),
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
