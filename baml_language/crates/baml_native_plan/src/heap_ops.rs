use baml_bcu::mir::{CallHeapOp, InlineHeapOp};

use crate::{
    reach::NamedType,
    runtime_imports::{RtImport, rt_field},
};

#[derive(Debug, Clone, Copy)]
pub enum Opnd {
    /// The mutator/worker pointer.
    M,
    /// Value argument `i`, boxed (two words).
    V(usize),
    /// The scalar payload of value argument `i`.
    I(usize),
    /// The raw 64-bit payload of value argument `i` (e.g. a `TypeObject` pointer).
    Payload(usize),
    /// The scalar payload of value argument `i`, or `0` when the op has no argument `i`.
    IOr0(usize),
    /// Value argument `i`, boxed, or the int `0` when the op has no argument `i`.
    VOr0(usize),
    K(i64),
    Shielded,
    /// The payload of type argument 0, or the `unknown` type when there is none.
    TypeArg,
    /// [`Self::TypeArg`], created after the constants.
    LateTypeArg,
    Class(NamedType),
    Enum(NamedType),
    OrderingEnum,
    Iface(NamedType, &'static str),
    DefaultHasher,
    BinaryOps,
    DestListElemTy,
}

/// When an operand's IR is created: phase by phase, each in operand order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Args,
    Metadata,
    /// Constants, each value created once.
    Constants,
    Late,
}

impl Opnd {
    pub const PHASES: [Phase; 4] = [Phase::Args, Phase::Metadata, Phase::Constants, Phase::Late];

    pub const fn phase(self) -> Phase {
        match self {
            Self::M
            | Self::V(_)
            | Self::I(_)
            | Self::Payload(_)
            | Self::IOr0(_)
            | Self::VOr0(_)
            | Self::TypeArg => Phase::Args,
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

    pub fn required_args(opnds: &[Self]) -> usize {
        opnds
            .iter()
            .filter_map(|opnd| match *opnd {
                Self::V(i) | Self::I(i) | Self::Payload(i) => Some(i + 1),
                _ => None,
            })
            .max()
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone, Copy)]
pub enum ReachHint {
    JsonErrors,
}

#[derive(Debug, Clone, Copy)]
pub enum Lowering {
    Rt {
        rt: RtImport,
        args: &'static [Opnd],
        hint: Option<ReachHint>,
    },
    ArrayAtFast,
    ChannelTryRecv,
    ChannelSend,
    ChannelRecv,
    ChannelRecvTimeout,
    MutexLock,
    Unimplemented(&'static str),
}

pub trait HeapLowering {
    fn lowering(self) -> Lowering;
}

macro_rules! lowering {
    ($name:ident [array_at_fast]) => {
        Lowering::ArrayAtFast
    };
    ($name:ident [channel_try_recv]) => {
        Lowering::ChannelTryRecv
    };
    ($name:ident [channel_send]) => {
        Lowering::ChannelSend
    };
    ($name:ident [channel_recv]) => {
        Lowering::ChannelRecv
    };
    ($name:ident [channel_recv_timeout]) => {
        Lowering::ChannelRecvTimeout
    };
    ($name:ident [mutex_lock]) => {
        Lowering::MutexLock
    };
    ($name:ident [unimplemented]) => {
        Lowering::Unimplemented(stringify!($name))
    };
    ($name:ident [$rt:ident($($arg:expr),*) $(+ $hint:ident)?]) => {
        Lowering::Rt {
            rt: rt_field::$rt,
            args: &[$($arg),*],
            hint: None $(.or(Some(ReachHint::$hint)))?,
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
