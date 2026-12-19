use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    CasId,
    arena::{Arena, Meter},
    graph::{
        BigintId, Graph, ObjectId, Range, SnapshotObject, SnapshotRoot, SnapshotValue, StringId,
    },
    hash::{Absorb, BlobHasher, Digest, Hasher},
    pool::Storage,
    tags::HashDomain,
    walk::{self, Both, Length, Reference, Resolver, bigint_limb_bytes, infallible},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlobIndex(pub(crate) u32);
#[derive(Clone, Copy, Debug)]
pub(crate) struct BlobEntry {
    pub(crate) id: CasId,
    pub(crate) content: Content,
    pub(crate) members: Range<ObjectId>,
    pub(crate) children: Range<BlobIndex>,
    pub(crate) named: Range<CasId>,
    pub(crate) encoded_len: u64,
    pub(crate) logical_bytes_approx_v1: LogicalBytesApproxV1,
}
impl BlobEntry {
    pub(crate) fn capture_root(&self) -> &SnapshotRoot {
        match &self.content {
            Content::Capture(root) => root,
            Content::Definition(_) => unreachable!("a capture's root blob holds the capture"),
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub(crate) enum Content {
    Capture(SnapshotRoot),
    Definition(u32),
}
#[derive(Clone, Copy, Debug)]
pub(crate) enum LogicalBytesApproxV1 {
    Unmeasured,
    Measured(Option<u64>),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Home {
    pub(crate) blob: BlobIndex,
    pub(crate) node: u32,
}

#[derive(Default)]
pub(crate) struct Shape {
    pub(crate) blobs: Arena<BlobEntry>,
    pub(crate) members: Arena<ObjectId>,
    pub(crate) children: Arena<BlobIndex>,
    pub(crate) named: Arena<CasId>,
    pub(crate) logical_units: Arena<u32>,
    object_homes: Arena<Option<Home>>,
    string_homes: Arena<Option<BlobIndex>>,
    bigint_homes: Arena<Option<BlobIndex>>,
}
impl Shape {
    pub(crate) fn object_home(&self, id: ObjectId) -> Option<Home> {
        self.object_homes.get(id.0 as usize).copied().flatten()
    }
    pub(crate) fn string_home(&self, id: StringId) -> Option<BlobIndex> {
        self.string_homes.get(id.0 as usize).copied().flatten()
    }
    pub(crate) fn bigint_home(&self, id: BigintId) -> Option<BlobIndex> {
        self.bigint_homes.get(id.0 as usize).copied().flatten()
    }
    pub(crate) fn clear(&mut self) {
        let Self {
            blobs,
            members,
            children,
            named,
            logical_units,
            object_homes,
            string_homes,
            bigint_homes,
        } = self;
        blobs.clear();
        members.clear();
        children.clear();
        named.clear();
        logical_units.clear();
        object_homes.clear();
        string_homes.clear();
        bigint_homes.clear();
    }
    pub(crate) fn live_bytes(&self) -> usize {
        let Self {
            blobs,
            members,
            children,
            named,
            logical_units,
            object_homes,
            string_homes,
            bigint_homes,
        } = self;
        size_of_val(&**blobs)
            + size_of_val(&**members)
            + size_of_val(&**children)
            + size_of_val(&**named)
            + size_of_val(&**logical_units)
            + size_of_val(&**object_homes)
            + size_of_val(&**string_homes)
            + size_of_val(&**bigint_homes)
    }
    pub(crate) fn capacity_bytes(&self) -> usize {
        let Self {
            blobs,
            members,
            children,
            named,
            logical_units,
            object_homes,
            string_homes,
            bigint_homes,
        } = self;
        [
            blobs.capacity_bytes(),
            members.capacity_bytes(),
            children.capacity_bytes(),
            named.capacity_bytes(),
            logical_units.capacity_bytes(),
            object_homes.capacity_bytes(),
            string_homes.capacity_bytes(),
            bigint_homes.capacity_bytes(),
        ]
        .into_iter()
        .fold(0, usize::saturating_add)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShapePolicy {
    Whole,
    Split {
        unit_bytes: u64,
        leaf_bytes: u64,
    },
}

impl Default for ShapePolicy {
    fn default() -> Self {
        Self::Split {
            unit_bytes: btel_settings::snapshot::SPLIT_UNIT_BYTES,
            leaf_bytes: btel_settings::snapshot::SPLIT_LEAF_BYTES,
        }
    }
}

pub const REFERENCE_WEIGHT: u64 = 16;

pub(crate) const HEADER_BYTES: u64 = 8 + 4 + 16;

#[derive(Default)]
pub struct Shaper {
    policy: ShapePolicy,
    local: Vec<u32>,
    order: Vec<ObjectId>,
    children: Vec<BlobIndex>,
    slots: Vec<u32>,
    named: Vec<CasId>,
    named_set: FxHashSet<CasId>,
    ids: FxHashMap<CasId, BlobIndex>,
    cuts: Cuts,
    hash_input: Vec<u8>,
}

pub(crate) const UNNUMBERED: u32 = u32::MAX;
const NAMED_SEARCH: usize = 32;

impl Shaper {
    pub fn new(policy: ShapePolicy) -> Self {
        Self {
            policy,
            ..Self::default()
        }
    }

    pub fn policy(&self) -> ShapePolicy {
        self.policy
    }

    pub(crate) fn shape(&mut self, storage: &mut Storage, root: SnapshotRoot) {
        let Storage {
            graph,
            shape,
            meter,
            ..
        } = storage;
        let graph: &Graph = graph;
        debug_assert!(shape.blobs.is_empty(), "a capture is shaped once");
        self.local.clear();
        self.local.resize(graph.objects.len(), UNNUMBERED);
        self.slots.clear();
        self.ids.clear();
        self.add_definitions(graph, shape, meter);
        match self.policy {
            ShapePolicy::Whole => {}
            ShapePolicy::Split {
                unit_bytes,
                leaf_bytes,
            } => {
                if may_cut(graph, root, unit_bytes, leaf_bytes) {
                    self.cut(graph, shape, meter, root, unit_bytes, leaf_bytes);
                } else {
                    #[cfg(debug_assertions)]
                    self.check_nothing_to_cut(graph, root, unit_bytes, leaf_bytes);
                }
            }
        }
        let index = self.blob(graph, shape, meter, root, 0..0);
        debug_assert_eq!(
            index.0 as usize + 1,
            shape.blobs.len(),
            "a capture's root blob holds its children, so it equals none of them"
        );
        #[cfg(debug_assertions)]
        check_nothing_copied(graph, shape);
    }

    fn add_definitions(&mut self, graph: &Graph, shape: &mut Shape, meter: &Meter) {
        for (at, group) in graph.definitions.iter().enumerate() {
            let id = CasId::from_bytes(group.id());
            if self.ids.contains_key(&id) {
                continue;
            }
            let index = BlobIndex(u32::try_from(shape.blobs.len()).expect("bounded blob count"));
            shape.blobs.push(
                BlobEntry {
                    id,
                    content: Content::Definition(u32::try_from(at).expect("bounded definitions")),
                    members: Range::empty(),
                    children: Range::empty(),
                    named: Range::empty(),
                    encoded_len: group.bytes().len() as u64,
                    logical_bytes_approx_v1: LogicalBytesApproxV1::Measured(Some(0)),
                },
                meter,
            );
            self.ids.insert(id, index);
        }
    }

    #[cfg(debug_assertions)]
    fn check_nothing_to_cut(
        &mut self,
        graph: &Graph,
        root: SnapshotRoot,
        unit_bytes: u64,
        leaf_bytes: u64,
    ) {
        self.cuts.find(graph, root, unit_bytes, leaf_bytes);
        assert!(
            self.cuts.units.iter().all(|unit| !unit.cut)
                && !self.cuts.strings.contains(&true)
                && !self.cuts.bigints.contains(&true),
            "a capture under the unit size has nothing to cut"
        );
    }

    fn cut(
        &mut self,
        graph: &Graph,
        shape: &mut Shape,
        meter: &Meter,
        root: SnapshotRoot,
        unit_bytes: u64,
        leaf_bytes: u64,
    ) {
        self.cuts.find(graph, root, unit_bytes, leaf_bytes);
        let root_unit = match root {
            SnapshotRoot::Value(SnapshotValue::Object(id)) => {
                Some(self.cuts.nodes[id.0 as usize].unit)
            }
            SnapshotRoot::Value(
                SnapshotValue::Null
                | SnapshotValue::OmittedArg
                | SnapshotValue::Bool(_)
                | SnapshotValue::Int(_)
                | SnapshotValue::Float(_)
                | SnapshotValue::String(_)
                | SnapshotValue::Bigint(_)
                | SnapshotValue::Type(_)
                | SnapshotValue::Enum { .. }
                | SnapshotValue::Truncated(_)
                | SnapshotValue::Redacted(_),
            )
            | SnapshotRoot::FunctionArgs(_) => None,
        };
        if let Some(unit) = root_unit {
            self.cuts.units[unit as usize].cut = false;
        }
        let cut_units = self.cuts.units.iter().any(|unit| unit.cut);
        let cut_strings = self.cuts.strings.contains(&true);
        let cut_bigints = self.cuts.bigints.contains(&true);
        if !(cut_units || cut_strings || cut_bigints) {
            return;
        }
        shape.object_homes.fill_to(graph.objects.len(), None, meter);
        shape.string_homes.fill_to(graph.strings.len(), None, meter);
        shape.bigint_homes.fill_to(graph.bigints.len(), None, meter);

        for index in 0..graph.strings.len() {
            if self.cuts.strings[index] {
                let id = StringId(u32::try_from(index).expect("bounded strings"));
                let leaf = SnapshotRoot::Value(SnapshotValue::String(id));
                let home = self.blob(graph, shape, meter, leaf, 0..0);
                shape.string_homes[index] = Some(home);
            }
        }
        for index in 0..graph.bigints.len() {
            if self.cuts.bigints[index] {
                let id = BigintId(u32::try_from(index).expect("bounded bigints"));
                let leaf = SnapshotRoot::Value(SnapshotValue::Bigint(id));
                let home = self.blob(graph, shape, meter, leaf, 0..0);
                shape.bigint_homes[index] = Some(home);
            }
        }
        for unit in 0..self.cuts.units.len() {
            let Unit { members, cut, .. } = self.cuts.units[unit].clone();
            if cut {
                let start = self.cuts.start(graph, members.clone());
                let root = SnapshotRoot::Value(SnapshotValue::Object(start));
                self.blob(graph, shape, meter, root, members);
            }
        }
    }

    fn blob(
        &mut self,
        graph: &Graph,
        shape: &mut Shape,
        meter: &Meter,
        root: SnapshotRoot,
        unit: std::ops::Range<usize>,
    ) -> BlobIndex {
        let Self {
            local,
            order,
            children,
            slots,
            named,
            named_set,
            ids,
            cuts,
            hash_input,
            policy: _,
        } = self;
        slots.resize(shape.blobs.len(), UNNUMBERED);
        order.clear();
        children.clear();
        named.clear();
        named_set.clear();
        let (mut h, content_bytes) = {
            let mut numbering = Numbering {
                shape,
                local: &mut *local,
                order: &mut *order,
                children: &mut *children,
                slots: &mut *slots,
                named: &mut *named,
                named_set: &mut *named_set,
            };
            let mut visitor = Both(BlobHasher::new(hash_input), Length::default());
            infallible(walk::root(&mut visitor, &mut numbering, graph, root));
            let mut next = 0;
            while let Some(&id) = numbering.order.get(next) {
                let object = &graph.objects[id.0 as usize];
                infallible(walk::object(&mut visitor, &mut numbering, graph, object));
                next += 1;
            }
            let Both(h, Length(content_bytes)) = visitor;
            (h, content_bytes)
        };
        h.size(children.len() + named.len());
        for child in children.iter() {
            h.absorb(shape.blobs[child.0 as usize].id.as_bytes());
        }
        for group in named.iter() {
            h.absorb(group.as_bytes());
        }
        h.size(order.len());
        let id = CasId::from_bytes(h.finish().0);
        let encoded_len = HEADER_BYTES
            .saturating_add(4)
            .saturating_add(((children.len() + named.len()) as u64).saturating_mul(16))
            .saturating_add(4)
            .saturating_add(content_bytes);

        let index = match ids.get(&id) {
            Some(index) => *index,
            None => {
                let index =
                    BlobIndex(u32::try_from(shape.blobs.len()).expect("bounded blob count"));
                let members = Range::new(shape.members.len(), order.len());
                shape.members.extend_from_slice(order, meter);
                let child_range = Range::new(shape.children.len(), children.len());
                shape.children.extend_from_slice(children, meter);
                let named_range = Range::new(shape.named.len(), named.len());
                shape.named.extend_from_slice(named, meter);
                shape.blobs.push(
                    BlobEntry {
                        id,
                        content: Content::Capture(root),
                        members,
                        children: child_range,
                        named: named_range,
                        encoded_len,
                        logical_bytes_approx_v1: LogicalBytesApproxV1::Unmeasured,
                    },
                    meter,
                );
                ids.insert(id, index);
                index
            }
        };
        for member in &cuts.members[unit] {
            let node = local[member.0 as usize];
            debug_assert_ne!(node, UNNUMBERED, "a cycle's root reaches every member");
            shape.object_homes[member.0 as usize] = Some(Home { blob: index, node });
        }
        for member in order.iter() {
            local[member.0 as usize] = UNNUMBERED;
        }
        for child in children.iter() {
            slots[child.0 as usize] = UNNUMBERED;
        }
        index
    }
}

fn may_cut(graph: &Graph, root: SnapshotRoot, unit_bytes: u64, leaf_bytes: u64) -> bool {
    let large = |bytes: usize| bytes as u64 >= leaf_bytes;
    if graph.strings.iter().any(|text| large(text.byte_len()))
        || graph
            .bigints
            .iter()
            .any(|bigint| large(bigint_limb_bytes(&bigint.value)))
    {
        return true;
    }
    let mut length = Length(HEADER_BYTES + 4 + 4);
    infallible(walk::root(&mut length, &mut Unresolved, graph, root));
    for object in graph.objects.iter() {
        if length.0 >= unit_bytes {
            break;
        }
        if let SnapshotObject::Uint8Array { data, .. } = object
            && large(data.len())
        {
            return true;
        }
        infallible(walk::object(&mut length, &mut Unresolved, graph, object));
    }
    length.0 >= unit_bytes
}

#[cfg(debug_assertions)]
fn check_nothing_copied(graph: &Graph, shape: &Shape) {
    let mut held = vec![false; graph.objects.len()];
    for member in shape.members.iter() {
        let object = &graph.objects[member.0 as usize];
        if !matches!(object, SnapshotObject::Declaration { .. }) {
            assert!(
                !std::mem::replace(&mut held[member.0 as usize], true),
                "an object is stored in one blob of its capture"
            );
        }
    }
}

struct Numbering<'a> {
    shape: &'a Shape,
    local: &'a mut [u32],
    order: &'a mut Vec<ObjectId>,
    children: &'a mut Vec<BlobIndex>,
    slots: &'a mut [u32],
    named: &'a mut Vec<CasId>,
    named_set: &'a mut FxHashSet<CasId>,
}
impl Numbering<'_> {
    fn slot(&mut self, blob: BlobIndex) -> u32 {
        let slot = &mut self.slots[blob.0 as usize];
        if *slot == UNNUMBERED {
            *slot = u32::try_from(self.children.len()).expect("bounded blob count");
            self.children.push(blob);
        }
        *slot
    }
}
impl Resolver for Numbering<'_> {
    fn member(&mut self, id: ObjectId) -> u32 {
        let number = &mut self.local[id.0 as usize];
        if *number == UNNUMBERED {
            *number = u32::try_from(self.order.len()).expect("bounded objects");
            self.order.push(id);
        }
        *number
    }
    fn object(&mut self, id: ObjectId) -> Reference {
        let number = self.local[id.0 as usize];
        if number != UNNUMBERED {
            return Reference::Local(number);
        }
        match self.shape.object_home(id) {
            Some(Home { blob, node: 0 }) => Reference::Child(self.slot(blob)),
            Some(Home { blob, node }) => Reference::ChildNode {
                slot: self.slot(blob),
                node,
            },
            None => Reference::Local(self.member(id)),
        }
    }
    fn string(&mut self, id: StringId) -> Option<u32> {
        self.shape.string_home(id).map(|blob| self.slot(blob))
    }
    fn bigint(&mut self, id: BigintId) -> Option<u32> {
        self.shape.bigint_home(id).map(|blob| self.slot(blob))
    }
    const DEFINITIONS: bool = true;
    fn definition(&mut self, group: CasId) {
        let new = if self.named.len() < NAMED_SEARCH {
            !self.named.contains(&group)
        } else {
            if self.named_set.is_empty() {
                self.named_set.extend(self.named.iter().copied());
            }
            self.named_set.insert(group)
        };
        if new {
            self.named.push(group);
        }
    }
}

struct Unresolved;
impl Resolver for Unresolved {
    fn member(&mut self, _: ObjectId) -> u32 {
        0
    }
    fn object(&mut self, _: ObjectId) -> Reference {
        Reference::Local(0)
    }
    fn string(&mut self, _: StringId) -> Option<u32> {
        None
    }
    fn bigint(&mut self, _: BigintId) -> Option<u32> {
        None
    }
}

#[derive(Clone, Debug)]
struct Unit {
    members: std::ops::Range<usize>,
    weight: u64,
    cut: bool,
    inner: Bounds,
}

const UNVISITED: u32 = u32::MAX;
const NO_UNIT: u32 = u32::MAX;
const NO_PARENT: u32 = u32::MAX;
const OUTSIDE: u32 = u32::MAX;

#[derive(Clone, Copy, Debug)]
struct Bounds {
    first_referrer: u32,
    last_referrer: u32,
    first_target: u32,
}
impl Bounds {
    const NONE: Self = Self {
        first_referrer: u32::MAX,
        last_referrer: 0,
        first_target: u32::MAX,
    };

    fn join(&mut self, other: Self) {
        self.first_referrer = self.first_referrer.min(other.first_referrer);
        self.last_referrer = self.last_referrer.max(other.last_referrer);
        self.first_target = self.first_target.min(other.first_target);
    }

    fn within(self, first: u32, last: u32) -> bool {
        self.first_referrer >= first && self.last_referrer <= last && self.first_target >= first
    }
}

#[derive(Clone, Copy)]
struct Node {
    index: u32,
    lowlink: u32,
    unit: u32,
    last: u32,
    parent: u32,
    first_referrer: u32,
    last_referrer: u32,
    first_edge: u32,
    edge_count: u32,
    size: u64,
}
const FRESH: Node = Node {
    index: UNVISITED,
    lowlink: 0,
    unit: NO_UNIT,
    last: 0,
    parent: NO_PARENT,
    first_referrer: u32::MAX,
    last_referrer: 0,
    first_edge: 0,
    edge_count: 0,
    size: 0,
};

#[derive(Default)]
struct Cuts {
    nodes: Vec<Node>,
    edges: Vec<ObjectId>,
    stack: Vec<ObjectId>,
    path: Vec<(ObjectId, u32)>,
    units: Vec<Unit>,
    members: Vec<ObjectId>,
    strings: Vec<bool>,
    bigints: Vec<bool>,
}

pub(crate) fn logical_units(graph: &Graph, root: SnapshotRoot) -> Vec<u32> {
    if graph.objects.is_empty() {
        return Vec::new();
    }
    let mut cuts = Cuts::default();
    cuts.find(graph, root, u64::MAX, u64::MAX);
    cuts.nodes.iter().map(|node| node.unit).collect()
}

impl Cuts {
    fn find(&mut self, s: &Graph, root: SnapshotRoot, unit_bytes: u64, leaf_bytes: u64) {
        self.nodes.clear();
        self.nodes.resize(s.objects.len(), FRESH);
        self.edges.clear();
        self.stack.clear();
        self.path.clear();
        self.units.clear();
        self.members.clear();
        self.strings.clear();
        self.strings.resize(s.strings.len(), false);
        self.bigints.clear();
        self.bigints.resize(s.bigints.len(), false);

        if let SnapshotRoot::Value(SnapshotValue::Object(id)) = root {
            self.edges.push(id);
        }
        let mut edges = Edges {
            s,
            leaf_bytes,
            found: &mut self.edges,
            strings: &mut self.strings,
            bigints: &mut self.bigints,
        };
        infallible(walk::root(&mut Length::default(), &mut edges, s, root));
        let roots = self.edges.len();
        let mut visited = 0;
        for at in 0..roots {
            let start = self.edges[at];
            let node = &mut self.nodes[start.0 as usize];
            if node.index == UNVISITED {
                self.search(s, start, &mut visited, leaf_bytes);
            } else {
                node.last_referrer = OUTSIDE;
            }
        }
        self.decide(s, unit_bytes, leaf_bytes);
    }

    fn enter(
        &mut self,
        s: &Graph,
        id: ObjectId,
        from: Option<ObjectId>,
        visited: &mut u32,
        leaf_bytes: u64,
    ) {
        let at = id.0 as usize;
        let start = self.edges.len();
        let mut length = Length::default();
        let mut edges = Edges {
            s,
            leaf_bytes,
            found: &mut self.edges,
            strings: &mut self.strings,
            bigints: &mut self.bigints,
        };
        infallible(walk::object(&mut length, &mut edges, s, &s.objects[at]));
        let (parent, first_referrer, last_referrer) = match from {
            Some(parent) => {
                let referrer = self.nodes[parent.0 as usize].index;
                (parent.0, referrer, referrer)
            }
            None => (NO_PARENT, u32::MAX, OUTSIDE),
        };
        self.nodes[at] = Node {
            index: *visited,
            lowlink: *visited,
            unit: NO_UNIT,
            last: *visited,
            parent,
            first_referrer,
            last_referrer,
            first_edge: u32::try_from(start).expect("bounded references"),
            edge_count: u32::try_from(self.edges.len() - start).expect("bounded references"),
            size: length.0,
        };
        *visited += 1;
        self.stack.push(id);
        self.path.push((id, 0));
    }

    fn search(&mut self, s: &Graph, start: ObjectId, visited: &mut u32, leaf_bytes: u64) {
        self.enter(s, start, None, visited, leaf_bytes);
        while let Some(top) = self.path.last_mut() {
            let (id, next) = *top;
            let at = id.0 as usize;
            let Node {
                index,
                first_edge,
                edge_count,
                ..
            } = self.nodes[at];
            if next < edge_count {
                top.1 = next + 1;
                let target = self.edges[(first_edge + next) as usize];
                let to = &mut self.nodes[target.0 as usize];
                if to.index == UNVISITED {
                    self.enter(s, target, Some(id), visited, leaf_bytes);
                    continue;
                }
                to.first_referrer = to.first_referrer.min(index);
                to.last_referrer = to.last_referrer.max(index);
                if to.unit == NO_UNIT {
                    let reached = to.index;
                    let node = &mut self.nodes[at];
                    node.lowlink = node.lowlink.min(reached);
                }
                continue;
            }
            self.path.pop();
            self.nodes[at].last = *visited - 1;
            if self.nodes[at].lowlink == index {
                self.complete(id);
            }
            if let Some((parent, _)) = self.path.last() {
                let lowlink = self.nodes[at].lowlink;
                let node = &mut self.nodes[parent.0 as usize];
                node.lowlink = node.lowlink.min(lowlink);
            }
        }
    }

    fn complete(&mut self, first: ObjectId) {
        let unit = u32::try_from(self.units.len()).expect("bounded objects");
        let start = self.members.len();
        loop {
            let member = self
                .stack
                .pop()
                .unwrap_or_else(|| unreachable!("a unit's first object is on the stack"));
            self.nodes[member.0 as usize].unit = unit;
            self.members.push(member);
            if member == first {
                break;
            }
        }
        self.units.push(Unit {
            members: start..self.members.len(),
            weight: 0,
            cut: false,
            inner: Bounds::NONE,
        });
    }

    fn decide(&mut self, s: &Graph, unit_bytes: u64, leaf_bytes: u64) {
        for unit in 0..self.units.len() {
            let Unit {
                members,
                mut weight,
                inner,
                cut: _,
            } = self.units[unit].clone();
            let first = self.members[members.end - 1];
            let Node {
                index,
                last,
                parent,
                ..
            } = self.nodes[first.0 as usize];
            let mut region = inner;
            let mut own = Bounds::NONE;
            for member in &self.members[members] {
                let node = self.nodes[member.0 as usize];
                weight = weight.saturating_add(node.size);
                own.first_referrer = own.first_referrer.min(node.first_referrer);
                own.last_referrer = own.last_referrer.max(node.last_referrer);
                let edges = node.first_edge as usize..(node.first_edge + node.edge_count) as usize;
                for target in &self.edges[edges] {
                    let to = self.nodes[target.0 as usize];
                    if to.unit as usize == unit {
                        continue;
                    }
                    if self.units[to.unit as usize].cut {
                        weight = weight.saturating_add(REFERENCE_WEIGHT);
                    } else {
                        region.first_target = region.first_target.min(to.index);
                    }
                }
            }
            let closed = region.within(index, last);
            let cut = closed
                && match &s.objects[first.0 as usize] {
                    SnapshotObject::Declaration { .. }
                    | SnapshotObject::Uint8ArrayTruncated { .. } => false,
                    SnapshotObject::Uint8Array { data } => data.len() as u64 >= leaf_bytes,
                    SnapshotObject::List { .. }
                    | SnapshotObject::Tuple { .. }
                    | SnapshotObject::Map { .. }
                    | SnapshotObject::Instance { .. }
                    | SnapshotObject::Cell(_)
                    | SnapshotObject::NonSnapshotableValue {}
                    | SnapshotObject::Descriptive { .. }
                    | SnapshotObject::Media { .. }
                    | SnapshotObject::Truncated(_) => weight >= unit_bytes,
                };
            self.units[unit].weight = weight;
            self.units[unit].cut = cut;
            if !cut && parent != NO_PARENT {
                let holder = self.nodes[parent as usize].unit as usize;
                debug_assert!(holder > unit, "a unit completes before what discovered it");
                region.join(own);
                let holder = &mut self.units[holder];
                holder.weight = holder.weight.saturating_add(weight);
                holder.inner.join(region);
            }
        }
    }

    fn start(&self, s: &Graph, members: std::ops::Range<usize>) -> ObjectId {
        if let [only] = &self.members[members.clone()] {
            return *only;
        }
        let mut best: Option<(Digest, u32, ObjectId)> = None;
        for member in &self.members[members] {
            let mut h = Hasher::new(HashDomain::CycleRoot);
            let object = &s.objects[member.0 as usize];
            infallible(walk::object(&mut h, &mut Unresolved, s, object));
            let digest = h.finish();
            let candidate = (digest, self.nodes[member.0 as usize].index, *member);
            if best.is_none_or(|(least, visited, _)| (digest.0, candidate.1) < (least.0, visited)) {
                best = Some(candidate);
            }
        }
        best.unwrap_or_else(|| unreachable!("a unit has a member"))
            .2
    }
}

struct Edges<'a> {
    s: &'a Graph,
    leaf_bytes: u64,
    found: &'a mut Vec<ObjectId>,
    strings: &'a mut [bool],
    bigints: &'a mut [bool],
}
impl Resolver for Edges<'_> {
    fn member(&mut self, _: ObjectId) -> u32 {
        0
    }
    fn object(&mut self, id: ObjectId) -> Reference {
        self.found.push(id);
        Reference::Local(0)
    }
    fn string(&mut self, id: StringId) -> Option<u32> {
        let cut = self.s.strings[id.0 as usize].byte_len() as u64 >= self.leaf_bytes;
        self.strings[id.0 as usize] |= cut;
        cut.then_some(0)
    }
    fn bigint(&mut self, id: BigintId) -> Option<u32> {
        let limbs = bigint_limb_bytes(&self.s.bigints[id.0 as usize].value);
        let cut = limbs as u64 >= self.leaf_bytes;
        self.bigints[id.0 as usize] |= cut;
        cut.then_some(0)
    }
}

#[cfg(test)]
mod tests;
