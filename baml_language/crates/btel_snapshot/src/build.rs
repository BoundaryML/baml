use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
};

use baml_type::{DeclarationName, typetag::TypeTag};
use bex_str::BexStr;
use btel_settings::snapshot::CARRIED_GROUPS;
use btel_types::{Definition, DefinitionBlob};
use num_bigint::BigInt;
use rustc_hash::FxHashSet;

use crate::{
    Shaper, Snapshot, SnapshotPool, TypeIdentity,
    arena::{Arena, Meter},
    definition::DefinitionRef,
    graph::{
        Bigint, Declared, FieldEntry, FunctionArgs, Graph, LabelId, Limit, MapEntry, NameId,
        ObjectId, OwnedType, Range, SnapshotObject, SnapshotRoot, SnapshotValue, StringId, Type,
        TypeId, Uint8ArrayData,
    },
    hash,
    pool::{Lease, Limits, Storage},
    tags,
    walk::bigint_limb_bytes,
};

const ARENA_ITEMS: usize = u32::MAX as usize - 1;

pub struct Builder(Lease);

pub struct Leaves<'b> {
    objects: &'b mut Arena<SnapshotObject>,
    strings: &'b mut Arena<BexStr>,
    labels: &'b mut Arena<BexStr>,
    bigints: &'b mut Arena<Bigint>,
    types: &'b mut Arena<Type>,
    definitions: &'b mut Arena<Arc<DefinitionBlob>>,
    meter: &'b Meter,
    limits: Limits,
}

pub struct Carried {
    stream: u64,
    losses: u64,
    groups: FxHashSet<[u8; 16]>,
}

static STREAMS: AtomicU64 = AtomicU64::new(1);
static LOSSES: AtomicU64 = AtomicU64::new(0);

pub fn forget_carried() {
    LOSSES.fetch_add(1, Ordering::Relaxed);
}

impl Default for Carried {
    fn default() -> Self {
        Self {
            stream: STREAMS.fetch_add(1, Ordering::Relaxed),
            losses: LOSSES.load(Ordering::Relaxed),
            groups: FxHashSet::default(),
        }
    }
}
impl Carried {
    #[inline]
    pub fn begin(&mut self) {
        if LOSSES.load(Ordering::Relaxed) != self.losses {
            self.restart();
        }
    }
    #[cold]
    #[inline(never)]
    fn restart(&mut self) {
        self.stream = STREAMS.fetch_add(1, Ordering::Relaxed);
        self.losses = LOSSES.load(Ordering::Relaxed);
        self.groups.clear();
    }
    #[inline]
    fn carries(&mut self, group: &DefinitionBlob) -> bool {
        group.carried_by(self.stream) || self.carries_slow(group)
    }
    #[inline(never)]
    fn carries_slow(&mut self, group: &DefinitionBlob) -> bool {
        if self.groups.contains(&group.id()) {
            return true;
        }
        if self.groups.len() >= CARRIED_GROUPS {
            self.groups.clear();
        }
        self.groups.insert(group.id());
        group.mark_carried(self.stream);
        false
    }
}

#[derive(Debug)]
pub struct Reserved(ObjectId);
impl Reserved {
    pub fn id(&self) -> ObjectId {
        self.0
    }
}

impl Leaves<'_> {
    pub fn limits(&self) -> Limits {
        self.limits
    }
    pub fn label(&mut self, text: &BexStr) -> Option<LabelId> {
        if !self.limits.holds_leaf(text.byte_len()) || self.labels.len() >= ARENA_ITEMS {
            return None;
        }
        let id = LabelId(u32::try_from(self.labels.len()).expect("bounded labels"));
        self.labels.push(text.clone(), self.meter);
        Some(id)
    }
    pub fn string(&mut self, text: &BexStr) -> Option<StringId> {
        if !self.limits.holds_leaf(text.byte_len()) || self.strings.len() >= ARENA_ITEMS {
            return None;
        }
        if matches!(text, BexStr::Slice { .. }) {
            text.content_hash();
        }
        let id = StringId(u32::try_from(self.strings.len()).expect("bounded strings"));
        self.strings.push(text.clone(), self.meter);
        Some(id)
    }
    pub fn string_value(&mut self, text: &BexStr) -> SnapshotValue {
        self.string(text).map_or(
            SnapshotValue::Truncated(Limit::Bytes),
            SnapshotValue::String,
        )
    }
    pub fn bigint(&mut self, value: &Arc<BigInt>) -> SnapshotValue {
        if !self.limits.holds_leaf(bigint_limb_bytes(value)) || self.bigints.len() >= ARENA_ITEMS {
            return SnapshotValue::Truncated(Limit::Bytes);
        }
        let id = crate::BigintId(u32::try_from(self.bigints.len()).expect("bounded bigints"));
        self.bigints.push(
            Bigint {
                digest: hash::bigint(value),
                value: Arc::clone(value),
            },
            self.meter,
        );
        SnapshotValue::Bigint(id)
    }
    pub fn ty(&mut self, ty: OwnedType) -> TypeId {
        let defined = names_definition(&ty);
        self.described(ty, defined)
    }
    pub fn described(&mut self, ty: OwnedType, defined: bool) -> TypeId {
        debug_assert_eq!(
            defined,
            names_definition(&ty),
            "the caller knows whether a head is defined"
        );
        let id = TypeId(u32::try_from(self.types.len()).expect("type arena exhausted"));
        self.types.push(
            Type {
                leaf: hash::ty(&ty),
                ty,
                defined,
            },
            self.meter,
        );
        id
    }
    #[inline]
    pub fn define(&mut self, definition: &Definition, carried: &mut Carried) -> DefinitionRef {
        if !carried.carries(&definition.group) {
            carry(self.definitions, carried, self.meter, &definition.group);
        }
        crate::describe::definition_ref(definition)
    }
    pub fn reserve(&mut self) -> Option<Reserved> {
        self.object(SnapshotObject::Truncated(Limit::Objects))
            .map(Reserved)
    }
    #[expect(
        clippy::needless_pass_by_value,
        reason = "taking the identity by value is what makes filling it twice a compile error"
    )]
    pub fn fill(&mut self, slot: Reserved, object: SnapshotObject) {
        self.objects[slot.0.0 as usize] = object;
    }
    pub fn object(&mut self, object: SnapshotObject) -> Option<ObjectId> {
        if self.objects.len() >= self.limits.max_objects.unwrap_or(ARENA_ITEMS) {
            return None;
        }
        let id = ObjectId(u32::try_from(self.objects.len()).expect("bounded objects"));
        self.objects.push(object, self.meter);
        Some(id)
    }
}

fn names_definition(ty: &OwnedType) -> bool {
    let mut defined = false;
    ty.visit_heads(&mut |head| defined |= matches!(head, TypeIdentity::Defined(_)));
    defined
}

#[cold]
fn carry(
    definitions: &mut Arena<Arc<DefinitionBlob>>,
    carried: &mut Carried,
    meter: &Meter,
    group: &Arc<DefinitionBlob>,
) {
    let mut path = vec![(Arc::clone(group), 0)];
    while let Some((top, next)) = path.last_mut() {
        if let Some(child) = top.children().get(*next) {
            *next += 1;
            if !carried.carries(child) {
                let child = Arc::clone(child);
                path.push((child, 0));
            }
            continue;
        }
        let (done, _) = path
            .pop()
            .unwrap_or_else(|| unreachable!("a group on the path"));
        definitions.push(done, meter);
    }
}

struct Parts<'b> {
    leaves: Leaves<'b>,
    values: &'b mut Arena<SnapshotValue>,
    entries: &'b mut Arena<MapEntry>,
    fields: &'b mut Arena<FieldEntry>,
    meter: &'b Meter,
}

impl Builder {
    pub(crate) fn new(lease: Lease) -> Self {
        Self(lease)
    }
    pub fn limits(&self) -> Limits {
        self.0.limits
    }
    fn parts(&mut self) -> Parts<'_> {
        let Storage {
            graph,
            meter,
            limits,
            ..
        } = &mut *self.0;
        let Graph {
            objects,
            values,
            entries,
            fields,
            bytes: _,
            strings,
            labels,
            bigints,
            types,
            names: _,
            definitions,
        } = graph;
        Parts {
            leaves: Leaves {
                objects,
                strings,
                labels,
                bigints,
                types,
                definitions,
                meter,
                limits: *limits,
            },
            values,
            entries,
            fields,
            meter,
        }
    }
    pub fn leaves(&mut self) -> Leaves<'_> {
        self.parts().leaves
    }
    pub fn fill(&mut self, slot: Reserved, object: SnapshotObject) {
        self.leaves().fill(slot, object);
    }
    fn values<T>(
        &mut self,
        source: impl ExactSizeIterator<Item = T>,
        mut convert: impl FnMut(&mut Leaves<'_>, T) -> SnapshotValue,
    ) -> Range<SnapshotValue> {
        let Parts {
            mut leaves,
            values,
            entries: _,
            fields: _,
            meter,
        } = self.parts();
        let start = values.len();
        let room = leaves.limits.max_values.unwrap_or(ARENA_ITEMS);
        let count = source.len().min(room.saturating_sub(start));
        values.reserve(count, meter);
        for item in source.take(count) {
            let value = convert(&mut leaves, item);
            values.push(value, meter);
        }
        Range::new(start, values.len() - start)
    }
    fn fields<T>(
        &mut self,
        source: impl ExactSizeIterator<Item = T>,
        mut convert: impl FnMut(&mut Leaves<'_>, T) -> (BexStr, SnapshotValue),
    ) -> Range<FieldEntry> {
        let Parts {
            mut leaves,
            values: _,
            entries: _,
            fields: entries,
            meter,
        } = self.parts();
        let start = entries.len();
        let room = leaves.limits.max_values.unwrap_or(ARENA_ITEMS);
        let count = source.len().min(room.saturating_sub(start));
        entries.reserve(count, meter);
        for item in source.take(count) {
            let (key, value) = convert(&mut leaves, item);
            if leaves.limits.holds_leaf(key.byte_len()) {
                entries.push(FieldEntry { key, value }, meter);
            }
        }
        Range::new(start, entries.len() - start)
    }
    fn entries<T>(
        &mut self,
        source: impl ExactSizeIterator<Item = T>,
        mut convert: impl FnMut(&mut Leaves<'_>, T) -> (SnapshotValue, SnapshotValue),
    ) -> Range<MapEntry> {
        let Parts {
            mut leaves,
            entries,
            meter,
            ..
        } = self.parts();
        let start = entries.len();
        let room = leaves
            .limits
            .max_values
            .map_or(ARENA_ITEMS, |values| values / 2);
        let count = source.len().min(room.saturating_sub(start));
        entries.reserve(count, meter);
        for item in source.take(count) {
            let (key, value) = convert(&mut leaves, item);
            entries.push(MapEntry { key, value }, meter);
        }
        Range::new(start, entries.len() - start)
    }
    pub fn list<T>(
        &mut self,
        element_type: TypeId,
        source: impl ExactSizeIterator<Item = T>,
        convert: impl FnMut(&mut Leaves<'_>, T) -> SnapshotValue,
    ) -> SnapshotObject {
        let original_len = source.len();
        SnapshotObject::List {
            element_type,
            items: self.values(source, convert),
            original_len,
        }
    }
    pub fn tuple<T>(
        &mut self,
        element_types: impl IntoIterator<Item = OwnedType>,
        source: impl ExactSizeIterator<Item = T>,
        convert: impl FnMut(&mut Leaves<'_>, T) -> SnapshotValue,
    ) -> SnapshotObject {
        let element_types = element_types.into_iter().map(|ty| {
            let defined = names_definition(&ty);
            (ty, defined)
        });
        self.described_tuple(element_types, source, convert)
    }
    pub fn described_tuple<T>(
        &mut self,
        element_types: impl IntoIterator<Item = (OwnedType, bool)>,
        source: impl ExactSizeIterator<Item = T>,
        convert: impl FnMut(&mut Leaves<'_>, T) -> SnapshotValue,
    ) -> SnapshotObject {
        let mut leaves = self.leaves();
        let start = leaves.types.len();
        for (ty, defined) in element_types {
            leaves.described(ty, defined);
        }
        let element_types = Range::new(start, leaves.types.len() - start);
        let original_len = source.len();
        debug_assert_eq!(
            element_types.len(),
            original_len,
            "one carried type per tuple slot"
        );
        SnapshotObject::Tuple {
            element_types,
            items: self.values(source, convert),
            original_len,
        }
    }
    pub fn map<T>(
        &mut self,
        key_type: TypeId,
        value_type: TypeId,
        source: impl ExactSizeIterator<Item = T>,
        convert: impl FnMut(&mut Leaves<'_>, T) -> (SnapshotValue, SnapshotValue),
    ) -> SnapshotObject {
        let original_len = source.len();
        SnapshotObject::Map {
            key_type,
            value_type,
            entries: self.entries(source, convert),
            original_len,
        }
    }
    pub fn instance<T>(
        &mut self,
        declaration: ObjectId,
        type_arguments: impl IntoIterator<Item = OwnedType>,
        source: impl ExactSizeIterator<Item = T>,
        convert: impl FnMut(&mut Leaves<'_>, T) -> (BexStr, SnapshotValue),
    ) -> SnapshotObject {
        let type_arguments = type_arguments.into_iter().map(|ty| {
            let defined = names_definition(&ty);
            (ty, defined)
        });
        self.described_instance(declaration, type_arguments, source, convert)
    }
    pub fn described_instance<T>(
        &mut self,
        declaration: ObjectId,
        type_arguments: impl IntoIterator<Item = (OwnedType, bool)>,
        source: impl ExactSizeIterator<Item = T>,
        convert: impl FnMut(&mut Leaves<'_>, T) -> (BexStr, SnapshotValue),
    ) -> SnapshotObject {
        let mut leaves = self.leaves();
        let start = leaves.types.len();
        for (ty, defined) in type_arguments {
            leaves.described(ty, defined);
        }
        let type_arguments = Range::new(start, leaves.types.len() - start);
        let original_len = source.len();
        SnapshotObject::Instance {
            type_arguments,
            declaration,
            fields: self.fields(source, convert),
            original_len,
        }
    }
    pub fn bytes(&mut self, bytes: &[u8]) -> SnapshotObject {
        let Storage {
            graph,
            meter,
            limits,
            ..
        } = &mut *self.0;
        if !limits.holds_leaf(bytes.len())
            || bytes.len() > ARENA_ITEMS.saturating_sub(graph.bytes.len())
        {
            return SnapshotObject::Uint8ArrayTruncated {
                original_len: bytes.len(),
            };
        }
        let start = graph.bytes.len();
        graph.bytes.reserve(bytes.len(), meter);
        let mut digest = hash::Hasher::new(tags::HashDomain::Uint8Array);
        for chunk in bytes.chunks(btel_settings::snapshot::COPY_HASH_BATCH_BYTES) {
            digest.absorb(chunk);
            graph.bytes.extend_from_slice(chunk, meter);
        }
        SnapshotObject::Uint8Array {
            data: Uint8ArrayData {
                range: Range::new(start, bytes.len()),
                digest: digest.finish(),
            },
        }
    }
    #[inline]
    pub fn define(&mut self, definition: &Definition, carried: &mut Carried) -> DefinitionRef {
        if !carried.carries(&definition.group) {
            let Storage { graph, meter, .. } = &mut *self.0;
            carry(&mut graph.definitions, carried, meter, &definition.group);
        }
        crate::describe::definition_ref(definition)
    }
    pub fn declaration(
        &mut self,
        name: &DeclarationName,
        tag: TypeTag,
        is_enum: bool,
        definition: Option<DefinitionRef>,
    ) -> SnapshotObject {
        let Storage { graph, meter, .. } = &mut *self.0;
        let id = NameId(u32::try_from(graph.names.len()).expect("a name per object"));
        graph.names.push(
            Declared {
                name: name.clone(),
                definition,
            },
            meter,
        );
        SnapshotObject::Declaration {
            name: id,
            tag,
            is_enum,
        }
    }
    pub fn arguments<T>(
        &mut self,
        source: impl ExactSizeIterator<Item = T>,
        convert: impl FnMut(&mut Leaves<'_>, T) -> SnapshotValue,
    ) -> SnapshotRoot {
        SnapshotRoot::FunctionArgs(FunctionArgs {
            parameter_count: source.len(),
            slots: self.values(source, convert),
        })
    }
    pub fn finish(mut self, root: impl Into<SnapshotRoot>, shaper: &mut Shaper) -> Snapshot {
        shaper.shape(&mut self.0, root.into());
        self.0.recharge();
        Snapshot::new(self.0)
    }
}

pub fn string_map(
    pool: &SnapshotPool,
    entries: &[(String, String)],
    max_bytes: usize,
) -> Option<Snapshot> {
    let mut b = pool.try_acquire()?;
    let mut shaper = Shaper::default();
    let mut room = max_bytes;
    let fit = entries
        .iter()
        .take_while(|(key, value)| {
            room.checked_sub(key.len().saturating_add(value.len()))
                .map(|left| room = left)
                .is_some()
        })
        .count();
    let key_type = b.leaves().ty(OwnedType::string());
    let value_type = b.leaves().ty(OwnedType::string());
    let mut map = b.map(
        key_type,
        value_type,
        entries[..fit].iter(),
        |leaves, (key, value)| {
            (
                leaves.string_value(&BexStr::from(key.as_str())),
                leaves.string_value(&BexStr::from(value.as_str())),
            )
        },
    );
    if let SnapshotObject::Map { original_len, .. } = &mut map {
        *original_len = entries.len();
    }
    let root = b.leaves().object(map).map_or(
        SnapshotValue::Truncated(Limit::Objects),
        SnapshotValue::Object,
    );
    Some(b.finish(root, &mut shaper))
}
