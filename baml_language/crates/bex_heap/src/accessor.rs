//! Safe accessor API for external code to read heap objects.
//!
//! External code cannot safely hold bare `HeapPtr` values across GC. This
//! module provides an API that takes a `PermitProof<'_>` (obtained from any
//! held `ActiveHeapPermit<T>`) to witness GC-exclusion at the type level.

use bex_external_types::{BexExternalAdt, BexExternalValue, WeakHeapRef};
use bex_vm_types::{Field, HeapPtr, InstanceRef, Object, PermitProof, Value};

use crate::BexHeap;

// Key types are realized: projections and type variables were substituted before
// allocation. Only aliases need heap facts to decide whether keys are strings.
struct MapKeyFacts;

impl baml_type::normalize::TypeContext<bex_vm_types::TypeHead> for MapKeyFacts {
    fn well_known(&self, _: baml_type::normalize::WellKnownHead) -> Option<bex_vm_types::TypeHead> {
        None
    }
    fn alias_def(
        &self,
        head: &bex_vm_types::TypeHead,
    ) -> Option<baml_type::Ty<bex_vm_types::TypeHead>> {
        match unsafe { head.ptr().get() } {
            Object::TypeAlias(alias) => Some(alias.definition.as_ty().clone()),
            _ => None,
        }
    }
    fn implements_interface(
        &self,
        _: &baml_type::Ty<bex_vm_types::TypeHead>,
        _: &baml_type::Interface<bex_vm_types::TypeHead>,
    ) -> bool {
        false
    }
    fn type_var_bound(
        &self,
        _: &baml_type::ParamTy,
    ) -> Vec<baml_type::Interface<bex_vm_types::TypeHead>> {
        Vec::new()
    }
    fn interface_requires(
        &self,
        _: &baml_type::Interface<bex_vm_types::TypeHead>,
        _: &baml_type::Interface<bex_vm_types::TypeHead>,
    ) -> bool {
        false
    }
    fn enum_variants(&self, _: &bex_vm_types::TypeHead) -> Option<Vec<baml_type::Name>> {
        None
    }
    fn associated_type_bound(
        &self,
        _: &baml_type::Interface<bex_vm_types::TypeHead>,
        _: baml_type::Name,
    ) -> Vec<baml_type::Interface<bex_vm_types::TypeHead>> {
        Vec::new()
    }
    fn project(
        &self,
        _: &baml_type::Ty<bex_vm_types::TypeHead>,
        _: &baml_type::Interface<bex_vm_types::TypeHead>,
        _: &baml_type::Name,
        _: u32,
    ) -> baml_type::normalize::ProjectionStep<bex_vm_types::TypeHead> {
        baml_type::normalize::ProjectionStep::Opaque
    }
}

#[derive(Debug, PartialEq, thiserror::Error, Clone)]
pub enum AccessError {
    #[error("Invalid handle: expected {expected}")]
    InvalidHandle { expected: &'static str },

    #[error("Type mismatch: expected {expected}, got {actual}")]
    TypeMismatch {
        expected: &'static str,
        actual: String,
    },

    #[error("Field not found: expected {expected}")]
    FieldNotFound { expected: String },

    #[error("Function not found: {expected}")]
    FunctionNotFound { expected: String },

    #[error("Cannot convert to owned: {reason}")]
    CannotConvertToOwned { reason: String },
}

#[derive(Clone, Copy)]
pub enum BexValue<'a> {
    ExternalValue(&'a BexExternalValue),
    HeapPtr(&'a HeapPtr),
    Value(&'a Value),
    OwnedValue(Value),
    /// A float field, which an instance holds unboxed.
    Float(f64),
    /// An int field with no inline encoding, which an instance holds unboxed.
    Int(i64),
}

impl<'a> From<&'a BexExternalValue> for BexValue<'a> {
    fn from(value: &'a BexExternalValue) -> Self {
        BexValue::ExternalValue(value)
    }
}

pub enum BexClass<'a> {
    ExternalClass {
        name: &'a String,
        fields: &'a indexmap::IndexMap<String, BexExternalValue>,
    },
    Value(&'a bex_vm_types::Class, InstanceRef),
}

impl<'a> BexClass<'a> {
    pub fn field(&self, name: &str) -> Result<BexValue<'a>, AccessError> {
        match self {
            BexClass::ExternalClass { fields, .. } => match fields.get(name) {
                Some(value) => Ok(BexValue::ExternalValue(value)),
                None => Err(AccessError::FieldNotFound {
                    expected: name.to_string(),
                }),
            },
            BexClass::Value(class, instance) => {
                let field_idx = class
                    .instance_fields()
                    .iter()
                    .position(|field| field.name == name)
                    .ok_or_else(|| AccessError::FieldNotFound {
                        expected: name.to_string(),
                    })?;
                Ok(BexValue::from(instance.load(field_idx)))
            }
        }
    }
}

impl From<Field> for BexValue<'_> {
    fn from(field: Field) -> Self {
        match field {
            Field::Value(value) => BexValue::OwnedValue(value),
            Field::Float(float) => BexValue::Float(float),
            Field::Int(int) => BexValue::Int(int),
        }
    }
}

impl<'a> BexValue<'a> {
    /// Whether the value is `null`.
    pub fn is_null(&self) -> bool {
        match self {
            BexValue::ExternalValue(value) => matches!(value, BexExternalValue::Null),
            BexValue::HeapPtr(_) | BexValue::Float(_) | BexValue::Int(_) => false,
            BexValue::Value(value) => value.is_null(),
            BexValue::OwnedValue(value) => value.is_null(),
        }
    }

    /// What the value is, for an access error.
    pub fn type_name(&self) -> String {
        match self {
            BexValue::Float(float) => float.to_string(),
            BexValue::Int(int) => int.to_string(),
            BexValue::ExternalValue(value) => value.type_name().to_string(),
            BexValue::HeapPtr(ptr) => ptr.to_string(),
            BexValue::Value(value) => value.to_string(),
            BexValue::OwnedValue(value) => value.to_string(),
        }
    }

    pub fn as_int(self) -> Result<i64, AccessError> {
        match self {
            BexValue::ExternalValue(BexExternalValue::Int(i)) => Ok(*i),
            BexValue::Int(int) => Ok(int),
            BexValue::Value(v) => v.as_int().ok_or_else(|| AccessError::TypeMismatch {
                expected: "int",
                actual: v.to_string(),
            }),
            BexValue::OwnedValue(v) => v.as_int().ok_or_else(|| AccessError::TypeMismatch {
                expected: "int",
                actual: v.to_string(),
            }),
            other => Err(AccessError::TypeMismatch {
                expected: "int",
                actual: other.type_name(),
            }),
        }
    }

    pub fn as_float(self, heap: &BexHeap, permit: PermitProof<'a>) -> Result<f64, AccessError> {
        let inline = match self {
            BexValue::Value(value) => value.as_inline_float(),
            BexValue::OwnedValue(value) => value.as_inline_float(),
            _ => None,
        };
        if let Some(float) = inline {
            return Ok(float);
        }
        match self {
            BexValue::Float(float) | BexValue::ExternalValue(&BexExternalValue::Float(float)) => {
                Ok(float)
            }
            other => other.as_object("float", heap, permit, |ptr| match unsafe { ptr.get() } {
                Object::Float(float) => Ok(*float),
                obj => Err(AccessError::TypeMismatch {
                    expected: "float",
                    actual: obj.to_string(),
                }),
            }),
        }
    }

    pub fn as_bool(self) -> Result<bool, AccessError> {
        match self {
            BexValue::ExternalValue(BexExternalValue::Bool(b)) => Ok(*b),
            BexValue::Value(v) => v.as_bool().ok_or_else(|| AccessError::TypeMismatch {
                expected: "bool",
                actual: v.to_string(),
            }),
            BexValue::OwnedValue(v) => v.as_bool().ok_or_else(|| AccessError::TypeMismatch {
                expected: "bool",
                actual: v.to_string(),
            }),
            other => Err(AccessError::TypeMismatch {
                expected: "bool",
                actual: other.type_name(),
            }),
        }
    }

    #[allow(clippy::wrong_self_convention)]
    fn as_object<R>(
        self,
        expected: &'static str,
        heap: &BexHeap,
        _permit: PermitProof<'a>,
        f: impl FnOnce(&HeapPtr) -> Result<R, AccessError>,
    ) -> Result<R, AccessError> {
        match self {
            BexValue::ExternalValue(BexExternalValue::Handle(ptr)) => {
                let ptr = heap
                    .resolve_handle_ptr(ptr.slab_key())
                    .ok_or(AccessError::InvalidHandle { expected })?;
                f(&ptr)
            }
            BexValue::HeapPtr(ptr) => f(ptr),
            BexValue::Value(v) if v.is_object() => {
                let ptr = v.as_object_ptr().expect("just checked is_object");
                f(&ptr)
            }
            BexValue::OwnedValue(v) if v.is_object() => {
                let ptr = v.as_object_ptr().expect("just checked is_object");
                f(&ptr)
            }
            other => Err(AccessError::TypeMismatch {
                expected,
                actual: other.type_name(),
            }),
        }
    }

    /// The payload of a `@@rust_type` instance. A tagged instance lives only on
    /// the heap, so an external value is never one.
    pub fn as_rust_payload(
        self,
        heap: &BexHeap,
        permit: PermitProof<'a>,
    ) -> Result<bex_vm_types::RustPayload, AccessError> {
        self.as_object("rust instance", heap, permit, |ptr| {
            // SAFETY: `as_object` resolved `ptr` under `permit`.
            let obj = unsafe { ptr.get() };
            let Object::RustInstance(instance) = obj else {
                return Err(AccessError::TypeMismatch {
                    expected: "rust instance",
                    actual: obj.to_string(),
                });
            };
            Ok(instance.payload.clone())
        })
    }

    /// Extract a rooted host [`Handle`](bex_external_types::Handle) to a callable
    /// BAML value (function, closure, or bound method).
    ///
    /// Used for `function`-typed sys-op arguments: a callable cannot be
    /// serialized into a `BexExternalValue`, but it crosses the boundary as a
    /// `BexExternalValue::Handle` (a GC root into the shared heap). The sys-op
    /// holds the handle and later invokes it via `VmSpawner::spawn_with_callable`,
    /// which validates that the handle actually points at a callable object.
    pub fn as_callable_handle(
        self,
        _heap: &BexHeap,
        _permit: PermitProof<'a>,
    ) -> Result<bex_external_types::Handle, AccessError> {
        match self {
            BexValue::ExternalValue(BexExternalValue::Handle(handle)) => Ok(handle.clone()),
            other => Err(AccessError::TypeMismatch {
                expected: "function",
                actual: other.type_name(),
            }),
        }
    }

    pub fn as_string(
        self,
        heap: &BexHeap,
        permit: PermitProof<'a>,
    ) -> Result<&'a bex_str::BexStr, AccessError> {
        match self {
            // Phase 3: BexExternalValue::String now holds BexStr directly.
            BexValue::ExternalValue(BexExternalValue::String(s)) => Ok(s),
            other => other.as_object("string", heap, permit, |ptr| {
                let obj = unsafe { ptr.get() };
                let Object::String(s) = obj else {
                    return Err(AccessError::TypeMismatch {
                        expected: "string",
                        actual: obj.to_string(),
                    });
                };
                Ok(s)
            }),
        }
    }

    /// Copy the bytes of a `uint8array` value.
    pub fn as_uint8array(
        self,
        heap: &BexHeap,
        permit: PermitProof<'a>,
    ) -> Result<Vec<u8>, AccessError> {
        match self {
            BexValue::ExternalValue(BexExternalValue::Uint8Array(bytes)) => Ok(bytes.clone()),
            other => other.as_object("uint8array", heap, permit, |ptr| {
                let obj = unsafe { ptr.get() };
                let Object::Uint8Array(bytes) = obj else {
                    return Err(AccessError::TypeMismatch {
                        expected: "uint8array",
                        actual: obj.to_string(),
                    });
                };
                Ok(bytes.to_vec())
            }),
        }
    }

    /// Extract an `Arc<BigInt>` from a bigint value. External bigints are
    /// stored as `BigInt` by value; heap bigints share an `Arc<BigInt>` —
    /// in both cases the caller gets an owned `Arc` (cheap clone for the
    /// heap case, fresh allocation for the external case).
    pub fn as_bigint(
        self,
        heap: &BexHeap,
        permit: PermitProof<'a>,
    ) -> Result<std::sync::Arc<num_bigint::BigInt>, AccessError> {
        match self {
            BexValue::ExternalValue(BexExternalValue::Bigint(bi)) => {
                Ok(std::sync::Arc::new(bi.clone()))
            }
            other => other.as_object("bigint", heap, permit, |ptr| {
                let obj = unsafe { ptr.get() };
                let Object::Bigint(arc) = obj else {
                    return Err(AccessError::TypeMismatch {
                        expected: "bigint",
                        actual: obj.to_string(),
                    });
                };
                Ok(std::sync::Arc::clone(arc))
            }),
        }
    }

    /// The name of an enum variant, within its enum.
    pub fn as_variant_name(
        self,
        heap: &BexHeap,
        permit: PermitProof<'a>,
    ) -> Result<String, AccessError> {
        match self {
            BexValue::ExternalValue(BexExternalValue::Variant { variant_name, .. }) => {
                Ok(variant_name.clone())
            }
            other => other.as_object("variant", heap, permit, |ptr| {
                // SAFETY: `as_object` resolved `ptr` under `permit`.
                let obj = unsafe { ptr.get() };
                let Object::Variant(variant) = obj else {
                    return Err(AccessError::TypeMismatch {
                        expected: "variant",
                        actual: obj.to_string(),
                    });
                };
                // SAFETY: a live variant keeps its enum alive, under `permit`.
                let enum_obj = unsafe { variant.enm.get() };
                let Object::Enum(enm) = enum_obj else {
                    return Err(AccessError::TypeMismatch {
                        expected: "enum",
                        actual: enum_obj.to_string(),
                    });
                };
                let declared =
                    enm.variants
                        .get(variant.index)
                        .ok_or_else(|| AccessError::TypeMismatch {
                            expected: "a variant its enum declares",
                            actual: obj.to_string(),
                        })?;
                Ok(declared.name.clone())
            }),
        }
    }

    #[allow(clippy::wrong_self_convention)]
    fn as_class(
        self,
        heap: &BexHeap,
        permit: PermitProof<'a>,
        expected_class_name: &'static str,
    ) -> Result<BexClass<'a>, AccessError> {
        match self {
            BexValue::ExternalValue(BexExternalValue::Instance {
                class_name, fields, ..
            }) => {
                if class_name != expected_class_name {
                    return Err(AccessError::TypeMismatch {
                        expected: expected_class_name,
                        actual: class_name.clone(),
                    });
                }
                Ok(BexClass::ExternalClass {
                    name: class_name,
                    fields,
                })
            }
            other => other.as_object("instance", heap, permit, |ptr| {
                let Some(instance) = (unsafe { InstanceRef::of(*ptr) }) else {
                    return Err(AccessError::TypeMismatch {
                        expected: "instance",
                        actual: unsafe { ptr.get() }.to_string(),
                    });
                };
                let class = instance.class_object();
                if class.name().display_name().as_str() != expected_class_name {
                    return Err(AccessError::TypeMismatch {
                        expected: expected_class_name,
                        actual: class.name().to_string(),
                    });
                }
                Ok(BexClass::Value(class, instance))
            }),
        }
    }

    pub fn as_builtin_class<T: BuiltinClass<'a>>(
        self,
        heap: &BexHeap,
        permit: PermitProof<'a>,
    ) -> Result<T, AccessError> {
        self.as_class(heap, permit, T::name())
            .map(|cls| T::from(cls))
    }

    /// Read a `type` argument at the sys-op lane's head.
    ///
    /// Identity travels with the type, so the definition tables a sys-op
    /// consults can be keyed by declaration rather than by name — and nothing
    /// returned here holds a pointer, so a collection during the sys-op's await
    /// cannot invalidate it.
    pub fn as_baml_type_owned(
        self,
        heap: &BexHeap,
        _permit: PermitProof<'_>,
    ) -> Result<baml_type::RuntimeTy<baml_type::TaggedTypeName>, AccessError> {
        fn from_ptr(
            ptr: &HeapPtr,
        ) -> Result<baml_type::RuntimeTy<baml_type::TaggedTypeName>, AccessError> {
            let obj = unsafe { ptr.get() };
            let Object::Type(tv) = obj else {
                return Err(AccessError::TypeMismatch {
                    expected: "type",
                    actual: obj.to_string(),
                });
            };
            // `Object::Type` stores a realized type at the runtime's head;
            // carry identity and the declaration's own name off the heap, then
            // widen into `RuntimeTy`.
            Ok(baml_type::RuntimeTy::from(
                tv.ty
                    .try_map_heads(&mut bex_vm_types::TypeHead::to_tagged_name)
                    .map_err(|head| AccessError::TypeMismatch {
                        expected: "a resolved declaration",
                        actual: head.to_string(),
                    })?,
            ))
        }

        match self {
            BexValue::ExternalValue(BexExternalValue::Adt(BexExternalAdt::Type(ty))) => {
                Ok(ty.clone())
            }
            // A wire type names its runtime declarations by handle; each is
            // read for its identity here, so the lane sees the declaration,
            // not the reference. A compiled declaration keeps its spelling for
            // the VM to resolve; a label beside a value is no reference at all.
            BexValue::ExternalValue(BexExternalValue::Adt(BexExternalAdt::WireType(wire))) => wire
                .try_map_heads(&mut |head: &bex_external_types::WireHead<_>| match head {
                    bex_external_types::WireHead::Static(name) => {
                        Ok(baml_type::TaggedTypeName::spelled(name.clone()))
                    }
                    bex_external_types::WireHead::Live(handle) => {
                        let ptr = heap.resolve_handle_ptr(handle.slab_key()).ok_or(
                            AccessError::InvalidHandle {
                                expected: "declaration",
                            },
                        )?;
                        let (tag, name) = match unsafe { ptr.get() } {
                            Object::Class(class) => (class.type_tag, class.name()),
                            Object::Enum(enm) => (enm.type_tag, enm.name()),
                            Object::Interface(iface) => (iface.type_tag, iface.name()),
                            Object::TypeAlias(alias) => (alias.type_tag, alias.name()),
                            other => {
                                // A host's `live` key can point at any object,
                                // a string included, so the rendering is cut.
                                return Err(AccessError::TypeMismatch {
                                    expected: "a declaration",
                                    actual: other.to_string().chars().take(80).collect(),
                                });
                            }
                        };
                        Ok(baml_type::TaggedTypeName::new(tag, name))
                    }
                    bex_external_types::WireHead::Anonymous(label) => {
                        Err(AccessError::TypeMismatch {
                            expected: "a type value",
                            actual: format!("a type labelled `{label}` that references nothing"),
                        })
                    }
                })
                .map(|realized| baml_type::RuntimeTy::from(&realized)),
            BexValue::ExternalValue(BexExternalValue::Handle(handle)) => {
                let ptr = heap
                    .resolve_handle_ptr(handle.slab_key())
                    .ok_or(AccessError::InvalidHandle { expected: "type" })?;
                from_ptr(&ptr)
            }
            BexValue::HeapPtr(ptr) => from_ptr(ptr),
            BexValue::Value(v) if v.is_object() => {
                let ptr = v.as_object_ptr().expect("just checked is_object");
                from_ptr(&ptr)
            }
            other => Err(AccessError::TypeMismatch {
                expected: "type",
                actual: other.type_name(),
            }),
        }
    }

    /// Attempts to own as much as possible.
    /// If it can't be owned, it fails.
    pub fn as_owned_but_very_slow(
        self,
        heap: &BexHeap,
        _permit: PermitProof<'_>,
    ) -> Result<BexExternalValue, AccessError> {
        // `_permit` is a zero-sized witness that GC exclusion is held; we don't
        // need to thread it through the recursion since the proof only has to
        // exist at the API boundary.
        owned_inner(self, heap, /* lossy */ false, &mut Vec::new())
    }

    /// Like `as_owned_but_very_slow`, but substitutes non-convertible leaves
    /// (closures, functions, futures, bound methods, cells, function refs,
    /// class/enum definitions) with a `<kind>` string placeholder rather than
    /// failing the entire conversion.
    ///
    /// Use this for trace event payloads, where dropping the whole tree because
    /// a single field happens to hold a closure is worse than emitting partial
    /// data with a stub.
    pub fn as_owned_for_trace(
        self,
        heap: &BexHeap,
        _permit: PermitProof<'_>,
    ) -> Result<BexExternalValue, AccessError> {
        owned_inner(self, heap, /* lossy */ true, &mut Vec::new())
    }
}

fn owned_inner(
    value: BexValue<'_>,
    heap: &BexHeap,
    lossy: bool,
    path: &mut Vec<*mut Object>,
) -> Result<BexExternalValue, AccessError> {
    let unconvertible = |reason: &str| -> Result<BexExternalValue, AccessError> {
        if lossy {
            Ok(BexExternalValue::String(bex_str::BexStr::from(format!(
                "<{reason}>"
            ))))
        } else {
            Err(AccessError::CannotConvertToOwned {
                reason: reason.to_string(),
            })
        }
    };

    match value {
        BexValue::ExternalValue(bex_external_value) => match bex_external_value {
            BexExternalValue::Handle(handle) => {
                let heap_ptr = heap
                    .resolve_handle_ptr(handle.slab_key())
                    .ok_or(AccessError::InvalidHandle { expected: "handle" })?;
                owned_inner(BexValue::HeapPtr(&heap_ptr), heap, lossy, path)
            }
            BexExternalValue::Null => Ok(BexExternalValue::Null),
            BexExternalValue::Int(i) => Ok(BexExternalValue::Int(*i)),
            BexExternalValue::Bigint(b) => Ok(BexExternalValue::Bigint(b.clone())),
            BexExternalValue::Float(f) => Ok(BexExternalValue::Float(*f)),
            BexExternalValue::Bool(b) => Ok(BexExternalValue::Bool(*b)),
            BexExternalValue::String(s) => Ok(BexExternalValue::String(s.clone())),
            BexExternalValue::Array {
                element_type,
                items,
            } => Ok(BexExternalValue::Array {
                element_type: element_type.clone(),
                items: items
                    .iter()
                    .map(|item| owned_inner(BexValue::ExternalValue(item), heap, lossy, path))
                    .collect::<Result<_, _>>()?,
            }),
            BexExternalValue::Tuple {
                element_types,
                items,
            } => Ok(BexExternalValue::Tuple {
                element_types: element_types.clone(),
                items: items
                    .iter()
                    .map(|item| owned_inner(BexValue::ExternalValue(item), heap, lossy, path))
                    .collect::<Result<_, _>>()?,
            }),
            BexExternalValue::Map {
                key_type,
                value_type,
                entries,
            } => Ok(BexExternalValue::Map {
                key_type: key_type.clone(),
                value_type: value_type.clone(),
                entries: entries
                    .iter()
                    .map(|(k, v)| {
                        Ok((
                            k.clone(),
                            owned_inner(BexValue::ExternalValue(v), heap, lossy, path)?,
                        ))
                    })
                    .collect::<Result<_, _>>()?,
            }),
            BexExternalValue::Instance {
                class_name,
                type_args,
                fields,
            } => Ok(BexExternalValue::Instance {
                class_name: class_name.clone(),
                type_args: type_args.clone(),
                fields: fields
                    .iter()
                    .map(|(k, v)| {
                        Ok((
                            k.clone(),
                            owned_inner(BexValue::ExternalValue(v), heap, lossy, path)?,
                        ))
                    })
                    .collect::<Result<_, _>>()?,
            }),
            BexExternalValue::Variant {
                enum_name,
                variant_name,
            } => Ok(BexExternalValue::Variant {
                enum_name: enum_name.clone(),
                variant_name: variant_name.clone(),
            }),
            BexExternalValue::Union { value, metadata } => Ok(BexExternalValue::Union {
                value: Box::new(owned_inner(
                    BexValue::ExternalValue(value),
                    heap,
                    lossy,
                    path,
                )?),
                metadata: metadata.clone(),
            }),
            BexExternalValue::Uint8Array(bytes) => Ok(BexExternalValue::Uint8Array(bytes.clone())),
            BexExternalValue::Adt(adt) => Ok(BexExternalValue::Adt(adt.clone())),
            BexExternalValue::HostValue(hv) => {
                Ok(BexExternalValue::HostValue(std::sync::Arc::clone(hv)))
            }
            BexExternalValue::HostCallable {
                handle,
                params,
                ret,
                throws,
            } => Ok(BexExternalValue::HostCallable {
                handle: std::sync::Arc::clone(handle),
                params: params.clone(),
                ret: ret.clone(),
                throws: throws.clone(),
            }),
        },
        // Object path: either `HeapPtr` directly, or a `Value` whose payload
        // is an object pointer. The two cases share a single object deep-
        // copy via `convert_object`; scalar-typed `Value`s fall through to
        // a separate `ValueKind` match.
        BexValue::HeapPtr(ptr) => convert_object(*ptr, heap, lossy, path),
        BexValue::Value(v) => {
            if let Some(ptr) = v.as_object_ptr() {
                convert_object(ptr, heap, lossy, path)
            } else {
                match v.kind() {
                    bex_vm_types::ValueKind::OmittedArg => unconvertible("omitted argument"),
                    bex_vm_types::ValueKind::Null => Ok(BexExternalValue::Null),
                    bex_vm_types::ValueKind::Int(i) => Ok(BexExternalValue::Int(i)),
                    bex_vm_types::ValueKind::Bool(b) => Ok(BexExternalValue::Bool(b)),
                    bex_vm_types::ValueKind::Float(f) => Ok(BexExternalValue::Float(f)),
                    bex_vm_types::ValueKind::Object(_) => {
                        unreachable!("object path handled above")
                    }
                }
            }
        }
        BexValue::OwnedValue(v) => owned_inner(BexValue::Value(&v), heap, lossy, path),
        BexValue::Float(float) => Ok(BexExternalValue::Float(float)),
        BexValue::Int(int) => Ok(BexExternalValue::Int(int)),
    }
}

fn convert_object(
    heap_ptr: HeapPtr,
    heap: &BexHeap,
    lossy: bool,
    path: &mut Vec<*mut Object>,
) -> Result<BexExternalValue, AccessError> {
    let obj = unsafe { heap_ptr.get() };
    if !matches!(
        obj,
        Object::Array(_) | Object::Tuple(_) | Object::Map(_) | Object::Instance
    ) {
        return convert_object_body(heap_ptr, heap, lossy, path);
    }
    if path.contains(&heap_ptr.as_ptr()) {
        return if lossy {
            Ok(BexExternalValue::String(bex_str::BexStr::from("<cycle>")))
        } else {
            Err(AccessError::CannotConvertToOwned {
                reason: "cannot convert a cyclic value (it contains itself) to BexExternalValue"
                    .to_string(),
            })
        };
    }
    path.push(heap_ptr.as_ptr());
    let result = convert_object_body(heap_ptr, heap, lossy, path);
    path.pop();
    result
}

fn convert_object_body(
    heap_ptr: HeapPtr,
    heap: &BexHeap,
    lossy: bool,
    path: &mut Vec<*mut Object>,
) -> Result<BexExternalValue, AccessError> {
    let unconvertible = |type_name: &str| -> Result<BexExternalValue, AccessError> {
        if lossy {
            Ok(BexExternalValue::String(bex_str::BexStr::from(format!(
                "<{type_name}>"
            ))))
        } else {
            Err(AccessError::CannotConvertToOwned {
                reason: format!("cannot convert {type_name} to BexExternalValue"),
            })
        }
    };
    let obj = unsafe { heap_ptr.get() };
    match obj {
        Object::Function(..) => unconvertible("function"),
        Object::Interface(..) => unconvertible("interface"),
        Object::Package(..) => unconvertible("package"),
        Object::ImplRule(..) => unconvertible("impl_rule"),
        Object::Class(..) => unconvertible("class"),
        Object::Enum(..) => unconvertible("enum"),
        Object::TypeAlias(..) => unconvertible("type alias"),
        Object::Future(..) => unconvertible("future"),

        Object::String(s) => Ok(BexExternalValue::String(s.clone())),
        // Deep-copy path for trace payloads: no declared type is available here,
        // so placeholder types with default attr are used.
        Object::Array(array) => Ok(BexExternalValue::Array {
            element_type: bex_external_types::WireTy::Unknown,
            items: array
                .to_vec()
                .into_iter()
                .map(|item| owned_inner(BexValue::OwnedValue(item), heap, lossy, path))
                .collect::<Result<_, _>>()?,
        }),
        Object::Tuple(tuple) => Ok(BexExternalValue::Tuple {
            element_types: tuple
                .element_tys
                .iter()
                .map(|ty| {
                    ty.try_map_heads(&mut bex_vm_types::TypeHead::to_annotation_head)
                        .unwrap_or(bex_external_types::WireTy::Unknown)
                })
                .collect(),
            items: tuple
                .slot_values()
                .map(|item| owned_inner(BexValue::OwnedValue(item), heap, lossy, path))
                .collect::<Result<_, _>>()?,
        }),
        Object::Map(map) => {
            if !baml_type::normalize::is_string_key(map.key_ty.as_ty(), &MapKeyFacts) {
                return Err(AccessError::CannotConvertToOwned {
                    reason: "SDK interchange requires maps with string keys".to_owned(),
                });
            }
            let key_type = map
                .key_ty
                .try_map_heads(&mut bex_vm_types::TypeHead::to_annotation_head)
                .map_err(|_| AccessError::CannotConvertToOwned {
                    reason: "cannot name map key type for SDK interchange".to_owned(),
                })?;
            Ok(BexExternalValue::Map {
                key_type,
                value_type: bex_external_types::WireTy::Unknown,
                entries: map
                    .snapshot_entries()
                    .into_iter()
                    .map(|(k, v)| {
                        let key = match k.as_object_ptr().map(|ptr| unsafe { ptr.get() }) {
                            Some(Object::String(key)) => key.as_str().to_owned(),
                            _ => {
                                return Err(AccessError::CannotConvertToOwned {
                                    reason: "SDK interchange requires maps with string keys"
                                        .to_owned(),
                                });
                            }
                        };
                        Ok((
                            key,
                            owned_inner(BexValue::OwnedValue(v), heap, lossy, path)?,
                        ))
                    })
                    .collect::<Result<_, _>>()?,
            })
        }
        Object::Instance => {
            let instance = unsafe { InstanceRef::of(heap_ptr) }.expect("an instance pointer");
            let class = instance.class_object();
            let fields = class
                .instance_fields()
                .iter()
                .zip(instance.fields())
                .map(|(field, value)| {
                    Ok((
                        field.name.clone(),
                        owned_inner(BexValue::from(value), heap, lossy, path)?,
                    ))
                })
                .collect::<Result<_, _>>()?;
            Ok(BexExternalValue::Instance {
                class_name: class.name().to_string(),
                // Instances store realized class type args, which the external
                // boundary carries as annotations.
                type_args: instance
                    .type_args()
                    .iter()
                    .map(|arg| {
                        arg.try_map_heads(&mut bex_vm_types::TypeHead::to_annotation_head)
                            .or_else(|head| {
                                // Lossy mode (traces) degrades the one
                                // unnameable argument to `unknown` instead of
                                // discarding the whole value tree.
                                if lossy {
                                    return Ok(bex_external_types::WireTy::unknown());
                                }
                                Err(AccessError::TypeMismatch {
                                    expected: "a nameable type argument",
                                    actual: head.to_string(),
                                })
                            })
                    })
                    .collect::<Result<_, _>>()?,
                fields,
            })
        }
        Object::Variant(variant) => {
            let variant_obj = unsafe { variant.enm.get() };
            let Object::Enum(enum_) = variant_obj else {
                return Err(AccessError::TypeMismatch {
                    expected: "enum",
                    actual: variant_obj.to_string(),
                });
            };
            let variant_def =
                enum_
                    .variants
                    .get(variant.index)
                    .ok_or_else(|| AccessError::FieldNotFound {
                        expected: format!("variant index {}", variant.index),
                    })?;
            Ok(BexExternalValue::Variant {
                enum_name: enum_.name().to_string(),
                variant_name: variant_def.name.clone(),
            })
        }
        // Only the described type crosses the boundary (BEP-066 H-4), and it
        // crosses onto the sys-op lane's head: identity plus the declaration's
        // own name, with no pointer to go stale if the collector runs while the
        // sys-op awaits.
        Object::Type(tv) => Ok(BexExternalValue::Adt(BexExternalAdt::Type(
            baml_type::RuntimeTy::from(
                tv.ty
                    .try_map_heads(&mut bex_vm_types::TypeHead::to_tagged_name)
                    .map_err(|head| AccessError::TypeMismatch {
                        expected: "a resolved declaration",
                        actual: head.to_string(),
                    })?,
            ),
        ))),
        Object::Bigint(bi) => Ok(BexExternalValue::Bigint((**bi).clone())),
        Object::Uint8Array(bytes) => Ok(BexExternalValue::Uint8Array(bytes.to_vec())),
        // A media value, a rendered prompt or a host's value is a value of its
        // own; other state has no form outside the VM, and a bare handle
        // would lose the class it is an instance of.
        Object::RustInstance(instance) => {
            match bex_external_types::payload_value(&instance.payload) {
                Some(value) => Ok(value),
                None => unconvertible("rust instance"),
            }
        }
        Object::Float(f) => Ok(BexExternalValue::Float(*f)),
        Object::Int(i) => Ok(BexExternalValue::Int(*i)),
        Object::Closure(_) => unconvertible("closure"),
        Object::BoundMethod(_) => unconvertible("bound_method"),
        Object::GenericFunction(_) => unconvertible("generic_function"),
        // `HostClosure` is a callable wrapper for a host-owned value.
        // The native sysop impl matches on `BexExternalValue::HostValue`
        // and extracts the `Arc<HostValueArc>` from it, so unwrap the
        // closure here to its underlying handle. The `ret_ty` field is
        // *not* surfaced through this conversion (it flows separately
        // via the type-arg channel of `SysOp::BamlHostCallHostValue`).
        Object::HostClosure(hc) => Ok(BexExternalValue::HostValue(std::sync::Arc::clone(
            &hc.handle,
        ))),
        Object::Cell(_) => unconvertible("cell"),
        Object::Tombstone => Object::tombstone_reached(),
        #[cfg(feature = "heap_debug")]
        Object::Sentinel(sentinel_kind) => unconvertible(&format!("sentinel: {:?}", sentinel_kind)),
    }
}

pub trait BuiltinClass<'a>: Sized + From<BexClass<'a>> {
    fn name() -> &'static str;
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use bex_external_types::BexExternalValue;
    use bex_str::BexStr;
    use bex_vm_types::RootHaver;

    use crate::{BexHeap, HeapPermit as _, HeapPermitManager, Tlab, TlabHolder};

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
    async fn as_float_reads_an_inline_float_value() {
        use bex_vm_types::types::Value;

        let heap = BexHeap::new(Vec::new());
        let manager = HeapPermitManager::new();
        let permit = manager
            .new_permit(EmptyRoots {
                tlab: Tlab::new(Arc::clone(&heap)),
            })
            .await
            .acquire()
            .await;
        let value = Value::try_inline_float(2.5).expect("2.5 is inline");
        for read in [
            super::BexValue::Value(&value),
            super::BexValue::OwnedValue(value),
        ] {
            assert_eq!(read.as_float(&heap, permit.proof()).unwrap(), 2.5);
        }
    }

    #[tokio::test]
    async fn sdk_maps_reject_non_string_keys_even_when_empty_or_lossy() {
        use bex_vm_types::{
            MapData, RealizedTy,
            types::{Map, Object, Value},
        };

        let heap = BexHeap::new(Vec::new());
        let manager = HeapPermitManager::new();
        let mut permit = manager
            .new_permit(EmptyRoots {
                tlab: Tlab::new(Arc::clone(&heap)),
            })
            .await
            .acquire()
            .await;
        for (key_ty, data) in [
            (RealizedTy::Int, MapData::new()),
            (
                RealizedTy::String,
                MapData::from_hashed_entries([(0, Value::int(1), Value::NULL)]),
            ),
        ] {
            let ptr = permit.holder_mut().tlab.alloc(Object::Map(Map::new(
                key_ty,
                RealizedTy::Null,
                data,
            )));
            for lossy in [false, true] {
                let error = super::convert_object(ptr, &heap, lossy, &mut Vec::new()).unwrap_err();
                assert!(error.to_string().contains("string keys"), "{error}");
            }
        }
    }

    #[tokio::test]
    async fn sdk_maps_preserve_string_subtype_keys() {
        use bex_vm_types::{RealizedTy, Value};

        let heap = BexHeap::new(Vec::new());
        let manager = HeapPermitManager::new();
        let mut permit = manager
            .new_permit(EmptyRoots {
                tlab: Tlab::new(Arc::clone(&heap)),
            })
            .await
            .acquire()
            .await;
        let literal = |key: &str| {
            RealizedTy::Literal(
                baml_type::Literal::String(key.to_owned()),
                baml_type::Freshness::Regular,
            )
        };
        for key_ty in [
            literal("a"),
            RealizedTy::Union(vec![literal("a"), literal("b")].into_boxed_slice()),
        ] {
            let expected: bex_external_types::WireTy = key_ty
                .try_map_heads(&mut bex_vm_types::TypeHead::to_annotation_head)
                .unwrap();
            for entries in [
                indexmap::IndexMap::new(),
                indexmap::IndexMap::from([(BexStr::from("a"), Value::int(1))]),
            ] {
                let ptr =
                    permit
                        .holder_mut()
                        .tlab
                        .alloc_map(key_ty.clone(), RealizedTy::Int, entries);
                let owned = super::convert_object(ptr, &heap, false, &mut Vec::new()).unwrap();
                let BexExternalValue::Map { key_type, .. } = owned else {
                    panic!("expected map");
                };
                assert_eq!(key_type, expected);
            }
        }
    }

    #[tokio::test]
    async fn cyclic_values_through_tuples_fail_finitely() {
        use bex_vm_types::{
            RealizedTy,
            types::{Array, Object, Tuple, Value},
        };

        let heap = BexHeap::new(Vec::new());
        let manager = HeapPermitManager::new();
        let mut permit = manager
            .new_permit(EmptyRoots {
                tlab: Tlab::new(Arc::clone(&heap)),
            })
            .await
            .acquire()
            .await;
        let tlab = &mut permit.holder_mut().tlab;
        let list = tlab.alloc(Object::Array(Array::new(RealizedTy::Unknown, Vec::new())));
        let tuple = tlab.alloc(Object::Tuple(
            Tuple::new(
                vec![RealizedTy::List(Box::new(RealizedTy::Unknown))],
                vec![Value::object(list)],
            )
            .unwrap(),
        ));
        let shared = tlab.alloc(Object::Tuple(
            Tuple::new(
                vec![RealizedTy::Unknown, RealizedTy::Unknown],
                vec![Value::object(tuple), Value::object(tuple)],
            )
            .unwrap(),
        ));
        // SAFETY: nothing else holds the array; this test is its only reader.
        let Object::Array(array) = (unsafe { list.get() }) else {
            unreachable!()
        };
        unsafe { array.data_unchecked_mut() }.push(Value::object(tuple));

        let error = super::convert_object(tuple, &heap, false, &mut Vec::new()).unwrap_err();
        assert!(error.to_string().contains("cyclic"), "{error}");
        let error = super::convert_object(shared, &heap, false, &mut Vec::new()).unwrap_err();
        assert!(error.to_string().contains("cyclic"), "{error}");

        let traced = super::convert_object(tuple, &heap, true, &mut Vec::new()).unwrap();
        let BexExternalValue::Tuple { items, .. } = traced else {
            panic!("expected tuple: {traced:?}");
        };
        let [BexExternalValue::Array { items: inner, .. }] = items.as_slice() else {
            panic!("expected one list slot: {items:?}");
        };
        assert!(
            matches!(inner.as_slice(), [BexExternalValue::String(s)] if s.as_str() == "<cycle>"),
            "{inner:?}"
        );

        unsafe { array.data_unchecked_mut() }.clear();
        let owned = super::convert_object(shared, &heap, false, &mut Vec::new()).unwrap();
        let BexExternalValue::Tuple { items, .. } = owned else {
            panic!("expected tuple: {owned:?}");
        };
        assert_eq!(items.len(), 2);
        assert!(
            items
                .iter()
                .all(|item| matches!(item, BexExternalValue::Tuple { .. }))
        );
    }
}
