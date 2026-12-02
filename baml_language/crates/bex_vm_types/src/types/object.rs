use borsh::{BorshDeserialize, BorshSerialize};

use super::cell::cell_tag;
use crate::{
    ArrayContainer, BoundMethod, Class, CleanupLatch, Enum, Function, GenericFunction, HeapPtr,
    HostClosure, Uint8ArrayContainer, Value, Variant,
    types::{
        Array, Cell, Closure, FunctionType, FutureType, InterfaceDef, Map, Package,
        RuntimeImplRule, RustInstance, TypeAliasDef,
    },
};

/// Any data that the Baml program can reference and is allocated on heap.
///
/// `Vm` (in `bex_vm` crate) should own objects and give references to them to the running Baml
/// program. Internally, in the `Vm` code, note that by reference I don't mean
/// a Rust reference (& or &mut), but rather a [`usize`] that is used to index
/// into the `Vm::objects` pool.
///
/// Read `Vm::objects` for more information.
/// `repr(u64)` puts the variant tag in the first word, ahead of the payload,
/// and each tag sets [`OBJECT_BODY`](crate::OBJECT_BODY): the tag is the
/// header of the object's cell (see `types/cell.rs`).
#[derive(Clone, Debug)]
#[repr(u64)]
pub enum Object {
    /// Package object.
    Package(Box<Package>) = cell_tag(0),

    /// Function object.
    Function(Box<Function>) = cell_tag(1),

    /// Represents an interface definition. Not a value object.
    Interface(Box<InterfaceDef>) = cell_tag(2),

    /// Represents an implementation rule for an interface.
    ImplRule(Box<RuntimeImplRule>) = cell_tag(3),

    /// Class object.
    Class(Box<Class>) = cell_tag(4),

    /// What [`HeapPtr::get`](crate::HeapPtr::get) shows for a class
    /// instance. An instance lives in a cell of its own, never in an
    /// `Object` slot; read it through [`InstanceRef`](crate::InstanceRef).
    Instance = cell_tag(5),

    /// Enum object.
    Enum(Box<Enum>) = cell_tag(6),

    /// Type-alias object. A declaration, not a value — only recursive aliases
    /// reach the runtime, and they exist so a nominal reference can point at the
    /// indirection rather than expand it away.
    TypeAlias(Box<TypeAliasDef>) = cell_tag(7),

    /// Enum value object.
    Variant(Variant) = cell_tag(8),

    /// A closure: a function paired with captured variable cells.
    Closure(Closure) = cell_tag(9),

    /// A method bound to a specific receiver instance.
    /// Created by `MakeBoundMethod`. The receiver is inserted as `self`
    /// at call time by `CallIndirect`.
    BoundMethod(BoundMethod) = cell_tag(10),

    /// A generic function instantiation carrying concrete type arguments
    /// (`foo<int>` referenced as a value, not called). Pooled and interned at
    /// compile time so identical instantiations share one object
    /// (pointer-stable `foo<int> === foo<int>`). When called, the VM resolves
    /// `function` via the global table and seeds `frame.type_args` from
    /// `type_args`, so type-reifying bodies (`reflect.Type.of<T>`, json natives)
    /// work through the value.
    GenericFunction(GenericFunction) = cell_tag(11),

    /// A host-language callable bound to a BAML function type.
    ///
    /// Created at the FFI boundary when a `HostValue` is passed for a
    /// `RuntimeTy::Function` parameter. Calling it (`CallIndirect`) dispatches
    /// `SysOp::BamlHostCallHostValue`, which fires the bridge's
    /// `HostDispatchFn` and awaits the host's response.
    HostClosure(HostClosure) = cell_tag(12),

    /// A mutable cell holding a single captured value.
    Cell(Cell) = cell_tag(13),

    /// Heap allocated string backed by [`bex_str::BexStr`].
    ///
    /// `BexStr` avoids allocating for small strings (up to ~22 bytes inline)
    /// and reference-counts larger ones, making clone cheap.
    String(bex_str::BexStr) = cell_tag(14),

    /// Heap-allocated arbitrary-precision integer.
    ///
    /// `Value: Copy` so bigints must live on the heap behind an `Arc`. The
    /// `Arc` lets multiple values share the same allocation (e.g. after a
    /// `let y = x` assignment) without deep-copying the underlying digit slice.
    Bigint(std::sync::Arc<num_bigint::BigInt>) = cell_tag(15),

    /// Byte array (uint8array). Wrapped in [`Uint8ArrayContainer`] so the
    /// underlying `Vec<u8>` is protected by a [`LazyBiasedMutex`](`crate::lazy_biased_mutex::LazyBiasedMutex`) against
    /// racing mutation under `spawn`.
    Uint8Array(Uint8ArrayContainer) = cell_tag(16),

    /// List of values. Wrapped in [`ArrayContainer`] so the underlying
    /// `Vec<Value>` is protected by a [`LazyBiasedMutex`](`crate::lazy_biased_mutex::LazyBiasedMutex`) against racing
    /// mutation under `spawn`.
    Array(Array) = cell_tag(17),

    /// Map of values. Wrapped in [`crate::MapContainer`] so the underlying
    /// [`crate::MapData`] is protected by a [`LazyBiasedMutex`](`crate::lazy_biased_mutex::LazyBiasedMutex`) against racing
    /// mutation under `spawn`.
    Map(Map) = cell_tag(18),

    Tuple(crate::Tuple),

    /// Boxed 64-bit float. Floats are heap-allocated because `Value`
    /// itself is a single tagged 64-bit word with no inline encoding
    /// for full-precision f64. Allocation rate is low in practice —
    /// BAML programs are integer-and-object-heavy.
    Float(f64) = cell_tag(19),

    Future(crate::Future) = cell_tag(20),

    /// Boxed int: an `int` outside the inline range of `Value` (see
    /// [`Value::INLINE_INT_MIN`]). Built only by the heap's `int_value`, so an
    /// int with an inline encoding is never boxed.
    Int(i64) = cell_tag(25),

    /// An instance of a `@@rust_type` class: its class, its type arguments,
    /// and its Rust-owned state in place of fields. Unlike a field-backed
    /// instance, it is an object cell: its state is one Rust value, not a
    /// run of slots its class lays out.
    RustInstance(RustInstance) = cell_tag(21),

    /// A type descriptor value — wraps a [`crate::types::TypeValue`]. The
    /// described type is the whole of it: `==` is type equivalence, so a GC
    /// copy, a `baml.deep_copy`, and a wire round trip all denote the same
    /// type by construction.
    Type(Box<crate::types::TypeValue>) = cell_tag(22),

    /// What is in a cell reserved and not yet published
    /// (`bex_heap::Reservation`), or, under `heap_debug`, a cell a collection
    /// found dead. Nothing live points at a tombstone, except a member of a
    /// reserved group naming a sibling that is published before anything
    /// reads it; reaching one any other way is a use-after-free.
    Tombstone = cell_tag(23),

    #[cfg(feature = "heap_debug")]
    Sentinel(crate::types::SentinelKind) = cell_tag(24),
}

const _: () = assert!(
    std::mem::size_of::<Object>() <= 64,
    "Object enum size regression — expected <= 64 bytes"
);

impl Object {
    /// Whether this object is a value a BAML program can hold: a value of
    /// some BAML type, which a host may hand back as the reference it
    /// received. A declaration, a closure's capture cell or a runtime payload
    /// is the runtime's own and never a value by itself.
    #[must_use]
    pub fn is_first_class_value(&self) -> bool {
        match self {
            Object::Instance
            | Object::RustInstance(_)
            | Object::Variant(_)
            | Object::Function(_)
            | Object::Closure(_)
            | Object::BoundMethod(_)
            | Object::GenericFunction(_)
            | Object::HostClosure(_)
            | Object::String(_)
            | Object::Bigint(_)
            | Object::Uint8Array(_)
            | Object::Array(_)
            | Object::Tuple(_)
            | Object::Map(_)
            | Object::Float(_)
            | Object::Int(_)
            | Object::Future(_)
            | Object::Type(_) => true,
            Object::Package(_)
            | Object::Interface(_)
            | Object::ImplRule(_)
            | Object::Class(_)
            | Object::Enum(_)
            | Object::TypeAlias(_)
            | Object::Cell(_)
            | Object::Tombstone => false,
            #[cfg(feature = "heap_debug")]
            Object::Sentinel(_) => false,
        }
    }

    /// The class the instance at `ptr` belongs to and the type arguments it
    /// was built at, for a field-backed or a `@@rust_type` instance alike:
    /// what every class test (`is`, `match`, a typed `catch`) and every
    /// class-keyed dispatch asks of a value. A field-backed instance keeps
    /// both in its cell, so this reads the pointer, not an `Object`.
    ///
    /// # Safety
    ///
    /// As for [`HeapPtr::get`]: the cell must be live.
    #[must_use]
    pub unsafe fn class_instance_at(
        ptr: HeapPtr,
    ) -> Option<(HeapPtr, &'static [crate::RealizedTy])> {
        // SAFETY: the caller keeps the cell live.
        match unsafe { ptr.get() } {
            Object::Instance => {
                // SAFETY: as above; the tag says the cell is an instance.
                let instance = unsafe { crate::InstanceRef::of(ptr) }
                    .unwrap_or_else(|| unreachable!("an instance tag names an instance cell"));
                Some((instance.class(), instance.type_args()))
            }
            Object::RustInstance(instance) => Some((instance.class, &instance.class_type_args)),
            Object::Package(_)
            | Object::Function(_)
            | Object::Interface(_)
            | Object::ImplRule(_)
            | Object::Class(_)
            | Object::Enum(_)
            | Object::TypeAlias(_)
            | Object::Variant(_)
            | Object::Closure(_)
            | Object::BoundMethod(_)
            | Object::GenericFunction(_)
            | Object::HostClosure(_)
            | Object::Cell(_)
            | Object::String(_)
            | Object::Bigint(_)
            | Object::Uint8Array(_)
            | Object::Array(_)
            | Object::Map(_)
            | Object::Tuple(_)
            | Object::Float(_)
            | Object::Int(_)
            | Object::Future(_)
            | Object::Type(_)
            | Object::Tombstone => None,
            #[cfg(feature = "heap_debug")]
            Object::Sentinel(_) => None,
        }
    }

    /// The failure for code that followed a reference and found an
    /// [`Object::Tombstone`]. Code that walks slots by position never calls
    /// this: a tombstone there is expected and simply has no contents.
    #[cold]
    #[track_caller]
    pub fn tombstone_reached() -> ! {
        unreachable!("followed a reference to a tombstone: the object it named is gone")
    }

    /// The qualified name of a nominal declaration, if it has one: its path
    /// under its package's display name, put together on demand (see
    /// `declaration_name`). An anonymous (runtime-created) declaration has
    /// none. Display and boundary spelling only — never an identity.
    #[must_use]
    pub fn declaration_name(&self) -> Option<baml_type::TypeName> {
        match self {
            Object::Class(class) => class.name().declared().cloned(),
            Object::Enum(enm) => enm.name().declared().cloned(),
            Object::Interface(interface) => interface.name().declared().cloned(),
            Object::TypeAlias(alias) => alias.name().declared().cloned(),
            _ => None,
        }
    }

    /// The tag under which this object can head a nominal type, or `None`
    /// when it is not a declaration.
    #[must_use]
    pub fn declaration_tag(&self) -> Option<baml_type::typetag::TypeTag> {
        match self {
            Object::Class(class) => Some(class.type_tag),
            Object::Enum(enm) => Some(enm.type_tag),
            Object::Interface(interface) => Some(interface.type_tag),
            Object::TypeAlias(alias) => Some(alias.type_tag),
            Object::Function(_)
            | Object::GenericFunction(_)
            | Object::String(_)
            | Object::Bigint(_)
            | Object::Uint8Array(_)
            | Object::Type(_)
            | Object::Package(_)
            | Object::ImplRule(_)
            | Object::Instance
            | Object::Variant(_)
            | Object::Closure(_)
            | Object::BoundMethod(_)
            | Object::HostClosure(_)
            | Object::Cell(_)
            | Object::Array(_)
            | Object::Tuple(_)
            | Object::Map(_)
            | Object::Float(_)
            | Object::Int(_)
            | Object::Future(_)
            | Object::RustInstance(_)
            | Object::Tombstone => None,
            #[cfg(feature = "heap_debug")]
            Object::Sentinel(_) => None,
        }
    }

    /// Give a declaration the tag it heads types by; `false` when this
    /// object is not a declaration and nothing was assigned.
    pub fn assign_declaration_tag(&mut self, tag: baml_type::typetag::TypeTag) -> bool {
        match self {
            Object::Class(class) => class.type_tag = tag,
            Object::Enum(enm) => enm.type_tag = tag,
            Object::Interface(interface) => interface.type_tag = tag,
            Object::TypeAlias(alias) => alias.type_tag = tag,
            Object::Function(_)
            | Object::GenericFunction(_)
            | Object::String(_)
            | Object::Bigint(_)
            | Object::Uint8Array(_)
            | Object::Type(_)
            | Object::Package(_)
            | Object::ImplRule(_)
            | Object::Instance
            | Object::Variant(_)
            | Object::Closure(_)
            | Object::BoundMethod(_)
            | Object::HostClosure(_)
            | Object::Cell(_)
            | Object::Array(_)
            | Object::Tuple(_)
            | Object::Map(_)
            | Object::Float(_)
            | Object::Int(_)
            | Object::Future(_)
            | Object::RustInstance(_)
            | Object::Tombstone => return false,
            #[cfg(feature = "heap_debug")]
            Object::Sentinel(_) => return false,
        }
        true
    }

    /// The inner [`Package`] if this is an [`Object::Package`].
    #[inline]
    pub fn as_package(&self) -> Option<&Package> {
        match self {
            Object::Package(p) => Some(&**p),
            _ => None,
        }
    }

    /// The inner [`InterfaceDef`] if this is an [`Object::Interface`].
    #[inline]
    pub fn as_interface(&self) -> Option<&InterfaceDef> {
        match self {
            Object::Interface(i) => Some(&**i),
            _ => None,
        }
    }

    /// The inner [`RuntimeImplRule`] if this is an [`Object::ImplRule`].
    #[inline]
    pub fn as_impl_rule(&self) -> Option<&RuntimeImplRule> {
        match self {
            Object::ImplRule(r) => Some(&**r),
            _ => None,
        }
    }
}

// Custom borsh for Object: runtime-only trait objects cannot be serialized
// and should never appear in a compiled Program.
#[derive(BorshSerialize, BorshDeserialize)]
enum ObjectWire {
    Function(Box<Function>),
    Interface(Box<InterfaceDef>),
    ImplRule(Box<RuntimeImplRule>),
    Class(Box<Class>),
    Instance,
    Enum(Box<Enum>),
    TypeAlias(Box<TypeAliasDef>),
    Variant(Variant),
    Closure(Closure),
    BoundMethod(BoundMethod),
    GenericFunction(GenericFunction),
    Cell(Cell),
    String(String),
    // `Arc<BigInt>` isn't directly Borsh-derivable (and we want the same
    // wire form `ConstValue::Bigint` uses), so the proxy holds the inner
    // `BigInt` by value. `num_bigint::BigInt` has no native borsh impl, so
    // route through `baml_base::core_types::borsh_bigint`.
    Bigint(
        #[borsh(
            serialize_with = "baml_base::core_types::borsh_bigint::serialize",
            deserialize_with = "baml_base::core_types::borsh_bigint::deserialize"
        )]
        num_bigint::BigInt,
    ),
    Uint8Array(Vec<u8>),
    Array(Box<crate::RealizedTy>, Vec<Value>),
    // Reserved tag. Runtime maps need VM Hash callbacks to rebuild their index.
    Map,
    Float(f64),
    Future(crate::Future),
    /// Carries the described type, which is the whole of a `type` value: two
    /// `type` values are the same type exactly when their payloads are
    /// equivalent, so a round trip through this form is lossless. No compiled
    /// `Program` bakes an `Object::Type` into its object pool today
    /// (`ConstValue::Type` templates materialize through the VM's `LoadType`),
    /// so this round trip is exercised only by unit/link tooling.
    Type(Box<crate::RealizedTy>),
    Tuple(Vec<crate::RealizedTy>, Vec<Value>),
    Int(i64),
}

impl BorshSerialize for Object {
    fn serialize<W: std::io::Write>(&self, writer: &mut W) -> std::io::Result<()> {
        let proxy = match self {
            Self::Function(v) => ObjectWire::Function(v.clone()),
            Self::Interface(v) => ObjectWire::Interface(v.clone()),
            Self::Package(_) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "a package object has no wire form; `ProgramPackage` is its wire twin",
                ));
            }
            Self::ImplRule(v) => ObjectWire::ImplRule(v.clone()),
            Self::Class(v) => ObjectWire::Class(v.clone()),
            Self::Instance => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "an instance has no wire form",
                ));
            }
            Self::Enum(v) => ObjectWire::Enum(v.clone()),
            Self::TypeAlias(v) => ObjectWire::TypeAlias(v.clone()),
            Self::Variant(v) => ObjectWire::Variant(v.clone()),
            Self::Closure(v) => ObjectWire::Closure(v.clone()),
            Self::BoundMethod(v) => ObjectWire::BoundMethod(v.clone()),
            Self::GenericFunction(v) => ObjectWire::GenericFunction(v.clone()),
            Self::Cell(v) => ObjectWire::Cell(v.clone()),
            Self::String(v) => ObjectWire::String(v.to_string()),
            Self::Bigint(v) => ObjectWire::Bigint((**v).clone()),
            Self::Uint8Array(v) => ObjectWire::Uint8Array(v.lock().clone()),
            Self::Array(v) => ObjectWire::Array(v.element_ty.clone(), v.data.lock().clone()),
            Self::Map(_) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "runtime maps cannot be serialized; hash indexes require the VM",
                ));
            }
            Self::Float(v) => ObjectWire::Float(*v),
            Self::Int(v) => ObjectWire::Int(*v),
            Self::Future(v) => ObjectWire::Future(v.clone()),
            Self::Type(v) => ObjectWire::Type(Box::new(v.ty.clone())),
            Self::Tuple(v) => ObjectWire::Tuple(v.element_tys.to_vec(), v.slot_values().collect()),
            Self::RustInstance(_) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "a `@@rust_type` instance cannot be serialized",
                ));
            }
            Self::HostClosure(_) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "HostClosure cannot be serialized",
                ));
            }
            Self::Tombstone => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "Tombstone cannot be serialized",
                ));
            }
            #[cfg(feature = "heap_debug")]
            Self::Sentinel(_) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "Sentinel cannot be serialized",
                ));
            }
        };
        proxy.serialize(writer)
    }
}

impl BorshDeserialize for Object {
    fn deserialize_reader<R: std::io::Read>(reader: &mut R) -> std::io::Result<Self> {
        let proxy = ObjectWire::deserialize_reader(reader)?;
        Ok(match proxy {
            ObjectWire::Function(v) => Self::Function(v),
            ObjectWire::Interface(v) => Self::Interface(v),
            ObjectWire::ImplRule(v) => Self::ImplRule(v),
            ObjectWire::Class(v) => Self::Class(v),
            ObjectWire::Instance => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "an instance has no wire form",
                ));
            }
            ObjectWire::Enum(v) => Self::Enum(v),
            ObjectWire::TypeAlias(v) => Self::TypeAlias(v),
            ObjectWire::Variant(v) => Self::Variant(v),
            ObjectWire::Closure(v) => Self::Closure(v),
            ObjectWire::BoundMethod(v) => Self::BoundMethod(v),
            ObjectWire::GenericFunction(v) => Self::GenericFunction(v),
            ObjectWire::Cell(v) => Self::Cell(v),
            ObjectWire::String(v) => Self::String(bex_str::BexStr::from(v)),
            ObjectWire::Bigint(v) => Self::Bigint(std::sync::Arc::new(v)),
            ObjectWire::Uint8Array(v) => Self::Uint8Array(Uint8ArrayContainer::new(v)),
            ObjectWire::Array(ty, data) => Self::Array(Array {
                element_ty: ty,
                data: ArrayContainer::new(data),
            }),
            ObjectWire::Map => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "runtime maps cannot be deserialized; hash indexes require the VM",
                ));
            }
            ObjectWire::Float(v) => Self::Float(v),
            ObjectWire::Int(v) => Self::Int(v),
            ObjectWire::Future(v) => Self::Future(v),
            ObjectWire::Type(v) => Self::Type(Box::new(crate::types::TypeValue::new(*v))),
            ObjectWire::Tuple(tys, data) => Self::Tuple(
                crate::Tuple::new(tys, data)
                    .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?,
            ),
        })
    }
}

impl std::fmt::Display for Object {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Object::Function(function) => function.fmt(f),
            Object::Interface(interface) => write!(f, "<interface {}>", interface.name()),
            Object::Package(_) => write!(f, "<package>"),
            Object::ImplRule(_) => write!(f, "<impl_rule>"),
            Object::Class(class) => class.fmt(f),
            Object::Instance => write!(f, "<instance>"),
            Object::Enum(enm) => enm.fmt(f),
            Object::TypeAlias(alias) => alias.fmt(f),
            Object::Variant(value) => value.fmt(f),
            Object::Closure(closure) => {
                let captures_len = closure.captures.len();
                write!(f, "<closure captures={captures_len}>")
            }
            Object::BoundMethod(_) => write!(f, "<bound_method>"),
            Object::GenericFunction(gf) => {
                write!(f, "<generic_function type_args={}>", gf.type_args.len())
            }
            Object::HostClosure(_) => write!(f, "<host_closure>"),
            Object::Cell(cell) => write!(f, "<cell {}>", cell.load()),
            Object::String(string) => string.fmt(f),
            Object::Bigint(bi) => write!(f, "{bi}"),
            Object::Uint8Array(bytes) => write!(f, "<uint8array len={}>", bytes.len()),
            Object::Array(array) => write!(
                f,
                "<array[{}] len={}>",
                array.element_ty,
                array.data.lock().len()
            ),
            Object::Map(map) => write!(
                f,
                "<map[{}: {}] len={}>",
                map.key_ty,
                map.value_ty,
                map.data.lock().len()
            ),
            Object::Tuple(tuple) => write!(f, "<tuple len={}>", tuple.len()),
            Object::RustInstance(instance) => instance.fmt(f),
            Object::Type(tv) => write!(f, "<type: {}>", tv.ty),
            Object::Future(future) => write!(f, "{}", future.read()),
            Object::Float(v) => write!(f, "{v}"),
            Object::Int(v) => write!(f, "{v}"),
            Object::Tombstone => write!(f, "<tombstone>"),
            #[cfg(feature = "heap_debug")]
            Object::Sentinel(kind) => write!(f, "<sentinel {kind:?}>"),
            // Object::BamlType(type_ir) => write!(f, "<baml type: {type_ir}>"),
        }
    }
}
/// Object type lattice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum ObjectType {
    /// Top type of the lattice. It is castable to any of the other
    /// types.
    Any,
    Instance,
    Uint8Array,
    Array,
    Map,
    Function(FunctionType),
    Interface,
    Package,
    ImplRule,
    Closure,
    Cell,
    Class,
    String,
    Bigint,
    Enum,
    TypeAlias,
    Variant,
    Future(FutureType),
    Type,
    /// An instance of a `@@rust_type` class.
    RustInstance,
    Float,
    Int,
    /// Not a value: the slot's object is gone. See [`Object::Tombstone`].
    Tombstone,
    Tuple,
}

impl ObjectType {
    pub fn of(ob: &Object) -> Self {
        match ob {
            Object::Function(func) => Self::Function(FunctionType::from(&func.kind)),
            Object::Interface(_) => Self::Interface,
            Object::Package(_) => Self::Package,
            Object::ImplRule(_) => Self::ImplRule,
            Object::Closure(_) => Self::Closure,
            Object::BoundMethod(_) => Self::Closure, // Treat as callable like closures
            Object::GenericFunction(_) => Self::Closure, // Callable like closures
            Object::HostClosure(_) => Self::Closure, // Callable like closures

            Object::Cell(_) => Self::Cell,
            Object::Class(_) => Self::Class,
            Object::Instance => Self::Instance,
            Object::Enum(_) => Self::Enum,
            Object::TypeAlias(_) => Self::TypeAlias,
            Object::Variant(_) => Self::Enum,
            Object::String(_) => Self::String,
            Object::Bigint(_) => Self::Bigint,
            Object::Uint8Array(_) => Self::Uint8Array,
            Object::Array(_) => Self::Array,
            Object::Map(_) => Self::Map,
            Object::Tuple(_) => Self::Tuple,
            Object::RustInstance(_) => Self::RustInstance,
            Object::Type(_) => Self::Type,
            Object::Future(fut) => Self::Future(fut.into()),
            Object::Float(_) => Self::Float,
            Object::Int(_) => Self::Int,
            Object::Tombstone => Self::Tombstone,
            #[cfg(feature = "heap_debug")]
            Object::Sentinel(_) => Self::Any,
            // Object::BamlType(_) => Self::Any, // TODO
        }
    }
}

impl From<FutureType> for ObjectType {
    fn from(value: FutureType) -> Self {
        ObjectType::Future(value)
    }
}

impl From<FunctionType> for ObjectType {
    fn from(value: FunctionType) -> Self {
        ObjectType::Function(value)
    }
}

impl std::fmt::Display for ObjectType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ObjectType::Any => write!(f, "any"),
            ObjectType::Instance => write!(f, "instance"),
            ObjectType::Array => write!(f, "array"),
            ObjectType::Map => write!(f, "map"),
            ObjectType::Function(function_type) => write!(f, "{function_type}"),
            ObjectType::Interface => write!(f, "interface"),
            ObjectType::Package => write!(f, "package"),
            ObjectType::ImplRule => write!(f, "impl_rule"),
            ObjectType::Closure => write!(f, "closure"),
            ObjectType::Cell => write!(f, "cell"),
            ObjectType::Class => write!(f, "class"),
            ObjectType::Enum => write!(f, "enum"),
            ObjectType::TypeAlias => write!(f, "type_alias"),
            ObjectType::Variant => write!(f, "variant"),
            ObjectType::Future(future_type) => write!(f, "{future_type}"),
            ObjectType::String => write!(f, "string"),
            ObjectType::Bigint => write!(f, "bigint"),
            ObjectType::Uint8Array => write!(f, "uint8array"),
            ObjectType::Type => write!(f, "type"),
            ObjectType::RustInstance => write!(f, "rust_instance"),
            ObjectType::Float => write!(f, "float"),
            ObjectType::Int => write!(f, "int"),
            ObjectType::Tombstone => write!(f, "tombstone"),
            ObjectType::Tuple => write!(f, "tuple"),
        }
    }
}

#[cfg(test)]
mod wire_tests {
    use borsh::BorshDeserialize;

    use super::*;
    use crate::types::TypeValue;

    #[test]
    fn runtime_maps_do_not_persist_cached_hashes() {
        for data in [
            crate::MapData::new(),
            crate::MapData::from_hashed_entries([(123, Value::int(1), Value::int(2))]),
        ] {
            let object = Object::Map(Map::new(
                crate::RealizedTy::int(),
                crate::RealizedTy::int(),
                data,
            ));
            let error = borsh::to_vec(&object).expect_err("runtime map has no artifact wire form");
            assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
            assert!(
                error
                    .to_string()
                    .contains("runtime maps cannot be serialized")
            );
        }
    }

    #[test]
    fn reserved_map_wire_tag_is_rejected_without_changing_later_tags() {
        let encoded = borsh::to_vec(&ObjectWire::Map).unwrap();
        assert_eq!(encoded, vec![16]);
        let error = Object::try_from_slice(&encoded).expect_err("runtime map tag is reserved");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(
            error
                .to_string()
                .contains("runtime maps cannot be deserialized")
        );
        let float = borsh::to_vec(&Object::Float(1.0)).unwrap();
        assert_eq!(float[0], 17);
        assert!(matches!(
            Object::try_from_slice(&float),
            Ok(Object::Float(1.0))
        ));
    }

    #[test]
    fn type_wire_round_trips_the_described_type() {
        let ty = crate::RealizedTy::list(crate::RealizedTy::string());
        let object = Object::Type(Box::new(TypeValue::new(ty.clone())));

        let encoded_object = borsh::to_vec(&object).expect("type object serializes");
        let encoded_legacy_shape =
            borsh::to_vec(&ObjectWire::Type(Box::new(ty.clone()))).expect("wire proxy serializes");
        assert_eq!(
            encoded_object, encoded_legacy_shape,
            "an Object::Type encodes exactly as its described type"
        );

        let decoded = Object::try_from_slice(&encoded_object).expect("type object deserializes");
        let Object::Type(type_value) = decoded else {
            panic!("decoded object should be a type")
        };
        assert_eq!(type_value.ty, ty);
    }
}

/// The instance a BEP-042 `cleanup` finalizer runs on: its class and its
/// run-once latch. Field-backed and `@@rust_type` instances both qualify, so
/// the collector and the run-once guard read every instance the same way;
/// whether the class has a finalizer is the class's to say.
#[derive(Clone, Copy)]
pub enum CleanupSubject {
    /// A field-backed instance, whose latch is its cell header's
    /// [`CLEANED`](crate::CLEANED) bit.
    Instance(crate::InstanceRef),
    /// A `@@rust_type` instance, an object cell whose header is its variant
    /// tag, so its latch is inline.
    Rust {
        class: HeapPtr,
        latch: &'static CleanupLatch,
    },
}

impl CleanupSubject {
    /// The cleanup subject at `ptr`, if it is an instance.
    ///
    /// # Safety
    ///
    /// As for [`HeapPtr::get`]: the cell must be live.
    #[must_use]
    pub unsafe fn at(ptr: HeapPtr) -> Option<Self> {
        // SAFETY: the caller keeps the cell live.
        match unsafe { ptr.get() } {
            // SAFETY: as above; the tag says the cell is an instance.
            Object::Instance => Some(Self::Instance(
                unsafe { crate::InstanceRef::of(ptr) }
                    .unwrap_or_else(|| unreachable!("an instance tag names an instance cell")),
            )),
            Object::RustInstance(instance) => Some(Self::Rust {
                class: instance.class,
                latch: &instance.cleaned,
            }),
            Object::Package(_)
            | Object::Function(_)
            | Object::Interface(_)
            | Object::ImplRule(_)
            | Object::Class(_)
            | Object::Enum(_)
            | Object::TypeAlias(_)
            | Object::Variant(_)
            | Object::Closure(_)
            | Object::BoundMethod(_)
            | Object::GenericFunction(_)
            | Object::HostClosure(_)
            | Object::Cell(_)
            | Object::String(_)
            | Object::Bigint(_)
            | Object::Uint8Array(_)
            | Object::Array(_)
            | Object::Map(_)
            | Object::Tuple(_)
            | Object::Float(_)
            | Object::Int(_)
            | Object::Future(_)
            | Object::Type(_)
            | Object::Tombstone => None,
            #[cfg(feature = "heap_debug")]
            Object::Sentinel(_) => None,
        }
    }

    /// The class whose `cleanup` runs.
    #[must_use]
    pub fn class(self) -> HeapPtr {
        match self {
            Self::Instance(instance) => instance.class(),
            Self::Rust { class, .. } => class,
        }
    }

    /// Test-and-set the latch on cleanup entry: `true` iff this call is the
    /// first, which runs the body.
    #[must_use]
    pub fn begin(self) -> bool {
        match self {
            Self::Instance(instance) => instance.begin_cleanup(),
            Self::Rust { latch, .. } => latch.begin(),
        }
    }

    /// Whether cleanup has started.
    #[must_use]
    pub fn is_cleaned(self) -> bool {
        match self {
            Self::Instance(instance) => instance.is_cleaned(),
            Self::Rust { latch, .. } => latch.is_cleaned(),
        }
    }
}
