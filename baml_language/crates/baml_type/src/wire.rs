//! The wire's dependency table: how an artifact — a package interface blob,
//! a compilation unit — locates the packages its rows and imports name.
//!
//! Packages have no global identity: a package is named only by the edges
//! that reach it, and two consumers may reach one package under different
//! names. So an artifact names a foreign declaration's package by a SLOT in
//! its own [`Dependencies`] table: a language package by toolchain identity
//! (`Prelude`), any other by the edges that lead to its slot, with the digest
//! of its interface (`Package`).
//!
//! The edges locate; the digest checks. Every slot, the artifact's own
//! included, lists the edges it was followed out by: an edge's name in that
//! package's edge table, and the slot it leads to. The digest is never an
//! identity: two packages with one interface are two entries, told apart by
//! how they are reached.
//!
//! # Which edges a slot holds
//!
//! The edges through which a package reached the artifact, and no other. A
//! slot's list is NOT its package's dependency list. The artifact's own slot
//! holds the edges of its package that the artifact used. A dependency's slot
//! holds the edges copied from its table because it passed a declaration on:
//! its interface table, for a declaration its public rows name, or its unit's
//! table, for a body inlined from it. An edge a dependency uses only inside
//! itself is in no dependent's table, so changing it changes no dependent's
//! bytes. Where the compile treated two edges as leading to one package, both
//! are recorded, and [`bind`] refuses a set of packages in which they diverge.
//!
//! # The order of a table
//!
//! An edge list is sorted by name, and a package's edge names are unique, so
//! a list has one order. The table's order follows from the lists alone:
//! language packages first, then every other package in the order a
//! breadth-first walk from the artifact's own package meets it
//! ([`Dependencies::arrange`]). A stored table is the breadth-first numbering
//! of its own edge lists, which is the one thing a reader checks
//! ([`Dependencies::arrangement_fault`]) and proves every entry is reached.

use std::collections::VecDeque;

use baml_base::{LangPackage, Name};
use borsh::{BorshDeserialize, BorshSerialize};

/// SHA-256 over a package interface's payload: the surface a compile assumed
/// of a dependency, checked wherever the artifact is bound to a package.
pub type Digest = [u8; 32];

/// A slot in an artifact's dependency table. Slot `0` is the artifact's own
/// package; slot `k >= 1` is entry `k - 1` of [`Dependencies::entries`].
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize,
)]
pub struct DepSlot(pub u32);

impl DepSlot {
    /// The artifact's own package. As an IMPORT's slot it is used by a
    /// package's init tail, which reaches the package's declarations through
    /// it; a unit's own declarations are locals.
    pub const SELF: Self = Self(0);

    #[must_use]
    pub fn is_self(self) -> bool {
        self == Self::SELF
    }

    #[must_use]
    pub fn of_dependency_index(index: usize) -> Self {
        Self(u32::try_from(index + 1).expect("dependency tables fit u32"))
    }

    #[must_use]
    pub fn dependency_index(self) -> Option<usize> {
        self.0.checked_sub(1).map(|k| k as usize)
    }
}

/// One edge a slot's package was followed out by: edge `name` of that
/// package's edge table leads to the package of slot `to`. Ordered by name.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize)]
pub struct Edge {
    pub name: Name,
    pub to: DepSlot,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum Locator {
    /// A language package, bound by identity to the installed package of
    /// that kind. No edge leads to it and none is recorded out of it. It has
    /// no payload by design: the toolchain pairing is the build
    /// fingerprint's.
    Prelude(LangPackage),
    /// Any other package: found by an edge of another slot, then checked
    /// against `digest`, the interface payload this compile read of it
    /// (`BcuMeta::payload_digest`). The digest is Merkle over the package's
    /// own table. `edges` is sorted by name ([the module](self) says which
    /// edges it holds).
    Package { digest: Digest, edges: Vec<Edge> },
}

impl Locator {
    #[must_use]
    pub fn digest(&self) -> Option<Digest> {
        match self {
            Self::Package { digest, .. } => Some(*digest),
            Self::Prelude(_) => None,
        }
    }
}

/// An artifact's dependency table: the packages it names, by slot, and the
/// edges that lead from one slot to another. A stored table is
/// [arranged](Self::arrange); the methods that add to one keep each edge
/// list sorted and leave the order of the entries to the caller.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct Dependencies {
    pub own: Vec<Edge>,
    pub entries: Vec<Locator>,
}

impl Dependencies {
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn iter(&self) -> std::slice::Iter<'_, Locator> {
        self.entries.iter()
    }

    #[must_use]
    pub fn get(&self, slot: DepSlot) -> Option<&Locator> {
        self.entries.get(slot.dependency_index()?)
    }

    pub fn slots(&self) -> impl Iterator<Item = DepSlot> + use<> {
        (0..=self.entries.len()).map(|slot| DepSlot(u32::try_from(slot).expect("tables fit u32")))
    }

    #[must_use]
    pub fn edges_of(&self, slot: DepSlot) -> &[Edge] {
        match self.get(slot) {
            None if slot.is_self() => &self.own,
            Some(Locator::Package { edges, .. }) => edges,
            Some(Locator::Prelude(_)) | None => &[],
        }
    }

    #[must_use]
    pub fn direct_edge(&self, slot: DepSlot) -> Option<&Name> {
        self.own.iter().find(|e| e.to == slot).map(|e| &e.name)
    }

    /// The least path that leads to each entry from the artifact's own
    /// package: fewest edges first, then by the edge names along it. `None`
    /// for a language package and for an entry no edge leads to.
    #[must_use]
    pub fn paths(&self) -> Vec<Option<EdgePath>> {
        let (found_by, met) = self.walk();
        let mut paths: Vec<Option<EdgePath>> = vec![None; self.entries.len()];
        for index in met {
            let (from, name) = found_by[index].unwrap_or_else(|| unreachable!("the walk met it"));
            let mut path = match from.dependency_index() {
                None => Vec::new(),
                Some(from) => paths[from]
                    .as_ref()
                    .map_or_else(Vec::new, |path| path.0.clone()),
            };
            path.push(name.clone());
            paths[index] = Some(EdgePath(path));
        }
        paths
    }

    pub fn add_language(&mut self, language: LangPackage) -> DepSlot {
        self.entries.push(Locator::Prelude(language));
        DepSlot::of_dependency_index(self.entries.len() - 1)
    }

    pub fn add_package(&mut self, digest: Digest) -> DepSlot {
        let edges = Vec::new();
        self.entries.push(Locator::Package { digest, edges });
        DepSlot::of_dependency_index(self.entries.len() - 1)
    }

    pub fn link(&mut self, from: DepSlot, name: Name, to: DepSlot) {
        let edges = match from
            .dependency_index()
            .map(|index| self.entries.get_mut(index))
        {
            None => &mut self.own,
            Some(Some(Locator::Package { edges, .. })) => edges,
            Some(Some(Locator::Prelude(_)) | None) => {
                panic!("slot {} holds no package an edge can leave", from.0)
            }
        };
        let edge = Edge { name, to };
        if let Err(at) = edges.binary_search(&edge) {
            edges.insert(at, edge);
        }
    }

    pub fn add_via(&mut self, via: DepSlot, edge: Name, digest: Digest) -> DepSlot {
        let slot = self.add_package(digest);
        self.link(via, edge, slot);
        slot
    }

    pub fn add_direct(&mut self, edge: Name, digest: Digest) -> DepSlot {
        self.add_via(DepSlot::SELF, edge, digest)
    }

    fn is_package(&self, slot: DepSlot) -> bool {
        matches!(self.get(slot), Some(Locator::Package { .. }))
    }

    fn walk(&self) -> (Vec<Option<FoundBy<'_>>>, Vec<usize>) {
        let mut found_by = vec![None; self.entries.len()];
        let mut met = Vec::new();
        let mut queue = VecDeque::from([DepSlot::SELF]);
        while let Some(from) = queue.pop_front() {
            let mut edges: Vec<&Edge> = self.edges_of(from).iter().collect();
            edges.sort();
            for edge in edges.into_iter().filter(|edge| self.is_package(edge.to)) {
                let index = edge.to.0 as usize - 1;
                if found_by[index].is_none() {
                    found_by[index] = Some((from, &edge.name));
                    met.push(index);
                    queue.push_back(edge.to);
                }
            }
        }
        (found_by, met)
    }

    /// Put the table in the one order that depends on nothing but what its
    /// edges lead to, with every edge list sorted, and answer the new index
    /// of the entry at each old index.
    ///
    /// Language packages come first, in their own order. Every other package
    /// follows in the order a breadth-first walk from the artifact's own package meets it, which is the
    /// order of each package's [least path](Self::paths). An entry no edge
    /// leads to is malformed ([`bind`] refuses it) and stays last.
    pub fn arrange(&mut self) -> Vec<usize> {
        let (found_by, met) = self.walk();
        let language = |index: &usize| match self.entries[*index] {
            Locator::Prelude(language) => Some(language),
            Locator::Package { .. } => None,
        };
        let mut order: Vec<usize> = (0..self.entries.len())
            .filter(|index| language(index).is_some())
            .collect();
        order.sort_by_key(language);
        let unreached = (0..self.entries.len())
            .filter(|index| language(index).is_none() && found_by[*index].is_none());
        order.extend(met.iter().copied().chain(unreached));

        let mut new_index = vec![0; order.len()];
        for (new, &old) in order.iter().enumerate() {
            new_index[old] = new;
        }
        let mut old: Vec<_> = std::mem::take(&mut self.entries)
            .into_iter()
            .map(Some)
            .collect();
        self.entries = order
            .iter()
            .filter_map(|&index| old[index].take())
            .collect();
        let lists = self.entries.iter_mut().filter_map(|locator| match locator {
            Locator::Prelude(_) => None,
            Locator::Package { edges, .. } => Some(edges),
        });
        for edges in std::iter::once(&mut self.own).chain(lists) {
            for edge in edges.iter_mut() {
                // An edge out of the table stays as it is, for `bind` to refuse.
                if let Some(&new) = edge
                    .to
                    .dependency_index()
                    .and_then(|old| new_index.get(old))
                {
                    edge.to = DepSlot::of_dependency_index(new);
                }
            }
            edges.sort();
            edges.dedup();
        }
        new_index
    }

    /// Why this table is not [arranged](Self::arrange), or `None` when it is.
    ///
    /// The rule is one: the table is the breadth-first numbering of its own
    /// edge lists. Language packages come first, each once and in order.
    /// Reading the slots in order from the artifact's own, and each slot's
    /// edges in name order, the first edge to lead to a new package leads to
    /// the next slot. A table that passes has every entry reached.
    #[must_use]
    pub fn arrangement_fault(&self) -> Option<&'static str> {
        let languages: Vec<LangPackage> = self
            .entries
            .iter()
            .map_while(|locator| match locator {
                Locator::Prelude(language) => Some(*language),
                Locator::Package { .. } => None,
            })
            .collect();
        let first = languages.len() + 1;
        let mut ok = languages.is_sorted_by(|a, b| a < b);
        // The slots numbered so far are a prefix, so the walk's queue is the
        // slots in order.
        let (mut from, mut next) = (0, first);
        while ok && from < next {
            let edges = self.edges_of(DepSlot(u32::try_from(from).expect("tables fit u32")));
            ok = edges.is_sorted_by(|a, b| a.name < b.name);
            for edge in edges {
                let to = edge.to.0 as usize;
                ok &= (first..=next).contains(&to) && self.is_package(edge.to);
                next += usize::from(to == next);
            }
            from = if from == 0 { first } else { from + 1 };
        }
        (!ok || next != self.entries.len() + 1)
            .then_some("its dependencies are not the breadth-first numbering of their edges")
    }
}

type FoundBy<'a> = (DepSlot, &'a Name);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InterfaceCheck {
    Digest(Digest),
    Missing,
    /// It stores no interface by nature: how it is reached is its identity.
    Unstored,
}

pub trait PackageGraph {
    type Package: Copy + PartialEq;

    fn language(&self, language: LangPackage) -> Option<Self::Package>;

    fn edge(&self, from: Self::Package, edge: &Name) -> Option<Self::Package>;

    fn interface(&self, package: Self::Package) -> InterfaceCheck;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BindError {
    MissingLanguage {
        slot: DepSlot,
        language: LangPackage,
    },
    Malformed {
        slot: DepSlot,
    },
    UnknownEdge {
        slot: DepSlot,
        from: DepSlot,
        edge: Name,
    },
    Diverges {
        slot: DepSlot,
        from: DepSlot,
        edge: Name,
    },
    MissingInterface {
        slot: DepSlot,
    },
    DigestMismatch {
        slot: DepSlot,
        expected: Digest,
        actual: Digest,
    },
}

impl std::fmt::Display for BindError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (Self::MissingLanguage { slot, .. }
        | Self::Malformed { slot }
        | Self::UnknownEdge { slot, .. }
        | Self::Diverges { slot, .. }
        | Self::MissingInterface { slot }
        | Self::DigestMismatch { slot, .. }) = self;
        write!(f, "dependency slot {}: ", slot.0)?;
        let via = |from: &DepSlot, edge: &Name| match from.0 {
            0 => format!("edge `{edge}`"),
            from => format!("edge `{edge}` of dependency slot {from}"),
        };
        match self {
            Self::MissingLanguage { language, .. } => write!(
                f,
                "the language package `{}` is not installed",
                language.manifest_name()
            ),
            Self::Malformed { .. } => f.write_str(
                "an edge of it leads to no package of the table, or none leads to it from the \
                 package",
            ),
            Self::UnknownEdge { from, edge, .. } => {
                write!(f, "{} names no package", via(from, edge))
            }
            Self::Diverges { from, edge, .. } => write!(
                f,
                "{} reaches a different package than the slot's other edges; the compile read \
                 them as one package",
                via(from, edge)
            ),
            Self::MissingInterface { .. } => {
                f.write_str("the package found has no interface that can be read")
            }
            Self::DigestMismatch {
                expected, actual, ..
            } => write!(
                f,
                "the package found has interface digest {}, and the compile read {}",
                hex(actual),
                hex(expected)
            ),
        }
    }
}

impl std::error::Error for BindError {}

fn hex(digest: &Digest) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Bind a dependency table: the package of every slot, [`DepSlot::SELF`]
/// (`owner`) first.
///
/// Each package is found by the edge a breadth-first walk of the table first
/// reaches its slot by. Every edge of the table must then lead to the package
/// its slot was found as, and the package must pass the [`InterfaceCheck`] of
/// the digest the table records. The order of the entries does not
/// matter. This is the only way a table is bound.
pub fn bind<G: PackageGraph>(
    graph: &G,
    owner: G::Package,
    table: &Dependencies,
) -> Result<Vec<G::Package>, BindError> {
    let slot_of = DepSlot::of_dependency_index;
    let follow = |bound: &[Option<G::Package>], slot: DepSlot, from: DepSlot, edge: &Name| {
        let start = bound[from.0 as usize].ok_or(BindError::Malformed { slot: from })?;
        let edge = edge.clone();
        graph
            .edge(start, &edge)
            .ok_or(BindError::UnknownEdge { slot, from, edge })
    };
    let (found_by, met) = table.walk();
    let mut bound: Vec<Option<G::Package>> = vec![None; table.entries.len() + 1];
    bound[0] = Some(owner);
    for (index, locator) in table.entries.iter().enumerate() {
        if let Locator::Prelude(language) = *locator {
            let slot = slot_of(index);
            let missing = BindError::MissingLanguage { slot, language };
            bound[index + 1] = Some(graph.language(language).ok_or(missing)?);
        }
    }
    for index in met {
        let (from, edge) = found_by[index].unwrap_or_else(|| unreachable!("the walk met it"));
        bound[index + 1] = Some(follow(&bound, slot_of(index), from, edge)?);
    }
    for from in table.slots() {
        for Edge { name, to } in table.edges_of(from) {
            if !table.is_package(*to) {
                return Err(BindError::Malformed { slot: from });
            }
            if Some(follow(&bound, *to, from, name)?) != bound[to.0 as usize] {
                let (slot, edge) = (*to, name.clone());
                return Err(BindError::Diverges { slot, from, edge });
            }
        }
    }
    for (index, locator) in table.entries.iter().enumerate() {
        let slot = slot_of(index);
        let package = bound[index + 1].ok_or(BindError::Malformed { slot })?;
        let Some(expected) = locator.digest() else {
            continue;
        };
        match graph.interface(package) {
            InterfaceCheck::Digest(actual) if actual != expected => {
                return Err(BindError::DigestMismatch {
                    slot,
                    expected,
                    actual,
                });
            }
            InterfaceCheck::Digest(_) | InterfaceCheck::Unstored => {}
            InterfaceCheck::Missing => return Err(BindError::MissingInterface { slot }),
        }
    }
    Ok(bound.into_iter().flatten().collect())
}

/// A package located by the edges that reach it from an artifact's owning
/// package: the edge names hop by hop, empty for the owning package itself.
///
/// Unlike a [`DepSlot`], which indexes ONE artifact's table, a path means the
/// same package in every artifact of the owning package — its unit and its
/// tail — because an edge table is fixed by its
/// package's manifest. An identity component that several artifacts must
/// agree on (an impl-provided body's key), and a seed a later compile reads
/// back (a cached throw fact), is therefore spelled by path, never by slot
/// and never by a name the program happens to give the package.
#[derive(
    Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize,
)]
pub struct EdgePath(pub Vec<Name>);

impl EdgePath {
    #[must_use]
    pub fn is_own(&self) -> bool {
        self.0.is_empty()
    }
}

impl std::fmt::Display for EdgePath {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_own() {
            return f.write_str("root");
        }
        for (index, edge) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str(".")?;
            }
            f.write_str(edge.as_str())?;
        }
        Ok(())
    }
}
