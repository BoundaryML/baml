//! Trace-owned immutable value snapshots.
//!
//! `TraceHeap` is intentionally separate from the moving BEX heap. Capture
//! hooks copy BAML-visible values into this graph under a heap permit; later
//! consumers read and release snapshots without retaining `HeapPtr`s or live
//! host-owned values.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use bex_external_types::ConcreteMediaKind;
use bex_heap::{BexHeap, PermitProof};
use bex_vm_types::{
    Field, HeapPtr, InstanceRef, MediaContent, MediaValue, Object, Value, ValueKind,
};

/// A structured-log snapshot could not allocate its owned value graph.
#[derive(Debug)]
enum CopyError {
    CopyFailed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TraceSnapshotHandle(u64);

impl TraceSnapshotHandle {
    #[must_use]
    pub fn raw(self) -> u64 {
        self.0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TraceValueRef(usize);

impl TraceValueRef {
    #[must_use]
    pub fn raw(self) -> usize {
        self.0
    }

    #[cfg(test)]
    pub(crate) fn for_test(raw: usize) -> Self {
        Self(raw)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum TraceValue {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Bigint(String),
    String(String),
    Bytes(Vec<u8>),
    Array(Vec<TraceValueRef>),
    Tuple {
        element_types: Vec<baml_type::RuntimeTy>,
        items: Vec<TraceValueRef>,
    },
    Map(Vec<(String, TraceValueRef)>),
    Media(TraceMediaValue),
    Instance {
        type_name: String,
        type_args: Vec<baml_type::RuntimeTy>,
        fields: Vec<(String, TraceValueRef)>,
    },
    Enum {
        type_name: String,
        variant: String,
    },
    Omitted(TraceOmissionDescriptor),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceMediaValue {
    pub kind: ConcreteMediaKind,
    pub mime_type: Option<String>,
    pub content: TraceMediaContent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TraceMediaContent {
    Url(String),
    Base64 {
        base64: String,
        /// The base name of the file the content was read from.
        name: Option<String>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TraceOmissionDescriptor {
    pub reason: TraceOmissionReason,
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TraceOmissionReason {
    OmittedArgument,
    UnsupportedValue,
    HostOwnedValue,
    InvalidRuntimeValue,
    CyclicReference,
}

#[derive(Clone, Debug, PartialEq)]
pub struct TraceSnapshot {
    root: TraceValueRef,
    values: Vec<TraceValue>,
}

impl TraceSnapshot {
    #[must_use]
    pub fn root(&self) -> TraceValueRef {
        self.root
    }

    #[must_use]
    pub fn value(&self, value_ref: TraceValueRef) -> Option<&TraceValue> {
        self.values.get(value_ref.0)
    }

    #[cfg(test)]
    pub(crate) fn for_test(root: TraceValueRef, values: Vec<TraceValue>) -> Self {
        Self { root, values }
    }
}

#[derive(Clone, Debug, Default)]
pub struct TraceHeap {
    inner: Arc<TraceHeapInner>,
}

#[derive(Debug, Default)]
struct TraceHeapInner {
    next_snapshot_id: AtomicU64,
    snapshots: Mutex<HashMap<TraceSnapshotHandle, TraceSnapshot>>,
}

impl TraceHeap {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Snapshot allocation failure follows the logging path's existing panic policy.
    fn unbounded<T>(result: Result<T, CopyError>) -> T {
        match result {
            Ok(value) => value,
            Err(CopyError::CopyFailed) => {
                panic!("unbounded trace snapshot copy failed: allocator returned an error")
            }
        }
    }

    pub fn copy_value_from_bex_heap(
        &self,
        heap: &BexHeap,
        permit: PermitProof<'_>,
        value: Value,
    ) -> TraceSnapshotHandle {
        let mut builder = TraceSnapshotBuilder::default();
        let root = Self::unbounded(builder.copy_value(heap, permit, value));
        self.insert_snapshot(builder.finish(root))
    }

    pub fn copy_values_from_bex_heap(
        &self,
        heap: &BexHeap,
        permit: PermitProof<'_>,
        values: &[Value],
    ) -> TraceSnapshotHandle {
        let mut builder = TraceSnapshotBuilder::default();
        let items = values
            .iter()
            .copied()
            .map(|value| Self::unbounded(builder.copy_value(heap, permit, value)))
            .collect();
        let root = Self::unbounded(builder.alloc(TraceValue::Array(items)));
        self.insert_snapshot(builder.finish(root))
    }

    #[must_use]
    pub fn get(&self, handle: TraceSnapshotHandle) -> Option<TraceSnapshot> {
        self.inner
            .snapshots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(&handle)
            .cloned()
    }

    pub fn release(&self, handle: TraceSnapshotHandle) -> Option<TraceSnapshot> {
        self.inner
            .snapshots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&handle)
    }

    fn insert_snapshot(&self, snapshot: TraceSnapshot) -> TraceSnapshotHandle {
        let id = self.inner.next_snapshot_id.fetch_add(1, Ordering::Relaxed);
        let handle = TraceSnapshotHandle(id);
        self.inner
            .snapshots
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .insert(handle, snapshot);
        handle
    }

    #[cfg(test)]
    pub(crate) fn insert_for_test(&self, snapshot: TraceSnapshot) -> TraceSnapshotHandle {
        self.insert_snapshot(snapshot)
    }
}

#[derive(Default)]
struct TraceSnapshotBuilder {
    values: Vec<TraceValue>,
    in_progress: Vec<HeapPtr>,
}

impl TraceSnapshotBuilder {
    fn reserve_values(&mut self) -> Result<(), CopyError> {
        if self.values.len() < self.values.capacity() {
            return Ok(());
        }
        let next_capacity = self.values.capacity().max(8).saturating_mul(2);
        let additional = next_capacity.saturating_sub(self.values.capacity());
        self.values
            .try_reserve_exact(additional)
            .map_err(|_| CopyError::CopyFailed)
    }

    fn reserve_progress(&mut self) -> Result<(), CopyError> {
        if self.in_progress.len() < self.in_progress.capacity() {
            return Ok(());
        }
        let next_capacity = self.in_progress.capacity().max(8).saturating_mul(2);
        let additional = next_capacity.saturating_sub(self.in_progress.capacity());
        self.in_progress
            .try_reserve_exact(additional)
            .map_err(|_| CopyError::CopyFailed)
    }

    fn vec_with_capacity<T>(capacity: usize) -> Result<Vec<T>, CopyError> {
        let mut values = Vec::new();
        values
            .try_reserve_exact(capacity)
            .map_err(|_| CopyError::CopyFailed)?;
        Ok(values)
    }

    /// An instance's type arguments as a snapshot shows them: a compiled
    /// declaration by name, a runtime declaration by its label; one with no
    /// annotation form is left out.
    fn trace_type_args(
        class_type_args: &[bex_vm_types::RealizedTy],
    ) -> Result<Vec<baml_type::RuntimeTy>, CopyError> {
        let mut type_args = Self::vec_with_capacity(class_type_args.len())?;
        type_args.extend(class_type_args.iter().filter_map(display_ty));
        Ok(type_args)
    }

    fn copy_str(value: &str) -> Result<String, CopyError> {
        let mut output = String::new();
        output
            .try_reserve_exact(value.len())
            .map_err(|_| CopyError::CopyFailed)?;
        output.push_str(value);
        Ok(output)
    }
    fn finish(self, root: TraceValueRef) -> TraceSnapshot {
        TraceSnapshot {
            root,
            values: self.values,
        }
    }

    fn alloc(&mut self, value: TraceValue) -> Result<TraceValueRef, CopyError> {
        self.reserve_values()?;
        let value_ref = TraceValueRef(self.values.len());
        self.values.push(value);
        Ok(value_ref)
    }

    fn copy_value(
        &mut self,
        heap: &BexHeap,
        permit: PermitProof<'_>,
        value: Value,
    ) -> Result<TraceValueRef, CopyError> {
        match value.kind() {
            ValueKind::Null => self.alloc(TraceValue::Null),
            ValueKind::Bool(value) => self.alloc(TraceValue::Bool(value)),
            ValueKind::Int(value) => self.alloc(TraceValue::Int(value)),
            ValueKind::Float(value) => self.alloc(TraceValue::Float(value)),
            ValueKind::OmittedArg => {
                self.omitted(TraceOmissionReason::OmittedArgument, "omitted argument")
            }
            ValueKind::Object(ptr) => self.copy_object(heap, permit, ptr),
        }
    }

    fn copy_object(
        &mut self,
        heap: &BexHeap,
        permit: PermitProof<'_>,
        ptr: HeapPtr,
    ) -> Result<TraceValueRef, CopyError> {
        let object = unsafe { ptr.get() };
        let tracks_recursion = matches!(
            object,
            Object::Array(_) | Object::Map(_) | Object::Instance | Object::Tuple(_)
        );
        if tracks_recursion && self.in_progress.contains(&ptr) {
            return self.omitted(TraceOmissionReason::CyclicReference, "cyclic reference");
        }
        if tracks_recursion {
            self.reserve_progress()?;
            self.in_progress.push(ptr);
        }

        let value_ref = match object {
            Object::String(value) => {
                let value = Self::copy_str(value.as_str())?;
                self.alloc(TraceValue::String(value))
            }
            Object::Bigint(value) => self.alloc(TraceValue::Bigint(value.to_string())),
            Object::Float(value) => self.alloc(TraceValue::Float(*value)),
            Object::Int(value) => self.alloc(TraceValue::Int(*value)),
            Object::Uint8Array(bytes) => {
                let bytes = bytes.lock();
                let mut copied = Vec::new();
                copied
                    .try_reserve_exact(bytes.len())
                    .map_err(|_| CopyError::CopyFailed)?;
                copied.extend_from_slice(&bytes);
                self.alloc(TraceValue::Bytes(copied))
            }
            Object::Array(array) => {
                let array = array.lock();
                let mut items = Self::vec_with_capacity(array.len())?;
                for value in array.iter().copied() {
                    items.push(self.copy_value(heap, permit, value)?);
                }
                self.alloc(TraceValue::Array(items))
            }
            Object::Tuple(tuple) => {
                let mut element_types = Self::vec_with_capacity(tuple.element_tys.len())?;
                for ty in &tuple.element_tys {
                    element_types.push(display_ty(ty).unwrap_or(baml_type::RuntimeTy::Unknown));
                }
                let mut items = Self::vec_with_capacity(tuple.len())?;
                for value in tuple.slot_values() {
                    items.push(self.copy_value(heap, permit, value)?);
                }
                self.alloc(TraceValue::Tuple {
                    element_types,
                    items,
                })
            }
            Object::Map(map) => {
                let map = map.data.lock();
                let string_key = |key: &Value| {
                    // SAFETY: the copy holds a heap permit for the entire traversal.
                    match key.as_object_ptr().map(|ptr| unsafe { ptr.get() }) {
                        Some(Object::String(key)) => Some(key),
                        _ => None,
                    }
                };
                if map.keys().any(|key| string_key(key).is_none()) {
                    self.omitted(
                        TraceOmissionReason::UnsupportedValue,
                        "map with non-string keys",
                    )
                } else {
                    let mut entries = Self::vec_with_capacity(map.len())?;
                    for (key, value) in map.iter() {
                        let key = string_key(key).expect("map keys validated under the same lock");
                        let key = Self::copy_str(key.as_str())?;
                        let value = self.copy_value(heap, permit, *value)?;
                        entries.push((key, value));
                    }
                    self.alloc(TraceValue::Map(entries))
                }
            }
            Object::Instance => 'instance: {
                let instance = unsafe { InstanceRef::of(ptr) }.expect("an instance pointer");
                // Media is traced as the value it is, not as its fields.
                if let Some(media) = bex_vm::package_baml::media::read_media(instance) {
                    break 'instance self.copy_media(&media);
                }
                let class = instance.class_object();
                let mut fields = Self::vec_with_capacity(class.instance_fields().len())?;
                for (field, value) in class.instance_fields().iter().zip(instance.fields()) {
                    let name = Self::copy_str(&field.name)?;
                    let value = match value {
                        Field::Value(value) => self.copy_value(heap, permit, value)?,
                        Field::Float(float) => self.alloc(TraceValue::Float(float))?,
                        Field::Int(int) => self.alloc(TraceValue::Int(int))?,
                    };
                    fields.push((name, value));
                }
                let type_args = Self::trace_type_args(instance.type_args())?;
                let type_name = Self::copy_str(&class.name().to_string())?;
                self.alloc(TraceValue::Instance {
                    type_name,
                    type_args,
                    fields,
                })
            }
            // A rendered prompt and a host's value are omitted. Any other instance is its declaration
            // and type arguments, with no fields: the payload records nothing
            // a reader could use.
            Object::RustInstance(instance) => match &instance.payload {
                bex_vm_types::RustPayload::Prompt(_) => {
                    self.omitted(TraceOmissionReason::UnsupportedValue, "prompt AST")
                }
                bex_vm_types::RustPayload::HostValue(host) => self.omitted(
                    TraceOmissionReason::HostOwnedValue,
                    match host.kind {
                        bex_external_types::HostValueKind::Callable => "host-owned callable",
                        bex_external_types::HostValueKind::Opaque => "host-owned opaque value",
                    },
                ),
                bex_vm_types::RustPayload::Foreign(_)
                | bex_vm_types::RustPayload::DefaultHasher(_)
                | bex_vm_types::RustPayload::Sha256(_)
                | bex_vm_types::RustPayload::Aes256GcmSiv(_)
                | bex_vm_types::RustPayload::Aes128GcmSiv(_)
                | bex_vm_types::RustPayload::ChaCha20Poly1305(_)
                | bex_vm_types::RustPayload::XChaCha20Poly1305(_)
                | bex_vm_types::RustPayload::Regex(_)
                | bex_vm_types::RustPayload::CsvRecord(_)
                | bex_vm_types::RustPayload::Semaphore(_)
                | bex_vm_types::RustPayload::Permit(_)
                | bex_vm_types::RustPayload::Ticket(_)
                | bex_vm_types::RustPayload::CancelToken(_)
                | bex_vm_types::RustPayload::SpanId(_)
                | bex_vm_types::RustPayload::TraceOptions(_)
                | bex_vm_types::RustPayload::ReservedSpan(_)
                | bex_vm_types::RustPayload::File(_)
                | bex_vm_types::RustPayload::Glob(_)
                | bex_vm_types::RustPayload::OutputFormat(_)
                | bex_vm_types::RustPayload::Lock(_)
                | bex_vm_types::RustPayload::TcpStream(_)
                | bex_vm_types::RustPayload::TcpListener(_)
                | bex_vm_types::RustPayload::UdpSocket(_)
                | bex_vm_types::RustPayload::Xoshiro256PlusPlus(_)
                | bex_vm_types::RustPayload::ChaCha20(_)
                | bex_vm_types::RustPayload::InterfaceWitness(_)
                | bex_vm_types::RustPayload::CsvReader(_)
                | bex_vm_types::RustPayload::CsvWriter(_)
                | bex_vm_types::RustPayload::ClassBuilder(_)
                | bex_vm_types::RustPayload::ChildProcess(_)
                | bex_vm_types::RustPayload::ReadPipe(_)
                | bex_vm_types::RustPayload::WritePipe(_)
                | bex_vm_types::RustPayload::WebSocket(_)
                | bex_vm_types::RustPayload::HttpBody(_)
                | bex_vm_types::RustPayload::SseStream(_)
                | bex_vm_types::RustPayload::HttpServer(_)
                | bex_vm_types::RustPayload::TlsKeys(_) => {
                    let class_object = unsafe { instance.class.get() };
                    if let Object::Class(class) = class_object {
                        let type_args = Self::trace_type_args(&instance.class_type_args)?;
                        let type_name = Self::copy_str(&class.name().to_string())?;
                        self.alloc(TraceValue::Instance {
                            type_name,
                            type_args,
                            fields: Vec::new(),
                        })
                    } else {
                        self.omitted(
                            TraceOmissionReason::InvalidRuntimeValue,
                            "rust instance class pointer did not point at a class",
                        )
                    }
                }
            },
            Object::Variant(variant) => {
                let enum_object = unsafe { variant.enm.get() };
                let Object::Enum(enum_) = enum_object else {
                    return self.omitted(
                        TraceOmissionReason::InvalidRuntimeValue,
                        "variant enum pointer did not point at an enum",
                    );
                };
                let Some(variant_def) = enum_.variants.get(variant.index) else {
                    return self.omitted(
                        TraceOmissionReason::InvalidRuntimeValue,
                        "variant index was outside the enum definition",
                    );
                };
                let type_name = Self::copy_str(&enum_.name().to_string())?;
                let variant = Self::copy_str(&variant_def.name)?;
                self.alloc(TraceValue::Enum { type_name, variant })
            }
            Object::Function(_)
            | Object::TypeAlias(_)
            | Object::Class(_)
            | Object::Enum(_)
            | Object::Interface(_)
            | Object::Package(_)
            | Object::ImplRule(_)
            | Object::Closure(_)
            | Object::BoundMethod(_)
            | Object::GenericFunction(_)
            | Object::Cell(_)
            | Object::Future(_)
            | Object::Type(_) => self.omitted(
                TraceOmissionReason::UnsupportedValue,
                unsupported_object_message(object),
            ),
            Object::HostClosure(_) => self.omitted(
                TraceOmissionReason::HostOwnedValue,
                unsupported_object_message(object),
            ),
            Object::Tombstone => Object::tombstone_reached(),
            #[cfg(feature = "heap_debug")]
            Object::Sentinel(_) => self.omitted(
                TraceOmissionReason::InvalidRuntimeValue,
                unsupported_object_message(object),
            ),
        };
        if tracks_recursion {
            // The pop is the cycle-tracker's unwind and must run in every
            // build; only the equality check is debug-only.
            let popped = self.in_progress.pop();
            debug_assert_eq!(popped, Some(ptr));
        }
        value_ref
    }

    fn copy_media(&mut self, media: &MediaValue) -> Result<TraceValueRef, CopyError> {
        let content = media.read_content(|content| match content {
            MediaContent::Url { url, .. } => Self::copy_str(url).map(TraceMediaContent::Url),
            MediaContent::Base64 { base64_data, name } => Ok(TraceMediaContent::Base64 {
                base64: Self::copy_str(base64_data)?,
                name: name.as_deref().map(Self::copy_str).transpose()?,
            }),
        })?;
        let mime_type = media
            .read_mime_type(|mime_type| mime_type.map(Self::copy_str))
            .transpose()?;
        self.alloc(TraceValue::Media(TraceMediaValue {
            kind: media.kind,
            mime_type,
            content,
        }))
    }

    fn omitted(
        &mut self,
        reason: TraceOmissionReason,
        message: &str,
    ) -> Result<TraceValueRef, CopyError> {
        let message = Self::copy_str(message)?;
        self.alloc(TraceValue::Omitted(TraceOmissionDescriptor {
            reason,
            message,
        }))
    }
}

fn unsupported_object_message(object: &Object) -> &'static str {
    match object {
        Object::Function(_) => "function",
        Object::Class(_) => "class",
        Object::Enum(_) => "enum",
        Object::TypeAlias(_) => "type alias",
        Object::Interface(_) => "interface",
        Object::Package(_) => "package",
        Object::ImplRule(_) => "impl rule",
        Object::Closure(_) => "closure",
        Object::BoundMethod(_) => "bound method",
        Object::GenericFunction(_) => "generic function",
        Object::HostClosure(_) => "host-owned callable",
        Object::Cell(_) => "cell",
        Object::Future(_) => "future",
        Object::Type(_) => "type descriptor",
        Object::Tombstone => Object::tombstone_reached(),
        #[cfg(feature = "heap_debug")]
        Object::Sentinel(_) => "heap sentinel",
        Object::String(_)
        | Object::Bigint(_)
        | Object::Uint8Array(_)
        | Object::Array(_)
        | Object::Tuple(_)
        | Object::Map(_)
        | Object::Instance
        | Object::RustInstance(_)
        | Object::Variant(_)
        | Object::Float(_)
        | Object::Int(_) => "unsupported value",
    }
}

fn display_ty(ty: &bex_vm_types::RealizedTy) -> Option<baml_type::RuntimeTy> {
    let annotated = crate::conversion::to_annotation::<std::convert::Infallible>(ty).ok()?;
    Some(baml_type::RuntimeTy::from(&annotated.map_heads(
        &mut |head: &bex_external_types::WireHead<std::convert::Infallible>| match head {
            bex_external_types::WireHead::Static(name) => name.clone(),
            bex_external_types::WireHead::Live(never) => match *never {},
            bex_external_types::WireHead::Anonymous(label) => {
                baml_type::TypeName::local(label.clone())
            }
        },
    )))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bex_external_types::ConcreteMediaKind;
    use bex_heap::{BexHeap, HeapPermit as _, HeapPermitManager, Tlab, TlabHolder};
    use bex_vm_types::{MediaValue, Object, RootHaver, Value};

    use super::{TraceHeap, TraceMediaContent, TraceOmissionReason, TraceValue};

    struct EmptyRoots {
        tlab: Tlab,
    }

    impl RootHaver for EmptyRoots {
        fn visit_roots(&mut self, _visitor: &mut dyn bex_vm_types::RootVisitor) {}
    }

    impl TlabHolder for EmptyRoots {
        fn tlab(&self) -> &Tlab {
            &self.tlab
        }

        fn tlab_mut(&mut self) -> &mut Tlab {
            &mut self.tlab
        }
    }

    #[tokio::test]
    async fn trace_heap_omits_only_the_unsupported_map_and_unwinds_its_visit() {
        let heap = BexHeap::new(Vec::new());
        let manager = HeapPermitManager::new();
        let mut permit = manager
            .new_permit(EmptyRoots {
                tlab: Tlab::new(Arc::clone(&heap)),
            })
            .await
            .acquire()
            .await;
        let first_key = permit.tlab_mut().alloc_string("first");
        let discarded = permit.tlab_mut().alloc_string("must not survive omission");
        let unsupported = permit
            .tlab_mut()
            .alloc(Object::Map(bex_vm_types::types::Map::new(
                bex_vm_types::RealizedTy::Union(
                    vec![
                        bex_vm_types::RealizedTy::string(),
                        bex_vm_types::RealizedTy::int(),
                    ]
                    .into(),
                ),
                bex_vm_types::RealizedTy::unknown(),
                bex_vm_types::MapData::from_hashed_entries([
                    (
                        bex_vm_types::map_string_hash("first"),
                        Value::object(first_key),
                        Value::object(discarded),
                    ),
                    (0, Value::int(1), Value::int(2)),
                ]),
            )));
        let outer = permit.tlab_mut().alloc_map(
            bex_vm_types::RealizedTy::string(),
            bex_vm_types::RealizedTy::unknown(),
            [
                ("before".into(), Value::int(7)),
                ("unsupported".into(), Value::object(unsupported)),
                ("again".into(), Value::object(unsupported)),
                ("after".into(), Value::int(8)),
            ]
            .into_iter()
            .collect(),
        );
        let trace_heap = TraceHeap::new();
        let handle =
            trace_heap.copy_value_from_bex_heap(&heap, permit.proof(), Value::object(unsupported));
        let root = trace_heap.release(handle).expect("root snapshot retained");
        assert_eq!(
            root.values.len(),
            1,
            "omitted map must retain no copied entries"
        );
        assert!(matches!(
            root.value(root.root()),
            Some(TraceValue::Omitted(descriptor))
                if descriptor.reason == TraceOmissionReason::UnsupportedValue
        ));
        let handle =
            trace_heap.copy_value_from_bex_heap(&heap, permit.proof(), Value::object(outer));
        let snapshot = trace_heap
            .release(handle)
            .expect("sibling snapshot retained");
        assert_eq!(
            snapshot.values.len(),
            5,
            "only reachable snapshot values survive"
        );
        let Some(TraceValue::Map(entries)) = snapshot.value(snapshot.root()) else {
            panic!("supported containing map must survive");
        };
        assert_eq!(entries.len(), 4);
        assert_eq!(snapshot.value(entries[0].1), Some(&TraceValue::Int(7)));
        assert_eq!(snapshot.value(entries[3].1), Some(&TraceValue::Int(8)));
        for (_, reference) in &entries[1..3] {
            assert!(matches!(
                snapshot.value(*reference),
                Some(TraceValue::Omitted(descriptor))
                    if descriptor.reason == TraceOmissionReason::UnsupportedValue
            ));
        }
    }

    #[tokio::test]
    async fn a_traced_tuple_keeps_its_carried_types_through_a_cyclic_omission() {
        let heap = BexHeap::new(Vec::new());
        let manager = HeapPermitManager::new();
        let mut permit = manager
            .new_permit(EmptyRoots {
                tlab: Tlab::new(Arc::clone(&heap)),
            })
            .await
            .acquire()
            .await;
        let child = permit
            .tlab_mut()
            .alloc_array(bex_vm_types::RealizedTy::Unknown, vec![]);
        let tuple = permit.tlab_mut().alloc_tuple(
            bex_vm_types::Tuple::new(
                [
                    bex_vm_types::RealizedTy::Union(
                        vec![
                            bex_vm_types::RealizedTy::int(),
                            bex_vm_types::RealizedTy::null(),
                        ]
                        .into(),
                    ),
                    bex_vm_types::RealizedTy::unknown(),
                ],
                [Value::int(1), Value::object(child)],
            )
            .unwrap(),
        );
        // SAFETY: this test is the child's only reader or writer.
        let Object::Array(array) = (unsafe { child.get() }) else {
            unreachable!()
        };
        unsafe { array.data_unchecked_mut() }.push(Value::object(tuple));
        let trace_heap = TraceHeap::new();
        let handle =
            trace_heap.copy_value_from_bex_heap(&heap, permit.proof(), Value::object(tuple));
        let snapshot = trace_heap.release(handle).expect("snapshot retained");
        let Some(TraceValue::Tuple {
            element_types,
            items,
        }) = snapshot.value(snapshot.root())
        else {
            panic!("the root is a tuple");
        };
        assert_eq!(
            element_types,
            &vec![
                baml_type::RuntimeTy::Union(
                    vec![baml_type::RuntimeTy::Int, baml_type::RuntimeTy::Null].into()
                ),
                baml_type::RuntimeTy::Unknown,
            ],
            "the carried types, not the types of what the slots hold"
        );
        assert_eq!(snapshot.value(items[0]), Some(&TraceValue::Int(1)));
        assert!(matches!(
            match snapshot.value(items[1]) { Some(TraceValue::Array(children)) => snapshot.value(children[0]), _ => None },
            Some(TraceValue::Omitted(descriptor))
                if descriptor.reason == TraceOmissionReason::CyclicReference
        ));
    }

    #[tokio::test]
    async fn trace_heap_copies_values_into_releasable_snapshot() {
        let heap = BexHeap::new(Vec::new());
        let manager = HeapPermitManager::new();
        let permit = manager
            .new_permit(EmptyRoots {
                tlab: Tlab::new(Arc::clone(&heap)),
            })
            .await
            .acquire()
            .await;
        let trace_heap = TraceHeap::new();

        let handle = trace_heap.copy_values_from_bex_heap(
            &heap,
            permit.proof(),
            &[Value::int(7), Value::TRUE, Value::NULL],
        );
        let snapshot = trace_heap.get(handle).expect("snapshot retained");

        let TraceValue::Array(items) = snapshot.value(snapshot.root()).unwrap() else {
            panic!("root should be an array");
        };
        assert_eq!(snapshot.value(items[0]), Some(&TraceValue::Int(7)));
        assert_eq!(snapshot.value(items[1]), Some(&TraceValue::Bool(true)));
        assert_eq!(snapshot.value(items[2]), Some(&TraceValue::Null));

        assert!(trace_heap.release(handle).is_some());
        assert!(trace_heap.get(handle).is_none());
        assert!(trace_heap.release(handle).is_none());
    }

    #[tokio::test]
    async fn trace_heap_uses_omission_for_omitted_args_and_host_owned_objects() {
        let heap = BexHeap::new(Vec::new());
        let manager = HeapPermitManager::new();
        let mut permit = manager
            .new_permit(EmptyRoots {
                tlab: Tlab::new(Arc::clone(&heap)),
            })
            .await
            .acquire()
            .await;
        // A host's own value: the trace reads only the payload, so the class
        // is bare.
        let class = permit
            .tlab_mut()
            .alloc(Object::Class(Box::new(bex_vm_types::Class {
                media: None,
                is_panic: false,
                declared_crossing: baml_type::ClassCrossing::HostValue,
                path: bex_vm_types::types::LocalName::new(
                    Vec::new(),
                    baml_type::Name::new("Value"),
                ),
                body: bex_vm_types::ClassBody::RustType(baml_base::RustPayloadKind::HostValue),
                description: None,
                alias: None,
                docstring: None,
                other: indexmap::IndexMap::default(),
                type_tag: baml_type::typetag::TypeTag::from_i64(301),
                stream_done: false,
                cleanup: None,
                methods: indexmap::IndexMap::new(),
                generic_param_count: 0,
                owner: bex_vm_types::types::Owner::anonymous(),
                telemetry_definition: bex_vm_types::DefinitionCell::default(),
                redact: false,
                tags: Vec::new(),
            })));
        let host_owned =
            permit
                .tlab_mut()
                .alloc(Object::RustInstance(bex_vm_types::RustInstance::new(
                    class,
                    bex_vm_types::ThinVec::new(),
                    bex_vm_types::RustPayload::HostValue(bex_resource_types::HostValueArc::new(
                        bex_resource_types::HostKey::new(1).expect("nonzero"),
                        bex_resource_types::HostValueKind::Opaque,
                    )),
                )));
        let trace_heap = TraceHeap::new();

        let handle = trace_heap.copy_values_from_bex_heap(
            &heap,
            permit.proof(),
            &[Value::OMITTED_ARG, Value::object(host_owned)],
        );
        let snapshot = trace_heap.release(handle).expect("snapshot retained");
        let TraceValue::Array(items) = snapshot.value(snapshot.root()).unwrap() else {
            panic!("root should be an array");
        };

        let Some(TraceValue::Omitted(omitted_arg)) = snapshot.value(items[0]) else {
            panic!("first item should be omitted");
        };
        assert_eq!(omitted_arg.reason, TraceOmissionReason::OmittedArgument);

        let Some(TraceValue::Omitted(host_owned)) = snapshot.value(items[1]) else {
            panic!("second item should be omitted");
        };
        assert_eq!(host_owned.reason, TraceOmissionReason::HostOwnedValue);
    }

    #[tokio::test]
    async fn trace_heap_snapshots_a_media_instance() {
        let heap = BexHeap::new(Vec::new());
        let manager = HeapPermitManager::new();
        let mut permit = manager
            .new_permit(EmptyRoots {
                tlab: Tlab::new(Arc::clone(&heap)),
            })
            .await
            .acquire()
            .await;
        let media = MediaValue::from_base64(
            ConcreteMediaKind::Image,
            "aW1hZ2UtYnl0ZXM=".into(),
            Some("image/png"),
        );
        // A media value is an instance of a class whose fields hold it.
        let field = |name: &str| bex_vm_types::ClassField {
            name: name.into(),
            field_type: baml_type::RuntimeTy::Null,
            field_template: baml_type::TyTemplate::Null,
            description: None,
            alias: None,
            docstring: None,
            other: indexmap::IndexMap::new(),
            skip: false,
            stream_done: false,
            must_exist: false,
            runtime_type: None,
            json_fallback: false,
            json_flatten: false,
            json_rename: None,
            json_omit_null: false,
            redact: false,
            tags: Vec::new(),
        };
        let class = bex_vm_types::Class {
            media: Some(baml_type::MediaKind::Image),
            is_panic: false,
            declared_crossing: baml_type::ClassCrossing::Media(ConcreteMediaKind::Image),
            path: bex_vm_types::types::LocalName::new(Vec::new(), baml_type::Name::new("Image")),
            body: bex_vm_types::ClassBody::Fields(
                ["_url", "_bytes", "_base64", "_mime_type", "_name"]
                    .into_iter()
                    .map(field)
                    .collect(),
            ),
            description: None,
            alias: None,
            docstring: None,
            other: indexmap::IndexMap::default(),
            type_tag: baml_type::typetag::TypeTag::from_i64(300),
            stream_done: false,
            cleanup: None,
            methods: indexmap::IndexMap::new(),
            generic_param_count: 0,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            redact: false,
            tags: Vec::new(),
        };
        let names = bex_vm::package_baml::media::field_names(&class);
        let class = permit.tlab_mut().alloc(Object::Class(Box::new(class)));
        let fields = bex_vm::package_baml::media::media_fields(
            &names,
            &media,
            bex_heap::HeapPermit::holder_mut(&mut permit),
        );
        let media_ptr = permit.tlab_mut().alloc_instance(class, fields);
        let trace_heap = TraceHeap::new();

        let handle =
            trace_heap.copy_value_from_bex_heap(&heap, permit.proof(), Value::object(media_ptr));
        let snapshot = trace_heap.release(handle).expect("snapshot retained");

        let Some(TraceValue::Media(media)) = snapshot.value(snapshot.root()) else {
            panic!("root should be media");
        };
        assert_eq!(media.kind, ConcreteMediaKind::Image);
        assert_eq!(media.mime_type.as_deref(), Some("image/png"));
        assert_eq!(
            media.content,
            TraceMediaContent::Base64 {
                base64: "aW1hZ2UtYnl0ZXM=".to_string(),
                name: None,
            }
        );
    }

    #[tokio::test]
    async fn trace_heap_omits_cyclic_back_edges() {
        let heap = BexHeap::new(Vec::new());
        let manager = HeapPermitManager::new();
        let mut permit = manager
            .new_permit(EmptyRoots {
                tlab: Tlab::new(Arc::clone(&heap)),
            })
            .await
            .acquire()
            .await;
        let array_ptr = permit
            .tlab_mut()
            .alloc_array(bex_vm_types::RealizedTy::unknown(), vec![]);
        unsafe {
            *array_ptr.get_mut() = Object::Array(bex_vm_types::types::Array::new(
                bex_vm_types::RealizedTy::unknown(),
                vec![Value::int(1), Value::object(array_ptr)],
            ));
        }
        let trace_heap = TraceHeap::new();

        let handle =
            trace_heap.copy_value_from_bex_heap(&heap, permit.proof(), Value::object(array_ptr));
        let snapshot = trace_heap.release(handle).expect("snapshot retained");

        let Some(TraceValue::Array(items)) = snapshot.value(snapshot.root()) else {
            panic!("root should be an array");
        };
        assert_eq!(items.len(), 2);
        assert_eq!(snapshot.value(items[0]), Some(&TraceValue::Int(1)));
        let Some(TraceValue::Omitted(cycle)) = snapshot.value(items[1]) else {
            panic!("cycle back-edge should be omitted");
        };
        assert_eq!(cycle.reason, TraceOmissionReason::CyclicReference);
    }

    /// A container reached twice through *sibling* edges is shared, not
    /// cyclic. The cycle tracker must unwind after each visit in every build
    /// mode: if the unwind were debug-only, the second visit would be
    /// reported as `CyclicReference`, corrupting structured log values.
    #[tokio::test]
    async fn trace_heap_shared_sibling_containers_are_not_cyclic() {
        let heap = BexHeap::new(Vec::new());
        let manager = HeapPermitManager::new();
        let mut permit = manager
            .new_permit(EmptyRoots {
                tlab: Tlab::new(Arc::clone(&heap)),
            })
            .await
            .acquire()
            .await;
        let shared = permit.tlab_mut().alloc_array(
            bex_vm_types::RealizedTy::unknown(),
            vec![Value::int(7), Value::int(8)],
        );
        let outer = permit.tlab_mut().alloc_array(
            bex_vm_types::RealizedTy::unknown(),
            vec![Value::object(shared), Value::object(shared)],
        );
        let trace_heap = TraceHeap::new();
        let handle =
            trace_heap.copy_value_from_bex_heap(&heap, permit.proof(), Value::object(outer));
        let snapshot = trace_heap.release(handle).expect("snapshot retained");
        let Some(TraceValue::Array(items)) = snapshot.value(snapshot.root()) else {
            panic!("root should be an array");
        };
        assert_eq!(items.len(), 2);
        for item in items {
            let Some(TraceValue::Array(inner)) = snapshot.value(*item) else {
                panic!(
                    "shared sibling must be copied, not omitted: {:?}",
                    snapshot.value(*item)
                );
            };
            assert_eq!(inner.len(), 2);
        }
    }
}
