//! Choosing versions: one for every requirement of a project, and of every version chosen.
//!
//! The rules are Cargo's.
//!
//! - **The newest version that will do is chosen.** A version already in the project's lockfile
//!   is preferred to a newer one, so that adding a dependency moves nothing else.
//! - **One version of a package per compatible range.** Versions that semver calls compatible,
//!   such as `2.1.0` and `2.4.3`, are one range: everything that asks for the package within it
//!   gets the same version. `1.x` and `2.x` are two ranges, and a program can hold one of each.
//!   Below `1.0.0` a range is one minor version, and below `0.1.0` one patch.
//! - **A yanked version is not chosen**, unless the lockfile already holds it. A removed
//!   version is never chosen, and neither is one that says it needs another BAML.
//!
//! What is chosen comes back as a [`Lockfile`], which holds nothing that the project does not
//! reach.
//!
//! The search goes requirement by requirement and tries each candidate in order of preference,
//! going back when the dependencies of one cannot be met. It finds a choice whenever there is
//! one. On a graph made to be hard it can take long, as any such search can; what packages ask
//! of each other in practice does not get there.
//!
//! A package history lists each version's dependencies, so choosing reads histories only and
//! downloads no source.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::Arc,
};

use barn_core::{
    PackageKey, PackageVersion,
    history::{PackageHistory, PublishedVersion, Standing},
};
use uuid::Uuid;

use crate::{
    PackageId, Wanted,
    lock::{Locked, Lockfile},
};

/// Where the histories of packages come from.
pub trait Histories {
    type Error;

    /// The verified history of `package`, or None if the registry has no such package that the
    /// caller may read. It is asked once for each package.
    fn history(&mut self, package: &PackageKey)
    -> Result<Option<Arc<PackageHistory>>, Self::Error>;
}

/// One dependency of one of the project's own packages.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Root {
    /// The dependent, in words for a message: `` `http` in `app/baml.toml` ``.
    pub dependent: String,
    pub wanted: Wanted,
}

/// What to choose versions for.
pub struct Request<'a> {
    pub roots: &'a [Root],
    /// The versions to keep where they still do.
    pub held: &'a Lockfile,
    /// The version of BAML that will compile what is chosen.
    pub baml: &'a PackageVersion,
}

/// Why no versions were chosen.
#[derive(Debug, thiserror::Error)]
pub enum ResolveError<E> {
    #[error(transparent)]
    Histories(E),
    #[error(transparent)]
    Conflict(Box<Conflict>),
}

/// A requirement that nothing meets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    /// Who asks.
    pub dependent: String,
    pub wanted: Wanted,
    pub because: Because,
}

/// Why nothing meets a requirement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Because {
    /// The registry has no such package, or none the caller may read.
    NoPackage,
    /// The dependent was published when another package had the name.
    Replaced,
    /// Every version the requirement accepts was set aside. Newest first.
    NoVersion(Vec<(PackageVersion, Unusable)>),
}

/// Why a version that a requirement accepts was not chosen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unusable {
    Yanked,
    Removed,
    /// It needs a BAML this one is not.
    Baml(String),
    /// The lockfile holds it, and the registry now has another package or other source for it.
    Changed,
    /// Another version of its compatible range is chosen, which `dependent` asks for.
    Chosen {
        version: PackageVersion,
        dependent: String,
    },
    /// With it chosen, a requirement still to be met cannot be: one of its own, or one that
    /// clashes with what it brings.
    Then(Box<Conflict>),
}

impl Conflict {
    /// The requirement to tell a person about. Where every version of this one was set aside
    /// only for what follows from choosing it, that is the requirement the most preferred of
    /// them led to: the one that clashes, and not each choice on the way there.
    fn cause(&self) -> &Self {
        match &self.because {
            Because::NoVersion(set_aside) => match set_aside.as_slice() {
                [(_, Unusable::Then(first)), rest @ ..]
                    if rest.iter().all(|(_, why)| matches!(why, Unusable::Then(_))) =>
                {
                    first.cause()
                }
                _ => self,
            },
            Because::NoPackage | Because::Replaced => self,
        }
    }
}

impl fmt::Display for Conflict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            dependent,
            wanted,
            because,
        } = self.cause();
        let package = &wanted.package;
        match because {
            Because::NoPackage => write!(
                f,
                "{dependent} is `{wanted}`, and the registry has no package `{package}` that you \
                 can read"
            ),
            Because::Replaced => write!(
                f,
                "{dependent} is `{wanted}`, and `{package}` is no longer the package it was \
                 published against"
            ),
            Because::NoVersion(set_aside) if set_aside.is_empty() => write!(
                f,
                "{dependent} is `{wanted}`, and `{package}` has no version that `{}` accepts",
                wanted.req
            ),
            Because::NoVersion(set_aside) => {
                write!(
                    f,
                    "{dependent} is `{wanted}`, and none of its versions can be used:"
                )?;
                for (version, unusable) in set_aside {
                    write!(f, "\n  {version} ")?;
                    match unusable {
                        Unusable::Yanked => f.write_str("is yanked")?,
                        Unusable::Removed => f.write_str("was removed")?,
                        Unusable::Baml(baml) => write!(f, "needs BAML `{baml}`")?,
                        Unusable::Changed => f.write_str(
                            "is not what the lockfile holds: the registry now has another \
                             package or other source for it",
                        )?,
                        Unusable::Chosen { version, dependent } => write!(
                            f,
                            "is not compatible with {version}, which {dependent} needs, and one \
                             program holds one of the two"
                        )?,
                        Unusable::Then(conflict) => {
                            let nested = conflict.to_string().replace('\n', "\n  ");
                            write!(f, "leaves this unmet: {nested}")?;
                        }
                    }
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for Conflict {}

/// The versions semver calls compatible with one another: what `^` of any of them accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Range {
    Major(u64),
    Minor(u64),
    Patch(u64),
}

impl Range {
    fn of(version: &PackageVersion) -> Self {
        match (version.major(), version.minor()) {
            (0, 0) => Self::Patch(version.patch()),
            (0, minor) => Self::Minor(minor),
            (major, _) => Self::Major(major),
        }
    }
}

/// A requirement still to be met, and who has it.
#[derive(Clone)]
struct Edge {
    dependent: String,
    wanted: Wanted,
    /// The package that had the name when the dependent was published. A requirement of the
    /// project's own is of whichever has it now.
    uuid: Option<Uuid>,
}

/// The version chosen in a range, and the first to ask for it.
type Chosen = BTreeMap<(PackageKey, Range), (PackageVersion, String)>;

struct Search<'a, H: Histories> {
    histories: &'a mut H,
    read: BTreeMap<PackageKey, Option<Arc<PackageHistory>>>,
    held: &'a Lockfile,
    baml: &'a PackageVersion,
}

enum Stop<E> {
    Histories(E),
    Conflict(Box<Conflict>),
}

impl<H: Histories> Search<'_, H> {
    fn history(&mut self, package: &PackageKey) -> Result<Option<Arc<PackageHistory>>, H::Error> {
        if let Some(read) = self.read.get(package) {
            return Ok(read.clone());
        }
        let history = self.histories.history(package)?;
        self.read.insert(package.clone(), history.clone());
        Ok(history)
    }

    /// Why `version` cannot be chosen whatever else is, if it cannot.
    fn unusable(&self, id: &PackageId, uuid: Uuid, version: &PublishedVersion) -> Option<Unusable> {
        let held = self.held.get(id);
        match version.standing() {
            Standing::Removed(_) => return Some(Unusable::Removed),
            Standing::Yanked(_) if held.is_none() => return Some(Unusable::Yanked),
            Standing::Yanked(_) | Standing::Available => {}
        }
        if held.is_some_and(|held| held.uuid != uuid || held.source != version.published().source) {
            return Some(Unusable::Changed);
        }
        let baml = version.published().baml.as_ref()?;
        (!baml.matches(self.baml)).then(|| Unusable::Baml(baml.to_string()))
    }

    /// Meets every requirement of `pending`, last first, on top of what is `chosen`.
    fn meet(&mut self, mut pending: Vec<Edge>, chosen: Chosen) -> Result<Chosen, Stop<H::Error>> {
        let Some(edge) = pending.pop() else {
            return Ok(chosen);
        };
        let conflict = |because| {
            Stop::Conflict(Box::new(Conflict {
                dependent: edge.dependent.clone(),
                wanted: edge.wanted.clone(),
                because,
            }))
        };
        let package = &edge.wanted.package;
        let Some(history) = self.history(package).map_err(Stop::Histories)? else {
            return Err(conflict(Because::NoPackage));
        };
        let state = history.state();
        let uuid = state.identity().uuid;
        if edge
            .uuid
            .is_some_and(|published_against| published_against != uuid)
        {
            return Err(conflict(Because::Replaced));
        }
        let mut accepted: Vec<&PublishedVersion> = (state.versions())
            .filter(|version| edge.wanted.req.matches(&version.published().version))
            .collect();
        // What is chosen already first, then what the lockfile holds, then the newest. The sort
        // keeps the order of versions among equals.
        accepted.reverse();
        accepted.sort_by_key(|version| {
            let version = &version.published().version;
            let id = PackageId {
                package: package.clone(),
                version: version.clone(),
            };
            let is_chosen = (chosen.get(&(package.clone(), Range::of(version))))
                .is_some_and(|(chosen, _)| chosen == version);
            (!is_chosen, self.held.get(&id).is_none())
        });
        let mut set_aside = Vec::new();
        for version in accepted {
            let published = version.published();
            let id = PackageId {
                package: package.clone(),
                version: published.version.clone(),
            };
            if let Some(unusable) = self.unusable(&id, uuid, version) {
                set_aside.push((id.version, unusable));
                continue;
            }
            let range = (package.clone(), Range::of(&id.version));
            let (pending, chosen) = match chosen.get(&range) {
                Some((other, _)) if *other == id.version => (pending.clone(), chosen.clone()),
                Some((other, dependent)) => {
                    let (version, dependent) = (other.clone(), dependent.clone());
                    set_aside.push((id.version, Unusable::Chosen { version, dependent }));
                    continue;
                }
                None => {
                    let mut chosen = chosen.clone();
                    chosen.insert(range, (id.version.clone(), edge.dependent.clone()));
                    let mut pending = pending.clone();
                    // Reversed, so that they are met in the order written.
                    pending.extend(published.deps.as_slice().iter().rev().map(|dep| Edge {
                        dependent: format!("`{}` of `{id}`", dep.edge),
                        wanted: Wanted {
                            package: dep.key(),
                            req: dep.req.clone(),
                        },
                        uuid: Some(dep.uuid),
                    }));
                    (pending, chosen)
                }
            };
            match self.meet(pending, chosen) {
                Ok(chosen) => return Ok(chosen),
                Err(Stop::Histories(error)) => return Err(Stop::Histories(error)),
                Err(Stop::Conflict(conflict)) => {
                    set_aside.push((id.version, Unusable::Then(conflict)));
                }
            }
        }
        Err(conflict(Because::NoVersion(set_aside)))
    }
}

/// Chooses a version for every requirement of `request`.
pub fn resolve<H: Histories>(
    request: &Request<'_>,
    histories: &mut H,
) -> Result<Lockfile, ResolveError<H::Error>> {
    let mut search = Search {
        histories,
        read: BTreeMap::new(),
        held: request.held,
        baml: request.baml,
    };
    let pending = (request.roots.iter().rev())
        .map(|root| Edge {
            dependent: root.dependent.clone(),
            wanted: root.wanted.clone(),
            uuid: None,
        })
        .collect();
    let chosen = search
        .meet(pending, Chosen::new())
        .map_err(|stop| match stop {
            Stop::Histories(error) => ResolveError::Histories(error),
            Stop::Conflict(conflict) => ResolveError::Conflict(conflict),
        })?;
    let ids: BTreeSet<PackageId> = (chosen.into_iter())
        .map(|((package, _), (version, _))| PackageId { package, version })
        .collect();
    let mut packages = BTreeMap::new();
    for id in &ids {
        let history = search.read[&id.package]
            .as_ref()
            .expect("its version was chosen");
        let state = history.state();
        let published = (state.version(&id.version).expect("it was chosen")).published();
        let mut dependencies = BTreeSet::new();
        for dep in published.deps.as_slice() {
            let wanted = Wanted {
                package: dep.key(),
                req: dep.req.clone(),
            };
            // The newest chosen version that will do, which is what a lockfile's reader gives
            // it. The search met the requirement, so there is one.
            let given = (ids.iter().filter(|chosen| chosen.satisfies(&wanted)))
                .max_by(|one, other| one.version.cmp(&other.version))
                .expect("every requirement of a chosen version was met");
            dependencies.insert(given.clone());
        }
        let locked = Locked {
            uuid: state.identity().uuid,
            source: published.source,
            dependencies,
        };
        packages.insert(id.clone(), locked);
    }
    let lock = Lockfile::new(packages).expect("each dependency is one of the chosen");
    Ok(lock.reached_from(request.roots.iter().map(|root| &root.wanted)))
}

#[cfg(test)]
mod tests {
    use barn_core::Blob;

    use super::*;
    use crate::{
        id,
        testing::{Registry, uuid_of},
    };

    trait Choose {
        fn choose_holding(&mut self, roots: &[&str], held: &Lockfile) -> Result<Lockfile, String>;

        fn choose(&mut self, roots: &[&str]) -> Result<Lockfile, String> {
            self.choose_holding(roots, &Lockfile::default())
        }
    }

    impl Choose for Registry {
        fn choose_holding(&mut self, roots: &[&str], held: &Lockfile) -> Result<Lockfile, String> {
            let roots: Vec<Root> = (roots.iter())
                .map(|root| {
                    let (package, req) = root.split_once(' ').unwrap();
                    Root {
                        dependent: format!(
                            "`{}` in `baml.toml`",
                            package.split_once('/').unwrap().1
                        ),
                        wanted: Wanted::parse(package, req).unwrap(),
                    }
                })
                .collect();
            let request = Request {
                roots: &roots,
                held,
                baml: &"0.30.0".parse().unwrap(),
            };
            resolve(&request, self).map_err(|error| match error {
                ResolveError::Conflict(conflict) => conflict.to_string(),
                ResolveError::Histories(never) => match never {},
            })
        }
    }

    fn ids(lock: &Lockfile) -> Vec<String> {
        lock.packages().map(|(id, _)| id.to_string()).collect()
    }

    #[test]
    fn the_newest_version_that_will_do_is_chosen_with_what_it_needs() {
        let mut registry = Registry::default();
        registry
            .publish("acme/json 1.3.0", &[])
            .publish("acme/json 1.4.0", &[])
            .publish("acme/json 2.0.0", &[])
            .publish("acme/http 2.1.0", &["acme/json ^1.2"])
            .publish("acme/http 2.2.0", &["acme/json ^1.3"])
            .publish("acme/http 3.0.0-rc.1", &[]);
        let lock = registry.choose(&["acme/http ^2.1"]).unwrap();
        assert_eq!(ids(&lock), ["acme/http 2.2.0", "acme/json 1.4.0"]);
        let http = lock.get(&id("acme/http 2.2.0")).unwrap();
        assert_eq!(http.dependencies, BTreeSet::from([id("acme/json 1.4.0")]));
        assert_eq!(
            http.source,
            Blob::of(&registry.source(&id("acme/http 2.2.0")).pack())
        );
        assert_eq!(http.uuid, uuid_of(&id("acme/http 2.2.0").package));
        // Each history is asked for once.
        assert_eq!(registry.asked, ["acme/http", "acme/json"]);
        // Nothing to choose is an empty lockfile.
        assert!(registry.choose(&[]).unwrap().is_empty());
    }

    #[test]
    fn one_version_serves_a_compatible_range_and_two_ranges_live_together() {
        let mut registry = Registry::default();
        registry
            .publish("acme/json 1.3.0", &[])
            .publish("acme/json 1.4.0", &[])
            .publish("acme/json 2.0.0", &[])
            .publish("acme/old 1.0.0", &["acme/json >=1.0, <1.4"])
            .publish("acme/new 1.0.0", &["acme/json ^2"]);
        // `old` cannot have 1.4.0, so the project's own `^1` gets 1.3.0 as well.
        let lock = registry
            .choose(&["acme/json ^1", "acme/old ^1", "acme/new ^1"])
            .unwrap();
        assert_eq!(
            ids(&lock),
            [
                "acme/json 1.3.0",
                "acme/json 2.0.0",
                "acme/new 1.0.0",
                "acme/old 1.0.0"
            ]
        );
        // Below 1.0.0 a minor version is a range of its own.
        registry
            .publish("acme/zero 0.2.0", &[])
            .publish("acme/zero 0.3.1", &[]);
        let lock = registry
            .choose(&["acme/zero ^0.2", "acme/zero >=0.3"])
            .unwrap();
        assert_eq!(ids(&lock), ["acme/zero 0.2.0", "acme/zero 0.3.1"]);
    }

    #[test]
    fn a_requirement_across_ranges_takes_what_is_chosen_and_leaves_nothing_unused() {
        let mut registry = Registry::default();
        registry
            .publish("acme/json 1.4.0", &[])
            .publish("acme/json 2.0.0", &["acme/missing ^1"])
            .publish("acme/json 2.1.0", &[])
            .publish("acme/pins 1.0.0", &["acme/json =2.1.0"]);
        let lock = registry
            .choose(&["acme/json >=1, <3", "acme/pins ^1"])
            .unwrap();
        assert_eq!(ids(&lock), ["acme/json 2.1.0", "acme/pins 1.0.0"]);
    }

    #[test]
    fn what_the_lockfile_holds_is_kept_where_it_still_does() {
        let mut registry = Registry::default();
        registry
            .publish("acme/json 1.3.0", &[])
            .publish("acme/http 2.1.0", &["acme/json ^1"]);
        let held = registry.choose(&["acme/http ^2"]).unwrap();
        registry
            .publish("acme/json 1.4.0", &[])
            .publish("acme/http 2.2.0", &["acme/json ^1"])
            .publish("acme/yaml 1.0.0", &["acme/json ^1"]);
        // Adding a dependency moves nothing.
        let lock = registry
            .choose_holding(&["acme/http ^2", "acme/yaml ^1"], &held)
            .unwrap();
        assert_eq!(
            ids(&lock),
            ["acme/http 2.1.0", "acme/json 1.3.0", "acme/yaml 1.0.0"]
        );
        // A requirement the held version no longer meets moves that package alone.
        let lock = registry.choose_holding(&["acme/http ^2.2"], &held).unwrap();
        assert_eq!(ids(&lock), ["acme/http 2.2.0", "acme/json 1.3.0"]);
        // Holding nothing is an update.
        let lock = registry.choose(&["acme/http ^2"]).unwrap();
        assert_eq!(ids(&lock), ["acme/http 2.2.0", "acme/json 1.4.0"]);
    }

    #[test]
    fn a_yanked_version_is_kept_but_not_chosen_and_a_removed_one_is_neither() {
        let mut registry = Registry::default();
        registry
            .publish("acme/json 1.3.0", &[])
            .publish("acme/json 1.4.0", &[]);
        let held = registry.choose(&["acme/json ^1"]).unwrap();
        registry.yank("acme/json 1.4.0");
        assert_eq!(
            ids(&registry.choose(&["acme/json ^1"]).unwrap()),
            ["acme/json 1.3.0"]
        );
        let kept = registry.choose_holding(&["acme/json ^1"], &held).unwrap();
        assert_eq!(ids(&kept), ["acme/json 1.4.0"]);
        registry.remove("acme/json 1.4.0");
        let moved = registry.choose_holding(&["acme/json ^1"], &held).unwrap();
        assert_eq!(ids(&moved), ["acme/json 1.3.0"]);
        registry.publish_for("acme/json 1.5.0", &[], Some(">=0.31"));
        assert_eq!(
            ids(&registry.choose(&["acme/json ^1"]).unwrap()),
            ["acme/json 1.3.0"]
        );
        assert_eq!(
            registry.choose(&["acme/json ^1.4"]).unwrap_err(),
            "`json` in `baml.toml` is `acme/json ^1.4`, and none of its versions can be used:\n  \
             1.5.0 needs BAML `>=0.31`\n  1.4.0 was removed"
        );
    }

    #[test]
    fn what_cannot_be_met_says_who_asked_and_why() {
        let mut registry = Registry::default();
        registry
            .publish("acme/json 1.4.0", &[])
            .publish("acme/json 1.5.0", &[])
            .publish("acme/http 2.0.0", &["acme/json =1.4.0"])
            .publish("acme/yaml 1.0.0", &["acme/json =1.5.0"])
            .publish("acme/lost 1.0.0", &["acme/gone ^1"]);
        assert_eq!(
            registry.choose(&["acme/none ^1"]).unwrap_err(),
            "`none` in `baml.toml` is `acme/none ^1`, and the registry has no package \
             `acme/none` that you can read"
        );
        assert_eq!(
            registry.choose(&["acme/json ^3"]).unwrap_err(),
            "`json` in `baml.toml` is `acme/json ^3`, and `acme/json` has no version that `^3` \
             accepts"
        );
        assert_eq!(
            registry
                .choose(&["acme/http ^2", "acme/yaml ^1"])
                .unwrap_err(),
            "`json` of `acme/yaml 1.0.0` is `acme/json =1.5.0`, and none of its versions can be \
             used:\n  1.5.0 is not compatible with 1.4.0, which `json` of `acme/http 2.0.0` \
             needs, and one program holds one of the two"
        );
        assert!(registry.choose(&["acme/lost ^1"]).unwrap_err().contains(
            "`gone` of `acme/lost 1.0.0` is `acme/gone ^1`, and the registry has no package"
        ));
        // What is wrong with some versions is said beside what choosing another leads to.
        registry
            .publish("acme/http 2.1.0", &[])
            .yank("acme/http 2.1.0");
        assert_eq!(
            registry
                .choose(&["acme/http ^2", "acme/yaml ^1"])
                .unwrap_err(),
            "`http` in `baml.toml` is `acme/http ^2`, and none of its versions can be used:\n  \
             2.1.0 is yanked\n  2.0.0 leaves this unmet: `json` of `acme/yaml 1.0.0` is \
             `acme/json =1.5.0`, and none of its versions can be used:\n    1.5.0 is not \
             compatible with 1.4.0, which `json` of `acme/http 2.0.0` needs, and one program \
             holds one of the two"
        );
    }

    #[test]
    fn a_dependency_is_of_the_package_its_dependent_was_published_against() {
        let mut registry = Registry::default();
        registry
            .publish("acme/json 1.0.0", &[])
            .publish("acme/http 1.0.0", &[])
            .publish("acme/http 1.1.0", &["acme/json ^1"])
            .replace("acme/json")
            .publish("acme/json 1.0.0", &[]);
        // The newest `http` needs the `json` that is gone, so the one before it is chosen.
        let lock = registry.choose(&["acme/http ^1"]).unwrap();
        assert_eq!(ids(&lock), ["acme/http 1.0.0"]);
        assert_eq!(
            registry.choose(&["acme/http ^1.1"]).unwrap_err(),
            "`json` of `acme/http 1.1.0` is `acme/json ^1`, and `acme/json` is no longer the \
             package it was published against"
        );
    }

    #[test]
    fn a_held_version_the_registry_changed_is_not_chosen() {
        let mut registry = Registry::default();
        registry
            .publish("acme/json 1.0.0", &[])
            .publish("acme/http 1.0.0", &[]);
        let held = registry.choose(&["acme/json ^1"]).unwrap();
        // Another package takes the name, with the same version.
        registry
            .replace("acme/json")
            .publish("acme/json 1.0.0", &[]);
        let error = registry
            .choose_holding(&["acme/json ^1", "acme/http ^1"], &held)
            .unwrap_err();
        assert_eq!(
            error,
            "`json` in `baml.toml` is `acme/json ^1`, and none of its versions can be used:\n  \
             1.0.0 is not what the lockfile holds: the registry now has another package or \
             other source for it"
        );
        // With nothing held, the name is whichever package has it now.
        let lock = registry.choose(&["acme/json ^1"]).unwrap();
        assert_ne!(
            lock.get(&id("acme/json 1.0.0")).unwrap().uuid,
            held.get(&id("acme/json 1.0.0")).unwrap().uuid
        );
    }
}
