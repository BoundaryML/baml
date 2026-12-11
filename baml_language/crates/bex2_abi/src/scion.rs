//! A scion: what the compiler makes from a link unit for the runtime to
//! graft into a running program.
//!
//! It is an [`ArenaImage`] with code in it, and what is only true of code:
//! which processor it is for, which runtime it was compiled against, and
//! where each function holds collector-visible values.
//!
//! A scion's code refers to nothing outside its image except
//! [`RuntimeSymbol`](crate::RuntimeSymbol)s, by number.

use borsh::{BorshDeserialize, BorshSerialize};

use crate::{ArenaImage, RuntimeAbi};

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct Scion {
    pub image: ArenaImage,
    pub arch: ScionArch,
    /// What the runtime symbols the image's fixups name stand for. Only a
    /// runtime with the same one can graft the scion.
    pub runtime_abi: RuntimeAbi,
    /// Where each function holds collector-visible values at each call.
    pub stack_maps: Vec<FunctionStackMaps>,
}

/// The processor architecture a scion's machine code is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum ScionArch {
    Aarch64,
    X86_64,
}

/// The stack maps of one function.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct FunctionStackMaps {
    /// Byte offset of the function from the start of the code.
    pub function: u64,
    pub sites: Vec<StackMapSite>,
}

/// The collector-visible stack slots live across one call.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct StackMapSite {
    /// Byte offset of the call's return address from the start of the
    /// function.
    pub return_offset: u32,
    /// Encoded stack-pointer-relative slot offsets, in the encoding
    /// `bex2_heap::StackMaps` reads.
    pub slots: Vec<u32>,
}
