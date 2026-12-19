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

#[derive(Clone, Debug)]
#[repr(u64)]
pub enum Object {
    Package(Box<Package>) = cell_tag(0),

    Function(Box<Function>) = cell_tag(1),

    Interface(Box<InterfaceDef>) = cell_tag(2),

    ImplRule(Box<RuntimeImplRule>) = cell_tag(3),

    Class(Box<Class>) = cell_tag(4),

    Instance = cell_tag(5),

    Enum(Box<Enum>) = cell_tag(6),

    TypeAlias(Box<TypeAliasDef>) = cell_tag(7),

    Variant(Variant) = cell_tag(8),

    Closure(Closure) = cell_tag(9),

    BoundMethod(BoundMethod) = cell_tag(10),

    GenericFunction(GenericFunction) = cell_tag(11),

    HostClosure(HostClosure) = cell_tag(12),

    Cell(Cell) = cell_tag(13),

    String(bex_str::BexStr) = cell_tag(14),

    Bigint(std::sync::Arc<num_bigint::BigInt>) = cell_tag(15),

    Uint8Array(Uint8ArrayContainer) = cell_tag(16),

    Array(Array) = cell_tag(17),

    Map(Map) = cell_tag(18),

    Tuple(crate::Tuple),

    Float(f64) = cell_tag(19),

    Future(crate::Future) = cell_tag(20),

    Int(i64) = cell_tag(25),

    RustInstance(RustInstance) = cell_tag(21),

    Type(Box<crate::types::TypeValue>) = cell_tag(22),

    Tombstone = cell_tag(23),

    #[cfg(feature = "heap_debug")]
    Sentinel(crate::types::SentinelKind) = cell_tag(24),
}

const _: () = assert!(
    std::mem::size_of::<Object>() <= 64,
    "Object enum size regression — expected <= 64 bytes"
);

impl Object {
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

    #[must_use]
    pub unsafe fn class_instance_at(
        ptr: HeapPtr,
    ) -> Option<(HeapPtr, &'static [crate::RealizedTy])> {
        match unsafe { ptr.get() } {
            Object::Instance => {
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

    #[cold]
    #[track_caller]
    pub fn tombstone_reached() -> ! {
        unreachable!("followed a reference to a tombstone: the object it named is gone")
    }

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

    #[inline]
    pub fn as_package(&self) -> Option<&Package> {
        match self {
            Object::Package(p) => Some(&**p),
            _ => None,
        }
    }

    #[inline]
    pub fn as_interface(&self) -> Option<&InterfaceDef> {
        match self {
            Object::Interface(i) => Some(&**i),
            _ => None,
        }
    }

    #[inline]
    pub fn as_impl_rule(&self) -> Option<&RuntimeImplRule> {
        match self {
            Object::ImplRule(r) => Some(&**r),
            _ => None,
        }
    }
}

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
    Bigint(
        #[borsh(
            serialize_with = "baml_base::core_types::borsh_bigint::serialize",
            deserialize_with = "baml_base::core_types::borsh_bigint::deserialize"
        )]
        num_bigint::BigInt,
    ),
    Uint8Array(Vec<u8>),
    Array(Box<crate::RealizedTy>, Vec<Value>),
    Map,
    Float(f64),
    Future(crate::Future),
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
                    "a `rust class` instance cannot be serialized",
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
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum ObjectType {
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
    RustInstance,
    Float,
    Int,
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
            Object::BoundMethod(_) => Self::Closure,
            Object::GenericFunction(_) => Self::Closure,
            Object::HostClosure(_) => Self::Closure,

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

#[derive(Clone, Copy)]
pub enum CleanupSubject {
    Instance(crate::InstanceRef),
    Rust {
        class: HeapPtr,
        latch: &'static CleanupLatch,
    },
}

impl CleanupSubject {
    #[must_use]
    pub unsafe fn at(ptr: HeapPtr) -> Option<Self> {
        match unsafe { ptr.get() } {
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

    #[must_use]
    pub fn class(self) -> HeapPtr {
        match self {
            Self::Instance(instance) => instance.class(),
            Self::Rust { class, .. } => class,
        }
    }

    #[must_use]
    pub fn begin(self) -> bool {
        match self {
            Self::Instance(instance) => instance.begin_cleanup(),
            Self::Rust { latch, .. } => latch.begin(),
        }
    }

    #[must_use]
    pub fn is_cleaned(self) -> bool {
        match self {
            Self::Instance(instance) => instance.is_cleaned(),
            Self::Rust { latch, .. } => latch.is_cleaned(),
        }
    }
}
