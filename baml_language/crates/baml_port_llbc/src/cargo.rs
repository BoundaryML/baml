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
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;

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

/// The workspace members and the crates they need at run time on the host,
/// in lock-file order.
pub(crate) struct Graph {
    pub members: Vec<PackageId>,
    pub deps: Vec<PackageId>,
}

/// The packages a build compiles, as `name v1.2.3`. `cargo metadata` also
/// lists optional dependencies that no feature turns on.
fn built(meta: &Metadata) -> Result<BTreeSet<String>> {
    let output = Command::new("cargo")
        .current_dir(&meta.workspace_root)
        .args(["tree", "--locked", "--workspace", "--edges", "normal"])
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

pub(crate) fn graph(meta: &Metadata) -> Result<Graph> {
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
    let built = built(meta)?;
    let members: BTreeSet<&PackageId> = meta.workspace_members.iter().collect();
    let mut seen: BTreeSet<&PackageId> = BTreeSet::new();
    let mut stack: Vec<&PackageId> = members.iter().copied().collect();
    while let Some(id) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        for dep in &nodes[id].deps {
            // A crate reached only through dev- or build-dependencies is not
            // part of the program; proc macros run in the compiler.
            let normal = dep
                .dep_kinds
                .iter()
                .any(|k| k.kind == DependencyKind::Normal);
            let name = format!("{} v{}", pkg[&dep.pkg].name, pkg[&dep.pkg].version);
            if normal && !is_proc_macro(&dep.pkg) && built.contains(&name) {
                stack.push(&dep.pkg);
            }
        }
    }
    let deps: Vec<PackageId> = seen
        .into_iter()
        .filter(|id| !members.contains(id))
        .cloned()
        .collect();
    let mut by_name: BTreeMap<String, Vec<&PackageId>> = BTreeMap::new();
    for id in members.iter().copied().chain(&deps) {
        by_name
            .entry(pkg[id].name.replace('-', "_"))
            .or_default()
            .push(id);
    }
    if let Some((name, ids)) = by_name.iter().find(|(_, ids)| ids.len() > 1) {
        let versions: Vec<String> = ids.iter().map(|id| pkg[id].version.to_string()).collect();
        bail!(
            "crate `{name}` is needed in several versions ({}); Charon names its output by crate, so they would overwrite each other",
            versions.join(", ")
        );
    }
    Ok(Graph {
        members: members.into_iter().cloned().collect(),
        deps,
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
        bail!(
            "charon failed in {} for {}",
            dir.display(),
            cargo_args.join(" ")
        );
    }
    Ok(())
}

/// Translates the workspace at `dir` and its dependency closure into one crate.
pub(crate) fn translate(charon: &Path, dir: &Path) -> Result<CrateData> {
    let meta = MetadataCommand::new()
        .current_dir(dir)
        .other_options(vec![
            "--locked".to_owned(),
            "--filter-platform".to_owned(),
            target_lexicon::HOST.to_string(),
        ])
        .exec()
        .context("running `cargo metadata`")?;
    let graph = graph(&meta)?;
    let pkg: BTreeMap<&PackageId, &Package> = meta.packages.iter().map(|p| (&p.id, p)).collect();
    let spec = |id: &PackageId| format!("{}@{}", pkg[id].name, pkg[id].version);

    let tmp = tempfile::tempdir().context("creating a scratch directory")?;
    let members_dir = tmp.path().join("members");
    let deps_dir = tmp.path().join("deps");
    let mut args: Vec<String> = vec![];
    for id in &graph.members {
        args.extend(["-p".to_owned(), spec(id)]);
    }
    // Cargo rejects `--lib` when no package given has a library.
    let has_lib = |id: &PackageId| {
        pkg[id]
            .targets
            .iter()
            .any(|t| t.is_lib() || t.is_proc_macro())
    };
    if graph.members.iter().any(has_lib) {
        args.push("--lib".to_owned());
    }
    args.push("--bins".to_owned());
    // A library other members need is compiled with and without its tests,
    // and Charon writes both to one file. One job at a time, the one that
    // nothing waits for, with the tests, comes last.
    args.push("--jobs=1".to_owned());
    run_charon(charon, dir, &members_dir, true, &args)?;
    if !graph.deps.is_empty() {
        let mut args: Vec<String> = vec![];
        for id in &graph.deps {
            args.extend(["-p".to_owned(), spec(id)]);
        }
        args.push("--lib".to_owned());
        run_charon(charon, dir, &deps_dir, false, &args)?;
    }

    let mut files: Vec<PathBuf> = [&members_dir, &deps_dir]
        .into_iter()
        .filter(|d| d.exists())
        .map(std::fs::read_dir)
        .collect::<std::io::Result<Vec<_>>>()?
        .into_iter()
        .flatten()
        .map(|e| e.map(|e| e.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    // Merge in a fixed order so the output does not depend on the file system.
    files.sort();
    let files = renumber_all(&files, tmp.path())?;
    let mut krates = files
        .iter()
        .map(|f| {
            CrateData::deserialize_from_file(f, SerializationFormat::Postcard)
                .with_context(|| format!("reading {}", f.display()))
        })
        .collect::<Result<Vec<_>>>()?;
    keep_overrides(&mut krates);
    plain_impl_names(&mut krates);
    let name = meta
        .root_package()
        .or_else(|| graph.members.first().map(|id| pkg[id]))
        .map_or_else(|| "workspace".to_owned(), |p| p.name.replace('-', "_"));
    Ok(merge(krates, name))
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

/// Renumbers the per-crate files in `files` to one file table; returns the
/// renumbered files, in the same order.
fn renumber_all(files: &[PathBuf], scratch: &Path) -> Result<Vec<PathBuf>> {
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
    for l in &lists {
        let list: Vec<File> = serde_json::from_reader(std::io::BufReader::new(
            std::fs::File::open(l).with_context(|| format!("opening {}", l.display()))?,
        ))?;
        for f in list {
            // Prefer a copy that kept the source text.
            let keep = table
                .get(&f.name)
                .is_none_or(|old| old.contents.is_none() && f.contents.is_some());
            if keep {
                table.insert(f.name.clone(), f);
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
    serde_json::to_writer(std::fs::File::create(&table_path)?, &table)?;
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
        .map(|(f, o)| {
            vec![
                "renumber".into(),
                f.into(),
                table_path.clone().into(),
                o.into(),
            ]
        })
        .collect();
    run_parallel(&exe, &jobs)?;
    Ok(outs)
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

/// Rewrites the per-crate translation `file` to use the file table in `table`.
pub(crate) fn renumber(file: &Path, table: &Path, out: &Path) -> Result<()> {
    let mut k = CrateData::deserialize_from_file(file, SerializationFormat::Postcard)
        .with_context(|| format!("reading {}", file.display()))?;
    let table: Vec<File> =
        serde_json::from_reader(std::io::BufReader::new(std::fs::File::open(table)?))?;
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
