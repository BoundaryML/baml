//! Heap traversal stays in the VM. Frozen graphs contain only owned leaves and
//! snapshot-local indexes. Locks sample containers independently, not atomically.
use std::borrow::Cow;

use bex_vm_types::{
    Field, HeapPtr, InstanceRef, MediaContent, MediaValue, Object, TypeHead, Value, ValueKind,
};
use btel_snapshot::{
    Builder, Carried, Description, Leaves, Limit, MediaSource, ObjectId, OwnedType,
    RedactionReason, Reserved, Shaper, Snapshot, SnapshotObject, SnapshotRoot, SnapshotValue,
    TypeIdentity,
};
use rustc_hash::FxHashMap;
use smallvec::SmallVec;

use super::{definitions, network::NetworkPayload};

#[derive(Clone, Copy)]
pub(super) enum Input<'a> {
    Value(Value),
    FunctionArgs(&'a [Value]),
    /// Built from Rust values; no heap is involved.
    Network(&'a NetworkPayload<'a>),
    /// A generic call's type arguments by parameter name: `map<string, Type>`.
    /// Types hold no heap values.
    TypeArgs(&'a [(&'a str, &'a bex_vm_types::RealizedTy)]),
}
#[derive(Default)]
pub(super) struct Scratch {
    // Heap addresses are construction-only. Leaf entries reuse storage, not identity.
    seen: FxHashMap<HeapPtr, SnapshotValue>,
    rust_seen: FxHashMap<usize, ObjectId>,
    /// Objects named already, whose content is still to be captured.
    work: Vec<(Reserved, HeapPtr, usize)>,
    shaper: Shaper,
    /// The definition groups this VM thread's captures have carried. Its
    /// records reach the processor in the order it writes them, across OS
    /// threads too (a producer seals before the thread suspends), so a group
    /// it carried is stored before any later capture of its names it. A
    /// writer that loses a capture makes it carry its groups again.
    carried: Carried,
    /// Text replaced wherever a captured string, map key or media URL quotes
    /// it, longest first. Empty except while a network span's error is
    /// captured: it must not quote the request's raw URL. The heap value is
    /// never changed.
    pub(super) rewrites: Vec<(String, String)>,
}
impl Scratch {
    /// The capturing thread's shaping scratch, for captures built outside
    /// [`Self::capture`].
    #[cfg(all(not(test), not(target_arch = "wasm32")))]
    pub(super) fn shaper(&mut self) -> &mut Shaper {
        &mut self.shaper
    }
    /// The one object a piece of runtime state captures as, keyed by the
    /// identity of what it shares: made by `make` the first time it is met.
    fn rust_object(
        &mut self,
        leaves: &mut Leaves<'_>,
        identity: usize,
        make: impl FnOnce(&mut Leaves<'_>, &[(String, String)]) -> SnapshotObject,
    ) -> Option<ObjectId> {
        if let Some(id) = self.rust_seen.get(&identity) {
            return Some(*id);
        }
        let object = make(leaves, &self.rewrites);
        let id = leaves.object(object)?;
        self.rust_seen.insert(identity, id);
        Some(id)
    }

    /// [`Self::add`] for an instance field, which may be a raw float.
    fn add_field(&mut self, leaves: &mut Leaves<'_>, field: Field, depth: usize) -> SnapshotValue {
        match field {
            Field::Value(value) => self.add(leaves, value, depth),
            Field::Float(_) if past_depth(leaves, depth) => SnapshotValue::Truncated(Limit::Depth),
            Field::Float(float) => SnapshotValue::Float(float),
            Field::Int(_) if past_depth(leaves, depth) => SnapshotValue::Truncated(Limit::Depth),
            Field::Int(int) => SnapshotValue::Int(int),
        }
    }

    /// The value as the capture holds it. An object gets its identity here
    /// and its content later, so that what it holds can name it.
    fn add(&mut self, leaves: &mut Leaves<'_>, value: Value, depth: usize) -> SnapshotValue {
        if let Some(ptr) = value.as_object_ptr() {
            if let Some(value) = self.seen.get(&ptr) {
                return *value;
            }
        }
        if past_depth(leaves, depth) {
            return SnapshotValue::Truncated(Limit::Depth);
        }
        let ptr = match value.kind() {
            ValueKind::Null => return SnapshotValue::Null,
            ValueKind::OmittedArg => return SnapshotValue::OmittedArg,
            ValueKind::Int(v) => return SnapshotValue::Int(v),
            ValueKind::Bool(v) => return SnapshotValue::Bool(v),
            ValueKind::Float(v) => return SnapshotValue::Float(v),
            ValueKind::Object(ptr) => ptr,
        };
        // SAFETY: capture holds the heap permit and never allocates in the VM heap.
        let result = match unsafe { ptr.get() } {
            // Boxes are an execution detail, not snapshot identity. No work item
            // or memo-table entry for floats, even when every source box differs.
            Object::Float(v) => return SnapshotValue::Float(*v),
            Object::Int(v) => return SnapshotValue::Int(*v),
            Object::String(s) => leaves.string_value(&rewritten(&self.rewrites, s)),
            Object::Bigint(n) => leaves.bigint(n),
            Object::Type(value) => {
                SnapshotValue::Type(described(leaves, &mut self.carried, &value.ty))
            }
            Object::Variant(v) => {
                let declaration = match self.add(leaves, Value::object(v.enm), depth + 1) {
                    SnapshotValue::Object(id) => id,
                    SnapshotValue::Truncated(reason) => return SnapshotValue::Truncated(reason),
                    _ => unreachable!("enum declaration is an object"),
                };
                // SAFETY: enum declaration lives under the same heap permit.
                let Object::Enum(enm) = (unsafe { v.enm.get() }) else {
                    unreachable!("variant enum")
                };
                match leaves.label(&enm.variants[v.index].name.as_str().into()) {
                    Some(name) => SnapshotValue::Enum {
                        declaration,
                        variant: u32::try_from(v.index).expect("enum variant index"),
                        name,
                    },
                    None => SnapshotValue::Truncated(Limit::Bytes),
                }
            }
            // A class declared redacted is withheld whole, whether its
            // instance holds fields or runtime state: nothing of the instance
            // enters the capture, which records only that it was.
            Object::Instance | Object::RustInstance(_)
                // SAFETY: the instance and its class live under the same heap
                // permit.
                if unsafe { Object::class_instance_at(ptr) }.is_some_and(|(class, _)| {
                    matches!(unsafe { class.get() }, Object::Class(class) if class.redact)
                }) =>
            {
                SnapshotValue::Redacted(RedactionReason::Declared)
            }
            // Media is captured by content, as one object: not as the
            // instance whose fields hold it.
            // SAFETY: the instance lives under the same heap permit.
            Object::Instance
                if unsafe { InstanceRef::of(ptr) }
                    .and_then(crate::package_baml::media::read_media)
                    .is_some() =>
            {
                // SAFETY: as the guard.
                let value = unsafe { InstanceRef::of(ptr) }
                    .and_then(crate::package_baml::media::read_media)
                    .expect("the guard read media");
                let object = media(leaves, &self.rewrites, &value);
                match leaves.object(object) {
                    Some(id) => SnapshotValue::Object(id),
                    None => return SnapshotValue::Truncated(Limit::Objects),
                }
            }
            // Media held as runtime state is captured the same way: one
            // object per media value, however many instances share it.
            Object::RustInstance(bex_vm_types::RustInstance {
                payload:
                    bex_vm_types::RustPayload::Image(value)
                    | bex_vm_types::RustPayload::Audio(value)
                    | bex_vm_types::RustPayload::Pdf(value)
                    | bex_vm_types::RustPayload::Video(value),
                ..
            }) => {
                let identity = std::sync::Arc::as_ptr(value).cast::<()>() as usize;
                match self.rust_object(leaves, identity, |leaves, rewrites| {
                    media(leaves, rewrites, value)
                }) {
                    Some(id) => SnapshotValue::Object(id),
                    None => return SnapshotValue::Truncated(Limit::Objects),
                }
            }
            _ => {
                let Some(slot) = leaves.reserve() else {
                    return SnapshotValue::Truncated(Limit::Objects);
                };
                let value = SnapshotValue::Object(slot.id());
                self.work.push((slot, ptr, depth));
                value
            }
        };
        self.seen.insert(ptr, result);
        result
    }
    /// SAFETY: source values are live under the caller's heap permit throughout.
    /// No collection, VM allocation, user code, future polling or I/O occurs here.
    pub(super) unsafe fn capture(&mut self, mut b: Builder, input: Input<'_>) -> Snapshot {
        self.seen.clear();
        self.rust_seen.clear();
        self.work.clear();
        self.carried.begin();
        let root = match input {
            Input::FunctionArgs(args) => {
                b.arguments(args.iter(), |leaves, value| self.add(leaves, *value, 0))
            }
            Input::Value(value) => SnapshotRoot::Value(self.add(&mut b.leaves(), value, 0)),
            // Built from Rust values: nothing is queued.
            Input::Network(payload) => SnapshotRoot::Value(network(&mut b, payload)),
            Input::TypeArgs(args) => {
                SnapshotRoot::Value(type_args(&mut b, &mut self.carried, args))
            }
        };
        while let Some((slot, ptr, depth)) = self.work.pop() {
            // SAFETY: inherited heap permit, never relinquished during traversal.
            let object = match unsafe { ptr.get() } {
                Object::Uint8Array(data) => b.bytes(&data.lock()),
                Object::Array(data) => {
                    let element_type =
                        described(&mut b.leaves(), &mut self.carried, &data.element_ty);
                    let data = data.lock();
                    b.list(element_type, data.iter(), |leaves, value| {
                        self.add(leaves, *value, depth + 1)
                    })
                }
                Object::Tuple(tuple) => {
                    let element_types: SmallVec<[(OwnedType, bool); 4]> = {
                        let mut leaves = b.leaves();
                        tuple
                            .element_tys
                            .iter()
                            .map(|ty| owned_type(&mut leaves, &mut self.carried, ty))
                            .collect()
                    };
                    b.described_tuple(element_types, tuple.slot_values(), |leaves, value| {
                        self.add(leaves, value, depth + 1)
                    })
                }
                Object::Map(data) => {
                    let key_type = described(&mut b.leaves(), &mut self.carried, &data.key_ty);
                    let value_type = described(&mut b.leaves(), &mut self.carried, &data.value_ty);
                    let data = data.lock();
                    b.map(key_type, value_type, data.iter(), |leaves, (key, value)| {
                        (
                            self.add(leaves, *key, depth + 1),
                            self.add(leaves, *value, depth + 1),
                        )
                    })
                }
                Object::Instance => {
                    // SAFETY: the instance lives under the same heap permit.
                    let instance = unsafe { InstanceRef::of(ptr) }.expect("an instance pointer");
                    let class = Value::object(instance.class());
                    match self.add(&mut b.leaves(), class, depth + 1) {
                        SnapshotValue::Object(declaration) => {
                            let class = instance.class_object();
                            // A generic instance's type arguments; most have none.
                            let type_arguments: SmallVec<[(OwnedType, bool); 2]> =
                                if instance.type_args().is_empty() {
                                    SmallVec::new()
                                } else {
                                    let mut leaves = b.leaves();
                                    instance
                                        .type_args()
                                        .iter()
                                        .map(|ty| owned_type(&mut leaves, &mut self.carried, ty))
                                        .collect()
                                };
                            b.described_instance(
                                declaration,
                                type_arguments,
                                (0..instance.field_len()).zip(class.instance_fields()),
                                |leaves, (at, field)| {
                                    // A field declared redacted is withheld,
                                    // its value never visited.
                                    let value = if field.redact {
                                        SnapshotValue::Redacted(RedactionReason::Declared)
                                    } else {
                                        self.add_field(leaves, instance.load(at), depth + 1)
                                    };
                                    (field.name.as_str().into(), value)
                                },
                            )
                        }
                        SnapshotValue::Truncated(reason) => SnapshotObject::Truncated(reason),
                        _ => unreachable!("class declaration is an object"),
                    }
                }
                // Its declaration and type arguments, with no fields; the
                // payload records nothing a reader could use.
                Object::RustInstance(instance) => {
                    let class = Value::object(instance.class);
                    match self.add(&mut b.leaves(), class, depth + 1) {
                        SnapshotValue::Object(declaration) => {
                            match &instance.payload {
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
                                | bex_vm_types::RustPayload::TlsKeys(_)
                                | bex_vm_types::RustPayload::HostValue(_)
                                | bex_vm_types::RustPayload::Image(_)
                                | bex_vm_types::RustPayload::Audio(_)
                                | bex_vm_types::RustPayload::Pdf(_)
                                | bex_vm_types::RustPayload::Video(_)
                                | bex_vm_types::RustPayload::Prompt(_) => {}
                            }
                            let type_arguments: SmallVec<[(OwnedType, bool); 2]> =
                                if instance.class_type_args.is_empty() {
                                    SmallVec::new()
                                } else {
                                    let mut leaves = b.leaves();
                                    instance
                                        .class_type_args
                                        .iter()
                                        .map(|ty| owned_type(&mut leaves, &mut self.carried, ty))
                                        .collect()
                                };
                            b.described_instance(
                                declaration,
                                type_arguments,
                                std::iter::empty(),
                                |_, never: std::convert::Infallible| match never {},
                            )
                        }
                        SnapshotValue::Truncated(reason) => SnapshotObject::Truncated(reason),
                        _ => unreachable!("class declaration is an object"),
                    }
                }
                Object::Class(class) => {
                    // SAFETY: inherited heap permit; the cell is the class's.
                    let definition =
                        unsafe { definitions::in_cell(ptr, &class.telemetry_definition) };
                    let definition = b.define(definition, &mut self.carried);
                    b.declaration(&class.name(), class.type_tag, false, Some(definition))
                }
                Object::Enum(enm) => {
                    // SAFETY: inherited heap permit; the cell is the enum's.
                    let definition =
                        unsafe { definitions::in_cell(ptr, &enm.telemetry_definition) };
                    let definition = b.define(definition, &mut self.carried);
                    b.declaration(&enm.name(), enm.type_tag, true, Some(definition))
                }
                Object::Cell(cell) => {
                    SnapshotObject::Cell(self.add(&mut b.leaves(), cell.load(), depth + 1))
                }
                Object::Function(f) => SnapshotObject::Descriptive {
                    kind: Description::Function,
                    name: b.leaves().label(&f.name().as_str().into()),
                },
                Object::Closure(_) => describe(Description::Closure),
                Object::BoundMethod(_) => describe(Description::BoundMethod),
                Object::GenericFunction(_) => describe(Description::GenericFunction),
                Object::HostClosure(_) => describe(Description::HostFunction),
                Object::Future(_) => describe(Description::Future),
                Object::Package(_) => describe(Description::Package),
                Object::Interface(_) => describe(Description::Interface),
                Object::ImplRule(_) => describe(Description::Implementation),
                Object::TypeAlias(_) => describe(Description::TypeAlias),
                Object::Tombstone => Object::tombstone_reached(),
                #[cfg(feature = "heap_debug")]
                Object::Sentinel(_) => describe(Description::Sentinel),
                Object::Float(_)
                | Object::Int(_)
                | Object::String(_)
                | Object::Bigint(_)
                | Object::Type(_)
                | Object::Variant(_) => unreachable!("inline value queued as object"),
            };
            b.fill(slot, object);
        }
        self.seen.clear();
        self.rust_seen.clear();
        self.work.clear();
        b.finish(root, &mut self.shaper)
    }
}
/// What `text` reads as once every rewrite it quotes is applied.
fn rewritten<'a>(
    rewrites: &[(String, String)],
    text: &'a bex_str::BexStr,
) -> Cow<'a, bex_str::BexStr> {
    let mut rewritten: Option<String> = None;
    for (from, to) in rewrites {
        let current = rewritten.as_deref().unwrap_or(text.as_str());
        if current.contains(from.as_str()) {
            rewritten = Some(current.replace(from.as_str(), to));
        }
    }
    rewritten.map_or(Cow::Borrowed(text), |text| Cow::Owned(text.into()))
}
/// A traced request's payload. Every string, a body included, is capped at
/// `BODY_CAPTURE_MAX_BYTES`; a longer one is recorded as truncated.
fn network(b: &mut Builder, payload: &NetworkPayload<'_>) -> SnapshotValue {
    match *payload {
        NetworkPayload::Request {
            method,
            url,
            headers,
            body,
        } => {
            let headers = string_map(b, headers);
            let mut fields = vec![
                ("method", text(&mut b.leaves(), method)),
                ("url", text(&mut b.leaves(), url)),
                ("headers", headers),
            ];
            if let Some(body) = body {
                fields.push(("body", self::body(b, body)));
            }
            let request = map(b, OwnedType::Unknown, &fields);
            map(b, OwnedType::Unknown, &[("request", request)])
        }
        NetworkPayload::Connection { status, headers } => {
            let headers = string_map(b, headers);
            let status = SnapshotValue::Int(i64::from(status));
            map(
                b,
                OwnedType::Unknown,
                &[("status", status), ("headers", headers)],
            )
        }
        NetworkPayload::Error { message, timeout } => {
            let message = text(&mut b.leaves(), message);
            let kind = text(
                &mut b.leaves(),
                if timeout {
                    "baml.errors.Timeout"
                } else {
                    "baml.errors.Io"
                },
            );
            let error = map(
                b,
                OwnedType::Unknown,
                &[("message", message), ("type", kind)],
            );
            map(b, OwnedType::Unknown, &[("error", error)])
        }
        NetworkPayload::Body(bytes) => body(b, bytes),
        NetworkPayload::SseEvent { event, data, id } => {
            let mut leaves = b.leaves();
            let fields = [
                (
                    "event",
                    event.map_or(SnapshotValue::Null, |event| text(&mut leaves, event)),
                ),
                ("data", text(&mut leaves, data)),
                (
                    "id",
                    id.map_or(SnapshotValue::Null, |id| text(&mut leaves, id)),
                ),
            ];
            map(b, OwnedType::Unknown, &fields)
        }
    }
}
fn type_args(
    b: &mut Builder,
    carried: &mut Carried,
    args: &[(&str, &bex_vm_types::RealizedTy)],
) -> SnapshotValue {
    let fields = args
        .iter()
        .map(|(name, ty)| {
            (
                *name,
                SnapshotValue::Type(described(&mut b.leaves(), carried, ty)),
            )
        })
        .collect::<SmallVec<[_; 4]>>();
    map(b, OwnedType::Type, &fields)
}
fn text(leaves: &mut Leaves<'_>, text: &str) -> SnapshotValue {
    if text.len() > btel_settings::network::BODY_CAPTURE_MAX_BYTES {
        return SnapshotValue::Truncated(Limit::Bytes);
    }
    leaves.string_value(&text.into())
}
fn body(b: &mut Builder, body: &[u8]) -> SnapshotValue {
    if body.len() > btel_settings::network::BODY_CAPTURE_MAX_BYTES {
        return SnapshotValue::Truncated(Limit::Bytes);
    }
    if let Ok(body) = std::str::from_utf8(body) {
        return text(&mut b.leaves(), body);
    }
    let bytes = b.bytes(body);
    object(b, bytes)
}
fn string_map(b: &mut Builder, entries: &[(String, String)]) -> SnapshotValue {
    let key_type = b.leaves().ty(OwnedType::string());
    let value_type = b.leaves().ty(OwnedType::string());
    let map = b.map(
        key_type,
        value_type,
        entries.iter(),
        |leaves, (key, value)| (text(leaves, key), text(leaves, value)),
    );
    object(b, map)
}
/// A string-keyed map of values already built.
fn map(b: &mut Builder, value_type: OwnedType, fields: &[(&str, SnapshotValue)]) -> SnapshotValue {
    let key_type = b.leaves().ty(OwnedType::string());
    let value_type = b.leaves().ty(value_type);
    let map = b.map(
        key_type,
        value_type,
        fields.iter(),
        |leaves, (key, value)| (text(leaves, key), *value),
    );
    object(b, map)
}
fn object(b: &mut Builder, object: SnapshotObject) -> SnapshotValue {
    b.leaves().object(object).map_or(
        SnapshotValue::Truncated(Limit::Objects),
        SnapshotValue::Object,
    )
}
/// Preserve immutable type metadata; replace every VM type head with owned
/// identity. Must run under the capture's heap permit. Also whether a head
/// names a recorded definition.
fn owned_type(
    leaves: &mut Leaves<'_>,
    carried: &mut Carried,
    ty: &bex_vm_types::RealizedTy,
) -> (OwnedType, bool) {
    let mut defined = false;
    // SAFETY: the capture holds the heap permit.
    let ty = unsafe { definitions::recorded_realized(ty) };
    let ty = ty.map_heads(&mut |head| {
        let identity = identity(leaves, carried, head);
        defined |= matches!(identity, TypeIdentity::Defined(_));
        identity
    });
    (ty, defined)
}
/// A type of the capture, as [`owned_type`] owns it.
fn described(
    leaves: &mut Leaves<'_>,
    carried: &mut Carried,
    ty: &bex_vm_types::RealizedTy,
) -> btel_snapshot::TypeId {
    let (ty, defined) = owned_type(leaves, carried, ty);
    leaves.described(ty, defined)
}
/// A class or enum head is its recorded definition, by group and position
/// alone: the definition holds its name. Any other head is its tag and name.
fn identity(leaves: &mut Leaves<'_>, carried: &mut Carried, head: &TypeHead) -> TypeIdentity {
    if head.is_resolved() {
        // SAFETY: capture holds the heap permit, and a resolved head points
        // at its live declaration.
        if let Some(definition) = unsafe { definitions::of(head.ptr()) } {
            return TypeIdentity::Defined(leaves.define(definition, carried));
        }
    }
    match head.tagged_name() {
        Some(name) => TypeIdentity::Resolved(name),
        None => TypeIdentity::Unresolved(head.tag()),
    }
}
/// A media value as the runtime holds it: its kind, MIME type and source, and
/// loaded content as base64 text shared by handle. Fetches nothing. A part
/// past the byte limit truncates the whole object.
fn media(
    leaves: &mut Leaves<'_>,
    rewrites: &[(String, String)],
    value: &MediaValue,
) -> SnapshotObject {
    let Ok(mime_type) = value.read_mime_type(|mime| {
        mime.map(|mime| leaves.label(&mime.into()).ok_or(()))
            .transpose()
    }) else {
        return SnapshotObject::Truncated(Limit::Bytes);
    };
    let source = value.read_content(|content| {
        let loaded = |leaves: &mut Leaves<'_>, data: Option<&bex_str::BexStr>| match data {
            Some(data) => leaves.string(data).map(Some),
            None => Some(None),
        };
        Some(match content {
            MediaContent::Url { url, base64_data } => MediaSource::Url {
                url: leaves.label(&rewritten(rewrites, &url.as_str().into()))?,
                data: loaded(leaves, base64_data.as_ref())?,
            },
            // Content read from a file. Its name is all that is left of the
            // path, and the content is always there.
            MediaContent::Base64 {
                base64_data,
                name: Some(name),
            } => MediaSource::File {
                path: leaves.label(&name.as_str().into())?,
                data: Some(leaves.string(base64_data)?),
            },
            MediaContent::Base64 {
                base64_data,
                name: None,
            } => MediaSource::Base64 {
                data: leaves.string(base64_data)?,
            },
        })
    });
    match source {
        Some(source) => SnapshotObject::Media {
            kind: value.kind,
            mime_type,
            source,
        },
        None => SnapshotObject::Truncated(Limit::Bytes),
    }
}
fn describe(kind: Description) -> SnapshotObject {
    SnapshotObject::Descriptive { kind, name: None }
}
/// Whether a value at `depth` lies past the capture's depth limit.
fn past_depth(leaves: &Leaves<'_>, depth: usize) -> bool {
    leaves.limits().max_depth.is_some_and(|max| depth > max)
}

/// A network or type-argument snapshot as JSON, to compare shapes in tests:
/// bytes become an array of numbers, a truncated value names its limit, a
/// type is `"type: <type>"`.
#[cfg(test)]
pub(super) fn json(snapshot: &Snapshot, value: SnapshotValue) -> serde_json::Value {
    match value {
        SnapshotValue::Null => serde_json::Value::Null,
        SnapshotValue::Int(value) => value.into(),
        SnapshotValue::String(id) => snapshot.string(id).as_str().into(),
        SnapshotValue::Truncated(limit) => format!("truncated: {limit:?}").into(),
        SnapshotValue::Type(id) => format!("type: {}", snapshot.ty(id)).into(),
        SnapshotValue::Object(id) => match snapshot.object(id) {
            SnapshotObject::Map { entries, .. } => snapshot
                .entries(*entries)
                .iter()
                .map(|entry| {
                    (
                        json(snapshot, entry.key).as_str().unwrap().to_owned(),
                        json(snapshot, entry.value),
                    )
                })
                .collect::<serde_json::Map<_, _>>()
                .into(),
            SnapshotObject::Uint8Array { data } => snapshot.bytes(*data).into(),
            object => panic!("not a network snapshot object: {object:?}"),
        },
        value => panic!("not a network snapshot value: {value:?}"),
    }
}
#[cfg(test)]
mod tests {
    use btel_snapshot::{SnapshotObject as Obj, SnapshotValue as Val};

    use super::*;
    fn captured_object(snapshot: &Snapshot, value: Val) -> &Obj {
        let Val::Object(id) = value else {
            panic!("expected object, got {value:?}")
        };
        snapshot.object(id)
    }
    use std::sync::Arc;

    use bex_vm_types::RealizedTy;
    fn ty() -> RealizedTy {
        RealizedTy::Null
    }

    /// An instance of a bare `@@rust_type` class around `payload`.
    fn foreign_instance(
        vm: &mut crate::BexVm,
        payload: Arc<dyn bex_vm_types::BexRustData>,
    ) -> Value {
        let class = vm.tlab.alloc(Object::Class(Box::new(bex_vm_types::Class {
            media: None,
            declared_crossing: baml_type::ClassCrossing::Opaque,
            path: bex_vm_types::types::LocalName::new(Vec::new(), baml_type::Name::new("Opaque")),
            body: bex_vm_types::ClassBody::RustType(baml_base::RustPayloadKind::Foreign),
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
        })));
        vm.alloc_rust_instance(
            class,
            bex_vm_types::ThinVec::new(),
            bex_vm_types::RustPayload::Foreign(payload),
        )
    }

    /// A media value as the VM holds one: an instance of a class whose
    /// fields hold its content.
    fn media_instance(vm: &mut crate::BexVm, media: Arc<MediaValue>) -> Value {
        media_instance_of_class(vm, media, false)
    }

    /// A media instance whose class is declared redacted as `redact` says.
    fn media_instance_of_class(
        vm: &mut crate::BexVm,
        media: Arc<MediaValue>,
        redact: bool,
    ) -> Value {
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
        };
        let class = bex_vm_types::Class {
            declared_crossing: baml_type::ClassCrossing::Media(media.kind),
            media: Some(media.kind.into()),
            path: bex_vm_types::types::LocalName::new(Vec::new(), baml_type::Name::new("Media")),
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
            redact,
        };
        let names = crate::package_baml::media::field_names(&class);
        let class = vm.tlab.alloc(Object::Class(Box::new(class)));
        let fields = crate::package_baml::media::media_fields(&names, &media, vm);
        Value::object(vm.tlab.alloc_instance(class, fields))
    }

    fn capture(values: &[Value]) -> Snapshot {
        let pool = btel_snapshot::SnapshotPool::unbounded(btel_snapshot::Limits::default());
        // SAFETY: all test values remain live; fixtures do not collect during capture.
        unsafe {
            Scratch::default().capture(pool.try_acquire().unwrap(), Input::FunctionArgs(values))
        }
    }
    #[test]
    fn mutable_graph_cycles_aliases_and_bytes_survive_mutation_and_heap_teardown() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let bytes = vm.tlab.alloc_uint8array(vec![1, 2, 3]);
        let list = vm
            .tlab
            .alloc_array(ty(), vec![Value::object(bytes), Value::object(bytes)]);
        // SAFETY: fixture holds the live heap with no collection.
        let Object::Array(array) = (unsafe { list.get() }) else {
            unreachable!()
        };
        let scratch = bex_vm_types::AllocDebt::new();
        array.lock_mut(&scratch).push(Value::object(list));
        let snapshot = capture(&[Value::object(list)]);
        array.lock_mut(&scratch).clear();
        let Object::Uint8Array(data) = (unsafe { bytes.get() }) else {
            unreachable!()
        };
        data.lock_mut(&scratch).fill(7);
        // Captures are independent: the graph does not contribute any GC roots.
        unsafe { vm.heap.collect_garbage(&[]) };
        drop(vm);
        let root = snapshot.roots()[0];
        let Obj::List {
            items,
            original_len,
            ..
        } = captured_object(&snapshot, root)
        else {
            panic!()
        };
        assert_eq!(*original_len, 3);
        let children = snapshot.values(*items);
        assert_eq!(children[0], children[1]);
        assert_eq!(children[2], root);
        let Obj::Uint8Array { data, .. } = captured_object(&snapshot, children[0]) else {
            panic!()
        };
        assert_eq!(snapshot.bytes(*data), [1, 2, 3]);
    }
    #[test]
    fn scalar_kinds_strings_and_bigints() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let string = vm.tlab.alloc_string(bex_str::BexStr::concat(
            "a".repeat(1024).into(),
            "b".repeat(1024).into(),
        ));
        let big = vm.tlab.alloc_bigint(num_bigint::BigInt::from(123));
        let float = vm.tlab.float_value(2.5);
        let boxed_float = vm.tlab.float_value(f64::INFINITY);
        let snapshot = capture(&[
            Value::NULL,
            Value::OMITTED_ARG,
            Value::TRUE,
            Value::int(-3),
            Value::object(string),
            Value::object(big),
            float,
            boxed_float,
        ]);
        unsafe { vm.heap.collect_garbage(&[]) };
        drop(vm);
        let roots = snapshot.roots();
        assert!(matches!(roots[0], Val::Null));
        assert!(matches!(roots[1], Val::OmittedArg));
        assert!(matches!(roots[2], Val::Bool(true)));
        assert!(matches!(roots[3], Val::Int(-3)));
        let Val::String(string) = roots[4] else {
            panic!()
        };
        assert!(
            matches!(snapshot.string(string), bex_str::BexStr::Concat(_)),
            "capture retains the shared concat handle after content hashing"
        );
        assert!(matches!(roots[5], Val::Bigint(_)));
        assert!(matches!(roots[6], Val::Float(2.5)));
        // Inline and boxed floats capture alike.
        assert!(matches!(roots[7], Val::Float(f) if f == f64::INFINITY));
    }
    #[test]
    fn media_is_captured_by_content_without_retaining_sources() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        // Longer than the inline capacity, so the payload is heap-backed.
        let payload = bex_str::BexStr::from("iVBORw0K".repeat(64));
        let bex_str::BexStr::Flat(stored) = &payload else {
            panic!("expected a heap-backed payload, got {payload:?}")
        };
        let stored = Arc::clone(stored);
        let sources: [Arc<MediaValue>; 3] = [
            // Content that was read from a file: only its name is kept.
            MediaValue::from_file_content(
                baml_type::ConcreteMediaKind::Image,
                "/photos/2026/cat.png",
                payload.clone(),
                None,
            ),
            MediaValue::from_url(
                baml_type::ConcreteMediaKind::Pdf,
                "https://example.test/report.pdf",
                Some("application/pdf"),
            ),
            MediaValue::from_base64(
                baml_type::ConcreteMediaKind::Audio,
                payload.clone(),
                Some("audio/wav"),
            ),
        ];
        let instances: Vec<_> = sources
            .iter()
            .map(|source| media_instance(&mut vm, Arc::clone(source)))
            .collect();
        drop(sources);
        // One media instance named twice is one captured object.
        let values = [instances[0], instances[1], instances[2], instances[2]];
        let snapshot = capture(&values);
        unsafe { vm.heap.collect_garbage(&[]) };
        drop(vm);
        let roots = snapshot.roots();
        assert_eq!(roots[2], roots[3]);
        let media = |value| match captured_object(&snapshot, value) {
            Obj::Media {
                kind,
                mime_type,
                source,
            } => (
                *kind,
                mime_type.map(|id| snapshot.label(id).as_str()),
                *source,
            ),
            other => panic!("expected media, got {other:?}"),
        };
        let (
            kind,
            mime_type,
            MediaSource::File {
                path,
                data: Some(content),
            },
        ) = media(roots[0])
        else {
            panic!("expected named content")
        };
        assert_eq!(
            (kind, mime_type),
            (baml_type::ConcreteMediaKind::Image, Some("image/png"))
        );
        assert_eq!(snapshot.label(path).as_str(), "cat.png");
        assert_eq!(snapshot.string(content).as_str(), payload.as_str());
        let (kind, mime_type, MediaSource::Url { url, data: None }) = media(roots[1]) else {
            panic!("expected a URL without content")
        };
        assert_eq!(
            (kind, mime_type),
            (baml_type::ConcreteMediaKind::Pdf, Some("application/pdf"))
        );
        assert_eq!(
            snapshot.label(url).as_str(),
            "https://example.test/report.pdf"
        );
        let (kind, mime_type, MediaSource::Base64 { data }) = media(roots[2]) else {
            panic!("expected base64 content")
        };
        assert_eq!(
            (kind, mime_type),
            (baml_type::ConcreteMediaKind::Audio, Some("audio/wav"))
        );
        let bex_str::BexStr::Flat(captured) = snapshot.string(data) else {
            panic!("expected the payload's own handle")
        };
        assert!(Arc::ptr_eq(captured, &stored), "capture shares the payload");
    }
    #[test]
    fn concurrent_container_mutation_and_depth_limits_terminate() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let ptr = vm.tlab.alloc_array(ty(), vec![Value::int(1); 8]);
        // SAFETY: the fixture keeps the heap live and does not collect during capture.
        let Object::Array(array) = (unsafe { ptr.get() }) else {
            unreachable!()
        };
        let scratch = bex_vm_types::AllocDebt::new();
        std::thread::scope(|scope| {
            let writer = scope.spawn(|| {
                for i in 0..500 {
                    let mut a = array.lock_mut(&scratch);
                    a.clear();
                    a.resize(8, Value::int(i));
                }
            });
            for _ in 0..50 {
                let s = capture(&[Value::object(ptr)]);
                let Obj::List { items, .. } = captured_object(&s, s.roots()[0]) else {
                    panic!()
                };
                assert_eq!(s.values(*items).len(), 8);
            }
            writer.join().unwrap();
        });
        let pool = btel_snapshot::SnapshotPool::unbounded(btel_snapshot::Limits {
            max_depth: Some(0),
            ..Default::default()
        });
        let snapshot = unsafe {
            Scratch::default().capture(
                pool.try_acquire().unwrap(),
                Input::FunctionArgs(&[Value::object(ptr)]),
            )
        };
        // The list is at the depth limit, so what it holds is cut.
        let Obj::List { items, .. } = captured_object(&snapshot, snapshot.roots()[0]) else {
            panic!()
        };
        let items = snapshot.values(*items);
        assert_eq!(items.len(), 8);
        assert!(
            items
                .iter()
                .all(|item| *item == Val::Truncated(Limit::Depth))
        );
    }
    /// A raw float field is cut at the depth limit like any value there.
    #[test]
    fn a_raw_float_field_past_the_depth_limit_is_truncated() {
        let pool = btel_snapshot::SnapshotPool::unbounded(btel_snapshot::Limits {
            max_depth: Some(1),
            ..Default::default()
        });
        let mut builder = pool.try_acquire().unwrap();
        let mut leaves = builder.leaves();
        let mut scratch = Scratch::default();
        let float = Field::Float(0.5);
        assert_eq!(scratch.add_field(&mut leaves, float, 1), Val::Float(0.5));
        let past = scratch.add_field(&mut leaves, float, 2);
        assert_eq!(past, Val::Truncated(Limit::Depth));
    }
    #[test]
    fn a_value_too_large_to_hold_whole_is_captured_as_truncated() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let string =
            |vm: &mut crate::BexVm, length| Value::object(vm.tlab.alloc_string("s".repeat(length)));
        let bigint = |vm: &mut crate::BexVm, bits: u32| {
            Value::object(
                vm.tlab
                    .alloc_bigint(num_bigint::BigInt::from(1) << (bits - 1)),
            )
        };
        let bytes = |vm: &mut crate::BexVm, length| {
            Value::object(vm.tlab.alloc_uint8array(vec![7; length]))
        };
        let image = |vm: &mut crate::BexVm, length: usize| {
            let media = MediaValue::from_base64(
                baml_type::ConcreteMediaKind::Image,
                bex_str::BexStr::from("A".repeat(length)),
                None,
            );
            media_instance(vm, media)
        };
        // Each kind at the limit, then just over it.
        let values = [
            string(&mut vm, 64),
            string(&mut vm, 65),
            bigint(&mut vm, 64 * 8),
            bigint(&mut vm, 64 * 8 + 1),
            bytes(&mut vm, 64),
            bytes(&mut vm, 65),
            image(&mut vm, 64),
            image(&mut vm, 65),
        ];
        let pool = btel_snapshot::SnapshotPool::unbounded(btel_snapshot::Limits {
            max_leaf_bytes: 64,
            ..Default::default()
        });
        // SAFETY: the values stay live and nothing collects during capture.
        let snapshot = unsafe {
            Scratch::default().capture(pool.try_acquire().unwrap(), Input::FunctionArgs(&values))
        };
        drop(vm);
        let roots = snapshot.roots();
        assert!(matches!(roots[0], Val::String(_)));
        assert_eq!(roots[1], Val::Truncated(Limit::Bytes));
        assert!(matches!(roots[2], Val::Bigint(_)));
        assert_eq!(roots[3], Val::Truncated(Limit::Bytes));
        let Obj::Uint8Array { data } = captured_object(&snapshot, roots[4]) else {
            panic!("the bytes at the limit are held")
        };
        assert_eq!(snapshot.bytes(*data), [7; 64]);
        // The length stays; none of the content does.
        assert!(matches!(
            captured_object(&snapshot, roots[5]),
            Obj::Uint8ArrayTruncated { original_len: 65 }
        ));
        assert!(matches!(
            captured_object(&snapshot, roots[6]),
            Obj::Media { .. }
        ));
        assert!(matches!(
            captured_object(&snapshot, roots[7]),
            Obj::Truncated(Limit::Bytes)
        ));
    }
    #[test]
    fn maps_instances_and_variants_keep_identity_and_fields_after_gc() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let class_ptr = vm.tlab.alloc(Object::Class(Box::new(bex_vm_types::Class {
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            path: bex_vm_types::types::LocalName::new(
                Vec::new(),
                baml_type::Name::new("TestClass"),
            ),
            body: bex_vm_types::ClassBody::Fields(vec![
                bex_vm_types::ClassField {
                    name: "x".to_string(),
                    field_type: baml_type::RuntimeTy::Int,
                    field_template: baml_type::TyTemplate::from(baml_type::RealizedTy::Int),
                    must_exist: false,
                    stream_done: false,
                    description: None,
                    alias: None,
                    docstring: None,
                    other: indexmap::IndexMap::default(),
                    skip: false,
                    runtime_type: None,
                    json_fallback: false,
                    json_flatten: false,
                    json_rename: None,
                    json_omit_null: false,
                    redact: false,
                },
                bex_vm_types::ClassField {
                    name: "y".to_string(),
                    field_type: baml_type::RuntimeTy::Int,
                    field_template: baml_type::TyTemplate::from(baml_type::RealizedTy::Int),
                    must_exist: false,
                    stream_done: false,
                    description: None,
                    alias: None,
                    docstring: None,
                    other: indexmap::IndexMap::default(),
                    skip: false,
                    runtime_type: None,
                    json_fallback: false,
                    json_flatten: false,
                    json_rename: None,
                    json_omit_null: false,
                    redact: false,
                },
            ]),
            description: None,
            alias: None,
            docstring: None,
            other: indexmap::IndexMap::default(),
            type_tag: baml_type::typetag::TypeTag::from_i64(100),
            stream_done: false,
            cleanup: None,
            methods: indexmap::IndexMap::new(),
            generic_param_count: 1,
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            redact: false,
        })));
        let enum_ptr = vm.tlab.alloc(Object::Enum(Box::new(bex_vm_types::Enum {
            type_tag: baml_type::typetag::TypeTag::from_i64(200),
            path: bex_vm_types::types::LocalName::new(Vec::new(), baml_type::Name::new("Color")),
            variants: vec![
                bex_vm_types::EnumVariant {
                    name: "Red".to_string(),
                    description: None,
                    alias: None,
                    docstring: None,
                    other: indexmap::IndexMap::default(),
                    skip: false,
                    json_rename: None,
                },
                bex_vm_types::EnumVariant {
                    name: "Green".to_string(),
                    description: None,
                    alias: None,
                    docstring: None,
                    other: indexmap::IndexMap::default(),
                    skip: false,
                    json_rename: None,
                },
                bex_vm_types::EnumVariant {
                    name: "Blue".to_string(),
                    description: None,
                    alias: None,
                    docstring: None,
                    other: indexmap::IndexMap::default(),
                    skip: false,
                    json_rename: None,
                },
            ],
            description: None,
            alias: None,
            docstring: None,
            other: indexmap::IndexMap::default(),
            owner: bex_vm_types::types::Owner::anonymous(),
            telemetry_definition: bex_vm_types::DefinitionCell::default(),
            shared_variants: Box::default(),
        })));
        let instance = vm.tlab.alloc_instance_with_type_args(
            class_ptr,
            Box::new([RealizedTy::Class(
                bex_vm_types::TypeHead::new(class_ptr, baml_type::typetag::TypeTag::from_i64(100)),
                Box::new([]),
            )]),
            vec![Value::int(10), Value::int(20)],
        );
        let variant = vm.tlab.alloc_variant(enum_ptr, 1);
        let map = vm.tlab.alloc_map(
            ty(),
            ty(),
            indexmap::IndexMap::from([
                (bex_str::BexStr::from("instance"), Value::object(instance)),
                (bex_str::BexStr::from("enum"), Value::object(variant)),
            ]),
        );
        let snapshot = capture(&[Value::object(map)]);
        unsafe {
            let instance = InstanceRef::of(instance).unwrap();
            instance.store(0, Value::int(99)).unwrap();
            let Object::Map(map) = map.get() else {
                unreachable!()
            };
            map.lock_mut(&bex_vm_types::AllocDebt::new()).clear();
            vm.heap.collect_garbage(&[]);
        }
        drop(vm);
        let Obj::Map { entries, .. } = captured_object(&snapshot, snapshot.roots()[0]) else {
            panic!()
        };
        let entries = snapshot.entries(*entries);
        assert_eq!(entries.len(), 2);
        assert_eq!(json(&snapshot, entries[0].key), "instance");
        let Obj::Instance {
            declaration,
            fields,
            type_arguments,
            ..
        } = captured_object(&snapshot, entries[0].value)
        else {
            panic!()
        };
        let Some(baml_type::RealizedTy::Class(head, ..)) =
            snapshot.type_arguments(*type_arguments).next()
        else {
            panic!("lost class type argument");
        };
        // A class names its recorded definition, which the capture carries:
        // collecting the class loses neither.
        let btel_snapshot::TypeIdentity::Defined(definition) = head else {
            panic!("a class type argument names its definition: {head:?}");
        };
        let Obj::Declaration {
            name,
            tag,
            is_enum: false,
        } = snapshot.object(*declaration)
        else {
            panic!()
        };
        assert_eq!(snapshot.name(*name).item_name().as_str(), "TestClass");
        assert_eq!(*tag, baml_type::typetag::TypeTag::from_i64(100));
        assert_eq!(snapshot.definition(*name), Some(*definition));
        // The capture is its thread's first to name the class: it carries
        // the group.
        assert!(snapshot.blobs().any(|blob| blob.id() == definition.group));
        let fields = snapshot.fields(*fields);
        assert_eq!(fields[0].key.as_str(), "x");
        assert!(matches!(fields[0].value, Val::Int(10)));
        let Val::Enum {
            declaration,
            variant: index,
            name,
        } = entries[1].value
        else {
            panic!()
        };
        assert_eq!(index, 1);
        assert_eq!(snapshot.label(name).as_str(), "Green");
        assert!(matches!(
            snapshot.object(declaration),
            Obj::Declaration { is_enum: true, .. }
        ));
    }
    /// A class whose fields are each a string, redacted as `fields` says,
    /// and the class as `redact` says.
    fn class(vm: &mut crate::BexVm, name: &str, fields: &[(&str, bool)], redact: bool) -> HeapPtr {
        let fields = fields
            .iter()
            .map(|&(name, redact)| bex_vm_types::ClassField {
                name: name.to_string(),
                field_type: baml_type::RuntimeTy::String,
                field_template: baml_type::TyTemplate::from(baml_type::RealizedTy::String),
                must_exist: false,
                stream_done: false,
                description: None,
                alias: None,
                docstring: None,
                other: indexmap::IndexMap::default(),
                skip: false,
                json_rename: None,
                json_flatten: false,
                json_fallback: false,
                json_omit_null: false,
                runtime_type: None,
                redact,
            })
            .collect();
        vm.tlab.alloc(Object::Class(Box::new(bex_vm_types::Class {
            declared_crossing: baml_type::ClassCrossing::Fields,
            media: None,
            path: bex_vm_types::types::LocalName::new(Vec::new(), baml_type::Name::new(name)),
            body: bex_vm_types::ClassBody::Fields(fields),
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
            redact,
        })))
    }
    #[test]
    fn declared_redactions_withhold_the_value_and_everything_it_holds() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let text = |vm: &mut crate::BexVm, text: &str| {
            Value::object(vm.tlab.alloc_string(text.to_string()))
        };
        // `@@trace.redact class Credentials { key }`, and
        // `class Client { name, token @trace.redact, credentials, again }`
        // whose `credentials` and `again` hold one `Credentials`.
        let credentials_class = class(&mut vm, "Credentials", &[("key", false)], true);
        let client_class = class(
            &mut vm,
            "Client",
            &[
                ("name", false),
                ("token", true),
                ("credentials", false),
                ("again", false),
            ],
            false,
        );
        let key = text(&mut vm, "secret-in-a-redacted-class");
        let credentials =
            vm.tlab
                .alloc_instance_with_type_args(credentials_class, Box::new([]), vec![key]);
        let name = text(&mut vm, "visible-name");
        let token = text(&mut vm, "secret-in-a-redacted-field");
        let client = vm.tlab.alloc_instance_with_type_args(
            client_class,
            Box::new([]),
            vec![
                name,
                token,
                Value::object(credentials),
                Value::object(credentials),
            ],
        );
        let snapshot = capture(&[Value::object(client), Value::object(credentials)]);
        let declared = Val::Redacted(btel_snapshot::RedactionReason::Declared);

        // The redacted class's instance is the marker wherever it is held,
        // as an argument or a field, shared or not.
        assert_eq!(snapshot.roots()[1], declared);
        let Obj::Instance { fields, .. } = captured_object(&snapshot, snapshot.roots()[0]) else {
            panic!("the client is an instance")
        };
        let fields = snapshot.fields(*fields);
        let field = |name: &str| {
            fields
                .iter()
                .find(|field| field.key.as_str() == name)
                .unwrap_or_else(|| panic!("no field {name}"))
                .value
        };
        assert!(
            matches!(field("name"), Val::String(id) if snapshot.string(id).as_str() == "visible-name")
        );
        assert_eq!(field("token"), declared);
        assert_eq!(field("credentials"), declared);
        assert_eq!(field("again"), declared);

        // A capture's identity is of what it kept: another secret, of
        // another length, captures to the same blobs under the same IDs.
        let other_token = text(&mut vm, &"other-secret".repeat(64));
        let other_key = text(&mut vm, "a different key");
        let other_credentials =
            vm.tlab
                .alloc_instance_with_type_args(credentials_class, Box::new([]), vec![other_key]);
        let other_client = vm.tlab.alloc_instance_with_type_args(
            client_class,
            Box::new([]),
            vec![
                name,
                other_token,
                Value::object(other_credentials),
                Value::object(other_credentials),
            ],
        );
        let other = capture(&[
            Value::object(other_client),
            Value::object(other_credentials),
        ]);
        let ids = |snapshot: &Snapshot| snapshot.blobs().map(|blob| blob.id()).collect::<Vec<_>>();
        assert_eq!(ids(&snapshot), ids(&other));

        // Nothing a redaction withholds reaches any blob of the capture.
        for blob in snapshot.blobs() {
            let mut bytes = Vec::new();
            blob.write(&mut btel_snapshot::BlobScratch::default(), &mut bytes)
                .unwrap();
            for secret in ["secret-in-a-redacted-class", "secret-in-a-redacted-field"] {
                assert!(
                    !bytes
                        .windows(secret.len())
                        .any(|window| window == secret.as_bytes()),
                    "{secret} reached a blob"
                );
            }
        }
    }
    /// A redacted class is withheld whole whatever holds its state: an
    /// instance of runtime state, media included, is the marker too.
    #[test]
    fn a_declared_redaction_withholds_runtime_state() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let media = || {
            MediaValue::from_base64(
                baml_type::ConcreteMediaKind::Image,
                "c2VjcmV0LWltYWdl".into(),
                Some("image/png"),
            )
        };
        let redacted = media_instance_of_class(&mut vm, media(), true);
        let plain = media_instance_of_class(&mut vm, media(), false);
        let snapshot = capture(&[redacted, plain]);
        assert_eq!(
            snapshot.roots()[0],
            Val::Redacted(btel_snapshot::RedactionReason::Declared)
        );
        assert!(matches!(snapshot.roots()[1], Val::Object(_)));
    }
    #[test]
    fn function_args_preserve_omission_null_and_aliases_separately_from_value_roots() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let list = vm.tlab.alloc_array(ty(), vec![Value::int(4)]);
        let args = [
            Value::object(list),
            Value::OMITTED_ARG,
            Value::NULL,
            Value::object(list),
        ];
        let snapshot = capture(&args);
        let btel_snapshot::SnapshotRoot::FunctionArgs(root) = snapshot.root() else {
            panic!()
        };
        assert_eq!(root.parameter_count, 4);
        let slots = snapshot.arguments().unwrap();
        assert_eq!(slots[0], slots[3]);
        assert!(matches!(slots[1], Val::OmittedArg));
        assert!(matches!(slots[2], Val::Null));
        let pool = btel_snapshot::SnapshotPool::unbounded(btel_snapshot::Limits::default());
        let result = unsafe {
            Scratch::default().capture(pool.try_acquire().unwrap(), Input::Value(Value::NULL))
        };
        assert!(result.arguments().is_none());
        assert!(matches!(result.value().unwrap(), Val::Null));
    }

    #[test]
    fn capture_matches_deep_copy_for_mutable_data_graph() {
        use crate::package_baml::{BamlPackageBaml, PackageBamlImpl};
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let bytes = vm.tlab.alloc_uint8array(vec![1, 2, 3]);
        let list = vm
            .tlab
            .alloc_array(ty(), vec![Value::object(bytes), Value::object(bytes)]);
        let Object::Array(array) = (unsafe { list.get() }) else {
            unreachable!()
        };
        array
            .lock_mut(&bex_vm_types::AllocDebt::new())
            .push(Value::object(list));
        let map = vm.tlab.alloc_map(
            ty(),
            ty(),
            indexmap::IndexMap::from([
                (bex_str::BexStr::from("graph"), Value::object(list)),
                (bex_str::BexStr::from("alias"), Value::object(bytes)),
            ]),
        );
        let original = Value::object(map);
        let heap_copy = PackageBamlImpl::deep_copy(&mut vm, &original).unwrap();
        let snapshot = capture(&[original]);
        let copied_snapshot = capture(&[heap_copy]);
        // Both walks must preserve the same graph topology and values despite
        // distinct VM heap addresses; no source addresses appear in either graph.
        assert_eq!(format!("{snapshot:?}"), format!("{copied_snapshot:?}"));
        assert_eq!(snapshot.root_id(), copied_snapshot.root_id());
    }

    #[test]
    fn large_and_deep_captures_grow_beyond_ordinary_reuse_sizes() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let bytes = vm.tlab.alloc_uint8array(vec![42; 9 * 1024 * 1024]);
        let mut value = Value::object(bytes);
        for _ in 0..256 {
            value = Value::object(vm.tlab.alloc_array(ty(), vec![value]));
        }
        let snapshot = capture(&[value]);
        let mut node = snapshot.roots()[0];
        for _ in 0..256 {
            let Obj::List { items, .. } = captured_object(&snapshot, node) else {
                panic!()
            };
            node = snapshot.values(*items)[0];
        }
        let Obj::Uint8Array { data } = captured_object(&snapshot, node) else {
            panic!()
        };
        assert_eq!(snapshot.bytes(*data).len(), 9 * 1024 * 1024);
        assert!(snapshot.bytes(*data).iter().all(|byte| *byte == 42));
    }

    #[test]
    fn type_values_and_container_types_survive_heap_teardown() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let list = vm
            .tlab
            .alloc_array(bex_vm_types::RealizedTy::string(), Vec::new());
        let type_value =
            vm.tlab
                .alloc(Object::Type(Box::new(bex_vm_types::types::TypeValue::new(
                    bex_vm_types::RealizedTy::list(bex_vm_types::RealizedTy::string()),
                ))));
        let snapshot = capture(&[Value::object(list), Value::object(type_value)]);
        drop(vm);
        let Obj::List { element_type, .. } = captured_object(&snapshot, snapshot.roots()[0]) else {
            panic!()
        };
        assert_eq!(
            snapshot.ty(*element_type),
            &btel_snapshot::OwnedType::string()
        );
        let Val::Type(ty) = snapshot.roots()[1] else {
            panic!()
        };
        assert_eq!(
            snapshot.ty(ty),
            &btel_snapshot::OwnedType::list(btel_snapshot::OwnedType::string())
        );
    }
    #[test]
    fn primitive_containers_have_inline_values_and_bounded_object_scratch() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let ints = vm
            .tlab
            .alloc_array(RealizedTy::int(), (0..10_000).map(Value::int).collect());
        let float_values = (0..10_000)
            .map(|i| vm.tlab.float_value(f64::from(i)))
            .collect();
        let floats = vm.tlab.alloc_array(ty(), float_values);
        let map = vm.tlab.alloc_map(
            RealizedTy::string(),
            RealizedTy::int(),
            (0..10_000)
                .map(|i| (bex_str::BexStr::from(i.to_string()), Value::int(i)))
                .collect(),
        );
        let pool = btel_snapshot::SnapshotPool::unbounded(btel_snapshot::Limits::default());
        let mut scratch = Scratch::default();
        for source in [ints, floats, map] {
            let snapshot = unsafe {
                scratch.capture(
                    pool.try_acquire().unwrap(),
                    Input::Value(Value::object(source)),
                )
            };
            assert_eq!(
                snapshot.object_count(),
                1,
                "primitive boxes must not become objects"
            );
            assert!(
                scratch.work.capacity() <= 4,
                "primitive elements must not enter work stack"
            );
            if source != map {
                assert!(
                    scratch.seen.capacity() <= 4,
                    "floats must not populate identity map"
                );
            }
            match captured_object(&snapshot, snapshot.value().unwrap()) {
                Obj::List { items, .. } => {
                    let values = snapshot.values(*items);
                    assert_eq!(values.len(), 10_000);
                    assert_eq!(std::mem::size_of_val(values), 160_000);
                    assert!(matches!(values[9999], Val::Int(9999) | Val::Float(9999.0)));
                    assert!(snapshot.live_arena_bytes() < 161_000);
                }
                Obj::Map { entries, .. } => {
                    let entries = snapshot.entries(*entries);
                    assert_eq!(entries.len(), 10_000);
                    assert_eq!(std::mem::size_of_val(entries), 320_000);
                    assert_eq!(json(&snapshot, entries[9999].key), "9999");
                    assert_eq!(entries[9999].value, Val::Int(9999));
                }
                _ => panic!(),
            }
        }
    }
    #[test]
    fn distinct_objects_stay_distinct_and_repeated_leaves_only_share_storage() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let a = vm.tlab.alloc_array(ty(), vec![Value::int(7)]);
        let b = vm.tlab.alloc_array(ty(), vec![Value::int(7)]);
        let string = vm.tlab.alloc_string("shared immutable content");
        let snapshot = capture(&[
            Value::object(a),
            Value::object(b),
            Value::object(a),
            Value::object(string),
            Value::object(string),
        ]);
        let values = snapshot.roots();
        assert_ne!(values[0], values[1]);
        assert_eq!(values[0], values[2]);
        assert_eq!(values[3], values[4]);
        assert_eq!(snapshot.object_count(), 2);
        let Val::String(id) = values[3] else { panic!() };
        drop(vm);
        assert_eq!(snapshot.string(id).as_str(), "shared immutable content");
    }
    #[test]
    fn a_rewrite_reaches_every_place_a_capture_quotes_text() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let raw = "https://example.test/report.pdf?key=secret";
        let clean = "https://example.test/report.pdf?key=sha256:0123";
        let media = MediaValue::from_url(baml_type::ConcreteMediaKind::Pdf, raw, None);
        let message = format!("GET {raw} failed");
        let values = [
            Value::object(vm.tlab.alloc_string(message.as_str())),
            media_instance(&mut vm, media),
        ];
        let pool = btel_snapshot::SnapshotPool::unbounded(btel_snapshot::Limits::default());
        let mut scratch = Scratch {
            rewrites: vec![(raw.to_owned(), clean.to_owned())],
            ..Scratch::default()
        };
        // SAFETY: the values stay live and nothing collects during capture.
        let snapshot =
            unsafe { scratch.capture(pool.try_acquire().unwrap(), Input::FunctionArgs(&values)) };
        let roots = snapshot.roots();
        let Val::String(text) = roots[0] else {
            panic!("expected a string, got {:?}", roots[0])
        };
        assert_eq!(
            snapshot.string(text).as_str(),
            format!("GET {clean} failed")
        );
        let Obj::Media {
            source: MediaSource::Url { url, data: None },
            ..
        } = captured_object(&snapshot, roots[1])
        else {
            panic!("expected a URL without content")
        };
        assert_eq!(snapshot.label(*url).as_str(), clean);
    }
    #[test]
    fn network_payloads_have_their_recorded_shapes() {
        use serde_json::json;

        use crate::telemetry::network::NetworkPayload;

        let pool = btel_snapshot::SnapshotPool::unbounded(btel_snapshot::Limits::default());
        let capture = |payload: &NetworkPayload<'_>| {
            let mut b = pool.try_acquire().unwrap();
            let root = network(&mut b, payload);
            b.finish(root, &mut Shaper::default())
        };
        let shape = |payload: &NetworkPayload<'_>| {
            let snapshot = capture(payload);
            json(&snapshot, snapshot.value().unwrap())
        };
        let headers = vec![
            ("content-type".to_owned(), "application/json".to_owned()),
            (
                "authorization".to_owned(),
                "sha256:0123456789abcdef".to_owned(),
            ),
        ];
        assert_eq!(
            shape(&NetworkPayload::Request {
                method: "POST",
                url: "https://api.anthropic.com/v1/messages",
                headers: &headers,
                body: Some(br#"{"model":"claude"}"#),
            }),
            json!({"request": {
                "method": "POST",
                "url": "https://api.anthropic.com/v1/messages",
                "headers": {
                    "content-type": "application/json",
                    "authorization": "sha256:0123456789abcdef",
                },
                "body": r#"{"model":"claude"}"#,
            }})
        );
        // Bodies not recorded: no body at all, not an empty one.
        assert_eq!(
            shape(&NetworkPayload::Request {
                method: "GET",
                url: "https://example.com/",
                headers: &[],
                body: None,
            }),
            json!({"request": {"method": "GET", "url": "https://example.com/", "headers": {}}})
        );
        assert_eq!(
            shape(&NetworkPayload::Connection {
                status: 429,
                headers: &headers[..1],
            }),
            json!({"status": 429, "headers": {"content-type": "application/json"}})
        );
        assert_eq!(
            shape(&NetworkPayload::Body(b"plain text")),
            json!("plain text")
        );
        assert_eq!(
            shape(&NetworkPayload::Body(&[0xff, 0, 7])),
            json!([255, 0, 7])
        );
        assert_eq!(
            shape(&NetworkPayload::SseEvent {
                event: Some("message_delta"),
                data: r#"{"usage":{"output_tokens":30}}"#,
                id: None,
            }),
            json!({
                "event": "message_delta",
                "data": r#"{"usage":{"output_tokens":30}}"#,
                "id": null,
            })
        );
        // Identical bodies are one CAS blob.
        assert_eq!(
            capture(&NetworkPayload::Body(b"same")).root_id(),
            capture(&NetworkPayload::Body(b"same")).root_id()
        );
        let over = vec![b'a'; btel_settings::network::BODY_CAPTURE_MAX_BYTES + 1];
        let truncated = capture(&NetworkPayload::Body(&over));
        assert!(matches!(
            truncated.value(),
            Some(Val::Truncated(Limit::Bytes))
        ));
        let at_cap = capture(&NetworkPayload::Body(&over[1..]));
        assert!(matches!(at_cap.value(), Some(Val::String(_))));
    }
    #[test]
    fn cell_cycles_and_distinct_opaque_objects_keep_identity_without_retaining_sources() {
        let mut vm = crate::vm::tests::test_vm(Vec::new());
        let cell = vm
            .tlab
            .alloc(Object::Cell(bex_vm_types::types::Cell::new(Value::NULL)));
        let Object::Cell(source) = (unsafe { cell.get() }) else {
            panic!()
        };
        source.store(Value::object(cell));
        let opaque: Arc<dyn bex_vm_types::BexRustData> = Arc::new(bex_vm_types::TestRustData(1));
        let weak = Arc::downgrade(&opaque);
        let a = foreign_instance(&mut vm, Arc::clone(&opaque));
        let b = foreign_instance(&mut vm, opaque);
        let snapshot = capture(&[Value::object(cell), a, b]);
        source.store(Value::int(5));
        drop(vm);
        let roots = snapshot.roots();
        assert_ne!(roots[1], roots[2]);
        assert!(matches!(captured_object(&snapshot,roots[0]),Obj::Cell(value) if *value==roots[0]));
        assert!(matches!(
            captured_object(&snapshot, roots[1]),
            Obj::Instance { .. }
        ));
        assert!(matches!(
            captured_object(&snapshot, roots[2]),
            Obj::Instance { .. }
        ));
        assert!(
            weak.upgrade().is_none(),
            "an opaque payload must not be retained"
        );
    }
}
