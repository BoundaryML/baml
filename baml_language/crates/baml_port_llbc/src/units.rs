//! The libraries and programs of a build, each under a name of its own.
//!
//! Rust tells crates apart by more than their names: a build can have two
//! versions of one library, and a program can be named like the library of its
//! package. Charon's output and the merge go by names alone, so a crate that
//! shares its name is renamed before the merge.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, bail};
use cargo_metadata::{DependencyKind, Metadata, Package, PackageId, Target};
use charon_lib::ast::{Disambiguator, File, FileName, ItemId, Name, PathElem, TranslatedCrate};
use serde::{Deserialize, Serialize};

use crate::cargo::Workspace;

/// A library or program to port.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub(crate) struct Unit {
    pub package: PackageId,
    pub package_name: String,
    pub version: String,
    /// The directory of the package.
    pub root: PathBuf,
    /// `root` the way Charon writes it in the names of source files.
    pub sources: PathBuf,
    /// The directory of the workspace.
    pub workspace: PathBuf,
    /// The target's name in Cargo, for a program.
    pub bin: Option<String>,
    pub member: bool,
    /// Whether it is of a member the port is of, which it starts from.
    pub selected: bool,
    /// Whether it is translated as its test harness, which has its unit tests.
    pub tested: bool,
    /// How many uses away it is from the members of the workspace, which are
    /// at 0: one more than the closest ported crate whose code names an item
    /// of it (see [`named`]). `None` when no ported crate was found to.
    pub depth: Option<usize>,
    /// The name rustc gives it.
    pub rustc_name: String,
    /// The name it has in the port, which no other unit has.
    pub name: String,
}

impl Unit {
    pub(crate) fn shares_name(&self) -> bool {
        self.name != self.rustc_name
    }

    /// Whether `target`, a target of the unit's package, is what the unit is
    /// built from.
    pub(crate) fn is_built_from(&self, target: &Target) -> bool {
        match &self.bin {
            Some(bin) => target.is_bin() && target.name == *bin,
            None => target.is_lib() || target.is_proc_macro(),
        }
    }
}

/// The directory whose files Charon writes as `/cargo/...`.
fn cargo_home() -> Result<PathBuf> {
    if let Some(home) = std::env::var_os("CARGO_HOME") {
        return Ok(home.into());
    }
    let home = std::env::home_dir().context("there is no home directory")?;
    Ok(home.join(".cargo"))
}

/// The units of `graph`: the dependencies' libraries, then what the members
/// build, each group in order of name.
pub(crate) fn units(ws: &Workspace) -> Result<Vec<Unit>> {
    let (meta, graph) = (&ws.meta, &ws.graph);
    let pkg: BTreeMap<&PackageId, &Package> = meta.packages.iter().map(|p| (&p.id, p)).collect();
    let cargo_home = cargo_home()?;
    let unit = |p: &Package, t: &Target, member: bool| -> Result<Unit> {
        let root = p.manifest_path.parent();
        let root = root.context("manifest has no directory")?.as_std_path();
        let rustc_name = t.name.replace('-', "_");
        Ok(Unit {
            package: p.id.clone(),
            package_name: p.name.to_string(),
            version: p.version.to_string(),
            root: root.to_owned(),
            sources: root.strip_prefix(&cargo_home).map_or_else(
                |_| root.to_owned(),
                |in_home| Path::new("/cargo").join(in_home),
            ),
            workspace: meta.workspace_root.as_std_path().to_owned(),
            bin: t.is_bin().then(|| t.name.clone()),
            member,
            selected: graph.selected.contains(&p.id),
            tested: ws.tests && graph.selected.contains(&p.id) && t.test,
            depth: member.then_some(0),
            name: rustc_name.clone(),
            rustc_name,
        })
    };
    let mut units = vec![];
    for (ids, member) in [(&graph.deps, false), (&graph.members, true)] {
        for id in ids {
            for t in &pkg[id].targets {
                // Only the programs the port is of run.
                let selected = graph.selected.contains(id);
                if t.is_lib() || t.is_proc_macro() || (selected && t.is_bin()) {
                    units.push(unit(pkg[id], t, member)?);
                }
            }
        }
    }
    let mut by_name: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (i, u) in units.iter().enumerate() {
        by_name.entry(u.rustc_name.clone()).or_default().push(i);
    }
    for (name, same) in by_name.iter().filter(|(_, same)| same.len() > 1) {
        let libraries = same.iter().filter(|i| units[**i].bin.is_none()).count();
        for &i in same {
            let version = || {
                let version = pkg[&units[i].package].version.to_string();
                version.replace(|c: char| !c.is_ascii_alphanumeric(), "_")
            };
            units[i].name = match units[i].bin {
                Some(_) => format!("{name}_bin"),
                None if libraries > 1 => format!("{name}_{}", version()),
                None => name.clone(),
            };
        }
    }
    let mut taken = BTreeSet::new();
    if let Some(u) = units.iter().find(|u| !taken.insert(u.name.clone())) {
        bail!("two crates of the build would be named `{}`", u.name);
    }
    units.sort_by(|a, b| {
        let key = |u: &Unit| {
            (
                u.member,
                u.rustc_name.clone(),
                u.bin.is_some(),
                u.name.clone(),
            )
        };
        key(a).cmp(&key(b))
    });
    Ok(units)
}

/// What the code of `unit` calls the libraries among `units` that it depends
/// on, by their names in the port.
pub(crate) fn externs(meta: &Metadata, units: &[Unit], unit: &Unit) -> BTreeMap<String, String> {
    let nodes = meta.resolve.iter().flat_map(|r| &r.nodes);
    let deps = nodes.filter(|n| n.id == unit.package).flat_map(|n| &n.deps);
    let library = |package: &PackageId| {
        let mut libraries = units.iter().filter(|u| u.bin.is_none());
        libraries.find(|u| u.package == *package)
    };
    let own = library(&unit.package).filter(|_| unit.bin.is_some());
    deps.filter(|d| d.dep_kinds.iter().any(|k| k.kind == DependencyKind::Normal))
        .filter_map(|d| Some((library(&d.pkg)?.name.clone(), d.name.clone())))
        .chain(own.map(|u| (u.name.clone(), u.rustc_name.clone())))
        .collect()
}

/// The crates among `units` that the code of `k`, the translation of `own`
/// under the names of the port, names an item of: each crate that defines a
/// function, method, type, trait, impl, constant or static that an item of
/// `own` mentions in its declaration, its signature or its body, be it called,
/// a type of a parameter, a field or a value, a bound, or the impl a bound is
/// met by. An item that another crate re-exports is of the crate that defines
/// it, and what only the declarations of other crates' items mention is not
/// named by `own`. The crates of the standard library are no units.
pub(crate) fn named(k: &TranslatedCrate, own: &Unit, units: &[Unit]) -> BTreeSet<String> {
    let others: BTreeSet<&str> = (units.iter().map(|u| u.name.as_str()))
        .filter(|name| *name != own.name)
        .collect();
    let krate = |id: &ItemId| match k.item_names.get(id)?.first()? {
        PathElem::Ident(name, d) if d.index() == 0 => others.get(name.as_str()).copied(),
        _ => None,
    };
    let named = crate::prune::mentioned_by_own(k);
    named.iter().filter_map(krate).map(str::to_owned).collect()
}

/// `path`, which is relative to the workspace root for its members, is in the
/// package of `unit`.
fn holds(unit: &Unit, path: &Path) -> bool {
    unit.workspace.join(path).starts_with(&unit.sources)
}

/// The unit that `file` belongs to, as the translation of `own` tells. It
/// can't tell a file of a program from one of its package's library: the
/// library's translation can.
pub(crate) fn rename_file(file: &mut File, own: &Unit, units: &[Unit]) {
    let FileName::Local(path) = &file.name else {
        return;
    };
    let of = |u: &&Unit| u.rustc_name == file.crate_name && holds(u, path);
    let library = |u: &&Unit| of(u) && u.bin.is_none();
    let unit = Some(own)
        .filter(|u| of(u))
        .or_else(|| units.iter().find(library));
    if let Some(u) = unit {
        file.crate_name.clone_from(&u.name);
    }
}

/// Gives the crates `k`, the translation of `own`, names their names in the
/// port.
///
/// A crate that the standard library is built from can have the name of one
/// of the build, as `libc` does. Charon numbers the crates of one name as it
/// meets them, so the build's crate is `libc#1` to a translation that met
/// the other first. It gets its name in the port, and the other the number.
pub(crate) fn rename(k: &mut TranslatedCrate, own: &Unit, units: &[Unit]) -> Result<()> {
    let shared: BTreeSet<&str> = units
        .iter()
        .filter(|u| u.shares_name())
        .map(|u| u.rustc_name.as_str())
        .collect();
    let of_units: BTreeSet<&str> = units.iter().map(|u| u.rustc_name.as_str()).collect();
    let numbered: BTreeSet<&str> = (k.item_names.values())
        .filter_map(|name| match name.first() {
            Some(PathElem::Ident(n, d)) if d.index() != 0 => of_units.get(n.as_str()).copied(),
            _ => None,
        })
        .collect();
    if shared.is_empty() && numbered.is_empty() {
        return Ok(());
    }
    let krate = |name: &Name| match name.first() {
        Some(PathElem::Ident(n, d))
            if shared.contains(n.as_str()) || numbered.contains(n.as_str()) =>
        {
            Some((n.to_string(), d.index()))
        }
        _ => None,
    };
    // Charon numbers the crates of one name, the translated one first.
    let mut found: BTreeMap<(String, usize), &Unit> = BTreeMap::new();
    let own_key = (own.rustc_name.clone(), 0);
    let mut seen: BTreeMap<(String, usize), &PathElem> = BTreeMap::new();
    for (id, name) in &k.item_names {
        let Some(key) = krate(name) else {
            continue;
        };
        if let Some(elem) = name.first() {
            seen.entry(key.clone()).or_insert(elem);
        }
        if found.contains_key(&key) {
            continue;
        }
        if key == own_key {
            found.insert(key, own);
            continue;
        }
        let file = k.get_item(*id).and_then(|item| {
            let span = item.item_meta().span.data();
            k.files.get(span.file_id)
        });
        let Some(FileName::Local(path)) = file.map(|f| &f.name) else {
            continue;
        };
        let library = |u: &&Unit| u.bin.is_none() && u.rustc_name == key.0 && holds(u, path);
        if let Some(u) = units.iter().find(library) {
            found.insert(key, u);
        }
    }
    let mut names: BTreeMap<(String, usize), PathElem> = BTreeMap::new();
    // How many crates of each name are none of the build.
    let mut others: BTreeMap<&str, usize> = BTreeMap::new();
    for (key, elem) in &seen {
        let to = match found.get(key) {
            Some(u) => Name::from_path(&[&u.name]).first().cloned(),
            None if shared.contains(key.0.as_str()) => {
                bail!("cannot tell which crate `{}` is in `{}`", key.0, own.name)
            }
            None => {
                let nth = others.entry(key.0.as_str()).or_default();
                *nth += 1;
                let mut elem = (*elem).clone();
                if let PathElem::Ident(_, d) = &mut elem {
                    *d = Disambiguator::new(*nth);
                }
                Some(elem)
            }
        };
        names.extend(to.map(|to| (key.clone(), to)));
    }
    let change = |name: &mut Name| {
        let Some(to) = krate(name).and_then(|key| names.get(&key)) else {
            return;
        };
        let mut first = true;
        name.map_elems(&mut |elem| {
            if std::mem::take(&mut first) {
                elem.clone_from(to);
            }
        });
    };
    let ids: Vec<ItemId> = k.item_names.keys().copied().collect();
    for id in ids {
        change(&mut k.item_names[&id]);
        if let Some(mut item) = k.get_item_mut(id) {
            change(&mut item.item_meta().name);
        }
    }
    k.crate_name.clone_from(&own.name);
    Ok(())
}
