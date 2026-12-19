use std::{
    collections::HashMap,
    num::NonZeroU64,
    sync::{
        Arc, LazyLock, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};

use bex_project::{BexExternalAdt, BexExternalValue, ConcreteMediaKind, Handle};

use crate::baml_bridge::cffi::BamlHandleType;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TableKey(NonZeroU64);

impl TableKey {
    pub const fn new(key: u64) -> Option<Self> {
        match NonZeroU64::new(key) {
            Some(key) => Some(Self(key)),
            None => None,
        }
    }

    pub const fn get(self) -> u64 {
        self.0.get()
    }
}

impl std::fmt::Display for TableKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

#[derive(Clone)]
pub struct InvocationStateHandle {
    pub owner: Arc<dyn bex_project::Bex>,
    pub state: bex_project::InheritedInvocationState,
}

impl std::fmt::Debug for InvocationStateHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InvocationStateHandle")
            .finish_non_exhaustive()
    }
}

impl bex_project::BexRustData for InvocationStateHandle {
    fn measure(&self, _: &mut bex_project::Meter) {
    }
}

#[derive(Clone)]
pub struct TraceReservationHandle {
    pub owner: Arc<dyn bex_project::Bex>,
    pub reservation: Arc<bex_project::ReservedSpanData>,
}

impl std::fmt::Debug for TraceReservationHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TraceReservationHandle")
            .field("reservation", &self.reservation)
            .finish_non_exhaustive()
    }
}

impl bex_project::BexRustData for TraceReservationHandle {
    fn measure(&self, meter: &mut bex_project::Meter) {
        meter.shared(&self.reservation, |meter| self.reservation.measure(meter));
    }
}

#[derive(Clone, Debug)]
pub enum CffiHandleTableEntry {
    BexHeapHandle(Handle),
    Adt(TableAdt),
    InvocationState(InvocationStateHandle),
    TraceReservation(TraceReservationHandle),
    HostValuePin(Arc<bex_project::HostValueArc>),
}

pub struct CffiHandleTableOptions<'a> {
    pub(crate) table: &'a CffiHandleTable,
    pub(crate) serialize_media: bool,
    pub(crate) serialize_prompt_ast: bool,
}

impl CffiHandleTableOptions<'_> {
    pub fn for_wire() -> Self {
        Self {
            table: &HANDLE_TABLE,
            serialize_media: true,
            serialize_prompt_ast: true,
        }
    }

    pub fn for_in_process() -> Self {
        Self {
            table: &HANDLE_TABLE,
            serialize_media: false,
            serialize_prompt_ast: false,
        }
    }
}

#[derive(Clone, Debug)]
pub enum TableAdt {
    PromptAst(Arc<bex_project::PromptAst>),
    Media(Arc<bex_project::MediaValue>),
    CancelToken(bex_project::CancelTokenCapability),
    TaggedHeapHandle {
        kind: bex_project::TaggedHeapHandleKind,
        ty: bex_project::AnnotationTy,
        heap_handle: Handle,
    },
}

impl TryFrom<BexExternalAdt> for TableAdt {
    type Error = &'static str;

    fn try_from(adt: BexExternalAdt) -> Result<Self, Self::Error> {
        match adt {
            BexExternalAdt::PromptAst(prompt) => Ok(Self::PromptAst(prompt)),
            BexExternalAdt::Media(media) => Ok(Self::Media(media)),
            BexExternalAdt::CancelToken(token) => Ok(Self::CancelToken(token)),
            BexExternalAdt::TaggedHeapHandle {
                kind,
                ty,
                heap_handle,
            } => Ok(Self::TaggedHeapHandle {
                kind,
                ty,
                heap_handle,
            }),
            BexExternalAdt::Type(_) | BexExternalAdt::WireType(_) => {
                Err("a type crosses as itself, never as a handle")
            }
        }
    }
}

impl From<TableAdt> for BexExternalAdt {
    fn from(adt: TableAdt) -> Self {
        match adt {
            TableAdt::PromptAst(prompt) => Self::PromptAst(prompt),
            TableAdt::Media(media) => Self::Media(media),
            TableAdt::CancelToken(token) => Self::CancelToken(token),
            TableAdt::TaggedHeapHandle {
                kind,
                ty,
                heap_handle,
            } => Self::TaggedHeapHandle {
                kind,
                ty,
                heap_handle,
            },
        }
    }
}

impl CffiHandleTableEntry {
    fn identity(&self) -> Option<&Handle> {
        match self {
            Self::BexHeapHandle(handle) => Some(handle),
            Self::Adt(TableAdt::TaggedHeapHandle {
                kind, heap_handle, ..
            }) => match kind {
                bex_project::TaggedHeapHandleKind::Stream
                | bex_project::TaggedHeapHandleKind::FunctionSpec
                | bex_project::TaggedHeapHandleKind::RuntimeValue
                | bex_project::TaggedHeapHandleKind::TraceControl(_) => Some(heap_handle),
                bex_project::TaggedHeapHandleKind::Callable => None,
            },
            Self::Adt(TableAdt::PromptAst(_) | TableAdt::Media(_) | TableAdt::CancelToken(_))
            | Self::InvocationState(_)
            | Self::TraceReservation(_)
            | Self::HostValuePin(_) => None,
        }
    }

    pub fn handle_type(&self) -> BamlHandleType {
        match self {
            Self::BexHeapHandle(_) => BamlHandleType::UntaggedBexHeap,
            Self::InvocationState(_) => BamlHandleType::InvocationState,
            Self::TraceReservation(_) => BamlHandleType::TraceReservation,
            Self::HostValuePin(_) => BamlHandleType::HostValuePin,
            Self::Adt(adt) => match adt {
                TableAdt::PromptAst(_) => BamlHandleType::AdtPromptAst,
                TableAdt::CancelToken(_) => BamlHandleType::AdtRuntimeValue,
                TableAdt::Media(media) => match media.kind {
                    ConcreteMediaKind::Image => BamlHandleType::AdtMediaImage,
                    ConcreteMediaKind::Audio => BamlHandleType::AdtMediaAudio,
                    ConcreteMediaKind::Video => BamlHandleType::AdtMediaVideo,
                    ConcreteMediaKind::Pdf => BamlHandleType::AdtMediaPdf,
                },
                TableAdt::TaggedHeapHandle { kind, .. } => match kind {
                    bex_project::TaggedHeapHandleKind::Callable => BamlHandleType::FunctionRef,
                    bex_project::TaggedHeapHandleKind::Stream => {
                        BamlHandleType::AdtTaggedHeapHandle
                    }
                    bex_project::TaggedHeapHandleKind::FunctionSpec => {
                        BamlHandleType::AdtFunctionSpec
                    }
                    bex_project::TaggedHeapHandleKind::RuntimeValue
                    | bex_project::TaggedHeapHandleKind::TraceControl(_) => {
                        BamlHandleType::AdtRuntimeValue
                    }
                },
            },
        }
    }
}

impl TryFrom<BexExternalValue> for CffiHandleTableEntry {
    type Error = &'static str;

    fn try_from(value: BexExternalValue) -> Result<Self, Self::Error> {
        match value {
            BexExternalValue::Handle(h) => Ok(Self::BexHeapHandle(h)),
            BexExternalValue::Adt(adt) => TableAdt::try_from(adt).map(Self::Adt),
            BexExternalValue::HostValue(_)
            | BexExternalValue::HostCallable { .. }
            | BexExternalValue::Null
            | BexExternalValue::Int(_)
            | BexExternalValue::Bigint(_)
            | BexExternalValue::Float(_)
            | BexExternalValue::Bool(_)
            | BexExternalValue::String(_)
            | BexExternalValue::Array { .. }
            | BexExternalValue::Tuple { .. }
            | BexExternalValue::Map { .. }
            | BexExternalValue::Instance { .. }
            | BexExternalValue::Variant { .. }
            | BexExternalValue::Union { .. }
            | BexExternalValue::Uint8Array(_) => {
                Err("only opaque BexExternalValue variants can be held as handles")
            }
        }
    }
}

impl CffiHandleTableEntry {
    pub fn value(&self) -> Option<BexExternalValue> {
        match self {
            Self::BexHeapHandle(handle) => Some(BexExternalValue::Handle(handle.clone())),
            Self::Adt(adt) => Some(BexExternalValue::Adt(adt.clone().into())),
            Self::InvocationState(_) | Self::TraceReservation(_) | Self::HostValuePin(_) => None,
        }
    }
}

struct CffiHandleTableRow {
    value: Arc<CffiHandleTableEntry>,
    refcount: u64,
}

pub struct CffiHandleTable {
    next_key: AtomicU64,
    entries: RwLock<HashMap<TableKey, CffiHandleTableRow>>,
    heap_keys: RwLock<HashMap<Handle, TableKey>>,
}

impl CffiHandleTable {
    pub fn new() -> Self {
        Self {
            next_key: AtomicU64::new(1),
            entries: RwLock::new(HashMap::new()),
            heap_keys: RwLock::new(HashMap::new()),
        }
    }

    fn mint(&self) -> TableKey {
        loop {
            if let Some(key) = TableKey::new(self.next_key.fetch_add(1, Ordering::Relaxed)) {
                return key;
            }
        }
    }

    pub fn insert(&self, value: CffiHandleTableEntry) -> TableKey {
        let mut entries = self
            .entries
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(handle) = value.identity() {
            let mut heap_keys = self
                .heap_keys
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(&key) = heap_keys.get(handle) {
                let row = entries
                    .get_mut(&key)
                    .unwrap_or_else(|| unreachable!("heap_keys always names a live entry"));
                debug_assert_eq!(
                    row.value.handle_type(),
                    value.handle_type(),
                    "one engine object crossed in two forms"
                );
                row.refcount += 1;
                return key;
            }
            let key = self.mint();
            heap_keys.insert(handle.clone(), key);
            entries.insert(
                key,
                CffiHandleTableRow {
                    value: Arc::new(value),
                    refcount: 1,
                },
            );
            return key;
        }
        let key = self.mint();
        entries.insert(
            key,
            CffiHandleTableRow {
                value: Arc::new(value),
                refcount: 1,
            },
        );
        key
    }

    pub fn clone_handle(&self, key: TableKey) -> Option<TableKey> {
        let mut entries = self
            .entries
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let row = entries.get_mut(&key)?;
        if row.value.identity().is_some() {
            row.refcount += 1;
            return Some(key);
        }
        let value = row.value.clone();
        let new_key = self.mint();
        entries.insert(new_key, CffiHandleTableRow { value, refcount: 1 });
        Some(new_key)
    }

    pub fn resolve(&self, key: TableKey) -> Option<Arc<CffiHandleTableEntry>> {
        self.entries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&key)
            .map(|row| row.value.clone())
    }

    pub fn release(&self, key: TableKey) -> bool {
        let mut entries = self
            .entries
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let Some(row) = entries.get_mut(&key) else {
            return false;
        };
        row.refcount -= 1;
        if row.refcount == 0 {
            let row = entries
                .remove(&key)
                .unwrap_or_else(|| unreachable!("row was just read under the same write lock"));
            if let Some(handle) = row.value.identity() {
                self.heap_keys
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(handle);
            }
        }
        true
    }

    pub fn refcount(&self, key: TableKey) -> Option<u64> {
        self.entries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&key)
            .map(|row| row.refcount)
    }

    pub fn len(&self) -> usize {
        self.entries
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn drain(&self, key: TableKey) -> Option<Arc<CffiHandleTableEntry>> {
        let mut entries = self
            .entries
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let row = entries.get_mut(&key)?;
        let value = row.value.clone();
        row.refcount -= 1;
        if row.refcount == 0 {
            entries.remove(&key);
            if let Some(handle) = value.identity() {
                self.heap_keys
                    .write()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(handle);
            }
        }
        Some(value)
    }
}

impl Default for CffiHandleTable {
    fn default() -> Self {
        Self::new()
    }
}

pub static HANDLE_TABLE: LazyLock<CffiHandleTable> = LazyLock::new(CffiHandleTable::new);

#[cfg(test)]
mod tests {
    use bex_project::{BexExternalValue, HostValueArc, HostValueKind, MediaValue};

    use super::*;
    use crate::{baml_bridge::cffi::baml_outbound_value::Value as BamlValueVariant, value_encode};

    fn media_row() -> CffiHandleTableEntry {
        CffiHandleTableEntry::Adt(TableAdt::Media(MediaValue::from_url(
            ConcreteMediaKind::Image,
            "https://example.com/",
            None,
        )))
    }

    #[test]
    fn insert_and_resolve() {
        let table = CffiHandleTable::new();
        let key = table.insert(media_row());
        let resolved = table.resolve(key).unwrap();
        assert!(matches!(
            &*resolved,
            CffiHandleTableEntry::Adt(TableAdt::Media(_))
        ));
    }

    #[test]
    fn resolve_missing_returns_none() {
        let table = CffiHandleTable::new();
        assert!(table.resolve(TableKey::new(9999).unwrap()).is_none());
    }

    #[test]
    fn clone_handle_produces_new_key() {
        let table = CffiHandleTable::new();
        let key1 = table.insert(media_row());
        let key2 = table.clone_handle(key1).unwrap();
        assert_ne!(key1, key2);
        assert!(table.resolve(key1).is_some());
        assert!(table.resolve(key2).is_some());
    }

    #[test]
    fn clone_handle_shares_same_arc() {
        let table = CffiHandleTable::new();
        let key1 = table.insert(media_row());
        let key2 = table.clone_handle(key1).unwrap();
        let arc1 = table.resolve(key1).unwrap();
        let arc2 = table.resolve(key2).unwrap();
        assert!(Arc::ptr_eq(&arc1, &arc2));
    }

    #[test]
    fn release_original_clone_still_resolves() {
        let table = CffiHandleTable::new();
        let key1 = table.insert(media_row());
        let key2 = table.clone_handle(key1).unwrap();
        assert!(table.release(key1));
        assert!(table.resolve(key1).is_none());
        assert!(table.resolve(key2).is_some());
    }

    #[test]
    fn release_both_clones() {
        let table = CffiHandleTable::new();
        let key1 = table.insert(media_row());
        let key2 = table.clone_handle(key1).unwrap();
        assert!(table.release(key1));
        assert!(table.release(key2));
        assert!(table.resolve(key1).is_none());
        assert!(table.resolve(key2).is_none());
    }

    #[test]
    fn double_release_returns_false() {
        let table = CffiHandleTable::new();
        let key = table.insert(media_row());
        assert!(table.release(key));
        assert!(!table.release(key));
    }

    #[test]
    fn drain_removes_entry() {
        let table = CffiHandleTable::new();
        let key = table.insert(media_row());
        let drained = table.drain(key).expect("drain should return entry");
        assert!(matches!(
            &*drained,
            CffiHandleTableEntry::Adt(TableAdt::Media(_))
        ));
        assert!(table.resolve(key).is_none());
        assert!(table.drain(key).is_none());
    }

    #[test]
    fn try_from_rejects_primitives() {
        assert!(CffiHandleTableEntry::try_from(BexExternalValue::Null).is_err());
        assert!(CffiHandleTableEntry::try_from(BexExternalValue::Int(1)).is_err());
        assert!(CffiHandleTableEntry::try_from(BexExternalValue::String("hi".into())).is_err());
        assert!(CffiHandleTableEntry::try_from(BexExternalValue::Bool(true)).is_err());
        assert!(CffiHandleTableEntry::try_from(BexExternalValue::Float(1.0)).is_err());
    }

    #[test]
    fn roundtrip_to_bex_external_value() {
        let bex = media_row().value().expect("a media row holds a value");
        let back = CffiHandleTableEntry::try_from(bex).unwrap();
        assert!(matches!(
            back,
            CffiHandleTableEntry::Adt(TableAdt::Media(_))
        ));
    }

    #[test]
    fn key_starts_at_one() {
        let table = CffiHandleTable::new();
        let key = table.insert(media_row());
        assert_eq!(
            key.get(),
            1,
            "first key should be 1 (0 is reserved as invalid)"
        );
    }

    #[test]
    fn keys_are_monotonically_increasing() {
        let table = CffiHandleTable::new();
        let key1 = table.insert(media_row());
        let key2 = table.insert(media_row());
        let key3 = table.insert(media_row());
        assert!(key1 < key2);
        assert!(key2 < key3);
    }

    #[test]
    fn artifact_safe_encoding_does_not_insert_or_serialize_handle_table_key() {
        let value = BexExternalValue::HostValue(HostValueArc::new(
            bex_project::HostKey::new(42).unwrap(),
            HostValueKind::Callable,
        ));
        let encoded = value_encode::artifact_safe_external_to_outbound(&value).unwrap();

        assert!(!matches!(
            encoded.value,
            Some(BamlValueVariant::HandleValue(_))
        ));
    }

    struct StubHeap;

    impl bex_project::WeakHeapRef for StubHeap {
        fn release_handle(&self, _slab_key: usize) {}

        fn resolve_handle_ptr(&self, _slab_key: usize) -> Option<bex_project::HeapPtr> {
            None
        }
    }

    fn stub_heap() -> Arc<dyn bex_project::WeakHeapRef> {
        Arc::new(StubHeap)
    }

    #[test]
    fn same_heap_handle_dedups_to_one_refcounted_key() {
        let table = CffiHandleTable::new();
        let heap = stub_heap();
        let handle = bex_project::Handle::new(7, heap);

        let key1 = table.insert(CffiHandleTableEntry::BexHeapHandle(handle.clone()));
        let key2 = table.insert(CffiHandleTableEntry::BexHeapHandle(handle.clone()));
        assert_eq!(key1, key2, "one object, one key");
        assert_eq!(table.len(), 1);

        assert!(table.release(key1));
        assert!(table.resolve(key1).is_some());
        assert!(table.release(key1));
        assert!(table.resolve(key1).is_none());

        let key3 = table.insert(CffiHandleTableEntry::BexHeapHandle(handle));
        assert_ne!(key3, key1);
        assert!(table.release(key3));
    }

    #[test]
    fn distinct_objects_and_heaps_get_distinct_keys() {
        let table = CffiHandleTable::new();
        let heap = stub_heap();
        let key_a = table.insert(CffiHandleTableEntry::BexHeapHandle(
            bex_project::Handle::new(1, heap.clone()),
        ));
        let key_b = table.insert(CffiHandleTableEntry::BexHeapHandle(
            bex_project::Handle::new(2, heap),
        ));
        let key_c = table.insert(CffiHandleTableEntry::BexHeapHandle(
            bex_project::Handle::new(1, stub_heap()),
        ));
        assert_ne!(key_a, key_b);
        assert_ne!(key_a, key_c);
        assert_eq!(table.len(), 3);
        for key in [key_a, key_b, key_c] {
            assert!(table.release(key));
        }
    }

    #[test]
    fn clone_handle_identity_arm_keeps_its_key() {
        let table = CffiHandleTable::new();
        let handle = bex_project::Handle::new(7, stub_heap());
        let key = table.insert(CffiHandleTableEntry::BexHeapHandle(handle));
        assert_eq!(table.clone_handle(key), Some(key));
        assert!(table.release(key));
        assert!(table.resolve(key).is_some(), "clone's ownership keeps it");
        assert!(table.release(key));
        assert!(table.resolve(key).is_none());
    }

    #[test]
    fn identity_free_entries_never_dedup() {
        let table = CffiHandleTable::new();
        let key1 = table.insert(media_row());
        let key2 = table.insert(media_row());
        assert_ne!(key1, key2, "a media payload carries no identity");
        for key in [key1, key2] {
            assert!(table.release(key));
        }
    }

    #[test]
    fn tagged_heap_handle_dedups_to_one_refcounted_key() {
        let table = CffiHandleTable::new();
        let handle = bex_project::Handle::new(7, stub_heap());
        let tagged = |h: &bex_project::Handle| {
            CffiHandleTableEntry::Adt(TableAdt::TaggedHeapHandle {
                kind: bex_project::TaggedHeapHandleKind::RuntimeValue,
                ty: bex_project::AnnotationTy::int(),
                heap_handle: h.clone(),
            })
        };
        let key1 = table.insert(tagged(&handle));
        let key2 = table.insert(tagged(&handle));
        assert_eq!(key1, key2, "one object, one key");
        assert_eq!(table.len(), 1);
        assert_eq!(table.clone_handle(key1), Some(key1));
        let other = table.insert(tagged(&bex_project::Handle::new(8, stub_heap())));
        assert_ne!(other, key1, "another object has its own key");

        assert!(table.release(key1));
        assert!(table.release(key1));
        assert!(table.resolve(key1).is_some());
        assert!(table.release(key1));
        assert!(table.resolve(key1).is_none());
        let key3 = table.insert(tagged(&handle));
        assert_ne!(key3, key1);
        for key in [key3, other] {
            assert!(table.release(key));
        }
    }

    #[test]
    fn a_function_value_keeps_one_row_per_crossing() {
        let table = CffiHandleTable::new();
        let handle = bex_project::Handle::new(7, stub_heap());
        let callable = |ty: bex_project::AnnotationTy| {
            CffiHandleTableEntry::Adt(TableAdt::TaggedHeapHandle {
                kind: bex_project::TaggedHeapHandleKind::Callable,
                ty,
                heap_handle: handle.clone(),
            })
        };
        let first = table.insert(callable(bex_project::AnnotationTy::int()));
        let second = table.insert(callable(bex_project::AnnotationTy::string()));
        assert_ne!(first, second, "each crossing is its own row");
        let ty_of = |key| match &*table.resolve(key).expect("live") {
            CffiHandleTableEntry::Adt(TableAdt::TaggedHeapHandle { ty, .. }) => ty.clone(),
            other => panic!("not a callable row: {:?}", other.handle_type()),
        };
        assert_eq!(ty_of(first), bex_project::AnnotationTy::int());
        assert_eq!(ty_of(second), bex_project::AnnotationTy::string());
        for key in [first, second] {
            assert!(table.release(key));
        }
    }

    #[test]
    fn drain_consumes_one_ownership() {
        let table = CffiHandleTable::new();
        let handle = bex_project::Handle::new(7, stub_heap());
        let key = table.insert(CffiHandleTableEntry::BexHeapHandle(handle.clone()));
        assert_eq!(
            table.insert(CffiHandleTableEntry::BexHeapHandle(handle)),
            key
        );

        assert!(table.drain(key).is_some());
        assert!(table.resolve(key).is_some(), "one ownership remains");
        assert!(table.drain(key).is_some());
        assert!(table.resolve(key).is_none());
        assert!(table.drain(key).is_none());
    }
}
