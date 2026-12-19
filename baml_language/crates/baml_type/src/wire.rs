use std::collections::VecDeque;

use baml_base::{LangPackage, Name};
use borsh::{BorshDeserialize, BorshSerialize};

pub type Digest = [u8; 32];

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize,
)]
pub struct DepSlot(pub u32);

impl DepSlot {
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

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize)]
pub struct Edge {
    pub name: Name,
    pub to: DepSlot,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum Locator {
    Prelude(LangPackage),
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
    Malformed { slot: DepSlot },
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
    MissingInterface { slot: DepSlot },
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

#[derive(
    Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize,
)]
pub struct EdgePath(pub Vec<Name>);

impl EdgePath {
    #[must_use]
    pub const fn own() -> Self {
        Self(Vec::new())
    }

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
