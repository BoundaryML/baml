//! Patched copies of the ported crates, which the bindings of the bound
//! functions call into.
//!
//! A copy differs from its original in that every item a path can reach is
//! `pub`, so code outside the crate can name what the boundary keeps in
//! Rust; that no type is `#[non_exhaustive]`, so the bindings can build
//! and match the ones that cross by value; that lint levels are no longer
//! `deny` or `forbid`, which newly public items could trip; and that a
//! binary crate is also a library. The
//! walk follows `mod` declarations from each crate root, the way rustc
//! does, and records which modules and functions are compiled only for
//! tests, which the native build does not have. The copy of a crate that is
//! ported with its unit tests is the crate as its test harness has it: what
//! `cfg(test)` guards is there, a `#[test]` function is one like any other,
//! and its dev-dependencies are dependencies.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    rc::Rc,
    sync::atomic::{AtomicUsize, Ordering},
};

use anyhow::{Context, Result, bail};
use cargo_metadata::{Metadata, Package, PackageId};
use serde::{Deserialize, Serialize};
use syn::ext::IdentExt;

use crate::{cargo::Workspace, content, patched::Kept, units::Unit};

/// A crate the bindings depend on.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct Krate {
    /// Its name in the port (see `Unit`), which the bindings use too.
    pub name: String,
    pub package: String,
    pub version: String,
    /// The patched copy, relative to the port's output directory.
    pub path: PathBuf,
    /// Whether it is a workspace member, which is depended on by path;
    /// others come through `[patch.crates-io]`.
    pub member: bool,
    /// Whether the port is of it, so that all of it is kept; only what those
    /// reach is of the rest.
    pub selected: bool,
    /// See `Unit::depth`.
    pub depth: Option<usize>,
    pub features: Vec<String>,
    /// What its own code calls the crates it depends on, by `name`.
    pub externs: BTreeMap<String, String>,
    /// The repository it comes from, when it is a git dependency: the
    /// crates that name it there are patched to the copy too.
    pub git: Option<String>,
}

#[derive(Default)]
pub(crate) struct Sources {
    pub crates: BTreeMap<String, Krate>,
    /// Paths of modules and functions compiled only for tests.
    test_only: BTreeSet<String>,
    /// The crates whose copies are compiled as for their tests.
    tested: BTreeSet<String>,
    /// The paths of the `#[test]` functions of those, which their copies
    /// have. A test that a macro writes is only in the test harness.
    plain_tests: BTreeSet<String>,
    /// A lock file to start the native workspace from, relative to the
    /// output directory.
    pub lock: Option<PathBuf>,
    /// Files the walk could not patch, and why.
    pub notes: Vec<String>,
    /// Module paths reached through another public path (see `ALIAS`).
    aliases: BTreeMap<String, String>,
    /// Structs and enums the patch made public with all their fields, so
    /// the bindings can build and take apart their values. One a macro
    /// declares keeps the visibility the macro gives it.
    open_types: BTreeSet<String>,
    /// The methods of inherent impls that have a public twin (see
    /// [`forwarder`]), each by the module of its impl and its name.
    forwarded: BTreeSet<String>,
    /// The functions of modules that have a public twin, each by its path.
    twinned: BTreeSet<String>,
    /// The functions and methods that give an `impl Trait`, each by its
    /// source path: a type no code but its own can name.
    opaque_results: BTreeSet<String>,
    /// The structs whose fields the patch left hidden because their type
    /// dereferences to another (see [`Sources::open`]), each with the file
    /// of its copy and the path of that file's module.
    closed: BTreeMap<String, (PathBuf, String)>,
    /// The names of the types of each crate that implement `Deref` (see
    /// [`deref_types`]), as `krate::Name`.
    derefs: BTreeSet<String>,
    /// The directory each crate's package was copied from, as Charon writes it,
    /// by crate name.
    originals: BTreeMap<String, PathBuf>,
    /// The directory Charon ran in, which relative source paths start from.
    workspace: Option<PathBuf>,
    /// See [`Sources::nameable`].
    nameable: RefCell<BTreeMap<String, Rc<BTreeSet<String>>>>,
}

/// What the walk of a crate adds to [`Sources`], which a thread can hand to
/// another and a port can keep for the next.
#[derive(Serialize, Deserialize)]
pub(crate) struct Walked {
    crates: BTreeMap<String, Krate>,
    test_only: BTreeSet<String>,
    tested: BTreeSet<String>,
    plain_tests: BTreeSet<String>,
    notes: Vec<String>,
    aliases: BTreeMap<String, String>,
    open_types: BTreeSet<String>,
    forwarded: BTreeSet<String>,
    twinned: BTreeSet<String>,
    opaque_results: BTreeSet<String>,
    closed: BTreeMap<String, (PathBuf, String)>,
    derefs: BTreeSet<String>,
    originals: BTreeMap<String, PathBuf>,
}

impl From<Sources> for Walked {
    fn from(sources: Sources) -> Walked {
        Walked {
            crates: sources.crates,
            test_only: sources.test_only,
            tested: sources.tested,
            plain_tests: sources.plain_tests,
            notes: sources.notes,
            aliases: sources.aliases,
            open_types: sources.open_types,
            forwarded: sources.forwarded,
            twinned: sources.twinned,
            opaque_results: sources.opaque_results,
            closed: sources.closed,
            derefs: sources.derefs,
            originals: sources.originals,
        }
    }
}

impl Walked {
    /// The files of the copies that a port changes after the patch: the
    /// manifests, which get the crates their outlines name, and the files of
    /// the structs [`Sources::open`] may open.
    /// `out` is the port's output directory.
    pub(crate) fn changed_later(&self, out: &Path) -> BTreeSet<PathBuf> {
        let manifests = (self.crates.values()).map(|k| out.join(&k.path).join("Cargo.toml"));
        let closed = self.closed.values().map(|(file, _)| file.clone());
        manifests.chain(closed).collect()
    }
}

impl Sources {
    fn absorb(&mut self, mut walked: Walked) {
        self.crates.append(&mut walked.crates);
        self.test_only.append(&mut walked.test_only);
        self.tested.append(&mut walked.tested);
        self.plain_tests.append(&mut walked.plain_tests);
        self.notes.append(&mut walked.notes);
        self.aliases.append(&mut walked.aliases);
        self.open_types.append(&mut walked.open_types);
        self.forwarded.append(&mut walked.forwarded);
        self.twinned.append(&mut walked.twinned);
        self.opaque_results.append(&mut walked.opaque_results);
        self.closed.append(&mut walked.closed);
        self.derefs.append(&mut walked.derefs);
        self.originals.append(&mut walked.originals);
    }

    pub(crate) fn has_crate(&self, name: &str) -> bool {
        self.crates.contains_key(name)
    }

    /// `path` (`a::b::c`) through the public alias of a module on it.
    pub(crate) fn public_path(&self, path: &str) -> String {
        let ends = path.match_indices("::").map(|(at, _)| at);
        let mut public = String::new();
        let mut start = 0;
        for end in ends.chain([path.len()]) {
            // One alias can be in a module that has another.
            let segment = match self.aliases.get(&path[..end]) {
                Some(to) => to.rsplit("::").next().unwrap_or_default(),
                None => path[start..end].trim_start_matches("::"),
            };
            if start > 0 {
                public.push_str("::");
            }
            public.push_str(segment);
            start = end;
        }
        public
    }

    /// The name code outside its crate calls the method `name` by, of an
    /// inherent impl in the module `module` (`a::b`).
    pub(crate) fn method_name(&self, module: &str, name: &str) -> String {
        if self.forwarded.contains(&format!("{module}::{name}")) {
            format!("{ALIAS}{name}")
        } else {
            name.to_owned()
        }
    }

    /// The path code outside its crate calls the function at `path`
    /// (`a::b::f`) by.
    pub(crate) fn fn_path(&self, path: &str) -> String {
        match path.rsplit_once("::") {
            Some((module, name)) if self.twinned.contains(path) => {
                format!("{module}::{ALIAS}{name}")
            }
            _ => path.to_owned(),
        }
    }

    /// Whether the function at the source path `path` gives an `impl Trait`.
    pub(crate) fn gives_opaque(&self, path: &str) -> bool {
        self.opaque_results.contains(path)
    }

    /// Whether the patch opened the struct or enum at `path` (`a::b::T`).
    pub(crate) fn is_open(&self, path: &str) -> bool {
        self.open_types.contains(path)
    }

    /// The paths of the structs that dereference to another type, whose
    /// fields the patch left hidden for that and [`Sources::open`] can make
    /// public.
    pub(crate) fn closed(&self) -> impl Iterator<Item = &str> {
        self.closed.keys().map(String::as_str)
    }

    /// Whether the type at `path` (`a::b::T`) implements `Deref`, as far as
    /// the text of its crate tells. No type of that name does if not.
    pub(crate) fn may_deref(&self, path: &str) -> bool {
        let krate = path.split("::").next().unwrap_or_default();
        let name = path.rsplit("::").next().unwrap_or_default();
        self.derefs.contains(&format!("{krate}::{name}"))
    }

    /// Makes the fields of the structs at `paths`, which are among
    /// [`Sources::closed`], public. The patch leaves them hidden because
    /// `x.f` is a field of what `x` dereferences to where its own `f` is
    /// hidden, and would be its own if that were public: only the types of
    /// the translation tell which fields that could be.
    pub(crate) fn open(&mut self, paths: &BTreeSet<String>) -> Result<()> {
        let mut files: BTreeMap<&Path, (&str, BTreeSet<&str>)> = BTreeMap::new();
        for path in paths {
            let (file, module) = (self.closed.get(path))
                .with_context(|| format!("the fields of {path} were not left hidden"))?;
            let of_file = files.entry(file).or_insert((module, BTreeSet::new()));
            of_file.1.insert(path);
        }
        for (file, (module, structs)) in files {
            let text = std::fs::read_to_string(file)
                .with_context(|| format!("reading {}", file.display()))?;
            let mut ast =
                syn::parse_file(&text).with_context(|| format!("parsing {}", file.display()))?;
            open_fields(&mut ast.items, module, &structs);
            std::fs::write(file, unparse(ast))?;
        }
        for path in paths {
            self.closed.remove(path);
            self.open_types.insert(path.clone());
        }
        Ok(())
    }

    /// The patched copy of the source file `file` of the crate `krate`,
    /// relative to the port's output directory.
    pub(crate) fn copy_of(&self, krate: &str, file: &Path) -> Option<PathBuf> {
        let file = match (&self.workspace, file.is_relative()) {
            (Some(ws), true) => ws.join(file),
            _ => file.to_owned(),
        };
        let rel = file.strip_prefix(self.originals.get(krate)?).ok()?;
        Some(self.crates.get(krate)?.path.join(rel))
    }

    /// The crates whose items code in the crate `from` can name: itself, and
    /// those it depends on, if only through others. Any other dependency added
    /// to `from` could make a cycle.
    pub(crate) fn nameable(&self, from: &str) -> Rc<BTreeSet<String>> {
        if let Some(known) = self.nameable.borrow().get(from) {
            return Rc::clone(known);
        }
        let mut seen = BTreeSet::from([from]);
        let mut next = vec![from];
        while let Some(krate) = next.pop() {
            let externs = self.crates.get(krate).into_iter().flat_map(|k| &k.externs);
            next.extend(
                externs
                    .map(|(name, _)| name.as_str())
                    .filter(|n| seen.insert(n)),
            );
        }
        let seen: Rc<BTreeSet<String>> = Rc::new(seen.into_iter().map(Into::into).collect());
        let mut known = self.nameable.borrow_mut();
        known.insert(from.to_owned(), Rc::clone(&seen));
        seen
    }

    /// Whether the copy of the crate `krate` is compiled as for its tests.
    pub(crate) fn is_tested(&self, krate: &str) -> bool {
        self.tested.contains(krate)
    }

    /// Whether the copy of its crate has the test at `path` (`a::b::t`) as a
    /// function.
    pub(crate) fn has_test(&self, path: &str) -> bool {
        self.plain_tests.contains(path)
    }

    pub(crate) fn is_test_only(&self, key: &str) -> bool {
        self.test_only.iter().any(|p| {
            key == p
                || key
                    .strip_prefix(p.as_str())
                    .is_some_and(|r| r.starts_with("::"))
        })
    }
}

/// Whether a function with the signature `sig` gives an `impl Trait`.
fn returns_opaque(sig: &syn::Signature) -> bool {
    struct Opaque(bool);
    impl syn::visit::Visit<'_> for Opaque {
        fn visit_type_impl_trait(&mut self, _: &syn::TypeImplTrait) {
            self.0 = true;
        }
    }
    let mut found = Opaque(false);
    syn::visit::visit_return_type(&mut found, &sig.output);
    found.0
}

/// The prefix of the public alias of a private module that can't be made
/// public: a root module named like its crate, or one of [`shared_modules`].
/// Making `mod memchr` of crate `memchr` public would change what
/// `use memchr::{memchr, memmem}` means downstream: the path would start
/// from the module that `use` brings in, not from the crate.
const ALIAS: &str = "__baml_port_";

/// The patched copies live in `out/rust`.
pub(crate) const DIR: &str = "rust";

/// The directory, in the copy of the workspace, of the copies of packages that
/// are for one program.
const BINS: &str = "__bins";

/// Copies and patches the workspace at `dir` and every crate it depends on.
/// A copy that an earlier port made of the same package, compiled the same
/// way, is left as that port's patch made it.
pub(crate) fn from_cargo(
    dir: &Path,
    out: &Path,
    ws: &Workspace,
    units: &[Unit],
    script_cfgs: ScriptCfgs,
) -> Result<Sources> {
    let (meta, graph) = (&ws.meta, &ws.graph);
    let ws_root = meta.workspace_root.as_std_path();
    let ws_name = ws_root
        .file_name()
        .map_or_else(|| "workspace".into(), |n| n.to_string_lossy().into_owned());
    let ws_copy = Path::new(DIR).join(&ws_name);
    let pkgs: BTreeMap<&PackageId, &Package> = meta.packages.iter().map(|p| (&p.id, p)).collect();
    let build = Build {
        cfg: Cfg::host()?,
        denied: denied_lints()?,
        script_cfgs,
        meta,
        units,
        out,
    };
    let kept = Kept::new(out, DIR, &(&build.cfg.set, &build.denied))?;
    let members = || -> Result<Walked> {
        copy_dir(ws_root, &out.join(&ws_copy))?;
        let mut sources = Sources::default();
        let mut bins = BTreeSet::new();
        for id in &graph.members {
            let p = pkgs[id];
            let root = p
                .manifest_path
                .parent()
                .context("manifest has no directory")?;
            let rel = root
                .as_std_path()
                .strip_prefix(ws_root)
                .with_context(|| format!("member {} is outside the workspace", p.name))?;
            let copy = ws_copy.join(rel);
            let mut own = units.iter().filter(|u| u.package == *id);
            // Cargo builds one library per package, so a program is a library of
            // its own in another copy, unless the package has no library.
            let first = own.clone().find(|u| u.bin.is_none()).or_else(|| own.next());
            for u in units.iter().filter(|u| u.package == *id) {
                if first.is_some_and(|f| f.name == u.name) {
                    build.add(&mut sources, p, u, &copy)?;
                } else {
                    let copy_of_bin = ws_copy.join(BINS).join(&u.name);
                    bins.insert(std::ffi::OsString::from(&u.name));
                    copy_dir(root.as_std_path(), &out.join(&copy_of_bin))?;
                    let library = first.filter(|f| f.bin.is_none());
                    separate(p, u, library.map(|_| &*copy), &copy_of_bin, &ws_copy, out)?;
                    build.add(&mut sources, p, u, &copy_of_bin)?;
                }
            }
        }
        // The copies for the programs of an earlier port.
        let all_bins = out.join(&ws_copy).join(BINS);
        if all_bins.is_dir() {
            for had in std::fs::read_dir(&all_bins)? {
                let had = had?;
                if !bins.contains(&had.file_name()) {
                    remove(&had.path(), had.file_type()?.is_dir())?;
                }
            }
            if bins.is_empty() {
                std::fs::remove_dir(&all_bins)?;
            }
        }
        Ok(sources.into())
    };
    let of_members = (graph.members.iter().map(|id| build.given(pkgs[id])))
        .collect::<Result<Vec<_>>>()?
        .concat();
    let key = kept.key(&hash_dir(ws_root)?, &of_members);
    let mut sources = Sources {
        workspace: Some(dir.to_owned()),
        ..Sources::default()
    };
    sources.absorb(kept.copy(&out.join(&ws_copy), &key, members)?);
    let lock = ws_copy.join("Cargo.lock");
    if out.join(&lock).exists() {
        sources.lock = Some(lock);
    }
    let versions: BTreeMap<&Path, String> = meta
        .packages
        .iter()
        .filter_map(|p| {
            Some((
                p.manifest_path.parent()?.as_std_path(),
                p.version.to_string(),
            ))
        })
        .collect();
    let copy_of = |p: &Package| Path::new(DIR).join(format!("{}-{}", p.name, p.version));
    let dep = |id: &PackageId| -> Result<Walked> {
        let p = pkgs[id];
        let root = p
            .manifest_path
            .parent()
            .context("manifest has no directory")?;
        let copy = copy_of(p);
        // A registry's packages already stand alone.
        let stands_alone = (p.source.as_ref())
            .is_some_and(|s| s.repr.starts_with("registry+") || s.repr.starts_with("sparse+"));
        let walk = || -> Result<Walked> {
            copy_dir(root.as_std_path(), &out.join(&copy))?;
            if !stands_alone {
                let manifest = out.join(&copy).join("Cargo.toml");
                stand_alone(&manifest, root.as_std_path(), &versions)
                    .with_context(|| format!("the manifest of {}", p.name))?;
            }
            let mut of_dep = Sources::default();
            for u in units.iter().filter(|u| u.package == *id) {
                build.add(&mut of_dep, p, u, &copy)?;
            }
            Ok(of_dep.into())
        };
        let mut given = build.given(p)?;
        if !stands_alone {
            // What `stand_alone` reads besides the package.
            given.extend(serde_json::to_vec(&versions)?);
            if let Some((dir, manifest)) = workspace_of(root.as_std_path())? {
                given.extend(dir.as_os_str().as_encoded_bytes());
                given.extend(manifest.to_string().into_bytes());
            }
        }
        let key = kept.key(&hash_dir(root.as_std_path())?, &given);
        kept.copy(&out.join(&copy), &key, walk)
    };
    // No dependency's copy has to do with another's.
    let next = AtomicUsize::new(0);
    let walk = || {
        let ids = std::iter::from_fn(|| graph.deps.get(next.fetch_add(1, Ordering::Relaxed)));
        ids.map(&dep).collect::<Result<Vec<Walked>>>()
    };
    let workers = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
    let walked: Vec<Result<Vec<Walked>>> = std::thread::scope(|s| {
        let workers: Vec<_> = (0..workers).map(|_| s.spawn(walk)).collect();
        let join = |w: std::thread::ScopedJoinHandle<_>| match w.join() {
            Ok(walked) => walked,
            Err(panic) => std::panic::resume_unwind(panic),
        };
        workers.into_iter().map(join).collect()
    });
    for walked in walked {
        for of_dep in walked? {
            sources.absorb(of_dep);
        }
    }
    let of_deps = graph.deps.iter().map(|id| copy_of(pkgs[id]));
    let copies = std::iter::once(ws_copy).chain(of_deps);
    kept.only(
        &copies
            .filter_map(|c| Some(c.file_name()?.to_owned()))
            .collect(),
    )?;
    // The depths are of this port's translations, whichever port a walk is
    // kept from.
    for u in units {
        if let Some(krate) = sources.crates.get_mut(&u.name) {
            krate.depth = u.depth;
        }
    }
    sources.notes.sort();
    Ok(sources)
}

/// Copies and patches the single crate root `file`.
pub(crate) fn from_file(file: &Path, krate: &str, out: &Path) -> Result<Sources> {
    let dest = out.join(DIR);
    if dest.exists() {
        std::fs::remove_dir_all(&dest)?;
    }
    let copy = Path::new(DIR).join(krate);
    std::fs::create_dir_all(out.join(&copy).join("src"))?;
    std::fs::copy(file, out.join(&copy).join("src/lib.rs"))?;
    std::fs::write(
        out.join(&copy).join("Cargo.toml"),
        format!("[package]\nname = \"{krate}\"\nversion = \"0.0.0\"\nedition = \"2021\"\n"),
    )?;
    let mut sources = Sources::default();
    patch_crate(
        &mut sources,
        Cfg::host()?,
        &out.join(&copy).join("src/lib.rs"),
        krate,
        krate,
        true,
    )?;
    sources.crates.insert(
        krate.to_owned(),
        Krate {
            name: krate.to_owned(),
            package: krate.to_owned(),
            version: "0.0.0".into(),
            path: copy,
            member: true,
            selected: true,
            depth: Some(0),
            features: vec![],
            externs: BTreeMap::new(),
            git: None,
        },
    );
    Ok(sources)
}

/// The `--cfg`s the build scripts of a build pass to rustc, by package.
pub(crate) type ScriptCfgs = BTreeMap<PackageId, Vec<String>>;

/// What the copies of a build's crates are made from.
struct Build<'a> {
    meta: &'a Metadata,
    units: &'a [Unit],
    cfg: Cfg,
    /// See [`denied_lints`].
    denied: Vec<String>,
    script_cfgs: ScriptCfgs,
    out: &'a Path,
}

impl Build<'_> {
    /// The features the build compiles the package `p` with.
    fn features(&self, p: &Package) -> Vec<String> {
        let resolved = self.meta.resolve.as_ref();
        let node = resolved.and_then(|r| r.nodes.iter().find(|n| n.id == p.id));
        node.map(|n| n.features.iter().map(ToString::to_string).collect())
            .unwrap_or_default()
    }

    /// What the patch of a copy of the package `p` follows from besides the
    /// files of the package: what `add` reads of the build for each of its
    /// units. The depth of a unit is not among that.
    fn given(&self, p: &Package) -> Result<Vec<u8>> {
        let units = self.units.iter().filter(|u| u.package == p.id);
        let units: Vec<(Unit, BTreeMap<String, String>)> = units
            .map(|u| {
                let externs = crate::units::externs(self.meta, self.units, u);
                let unit = Unit {
                    depth: None,
                    ..u.clone()
                };
                (unit, externs)
            })
            .collect();
        let cfgs = self.script_cfgs.get(&p.id);
        Ok(serde_json::to_vec(&(p, units, self.features(p), cfgs))?)
    }

    /// Patches `copy`, a copy of the package `p`, as the crate `unit`.
    fn add(&self, sources: &mut Sources, p: &Package, unit: &Unit, copy: &Path) -> Result<()> {
        let features = self.features(p);
        let mut cfg = self.cfg.with_features(&features);
        if let Some(of_script) = self.script_cfgs.get(&p.id) {
            cfg.set.extend(Cfg::parse(&of_script.join("\n")).set);
        }
        let target = p.targets.iter().find(|t| unit.is_built_from(t));
        let target = target.with_context(|| format!("`{}` has no target", unit.name))?;
        let rel = target.src_path.as_std_path().strip_prefix(&unit.root)?;
        let dir = self.out.join(copy);
        // Cargo caps the lints of a registry's crates, and the copies are none.
        edit_manifest(&dir.join("Cargo.toml"), |doc| {
            doc.insert("lints", toml_edit::Item::Table(allowed(&self.denied)));
            Ok(())
        })?;
        if unit.bin.is_some() {
            let path = rel.to_str().context("a source path is not UTF-8")?;
            make_lib(&dir.join("Cargo.toml"), &unit.name, path)?;
        }
        if unit.tested {
            edit_manifest(&dir.join("Cargo.toml"), |doc| {
                need_dev_dependencies(doc);
                Ok(())
            })?;
        }
        let root = dir.join(rel);
        patch_crate(
            sources,
            cfg,
            &root,
            &unit.name,
            &unit.rustc_name,
            unit.tested,
        )?;
        sources
            .originals
            .insert(unit.name.clone(), unit.sources.clone());
        let separate = copy.components().any(|c| c.as_os_str() == BINS);
        sources.crates.insert(
            unit.name.clone(),
            Krate {
                name: unit.name.clone(),
                package: if separate {
                    unit.name.clone()
                } else {
                    p.name.to_string()
                },
                version: p.version.to_string(),
                path: copy.to_owned(),
                member: unit.member,
                selected: unit.selected,
                // The walk is kept for ports that find other depths.
                depth: None,
                features,
                externs: crate::units::externs(self.meta, self.units, unit),
                git: p.source.as_ref().and_then(|s| {
                    let url = s.repr.strip_prefix("git+")?;
                    Some(url.split(['?', '#']).next().unwrap_or(url).to_owned())
                }),
            },
        );
        Ok(())
    }
}

/// Makes `copy`, a copy of the package `p`, a package with just the program
/// `unit`, which depends on the copy of the package's library, if it has one.
fn separate(
    p: &Package,
    unit: &Unit,
    library: Option<&Path>,
    copy: &Path,
    workspace: &Path,
    out: &Path,
) -> Result<()> {
    let up = "../".repeat(copy.strip_prefix(workspace)?.components().count());
    let root = unit
        .root
        .strip_prefix(&unit.workspace)
        .context("a member is outside the workspace")?;
    let original = format!("{up}{}", root.display());
    edit_manifest(&out.join(copy).join("Cargo.toml"), |doc| {
        if unit.tested {
            need_dev_dependencies(doc);
        }
        for key in [
            "lib",
            "bin",
            "test",
            "bench",
            "example",
            "workspace",
            "dev-dependencies",
        ] {
            doc.remove(key);
        }
        doc["package"]["name"] = toml_edit::value(&unit.name);
        doc["package"]["autobins"] = toml_edit::value(false);
        relocate(doc.as_table_mut(), &original);
        for (_, table) in doc
            .get_mut("target")
            .and_then(|t| t.as_table_like_mut())
            .into_iter()
            .flat_map(|t| t.iter_mut())
        {
            if let Some(table) = table.as_table_like_mut() {
                relocate(table, &original);
            }
        }
        if let Some(library) = library {
            let mut t = toml_edit::InlineTable::new();
            let path = format!("{up}{}", library.strip_prefix(workspace)?.display());
            t.insert("path", path.into());
            doc.entry("dependencies")
                .or_insert_with(toml_edit::table)
                .as_table_like_mut()
                .context("`dependencies` is not a table in the manifest")?
                .insert(&p.name, toml_edit::value(t));
        }
        Ok(())
    })?;
    // A workspace lists its members, and a package alone in one is its root.
    let manifest = out.join(workspace).join("Cargo.toml");
    edit_manifest(&manifest, |doc| {
        if let Some(members) = doc
            .get_mut("workspace")
            .and_then(|w| w.get_mut("members"))
            .and_then(|m| m.as_array_mut())
        {
            members.push(format!("{BINS}/{}", unit.name));
        }
        Ok(())
    })
}

/// Makes the dev-dependencies of the manifest dependencies, as they are of
/// the package's test harness. One that is both has the features of both.
fn need_dev_dependencies(doc: &mut toml_edit::DocumentMut) {
    fn merge(table: &mut dyn toml_edit::TableLike) {
        let Some(dev) = table.remove("dev-dependencies") else {
            return;
        };
        let Some(dev) = dev.as_table_like() else {
            return;
        };
        let deps = table.entry("dependencies").or_insert_with(toml_edit::table);
        let Some(deps) = deps.as_table_like_mut() else {
            return;
        };
        for (name, dep) in dev.iter() {
            let features = |d: &toml_edit::Item| {
                let features = d.as_table_like()?.get("features")?.as_array()?;
                Some(features.clone())
            };
            match deps.get_mut(name) {
                None => {
                    deps.insert(name, dep.clone());
                }
                Some(had) => {
                    let (Some(new), Some(had)) = (features(dep), had.as_table_like_mut()) else {
                        continue;
                    };
                    let mut all = had
                        .get("features")
                        .and_then(|f| f.as_array())
                        .cloned()
                        .unwrap_or_default();
                    let known = |all: &toml_edit::Array, f: &toml_edit::Value| {
                        all.iter().any(|g| g.as_str() == f.as_str())
                    };
                    for f in &new {
                        if !known(&all, f) {
                            all.push(f.clone());
                        }
                    }
                    had.insert("features", toml_edit::value(all));
                }
            }
        }
    }
    merge(doc.as_table_mut());
    let targets = doc.get_mut("target").and_then(|t| t.as_table_like_mut());
    for (_, of_target) in targets.into_iter().flat_map(|t| t.iter_mut()) {
        if let Some(table) = of_target.as_table_like_mut() {
            merge(table);
        }
    }
}

/// Makes the path dependencies in `table` start from `original`.
fn relocate(table: &mut dyn toml_edit::TableLike, original: &str) {
    for kind in ["dependencies", "build-dependencies"] {
        let deps = table.get_mut(kind).and_then(|d| d.as_table_like_mut());
        for (_, dep) in deps.into_iter().flat_map(|d| d.iter_mut()) {
            let Some(dep) = dep.as_table_like_mut() else {
                continue;
            };
            if let Some(path) = dep.get("path").and_then(|p| p.as_str()) {
                let path = format!("{original}/{path}");
                dep.insert("path", toml_edit::value(path));
            }
        }
    }
}

/// The manifest of the workspace that the package in `dir` is a member of,
/// and its directory.
fn workspace_of(dir: &Path) -> Result<Option<(PathBuf, toml_edit::DocumentMut)>> {
    for dir in dir.ancestors() {
        let Ok(text) = std::fs::read_to_string(dir.join("Cargo.toml")) else {
            continue;
        };
        let doc: toml_edit::DocumentMut = text
            .parse()
            .with_context(|| format!("parsing the manifest in {}", dir.display()))?;
        if doc.contains_key("workspace") {
            return Ok(Some((dir.to_owned(), doc)));
        }
    }
    Ok(None)
}

fn inherits(item: &toml_edit::Item) -> bool {
    let inherits = item.as_table_like().and_then(|t| t.get("workspace"));
    inherits.and_then(toml_edit::Item::as_bool) == Some(true)
}

/// Makes the manifest of a copy of the package in `original`, which is from
/// no registry, stand alone as one from a registry does: what it inherits
/// from its workspace is written out, and a dependency by path is one by
/// version, which the port's workspace patches to its copy. `versions` has
/// the version of the package in each directory.
fn stand_alone(manifest: &Path, original: &Path, versions: &BTreeMap<&Path, String>) -> Result<()> {
    let workspace = workspace_of(original)?;
    let shared = |table: &str, key: &str| -> Result<&toml_edit::Item> {
        let found = workspace
            .as_ref()
            .and_then(|(_, doc)| doc["workspace"].get(table)?.get(key));
        found.with_context(|| format!("the workspace has no `{table}.{key}` to inherit"))
    };
    let dependency = |name: &str, dep: &mut toml_edit::Item| -> Result<()> {
        let mut from = original;
        if inherits(dep) {
            let mut own = toml_edit::InlineTable::new();
            match shared("dependencies", name)? {
                toml_edit::Item::Value(toml_edit::Value::String(version)) => {
                    own.insert("version", version.value().as_str().into());
                }
                table => {
                    let parts = table.as_table_like().into_iter().flat_map(|t| t.iter());
                    for (key, value) in parts {
                        own.extend(value.as_value().map(|v| (key, v.clone())));
                    }
                }
            }
            let of_member = dep.as_table_like().into_iter().flat_map(|t| t.iter());
            for (key, value) in of_member {
                let Some(value) = value.as_value() else {
                    continue;
                };
                match (key, own.get_mut(key).and_then(|v| v.as_array_mut())) {
                    ("workspace", _) => {}
                    // The member's features are added to the workspace's.
                    ("features", Some(features)) => {
                        features.extend(value.as_array().into_iter().flatten().cloned());
                    }
                    _ => {
                        own.insert(key, value.clone());
                    }
                }
            }
            *dep = toml_edit::value(own);
            from = workspace.as_ref().map_or(original, |(dir, _)| dir);
        }
        let Some(table) = dep.as_table_like_mut() else {
            return Ok(());
        };
        let Some(path) = table.remove("path") else {
            return Ok(());
        };
        if !table.contains_key("version") {
            let dir = from.join(path.as_str().context("a `path` is not a string")?);
            let dir = dir
                .canonicalize()
                .with_context(|| format!("finding {}", dir.display()))?;
            let version = versions
                .get(&*dir)
                .with_context(|| format!("no package of the build is in {}", dir.display()))?;
            table.insert("version", toml_edit::value(format!("={version}")));
        }
        Ok(())
    };
    let dependencies = |table: &mut dyn toml_edit::TableLike| -> Result<()> {
        for kind in ["dependencies", "dev-dependencies", "build-dependencies"] {
            let deps = table.get_mut(kind).and_then(|d| d.as_table_like_mut());
            for (name, dep) in deps.into_iter().flat_map(|d| d.iter_mut()) {
                dependency(name.get(), dep)?;
            }
        }
        Ok(())
    };
    edit_manifest(manifest, |doc| {
        let package = doc.get_mut("package").and_then(|p| p.as_table_like_mut());
        for (key, value) in package.into_iter().flat_map(|p| p.iter_mut()) {
            if inherits(value) {
                *value = shared("package", key.get())?.clone();
            }
        }
        dependencies(doc.as_table_mut())?;
        let targets = doc.get_mut("target").and_then(|t| t.as_table_like_mut());
        for (_, of_target) in targets.into_iter().flat_map(|t| t.iter_mut()) {
            if let Some(table) = of_target.as_table_like_mut() {
                dependencies(table)?;
            }
        }
        Ok(())
    })
}

fn edit_manifest(
    manifest: &Path,
    edit: impl FnOnce(&mut toml_edit::DocumentMut) -> Result<()>,
) -> Result<()> {
    let mut doc: toml_edit::DocumentMut = std::fs::read_to_string(manifest)?
        .parse()
        .with_context(|| format!("parsing {}", manifest.display()))?;
    edit(&mut doc)?;
    std::fs::write(manifest, doc.to_string())?;
    Ok(())
}

/// Adds a `[lib]` target `name` at `path` to the manifest.
fn make_lib(manifest: &Path, name: &str, path: &str) -> Result<()> {
    edit_manifest(manifest, |doc| {
        let mut lib = toml_edit::Table::new();
        lib.insert("name", toml_edit::value(name));
        lib.insert("path", toml_edit::value(path));
        doc.insert("lib", toml_edit::Item::Table(lib));
        Ok(())
    })
}

/// What a copy of the directory `dir` has: its entries but what a build, a
/// repository or the port keeps there, in order of name.
fn copied(dir: &Path) -> Result<Vec<std::fs::DirEntry>> {
    let entries = std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))?;
    let mut entries = entries.collect::<std::io::Result<Vec<_>>>()?;
    entries.retain(|e| {
        !["target", ".git", BINS]
            .iter()
            .any(|kept| e.file_name() == *kept)
    });
    entries.sort_by_key(std::fs::DirEntry::file_name);
    Ok(entries)
}

/// A hash of what [`copy_dir`] copies of `dir`.
fn hash_dir(dir: &Path) -> Result<content::Parts> {
    fn add(dir: &Path, hash: &mut content::Parts) -> Result<()> {
        for e in copied(dir)? {
            hash.add(e.file_name().as_encoded_bytes());
            let ty = e.file_type()?;
            if ty.is_dir() {
                hash.add(b"directory");
                add(&e.path(), hash)?;
                hash.add(b"end");
            } else if ty.is_file() {
                hash.add(&content::of_file(&e.path())?.to_le_bytes());
            } else if ty.is_symlink() {
                hash.add(b"link");
                hash.add(std::fs::read_link(e.path())?.as_os_str().as_encoded_bytes());
            }
        }
        Ok(())
    }
    let mut hash = content::Parts::default();
    add(dir, &mut hash)?;
    Ok(hash)
}

/// Removes `entry`, which is a directory or not as `is_dir` says.
fn remove(entry: &Path, is_dir: bool) -> std::io::Result<()> {
    if is_dir {
        std::fs::remove_dir_all(entry)
    } else {
        std::fs::remove_file(entry)
    }
}

/// Makes `to` a copy of `from`. What `to` has of an earlier copy stays where
/// the copy has the same: a directory is new to Cargo when an entry of it
/// comes or goes, as a file is when it is written.
fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    let entries = copied(from)?;
    let names: BTreeSet<_> = entries.iter().map(std::fs::DirEntry::file_name).collect();
    for had in copied(to)? {
        if !names.contains(&had.file_name()) {
            remove(&had.path(), had.file_type()?.is_dir())?;
        }
    }
    for e in entries {
        let to = to.join(e.file_name());
        let ty = e.file_type()?;
        let had = std::fs::symlink_metadata(&to).ok();
        let same_kind = |had: &std::fs::Metadata| {
            let had = had.file_type();
            (had.is_dir(), had.is_file()) == (ty.is_dir(), ty.is_file())
        };
        if let Some(had) = had.as_ref().filter(|had| !same_kind(had)) {
            remove(&to, had.is_dir())?;
        }
        let had = had.filter(same_kind);
        if ty.is_dir() {
            copy_dir(&e.path(), &to)?;
        } else if ty.is_file() {
            if let Some(had) = had {
                if std::fs::read(e.path())? == std::fs::read(&to)? {
                    continue;
                }
                // A file that cannot be written is made anew.
                if had.permissions().readonly() {
                    std::fs::remove_file(&to)?;
                }
            }
            std::fs::copy(e.path(), &to)?;
        } else if ty.is_symlink() {
            let link = std::fs::read_link(e.path())?;
            if had.is_some() {
                if std::fs::read_link(&to)? == link {
                    continue;
                }
                std::fs::remove_file(&to)?;
            }
            make_link(&link, &to)?;
        }
    }
    Ok(())
}

#[cfg(unix)]
fn make_link(to: &Path, at: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(to, at)
}

/// Windows has no one kind of link, and needs a right to make any.
#[cfg(not(unix))]
fn make_link(_: &Path, _: &Path) -> std::io::Result<()> {
    Ok(())
}

/// `name` is what the port calls the crate, and `rustc_name` what the crates
/// that depend on it do. `tested` says whether the copy is the crate as
/// compiled for its tests.
fn patch_crate(
    sources: &mut Sources,
    cfg: Cfg,
    root: &Path,
    name: &str,
    rustc_name: &str,
    tested: bool,
) -> Result<()> {
    let dir = root
        .parent()
        .context("crate root has no directory")?
        .to_owned();
    let mut derefs = BTreeSet::new();
    deref_types(&dir, &mut derefs)?;
    let named = derefs.iter().map(|d| format!("{name}::{d}"));
    sources.derefs.extend(named);
    if tested {
        sources.tested.insert(name.to_owned());
    }
    let mut p = Patcher {
        sources,
        cfg,
        tested,
        seen: BTreeSet::new(),
        rustc_name,
        derefs,
        shared_modules: shared_modules(&dir)?,
        item_macros: BTreeSet::new(),
        unit_macros: BTreeMap::new(),
        module_file: None,
    };
    p.file(root, &dir, name, false)
}

/// The names of the types that the source files in `dir` implement `Deref`
/// for, as far as their text tells: a macro can write such an impl too.
fn deref_types(dir: &Path, out: &mut BTreeSet<String>) -> Result<()> {
    let is_name = |c: char| c.is_alphanumeric() || c == '_';
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            deref_types(&path, out)?;
            continue;
        }
        if path.extension().is_none_or(|e| e != "rs") {
            continue;
        }
        // A file that is no text is none of the crate's modules.
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        for (at, _) in text.match_indices("Deref") {
            let rest = &text[at + "Deref".len()..];
            let rest = rest.strip_prefix("Mut").unwrap_or(rest);
            let Some(of) = rest.trim_start().strip_prefix("for") else {
                continue;
            };
            if !rest.starts_with(char::is_whitespace) || !of.starts_with(char::is_whitespace) {
                continue;
            }
            let of = of.trim_start();
            let end = of.find(|c| !(is_name(c) || c == ':')).unwrap_or(of.len());
            let name = of[..end].rsplit("::").next().unwrap_or_default();
            if !name.is_empty() {
                out.insert(name.to_owned());
            }
        }
    }
    Ok(())
}

/// The names that modules in more than one module have, of those whose items
/// the source files in `dir` import all of. `libc` has a hidden `linux` in
/// `linux_like` and another in `linux_uapi`, and takes all that both have into
/// its root: were the hidden one public, `crate::linux` would be ambiguous.
fn shared_modules(dir: &Path) -> Result<BTreeSet<String>> {
    fn add(
        dir: &Path,
        module: &str,
        declared: &mut BTreeMap<String, BTreeSet<PathBuf>>,
        globbed: &mut BTreeSet<String>,
    ) -> Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let path = entry?.path();
            let stem = path.file_stem().unwrap_or_default().to_string_lossy();
            if path.is_dir() {
                add(&path, &stem, declared, globbed)?;
                continue;
            }
            if path.extension().is_none_or(|e| e != "rs") {
                continue;
            }
            // A file that is no text is none of the crate's modules.
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let of = if stem == "mod" { module } else { &*stem };
            for line in text.lines() {
                let line = line.trim();
                let line = match line.strip_prefix("pub") {
                    Some(rest) if rest.starts_with('(') => {
                        rest.split_once(')').map_or(rest, |(_, rest)| rest)
                    }
                    Some(rest) => rest,
                    None => line,
                };
                if let Some(rest) = line.trim_start().strip_prefix("mod ")
                    && let Some(name) = rest.strip_suffix([';', '{'])
                {
                    let parent = dir.join(of);
                    let name = name.trim().trim_start_matches("r#").to_owned();
                    declared.entry(name).or_default().insert(parent);
                }
            }
            for (at, _) in text.match_indices("::*") {
                let before = &text[..at];
                let start = before.rfind(|c: char| !(c.is_alphanumeric() || c == '_'));
                let name = &before[start.map_or(0, |i| i + 1)..];
                globbed.insert(name.to_owned());
            }
        }
        Ok(())
    }
    let mut declared = BTreeMap::new();
    let mut globbed = BTreeSet::new();
    add(dir, "", &mut declared, &mut globbed)?;
    let is_globbed = |parent: &&PathBuf| {
        let name = parent.file_name().unwrap_or_default().to_string_lossy();
        globbed.contains(&*name)
    };
    declared
        .retain(|_, parents: &mut BTreeSet<PathBuf>| parents.iter().filter(is_globbed).count() > 1);
    Ok(declared.into_keys().collect())
}

/// Makes public the fields of the structs among `items`, the items of the
/// module `path`, that are at one of `paths`.
fn open_fields(items: &mut [syn::Item], path: &str, paths: &BTreeSet<&str>) {
    for item in items {
        match item {
            syn::Item::Mod(m) => {
                if let Some((_, content)) = &mut m.content {
                    open_fields(content, &format!("{path}::{}", m.ident.unraw()), paths);
                }
            }
            syn::Item::Struct(s)
                if paths.contains(format!("{path}::{}", s.ident.unraw()).as_str()) =>
            {
                for f in &mut s.fields {
                    f.vis = public();
                }
            }
            _ => {}
        }
    }
}

/// Prints `ast`. `prettyplease` cannot print an item `syn` only keeps as
/// tokens, such as the bodyless static of a `linkme` slice, so each is
/// printed as a placeholder macro and then put back as it was written.
fn unparse(mut ast: syn::File) -> String {
    fn hide(items: &mut [syn::Item], hidden: &mut Vec<proc_macro2::TokenStream>) {
        for item in items {
            match item {
                syn::Item::Verbatim(tokens) => {
                    let name = quote::format_ident!("{ALIAS}verbatim_{}", hidden.len());
                    hidden.push(std::mem::take(tokens));
                    *item = syn::parse_quote!(#name! {});
                }
                syn::Item::Mod(m) => {
                    if let Some((_, content)) = &mut m.content {
                        hide(content, hidden);
                    }
                }
                _ => {}
            }
        }
    }
    let mut hidden = vec![];
    hide(&mut ast.items, &mut hidden);
    let mut text = prettyplease::unparse(&ast);
    for (i, tokens) in hidden.iter().enumerate() {
        text = text.replacen(
            &format!("{ALIAS}verbatim_{i}! {{}}"),
            &tokens.to_string(),
            1,
        );
    }
    text
}

struct Patcher<'s> {
    sources: &'s mut Sources,
    cfg: Cfg,
    /// Whether the copy is the crate as compiled for its tests.
    tested: bool,
    seen: BTreeSet<PathBuf>,
    /// What the crates that depend on this one call it.
    rustc_name: &'s str,
    /// See [`deref_types`].
    derefs: BTreeSet<String>,
    /// See [`shared_modules`].
    shared_modules: BTreeSet<String>,
    /// The macros seen so far that only take items (see [`takes_items`]).
    item_macros: BTreeSet<String>,
    /// What each macro seen so far that takes nothing writes (see
    /// [`written_items`]), by its name.
    unit_macros: BTreeMap<String, Vec<syn::Item>>,
    /// The file the items being patched are written in, and the path of its
    /// module. None for the items a macro takes, which are no items of the
    /// file as it is parsed.
    module_file: Option<(PathBuf, String)>,
}

impl Patcher<'_> {
    /// Patches the module file `file`, whose child modules live in `dir`.
    fn file(&mut self, file: &Path, dir: &Path, path: &str, test: bool) -> Result<()> {
        if !self.seen.insert(file.to_owned()) {
            return Ok(());
        }
        let text =
            std::fs::read_to_string(file).with_context(|| format!("reading {}", file.display()))?;
        let mut ast = match syn::parse_file(&text) {
            Ok(ast) => ast,
            Err(e) => {
                self.sources
                    .notes
                    .push(format!("{}: not patched: {e}", file.display()));
                return Ok(());
            }
        };
        strip_lint_levels(&mut ast.attrs);
        let here = file
            .parent()
            .context("module file has no directory")?
            .to_owned();
        let outer = self.module_file.replace((file.to_owned(), path.to_owned()));
        let patched = self.items(&mut ast.items, dir, &here, path, test);
        self.module_file = outer;
        patched?;
        if self.tested {
            use quote::ToTokens as _;
            ast = syn::parse2(for_tests(ast.into_token_stream()))
                .with_context(|| format!("parsing {} as compiled for tests", file.display()))?;
        }
        std::fs::write(file, unparse(ast))?;
        Ok(())
    }

    /// Patches `items`, whose child modules live in `dir` and whose `#[path]`s are
    /// relative to `here`.
    fn items(
        &mut self,
        items: &mut Vec<syn::Item>,
        dir: &Path,
        here: &Path,
        path: &str,
        test: bool,
    ) -> Result<()> {
        let mut aliases = vec![];
        let mut fn_twins: Vec<syn::Item> = vec![];
        let mut next = 0;
        while next < items.len() {
            // The items such a macro writes are items of the module that uses
            // it, a module file among them, so they stand where the use did
            // and are patched like the module's others.
            if let syn::Item::Macro(m) = &items[next]
                && m.mac.tokens.is_empty()
                && m.attrs.is_empty()
                && let Some(name) = m.mac.path.get_ident()
                && let Some(written) = self.unit_macros.get(&name.unraw().to_string())
            {
                let written = written.clone();
                items.splice(next..=next, written);
                continue;
            }
            let item = &mut items[next];
            next += 1;
            match item {
                syn::Item::Mod(m) => {
                    strip_lint_levels(&mut m.attrs);
                    let shadows_crate = !path.contains("::") && m.ident.unraw() == self.rustc_name;
                    let shared = self.shared_modules.contains(&m.ident.unraw().to_string());
                    if (shadows_crate || shared) && !matches!(m.vis, syn::Visibility::Public(_)) {
                        let alias =
                            syn::Ident::new(&format!("{ALIAS}{}", m.ident.unraw()), m.ident.span());
                        self.sources.aliases.insert(
                            format!("{path}::{}", m.ident.unraw()),
                            format!("{path}::{alias}"),
                        );
                        aliases.push((m.attrs.clone(), m.ident.clone(), alias));
                    } else {
                        m.vis = public();
                    }
                    if !self.cfg.enabled(&m.attrs, true) {
                        continue;
                    }
                    let name = m.ident.unraw().to_string();
                    let child = format!("{path}::{name}");
                    let child_test = test || !self.cfg.enabled(&m.attrs, false);
                    if child_test && !test && !self.tested {
                        self.sources.test_only.insert(child.clone());
                    }
                    if let Some((_, content)) = &mut m.content {
                        // A `#[path]` inside an inline module is relative to the module's
                        // directory, as its child modules are.
                        let inner = dir.join(&name);
                        self.items(content, &inner, &inner, &child, child_test)?;
                    } else {
                        let (file, child_dir) = match self.cfg.path_attr(&m.attrs, true) {
                            Some(p) => {
                                let file = here.join(p);
                                let child_dir = file.parent().unwrap_or(here).to_owned();
                                (file, child_dir)
                            }
                            None => {
                                let flat = dir.join(format!("{name}.rs"));
                                let nested = dir.join(&name).join("mod.rs");
                                let file = if flat.exists() { flat } else { nested };
                                (file, dir.join(&name))
                            }
                        };
                        // Published crates can leave out the files of their tests.
                        if child_test && !file.exists() {
                            continue;
                        }
                        if !file.exists() {
                            bail!("module {child} has no file {}", file.display());
                        }
                        self.file(&file, &child_dir, &child, child_test)?;
                    }
                }
                syn::Item::Fn(f) => {
                    strip_lint_levels(&mut f.attrs);
                    let mut harness = f.attrs.iter().any(|a| a.path().is_ident("test"));
                    let here = format!("{path}::{}", f.sig.ident.unraw());
                    if self.tested && harness {
                        f.attrs.retain(|a| !a.path().is_ident("test"));
                        self.sources.plain_tests.insert(here);
                        harness = false;
                    } else if self.tested && test && f.attrs.iter().any(expands) {
                        // What the macro makes of a test is only in the
                        // harness.
                        self.sources.test_only.insert(here);
                        continue;
                    }
                    if returns_opaque(&f.sig) {
                        let here = format!("{path}::{}", f.sig.ident.unraw());
                        self.sources.opaque_results.insert(here);
                    }
                    // A function that was hidden stays so: public, an import
                    // of all the module has would bring its name to where
                    // another of that name is in scope.
                    let name = &f.sig.ident;
                    let twin = match f.vis {
                        syn::Visibility::Public(_) => None,
                        _ if harness => None,
                        _ => {
                            let test = test || self.tested;
                            forwarder(&f.attrs, &f.sig, &quote::quote!(#name), &self.cfg, test)
                        }
                    };
                    match twin {
                        Some(twin) => {
                            self.sources
                                .twinned
                                .insert(format!("{path}::{}", name.unraw()));
                            fn_twins.push(syn::parse_quote!(#twin));
                        }
                        None => f.vis = public(),
                    }
                    if !test
                        && !self.tested
                        && (harness
                            || (self.cfg.enabled(&f.attrs, true)
                                && !self.cfg.enabled(&f.attrs, false)))
                    {
                        self.sources
                            .test_only
                            .insert(format!("{path}::{}", f.sig.ident.unraw()));
                    }
                }
                syn::Item::Impl(imp) => {
                    strip_lint_levels(&mut imp.attrs);
                    if imp.trait_.is_none() {
                        let for_tests = |cfg: &Cfg, attrs: &[syn::Attribute]| {
                            cfg.enabled(attrs, true) && !cfg.enabled(attrs, false)
                        };
                        let impl_for_tests = for_tests(&self.cfg, &imp.attrs);
                        let mut twins: Vec<syn::ImplItem> = vec![];
                        for it in &mut imp.items {
                            match it {
                                syn::ImplItem::Fn(f) => {
                                    let name = &f.sig.ident;
                                    let only = impl_for_tests || for_tests(&self.cfg, &f.attrs);
                                    if !test && !self.tested && only {
                                        // The source path of a method has
                                        // no name where its impl is.
                                        self.sources
                                            .test_only
                                            .insert(format!("{path}::::{}", name.unraw()));
                                    }
                                    if returns_opaque(&f.sig) {
                                        self.sources
                                            .opaque_results
                                            .insert(format!("{path}::::{}", name.unraw()));
                                    }
                                    let callee = quote::quote!(Self::#name);
                                    let test = test || self.tested;
                                    match forwarder(&f.attrs, &f.sig, &callee, &self.cfg, test) {
                                        Some(twin) => {
                                            let name = name.unraw();
                                            self.sources
                                                .forwarded
                                                .insert(format!("{path}::{name}"));
                                            twins.push(syn::parse_quote!(#twin));
                                        }
                                        None => f.vis = public(),
                                    }
                                }
                                syn::ImplItem::Const(c) => c.vis = public(),
                                syn::ImplItem::Type(t) => t.vis = public(),
                                _ => {}
                            }
                        }
                        imp.items.extend(twins);
                    }
                }
                syn::Item::Struct(s) => {
                    s.vis = public();
                    strip_non_exhaustive(&mut s.attrs);
                    let name = s.ident.unraw().to_string();
                    let is_public = |f: &syn::Field| matches!(f.vis, syn::Visibility::Public(_));
                    // `x.f` is a field of what `x` dereferences to where its
                    // own `f` is hidden, and would be its own if that were
                    // public. See `Sources::open`.
                    if !self.derefs.contains(&name) || s.fields.iter().all(is_public) {
                        self.sources.open_types.insert(format!("{path}::{name}"));
                        for f in &mut s.fields {
                            f.vis = public();
                        }
                    } else if let Some(at) = &self.module_file {
                        let closed = &mut self.sources.closed;
                        closed.insert(format!("{path}::{name}"), at.clone());
                    }
                }
                syn::Item::Enum(e) => {
                    e.vis = public();
                    self.sources
                        .open_types
                        .insert(format!("{path}::{}", e.ident.unraw()));
                    strip_non_exhaustive(&mut e.attrs);
                    for v in &mut e.variants {
                        strip_non_exhaustive(&mut v.attrs);
                    }
                }
                syn::Item::Union(u) => u.vis = public(),
                syn::Item::Type(t) => t.vis = public(),
                syn::Item::Const(c) => c.vis = public(),
                syn::Item::Static(s) => s.vis = public(),
                syn::Item::Trait(t) => t.vis = public(),
                syn::Item::TraitAlias(t) => t.vis = public(),
                syn::Item::Macro(m)
                    if m.mac
                        .path
                        .segments
                        .last()
                        .is_some_and(|s| s.ident == "cfg_if") =>
                {
                    let tokens = std::mem::take(&mut m.mac.tokens);
                    m.mac.tokens = self.cfg_if(tokens, dir, here, path, test)?;
                }
                syn::Item::Macro(m) => {
                    use quote::ToTokens as _;
                    let mut tokens = unrestricted(std::mem::take(&mut m.mac.tokens));
                    let used = m.mac.path.get_ident().map(|i| i.unraw().to_string());
                    if m.mac.path.is_ident("macro_rules") {
                        tokens = matchers_as_written(tokens);
                        if let Some(name) = &m.ident {
                            let name = name.unraw().to_string();
                            if let Some(written) = written_items(tokens.clone()) {
                                self.unit_macros.insert(name, written);
                            } else if takes_items(tokens.clone()) {
                                self.item_macros.insert(name);
                            }
                        }
                    } else if used.is_some_and(|name| self.item_macros.contains(&name))
                        && let Ok(mut file) = syn::parse2::<syn::File>(tokens.clone())
                    {
                        let outer = self.module_file.take();
                        let patched = self.items(&mut file.items, dir, here, path, test);
                        self.module_file = outer;
                        patched?;
                        tokens = file.to_token_stream();
                    }
                    m.mac.tokens = tokens;
                }
                _ => {}
            }
        }
        items.extend(fn_twins);
        for (attrs, module, alias) in aliases {
            let cfgs: Vec<&syn::Attribute> =
                attrs.iter().filter(|a| a.path().is_ident("cfg")).collect();
            items.push(syn::parse_quote! {
                #(#cfgs)*
                #[doc(hidden)]
                pub mod #alias {
                    pub use super::#module::*;
                }
            });
        }
        Ok(())
    }
}

impl Patcher<'_> {
    /// The arms of a `cfg_if!`, with the items of the arm it selects (the
    /// first whose `cfg` holds) patched like a module's.
    fn cfg_if(
        &mut self,
        tokens: proc_macro2::TokenStream,
        dir: &Path,
        here: &Path,
        path: &str,
        test: bool,
    ) -> Result<proc_macro2::TokenStream> {
        use proc_macro2::{Delimiter, Group, TokenTree};
        use quote::ToTokens as _;
        let mut out = proc_macro2::TokenStream::new();
        // The tokens since the last arm: `if #[cfg(..)]`, `else if ..`, `else`.
        let mut head: Vec<TokenTree> = vec![];
        let mut selected = false;
        for tt in tokens {
            match tt {
                TokenTree::Group(g) if g.delimiter() == Delimiter::Brace => {
                    let attrs: Vec<syn::Attribute> = head
                        .windows(2)
                        .filter_map(|w| match (&w[0], &w[1]) {
                            (TokenTree::Punct(p), TokenTree::Group(b))
                                if p.as_char() == '#' && b.delimiter() == Delimiter::Bracket =>
                            {
                                syn::parse2::<syn::Meta>(b.stream()).ok()
                            }
                            _ => None,
                        })
                        .map(|meta| syn::parse_quote!(#[#meta]))
                        .collect();
                    out.extend(head.drain(..));
                    let holds = self.cfg.enabled(&attrs, true);
                    if selected || !holds {
                        out.extend([TokenTree::Group(g)]);
                        continue;
                    }
                    selected = true;
                    let mut file: syn::File = syn::parse2(g.stream())
                        .with_context(|| format!("parsing a `cfg_if!` arm in {path}"))?;
                    let outer = self.module_file.take();
                    let done = self.items(&mut file.items, dir, here, path, test);
                    self.module_file = outer;
                    done?;
                    let mut patched = Group::new(Delimiter::Brace, file.to_token_stream());
                    patched.set_span(g.span());
                    out.extend([TokenTree::Group(patched)]);
                }
                other => head.push(other),
            }
        }
        out.extend(head);
        Ok(out)
    }
}

/// Whether `a` is an attribute that a macro of some crate expands, as far
/// as its path tells: those of the language have one name, and those of
/// tools change nothing.
fn expands(a: &syn::Attribute) -> bool {
    let mut path = a.path().segments.iter();
    match (path.next(), path.next()) {
        (Some(tool), Some(_)) => !["rustfmt", "clippy", "diagnostic", "rustdoc", "miri"]
            .iter()
            .any(|t| tool.ident == t),
        _ => false,
    }
}

/// `tokens` with every `cfg` and `cfg_attr` attribute and every `cfg!` as
/// they are when the crate is compiled for its tests: the predicate `test`
/// holds.
fn for_tests(tokens: proc_macro2::TokenStream) -> proc_macro2::TokenStream {
    use proc_macro2::{Delimiter, Group, Ident, TokenStream, TokenTree};
    fn group(g: &Group, of: TokenStream) -> TokenTree {
        let mut new = Group::new(g.delimiter(), of);
        new.set_span(g.span());
        TokenTree::Group(new)
    }
    fn predicate(tokens: TokenStream) -> TokenStream {
        let mut out = TokenStream::new();
        for tt in tokens {
            match tt {
                TokenTree::Ident(i) if i == "test" => {
                    out.extend([
                        TokenTree::Ident(Ident::new("all", i.span())),
                        TokenTree::Group(Group::new(Delimiter::Parenthesis, TokenStream::new())),
                    ]);
                }
                TokenTree::Group(g) => out.extend([group(&g, predicate(g.stream()))]),
                other => out.extend([other]),
            }
        }
        out
    }
    /// The inside of an attribute, or of the list a `cfg_attr` holds.
    fn attribute(tokens: TokenStream) -> TokenStream {
        let mut out = TokenStream::new();
        let mut tokens = tokens.into_iter().peekable();
        while let Some(tt) = tokens.next() {
            let of = match &tt {
                TokenTree::Ident(i) if i == "cfg" || i == "cfg_attr" => Some(i == "cfg_attr"),
                _ => None,
            };
            out.extend([tt]);
            let (Some(conditional), Some(TokenTree::Group(_))) = (of, tokens.peek()) else {
                continue;
            };
            let Some(TokenTree::Group(g)) = tokens.next() else {
                continue;
            };
            if !conditional {
                out.extend([group(&g, predicate(g.stream()))]);
                continue;
            }
            let mut inner = g.stream().into_iter();
            let is_comma = |tt: &TokenTree| matches!(tt, TokenTree::Punct(p) if p.as_char() == ',');
            let condition: TokenStream = inner.by_ref().take_while(|tt| !is_comma(tt)).collect();
            let mut new = predicate(condition);
            new.extend([TokenTree::Punct(proc_macro2::Punct::new(
                ',',
                proc_macro2::Spacing::Alone,
            ))]);
            new.extend(attribute(inner.collect()));
            out.extend([group(&g, new)]);
        }
        out
    }
    let is = |tt: Option<&TokenTree>, c: char| matches!(tt, Some(TokenTree::Punct(p)) if p.as_char() == c);
    let mut out: Vec<TokenTree> = vec![];
    for tt in tokens {
        let TokenTree::Group(g) = tt else {
            out.push(tt);
            continue;
        };
        let n = out.len();
        let before = |back: usize| n.checked_sub(back).and_then(|i| out.get(i));
        let attr = g.delimiter() == Delimiter::Bracket
            && (is(before(1), '#') || (is(before(1), '!') && is(before(2), '#')));
        let cfg_macro = g.delimiter() == Delimiter::Parenthesis
            && is(before(1), '!')
            && matches!(before(2), Some(TokenTree::Ident(i)) if i == "cfg");
        let inner = if attr {
            attribute(g.stream())
        } else if cfg_macro {
            predicate(g.stream())
        } else {
            for_tests(g.stream())
        };
        out.push(group(&g, inner));
    }
    out.into_iter().collect()
}

/// A public twin of a function or of a method of an inherent impl, which
/// only calls it as `callee`, for code outside the crate to call. The
/// function keeps its visibility: where a method is private, a call `x.f()`
/// elsewhere is one of a trait's method of that name, and would be one of
/// `f` if it were public. `None` for one that takes any number of
/// arguments, which nothing can pass on. It has the parameters that `cfg`
/// has the function compiled with.
fn forwarder(
    attrs: &[syn::Attribute],
    sig: &syn::Signature,
    callee: &proc_macro2::TokenStream,
    cfg: &Cfg,
    test: bool,
) -> Option<proc_macro2::TokenStream> {
    if sig.variadic.is_some() {
        return None;
    }
    let mut sig = sig.clone();
    let name = sig.ident.clone();
    sig.ident = quote::format_ident!("{ALIAS}{}", name.unraw());
    let mut args: Vec<proc_macro2::TokenStream> = vec![];
    let params = std::mem::take(&mut sig.inputs);
    for (i, mut arg) in params.into_iter().enumerate() {
        match &mut arg {
            syn::FnArg::Receiver(_) => args.push(quote::quote!(self)),
            syn::FnArg::Typed(arg) => {
                if !cfg.enabled(&arg.attrs, test) {
                    continue;
                }
                arg.attrs.clear();
                let passed = quote::format_ident!("__p{i}");
                *arg.pat = syn::parse_quote!(#passed);
                args.push(quote::quote!(#passed));
            }
        }
        sig.inputs.push(arg);
    }
    // rustc can't infer one the arguments and the result don't name.
    let own = sig.generics.params.iter().filter_map(|p| match p {
        syn::GenericParam::Type(t) => Some(&t.ident),
        syn::GenericParam::Const(c) => Some(&c.ident),
        syn::GenericParam::Lifetime(_) => None,
    });
    let own: Vec<_> = own.collect();
    let own = if own.is_empty() {
        quote::quote!()
    } else {
        quote::quote!(::<#(#own),*>)
    };
    let mut call = quote::quote!(#callee #own(#(#args),*));
    if sig.unsafety.is_some() {
        call = quote::quote!(unsafe { #call });
    }
    // `#[tokio::main]` and `#[tokio::test]` make a function of an `async`
    // one that blocks on its body.
    let blocks = attrs.iter().any(|a| {
        let mut path = a.path().segments.iter().map(|s| s.ident.to_string());
        path.next().as_deref() == Some(crate::tokio_table::CRATE)
            && matches!(path.next().as_deref(), Some("main" | "test"))
    });
    if blocks {
        sig.asyncness = None;
    }
    if sig.asyncness.is_some() {
        call = quote::quote!(#call.await);
    }
    let kept = |a: &&syn::Attribute| {
        ["cfg", "cfg_attr", "target_feature"]
            .iter()
            .any(|kind| a.path().is_ident(kind))
    };
    let attrs: Vec<&syn::Attribute> = attrs.iter().filter(kept).collect();
    Some(quote::quote! {
        #(#attrs)*
        #[doc(hidden)]
        pub #sig {
            #call
        }
    })
}

/// `tokens`, those of a macro's definition or use, where each item that is
/// `pub(crate)`, `pub(super)` or `pub(in ..)` is `pub`: a trait the patch
/// made public can have such a type in an impl, which rustc rejects. An
/// import stays as it is, since what it names may not be public.
fn unrestricted(tokens: proc_macro2::TokenStream) -> proc_macro2::TokenStream {
    use proc_macro2::{Delimiter, Group, TokenTree};
    let restricts = |g: &Group| {
        let mut inner = g.stream().into_iter();
        g.delimiter() == Delimiter::Parenthesis
            && match (inner.next(), inner.next()) {
                (Some(TokenTree::Ident(first)), rest) => {
                    first == "in" || (rest.is_none() && (first == "crate" || first == "super"))
                }
                _ => false,
            }
    };
    let mut out = vec![];
    let mut tokens = tokens.into_iter().peekable();
    while let Some(token) = tokens.next() {
        match token {
            TokenTree::Group(g) => {
                let mut opened = Group::new(g.delimiter(), unrestricted(g.stream()));
                opened.set_span(g.span());
                out.push(TokenTree::Group(opened));
            }
            TokenTree::Ident(public) if public == "pub" => {
                out.push(TokenTree::Ident(public));
                if let Some(TokenTree::Group(g)) = tokens.peek()
                    && restricts(g)
                    && let Some(restriction) = tokens.next()
                    && matches!(tokens.peek(), Some(TokenTree::Ident(next)) if next == "use")
                {
                    out.push(restriction);
                }
            }
            other => out.push(other),
        }
    }
    out.into_iter().collect()
}

/// The items a `macro_rules!` of these `rules` writes where it is used, if
/// it has one rule, which takes nothing and writes items that say nothing of
/// `$crate`: its use stands for those items as they are written.
fn written_items(rules: proc_macro2::TokenStream) -> Option<Vec<syn::Item>> {
    use proc_macro2::{Delimiter, TokenStream, TokenTree};
    fn literal(tokens: TokenStream) -> bool {
        let mut dollar = false;
        tokens.into_iter().all(|t| {
            let after_dollar = std::mem::replace(
                &mut dollar,
                matches!(&t, TokenTree::Punct(p) if p.as_char() == '$'),
            );
            match t {
                TokenTree::Group(g) => literal(g.stream()),
                TokenTree::Ident(i) => !(after_dollar && i == "crate"),
                TokenTree::Punct(p) => !(after_dollar && p.as_char() == '$'),
                TokenTree::Literal(_) => true,
            }
        })
    }
    let mut rules = rules.into_iter();
    let (Some(TokenTree::Group(matcher)), Some(TokenTree::Punct(eq)), Some(TokenTree::Punct(gt))) =
        (rules.next(), rules.next(), rules.next())
    else {
        return None;
    };
    let Some(TokenTree::Group(body)) = rules.next() else {
        return None;
    };
    let rest = match rules.next() {
        Some(TokenTree::Punct(p)) if p.as_char() == ';' => rules.next(),
        other => other,
    };
    if !matcher.stream().is_empty()
        || eq.as_char() != '='
        || gt.as_char() != '>'
        || body.delimiter() != Delimiter::Brace
        || rest.is_some()
        || !literal(body.stream())
    {
        return None;
    }
    let file: syn::File = syn::parse2(body.stream()).ok()?;
    (!file.items.is_empty()).then_some(file.items)
}

/// Whether each of the `rules` of a `macro_rules!` matches `$($name:item)*`
/// and nothing else: what a use of it holds are items of the module the use
/// is in, which the patch opens like the module's others.
fn takes_items(rules: proc_macro2::TokenStream) -> bool {
    use proc_macro2::{Delimiter, TokenTree};
    let items = |matcher: &proc_macro2::Group| {
        let tokens: Vec<TokenTree> = matcher.stream().into_iter().collect();
        let [
            TokenTree::Punct(dollar),
            TokenTree::Group(repeated),
            TokenTree::Punct(star),
        ] = &tokens[..]
        else {
            return false;
        };
        let repeated: Vec<TokenTree> = repeated.stream().into_iter().collect();
        dollar.as_char() == '$'
            && star.as_char() == '*'
            && matches!(
                &repeated[..],
                [
                    TokenTree::Punct(dollar),
                    TokenTree::Ident(_),
                    TokenTree::Punct(colon),
                    TokenTree::Ident(kind),
                ] if dollar.as_char() == '$' && colon.as_char() == ':' && kind == "item"
            )
    };
    let mut rules = rules.into_iter().peekable();
    let mut any = false;
    while let Some(token) = rules.next() {
        let arrow = matches!(rules.peek(), Some(TokenTree::Punct(p)) if p.as_char() == '=');
        if let TokenTree::Group(matcher) = &token
            && arrow
        {
            if matcher.delimiter() == Delimiter::None || !items(matcher) {
                return false;
            }
            any = true;
        }
    }
    any
}

/// The rules of a `macro_rules!`, without the doc comments in what they
/// match: rustc skips one there, and the copy is printed with a `#[doc]`
/// attribute in its place, which a use of the macro would have to have.
fn matchers_as_written(rules: proc_macro2::TokenStream) -> proc_macro2::TokenStream {
    use proc_macro2::{Group, TokenStream, TokenTree};
    fn uncommented(tokens: TokenStream) -> TokenStream {
        let mut out = vec![];
        let mut tokens = tokens.into_iter().peekable();
        while let Some(token) = tokens.next() {
            match token {
                TokenTree::Group(g) => {
                    let mut inner = Group::new(g.delimiter(), uncommented(g.stream()));
                    inner.set_span(g.span());
                    out.push(TokenTree::Group(inner));
                }
                // All of a doc comment's tokens have the comment as their source.
                TokenTree::Punct(p)
                    if p.as_char() == '#'
                        && p.span().source_text().is_some_and(|t| t.starts_with('/')) =>
                {
                    while tokens
                        .next_if(|t| !matches!(t, TokenTree::Group(_)))
                        .is_some()
                    {}
                    tokens.next();
                }
                other => out.push(other),
            }
        }
        out.into_iter().collect()
    }
    let mut out = vec![];
    let mut rules = rules.into_iter().peekable();
    while let Some(token) = rules.next() {
        let arrow = matches!(rules.peek(), Some(TokenTree::Punct(p)) if p.as_char() == '=');
        out.push(match token {
            TokenTree::Group(matcher) if arrow => {
                let mut written = Group::new(matcher.delimiter(), uncommented(matcher.stream()));
                written.set_span(matcher.span());
                TokenTree::Group(written)
            }
            other => other,
        });
    }
    out.into_iter().collect()
}

fn public() -> syn::Visibility {
    syn::Visibility::Public(syn::token::Pub::default())
}

/// `#[non_exhaustive]` only stops other crates from building or fully
/// matching a type, which is what the bindings do to cross it by value.
fn strip_non_exhaustive(attrs: &mut Vec<syn::Attribute>) {
    attrs.retain(|a| !a.path().is_ident("non_exhaustive"));
}

/// Drops `deny` and `forbid` lint levels, also those set for some `cfg`.
fn strip_lint_levels(attrs: &mut Vec<syn::Attribute>) {
    let is_level = |path: &syn::Path| path.is_ident("deny") || path.is_ident("forbid");
    attrs.retain(|a| match &a.meta {
        syn::Meta::List(l) if l.path.is_ident("cfg_attr") => {
            let set = metas(&l.tokens);
            set.len() < 2 || !set.iter().skip(1).all(|m| is_level(m.path()))
        }
        m => !is_level(m.path()),
    });
}

/// What `rustc` prints with `args`.
fn rustc(args: &[&str]) -> Result<String> {
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let out = std::process::Command::new(rustc)
        .args(args)
        .output()
        .with_context(|| format!("running `rustc {}`", args.join(" ")))?;
    if !out.status.success() {
        bail!("`rustc {}` failed", args.join(" "));
    }
    Ok(String::from_utf8(out.stdout)?)
}

/// The lints that are errors with no `deny` in the source. Allowing
/// `warnings` leaves them as they are.
fn denied_lints() -> Result<Vec<String>> {
    Ok(denied(&rustc(&["-W", "help"])?))
}

/// Reads `rustc -W help` output: `arithmetic-overflow  deny  what it finds`.
fn denied(help: &str) -> Vec<String> {
    let lints = help.lines().filter_map(|line| {
        let mut words = line.split_whitespace();
        let (name, level) = (words.next()?, words.next()?);
        matches!(level, "deny" | "forbid").then(|| name.replace('-', "_"))
    });
    lints.collect()
}

/// The `[lints]` of a manifest that allow every lint, those of `denied`
/// among them. The compiler of the bindings can lack one of these.
fn allowed(denied: &[String]) -> toml_edit::Table {
    let mut rust = toml_edit::Table::new();
    let rest = ["warnings", "unknown_lints"];
    for lint in rest.into_iter().chain(denied.iter().map(String::as_str)) {
        rust.insert(lint, toml_edit::value("allow"));
    }
    let mut lints = toml_edit::Table::new();
    lints.set_implicit(true);
    lints.insert("rust", toml_edit::Item::Table(rust));
    lints
}

/// The configuration a crate compiles in: the host's `rustc --print cfg`
/// and the crate's features. `test` is a parameter of each question.
#[derive(Clone, Default)]
pub(crate) struct Cfg {
    set: BTreeSet<(String, Option<String>)>,
}

impl Cfg {
    pub(crate) fn host() -> Result<Cfg> {
        Ok(Cfg::parse(&rustc(&["--print", "cfg"])?))
    }

    /// Reads `rustc --print cfg` output: `unix`, `target_os="macos"`.
    fn parse(text: &str) -> Cfg {
        let set = text
            .lines()
            .map(|l| match l.split_once('=') {
                Some((k, v)) => (k.to_owned(), Some(v.trim_matches('"').to_owned())),
                None => (l.to_owned(), None),
            })
            .collect();
        Cfg { set }
    }

    fn with_features(&self, features: &[String]) -> Cfg {
        let mut c = self.clone();
        c.set.extend(
            features
                .iter()
                .map(|f| ("feature".to_owned(), Some(f.clone()))),
        );
        c
    }

    /// The value of the predicate `m`.
    fn eval(&self, m: &syn::Meta, test: bool) -> bool {
        match m {
            syn::Meta::Path(p) => {
                let Some(name) = p.get_ident().map(ToString::to_string) else {
                    return false;
                };
                (test && name == "test") || self.set.contains(&(name, None))
            }
            syn::Meta::NameValue(nv) => {
                let (
                    Some(name),
                    syn::Expr::Lit(syn::ExprLit {
                        lit: syn::Lit::Str(s),
                        ..
                    }),
                ) = (nv.path.get_ident(), &nv.value)
                else {
                    return false;
                };
                self.set.contains(&(name.to_string(), Some(s.value())))
            }
            syn::Meta::List(l) => {
                let ms = metas(&l.tokens);
                if l.path.is_ident("all") {
                    ms.iter().all(|m| self.eval(m, test))
                } else if l.path.is_ident("any") {
                    ms.iter().any(|m| self.eval(m, test))
                } else if l.path.is_ident("not") {
                    ms.len() == 1 && !self.eval(&ms[0], test)
                } else {
                    false
                }
            }
        }
    }

    /// The attributes in effect: `cfg_attr`s whose predicate holds are
    /// expanded, and the rest kept as they are.
    fn active(&self, attrs: &[syn::Attribute], test: bool) -> Vec<syn::Meta> {
        let mut out = vec![];
        for a in attrs {
            if let syn::Meta::List(l) = &a.meta
                && l.path.is_ident("cfg_attr")
            {
                let ms = metas(&l.tokens);
                if let Some((pred, rest)) = ms.split_first()
                    && self.eval(pred, test)
                {
                    out.extend(rest.iter().cloned());
                }
            } else {
                out.push(a.meta.clone());
            }
        }
        out
    }

    /// Whether every `cfg` on an item holds.
    fn enabled(&self, attrs: &[syn::Attribute], test: bool) -> bool {
        self.active(attrs, test).iter().all(|m| match m {
            syn::Meta::List(l) if l.path.is_ident("cfg") => {
                let ms = metas(&l.tokens);
                ms.len() == 1 && self.eval(&ms[0], test)
            }
            _ => true,
        })
    }

    fn path_attr(&self, attrs: &[syn::Attribute], test: bool) -> Option<String> {
        self.active(attrs, test).into_iter().find_map(|m| match m {
            syn::Meta::NameValue(nv) if nv.path.is_ident("path") => match nv.value {
                syn::Expr::Lit(syn::ExprLit {
                    lit: syn::Lit::Str(s),
                    ..
                }) => Some(s.value()),
                _ => None,
            },
            _ => None,
        })
    }
}

/// The comma-separated metas in `tokens`.
fn metas(tokens: &proc_macro2::TokenStream) -> Vec<syn::Meta> {
    use syn::parse::Parser;
    syn::punctuated::Punctuated::<syn::Meta, syn::Token![,]>::parse_terminated
        .parse2(tokens.clone())
        .map(|p| p.into_iter().collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(s: &str) -> syn::Meta {
        syn::parse_str(s).unwrap()
    }

    #[test]
    fn cfg_predicates() {
        let cfg = Cfg::parse("unix\ntarget_os=\"macos\"\n").with_features(&["std".into()]);
        let holds = |s: &str, test: bool| cfg.eval(&meta(s), test);
        assert!(holds("test", true));
        assert!(!holds("test", false));
        assert!(holds("all(unix, target_os = \"macos\")", false));
        assert!(!holds("windows", false));
        assert!(holds("any(test, unix)", false));
        assert!(holds("not(test)", false));
        assert!(holds("feature = \"std\"", false));
        assert!(!holds("feature = \"alloc\"", false));
    }

    #[test]
    fn walk_makes_items_public_and_records_test_modules() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lib.rs");
        std::fs::write(
            &root,
            "#![deny(missing_docs)]\nmod a;\n#[cfg_attr(unix, path = \"u.rs\")]\n#[cfg_attr(windows, path = \"w.rs\")]\nmod os;\n#[cfg(windows)]\nmod gone;\nfn f() {}\n#[cfg(test)]\nmod tests { fn helper() {} }\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("a.rs"),
            "pub(crate) struct S;\nstruct Held(u8);\npub struct Holder<T>(T, u8);\nimpl<T> std::ops::Deref\n    for Holder<T> { type Target = T; fn deref(&self) -> &T { &self.0 } }\npub struct Shown { pub all: u8 }\nimpl std::ops::Deref for Shown { type Target = u8; fn deref(&self) -> &u8 { &self.all } }\nmod inner { pub struct Bytes(Vec<u8>);\nimpl std::ops::Deref for Bytes { type Target = Vec<u8>; fn deref(&self) -> &Vec<u8> { &self.0 } } }\nimpl S { #[cfg(test)] fn t(&self) {} fn m(&self) {} fn n(&self, #[cfg(unix)] (a, _): u8, #[cfg(windows)] b: u8) {} }\n#[cfg(test)]\nfn only() {}\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("u.rs"), "fn on_unix() {}\n").unwrap();
        let mut sources = Sources::default();
        let cfg = Cfg::parse("unix\n");
        patch_crate(&mut sources, cfg, &root, "k", "k", false).unwrap();
        let u = std::fs::read_to_string(dir.path().join("u.rs")).unwrap();
        // A hidden function stays so, and has a public twin that calls it.
        assert!(u.starts_with("fn on_unix"), "{u}");
        assert!(
            u.contains("pub fn __baml_port_on_unix() {\n    on_unix()"),
            "{u}"
        );
        assert_eq!(
            sources.fn_path("k::os::on_unix"),
            "k::os::__baml_port_on_unix"
        );
        assert_eq!(sources.fn_path("k::os::other"), "k::os::other");
        let lib = std::fs::read_to_string(&root).unwrap();
        let a = std::fs::read_to_string(dir.path().join("a.rs")).unwrap();
        assert!(!lib.contains("deny"));
        assert!(lib.contains("pub mod a;"));
        assert!(lib.contains("pub fn __baml_port_f()"));
        assert!(a.contains("pub struct S;"));
        // The fields of a type that dereferences to another stay hidden.
        assert!(a.contains("pub struct Held(pub u8);"), "{a}");
        assert!(a.contains("pub struct Holder<T>(T, u8);"), "{a}");
        assert!(sources.is_open("k::a::Held") && !sources.is_open("k::a::Holder"));
        // Unless all are public as written.
        assert!(sources.is_open("k::a::Shown"));
        // Or the translation tells that none can be taken for another.
        assert!(a.contains("pub struct Bytes(Vec<u8>);"), "{a}");
        let closed: Vec<&str> = sources.closed().collect();
        assert_eq!(closed, ["k::a::Holder", "k::a::inner::Bytes"]);
        assert!(sources.may_deref("k::other::Bytes") && !sources.may_deref("k::a::Held"));
        sources
            .open(&BTreeSet::from(["k::a::inner::Bytes".to_owned()]))
            .unwrap();
        let a = std::fs::read_to_string(dir.path().join("a.rs")).unwrap();
        assert!(a.contains("pub struct Bytes(pub Vec<u8>);"), "{a}");
        assert!(a.contains("pub struct Holder<T>(T, u8);"), "{a}");
        assert!(sources.is_open("k::a::inner::Bytes") && !sources.is_open("k::a::Holder"));
        assert_eq!(sources.closed().collect::<Vec<_>>(), ["k::a::Holder"]);
        // A method keeps its visibility, and has a public twin that calls it.
        assert!(
            a.contains("pub fn __baml_port_n(&self, __p1: u8) {\n        Self::n(self, __p1)"),
            "{a}"
        );
        assert!(a.contains("\n    fn m(&self)"), "{a}");
        assert!(
            a.contains("pub fn __baml_port_m(&self) {\n        Self::m(self)"),
            "{a}"
        );
        assert_eq!(sources.method_name("k::a", "m"), "__baml_port_m");
        assert_eq!(sources.method_name("k", "m"), "m");
        assert!(sources.is_test_only("k::tests::helper"));
        assert!(sources.is_test_only("k::a::only"));
        assert!(sources.is_test_only("k::a::::t") && !sources.is_test_only("k::a::::m"));
        assert!(!sources.is_test_only("k::a::S"));
        assert!(!sources.is_test_only("k::testsuite"));
    }

    #[test]
    fn a_macro_that_takes_nothing_is_patched_where_it_is_used() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lib.rs");
        std::fs::write(
            &root,
            "macro_rules! root {\n  () => { mod held; macro_rules! tri { ($e:expr) => { $e }; } fn f() {} };\n}\nroot!();\nmacro_rules! named { () => { fn g() { $crate::f() } }; }\nnamed!();\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("held.rs"), "struct S(u8);\n").unwrap();
        let mut sources = Sources::default();
        patch_crate(&mut sources, Cfg::parse("unix\n"), &root, "k", "k", false).unwrap();
        let lib = std::fs::read_to_string(&root).unwrap();
        assert!(lib.contains("\npub mod held;"), "{lib}");
        assert!(lib.contains("pub fn __baml_port_f()"), "{lib}");
        assert!(lib.contains("\nnamed!();"), "{lib}");
        let held = std::fs::read_to_string(dir.path().join("held.rs")).unwrap();
        assert!(held.contains("pub struct S(pub u8);"), "{held}");
    }

    #[test]
    fn cfg_if_patches_the_arm_it_selects() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lib.rs");
        std::fs::write(
            &root,
            "cfg_if::cfg_if! {\n  if #[cfg(windows)] { mod w; }\n  else if #[cfg(unix)] { mod u; fn g() {} }\n  else { mod other; }\n}\n#[test]\nfn t() {}\nstruct P(u8);\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("u.rs"), "fn on_unix() {}\n").unwrap();
        let mut sources = Sources::default();
        patch_crate(&mut sources, Cfg::parse("unix\n"), &root, "k", "k", false).unwrap();
        let lib = std::fs::read_to_string(&root).unwrap();
        let u = std::fs::read_to_string(dir.path().join("u.rs")).unwrap();
        assert!(lib.contains("pub mod u;"), "{lib}");
        assert!(lib.contains("pub fn __baml_port_g()"), "{lib}");
        assert!(!lib.contains("pub mod w"), "{lib}");
        assert!(!lib.contains("pub mod other"), "{lib}");
        assert!(lib.contains("pub struct P(pub u8);"), "{lib}");
        assert!(u.contains("pub fn __baml_port_on_unix"), "{u}");
        assert!(sources.is_test_only("k::t"));
    }

    #[test]
    fn a_path_in_an_inline_module_is_relative_to_its_directory() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lib.rs");
        std::fs::write(
            &root,
            "mod raw {\n    #[path = \"mod.rs\"]\n    mod inner;\n}\n",
        )
        .unwrap();
        std::fs::create_dir(dir.path().join("raw")).unwrap();
        std::fs::write(dir.path().join("raw/mod.rs"), "fn f() {}\n").unwrap();
        let mut sources = Sources::default();
        patch_crate(&mut sources, Cfg::parse("unix\n"), &root, "k", "k", false).unwrap();
        let inner = std::fs::read_to_string(dir.path().join("raw/mod.rs")).unwrap();
        assert!(inner.contains("pub fn __baml_port_f()"), "{inner}");
    }

    #[test]
    fn a_test_module_whose_path_is_missing_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lib.rs");
        std::fs::write(
            &root,
            "#[cfg(test)]\nmod tests {\n    #[path = \"t.rs\"]\n    mod t;\n}\n",
        )
        .unwrap();
        let mut sources = Sources::default();
        patch_crate(&mut sources, Cfg::parse("unix\n"), &root, "k", "k", false).unwrap();
        assert!(sources.is_test_only("k::tests"));
    }

    #[test]
    fn keeps_an_item_syn_only_parses_as_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lib.rs");
        // `linkme` fills a static that has no value of its own.
        std::fs::write(&root, "#[distributed_slice]\nstatic ALL: [u8];\n").unwrap();
        let mut sources = Sources::default();
        patch_crate(&mut sources, Cfg::parse("unix\n"), &root, "k", "k", false).unwrap();
        let lib = std::fs::read_to_string(&root).unwrap();
        let items = syn::parse_file(&lib).unwrap().items;
        assert!(matches!(&items[..], [syn::Item::Verbatim(_)]), "{lib}");
        assert!(lib.contains("static ALL"), "{lib}");
    }

    #[test]
    fn the_items_a_macro_takes_are_patched() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lib.rs");
        std::fs::write(
            &root,
            "macro_rules! gated { ($($item:item)*) => { $(#[cfg(unix)] $item)* }; }\nmacro_rules! named { ($(mod $name:ident;)*) => { $(mod $name;)* }; }\ngated! { mod a; struct S(u8); }\nnamed! { mod b; }\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("a.rs"), "struct T;\n").unwrap();
        std::fs::write(dir.path().join("b.rs"), "struct U;\n").unwrap();
        let mut sources = Sources::default();
        patch_crate(&mut sources, Cfg::parse("unix\n"), &root, "k", "k", false).unwrap();
        let lib = std::fs::read_to_string(&root).unwrap();
        let read = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap();
        assert!(lib.contains("pub mod a;"), "{lib}");
        assert!(lib.contains("pub struct S(pub u8);"), "{lib}");
        assert!(read("a.rs").contains("pub struct T;"));
        // What another macro does with its tokens is not known.
        assert!(
            lib.contains("mod b;") && !lib.contains("pub mod b"),
            "{lib}"
        );
        assert!(read("b.rs").starts_with("struct U;"));
    }

    #[test]
    fn a_private_module_named_like_its_crate_gets_an_alias() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lib.rs");
        std::fs::write(&root, "pub use crate::k::f;\nmod k;\npub mod memmem;\n").unwrap();
        std::fs::write(dir.path().join("k.rs"), "pub fn f() {}\nfn g() {}\n").unwrap();
        std::fs::write(dir.path().join("memmem.rs"), "").unwrap();
        let mut sources = Sources::default();
        patch_crate(&mut sources, Cfg::parse("unix\n"), &root, "k", "k", false).unwrap();
        let lib = std::fs::read_to_string(&root).unwrap();
        assert!(lib.contains("\nmod k;"), "{lib}");
        assert!(lib.contains("pub mod __baml_port_k"), "{lib}");
        assert!(lib.contains("pub use super::k::*;"), "{lib}");
        assert_eq!(sources.public_path("k::k::g"), "k::__baml_port_k::g");
        assert_eq!(sources.public_path("k::kk::g"), "k::kk::g");
        assert_eq!(sources.public_path("k::memmem::x"), "k::memmem::x");
    }

    #[test]
    fn a_hidden_module_that_globs_would_make_ambiguous_gets_an_alias() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lib.rs");
        let write = |file: &str, text: &str| {
            let file = dir.path().join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        };
        write(
            "lib.rs",
            "mod uapi;\nmod like;\nmod apart;\npub use like::*;\npub(crate) use uapi::*;\n",
        );
        write("uapi/mod.rs", "pub(crate) mod linux;\nmod other;\n");
        write("uapi/linux.rs", "pub fn f() {}\n");
        write("uapi/other.rs", "");
        write("like/mod.rs", "mod linux;\npub use self::linux::*;\n");
        write("like/linux/mod.rs", "mod linux;\nmod gnu;\n");
        write("like/linux/linux.rs", "pub struct S;\n");
        write("like/linux/gnu.rs", "");
        write("apart.rs", "mod other {}\n");
        let mut sources = Sources::default();
        patch_crate(&mut sources, Cfg::parse("unix\n"), &root, "k", "k", false).unwrap();
        let read = |file: &str| std::fs::read_to_string(dir.path().join(file)).unwrap();
        let like = read("like/mod.rs");
        assert!(like.starts_with("mod linux;"), "{like}");
        assert!(like.contains("pub mod __baml_port_linux"), "{like}");
        let uapi = read("uapi/mod.rs");
        assert!(uapi.starts_with("pub(crate) mod linux;"), "{uapi}");
        // Nothing imports all that `apart` has.
        assert!(uapi.contains("pub mod other;"), "{uapi}");
        assert!(read("apart.rs").contains("pub mod other"));
        assert_eq!(
            sources.public_path("k::like::linux::gnu::f"),
            "k::like::__baml_port_linux::gnu::f"
        );
        assert_eq!(
            sources.public_path("k::like::linux::linux::S"),
            "k::like::__baml_port_linux::__baml_port_linux::S"
        );
    }

    #[test]
    fn a_doc_comment_in_a_matcher_is_not_matched() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("lib.rs");
        std::fs::write(
            &root,
            "macro_rules! m {\n    (\n        /// Skipped.\n        a = $a:ident, #[doc = \"kept\"] $(/** Skipped. */ $b:ident)*\n    ) => {\n        /// Kept.\n        fn $a() {}\n    };\n}\n",
        )
        .unwrap();
        let mut sources = Sources::default();
        patch_crate(&mut sources, Cfg::parse("unix\n"), &root, "k", "k", false).unwrap();
        let lib = std::fs::read_to_string(&root).unwrap();
        assert!(!lib.contains("Skipped"), "{lib}");
        assert!(lib.contains("kept") && lib.contains("Kept."), "{lib}");
    }

    #[test]
    fn restricted_items_of_a_macro_are_public() {
        let opened = |text: &str| unrestricted(text.parse().unwrap()).to_string();
        assert_eq!(
            opened(
                "m! { pub(super) enum E { A } pub(in crate::a) struct S(pub(crate) u8, pub (crate::T)); }"
            ),
            opened("m! { pub enum E { A } pub struct S(pub u8, pub (crate::T)); }")
        );
        let import = "pub(crate) use a::B; pub(self) fn f() {}";
        assert_eq!(opened(import), opened(import));
        assert!(
            opened(import).contains("pub (crate) use"),
            "{}",
            opened(import)
        );
    }

    #[test]
    fn a_copy_allows_the_lints_that_are_errors_by_default() {
        let help = "Lint checks provided by rustc:\n\n  name  default  meaning\n  ----  -------  -------\n  \
                    dead-code  warn  unused\n  deref-nullptr  deny  detects a null pointer\n";
        let denied = denied(help);
        assert_eq!(denied, ["deref_nullptr"]);
        assert_eq!(
            allowed(&denied)["rust"].to_string(),
            "warnings = \"allow\"\nunknown_lints = \"allow\"\nderef_nullptr = \"allow\"\n"
        );
    }

    #[test]
    fn a_member_of_another_workspace_stands_alone() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().canonicalize().unwrap();
        let (member, sys, other) = (
            dir.join("crates/api"),
            dir.join("crates/sys"),
            dir.join("x"),
        );
        for d in [&member, &sys, &other] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(
            dir.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/*\"]\n[workspace.package]\nedition = \"2024\"\nversion = \"0.2.1\"\n[workspace.dependencies]\nsys = { path = \"crates/sys\", version = \"0.2.1\", features = [\"a\"] }\nlog = \"0.4\"\n",
        )
        .unwrap();
        let manifest = member.join("Cargo.toml");
        std::fs::write(
            &manifest,
            "[package]\nname = \"api\"\nversion.workspace = true\nedition.workspace = true\n[dependencies]\nsys = { workspace = true, features = [\"b\"], optional = true }\nlog.workspace = true\nother = { path = \"../../x\" }\nbitflags = \"2\"\n[target.'cfg(unix)'.build-dependencies]\nsys.workspace = true\n",
        )
        .unwrap();
        let versions = BTreeMap::from([(&*sys, "0.2.1".to_owned()), (&*other, "1.5.0".to_owned())]);
        stand_alone(&manifest, &member, &versions).unwrap();
        let doc: toml_edit::DocumentMut =
            std::fs::read_to_string(&manifest).unwrap().parse().unwrap();
        assert_eq!(doc["package"]["version"].as_str(), Some("0.2.1"));
        assert_eq!(doc["package"]["edition"].as_str(), Some("2024"));
        let deps = &doc["dependencies"];
        let sys = &deps["sys"];
        let features = sys["features"].as_array().unwrap().iter();
        assert_eq!(
            features.map(|f| f.as_str().unwrap()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        assert_eq!(sys["version"].as_str(), Some("0.2.1"));
        assert_eq!(sys["optional"].as_bool(), Some(true));
        assert!(sys.get("path").is_none() && sys.get("workspace").is_none());
        assert_eq!(deps["log"]["version"].as_str(), Some("0.4"));
        assert_eq!(deps["other"]["version"].as_str(), Some("=1.5.0"));
        assert!(deps["other"].get("path").is_none());
        assert_eq!(deps["bitflags"].as_str(), Some("2"));
        let of_target = &doc["target"]["cfg(unix)"]["build-dependencies"]["sys"];
        assert_eq!(of_target["version"].as_str(), Some("0.2.1"));
        assert!(of_target.get("path").is_none());
    }

    #[test]
    fn a_copy_made_again_keeps_what_is_the_same() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("from"), dir.path().join("to"));
        for d in ["sub", "target"] {
            std::fs::create_dir_all(from.join(d)).unwrap();
        }
        for (file, text) in [
            ("a.rs", "fn a() {}"),
            ("gone.rs", ""),
            ("sub/b.rs", "fn b() {}"),
            ("target/built", ""),
        ] {
            std::fs::write(from.join(file), text).unwrap();
        }
        let files = hash_dir(&from).unwrap().hex();
        copy_dir(&from, &to).unwrap();
        assert!(!to.join("target").exists());

        // What a patch and a build do to the copy.
        std::fs::write(to.join("a.rs"), "pub fn a() {}").unwrap();
        std::fs::create_dir(to.join("target")).unwrap();
        let then = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1000);
        for kept in ["sub", "sub/b.rs"] {
            let mut open = std::fs::OpenOptions::new();
            open.read(true);
            // Windows sets a time only through a handle that may write
            // attributes, and opens a directory only when asked to.
            #[cfg(windows)]
            {
                use std::os::windows::fs::OpenOptionsExt as _;
                const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
                const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
                open.access_mode(FILE_WRITE_ATTRIBUTES)
                    .custom_flags(FILE_FLAG_BACKUP_SEMANTICS);
            }
            let kept = open.open(to.join(kept)).unwrap();
            kept.set_modified(then).unwrap();
        }
        std::fs::write(from.join("target/built"), "again").unwrap();
        assert_eq!(hash_dir(&from).unwrap().hex(), files);
        std::fs::remove_file(from.join("gone.rs")).unwrap();
        assert_ne!(hash_dir(&from).unwrap().hex(), files);

        copy_dir(&from, &to).unwrap();
        let text = |file: &str| std::fs::read_to_string(to.join(file)).unwrap();
        assert_eq!(text("a.rs"), "fn a() {}");
        assert!(!to.join("gone.rs").exists());
        assert!(to.join("target").exists());
        for kept in ["sub", "sub/b.rs"] {
            let time = std::fs::metadata(to.join(kept))
                .unwrap()
                .modified()
                .unwrap();
            assert_eq!(time, then, "{kept}");
        }
    }
}
