//! What a scion's code may refer to outside itself: one of the runtime's
//! own `baml_rt_*` functions, or a C library routine the code generator calls
//! on the code's behalf.
//!
//! Each is identified by a number, not by a name. A number only means the
//! same thing to the compiler that wrote it and the runtime that reads it
//! if both were built from the same declarations, which is what
//! [`RuntimeAbi`] is for: a scion records the one it was compiled against,
//! and only a runtime with the same one can graft it.

use borsh::{BorshDeserialize, BorshSerialize};

use crate::runtime_imports::{
    AbiType, Availability, RUNTIME_IMPORTS, RtImport, RtKind, RtRet, RuntimeImport,
};

/// Stable identifier for a `baml_rt_*` runtime function in a scion's fixup table.
pub type RuntimeFunctionId = RtImport;

/// Something outside a scion that its code refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum RuntimeSymbol {
    Function(RuntimeFunctionId),
    CRoutine(CRoutine),
}

impl RtImport {
    /// The runtime function compiled code imports as `name`, or `None` if the
    /// runtime has none by that name.
    pub fn from_name(name: &str) -> Option<Self> {
        RUNTIME_IMPORTS
            .iter()
            .find(|imp| imp.symbol == name)
            .map(|imp| imp.id)
    }

    /// Descriptor for this runtime function.
    pub const fn function(self) -> &'static RuntimeImport {
        self.entry()
    }
}

// Not derived: a derived enum tag is one byte, which >255 functions would outgrow.
impl BorshSerialize for RtImport {
    fn serialize<W: borsh::io::Write>(&self, writer: &mut W) -> borsh::io::Result<()> {
        let index = u16::try_from(*self as usize).map_err(|_| {
            borsh::io::Error::new(
                borsh::io::ErrorKind::InvalidInput,
                "runtime function index overflows u16",
            )
        })?;
        index.serialize(writer)
    }
}

impl BorshDeserialize for RtImport {
    fn deserialize_reader<R: borsh::io::Read>(reader: &mut R) -> borsh::io::Result<Self> {
        let index = u16::deserialize_reader(reader)?;
        RUNTIME_IMPORTS
            .get(usize::from(index))
            .map(|imp| imp.id)
            .ok_or_else(|| {
                borsh::io::Error::new(
                    borsh::io::ErrorKind::InvalidData,
                    "not the number of a runtime function",
                )
            })
    }
}

/// A C library routine the code generator may call on the code's behalf: to
/// copy or compare memory, or for arithmetic the processor has no
/// instruction for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum CRoutine {
    Memcmp,
    Memcpy,
    Memmove,
    Memset,
    Ceil,
    Ceilf,
    Floor,
    Floorf,
    Fma,
    Fmaf,
    Nearbyint,
    Nearbyintf,
    Trunc,
    Truncf,
}

impl CRoutine {
    /// Every routine, in the order of their numbers.
    pub const ALL: &'static [Self] = &[
        Self::Memcmp,
        Self::Memcpy,
        Self::Memmove,
        Self::Memset,
        Self::Ceil,
        Self::Ceilf,
        Self::Floor,
        Self::Floorf,
        Self::Fma,
        Self::Fmaf,
        Self::Nearbyint,
        Self::Nearbyintf,
        Self::Trunc,
        Self::Truncf,
    ];

    /// What the C library calls it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Memcmp => "memcmp",
            Self::Memcpy => "memcpy",
            Self::Memmove => "memmove",
            Self::Memset => "memset",
            Self::Ceil => "ceil",
            Self::Ceilf => "ceilf",
            Self::Floor => "floor",
            Self::Floorf => "floorf",
            Self::Fma => "fma",
            Self::Fmaf => "fmaf",
            Self::Nearbyint => "nearbyint",
            Self::Nearbyintf => "nearbyintf",
            Self::Trunc => "trunc",
            Self::Truncf => "truncf",
        }
    }
}

/// Increase this when compiled code has to read or write a heap object in a new
/// way, so that a package compiled the old way is refused.
///
/// 1: the storage of an array whose elements all have the same tag is packed.
const HEAP_LAYOUT_REVISION: usize = 1;

/// A digest of what every [`RuntimeSymbol`] number stands for: each runtime
/// function's name, its parameter/result ABI types, return shape, calling
/// convention kind, effects, and availability; then each C routine.
///
/// Two builds with the same digest agree on the runtime symbol numbering,
/// calling conventions, and [`HEAP_LAYOUT_REVISION`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct RuntimeAbi(u64);

impl RuntimeAbi {
    /// The digest of this build's runtime symbol table.
    pub const CURRENT: Self = Self::of(RUNTIME_IMPORTS, CRoutine::ALL);

    const fn of(functions: &[RuntimeImport], routines: &[CRoutine]) -> Self {
        let mut digest = Fnv1a::new().number(HEAP_LAYOUT_REVISION);
        let mut index = 0;
        while index < functions.len() {
            let function = &functions[index];
            digest = digest
                .text(function.symbol)
                .abi_types(function.params)
                .abi_types(function.results)
                .byte(match function.kind {
                    RtKind::Anchored => 0,
                    RtKind::Leaf => 1,
                    RtKind::Naked => 2,
                })
                .byte(match function.ret {
                    RtRet::Void => 0,
                    RtRet::Int => 1,
                    RtRet::Bool => 2,
                    RtRet::WordBool => 3,
                    RtRet::Float => 4,
                    RtRet::Pair => 5,
                    RtRet::Out => 6,
                    RtRet::Resumable => 7,
                    RtRet::Prepared => 8,
                })
                .byte(match function.availability {
                    Availability::Always => 0,
                    Availability::NativeAsync => 1,
                    Availability::PackMain => 2,
                })
                .byte(
                    (if function.effects.may_collect() { 1 } else { 0 })
                        | (if function.effects.may_throw() { 2 } else { 0 })
                        | (if function.effects.may_suspend() { 4 } else { 0 })
                        | (if function.effects.calls_baml() { 8 } else { 0 }),
                );
            index += 1;
        }
        let mut index = 0;
        while index < routines.len() {
            digest = digest.text(routines[index].name());
            index += 1;
        }
        Self(digest.0)
    }
}

/// The 64-bit FNV-1a hash: fixed, so a digest means the same in every build.
struct Fnv1a(u64);

impl Fnv1a {
    const fn new() -> Self {
        Self(0xcbf2_9ce4_8422_2325)
    }

    const fn byte(self, byte: u8) -> Self {
        Self((self.0 ^ byte as u64).wrapping_mul(0x0000_0100_0000_01b3))
    }

    const fn bytes(mut self, bytes: &[u8]) -> Self {
        let mut index = 0;
        while index < bytes.len() {
            self = self.byte(bytes[index]);
            index += 1;
        }
        self
    }

    /// A number, as 8 bytes whatever the build's word size.
    const fn number(self, number: usize) -> Self {
        self.bytes(&(number as u64).to_le_bytes())
    }

    /// A string and where it ends, so that two strings in a row are not
    /// read as one.
    const fn text(self, text: &str) -> Self {
        self.number(text.len()).bytes(text.as_bytes())
    }

    const fn abi_types(mut self, types: &[AbiType]) -> Self {
        self = self.number(types.len());
        let mut index = 0;
        while index < types.len() {
            self = self.byte(match types[index] {
                AbiType::Ptr => 0,
                AbiType::Usize => 1,
                AbiType::I64 => 2,
                AbiType::I32 => 3,
                AbiType::I8 => 4,
                AbiType::F64 => 5,
                AbiType::Value => 6,
            });
            index += 1;
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_routine_is_listed_at_its_number() {
        for (index, routine) in CRoutine::ALL.iter().enumerate() {
            assert_eq!(
                borsh::to_vec(routine).unwrap(),
                [u8::try_from(index).unwrap()]
            );
        }
        let past = u8::try_from(CRoutine::ALL.len()).unwrap();
        assert!(borsh::from_slice::<CRoutine>(&[past]).is_err());
    }

    #[test]
    fn every_function_is_found_by_its_name_and_roundtrips_borsh() {
        for imp in RUNTIME_IMPORTS {
            assert_eq!(RuntimeFunctionId::from_name(imp.symbol), Some(imp.id));
            let encoded = borsh::to_vec(&imp.id).unwrap();
            assert_eq!(encoded.len(), 2);
            assert_eq!(
                borsh::from_slice::<RuntimeFunctionId>(&encoded).unwrap(),
                imp.id
            );
        }
        assert_eq!(RuntimeFunctionId::from_name("baml_rt_does_not_exist"), None);
        let past = u16::try_from(RUNTIME_IMPORTS.len()).unwrap().to_le_bytes();
        assert!(borsh::from_slice::<RuntimeFunctionId>(&past).is_err());
    }

    #[test]
    fn runtime_abi_changes_when_a_declaration_changes() {
        let mut modified = RUNTIME_IMPORTS.to_vec();
        modified[0].symbol = "baml_rt_renamed";
        assert_ne!(
            RuntimeAbi::CURRENT,
            RuntimeAbi::of(&modified, CRoutine::ALL)
        );
    }
}
