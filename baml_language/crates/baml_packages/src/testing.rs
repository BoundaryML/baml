//! A registry in memory, for tests of what reads one.

use std::{collections::BTreeMap, convert::Infallible, sync::Arc};

use barn_core::{
    Actor, Blob, FormatVersion, PackageKey, PackageVersion, Sha256Digest, SourceTree,
    history::{
        Change, Dependency, PackageCreated, PackageHistory, VersionPublished, VersionRemoved,
        YankChanged,
    },
};
use uuid::Uuid;

use crate::{PackageId, resolve::Histories};

/// Packages and what was published of them.
#[derive(Default)]
pub struct Registry {
    packages: BTreeMap<PackageKey, Arc<PackageHistory>>,
    sources: BTreeMap<PackageId, SourceTree>,
    /// How many packages have had each name before the one that has it now.
    replaced: BTreeMap<PackageKey, u32>,
    /// Every package whose history was asked for, in order.
    pub asked: Vec<String>,
}

impl Histories for Registry {
    type Error = Infallible;

    fn history(&mut self, package: &PackageKey) -> Result<Option<Arc<PackageHistory>>, Infallible> {
        self.asked.push(package.to_string());
        Ok(self.packages.get(package).cloned())
    }
}

/// The UUID of the first package a registry holds as `package`.
pub fn uuid_of(package: &PackageKey) -> Uuid {
    uuid_after(package, 0)
}

/// The UUID of the package that has the name `package` after `replaced` others had it.
fn uuid_after(package: &PackageKey, replaced: u32) -> Uuid {
    let digest = Sha256Digest::of(format!("{package}#{replaced}").as_bytes()).to_string();
    Uuid::parse_str(&digest[..32]).expect("32 hexadecimal digits are a UUID")
}

const AT: u64 = 1_800_000_000_000;

impl Registry {
    /// The UUID of the package that has the name `package` now.
    fn uuid(&self, package: &PackageKey) -> Uuid {
        uuid_after(package, self.replaced.get(package).copied().unwrap_or(0))
    }

    /// Takes `package` away, so that the next one published under its name is another package.
    pub fn replace(&mut self, package: &str) -> &mut Self {
        let package = crate::package_key(package).expect("a package");
        self.packages.remove(&package);
        self.sources.retain(|id, _| id.package != package);
        *self.replaced.entry(package).or_default() += 1;
        self
    }

    /// Publishes `id`, spelled `org/name 1.2.3`, with `deps`, each spelled `org/name req` and
    /// named as its package is. `baml` is the BAML it says it needs.
    pub fn publish_for(&mut self, id: &str, deps: &[&str], baml: Option<&str>) -> &mut Self {
        let id: PackageId = id.parse().expect("a package and a version");
        let wanted: Vec<(PackageKey, &str)> = (deps.iter())
            .map(|dep| {
                let (package, req) = dep.split_once(' ').expect("a package and a requirement");
                (crate::package_key(package).expect("a package"), req)
            })
            .collect();
        let mut lines = vec![
            "[package]".to_owned(),
            format!("organization = \"{}\"", id.package.org),
            format!("name = \"{}\"", id.package.name),
            format!("version = \"{}\"", id.version),
            "publish = true".to_owned(),
        ];
        lines.extend(baml.map(|baml| format!("baml = \"{baml}\"")));
        lines.push("\n[dependencies]".to_owned());
        lines.extend(wanted.iter().map(|(package, req)| {
            let name = &package.name;
            format!("{name} = {{ package = \"{package}\", version = \"{req}\" }}")
        }));
        let manifest = lines.join("\n") + "\n";
        let file =
            |path: &str, text: String| (path.parse().expect("a source path"), text.into_bytes());
        let source = SourceTree::from_files(vec![
            file("baml.toml", manifest),
            file("baml_src/main.baml", format!("// {id}\n")),
        ])
        .expect("a source");
        let deps: Vec<Dependency> = (wanted.into_iter())
            .map(|(key, req)| Dependency {
                edge: key.name.as_str().parse().expect("an edge name"),
                uuid: self.uuid(&key),
                org: key.org,
                name: key.name,
                req: req.parse().expect("a requirement"),
            })
            .collect();
        let published = VersionPublished {
            version: id.version.clone(),
            source: Blob::of(&source.pack()),
            baml: baml.map(|baml| baml.parse().expect("a requirement")),
            deps: deps.try_into().expect("no edge twice"),
            native: false,
            details: None,
            at: AT.try_into().expect("a time"),
            by: Actor::Operator,
        };
        let history = match self.packages.get(&id.package) {
            Some(history) => (history.append(Change::Published(published))).expect("a new version"),
            None => PackageHistory::create(
                PackageCreated {
                    format: FormatVersion,
                    uuid: self.uuid(&id.package),
                    org: id.package.org.clone(),
                    name: id.package.name.clone(),
                    at: AT.try_into().expect("a time"),
                    by: Actor::Operator,
                },
                published,
            ),
        };
        self.packages.insert(id.package.clone(), Arc::new(history));
        self.sources.insert(id, source);
        self
    }

    pub fn publish(&mut self, id: &str, deps: &[&str]) -> &mut Self {
        self.publish_for(id, deps, None)
    }

    fn change(&mut self, id: &str, change: impl FnOnce(PackageVersion) -> Change) -> &mut Self {
        let id: PackageId = id.parse().expect("a package and a version");
        let history = (self.packages[&id.package].append(change(id.version))).expect("a change");
        self.packages.insert(id.package, Arc::new(history));
        self
    }

    pub fn yank(&mut self, id: &str) -> &mut Self {
        self.change(id, |version| {
            Change::Yank(YankChanged {
                version,
                yanked: true,
                details: None,
                at: (AT + 1).try_into().expect("a time"),
                by: Actor::Operator,
            })
        })
    }

    pub fn remove(&mut self, id: &str) -> &mut Self {
        self.change(id, |version| {
            Change::Removed(VersionRemoved {
                version,
                details: None,
                at: (AT + 2).try_into().expect("a time"),
                by: Actor::Operator,
            })
        })
    }

    /// The source published as `id`.
    pub fn source(&self, id: &PackageId) -> &SourceTree {
        &self.sources[id]
    }
}
