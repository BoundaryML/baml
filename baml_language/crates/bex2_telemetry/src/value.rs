//! Copy native values while the mutator prevents collection. Shared container
//! slots are read atomically. The output graph holds no native addresses.

use std::{
    collections::HashMap,
    sync::atomic::{Ordering, fence},
};

use baml_type::{DeclarationName, Name, TaggedTypeName, TypeName};
use bex2_heap_types::{
    ArrayObject, BigIntObject, BytesObject, ClassObject, EnumObject, EnumVariantObject,
    InstanceObject, InterfaceObject, MapObject, Object, ObjectLayout, PackageObject, ThinPtr,
    TupleObject, TypeAliasObject, TypeObject, Value, atomic_load_u128_relaxed,
};
use btel_snapshot::{
    Builder, Carried, Limit, ObjectId, OwnedType, RedactionReason, Shaper, Snapshot,
    SnapshotObject, SnapshotValue, TypeIdentity,
};

use crate::definitions::Definitions;

pub(super) unsafe fn capture(builder: Builder, value: Value) -> Snapshot {
    let mut capture = Capture::new(builder);
    let root = unsafe { capture.copy(value, 0) };
    capture.builder.finish(root, &mut Shaper::default())
}

pub(super) unsafe fn capture_arguments(builder: Builder, args: &[Value]) -> Snapshot {
    let mut capture = Capture::new(builder);
    let slots: Vec<_> = args
        .iter()
        .map(|&value| unsafe { capture.copy(value, 0) })
        .collect();
    let root = capture
        .builder
        .arguments(slots.into_iter(), |_, value| value);
    capture.builder.finish(root, &mut Shaper::default())
}

pub(super) unsafe fn capture_type_arguments(
    builder: Builder,
    names: &[String],
    args: &[Value],
) -> Snapshot {
    let mut capture = Capture::new(builder);
    let entries: Vec<_> = names
        .iter()
        .zip(args)
        .map(|(name, &value)| {
            let name = capture.builder.leaves().string_value(&name.as_str().into());
            let value = unsafe { capture.copy(value, 0) };
            (name, value)
        })
        .collect();
    let key = capture.builder.leaves().ty(OwnedType::String);
    let value = capture.builder.leaves().ty(OwnedType::Type);
    let map = capture
        .builder
        .map(key, value, entries.into_iter(), |_, entry| entry);
    let root = capture.builder.leaves().object(map).map_or(
        SnapshotValue::Truncated(Limit::Objects),
        SnapshotValue::Object,
    );
    capture.builder.finish(root, &mut Shaper::default())
}

struct Capture {
    builder: Builder,
    objects: HashMap<usize, ObjectId>,
    declarations: HashMap<usize, ObjectId>,
    definitions: Definitions,
    carried: Carried,
    remaining: usize,
    bytes: usize,
}

impl Capture {
    fn new(builder: Builder) -> Self {
        Self {
            builder,
            objects: HashMap::new(),
            declarations: HashMap::new(),
            definitions: Definitions::default(),
            carried: Carried::default(),
            remaining: btel_snapshot::host::MAX_VALUES,
            bytes: btel_snapshot::host::MAX_BYTES,
        }
    }

    unsafe fn copy(&mut self, value: Value, depth: usize) -> SnapshotValue {
        if depth > btel_snapshot::host::MAX_DEPTH {
            return SnapshotValue::Truncated(Limit::Depth);
        }
        let Some(remaining) = self.remaining.checked_sub(1) else {
            return SnapshotValue::Truncated(Limit::Values);
        };
        self.remaining = remaining;
        if value.is_null() {
            return SnapshotValue::Null;
        }
        if value.is_omitted() {
            return SnapshotValue::OmittedArg;
        }
        if let Some(value) = value.as_boolean() {
            return SnapshotValue::Bool(value);
        }
        if let Some(value) = value.as_int() {
            return SnapshotValue::Int(value);
        }
        if let Some(value) = value.as_float() {
            return SnapshotValue::Float(value);
        }
        if let Some(value) = unsafe { bex2_heap::read_string_str(value) } {
            let Some(bytes) = self.bytes.checked_sub(value.len()) else {
                return SnapshotValue::Truncated(Limit::Bytes);
            };
            self.bytes = bytes;
            return self.builder.leaves().string_value(&value.into());
        }
        unsafe { self.object(value, depth) }
    }

    unsafe fn object(&mut self, value: Value, depth: usize) -> SnapshotValue {
        let Some(object) = value.as_ptr() else {
            return SnapshotValue::Truncated(Limit::Objects);
        };
        let address = object.addr().as_ptr().addr();
        let layout = unsafe { object.as_ref().layout() };
        if layout == ObjectLayout::Type {
            let ty = self.owned_type(unsafe { object.cast::<TypeObject>() });
            return SnapshotValue::Type(self.builder.leaves().ty(ty));
        }
        if layout == ObjectLayout::BigInt {
            let int = unsafe { object.cast::<BigIntObject>().as_ref() };
            let Some(size) = int.limbs().len().checked_mul(8) else {
                return SnapshotValue::Truncated(Limit::Bytes);
            };
            let Some(bytes) = self.bytes.checked_sub(size) else {
                return SnapshotValue::Truncated(Limit::Bytes);
            };
            self.bytes = bytes;
            // The native ABI stores signed limbs least-significant first.
            let bytes =
                unsafe { std::slice::from_raw_parts(int.limbs().as_ptr().cast::<u8>(), size) };
            return self.builder.leaves().bigint_from_signed_le(bytes);
        }
        if layout == ObjectLayout::Instance {
            let instance = unsafe { object.cast::<InstanceObject>().as_ref() };
            if unsafe { instance.class().as_ref() }.attrs().redact {
                return SnapshotValue::Redacted(RedactionReason::Declared);
            }
        }
        if layout == ObjectLayout::EnumVariant {
            let variant = unsafe { object.cast::<EnumVariantObject>().as_ref() };
            let enumeration = unsafe { variant.owner.as_ref() };
            let Some(declaration) = self.declaration(
                unsafe { variant.owner.cast::<Object>() },
                *enumeration.type_tag(),
                true,
            ) else {
                return SnapshotValue::Truncated(Limit::Objects);
            };
            return self
                .builder
                .leaves()
                .label(&(&*variant.name).into())
                .map_or(SnapshotValue::Truncated(Limit::Bytes), |name| {
                    SnapshotValue::Enum {
                        declaration,
                        variant: variant.index,
                        name,
                    }
                });
        }
        if let Some(&id) = self.objects.get(&address) {
            return SnapshotValue::Object(id);
        }
        let Some(reserved) = self.builder.leaves().reserve() else {
            return SnapshotValue::Truncated(Limit::Objects);
        };
        let id = reserved.id();
        self.objects.insert(address, id);
        let depth = depth + 1;
        let object = match layout {
            ObjectLayout::Array => {
                let (len, ptr) = unsafe { array(value) }.expect("array layout");
                if len > self.remaining {
                    SnapshotObject::Truncated(Limit::Values)
                } else {
                    let items: Vec<_> = (0..len)
                        .map(|i| unsafe { self.copy((*ptr.add(i)).get(), depth) })
                        .collect();
                    let element_type =
                        unsafe { (*object.addr().as_ptr().cast::<ArrayObject>()).ty };
                    let ty = self.owned_type(element_type);
                    let ty = self.builder.leaves().ty(ty);
                    self.builder.list(ty, items.into_iter(), |_, value| value)
                }
            }
            ObjectLayout::Tuple => {
                let tuple = unsafe { object.cast::<TupleObject>().as_ref() };
                let data = tuple.data();
                if data.len() > self.remaining {
                    SnapshotObject::Truncated(Limit::Values)
                } else {
                    let items: Vec<_> = data
                        .iter()
                        .map(|slot| unsafe { self.copy(slot.value, depth) })
                        .collect();
                    let types: Vec<_> = data.iter().map(|slot| self.owned_type(slot.ty)).collect();
                    self.builder
                        .tuple(types, items.into_iter(), |_, value| value)
                }
            }
            ObjectLayout::Bytes => {
                let bytes = unsafe { object.cast::<BytesObject>().as_ref() };
                let values = bytes.as_atomic_slice();
                if let Some(left) = self.bytes.checked_sub(values.len()) {
                    self.bytes = left;
                    let values: Vec<_> = values
                        .iter()
                        .map(|byte| byte.load(Ordering::Relaxed))
                        .collect();
                    self.builder.bytes(&values)
                } else {
                    SnapshotObject::Uint8ArrayTruncated {
                        original_len: values.len(),
                    }
                }
            }
            ObjectLayout::Map => {
                let entries: Vec<_> = unsafe { MapObject::entries(object.addr().as_ptr().cast()) }
                    .take(self.remaining / 2 + 1)
                    .collect();
                if entries.len() > self.remaining / 2 {
                    SnapshotObject::Truncated(Limit::Values)
                } else {
                    let entries: Vec<_> = entries
                        .into_iter()
                        .map(|(key, value, _)| unsafe {
                            (self.copy(key, depth), self.copy(value, depth))
                        })
                        .collect();
                    let map = object.addr().as_ptr().cast::<MapObject>();
                    let (key, value) = unsafe { ((*map).key_ty, (*map).value_ty) };
                    let key = self.owned_type(key);
                    let value = self.owned_type(value);
                    let key = self.builder.leaves().ty(key);
                    let value = self.builder.leaves().ty(value);
                    self.builder
                        .map(key, value, entries.into_iter(), |_, entry| entry)
                }
            }
            ObjectLayout::Instance => {
                let instance = unsafe { object.cast::<InstanceObject>().as_ref() };
                let class = unsafe { instance.class().as_ref() };
                let fields = class.fields();
                if fields.len() > self.remaining {
                    SnapshotObject::Truncated(Limit::Values)
                } else if let Some(declaration) = self.declaration(
                    unsafe { instance.class().cast::<Object>() },
                    *class.type_tag(),
                    false,
                ) {
                    let type_args = usize::from(*instance.type_args());
                    let fields: Vec<_> = fields
                        .iter()
                        .enumerate()
                        .map(|(i, field)| {
                            let value = if field.attrs.redact {
                                SnapshotValue::Redacted(RedactionReason::Declared)
                            } else {
                                // Check declaration redaction before touching the slot.
                                unsafe {
                                    self.copy(
                                        instance.get_slot_unchecked(type_args + i).get(),
                                        depth,
                                    )
                                }
                            };
                            ((&*field.name).into(), value)
                        })
                        .collect();
                    let types: Vec<_> = (0..type_args)
                        .map(|index| {
                            let value = unsafe { instance.get_slot_unchecked(index).get() };
                            value.as_ptr().map_or(OwnedType::Unknown, |ty| {
                                self.owned_type(unsafe { ty.cast::<TypeObject>() })
                            })
                        })
                        .collect();
                    self.builder
                        .instance(declaration, types, fields.into_iter(), |_, field| field)
                } else {
                    SnapshotObject::Truncated(Limit::Objects)
                }
            }
            _ => SnapshotObject::NonSnapshotableValue {},
        };
        self.builder.fill(reserved, object);
        SnapshotValue::Object(id)
    }

    fn declaration(
        &mut self,
        ptr: ThinPtr<Object>,
        tag: bex2_heap_types::TypeTag,
        is_enum: bool,
    ) -> Option<ObjectId> {
        let address = ptr.addr().as_ptr().addr();
        if let Some(&id) = self.declarations.get(&address) {
            return Some(id);
        }
        let name = type_name(ptr)?;
        let definition = self
            .definitions
            .get_or_encode(ptr)
            .map(|definition| self.builder.leaves().define(definition, &mut self.carried));
        let declaration = self.builder.declaration(
            &name,
            baml_type::typetag::TypeTag::from_i64(tag.raw().cast_signed()),
            is_enum,
            definition,
        );
        let id = self.builder.leaves().object(declaration)?;
        self.declarations.insert(address, id);
        Some(id)
    }

    fn owned_type(&mut self, ty: ThinPtr<TypeObject>) -> OwnedType {
        let ty = unsafe { &ty.as_ref().ty };
        baml_type::RecordedTy::from(ty.clone()).map_heads(&mut |head| {
            let tag = baml_type::typetag::TypeTag::from_i64(head.type_tag().raw().cast_signed());
            let ptr = head.declaration();
            if let Some(definition) = self.definitions.get_or_encode(ptr) {
                return TypeIdentity::Defined(
                    self.builder.leaves().define(definition, &mut self.carried),
                );
            }
            type_name(ptr).map_or(TypeIdentity::Unresolved(tag), |name| {
                TypeIdentity::Resolved(TaggedTypeName::new(tag, name))
            })
        })
    }
}

fn declaration_name(
    package: Option<ThinPtr<PackageObject>>,
    namespace: Option<&str>,
    name: &str,
) -> DeclarationName {
    let name = Name::new(name);
    match package {
        Some(package) => DeclarationName::Declared(TypeName::new(
            Name::new(&*unsafe { package.as_ref() }.claimed_name),
            namespace
                .into_iter()
                .flat_map(|path| path.split('.'))
                .map(Name::new)
                .collect(),
            name,
        )),
        None => DeclarationName::Anonymous(name),
    }
}

pub(super) fn type_name(declaration: ThinPtr<Object>) -> Option<DeclarationName> {
    Some(match unsafe { declaration.as_ref().layout() } {
        ObjectLayout::Class => {
            let class = unsafe { declaration.cast::<ClassObject>().as_ref() };
            declaration_name(
                *class.package(),
                class.namespace_path().as_deref(),
                class.name(),
            )
        }
        ObjectLayout::Enum => {
            let enm = unsafe { declaration.cast::<EnumObject>().as_ref() };
            declaration_name(*enm.package(), enm.namespace_path().as_deref(), enm.name())
        }
        ObjectLayout::Interface => {
            let interface = unsafe { declaration.cast::<InterfaceObject>().as_ref() };
            declaration_name(
                Some(*interface.package()),
                interface.namespace_path().as_deref(),
                interface.name(),
            )
        }
        ObjectLayout::TypeAlias => {
            let alias = unsafe { declaration.cast::<TypeAliasObject>().as_ref() };
            declaration_name(alias.package, alias.namespace_path.as_deref(), &alias.name)
        }
        _ => return None,
    })
}

pub(super) unsafe fn array(value: Value) -> Option<(usize, *const bex2_heap_types::SharedValue)> {
    if unsafe { bex2_abi::value_layout(value) } != Some(ObjectLayout::Array) {
        return None;
    }
    let array = value.as_ptr()?.addr().cast::<ArrayObject>().as_ptr();
    // Published as one 128-bit pair by array growth.
    let packed = unsafe { atomic_load_u128_relaxed((&raw const (*array).len).cast()) };
    fence(Ordering::Acquire);
    let bytes = packed.to_le_bytes();
    let (len, backing) = bytes.split_at(8);
    let len = usize::try_from(u64::from_le_bytes(len.try_into().ok()?)).ok()?;
    let backing = usize::try_from(u64::from_le_bytes(backing.try_into().ok()?)).ok()?;
    let data = unsafe {
        bex2_abi::array_storage_data_ptr(std::ptr::with_exposed_provenance_mut::<u8>(backing))
    };
    Some((len, data))
}
