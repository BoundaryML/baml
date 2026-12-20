//! Ports a Rust crate to BAML through Charon's LLBC.

#![allow(
    clippy::many_single_char_names,
    reason = "IR walkers name nodes by the initial of their kind"
)]

mod ahead;
mod any_error;
mod as_ref;
mod awaits;
mod boundary;
mod byte_compares;
mod cargo;
mod checks;
mod chosen;
mod content;
mod conventions;
mod conversions;
mod copies;
mod cows;
mod cx;
mod debug;
mod defaults;
mod derefs;
mod dispatch;
mod drops;
mod dyn_calls;
mod early_exits;
mod emit;
mod equality;
mod facts;
mod fill;
mod format;
mod forward_breaks;
mod frees;
mod fresh;
mod futures;
mod inline;
mod inst;
mod ir;
mod item_writes;
mod iter;
mod kept;
mod location;
mod lower;
mod mentions;
mod merge;
mod names;
mod newtypes;
mod noted;
mod os;
mod outline;
mod overflow;
mod par;
mod parts;
mod passes;
mod patch;
mod patched;
mod process;
mod promoted;
mod prune;
mod reached;
mod results;
mod scans;
mod settle;
mod shim;
mod sizes;
mod slice_casts;
mod somes;
mod specialize;
mod stand_ins;
mod statics;
mod std_collections;
mod std_combinators;
mod std_enums;
mod std_num;
mod std_path;
mod std_str;
mod std_sync;
mod std_table;
mod support;
mod threads;
mod times;
mod tokio_table;
mod traits;
mod units;
mod views;
mod visit;
mod writes;

use anyhow::{Context, Result, bail};
use charon_lib::export::CrateData;
use charon_lib::options::SerializationFormat;
use clap::{Parser, Subcommand};
use rayon::prelude::*;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A port is millions of small allocations, which the system allocator is
/// slow at, and slower still from many threads.
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
    /// The BAML project directory to write.
    #[arg(long, global = true, default_value = "baml_port")]
    out: PathBuf,
    /// The `baml-cli` to check the port with. Given, functions BAML rejects
    /// stay in Rust, and the port repeats until BAML accepts it.
    #[arg(long = "baml-cli", global = true, env = "BAML_CLI")]
    checker: Option<PathBuf>,
    /// Print how long each stage takes, to stderr.
    #[arg(long, global = true, hide = true)]
    timings: bool,
}

/// How long each stage of a port takes, when asked for.
struct Stages {
    on: bool,
    since: std::time::Instant,
    /// When the last part of the stage that is running was done.
    part_since: std::time::Instant,
}

impl Stages {
    fn new(on: bool) -> Stages {
        let now = std::time::Instant::now();
        Stages {
            on,
            since: now,
            part_since: now,
        }
    }

    fn done(&mut self, stage: &str) {
        self.print(stage, self.since.elapsed());
        self.since = std::time::Instant::now();
        self.part_since = self.since;
    }

    /// A part of the stage that is running is done; the stage goes on.
    fn part(&mut self, part: &str) {
        self.beside(part, self.part_since.elapsed());
        self.part_since = std::time::Instant::now();
    }

    /// A part of the stage that is running took `took` while its other
    /// parts went on.
    fn beside(&self, part: &str, took: std::time::Duration) {
        self.print(&format!("  {part}"), took);
    }

    fn print(&self, what: &str, took: std::time::Duration) {
        if self.on {
            let took = took.as_secs_f64();
            // Timings are for whoever asked; a closed stderr loses nothing.
            let _ = writeln!(std::io::stderr().lock(), "{what}: {took:.1}s");
        }
    }
}

#[derive(Subcommand)]
enum Cmd {
    /// Port one Rust file (a library crate root), tests included.
    Rustc {
        file: PathBuf,
        /// The `charon` binary, built from the revision this crate depends on.
        #[arg(long, env = "CHARON", default_value = "charon")]
        charon: PathBuf,
    },
    /// Port the Cargo workspace in `dir` with every crate it depends on, at the
    /// versions `Cargo.lock` pins; the members' unit tests are included.
    Cargo {
        dir: PathBuf,
        /// A crate, or the path of a module, type or function, to keep in
        /// Rust. Ported code calls it through bindings; only what can't cross
        /// the boundary is ported with its callers.
        #[arg(long = "leaf")]
        leaves: Vec<String>,
        /// Keep crates in Rust, as `--leaf` does, that are more than this many
        /// uses away from the workspace: 0 ports only its members, 1 also the
        /// crates that define what their code names, whichever crate
        /// re-exports it, 2 also the crates that define what those name.
        #[arg(long)]
        max_depth: Option<usize>,
        /// The workspace member to port, with the members it depends on;
        /// all members when not given.
        #[arg(long, short)]
        package: Option<String>,
        /// Leave out the members' unit tests, whose dev-dependencies then
        /// need not build under Charon.
        #[arg(long)]
        no_tests: bool,
        #[arg(long, env = "CHARON", default_value = "charon")]
        charon: PathBuf,
        /// Keep Charon's translations in this directory instead of in the
        /// target directory of the build under Charon.
        #[arg(long, hide = true)]
        charon_out: Option<PathBuf>,
    },
    /// Port an LLBC file (JSON) Charon already wrote. With no sources at
    /// hand, the bindings of bound functions only panic.
    Llbc { file: PathBuf },
    /// Write the native crate behind a port's `rust function`s, from the
    /// `shim.json` the port wrote.
    Fill,
    /// Internal to `cargo`: write a per-crate translation's file table and
    /// what its items mention.
    #[command(hide = true)]
    ListFiles {
        file: PathBuf,
        own: usize,
        units: PathBuf,
        out: PathBuf,
    },
    /// Internal to `cargo`: renumber a per-crate translation's files and
    /// items, and rename its crates.
    #[command(hide = true)]
    Renumber {
        file: PathBuf,
        own: usize,
        shared: PathBuf,
        out: PathBuf,
        left_out: PathBuf,
        #[arg(long)]
        reached: Option<PathBuf>,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let mut stages = Stages::new(cli.timings);
    let times = times::Times::of(&cli.out)?;
    let (mut data, mut sources, ahead) = match &cli.command {
        Cmd::Llbc { file } => (
            CrateData::deserialize_from_file(file, SerializationFormat::Json)
                .with_context(|| format!("reading {}", file.display()))?,
            patch::Sources::default(),
            None,
        ),
        Cmd::Rustc { file, charon } => {
            std::fs::create_dir_all(&cli.out)?;
            let llbc = cli.out.join("crate.llbc");
            let status = Command::new(charon)
                .arg("rustc")
                .args(cargo::single_crate_flags())
                .arg("--dest-file")
                .arg(&llbc)
                .args(["--", "--test", "--crate-type=lib", "--edition=2021"])
                .arg(file)
                .status()
                .with_context(|| format!("running {}", charon.display()))?;
            if !status.success() {
                bail!("charon failed on {}", file.display());
            }
            let data = CrateData::deserialize_from_file(&llbc, SerializationFormat::Json)
                .with_context(|| format!("reading {}", llbc.display()))?;
            let krate = data.translated.crate_name.clone();
            (data, patch::from_file(file, &krate, &cli.out)?, None)
        }
        Cmd::Cargo {
            dir,
            leaves,
            max_depth,
            package,
            no_tests,
            charon,
            charon_out,
        } => {
            let dir = &dir
                .canonicalize()
                .with_context(|| format!("finding {}", dir.display()))?;
            let scope = cargo::Scope {
                package: package.as_deref(),
                tests: !no_tests,
                leaves,
                max_depth: *max_depth,
            };
            let ws = cargo::Workspace::load(dir, &scope)?;
            stages.part("workspace");
            let (translations, cfgs) =
                cargo::translate(charon, &ws, charon_out.as_deref(), &mut stages)?;
            // The copies of the sources need nothing of the merged crate,
            // nor does the check of the crates the bindings depend on.
            let (data, sources, copying) = std::thread::scope(|s| {
                let units = translations.units().to_vec();
                let merging = s.spawn(|| translations.merge(&ws, &mut stages));
                let started = std::time::Instant::now();
                let sources =
                    patch::from_cargo(dir, &cli.out, &ws, &units, cfgs).and_then(|sources| {
                        let ahead = match &cli.checker {
                            Some(baml_cli) => ahead::Ahead::start(&cli.out, baml_cli, &sources)?,
                            None => None,
                        };
                        Ok((sources, ahead))
                    });
                let copying = started.elapsed();
                let data = merging
                    .join()
                    .unwrap_or_else(|e| std::panic::resume_unwind(e));
                (data, sources, copying)
            });
            stages.beside("sources", copying);
            stages.done("translate");
            let (sources, ahead) = sources?;
            (data?, sources, ahead)
        }
        Cmd::Fill => {
            let baml_cli = cli.checker.as_deref().unwrap_or(Path::new("baml-cli"));
            return match fill::fill(&cli.out, baml_cli)? {
                fill::Filled::Crate(_) | fill::Filled::Nothing => Ok(()),
                fill::Filled::Ice(diags) => anyhow::bail!(
                    "the BAML compiler failed on {}",
                    diags
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            };
        }
        Cmd::ListFiles {
            file,
            own,
            units,
            out,
        } => return cargo::list_files(file, *own, units, out),
        Cmd::Renumber {
            file,
            own,
            shared,
            out,
            left_out,
            reached,
        } => return cargo::renumber(file, *own, shared, out, left_out, reached.as_deref()),
    };
    let ov = boundary::Overrides {
        leaves: match cli.command {
            Cmd::Cargo {
                leaves, max_depth, ..
            } => {
                let deeper = |c: &&patch::Krate| {
                    max_depth.is_some_and(|max| c.depth.is_none_or(|d| d > max))
                };
                let deep = sources.crates.values().filter(deeper);
                let named = leaves.iter().map(|l| l.replace('-', "_"));
                let mapped = std::iter::once(tokio_table::CRATE.to_owned());
                named
                    .chain(deep.map(|c| c.name.clone()))
                    .chain(mapped)
                    .collect()
            }
            _ => BTreeSet::new(),
        },
        ..boundary::Overrides::default()
    };
    let openable = derefs::openable(&cx::Cx::new(&data.translated), &sources);
    sources.open(&openable)?;
    let all: Vec<_> = data.translated.fun_decls.iter().map(|d| d.def_id).collect();
    awaits::run_through(&mut data.translated);
    forward_breaks::unwrap(&mut data.translated);
    let forwards = conversions::Forwards::of(&data.translated);
    conversions::resolve(&mut data.translated, &forwards, &all);
    overflow::fold(&mut data.translated);
    byte_compares::restore(&mut data.translated);
    dyn_calls::restore(&mut data.translated);
    promoted::sink(&mut data.translated);
    early_exits::restore(&mut data.translated);
    stages.done("passes");
    port(
        &mut data,
        &sources,
        cli.checker.as_deref(),
        ov,
        Rust { times, ahead },
        &mut stages,
    )
}

/// What the check of a port's bindings goes by.
struct Rust {
    times: times::Times,
    ahead: Option<ahead::Ahead>,
}

/// Ports `data` into the BAML project `out`: settles what stays in Rust,
/// writes the port, and checks it. An error either compiler finds is one of
/// this tool, so the port fails with the functions that have them.
fn port(
    data: &mut CrateData,
    sources: &patch::Sources,
    baml_cli: Option<&Path>,
    ov: boundary::Overrides,
    rust: Rust,
    stages: &mut Stages,
) -> Result<()> {
    let scalars = newtypes::scalars(&cx::Cx::new(&data.translated), &ov);
    slice_casts::rewrite(&mut data.translated, &scalars);
    inline::rewrite(&mut data.translated);
    stages.done("rewrites");
    let mut choices = settle::Choices {
        ov,
        scalars,
        conventions: conventions::Conventions::default(),
        specializer: specialize::Specializer::default(),
        scans: scans::Scans::default(),
        mentions: mentions::Mentions::default(),
        found: boundary::Memo::default(),
        outlines: outline::Memo::default(),
        opened: std::cell::RefCell::default(),
        facts: std::sync::Arc::default(),
        binds: baml_cli.is_some(),
    };
    settle::settle(
        data,
        sources,
        &mut choices,
        stages,
        |cx, boundary, port, stages| check(cx, boundary, sources, &port, baml_cli, rust, stages),
    )
}

/// Writes `port` and checks it.
fn check(
    cx: &cx::Cx,
    boundary: &boundary::Boundary,
    sources: &patch::Sources,
    port: &Port,
    baml_cli: Option<&Path>,
    rust: Rust,
    stages: &mut Stages,
) -> Result<()> {
    let Rust { times, ahead } = rust;
    let out = times.out();
    let layout = write(cx, boundary, sources, port, out)?;
    stages.done("write");
    let Some(baml_cli) = baml_cli else {
        return Ok(());
    };
    let errors = checks::check(baml_cli, out)?;
    stages.done("check");
    if !errors.is_empty() {
        bail!(
            "BAML rejects {} places in the port, a bug in this tool:\n{}",
            errors.len(),
            layout.describe(&errors)
        );
    }
    let rust = match fill::fill(out, baml_cli)? {
        fill::Filled::Crate(rust) => rust,
        fill::Filled::Nothing => return Ok(()),
        fill::Filled::Ice(errors) => bail!(
            "the BAML compiler failed on parts of the port:\n{}",
            layout.describe(&errors)
        ),
    };
    stages.done("fill");
    match ahead {
        // What it compiled is of the sources as they were at some time
        // since it started: a file written since must not have the time it
        // had before.
        Some(ahead) => {
            ahead.finish()?;
            stages.part("check ahead");
        }
        None => times.keep()?,
    }
    let errors = checks::rust_check(&out.join("baml_native"))?;
    stages.done("rust check");
    if !errors.is_empty() {
        bail!(
            "rustc rejects {} places in the bindings, a bug in this tool:\n{}",
            errors.len(),
            checks::describe_rust(&rust, &errors)
        );
    }
    Ok(())
}

/// The port for one boundary.
struct Port {
    files: BTreeMap<Vec<String>, Vec<baml_codegen::Item>>,
    spec: shim::Spec,
}

/// What the functions that run as BAML for `boundary` are lowered to, but
/// those of `later`, whose calls are yet to go to copies; `only` those
/// given when some are. `cx` then has what they have no BAML for.
fn lower(
    cx: &cx::Cx,
    boundary: &boundary::Boundary,
    later: &BTreeSet<charon_lib::ast::FunDeclId>,
    only: Option<&BTreeSet<charon_lib::ast::FunDeclId>>,
    stages: &mut Stages,
) -> Vec<(Vec<String>, baml_codegen::Item)> {
    cx.bind_rust(boundary);
    *cx.dispatched.borrow_mut() = traits::dispatched(cx, boundary);
    stages.done("dispatch");
    for g in cx.k.global_decls.iter() {
        if let charon_lib::ast::ConstantExprKind::Call(f, _) = g.value.kind()
            && let Some(f) = f.kind.as_fun()
            && boundary.is_bound(*f)
        {
            cx.rust_initialized.borrow_mut().insert(g.def_id, *f);
        }
    }
    let items = emit::crate_items(cx, boundary, later, only);
    stages.done("lower");
    items
}

/// The port for `boundary`, of the `items` its functions were lowered to.
fn build(
    cx: &cx::Cx,
    boundary: &boundary::Boundary,
    items: Vec<(Vec<String>, baml_codegen::Item)>,
    sources: &patch::Sources,
    outlines: &outline::Memo,
    stages: &mut Stages,
) -> Port {
    let items = items
        .into_iter()
        .chain(traits::trait_items(cx, boundary))
        .chain(emit::instances(cx, boundary))
        .chain(emit::entry(cx, boundary).map(|item| (vec![], item)))
        .collect();
    let dependencies: BTreeSet<String> = sources
        .crates
        .values()
        .filter(|c| !c.selected)
        .map(|c| cx::Cx::namespace(&c.name, true))
        .collect();
    let copies = cx.copies.keys().map(|&f| cx.fn_ref(f)).collect();
    let items = reached::only(items, &|ns| dependencies.contains(ns), &copies);
    stages.done("items");
    let written: BTreeSet<String> = items
        .iter()
        .filter_map(|(ns, item)| Some(shim::key(ns, reached::name(item)?)))
        .collect();
    let mut files: BTreeMap<Vec<String>, Vec<baml_codegen::Item>> = BTreeMap::new();
    for (ns, mut item) in items {
        emit::localize(&mut item, &ns);
        files.entry(ns).or_default().push(item);
    }
    let spec = shim::spec(cx, boundary, sources, outlines, &written);
    stages.done("shim");
    Port { files, spec }
}

/// Writes `port`, and returns where each item went.
fn write(
    cx: &cx::Cx,
    boundary: &boundary::Boundary,
    sources: &patch::Sources,
    port: &Port,
    out: &Path,
) -> Result<checks::Layout> {
    let src = out.join("baml_src");
    if src.exists() {
        std::fs::remove_dir_all(&src)?;
    }
    std::fs::create_dir_all(&src)?;
    let ns_dir = |ns: &[String]| src.join(ns.iter().collect::<PathBuf>());
    // Every file name is unique, so `baml check` names each file by it alone.
    let mut root = String::new();
    for s in cx.support.borrow().iter() {
        match support::namespace(*s) {
            Some((ns, file)) => {
                let dir = ns_dir(&[ns.to_owned()]);
                std::fs::create_dir_all(&dir)?;
                std::fs::write(dir.join(format!("{ns}.{file}.baml")), support::source(*s))?;
            }
            None => {
                root.push_str(support::source(*s));
                root.push('\n');
            }
        }
    }
    // The files are independent, and rendering them is most of the work.
    let pages = port.files.par_iter().map(|(ns, items)| {
        let mut page = checks::Page::new(if ns.is_empty() {
            root.clone()
        } else {
            String::new()
        });
        for item in items {
            page.push(item);
        }
        if ns.is_empty() {
            return Ok(("root.baml".to_owned(), page));
        }
        let name = format!("{}.baml", ns.join("."));
        let dir = ns_dir(ns);
        std::fs::create_dir_all(&dir)?;
        std::fs::write(dir.join(&name), std::mem::take(&mut page.text))?;
        Ok((name, page))
    });
    let mut layout = checks::Layout::default();
    for (name, page) in pages.collect::<Result<Vec<_>>>()? {
        // Only the root's page still has its text.
        let text = layout.add(name, page);
        if !text.is_empty() {
            root = text;
        }
    }
    std::fs::write(src.join("root.baml"), root)?;
    let toml = out.join("baml.toml");
    if !toml.exists() {
        std::fs::write(toml, "[package]\nname = \"port\"\n")?;
    }
    let holes: Vec<String> = cx.holes.borrow().iter().cloned().collect();
    std::fs::write(out.join("holes.txt"), holes.join("\n") + "\n")?;
    std::fs::write(out.join("boundary.txt"), boundary::report(cx, boundary))?;
    std::fs::write(
        out.join("shim.json"),
        serde_json::to_string_pretty(&port.spec)?,
    )?;
    std::fs::write(out.join("patch.txt"), sources.notes.join("\n") + "\n")?;
    Ok(layout)
}
