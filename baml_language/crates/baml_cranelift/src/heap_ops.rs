//! Native lowering of MIR heap ops, read from the `[lowering]` column of
//! [`baml_bcu::heap_op_table`]. `lower.rs` interprets it and `reach.rs` derives
//! the declarations each op needs from it.

use baml_bcu::mir::{CallHeapOp, InlineHeapOp};
use bex2_abi::{MAP_READ_LEAF_GET, MAP_READ_LEAF_HAS, MAP_READ_LEAF_INDEX};

use crate::{
    reach::NamedType,
    symbols::{Rt, RuntimeCallSpec, RuntimeFuncs, ret},
};

/// One argument of a runtime helper call, lowered in [`Phase`] order.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Opnd {
    /// The mutator (pinned register).
    M,
    /// Value argument `i`, boxed (two words).
    V(usize),
    /// The scalar payload of value argument `i`.
    I(usize),
    /// The scalar payload of value argument `i`, or `0` when the op has no argument `i`.
    IOr0(usize),
    /// Value argument `i`, boxed, or the int `0` when the op has no argument `i`.
    VOr0(usize),
    /// An `i64` constant.
    K(i64),
    /// Whether the current block is shielded from cancellation.
    Shielded,
    /// The payload of type argument 0, or the `unknown` type when there is none.
    TypeArg,
    /// [`Self::TypeArg`], created after the constants.
    LateTypeArg,
    /// The `ClassObject` of a `baml.*` class, or null.
    Class(NamedType),
    /// The `EnumObject` of a `baml.*` enum, or null.
    Enum(NamedType),
    /// The `EnumObject` of the well-known `Ordering` enum, or null.
    OrderingEnum,
    /// The `InterfaceObject` of a `baml.*` interface whose `method` the runtime calls.
    Iface(NamedType, &'static str),
    /// The `Hasher` interface, through which the runtime hashes with a fresh `DefaultHasher`.
    DefaultHasher,
    /// A stack table of the [`crate::reach::BINARY_OPS`] interfaces, indexed by `op_tag`.
    BinaryOps,
    /// The payload of the destination list's element type.
    DestListElemTy,
}

/// When an operand's IR is created: phase by phase, each in operand order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Value arguments and scalar unpacks.
    Args,
    /// Static-metadata loads.
    Metadata,
    /// Constants, each value created once.
    Constants,
    /// Operands that follow the constants.
    Late,
}

impl Opnd {
    pub(crate) const PHASES: [Phase; 4] =
        [Phase::Args, Phase::Metadata, Phase::Constants, Phase::Late];

    pub(crate) const fn phase(self) -> Phase {
        match self {
            Self::M | Self::V(_) | Self::I(_) | Self::IOr0(_) | Self::VOr0(_) | Self::TypeArg => {
                Phase::Args
            }
            Self::Class(_)
            | Self::Enum(_)
            | Self::OrderingEnum
            | Self::Iface(..)
            | Self::DefaultHasher
            | Self::BinaryOps
            | Self::DestListElemTy => Phase::Metadata,
            Self::K(_) | Self::Shielded => Phase::Constants,
            Self::LateTypeArg => Phase::Late,
        }
    }

    /// The number of value arguments an op with these operands requires.
    pub(crate) fn required_args(opnds: &[Self]) -> usize {
        opnds
            .iter()
            .filter_map(|opnd| match *opnd {
                Self::V(i) | Self::I(i) => Some(i + 1),
                _ => None,
            })
            .max()
            .unwrap_or(0)
    }
}

/// Declarations an op needs that none of its operands name.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ReachHint {
    /// The runtime may raise the well-known JSON error classes.
    JsonErrors,
}

/// A non-safepoint helper called before a [`Lowering::Rt`] helper: a non-zero
/// status means it wrote the op's result through its trailing `out`; `0`
/// means the op still has to run through the `Rt` helper.
#[derive(Debug, Clone, Copy)]
pub(crate) struct LeafFirst {
    pub(crate) rt: fn(&RuntimeFuncs) -> &Rt<ret::StatusOut>,
    pub(crate) args: &'static [Opnd],
}

/// How one heap op is lowered.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Lowering {
    /// A call to a `baml_rt_*` helper, after `leaf` when there is one.
    Rt {
        rt: fn(&RuntimeFuncs) -> &RuntimeCallSpec,
        args: &'static [Opnd],
        hint: Option<ReachHint>,
        leaf: Option<LeafFirst>,
    },
    /// The inline wait-free `array_at` fast path.
    ArrayAtFast,
    /// No runtime helper yet: raises through `baml_rt_unimplemented_native_stdlib`
    /// with the op's MIR name.
    Unimplemented(&'static str),
}

/// The [`Lowering`] of every heap op, from the table.
pub(crate) trait HeapLowering {
    fn lowering(self) -> Lowering;
}

macro_rules! lowering {
    ($name:ident [array_at_fast]) => {
        Lowering::ArrayAtFast
    };
    ($name:ident [unimplemented]) => {
        Lowering::Unimplemented(stringify!($name))
    };
    ($name:ident [$leaf:ident($($larg:expr),*) else [$rt:ident($($arg:expr),*)]]) => {
        Lowering::Rt {
            rt: |r| &r.$rt,
            args: &[$($arg),*],
            hint: None,
            leaf: Some(LeafFirst {
                rt: |r| &r.$leaf,
                args: &[$($larg),*],
            }),
        }
    };
    ($name:ident [$rt:ident($($arg:expr),*) $(+ $hint:ident)?]) => {
        Lowering::Rt {
            rt: |r| &r.$rt,
            args: &[$($arg),*],
            hint: None $(.or(Some(ReachHint::$hint)))?,
            leaf: None,
        }
    };
}

macro_rules! heap_lowerings {
    ($(
        $(#[$wmeta:meta])*
        $wrapper:ident {$(
            $(#[$tmeta:meta])*
            $tier:ident($tenum:ident) {$(
                $variant:ident = $mir_name:ident $(< $($tparam:ident),+ >)? ( $($param:ident),* )
                    $(escape $effect:ident)? => $lowering:tt;
            )*}
        )*}
    )*) => {$(
        impl HeapLowering for $wrapper {
            fn lowering(self) -> Lowering {
                use NamedType::*;
                use Opnd::*;
                match self {
                    $($( Self::$tier(baml_bcu::mir::$tenum::$variant) => lowering!($mir_name $lowering), )*)*
                }
            }
        }
    )*};
}

baml_bcu::heap_op_table!(heap_lowerings);
