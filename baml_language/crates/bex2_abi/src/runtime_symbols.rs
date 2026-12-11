//! What a scion's code may refer to outside itself: one of the runtime's
//! own functions, or a C library routine the code generator calls on the
//! code's behalf.
//!
//! Each is identified by a number, not by a name. A number only means the
//! same thing to the compiler that wrote it and the runtime that reads it
//! if both were built from the same declarations, which is what
//! [`RuntimeAbi`] is for: a scion records the one it was compiled against,
//! and only a runtime with the same one can graft it.

use borsh::{BorshDeserialize, BorshSerialize};

use crate::runtime_functions::{
    AbiClass, AbiValue, RuntimeFunction, RuntimeFunctionClass, RuntimeFunctionId,
};

/// Something outside a scion that its code refers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum RuntimeSymbol {
    Function(RuntimeFunctionId),
    CRoutine(CRoutine),
}

impl RuntimeFunctionId {
    /// The function compiled code imports as `name`, or `None` if the
    /// runtime has none by that name.
    pub fn from_name(name: &str) -> Option<Self> {
        // The functions are in the order of their names.
        let index = RuntimeFunction::ALL
            .binary_search_by_key(&name, |function| function.name)
            .ok()?;
        Some(Self::ALL[index])
    }

    pub fn function(self) -> &'static RuntimeFunction {
        &RuntimeFunction::ALL[self as usize]
    }
}

// Not derived: a derived number is one byte, which 256 functions outgrow.
impl BorshSerialize for RuntimeFunctionId {
    fn serialize<W: borsh::io::Write>(&self, writer: &mut W) -> borsh::io::Result<()> {
        (*self as u16).serialize(writer)
    }
}

impl BorshDeserialize for RuntimeFunctionId {
    fn deserialize_reader<R: borsh::io::Read>(reader: &mut R) -> borsh::io::Result<Self> {
        let index = u16::deserialize_reader(reader)?;
        Self::ALL.get(usize::from(index)).copied().ok_or_else(|| {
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

/// A digest of what every [`RuntimeSymbol`] number stands for: each runtime
/// function's name, the types its declaration spells, how each of them is
/// passed and how large it is, and what a call can do; then each C routine.
///
/// Two builds with the same digest agree on all of that. It does not cover
/// what is behind a pointer: a field added to a struct a function takes by
/// pointer leaves it unchanged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct RuntimeAbi(u64);

impl RuntimeAbi {
    /// The digest of this build's declarations.
    pub const CURRENT: Self = Self::of(RuntimeFunction::ALL, CRoutine::ALL);

    const fn of(functions: &[RuntimeFunction], routines: &[CRoutine]) -> Self {
        let mut digest = Fnv1a::new();
        let mut index = 0;
        while index < functions.len() {
            let function = &functions[index];
            digest = digest
                .text(function.name)
                .text(function.signature)
                .values(function.parameters)
                .values(function.returns)
                .byte(match function.class {
                    RuntimeFunctionClass::Anchored => 0,
                    RuntimeFunctionClass::NeverSafepoint => 1,
                    RuntimeFunctionClass::Suspends => 2,
                });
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

    const fn values(mut self, values: &[AbiValue]) -> Self {
        self = self.number(values.len());
        let mut index = 0;
        while index < values.len() {
            let AbiValue { class, size, align } = values[index];
            self = self
                .byte(match class {
                    AbiClass::I64 => 0,
                    AbiClass::I32 => 1,
                    AbiClass::I8 => 2,
                    AbiClass::F64 => 3,
                })
                .number(size)
                .number(align);
            index += 1;
        }
        self
    }
}

// Rust tests: none of this is reachable from BAML.
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_routine_is_listed_at_its_number() {
        // The digest takes the routines in the order of `ALL`, and a scion
        // names one by the number Borsh gives it.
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
    fn every_function_is_found_by_its_name() {
        let names: Vec<_> = (RuntimeFunction::ALL.iter())
            .map(|function| function.name)
            .collect();
        assert!(names.is_sorted_by(|a, b| a < b), "sorted, with none twice");
        for (index, name) in names.into_iter().enumerate() {
            let id = RuntimeFunctionId::from_name(name).unwrap();
            assert_eq!(id as usize, index);
            assert_eq!(id.function().name, name);
        }
        assert_eq!(
            RuntimeFunctionId::from_name("baml_rt_no_such_function"),
            None
        );
    }

    #[test]
    fn a_number_that_is_no_function_is_not_read() {
        let count = u16::try_from(RuntimeFunction::ALL.len()).unwrap();
        let last = borsh::to_vec(&(count - 1)).unwrap();
        assert!(borsh::from_slice::<RuntimeFunctionId>(&last).is_ok());
        let past = borsh::to_vec(&count).unwrap();
        assert!(borsh::from_slice::<RuntimeFunctionId>(&past).is_err());
    }

    #[test]
    fn the_digest_follows_what_is_declared() {
        let function = RuntimeFunction::ALL[0];
        let digest = |function| RuntimeAbi::of(&[function], CRoutine::ALL);
        let original = digest(function);

        assert_eq!(digest(function), original);
        assert_ne!(
            digest(RuntimeFunction {
                name: "baml_rt_renamed",
                ..function
            }),
            original
        );
        assert_ne!(
            digest(RuntimeFunction {
                signature: "()->()",
                ..function
            }),
            original
        );
        assert_ne!(
            digest(RuntimeFunction {
                parameters: &[],
                ..function
            }),
            original
        );
        assert_ne!(RuntimeAbi::of(&[function], &[]), original);
        assert_ne!(
            RuntimeAbi::of(&[function, function], CRoutine::ALL),
            original
        );
    }
}
