use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU64, Ordering},
};

use baml_base::Span;
use borsh::{BorshDeserialize, BorshSerialize};

use crate::{GlobalIndex, ObjectIndex, types::ConstValue};

#[derive(Clone, Debug, PartialEq, BorshSerialize, BorshDeserialize)]
pub struct JumpTableData {
    pub min: i64,
    pub offsets: Vec<Option<isize>>,
    pub names: Vec<Option<String>>,
    pub default: isize,
}

impl JumpTableData {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn new(min: i64, max: i64) -> Self {
        let size = (max - min + 1) as usize;
        Self {
            min,
            offsets: vec![None; size],
            names: vec![None; size],
            default: 0,
        }
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn set(&mut self, value: i64, offset: isize) {
        let index = (value - self.min) as usize;
        if index < self.offsets.len() {
            self.offsets[index] = Some(offset);
        }
    }

    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn set_name(&mut self, value: i64, name: String) {
        let index = (value - self.min) as usize;
        if index < self.names.len() {
            self.names[index] = Some(name);
        }
    }
}

#[derive(Clone, Debug, PartialEq, BorshSerialize, BorshDeserialize)]
pub struct SwitchTable {
    pub dispatch: SwitchDispatch,
    pub key_names: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, BorshSerialize, BorshDeserialize)]
pub enum SwitchDispatch {
    Keys(Vec<SwitchKey>),
    Hash {
        multiply: u64,
        shift: u8,
        slots: Vec<Option<SwitchEntry>>,
    },
    Sorted(Vec<SwitchEntry>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct SwitchEntry {
    pub value: i64,
    pub arm: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum SwitchKey {
    Kind(i64),
    Declaration(ObjectIndex),
}

impl SwitchTable {
    #[must_use]
    pub fn of_keys(keys: Vec<SwitchKey>, key_names: Vec<String>) -> Self {
        Self {
            dispatch: SwitchDispatch::Keys(keys),
            key_names,
        }
    }

    #[inline]
    #[must_use]
    pub fn arm_of(&self, value: i64) -> Option<u32> {
        match &self.dispatch {
            SwitchDispatch::Hash {
                multiply,
                shift,
                slots,
            } => {
                let hashed = value.cast_unsigned().wrapping_mul(*multiply) >> shift;
                #[expect(
                    clippy::cast_possible_truncation,
                    reason = "masked to the slot count on the next line"
                )]
                let slot = hashed as usize & (slots.len() - 1);
                slots[slot]
                    .filter(|entry| entry.value == value)
                    .map(|entry| entry.arm)
            }
            SwitchDispatch::Sorted(entries) => entries
                .binary_search_by_key(&value, |entry| entry.value)
                .ok()
                .map(|found| entries[found].arm),
            SwitchDispatch::Keys(_) => {
                unreachable!("an image holds no switch table that states only its keys")
            }
        }
    }
}

impl SwitchDispatch {
    pub const HASHED_KEYS: usize = 64;

    pub const HASH_SLOTS: usize = 256;

    #[must_use]
    pub fn solved(
        keys: &[SwitchKey],
        tag_of: impl Fn(ObjectIndex) -> baml_type::typetag::TypeTag,
    ) -> Self {
        let mut entries: Vec<SwitchEntry> = Vec::with_capacity(keys.len());
        for (arm, key) in keys.iter().enumerate() {
            let value = match *key {
                SwitchKey::Kind(value) => value,
                SwitchKey::Declaration(declaration) => tag_of(declaration).as_i64(),
            };
            if entries.iter().all(|entry| entry.value != value) {
                entries.push(SwitchEntry {
                    value,
                    arm: u32::try_from(arm)
                        .unwrap_or_else(|_| unreachable!("a switch has fewer than 2^32 arms")),
                });
            }
        }
        if let Some(hash) = Self::hashed(&entries) {
            return hash;
        }
        entries.sort_unstable_by_key(|entry| entry.value);
        Self::Sorted(entries)
    }

    fn hashed(entries: &[SwitchEntry]) -> Option<Self> {
        if entries.is_empty() || entries.len() > Self::HASHED_KEYS {
            return None;
        }
        let mut slot_count = entries.len().next_power_of_two();
        while slot_count <= Self::HASH_SLOTS {
            let mask = slot_count - 1;
            let mut taken = vec![false; slot_count];
            for multiply in 1u64..10_000 {
                for shift in 0u8..64 {
                    #[expect(clippy::cast_possible_truncation, reason = "masked to the slot count")]
                    let slot_of = |entry: &SwitchEntry| {
                        (entry.value.cast_unsigned().wrapping_mul(multiply) >> shift) as usize
                            & mask
                    };
                    taken.fill(false);
                    let separated = entries
                        .iter()
                        .all(|entry| !std::mem::replace(&mut taken[slot_of(entry)], true));
                    if !separated {
                        continue;
                    }
                    let mut slots = vec![None; slot_count];
                    for entry in entries {
                        slots[slot_of(entry)] = Some(*entry);
                    }
                    return Some(Self::Hash {
                        multiply,
                        shift,
                        slots,
                    });
                }
            }
            slot_count *= 2;
        }
        None
    }

    #[must_use]
    pub fn is_dispatchable(&self) -> bool {
        match self {
            Self::Keys(_) => false,
            Self::Hash { shift, slots, .. } => slots.len().is_power_of_two() && *shift < 64,
            Self::Sorted(entries) => entries.windows(2).all(|pair| pair[0].value < pair[1].value),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct FieldCopy {
    pub source: usize,
    pub dest: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct FieldCopySet {
    pub fields: Vec<FieldCopy>,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ClassInitPlan {
    pub class_obj: ObjectIndex,
    pub ntypeargs: u16,
    pub fields: Vec<usize>,
}

#[allow(clippy::large_enum_variant)]
#[derive(Clone, Copy, Debug, PartialEq, BorshSerialize, BorshDeserialize)]
pub enum Instruction {
    LoadConst(usize),

    LoadVar(usize),

    StoreVar(usize),

    StoreVarLoadVar(usize),

    LoadGlobal(GlobalIndex),

    StoreGlobal(GlobalIndex),

    LoadField(usize),

    StoreField(usize),

    VirtualLoadField(usize),

    VirtualStoreField(usize),

    InitField(usize),

    InitSpread(usize),

    Pop(usize),

    Copy(usize),

    Jump(isize),

    PopJumpIfFalse(isize),

    JumpIfFalse(isize),

    BinOp(BinOp),

    CmpOp(CmpOp),

    AddInt,
    SubInt,
    MulInt,
    DivInt,
    ModInt,

    AddFloat,
    SubFloat,
    MulFloat,
    DivFloat,

    AddBigint,
    SubBigint,
    MulBigint,
    DivBigint,
    ModBigint,
    BitAndBigint,
    BitOrBigint,
    BitXorBigint,
    ShlBigint,
    ShrBigint,

    CmpIntOp(CmpOp),
    CmpFloatOp(CmpOp),
    CmpBigintOp(CmpOp),

    UnaryOp(UnaryOp),

    AllocArray(usize),

    AllocMap(usize),

    LoadArrayElement,

    ContainerLen,

    LoadMapElement,

    StoreArrayElement,

    StoreMapElement,

    AllocInstance {
        class_obj: ObjectIndex,
        ntypeargs: u16,
    },

    InitInstance(usize),

    AllocVariant(ObjectIndex),

    SysOp(GlobalIndex),

    Await,

    Call {
        callee: GlobalIndex,
        ntypeargs: u16,
    },

    CallIndirect,

    VirtualCall {
        nargs: u16,
        ntypeargs: u16,
        self_arg: u16,
    },

    Throw,

    Rethrow,

    Return,

    JumpTable(usize),

    Discriminant,

    TypeTag,

    IsType(usize),

    NarrowBind {
        ty: usize,
        destination: usize,
    },

    LoadType(usize),

    BindType(usize),

    DenseTag(usize),

    Unreachable,

    MakeClosure {
        obj_idx: ObjectIndex,
        capture_count: usize,
        ntypeargs: usize,
    },

    MakeBoundMethod(GlobalIndex),

    MakeVirtualBoundMethod {
        ntypeargs: u16,
    },

    MakeVirtualFunction {
        ntypeargs: u16,
    },

    MakeGenericFunction {
        function: GlobalIndex,
        ntypeargs: u16,
    },

    MakeGenericFunctionFromValue {
        ntypeargs: u16,
    },

    MakeCell,

    LoadDeref(usize),

    StoreDeref(usize),

    LoadCapture(usize),

    StoreCapture(usize),

    CaptureRef(usize),

    SendEvent,

    LoadVar2(usize, usize),
    StoreVar2(usize, usize),

    LoadCurrentPackage(usize),

    PopJumpIfTrue(isize),

    SetCallTrace,

    Spawn,
    CallHooked {
        callee: GlobalIndex,
        ntypeargs: u16,
    },
    BeginTraceHook(bool),
    EndTraceHook,
    TraceHookHidden,
    TraceHookTiming,
    TraceHookSpan,
    TraceHookRich,
    TraceHookEmptySpan,

    SatisfiesBound,

    MakeGenericBoundMethod {
        function: GlobalIndex,
        ntypeargs: u16,
    },

    ConcatStrings(usize),

    LoadArrayElementLocal,
    StoreArrayElementLocal,
    ContainerLenLocal,
    CallLocal {
        callee: GlobalIndex,
        ntypeargs: u16,
    },
    LoadFieldLocal(usize),
    StoreFieldLocal(usize),
    IsNull,
    CallEquals(GlobalIndex),

    AddLocalSmall(usize, usize, i8),
    LoadVarField(usize, usize),
    LoadVarFieldLocal(usize, usize),
    JumpIfLocalsCmp {
        cmp: CmpOp,
        a: usize,
        b: usize,
        offset: isize,
    },
    JumpIfLocalConstCmp {
        cmp: CmpOp,
        a: usize,
        constant: usize,
        offset: isize,
    },

    AllocTuple(usize),

    LoadTupleField(usize),

    LoadVariant {
        enum_obj: ObjectIndex,
        variant: usize,
    },
    IntToFloat,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
#[borsh(use_discriminant = true)]
pub enum OpCode {
    Return = 0,
    Await,
    Throw,
    LoadArrayElement,
    LoadMapElement,
    StoreArrayElement,
    StoreMapElement,
    CallIndirect,
    Discriminant,
    TypeTag,
    Unreachable,
    MakeCell,
    SendEvent,
    ContainerLen,

    Add,
    Sub,
    Mul,
    Div,
    Mod,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,

    Eq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,

    AddInt,
    SubInt,
    MulInt,
    DivInt,
    ModInt,
    AddFloat,
    SubFloat,
    MulFloat,
    DivFloat,
    AddBigint,
    SubBigint,
    MulBigint,
    DivBigint,
    ModBigint,
    BitAndBigint,
    BitOrBigint,
    BitXorBigint,
    ShlBigint,
    ShrBigint,

    CmpIntEq,
    CmpIntNotEq,
    CmpIntLt,
    CmpIntLtEq,
    CmpIntGt,
    CmpIntGtEq,
    CmpFloatEq,
    CmpFloatNotEq,
    CmpFloatLt,
    CmpFloatLtEq,
    CmpFloatGt,
    CmpFloatGtEq,
    CmpBigintEq,
    CmpBigintNotEq,
    CmpBigintLt,
    CmpBigintLtEq,
    CmpBigintGt,
    CmpBigintGtEq,

    Not,
    Neg,

    LoadNull,
    LoadTrue,
    LoadFalse,
    LoadIntSmall,

    LoadConst,
    LoadVar,
    StoreVar,
    StoreVarLoadVar,
    LoadGlobal,
    StoreGlobal,
    LoadField,
    StoreField,
    InitField,
    InitSpread,
    Pop,
    Copy,
    AllocArray,
    AllocMap,
    AllocInstance,
    InitInstance,
    AllocVariant,
    SysOp,
    Call,
    IsType,
    DenseTag,
    LoadType,
    BindType,
    MakeBoundMethod,
    LoadDeref,
    StoreDeref,
    LoadCapture,
    StoreCapture,
    CaptureRef,

    Jump,
    PopJumpIfFalse,
    JumpIfFalse,

    JumpTable,
    MakeClosure,

    MakeGenericFunction,

    MakeGenericFunctionFromValue,

    LoadVar2,
    StoreVar2,

    VirtualCall,

    Rethrow,

    MakeVirtualBoundMethod,

    NarrowBind,

    VirtualLoadField,
    VirtualStoreField,

    LoadCurrentPackage,

    Truthy,

    MakeVirtualFunction,

    PopJumpIfTrue,

    CallExactArgs,
    SetCallTrace,

    Spawn,
    CallHooked,
    BeginTraceHook,
    EndTraceHook,
    TraceHookHidden,
    TraceHookTiming,
    TraceHookSpan,
    TraceHookRich,
    TraceHookEmptySpan,
    SatisfiesBound,
    MakeGenericBoundMethod,
    ConcatStrings,

    LoadArrayElementLocal,
    StoreArrayElementLocal,
    ContainerLenLocal,
    CallLocal,
    LoadFieldLocal,
    StoreFieldLocal,
    IsNull,
    CallEquals,
    AddLocalSmall,
    LoadVarField,
    LoadVarFieldLocal,
    JumpIfLocalsCmp,
    JumpIfLocalConstCmp,

    AllocTuple,
    LoadTupleField,
    LoadVariant,
    IntToFloat,
    FloatAbs,
    FloatSqrt,
    FloatFloor,
    FloatCeil,
    FloatTrunc,
    FloatTruncToInt,
    IntClz,
    IntCtz,
    IntPopcnt,
}

impl OpCode {
    #[must_use]
    pub const fn has_field_site(self) -> bool {
        matches!(
            self,
            Self::LoadField
                | Self::StoreField
                | Self::LoadFieldLocal
                | Self::StoreFieldLocal
                | Self::LoadVarField
                | Self::LoadVarFieldLocal
        )
    }

    pub const fn encoded_size(self) -> usize {
        match self {
            Self::Return
            | Self::Await
            | Self::Throw
            | Self::Rethrow
            | Self::LoadArrayElement
            | Self::LoadMapElement
            | Self::StoreArrayElement
            | Self::StoreMapElement
            | Self::CallIndirect
            | Self::SetCallTrace
            | Self::Discriminant
            | Self::TypeTag
            | Self::Unreachable
            | Self::MakeCell
            | Self::SendEvent
            | Self::ContainerLen
            | Self::Truthy
            | Self::Spawn
            | Self::Add
            | Self::Sub
            | Self::Mul
            | Self::Div
            | Self::Mod
            | Self::BitAnd
            | Self::BitOr
            | Self::BitXor
            | Self::Shl
            | Self::Shr
            | Self::Eq
            | Self::NotEq
            | Self::Lt
            | Self::LtEq
            | Self::Gt
            | Self::GtEq
            | Self::AddInt
            | Self::SubInt
            | Self::MulInt
            | Self::DivInt
            | Self::ModInt
            | Self::AddFloat
            | Self::SubFloat
            | Self::MulFloat
            | Self::DivFloat
            | Self::AddBigint
            | Self::SubBigint
            | Self::MulBigint
            | Self::DivBigint
            | Self::ModBigint
            | Self::BitAndBigint
            | Self::BitOrBigint
            | Self::BitXorBigint
            | Self::ShlBigint
            | Self::ShrBigint
            | Self::CmpIntEq
            | Self::CmpIntNotEq
            | Self::CmpIntLt
            | Self::CmpIntLtEq
            | Self::CmpIntGt
            | Self::CmpIntGtEq
            | Self::CmpFloatEq
            | Self::CmpFloatNotEq
            | Self::CmpFloatLt
            | Self::CmpFloatLtEq
            | Self::CmpFloatGt
            | Self::CmpFloatGtEq
            | Self::CmpBigintEq
            | Self::CmpBigintNotEq
            | Self::CmpBigintLt
            | Self::CmpBigintLtEq
            | Self::CmpBigintGt
            | Self::CmpBigintGtEq
            | Self::Not
            | Self::Neg
            | Self::LoadNull
            | Self::LoadTrue
            | Self::LoadFalse => 1,

            Self::LoadIntSmall => 2,

            Self::LoadConst
            | Self::LoadVar
            | Self::StoreVar
            | Self::StoreVarLoadVar
            | Self::LoadGlobal
            | Self::StoreGlobal
            | Self::InitField
            | Self::InitSpread
            | Self::Pop
            | Self::Copy
            | Self::AllocArray
            | Self::ConcatStrings
            | Self::AllocTuple
            | Self::LoadTupleField
            | Self::AllocMap
            | Self::InitInstance
            | Self::AllocVariant
            | Self::SysOp
            | Self::IsType
            | Self::DenseTag
            | Self::LoadType
            | Self::BindType
            | Self::MakeBoundMethod
            | Self::LoadDeref
            | Self::StoreDeref
            | Self::LoadCapture
            | Self::StoreCapture
            | Self::CaptureRef
            | Self::Jump
            | Self::PopJumpIfFalse
            | Self::JumpIfFalse
            | Self::PopJumpIfTrue
            | Self::VirtualLoadField
            | Self::VirtualStoreField
            | Self::CallEquals => 5,

            Self::VirtualCall => 7,

            Self::LoadCurrentPackage => 5,

            Self::MakeGenericFunctionFromValue
            | Self::MakeVirtualBoundMethod
            | Self::MakeVirtualFunction => 3,

            Self::CallHooked | Self::CallLocal => 7,
            Self::BeginTraceHook => 2,
            Self::EndTraceHook
            | Self::TraceHookHidden
            | Self::TraceHookTiming
            | Self::TraceHookSpan
            | Self::TraceHookRich
            | Self::TraceHookEmptySpan
            | Self::SatisfiesBound
            | Self::LoadArrayElementLocal
            | Self::StoreArrayElementLocal
            | Self::ContainerLenLocal
            | Self::IsNull
            | Self::IntToFloat
            | Self::FloatAbs
            | Self::FloatSqrt
            | Self::FloatFloor
            | Self::FloatCeil
            | Self::FloatTrunc
            | Self::FloatTruncToInt
            | Self::IntClz
            | Self::IntCtz
            | Self::IntPopcnt => 1,
            Self::AllocInstance
            | Self::Call
            | Self::CallExactArgs
            | Self::MakeGenericFunction
            | Self::MakeGenericBoundMethod => 7,

            Self::MakeClosure => 9,

            Self::JumpTable => 9,

            Self::LoadVar2 | Self::StoreVar2 | Self::NarrowBind | Self::LoadVariant => 9,

            Self::LoadField | Self::StoreField | Self::LoadFieldLocal | Self::StoreFieldLocal => 7,

            Self::LoadVarField | Self::LoadVarFieldLocal => 11,

            Self::AddLocalSmall => 10,

            Self::JumpIfLocalsCmp | Self::JumpIfLocalConstCmp => 14,
        }
    }
}

impl TryFrom<u8> for OpCode {
    type Error = u8;
    #[allow(clippy::too_many_lines)]
    fn try_from(byte: u8) -> Result<Self, u8> {
        match byte {
            x if x == Self::Return as u8 => Ok(Self::Return),
            x if x == Self::Await as u8 => Ok(Self::Await),
            x if x == Self::Throw as u8 => Ok(Self::Throw),
            x if x == Self::Rethrow as u8 => Ok(Self::Rethrow),
            x if x == Self::MakeVirtualBoundMethod as u8 => Ok(Self::MakeVirtualBoundMethod),
            x if x == Self::MakeVirtualFunction as u8 => Ok(Self::MakeVirtualFunction),
            x if x == Self::LoadArrayElement as u8 => Ok(Self::LoadArrayElement),
            x if x == Self::LoadMapElement as u8 => Ok(Self::LoadMapElement),
            x if x == Self::StoreArrayElement as u8 => Ok(Self::StoreArrayElement),
            x if x == Self::StoreMapElement as u8 => Ok(Self::StoreMapElement),
            x if x == Self::CallIndirect as u8 => Ok(Self::CallIndirect),

            x if x == Self::Discriminant as u8 => Ok(Self::Discriminant),
            x if x == Self::TypeTag as u8 => Ok(Self::TypeTag),
            x if x == Self::LoadCurrentPackage as u8 => Ok(Self::LoadCurrentPackage),
            x if x == Self::Unreachable as u8 => Ok(Self::Unreachable),
            x if x == Self::MakeCell as u8 => Ok(Self::MakeCell),
            x if x == Self::SendEvent as u8 => Ok(Self::SendEvent),
            x if x == Self::ContainerLen as u8 => Ok(Self::ContainerLen),
            x if x == Self::Add as u8 => Ok(Self::Add),
            x if x == Self::Sub as u8 => Ok(Self::Sub),
            x if x == Self::Mul as u8 => Ok(Self::Mul),
            x if x == Self::Div as u8 => Ok(Self::Div),
            x if x == Self::Mod as u8 => Ok(Self::Mod),
            x if x == Self::BitAnd as u8 => Ok(Self::BitAnd),
            x if x == Self::BitOr as u8 => Ok(Self::BitOr),
            x if x == Self::BitXor as u8 => Ok(Self::BitXor),
            x if x == Self::Shl as u8 => Ok(Self::Shl),
            x if x == Self::Shr as u8 => Ok(Self::Shr),
            x if x == Self::Eq as u8 => Ok(Self::Eq),
            x if x == Self::NotEq as u8 => Ok(Self::NotEq),
            x if x == Self::Lt as u8 => Ok(Self::Lt),
            x if x == Self::LtEq as u8 => Ok(Self::LtEq),
            x if x == Self::Gt as u8 => Ok(Self::Gt),
            x if x == Self::GtEq as u8 => Ok(Self::GtEq),
            x if x == Self::AddInt as u8 => Ok(Self::AddInt),
            x if x == Self::SubInt as u8 => Ok(Self::SubInt),
            x if x == Self::MulInt as u8 => Ok(Self::MulInt),
            x if x == Self::DivInt as u8 => Ok(Self::DivInt),
            x if x == Self::ModInt as u8 => Ok(Self::ModInt),
            x if x == Self::AddFloat as u8 => Ok(Self::AddFloat),
            x if x == Self::SubFloat as u8 => Ok(Self::SubFloat),
            x if x == Self::MulFloat as u8 => Ok(Self::MulFloat),
            x if x == Self::DivFloat as u8 => Ok(Self::DivFloat),
            x if x == Self::AddBigint as u8 => Ok(Self::AddBigint),
            x if x == Self::SubBigint as u8 => Ok(Self::SubBigint),
            x if x == Self::MulBigint as u8 => Ok(Self::MulBigint),
            x if x == Self::DivBigint as u8 => Ok(Self::DivBigint),
            x if x == Self::ModBigint as u8 => Ok(Self::ModBigint),
            x if x == Self::BitAndBigint as u8 => Ok(Self::BitAndBigint),
            x if x == Self::BitOrBigint as u8 => Ok(Self::BitOrBigint),
            x if x == Self::BitXorBigint as u8 => Ok(Self::BitXorBigint),
            x if x == Self::ShlBigint as u8 => Ok(Self::ShlBigint),
            x if x == Self::ShrBigint as u8 => Ok(Self::ShrBigint),
            x if x == Self::CmpIntEq as u8 => Ok(Self::CmpIntEq),
            x if x == Self::CmpIntNotEq as u8 => Ok(Self::CmpIntNotEq),
            x if x == Self::CmpIntLt as u8 => Ok(Self::CmpIntLt),
            x if x == Self::CmpIntLtEq as u8 => Ok(Self::CmpIntLtEq),
            x if x == Self::CmpIntGt as u8 => Ok(Self::CmpIntGt),
            x if x == Self::CmpIntGtEq as u8 => Ok(Self::CmpIntGtEq),
            x if x == Self::CmpFloatEq as u8 => Ok(Self::CmpFloatEq),
            x if x == Self::CmpFloatNotEq as u8 => Ok(Self::CmpFloatNotEq),
            x if x == Self::CmpFloatLt as u8 => Ok(Self::CmpFloatLt),
            x if x == Self::CmpFloatLtEq as u8 => Ok(Self::CmpFloatLtEq),
            x if x == Self::CmpFloatGt as u8 => Ok(Self::CmpFloatGt),
            x if x == Self::CmpFloatGtEq as u8 => Ok(Self::CmpFloatGtEq),
            x if x == Self::CmpBigintEq as u8 => Ok(Self::CmpBigintEq),
            x if x == Self::CmpBigintNotEq as u8 => Ok(Self::CmpBigintNotEq),
            x if x == Self::CmpBigintLt as u8 => Ok(Self::CmpBigintLt),
            x if x == Self::CmpBigintLtEq as u8 => Ok(Self::CmpBigintLtEq),
            x if x == Self::CmpBigintGt as u8 => Ok(Self::CmpBigintGt),
            x if x == Self::CmpBigintGtEq as u8 => Ok(Self::CmpBigintGtEq),
            x if x == Self::Not as u8 => Ok(Self::Not),
            x if x == Self::Neg as u8 => Ok(Self::Neg),
            x if x == Self::LoadNull as u8 => Ok(Self::LoadNull),
            x if x == Self::LoadTrue as u8 => Ok(Self::LoadTrue),
            x if x == Self::LoadFalse as u8 => Ok(Self::LoadFalse),
            x if x == Self::LoadIntSmall as u8 => Ok(Self::LoadIntSmall),
            x if x == Self::LoadConst as u8 => Ok(Self::LoadConst),
            x if x == Self::LoadVar as u8 => Ok(Self::LoadVar),
            x if x == Self::StoreVar as u8 => Ok(Self::StoreVar),
            x if x == Self::StoreVarLoadVar as u8 => Ok(Self::StoreVarLoadVar),
            x if x == Self::LoadGlobal as u8 => Ok(Self::LoadGlobal),
            x if x == Self::StoreGlobal as u8 => Ok(Self::StoreGlobal),
            x if x == Self::LoadField as u8 => Ok(Self::LoadField),
            x if x == Self::StoreField as u8 => Ok(Self::StoreField),
            x if x == Self::InitField as u8 => Ok(Self::InitField),
            x if x == Self::InitSpread as u8 => Ok(Self::InitSpread),
            x if x == Self::Pop as u8 => Ok(Self::Pop),
            x if x == Self::Copy as u8 => Ok(Self::Copy),
            x if x == Self::AllocArray as u8 => Ok(Self::AllocArray),
            x if x == Self::ConcatStrings as u8 => Ok(Self::ConcatStrings),
            x if x == Self::AllocMap as u8 => Ok(Self::AllocMap),
            x if x == Self::AllocInstance as u8 => Ok(Self::AllocInstance),
            x if x == Self::InitInstance as u8 => Ok(Self::InitInstance),
            x if x == Self::AllocVariant as u8 => Ok(Self::AllocVariant),
            x if x == Self::SysOp as u8 => Ok(Self::SysOp),

            x if x == Self::Spawn as u8 => Ok(Self::Spawn),
            x if x == Self::Call as u8 => Ok(Self::Call),
            x if x == Self::IsType as u8 => Ok(Self::IsType),
            x if x == Self::DenseTag as u8 => Ok(Self::DenseTag),
            x if x == Self::LoadType as u8 => Ok(Self::LoadType),
            x if x == Self::BindType as u8 => Ok(Self::BindType),
            x if x == Self::MakeBoundMethod as u8 => Ok(Self::MakeBoundMethod),
            x if x == Self::LoadDeref as u8 => Ok(Self::LoadDeref),
            x if x == Self::StoreDeref as u8 => Ok(Self::StoreDeref),
            x if x == Self::LoadCapture as u8 => Ok(Self::LoadCapture),
            x if x == Self::StoreCapture as u8 => Ok(Self::StoreCapture),
            x if x == Self::CaptureRef as u8 => Ok(Self::CaptureRef),
            x if x == Self::Jump as u8 => Ok(Self::Jump),
            x if x == Self::PopJumpIfFalse as u8 => Ok(Self::PopJumpIfFalse),
            x if x == Self::JumpIfFalse as u8 => Ok(Self::JumpIfFalse),
            x if x == Self::PopJumpIfTrue as u8 => Ok(Self::PopJumpIfTrue),
            x if x == Self::JumpTable as u8 => Ok(Self::JumpTable),
            x if x == Self::MakeClosure as u8 => Ok(Self::MakeClosure),
            x if x == Self::MakeGenericFunction as u8 => Ok(Self::MakeGenericFunction),
            x if x == Self::MakeGenericFunctionFromValue as u8 => {
                Ok(Self::MakeGenericFunctionFromValue)
            }
            x if x == Self::LoadVar2 as u8 => Ok(Self::LoadVar2),
            x if x == Self::StoreVar2 as u8 => Ok(Self::StoreVar2),
            x if x == Self::VirtualLoadField as u8 => Ok(Self::VirtualLoadField),
            x if x == Self::VirtualStoreField as u8 => Ok(Self::VirtualStoreField),
            x if x == Self::VirtualCall as u8 => Ok(Self::VirtualCall),

            x if x == Self::NarrowBind as u8 => Ok(Self::NarrowBind),
            x if x == Self::Truthy as u8 => Ok(Self::Truthy),
            x if x == Self::CallHooked as u8 => Ok(Self::CallHooked),
            x if x == Self::BeginTraceHook as u8 => Ok(Self::BeginTraceHook),
            x if x == Self::EndTraceHook as u8 => Ok(Self::EndTraceHook),
            x if x == Self::TraceHookHidden as u8 => Ok(Self::TraceHookHidden),
            x if x == Self::TraceHookTiming as u8 => Ok(Self::TraceHookTiming),
            x if x == Self::TraceHookSpan as u8 => Ok(Self::TraceHookSpan),
            x if x == Self::TraceHookRich as u8 => Ok(Self::TraceHookRich),
            x if x == Self::TraceHookEmptySpan as u8 => Ok(Self::TraceHookEmptySpan),
            x if x == Self::SatisfiesBound as u8 => Ok(Self::SatisfiesBound),
            x if x == Self::MakeGenericBoundMethod as u8 => Ok(Self::MakeGenericBoundMethod),
            x if x == Self::LoadArrayElementLocal as u8 => Ok(Self::LoadArrayElementLocal),
            x if x == Self::StoreArrayElementLocal as u8 => Ok(Self::StoreArrayElementLocal),
            x if x == Self::ContainerLenLocal as u8 => Ok(Self::ContainerLenLocal),
            x if x == Self::CallLocal as u8 => Ok(Self::CallLocal),
            x if x == Self::LoadFieldLocal as u8 => Ok(Self::LoadFieldLocal),
            x if x == Self::AddLocalSmall as u8 => Ok(Self::AddLocalSmall),
            x if x == Self::LoadVarField as u8 => Ok(Self::LoadVarField),
            x if x == Self::LoadVarFieldLocal as u8 => Ok(Self::LoadVarFieldLocal),
            x if x == Self::JumpIfLocalsCmp as u8 => Ok(Self::JumpIfLocalsCmp),
            x if x == Self::JumpIfLocalConstCmp as u8 => Ok(Self::JumpIfLocalConstCmp),
            x if x == Self::StoreFieldLocal as u8 => Ok(Self::StoreFieldLocal),
            x if x == Self::IsNull as u8 => Ok(Self::IsNull),
            x if x == Self::CallEquals as u8 => Ok(Self::CallEquals),

            x if x == Self::CallExactArgs as u8 => Ok(Self::CallExactArgs),
            x if x == Self::SetCallTrace as u8 => Ok(Self::SetCallTrace),
            x if x == Self::AllocTuple as u8 => Ok(Self::AllocTuple),
            x if x == Self::LoadTupleField as u8 => Ok(Self::LoadTupleField),
            x if x == Self::LoadVariant as u8 => Ok(Self::LoadVariant),
            x if x == Self::IntToFloat as u8 => Ok(Self::IntToFloat),
            x if x == Self::FloatAbs as u8 => Ok(Self::FloatAbs),
            x if x == Self::FloatSqrt as u8 => Ok(Self::FloatSqrt),
            x if x == Self::FloatFloor as u8 => Ok(Self::FloatFloor),
            x if x == Self::FloatCeil as u8 => Ok(Self::FloatCeil),
            x if x == Self::FloatTrunc as u8 => Ok(Self::FloatTrunc),
            x if x == Self::FloatTruncToInt as u8 => Ok(Self::FloatTruncToInt),
            x if x == Self::IntClz as u8 => Ok(Self::IntClz),
            x if x == Self::IntCtz as u8 => Ok(Self::IntCtz),
            x if x == Self::IntPopcnt as u8 => Ok(Self::IntPopcnt),
            _ => Err(byte),
        }
    }
}

impl std::fmt::Display for OpCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match self {
            Self::CallHooked => "CALL_HOOKED",
            Self::BeginTraceHook => "BEGIN_TRACE_HOOK",
            Self::EndTraceHook => "END_TRACE_HOOK",
            Self::TraceHookHidden => "TRACE_HOOK_HIDDEN",
            Self::TraceHookTiming => "TRACE_HOOK_TIMING",
            Self::TraceHookSpan => "TRACE_HOOK_SPAN",
            Self::TraceHookRich => "TRACE_HOOK_RICH",
            Self::TraceHookEmptySpan => "TRACE_HOOK_EMPTY_SPAN",
            Self::SatisfiesBound => "SATISFIES_BOUND",
            Self::LoadArrayElementLocal => "LOAD_ARRAY_ELEMENT_LOCAL",
            Self::StoreArrayElementLocal => "STORE_ARRAY_ELEMENT_LOCAL",
            Self::ContainerLenLocal => "CONTAINER_LEN_LOCAL",
            Self::CallLocal => "CALL_LOCAL",
            Self::LoadFieldLocal => "LOAD_FIELD_LOCAL",
            Self::AddLocalSmall => "ADD_LOCAL_SMALL",
            Self::LoadVarField => "LOAD_VAR_FIELD",
            Self::LoadVarFieldLocal => "LOAD_VAR_FIELD_LOCAL",
            Self::JumpIfLocalsCmp => "JUMP_IF_LOCALS_CMP",
            Self::JumpIfLocalConstCmp => "JUMP_IF_LOCAL_CONST_CMP",
            Self::StoreFieldLocal => "STORE_FIELD_LOCAL",
            Self::IsNull => "IS_NULL",
            Self::CallEquals => "CALL_EQUALS",

            Self::Return => "RETURN",
            Self::Await => "AWAIT",
            Self::VirtualLoadField => "VIRTUAL_LOAD_FIELD",
            Self::VirtualStoreField => "VIRTUAL_STORE_FIELD",
            Self::VirtualCall => "VIRTUAL_CALL",

            Self::Throw => "THROW",
            Self::Rethrow => "RETHROW",
            Self::MakeVirtualBoundMethod => "MAKE_VIRTUAL_BOUND_METHOD",
            Self::MakeVirtualFunction => "MAKE_VIRTUAL_FUNCTION",
            Self::LoadArrayElement => "LOAD_ARRAY_ELEMENT",
            Self::LoadMapElement => "LOAD_MAP_ELEMENT",
            Self::StoreArrayElement => "STORE_ARRAY_ELEMENT",
            Self::StoreMapElement => "STORE_MAP_ELEMENT",
            Self::CallIndirect => "CALL_INDIRECT",
            Self::SetCallTrace => "SET_CALL_TRACE",

            Self::Discriminant => "DISCRIMINANT",
            Self::TypeTag => "TYPE_TAG",
            Self::LoadCurrentPackage => "LOAD_CURRENT_PACKAGE",
            Self::Truthy => "TRUTHY",
            Self::Unreachable => "UNREACHABLE",
            Self::MakeCell => "MAKE_CELL",
            Self::SendEvent => "SEND_EVENT",
            Self::ContainerLen => "CONTAINER_LEN",
            Self::Add => "ADD",
            Self::Sub => "SUB",
            Self::Mul => "MUL",
            Self::Div => "DIV",
            Self::Mod => "MOD",
            Self::BitAnd => "BIT_AND",
            Self::BitOr => "BIT_OR",
            Self::BitXor => "BIT_XOR",
            Self::Shl => "SHL",
            Self::Shr => "SHR",
            Self::Eq => "EQ",
            Self::NotEq => "NOT_EQ",
            Self::Lt => "LT",
            Self::LtEq => "LT_EQ",
            Self::Gt => "GT",
            Self::GtEq => "GT_EQ",
            Self::AddInt => "ADD_INT",
            Self::SubInt => "SUB_INT",
            Self::MulInt => "MUL_INT",
            Self::DivInt => "DIV_INT",
            Self::ModInt => "MOD_INT",
            Self::AddFloat => "ADD_FLOAT",
            Self::SubFloat => "SUB_FLOAT",
            Self::MulFloat => "MUL_FLOAT",
            Self::DivFloat => "DIV_FLOAT",
            Self::AddBigint => "ADD_BIGINT",
            Self::SubBigint => "SUB_BIGINT",
            Self::MulBigint => "MUL_BIGINT",
            Self::DivBigint => "DIV_BIGINT",
            Self::ModBigint => "MOD_BIGINT",
            Self::BitAndBigint => "BIT_AND_BIGINT",
            Self::BitOrBigint => "BIT_OR_BIGINT",
            Self::BitXorBigint => "BIT_XOR_BIGINT",
            Self::ShlBigint => "SHL_BIGINT",
            Self::ShrBigint => "SHR_BIGINT",
            Self::CmpIntEq => "CMP_INT_EQ",
            Self::CmpIntNotEq => "CMP_INT_NOT_EQ",
            Self::CmpIntLt => "CMP_INT_LT",
            Self::CmpIntLtEq => "CMP_INT_LT_EQ",
            Self::CmpIntGt => "CMP_INT_GT",
            Self::CmpIntGtEq => "CMP_INT_GT_EQ",
            Self::CmpFloatEq => "CMP_FLOAT_EQ",
            Self::CmpFloatNotEq => "CMP_FLOAT_NOT_EQ",
            Self::CmpFloatLt => "CMP_FLOAT_LT",
            Self::CmpFloatLtEq => "CMP_FLOAT_LT_EQ",
            Self::CmpFloatGt => "CMP_FLOAT_GT",
            Self::CmpFloatGtEq => "CMP_FLOAT_GT_EQ",
            Self::CmpBigintEq => "CMP_BIGINT_EQ",
            Self::CmpBigintNotEq => "CMP_BIGINT_NOT_EQ",
            Self::CmpBigintLt => "CMP_BIGINT_LT",
            Self::CmpBigintLtEq => "CMP_BIGINT_LT_EQ",
            Self::CmpBigintGt => "CMP_BIGINT_GT",
            Self::CmpBigintGtEq => "CMP_BIGINT_GT_EQ",
            Self::Not => "NOT",
            Self::Neg => "NEG",
            Self::LoadNull => "LOAD_NULL",
            Self::LoadTrue => "LOAD_TRUE",
            Self::LoadFalse => "LOAD_FALSE",
            Self::LoadIntSmall => "LOAD_INT_SMALL",
            Self::LoadConst => "LOAD_CONST",
            Self::LoadVar => "LOAD_VAR",
            Self::StoreVar => "STORE_VAR",
            Self::StoreVarLoadVar => "STORE_VAR_LOAD_VAR",
            Self::LoadGlobal => "LOAD_GLOBAL",
            Self::StoreGlobal => "STORE_GLOBAL",
            Self::LoadField => "LOAD_FIELD",
            Self::StoreField => "STORE_FIELD",
            Self::InitField => "INIT_FIELD",
            Self::InitSpread => "INIT_SPREAD",
            Self::Pop => "POP",
            Self::Copy => "COPY",
            Self::AllocArray => "ALLOC_ARRAY",
            Self::ConcatStrings => "CONCAT_STRINGS",
            Self::AllocTuple => "ALLOC_TUPLE",
            Self::LoadTupleField => "LOAD_TUPLE_FIELD",
            Self::IntToFloat => "INT_TO_FLOAT",
            Self::FloatAbs => "FLOAT_ABS",
            Self::FloatSqrt => "FLOAT_SQRT",
            Self::FloatFloor => "FLOAT_FLOOR",
            Self::FloatCeil => "FLOAT_CEIL",
            Self::FloatTrunc => "FLOAT_TRUNC",
            Self::FloatTruncToInt => "FLOAT_TRUNC_TO_INT",
            Self::IntClz => "INT_CLZ",
            Self::IntCtz => "INT_CTZ",
            Self::IntPopcnt => "INT_POPCNT",
            Self::AllocMap => "ALLOC_MAP",
            Self::AllocInstance => "ALLOC_INSTANCE",
            Self::InitInstance => "INIT_INSTANCE",
            Self::AllocVariant => "ALLOC_VARIANT",
            Self::LoadVariant => "LOAD_VARIANT",
            Self::SysOp => "SYS_OP",

            Self::Spawn => "SPAWN",
            Self::Call => "CALL",
            Self::CallExactArgs => "CALL_EXACT_ARGS",

            Self::IsType => "IS_TYPE",
            Self::DenseTag => "DENSE_TAG",
            Self::LoadType => "LOAD_TYPE",
            Self::BindType => "BIND_TYPE",
            Self::MakeBoundMethod => "MAKE_BOUND_METHOD",
            Self::LoadDeref => "LOAD_DEREF",
            Self::StoreDeref => "STORE_DEREF",
            Self::LoadCapture => "LOAD_CAPTURE",
            Self::StoreCapture => "STORE_CAPTURE",
            Self::CaptureRef => "CAPTURE_REF",
            Self::Jump => "JUMP",
            Self::PopJumpIfFalse => "POP_JUMP_IF_FALSE",
            Self::JumpIfFalse => "JUMP_IF_FALSE",
            Self::PopJumpIfTrue => "POP_JUMP_IF_TRUE",
            Self::JumpTable => "JUMP_TABLE",
            Self::MakeClosure => "MAKE_CLOSURE",
            Self::MakeGenericFunction => "MAKE_GENERIC_FUNCTION",
            Self::MakeGenericBoundMethod => "MAKE_GENERIC_BOUND_METHOD",
            Self::MakeGenericFunctionFromValue => "MAKE_GENERIC_FUNCTION_FROM_VALUE",
            Self::LoadVar2 => "LOAD_VAR2",
            Self::StoreVar2 => "STORE_VAR2",
            Self::NarrowBind => "NARROW_BIND",
        };
        f.write_str(name)
    }
}

#[inline]
pub fn read_u32(code: &[u8], pc: &mut usize) -> u32 {
    let val = u32::from_le_bytes(code[*pc..*pc + 4].try_into().unwrap());
    *pc += 4;
    val
}

#[inline]
pub fn read_u16(code: &[u8], pc: &mut usize) -> u16 {
    let val = u16::from_le_bytes(code[*pc..*pc + 2].try_into().unwrap());
    *pc += 2;
    val
}

#[inline]
pub fn read_i32(code: &[u8], pc: &mut usize) -> i32 {
    let val = i32::from_le_bytes(code[*pc..*pc + 4].try_into().unwrap());
    *pc += 4;
    val
}

#[inline]
#[allow(clippy::cast_possible_wrap)]
pub fn read_i8(code: &[u8], pc: &mut usize) -> i8 {
    let val = code[*pc] as i8;
    *pc += 1;
    val
}

#[derive(Clone, Copy, Debug, PartialEq, BorshSerialize, BorshDeserialize)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
}

#[derive(Clone, Copy, Debug, PartialEq, BorshSerialize, BorshDeserialize)]
pub enum CmpOp {
    Eq,
    NotEq,
    Lt,
    LtEq,
    Gt,
    GtEq,
}

#[derive(Clone, Copy, Debug, PartialEq, BorshSerialize, BorshDeserialize)]
pub enum UnaryOp {
    Not,
    Neg,
    Truthy,
    FloatAbs,
    FloatSqrt,
    FloatFloor,
    FloatCeil,
    FloatTrunc,
    FloatTruncToInt,
    IntClz,
    IntCtz,
    IntPopcnt,
}

impl std::fmt::Display for BinOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Mod => "%",
            BinOp::BitAnd => "&",
            BinOp::BitOr => "|",
            BinOp::BitXor => "^",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
        })
    }
}

impl CmpOp {
    #[must_use]
    pub const fn negated_int(self) -> Self {
        match self {
            Self::Eq => Self::NotEq,
            Self::NotEq => Self::Eq,
            Self::Lt => Self::GtEq,
            Self::LtEq => Self::Gt,
            Self::Gt => Self::LtEq,
            Self::GtEq => Self::Lt,
        }
    }

    pub const fn int_opcode(self) -> OpCode {
        match self {
            Self::Eq => OpCode::CmpIntEq,
            Self::NotEq => OpCode::CmpIntNotEq,
            Self::Lt => OpCode::CmpIntLt,
            Self::LtEq => OpCode::CmpIntLtEq,
            Self::Gt => OpCode::CmpIntGt,
            Self::GtEq => OpCode::CmpIntGtEq,
        }
    }
}

impl std::fmt::Display for CmpOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            CmpOp::Eq => "==",
            CmpOp::NotEq => "!=",
            CmpOp::Lt => "<",
            CmpOp::LtEq => "<=",
            CmpOp::Gt => ">",
            CmpOp::GtEq => ">=",
        })
    }
}

impl std::fmt::Display for UnaryOp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            UnaryOp::Not => "!",
            UnaryOp::Neg => "-",
            UnaryOp::Truthy => "truthy",
            UnaryOp::FloatAbs => "float_abs",
            UnaryOp::FloatSqrt => "float_sqrt",
            UnaryOp::FloatFloor => "float_floor",
            UnaryOp::FloatCeil => "float_ceil",
            UnaryOp::FloatTrunc => "float_trunc",
            UnaryOp::FloatTruncToInt => "float_trunc_to_int",
            UnaryOp::IntClz => "int_clz",
            UnaryOp::IntCtz => "int_ctz",
            UnaryOp::IntPopcnt => "int_popcnt",
        })
    }
}

impl std::fmt::Display for Instruction {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Instruction::LoadConst(i) => write!(f, "LOAD_CONST {i}"),
            Instruction::LoadVar(i) => write!(f, "LOAD_VAR {i}"),
            Instruction::StoreVar(i) => write!(f, "STORE_VAR {i}"),
            Instruction::StoreVarLoadVar(i) => write!(f, "STORE_VAR_LOAD_VAR {i}"),
            Instruction::LoadGlobal(i) => write!(f, "LOAD_GLOBAL {i}"),
            Instruction::StoreGlobal(i) => write!(f, "STORE_GLOBAL {i}"),
            Instruction::LoadField(i) => write!(f, "LOAD_FIELD {i}"),
            Instruction::VirtualLoadField(i) => write!(f, "VIRTUAL_LOAD_FIELD {i}"),
            Instruction::VirtualStoreField(i) => write!(f, "VIRTUAL_STORE_FIELD {i}"),
            Instruction::StoreField(i) => write!(f, "STORE_FIELD {i}"),
            Instruction::LoadFieldLocal(i) => write!(f, "LOAD_FIELD_LOCAL {i}"),
            Instruction::StoreFieldLocal(i) => write!(f, "STORE_FIELD_LOCAL {i}"),
            Instruction::InitField(i) => write!(f, "INIT_FIELD {i}"),
            Instruction::InitSpread(i) => write!(f, "INIT_SPREAD {i}"),
            Instruction::Pop(n) => write!(f, "POP {n}"),
            Instruction::Copy(i) => write!(f, "COPY {i}"),
            Instruction::Jump(o) => write!(f, "JUMP {o:+}"),
            Instruction::PopJumpIfFalse(o) => write!(f, "POP_JUMP_IF_FALSE {o:+}"),
            Instruction::JumpIfFalse(o) => write!(f, "JUMP_IF_FALSE {o:+}"),
            Instruction::PopJumpIfTrue(o) => write!(f, "POP_JUMP_IF_TRUE {o:+}"),
            Instruction::BinOp(op) => write!(f, "BIN_OP {op}"),
            Instruction::CmpOp(op) => write!(f, "CMP_OP {op}"),
            Instruction::AddInt => f.write_str("ADD_INT"),
            Instruction::SubInt => f.write_str("SUB_INT"),
            Instruction::MulInt => f.write_str("MUL_INT"),
            Instruction::DivInt => f.write_str("DIV_INT"),
            Instruction::ModInt => f.write_str("MOD_INT"),
            Instruction::AddFloat => f.write_str("ADD_FLOAT"),
            Instruction::SubFloat => f.write_str("SUB_FLOAT"),
            Instruction::MulFloat => f.write_str("MUL_FLOAT"),
            Instruction::DivFloat => f.write_str("DIV_FLOAT"),
            Instruction::AddBigint => f.write_str("ADD_BIGINT"),
            Instruction::SubBigint => f.write_str("SUB_BIGINT"),
            Instruction::MulBigint => f.write_str("MUL_BIGINT"),
            Instruction::DivBigint => f.write_str("DIV_BIGINT"),
            Instruction::ModBigint => f.write_str("MOD_BIGINT"),
            Instruction::BitAndBigint => f.write_str("BIT_AND_BIGINT"),
            Instruction::BitOrBigint => f.write_str("BIT_OR_BIGINT"),
            Instruction::BitXorBigint => f.write_str("BIT_XOR_BIGINT"),
            Instruction::ShlBigint => f.write_str("SHL_BIGINT"),
            Instruction::ShrBigint => f.write_str("SHR_BIGINT"),
            Instruction::CmpIntOp(op) => write!(f, "CMP_INT_OP {op}"),
            Instruction::CmpFloatOp(op) => write!(f, "CMP_FLOAT_OP {op}"),
            Instruction::CmpBigintOp(op) => write!(f, "CMP_BIGINT_OP {op}"),
            Instruction::UnaryOp(op) => write!(f, "UNARY_OP {op}"),
            Instruction::AllocArray(n) => write!(f, "ALLOC_ARRAY {n}"),
            Instruction::ConcatStrings(n) => write!(f, "CONCAT_STRINGS {n}"),
            Instruction::AllocTuple(n) => write!(f, "ALLOC_TUPLE {n}"),
            Instruction::LoadTupleField(i) => write!(f, "LOAD_TUPLE_FIELD {i}"),
            Instruction::LoadArrayElement => f.write_str("LOAD_ARRAY_ELEMENT"),
            Instruction::LoadMapElement => f.write_str("LOAD_MAP_ELEMENT"),
            Instruction::StoreArrayElement => f.write_str("STORE_ARRAY_ELEMENT"),
            Instruction::StoreMapElement => f.write_str("STORE_MAP_ELEMENT"),
            Instruction::AllocInstance {
                class_obj,
                ntypeargs,
            } => {
                write!(f, "ALLOC_INSTANCE {class_obj} ntypeargs={ntypeargs}")
            }
            Instruction::InitInstance(i) => write!(f, "INIT_INSTANCE {i}"),
            Instruction::AllocVariant(i) => write!(f, "ALLOC_VARIANT {i}"),
            Instruction::LoadVariant { enum_obj, variant } => {
                write!(f, "LOAD_VARIANT {enum_obj} {variant}")
            }
            Instruction::SysOp(callee) => write!(f, "SYS_OP {callee}"),

            Instruction::Spawn => write!(f, "SPAWN"),
            Instruction::Await => f.write_str("AWAIT"),
            Instruction::BeginTraceHook(settings) => write!(f, "BEGIN_TRACE_HOOK {settings}"),
            Instruction::EndTraceHook => f.write_str("END_TRACE_HOOK"),
            Instruction::TraceHookHidden => f.write_str("TRACE_HOOK_HIDDEN"),
            Instruction::TraceHookTiming => f.write_str("TRACE_HOOK_TIMING"),
            Instruction::TraceHookSpan => f.write_str("TRACE_HOOK_SPAN"),
            Instruction::TraceHookRich => f.write_str("TRACE_HOOK_RICH"),
            Instruction::TraceHookEmptySpan => f.write_str("TRACE_HOOK_EMPTY_SPAN"),
            Instruction::SatisfiesBound => f.write_str("SATISFIES_BOUND"),

            Instruction::CallHooked { callee, ntypeargs } => {
                write!(f, "CALL_HOOKED {callee} {ntypeargs}")
            }
            Instruction::Call { callee, ntypeargs } => {
                write!(f, "CALL {callee} ntypeargs={ntypeargs}")
            }
            Instruction::CallLocal { callee, ntypeargs } => {
                write!(f, "CALL_LOCAL {callee} ntypeargs={ntypeargs}")
            }
            Instruction::MakeGenericFunction {
                function,
                ntypeargs,
            } => {
                write!(f, "MAKE_GENERIC_FUNCTION {function} ntypeargs={ntypeargs}")
            }
            Instruction::MakeGenericBoundMethod {
                function,
                ntypeargs,
            } => {
                write!(
                    f,
                    "MAKE_GENERIC_BOUND_METHOD {function} ntypeargs={ntypeargs}"
                )
            }
            Instruction::MakeGenericFunctionFromValue { ntypeargs } => {
                write!(f, "MAKE_GENERIC_FUNCTION_FROM_VALUE ntypeargs={ntypeargs}")
            }
            Instruction::CallIndirect => f.write_str("CALL_INDIRECT"),
            Instruction::SetCallTrace => f.write_str("SET_CALL_TRACE"),

            Instruction::VirtualCall {
                nargs,
                ntypeargs,
                self_arg,
            } => {
                write!(
                    f,
                    "VIRTUAL_CALL nargs={nargs} ntypeargs={ntypeargs} self_arg={self_arg}"
                )
            }

            Instruction::Throw => f.write_str("THROW"),
            Instruction::Rethrow => f.write_str("RETHROW"),
            Instruction::MakeVirtualBoundMethod { ntypeargs } => {
                write!(f, "MAKE_VIRTUAL_BOUND_METHOD {ntypeargs}")
            }
            Instruction::MakeVirtualFunction { ntypeargs } => {
                write!(f, "MAKE_VIRTUAL_FUNCTION {ntypeargs}")
            }

            Instruction::Return => f.write_str("RETURN"),
            Instruction::AllocMap(n) => write!(f, "ALLOC_MAP {n}"),
            Instruction::JumpTable(table_idx) => {
                write!(f, "JUMP_TABLE {table_idx}")
            }
            Instruction::Discriminant => f.write_str("DISCRIMINANT"),
            Instruction::TypeTag => f.write_str("TYPE_TAG"),
            Instruction::LoadCurrentPackage(i) => write!(f, "LOAD_CURRENT_PACKAGE {i}"),
            Instruction::IsType(i) => write!(f, "IS_TYPE {i}"),
            Instruction::NarrowBind { ty, destination } => {
                write!(f, "NARROW_BIND {ty} {destination}")
            }
            Instruction::LoadType(i) => write!(f, "LOAD_TYPE {i}"),
            Instruction::BindType(i) => write!(f, "BIND_TYPE {i}"),
            Instruction::DenseTag(i) => write!(f, "DENSE_TAG {i}"),
            Instruction::Unreachable => f.write_str("UNREACHABLE"),
            Instruction::MakeClosure {
                obj_idx,
                capture_count,
                ntypeargs,
            } => {
                if *ntypeargs > 0 {
                    write!(
                        f,
                        "MAKE_CLOSURE {} captures={} ntypeargs={}",
                        obj_idx.raw(),
                        capture_count,
                        ntypeargs
                    )
                } else {
                    write!(f, "MAKE_CLOSURE {} {}", obj_idx.raw(), capture_count)
                }
            }
            Instruction::MakeBoundMethod(global_idx) => {
                write!(f, "MAKE_BOUND_METHOD {global_idx}")
            }
            Instruction::MakeCell => f.write_str("MAKE_CELL"),
            Instruction::LoadDeref(slot) => write!(f, "LOAD_DEREF {slot}"),
            Instruction::StoreDeref(slot) => write!(f, "STORE_DEREF {slot}"),
            Instruction::LoadCapture(idx) => write!(f, "LOAD_CAPTURE {idx}"),
            Instruction::StoreCapture(idx) => write!(f, "STORE_CAPTURE {idx}"),
            Instruction::CaptureRef(idx) => write!(f, "CAPTURE_REF {idx}"),
            Instruction::SendEvent => f.write_str("SEND_EVENT"),
            Instruction::ContainerLen => f.write_str("CONTAINER_LEN"),
            Instruction::LoadArrayElementLocal => f.write_str("LOAD_ARRAY_ELEMENT_LOCAL"),
            Instruction::StoreArrayElementLocal => f.write_str("STORE_ARRAY_ELEMENT_LOCAL"),
            Instruction::ContainerLenLocal => f.write_str("CONTAINER_LEN_LOCAL"),
            Instruction::LoadVar2(a, b) => write!(f, "LOAD_VAR2 {a} {b}"),
            Instruction::StoreVar2(a, b) => write!(f, "STORE_VAR2 {a} {b}"),
            Instruction::IsNull => f.write_str("IS_NULL"),
            Instruction::IntToFloat => f.write_str("INT_TO_FLOAT"),
            Instruction::CallEquals(callee) => write!(f, "CALL_EQUALS {callee}"),
            Instruction::AddLocalSmall(dst, src, value) => {
                write!(f, "ADD_LOCAL_SMALL {dst} {src} {value}")
            }
            Instruction::LoadVarField(slot, field) => write!(f, "LOAD_VAR_FIELD {slot} {field}"),
            Instruction::LoadVarFieldLocal(slot, field) => {
                write!(f, "LOAD_VAR_FIELD_LOCAL {slot} {field}")
            }
            Instruction::JumpIfLocalsCmp { cmp, a, b, offset } => {
                write!(f, "JUMP_IF_LOCALS_CMP {a} {cmp} {b} {offset:+}")
            }
            Instruction::JumpIfLocalConstCmp {
                cmp,
                a,
                constant,
                offset,
            } => write!(
                f,
                "JUMP_IF_LOCAL_CONST_CMP {a} {cmp} const {constant} {offset:+}"
            ),
        }
    }
}

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub enum OperandMeta {
    Var(String),
    Field(String),
    Callable(String),
    Global(String),
    Object(String),
    Const(String),
}

impl OperandMeta {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Var(s)
            | Self::Field(s)
            | Self::Callable(s)
            | Self::Global(s)
            | Self::Object(s)
            | Self::Const(s) => s,
        }
    }
}

#[derive(Clone, Debug, Default, BorshSerialize, BorshDeserialize)]
pub struct InstructionMeta {
    pub operand: Option<OperandMeta>,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LineTableEntry {
    pub pc: usize,
    pub span: Span,
    pub line: usize,
    pub sequence_point: bool,
    pub discriminator: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct DebugLocalScope {
    pub slot: usize,
    pub name: String,
    pub scope_span: Span,
}

#[derive(Clone, Debug, PartialEq, BorshSerialize, BorshDeserialize)]
pub struct ExceptionTableEntry {
    pub start_pc: usize,
    pub end_pc: usize,
    pub handler_pc: usize,
    pub error_slot: usize,
    pub context_slot: usize,
}

pub const LOG_EVENT: &str = "$baml_log";

#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ShieldRange {
    pub start_pc: usize,
    pub end_pc: usize,
}

#[derive(Clone, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct InlineFrame {
    pub function: crate::types::FunctionIdentity,
    pub package: Option<baml_base::Name>,
    pub source_file: String,
    pub call_line: usize,
    pub parent: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct InlineTableEntry {
    pub pc: usize,
    pub frame: Option<u32>,
}

fn inline_frame_in(table: &[InlineTableEntry], pc: usize) -> Option<u32> {
    let next = table.partition_point(|entry| entry.pc <= pc);
    next.checked_sub(1).and_then(|index| table[index].frame)
}

#[derive(Clone, Debug, Default, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct BlockPcs {
    pub statements: Vec<Option<usize>>,
    pub terminator: Option<usize>,
    pub start: Option<usize>,
}

fn pc_in_ranges(ranges: &[ShieldRange], pc: usize) -> bool {
    let next = ranges.partition_point(|range| range.start_pc <= pc);
    next > 0 && pc < ranges[next - 1].end_pc
}

#[derive(Clone, Debug, PartialEq, BorshSerialize, BorshDeserialize)]
pub struct HandlerContextEntry {
    pub start_pc: usize,
    pub end_pc: usize,
    pub handler_pc: usize,
    pub context_slot: usize,
}

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct CompactJumpTable {
    pub min: i64,
    pub offsets: Vec<Option<i32>>,
}

impl CompactJumpTable {
    pub fn lookup(&self, value: i64) -> Option<i32> {
        if value < self.min {
            return None;
        }
        let index = usize::try_from(value.abs_diff(self.min)).ok()?;
        self.offsets.get(index).copied().flatten()
    }
}

#[derive(Debug, Default)]
pub struct FieldSites(Box<[AtomicU64]>);

impl FieldSites {
    pub const NONE: u16 = u16::MAX;

    fn new(len: usize) -> Self {
        Self((0..len).map(|_| AtomicU64::new(0)).collect())
    }

    #[must_use]
    #[allow(clippy::inline_always)]
    #[inline(always)]
    pub fn get(&self, site: usize) -> Option<&AtomicU64> {
        self.0.get(site)
    }

    #[must_use]
    #[allow(clippy::inline_always)]
    #[inline(always)]
    pub fn hit(entry: u64, class: u64) -> Option<u64> {
        (entry & !0b111 == class).then_some((entry >> 1) & 0b11)
    }

    #[must_use]
    pub fn entry(class: u64, kind_code: u64) -> u64 {
        class | kind_code << 1 | 1
    }

    pub fn remember(entry: &AtomicU64, class: u64, kind_code: u64) {
        entry.store(Self::entry(class, kind_code), Ordering::Relaxed);
    }
}

impl Clone for FieldSites {
    fn clone(&self) -> Self {
        Self::new(self.0.len())
    }
}

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct CompactCode {
    pub trace_hook_finish_pc: Option<usize>,
    pub code: Vec<u8>,
    pub call_layouts: BTreeMap<usize, baml_type::CallLayout>,
    pub line_table: Vec<LineTableEntry>,
    pub exception_table: Vec<ExceptionTableEntry>,
    pub handler_context_table: Vec<HandlerContextEntry>,
    pub shield_table: Vec<ShieldRange>,
    pub inline_table: Vec<InlineTableEntry>,
    pub jump_tables: Vec<CompactJumpTable>,
    pub max_stack: usize,
    pub frame_slots: usize,
    #[cfg(debug_assertions)]
    pub operand_depths: Vec<u32>,
    #[borsh(skip)]
    pub field_sites: FieldSites,
}

impl CompactCode {
    pub fn line_entry_for_pc(&self, pc: usize) -> Option<&LineTableEntry> {
        if self.line_table.is_empty() {
            return None;
        }
        let idx = self.line_table.partition_point(|entry| entry.pc <= pc);
        (idx > 0).then(|| &self.line_table[idx - 1])
    }

    pub fn source_line_for_pc(&self, pc: usize) -> usize {
        self.line_entry_for_pc(pc).map_or(0, |entry| entry.line)
    }

    pub fn exception_handlers_for_pc(
        &self,
        pc: usize,
    ) -> impl Iterator<Item = &ExceptionTableEntry> {
        self.exception_table
            .iter()
            .filter(move |e| pc >= e.start_pc && pc < e.end_pc)
    }

    pub fn pc_is_shielded(&self, pc: usize) -> bool {
        pc_in_ranges(&self.shield_table, pc)
    }

    pub fn inline_frame_for_pc(&self, pc: usize) -> Option<u32> {
        inline_frame_in(&self.inline_table, pc)
    }
}

#[derive(Clone, Debug, BorshSerialize, BorshDeserialize)]
pub struct Bytecode {
    pub instructions: Vec<Instruction>,

    pub call_layouts: BTreeMap<usize, baml_type::CallLayout>,

    pub constants: Vec<ConstValue>,

    #[borsh(skip)]
    pub resolved_constants: Vec<crate::Value>,

    pub jump_tables: Vec<JumpTableData>,

    pub field_copy_sets: Vec<FieldCopySet>,

    pub class_init_plans: Vec<ClassInitPlan>,

    pub switch_tables: Vec<SwitchTable>,

    pub line_table: Vec<LineTableEntry>,

    pub meta: Vec<InstructionMeta>,

    pub exception_table: Vec<ExceptionTableEntry>,

    pub handler_context_table: Vec<HandlerContextEntry>,

    pub shield_table: Vec<ShieldRange>,

    pub inline_frames: Vec<InlineFrame>,

    pub inline_table: Vec<InlineTableEntry>,

    #[borsh(skip)]
    pub block_pcs: Vec<BlockPcs>,

    #[borsh(skip)]
    pub compact: Option<CompactCode>,
}

impl Default for Bytecode {
    fn default() -> Self {
        Self::new()
    }
}

impl Bytecode {
    pub fn new() -> Self {
        Self {
            instructions: Vec::new(),
            call_layouts: BTreeMap::new(),
            constants: Vec::new(),
            resolved_constants: Vec::new(),
            jump_tables: Vec::new(),
            field_copy_sets: Vec::new(),
            class_init_plans: Vec::new(),
            switch_tables: Vec::new(),
            line_table: Vec::new(),
            meta: Vec::new(),
            exception_table: Vec::new(),
            shield_table: Vec::new(),
            inline_frames: Vec::new(),
            inline_table: Vec::new(),
            block_pcs: Vec::new(),
            handler_context_table: Vec::new(),
            compact: None,
        }
    }

    pub fn line_entry_for_pc(&self, pc: usize) -> Option<&LineTableEntry> {
        if self.line_table.is_empty() {
            return None;
        }
        let idx = self.line_table.partition_point(|entry| entry.pc <= pc);
        (idx > 0).then(|| &self.line_table[idx - 1])
    }

    pub fn source_line_for_pc(&self, pc: usize) -> usize {
        self.line_entry_for_pc(pc).map_or(0, |entry| entry.line)
    }

    pub fn exception_handlers_for_pc(
        &self,
        pc: usize,
    ) -> impl Iterator<Item = &ExceptionTableEntry> {
        self.exception_table
            .iter()
            .filter(move |e| pc >= e.start_pc && pc < e.end_pc)
    }

    pub fn pc_is_shielded(&self, pc: usize) -> bool {
        pc_in_ranges(&self.shield_table, pc)
    }

    pub fn inline_frame_for_pc(&self, pc: usize) -> Option<u32> {
        inline_frame_in(&self.inline_table, pc)
    }

    pub fn inline_stack(
        &self,
        frame: Option<u32>,
        line: usize,
    ) -> Vec<(Option<&InlineFrame>, usize)> {
        let mut stack = Vec::new();
        let mut line = line;
        let mut next = frame;
        for _ in 0..self.inline_frames.len() {
            let Some(inlined) = next.and_then(|index| self.inline_frames.get(index as usize))
            else {
                break;
            };
            stack.push((Some(inlined), line));
            line = inlined.call_line;
            next = inlined.parent;
        }
        stack.push((None, line));
        stack.reverse();
        stack
    }

    pub fn lower_to_compact(&self) -> CompactCode {
        self.lower_with_layout().0
    }

    #[allow(
        clippy::cast_possible_wrap,
        clippy::cast_sign_loss,
        clippy::cast_possible_truncation,
        clippy::cast_lossless
    )]
    pub(crate) fn lower_with_layout(&self) -> (CompactCode, Vec<usize>) {
        let n = self.instructions.len();
        let mut index_to_offset: Vec<usize> = Vec::with_capacity(n + 1);
        let mut opcodes: Vec<OpCode> = Vec::with_capacity(n);
        let mut byte_offset: usize = 0;

        for instr in &self.instructions {
            index_to_offset.push(byte_offset);
            let op = self.instruction_to_opcode(instr);
            byte_offset += op.encoded_size();
            opcodes.push(op);
        }
        index_to_offset.push(byte_offset);

        let mut code: Vec<u8> = Vec::with_capacity(byte_offset);
        let mut field_sites: usize = 0;

        for (i, instr) in self.instructions.iter().enumerate() {
            let op = opcodes[i];
            code.push(op as u8);

            match instr {
                Instruction::SatisfiesBound
                | Instruction::EndTraceHook
                | Instruction::TraceHookHidden
                | Instruction::TraceHookTiming
                | Instruction::TraceHookSpan
                | Instruction::TraceHookRich
                | Instruction::TraceHookEmptySpan
                | Instruction::Return
                | Instruction::Await
                | Instruction::Throw
                | Instruction::Rethrow
                | Instruction::LoadArrayElement
                | Instruction::LoadMapElement
                | Instruction::StoreArrayElement
                | Instruction::StoreMapElement
                | Instruction::CallIndirect
                | Instruction::SetCallTrace
                | Instruction::Discriminant
                | Instruction::TypeTag
                | Instruction::Unreachable
                | Instruction::MakeCell
                | Instruction::SendEvent
                | Instruction::ContainerLen
                | Instruction::LoadArrayElementLocal
                | Instruction::StoreArrayElementLocal
                | Instruction::ContainerLenLocal
                | Instruction::IsNull
                | Instruction::IntToFloat
                | Instruction::Spawn => {}

                Instruction::BinOp(_)
                | Instruction::CmpOp(_)
                | Instruction::UnaryOp(_)
                | Instruction::AddInt
                | Instruction::SubInt
                | Instruction::MulInt
                | Instruction::DivInt
                | Instruction::ModInt
                | Instruction::AddFloat
                | Instruction::SubFloat
                | Instruction::MulFloat
                | Instruction::DivFloat
                | Instruction::AddBigint
                | Instruction::SubBigint
                | Instruction::MulBigint
                | Instruction::DivBigint
                | Instruction::ModBigint
                | Instruction::BitAndBigint
                | Instruction::BitOrBigint
                | Instruction::BitXorBigint
                | Instruction::ShlBigint
                | Instruction::ShrBigint
                | Instruction::CmpIntOp(_)
                | Instruction::CmpFloatOp(_)
                | Instruction::CmpBigintOp(_) => {}

                Instruction::LoadConst(idx) => {
                    match op {
                        OpCode::LoadNull | OpCode::LoadTrue | OpCode::LoadFalse => {
                        }
                        OpCode::LoadIntSmall => {
                            let ConstValue::Int(n) = self.constants[*idx] else {
                                unreachable!("pass 1 chose LoadIntSmall");
                            };
                            code.push(n as i8 as u8);
                        }
                        OpCode::LoadConst => {
                            code.extend_from_slice(
                                &u32::try_from(*idx)
                                    .expect("constant index fits u32")
                                    .to_le_bytes(),
                            );
                        }
                        _ => unreachable!("pass 1 opcode mismatch for LoadConst"),
                    }
                }

                Instruction::LoadVar(v)
                | Instruction::StoreVar(v)
                | Instruction::StoreVarLoadVar(v)
                | Instruction::LoadField(v)
                | Instruction::VirtualLoadField(v)
                | Instruction::VirtualStoreField(v)
                | Instruction::StoreField(v)
                | Instruction::LoadFieldLocal(v)
                | Instruction::StoreFieldLocal(v)
                | Instruction::InitField(v)
                | Instruction::InitSpread(v)
                | Instruction::InitInstance(v)
                | Instruction::Pop(v)
                | Instruction::Copy(v)
                | Instruction::AllocArray(v)
                | Instruction::ConcatStrings(v)
                | Instruction::AllocTuple(v)
                | Instruction::LoadTupleField(v)
                | Instruction::AllocMap(v)
                | Instruction::IsType(v)
                | Instruction::DenseTag(v)
                | Instruction::LoadType(v)
                | Instruction::BindType(v)
                | Instruction::LoadCurrentPackage(v)
                | Instruction::LoadDeref(v)
                | Instruction::StoreDeref(v)
                | Instruction::LoadCapture(v)
                | Instruction::StoreCapture(v)
                | Instruction::CaptureRef(v) => {
                    code.extend_from_slice(
                        &u32::try_from(*v).expect("operand fits u32").to_le_bytes(),
                    );
                }

                Instruction::LoadGlobal(g)
                | Instruction::StoreGlobal(g)
                | Instruction::SysOp(g)
                | Instruction::CallEquals(g)
                | Instruction::MakeBoundMethod(g) => {
                    code.extend_from_slice(
                        &u32::try_from(g.into_raw())
                            .expect("global index fits u32")
                            .to_le_bytes(),
                    );
                }

                Instruction::BeginTraceHook(settings) => code.push(u8::from(*settings)),
                Instruction::CallHooked { callee, ntypeargs }
                | Instruction::Call { callee, ntypeargs }
                | Instruction::CallLocal { callee, ntypeargs } => {
                    code.extend_from_slice(
                        &u32::try_from(callee.into_raw())
                            .expect("global index fits u32")
                            .to_le_bytes(),
                    );
                    code.extend_from_slice(&ntypeargs.to_le_bytes());
                }

                Instruction::MakeGenericFunction {
                    function,
                    ntypeargs,
                }
                | Instruction::MakeGenericBoundMethod {
                    function,
                    ntypeargs,
                } => {
                    code.extend_from_slice(
                        &u32::try_from(function.into_raw())
                            .expect("global index fits u32")
                            .to_le_bytes(),
                    );
                    code.extend_from_slice(&ntypeargs.to_le_bytes());
                }

                Instruction::MakeGenericFunctionFromValue { ntypeargs }
                | Instruction::MakeVirtualBoundMethod { ntypeargs }
                | Instruction::MakeVirtualFunction { ntypeargs } => {
                    code.extend_from_slice(&ntypeargs.to_le_bytes());
                }

                Instruction::VirtualCall {
                    nargs,
                    ntypeargs,
                    self_arg,
                } => {
                    debug_assert!(
                        self_arg < nargs,
                        "virtual call dispatches on value argument {self_arg} of {nargs}"
                    );
                    code.extend_from_slice(&nargs.to_le_bytes());
                    code.extend_from_slice(&ntypeargs.to_le_bytes());
                    code.extend_from_slice(&self_arg.to_le_bytes());
                }

                Instruction::AllocVariant(o) => {
                    code.extend_from_slice(
                        &u32::try_from(o.into_raw())
                            .expect("object index fits u32")
                            .to_le_bytes(),
                    );
                }

                Instruction::LoadVariant { enum_obj, variant } => {
                    code.extend_from_slice(
                        &u32::try_from(enum_obj.into_raw())
                            .expect("object index fits u32")
                            .to_le_bytes(),
                    );
                    code.extend_from_slice(
                        &u32::try_from(*variant)
                            .expect("variant index fits u32")
                            .to_le_bytes(),
                    );
                }

                Instruction::AllocInstance {
                    class_obj,
                    ntypeargs,
                } => {
                    code.extend_from_slice(
                        &u32::try_from(class_obj.into_raw())
                            .expect("object index fits u32")
                            .to_le_bytes(),
                    );
                    code.extend_from_slice(&ntypeargs.to_le_bytes());
                }

                Instruction::Jump(offset)
                | Instruction::PopJumpIfFalse(offset)
                | Instruction::JumpIfFalse(offset)
                | Instruction::PopJumpIfTrue(offset) => {
                    let target_instr = (i as isize + offset) as usize;
                    let target_byte = index_to_offset[target_instr];
                    let instr_end = index_to_offset[i] + op.encoded_size();
                    let byte_delta = target_byte as i64 - instr_end as i64;
                    code.extend_from_slice(&(byte_delta as i32).to_le_bytes());
                }

                Instruction::JumpIfLocalsCmp {
                    cmp,
                    a,
                    b: rhs,
                    offset,
                }
                | Instruction::JumpIfLocalConstCmp {
                    cmp,
                    a,
                    constant: rhs,
                    offset,
                } => {
                    code.push(cmp.int_opcode() as u8);
                    code.extend_from_slice(
                        &u32::try_from(*a).expect("operand fits u32").to_le_bytes(),
                    );
                    code.extend_from_slice(
                        &u32::try_from(*rhs).expect("operand fits u32").to_le_bytes(),
                    );
                    let target_byte = index_to_offset[(i as isize + offset) as usize];
                    let instr_end = index_to_offset[i] + op.encoded_size();
                    let byte_delta = target_byte as i64 - instr_end as i64;
                    code.extend_from_slice(&(byte_delta as i32).to_le_bytes());
                }

                Instruction::JumpTable(table_idx) => {
                    code.extend_from_slice(
                        &u32::try_from(*table_idx)
                            .expect("table index fits u32")
                            .to_le_bytes(),
                    );
                    let default = self.jump_tables[*table_idx].default;
                    let target_instr = (i as isize + default) as usize;
                    let target_byte = index_to_offset[target_instr];
                    let instr_end = index_to_offset[i] + op.encoded_size();
                    let byte_delta = target_byte as i64 - instr_end as i64;
                    code.extend_from_slice(&(byte_delta as i32).to_le_bytes());
                }

                Instruction::MakeClosure {
                    obj_idx,
                    capture_count,
                    ntypeargs,
                } => {
                    code.extend_from_slice(
                        &u32::try_from(obj_idx.into_raw())
                            .expect("object index fits u32")
                            .to_le_bytes(),
                    );
                    code.extend_from_slice(
                        &u16::try_from(*capture_count)
                            .expect("capture_count fits u16")
                            .to_le_bytes(),
                    );
                    code.extend_from_slice(
                        &u16::try_from(*ntypeargs)
                            .expect("ntypeargs fits u16")
                            .to_le_bytes(),
                    );
                }

                Instruction::LoadVar2(a, b)
                | Instruction::StoreVar2(a, b)
                | Instruction::LoadVarField(a, b)
                | Instruction::LoadVarFieldLocal(a, b) => {
                    code.extend_from_slice(
                        &u32::try_from(*a).expect("operand fits u32").to_le_bytes(),
                    );
                    code.extend_from_slice(
                        &u32::try_from(*b).expect("operand fits u32").to_le_bytes(),
                    );
                }
                Instruction::AddLocalSmall(dst, src, value) => {
                    code.extend_from_slice(
                        &u32::try_from(*dst).expect("operand fits u32").to_le_bytes(),
                    );
                    code.extend_from_slice(
                        &u32::try_from(*src).expect("operand fits u32").to_le_bytes(),
                    );
                    code.extend_from_slice(&value.to_le_bytes());
                }
                Instruction::NarrowBind { ty, destination } => {
                    code.extend_from_slice(
                        &u32::try_from(*ty)
                            .expect("type constant fits u32")
                            .to_le_bytes(),
                    );
                    code.extend_from_slice(
                        &u32::try_from(*destination)
                            .expect("destination slot fits u32")
                            .to_le_bytes(),
                    );
                }
            }
            if op.has_field_site() {
                let site = u16::try_from(field_sites)
                    .ok()
                    .filter(|&site| site != FieldSites::NONE)
                    .unwrap_or(FieldSites::NONE);
                code.extend_from_slice(&site.to_le_bytes());
                field_sites += 1;
            }
        }

        debug_assert_eq!(code.len(), byte_offset, "pass 2 size mismatch");

        let line_table = self
            .line_table
            .iter()
            .map(|entry| LineTableEntry {
                pc: index_to_offset[entry.pc],
                span: entry.span,
                line: entry.line,
                sequence_point: entry.sequence_point,
                discriminator: entry.discriminator,
            })
            .collect();

        let exception_table = self
            .exception_table
            .iter()
            .map(|entry| ExceptionTableEntry {
                start_pc: index_to_offset[entry.start_pc],
                end_pc: index_to_offset[entry.end_pc],
                handler_pc: index_to_offset[entry.handler_pc],
                error_slot: entry.error_slot,
                context_slot: entry.context_slot,
            })
            .collect();

        let handler_context_table = self
            .handler_context_table
            .iter()
            .map(|entry| HandlerContextEntry {
                start_pc: index_to_offset[entry.start_pc],
                end_pc: index_to_offset
                    .get(entry.end_pc)
                    .copied()
                    .unwrap_or(code.len()),
                handler_pc: index_to_offset[entry.handler_pc],
                context_slot: entry.context_slot,
            })
            .collect();

        let jump_tables: Vec<CompactJumpTable> = self
            .jump_tables
            .iter()
            .enumerate()
            .map(|(table_idx, jtd)| {
                let instr_idx = self
                    .instructions
                    .iter()
                    .position(|instr| matches!(instr, Instruction::JumpTable(t) if *t == table_idx))
                    .expect("JumpTable instruction must exist for each jump_tables entry");
                let instr_end_byte = index_to_offset[instr_idx] + OpCode::JumpTable.encoded_size();

                let offsets: Vec<Option<i32>> = jtd
                    .offsets
                    .iter()
                    .map(|offset_opt| {
                        offset_opt.map(|isize_offset| {
                            let target_instr = (instr_idx as isize + isize_offset) as usize;
                            let target_byte = index_to_offset[target_instr];
                            let byte_offset = target_byte as i64 - instr_end_byte as i64;
                            byte_offset as i32
                        })
                    })
                    .collect();

                CompactJumpTable {
                    min: jtd.min,
                    offsets,
                }
            })
            .collect();

        let shield_table = self
            .shield_table
            .iter()
            .map(|range| ShieldRange {
                start_pc: index_to_offset[range.start_pc],
                end_pc: index_to_offset
                    .get(range.end_pc)
                    .copied()
                    .unwrap_or(code.len()),
            })
            .collect();

        let inline_table = self
            .inline_table
            .iter()
            .map(|entry| InlineTableEntry {
                pc: index_to_offset[entry.pc],
                frame: entry.frame,
            })
            .collect();

        let compact = CompactCode {
            trace_hook_finish_pc: self
                .instructions
                .iter()
                .position(|instruction| {
                    matches!(
                        instruction,
                        Instruction::EndTraceHook
                            | Instruction::TraceHookHidden
                            | Instruction::TraceHookTiming
                            | Instruction::TraceHookSpan
                            | Instruction::TraceHookRich
                            | Instruction::TraceHookEmptySpan
                    )
                })
                .map(|index| index_to_offset[index]),
            code,
            call_layouts: self
                .call_layouts
                .iter()
                .map(|(index, layout)| (index_to_offset[*index], layout.clone()))
                .collect(),
            line_table,
            exception_table,
            handler_context_table,
            shield_table,
            inline_table,
            jump_tables,
            field_sites: FieldSites::new(field_sites.min(usize::from(FieldSites::NONE))),
            max_stack: crate::stack_effect::UNVERIFIED_MAX_STACK,
            frame_slots: crate::stack_effect::UNVERIFIED_MAX_STACK,
            #[cfg(debug_assertions)]
            operand_depths: Vec::new(),
        };
        (compact, index_to_offset)
    }

    fn instruction_to_opcode(&self, instr: &Instruction) -> OpCode {
        match instr {
            Instruction::Return => OpCode::Return,
            Instruction::Await => OpCode::Await,
            Instruction::Throw => OpCode::Throw,
            Instruction::Rethrow => OpCode::Rethrow,
            Instruction::MakeVirtualBoundMethod { .. } => OpCode::MakeVirtualBoundMethod,
            Instruction::MakeVirtualFunction { .. } => OpCode::MakeVirtualFunction,
            Instruction::LoadArrayElement => OpCode::LoadArrayElement,
            Instruction::LoadMapElement => OpCode::LoadMapElement,
            Instruction::StoreArrayElement => OpCode::StoreArrayElement,
            Instruction::StoreMapElement => OpCode::StoreMapElement,
            Instruction::CallIndirect => OpCode::CallIndirect,
            Instruction::SetCallTrace => OpCode::SetCallTrace,

            Instruction::Discriminant => OpCode::Discriminant,
            Instruction::TypeTag => OpCode::TypeTag,
            Instruction::Unreachable => OpCode::Unreachable,
            Instruction::MakeCell => OpCode::MakeCell,
            Instruction::SendEvent => OpCode::SendEvent,
            Instruction::ContainerLen => OpCode::ContainerLen,
            Instruction::LoadArrayElementLocal => OpCode::LoadArrayElementLocal,
            Instruction::StoreArrayElementLocal => OpCode::StoreArrayElementLocal,
            Instruction::ContainerLenLocal => OpCode::ContainerLenLocal,
            Instruction::CallLocal { .. } => OpCode::CallLocal,
            Instruction::LoadFieldLocal(_) => OpCode::LoadFieldLocal,
            Instruction::AddLocalSmall(..) => OpCode::AddLocalSmall,
            Instruction::LoadVarField(..) => OpCode::LoadVarField,
            Instruction::LoadVarFieldLocal(..) => OpCode::LoadVarFieldLocal,
            Instruction::JumpIfLocalsCmp { .. } => OpCode::JumpIfLocalsCmp,
            Instruction::JumpIfLocalConstCmp { .. } => OpCode::JumpIfLocalConstCmp,
            Instruction::StoreFieldLocal(_) => OpCode::StoreFieldLocal,
            Instruction::LoadVar2(..) => OpCode::LoadVar2,
            Instruction::StoreVar2(..) => OpCode::StoreVar2,

            Instruction::BinOp(op) => match op {
                BinOp::Add => OpCode::Add,
                BinOp::Sub => OpCode::Sub,
                BinOp::Mul => OpCode::Mul,
                BinOp::Div => OpCode::Div,
                BinOp::Mod => OpCode::Mod,
                BinOp::BitAnd => OpCode::BitAnd,
                BinOp::BitOr => OpCode::BitOr,
                BinOp::BitXor => OpCode::BitXor,
                BinOp::Shl => OpCode::Shl,
                BinOp::Shr => OpCode::Shr,
            },
            Instruction::CmpOp(op) => match op {
                CmpOp::Eq => OpCode::Eq,
                CmpOp::NotEq => OpCode::NotEq,
                CmpOp::Lt => OpCode::Lt,
                CmpOp::LtEq => OpCode::LtEq,
                CmpOp::Gt => OpCode::Gt,
                CmpOp::GtEq => OpCode::GtEq,
            },
            Instruction::UnaryOp(op) => match op {
                UnaryOp::Not => OpCode::Not,
                UnaryOp::Neg => OpCode::Neg,
                UnaryOp::Truthy => OpCode::Truthy,
                UnaryOp::FloatAbs => OpCode::FloatAbs,
                UnaryOp::FloatSqrt => OpCode::FloatSqrt,
                UnaryOp::FloatFloor => OpCode::FloatFloor,
                UnaryOp::FloatCeil => OpCode::FloatCeil,
                UnaryOp::FloatTrunc => OpCode::FloatTrunc,
                UnaryOp::FloatTruncToInt => OpCode::FloatTruncToInt,
                UnaryOp::IntClz => OpCode::IntClz,
                UnaryOp::IntCtz => OpCode::IntCtz,
                UnaryOp::IntPopcnt => OpCode::IntPopcnt,
            },

            Instruction::LoadConst(idx) => match &self.constants[*idx] {
                ConstValue::Null => OpCode::LoadNull,
                ConstValue::Bool(true) => OpCode::LoadTrue,
                ConstValue::Bool(false) => OpCode::LoadFalse,
                ConstValue::Int(n) if i8::try_from(*n).is_ok() => OpCode::LoadIntSmall,
                _ => OpCode::LoadConst,
            },

            Instruction::LoadVar(_) => OpCode::LoadVar,
            Instruction::StoreVar(_) => OpCode::StoreVar,
            Instruction::StoreVarLoadVar(_) => OpCode::StoreVarLoadVar,
            Instruction::LoadGlobal(_) => OpCode::LoadGlobal,
            Instruction::StoreGlobal(_) => OpCode::StoreGlobal,
            Instruction::LoadField(_) => OpCode::LoadField,
            Instruction::VirtualLoadField(_) => OpCode::VirtualLoadField,
            Instruction::VirtualStoreField(_) => OpCode::VirtualStoreField,
            Instruction::StoreField(_) => OpCode::StoreField,
            Instruction::InitField(_) => OpCode::InitField,
            Instruction::InitSpread(_) => OpCode::InitSpread,
            Instruction::Pop(_) => OpCode::Pop,
            Instruction::Copy(_) => OpCode::Copy,
            Instruction::AllocArray(_) => OpCode::AllocArray,
            Instruction::ConcatStrings(_) => OpCode::ConcatStrings,
            Instruction::AllocTuple(_) => OpCode::AllocTuple,
            Instruction::LoadTupleField(_) => OpCode::LoadTupleField,
            Instruction::AllocMap(_) => OpCode::AllocMap,
            Instruction::AllocInstance { .. } => OpCode::AllocInstance,
            Instruction::InitInstance(_) => OpCode::InitInstance,
            Instruction::AllocVariant(_) => OpCode::AllocVariant,
            Instruction::LoadVariant { .. } => OpCode::LoadVariant,
            Instruction::SysOp(_) => OpCode::SysOp,
            Instruction::IsNull => OpCode::IsNull,
            Instruction::IntToFloat => OpCode::IntToFloat,
            Instruction::CallEquals(_) => OpCode::CallEquals,

            Instruction::Spawn => OpCode::Spawn,
            Instruction::CallHooked { .. } => OpCode::CallHooked,
            Instruction::BeginTraceHook(_) => OpCode::BeginTraceHook,
            Instruction::EndTraceHook => OpCode::EndTraceHook,
            Instruction::TraceHookHidden => OpCode::TraceHookHidden,
            Instruction::TraceHookTiming => OpCode::TraceHookTiming,
            Instruction::TraceHookSpan => OpCode::TraceHookSpan,
            Instruction::TraceHookRich => OpCode::TraceHookRich,
            Instruction::TraceHookEmptySpan => OpCode::TraceHookEmptySpan,
            Instruction::SatisfiesBound => OpCode::SatisfiesBound,

            Instruction::Call { .. } => OpCode::Call,

            Instruction::IsType(_) => OpCode::IsType,
            Instruction::NarrowBind { .. } => OpCode::NarrowBind,
            Instruction::DenseTag(_) => OpCode::DenseTag,
            Instruction::LoadType(_) => OpCode::LoadType,
            Instruction::BindType(_) => OpCode::BindType,
            Instruction::LoadCurrentPackage(_) => OpCode::LoadCurrentPackage,
            Instruction::MakeBoundMethod(_) => OpCode::MakeBoundMethod,
            Instruction::LoadDeref(_) => OpCode::LoadDeref,
            Instruction::StoreDeref(_) => OpCode::StoreDeref,
            Instruction::LoadCapture(_) => OpCode::LoadCapture,
            Instruction::StoreCapture(_) => OpCode::StoreCapture,
            Instruction::CaptureRef(_) => OpCode::CaptureRef,

            Instruction::AddInt => OpCode::AddInt,
            Instruction::SubInt => OpCode::SubInt,
            Instruction::MulInt => OpCode::MulInt,
            Instruction::DivInt => OpCode::DivInt,
            Instruction::ModInt => OpCode::ModInt,
            Instruction::AddFloat => OpCode::AddFloat,
            Instruction::SubFloat => OpCode::SubFloat,
            Instruction::MulFloat => OpCode::MulFloat,
            Instruction::DivFloat => OpCode::DivFloat,
            Instruction::AddBigint => OpCode::AddBigint,
            Instruction::SubBigint => OpCode::SubBigint,
            Instruction::MulBigint => OpCode::MulBigint,
            Instruction::DivBigint => OpCode::DivBigint,
            Instruction::ModBigint => OpCode::ModBigint,
            Instruction::BitAndBigint => OpCode::BitAndBigint,
            Instruction::BitOrBigint => OpCode::BitOrBigint,
            Instruction::BitXorBigint => OpCode::BitXorBigint,
            Instruction::ShlBigint => OpCode::ShlBigint,
            Instruction::ShrBigint => OpCode::ShrBigint,
            Instruction::CmpIntOp(op) => op.int_opcode(),
            Instruction::CmpFloatOp(op) => match op {
                CmpOp::Eq => OpCode::CmpFloatEq,
                CmpOp::NotEq => OpCode::CmpFloatNotEq,
                CmpOp::Lt => OpCode::CmpFloatLt,
                CmpOp::LtEq => OpCode::CmpFloatLtEq,
                CmpOp::Gt => OpCode::CmpFloatGt,
                CmpOp::GtEq => OpCode::CmpFloatGtEq,
            },
            Instruction::CmpBigintOp(op) => match op {
                CmpOp::Eq => OpCode::CmpBigintEq,
                CmpOp::NotEq => OpCode::CmpBigintNotEq,
                CmpOp::Lt => OpCode::CmpBigintLt,
                CmpOp::LtEq => OpCode::CmpBigintLtEq,
                CmpOp::Gt => OpCode::CmpBigintGt,
                CmpOp::GtEq => OpCode::CmpBigintGtEq,
            },

            Instruction::Jump(_) => OpCode::Jump,
            Instruction::PopJumpIfFalse(_) => OpCode::PopJumpIfFalse,
            Instruction::JumpIfFalse(_) => OpCode::JumpIfFalse,
            Instruction::PopJumpIfTrue(_) => OpCode::PopJumpIfTrue,

            Instruction::JumpTable(_) => OpCode::JumpTable,
            Instruction::MakeClosure { .. } => OpCode::MakeClosure,
            Instruction::MakeGenericFunction { .. } => OpCode::MakeGenericFunction,
            Instruction::MakeGenericBoundMethod { .. } => OpCode::MakeGenericBoundMethod,
            Instruction::MakeGenericFunctionFromValue { .. } => {
                OpCode::MakeGenericFunctionFromValue
            }
            Instruction::VirtualCall { .. } => OpCode::VirtualCall,
        }
    }
}

impl std::fmt::Display for Bytecode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for instruction in &self.instructions {
            writeln!(f, "{instruction}")?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod compact_tests {
    use super::*;
    use crate::types::ConstValue;

    fn make_bytecode(instructions: Vec<Instruction>, constants: Vec<ConstValue>) -> Bytecode {
        let meta = vec![InstructionMeta { operand: None }; instructions.len()];
        Bytecode {
            instructions,
            constants,
            call_layouts: BTreeMap::new(),
            resolved_constants: Vec::new(),
            jump_tables: Vec::new(),
            field_copy_sets: Vec::new(),
            class_init_plans: Vec::new(),
            switch_tables: Vec::new(),
            line_table: Vec::new(),
            meta,
            exception_table: Vec::new(),
            shield_table: Vec::new(),
            inline_frames: Vec::new(),
            inline_table: Vec::new(),
            block_pcs: Vec::new(),
            handler_context_table: Vec::new(),
            compact: None,
        }
    }

    fn kinds(values: &[i64]) -> Vec<SwitchKey> {
        values.iter().copied().map(SwitchKey::Kind).collect()
    }

    fn solved_kinds(values: &[i64]) -> SwitchTable {
        SwitchTable {
            dispatch: SwitchDispatch::solved(&kinds(values), |_| {
                unreachable!("a switch of kind keys names no declaration")
            }),
            key_names: Vec::new(),
        }
    }

    fn assert_dispatches(table: &SwitchTable, values: &[i64], strangers: &[i64]) {
        assert!(table.dispatch.is_dispatchable());
        for (arm, &value) in values.iter().enumerate() {
            assert_eq!(
                table.arm_of(value),
                Some(u32::try_from(arm).unwrap()),
                "key {value} selects arm {arm}"
            );
        }
        for &stranger in strangers {
            assert_eq!(table.arm_of(stranger), None, "{stranger} is no key");
        }
    }

    #[test]
    fn a_few_sparse_keys_are_hashed() {
        let values = [1, 100, 5_000, 70_000, 900_000];
        let table = solved_kinds(&values);
        assert!(matches!(table.dispatch, SwitchDispatch::Hash { .. }));
        assert_dispatches(&table, &values, &[0, 2, -1, 99, i64::MAX]);
    }

    #[test]
    fn a_vacant_slot_matches_no_value() {
        let values = [1, 100, 5_000, 70_000, 900_000];
        let table = solved_kinds(&values);
        let SwitchDispatch::Hash { slots, .. } = &table.dispatch else {
            panic!("five sparse keys are hashed");
        };
        assert!(
            slots.iter().any(Option::is_none),
            "five keys leave a power-of-two table with vacant slots"
        );
        assert_eq!(table.arm_of(i64::MIN), None);

        let with_lowest = [1, 100, i64::MIN, 70_000, 900_000];
        assert_dispatches(&solved_kinds(&with_lowest), &with_lowest, &[0, 5_000]);
    }

    fn scattered(count: usize, range: u64) -> Vec<usize> {
        let mut state = 0u64;
        let mut indices = Vec::with_capacity(count);
        while indices.len() < count {
            state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
            let mut mixed = state;
            mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
            mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
            mixed ^= mixed >> 31;
            let index = usize::try_from(mixed % range).expect("the range fits usize");
            if !indices.contains(&index) {
                indices.push(index);
            }
        }
        indices
    }

    #[test]
    fn sixty_four_scattered_keys_are_hashed_over_more_slots() {
        let base = baml_type::typetag::TypeTag::of_static_index(0).as_i64();
        let values: Vec<i64> = scattered(64, 3_000)
            .into_iter()
            .map(|index| base + i64::try_from(index).unwrap())
            .collect();
        let table = solved_kinds(&values);
        let SwitchDispatch::Hash { slots, .. } = &table.dispatch else {
            panic!("sixty-four keys are within the search's reach");
        };
        assert_eq!(slots.len(), 256);
        let strangers: Vec<i64> = (0..3_000)
            .map(|index| base + index)
            .filter(|value| !values.contains(value))
            .collect();
        assert_dispatches(&table, &values, &strangers);
    }

    #[test]
    fn a_wide_switch_is_sorted() {
        let values: Vec<i64> = (0..300i64).map(|arm| (arm * 7_919 + 3) % 100_003).collect();
        assert!(values.len() > SwitchDispatch::HASHED_KEYS);
        let table = solved_kinds(&values);
        assert!(matches!(table.dispatch, SwitchDispatch::Sorted(_)));
        assert_dispatches(&table, &values, &[-1, 100_003, 1]);
    }

    #[test]
    fn keys_the_search_cannot_separate_are_sorted() {
        let values = [0, 1 << 62, i64::MIN, (3u64 << 62).cast_signed(), 1];
        let table = solved_kinds(&values);
        assert!(matches!(table.dispatch, SwitchDispatch::Sorted(_)));
        assert_dispatches(&table, &values, &[2, -1, i64::MAX]);
    }

    #[test]
    fn arms_match_in_order_so_a_repeated_key_selects_the_first() {
        let table = solved_kinds(&[10, 2_000, 10, 300_000, 2_000]);
        assert_eq!(table.arm_of(10), Some(0));
        assert_eq!(table.arm_of(2_000), Some(1));
        assert_eq!(table.arm_of(300_000), Some(3));
    }

    #[test]
    fn a_switch_without_keys_selects_nothing() {
        let table = solved_kinds(&[]);
        assert!(table.dispatch.is_dispatchable());
        assert_eq!(table.arm_of(0), None);
    }

    #[test]
    fn a_declaration_key_is_solved_over_its_assigned_tag() {
        let keys = [
            SwitchKey::Kind(baml_type::typetag::INT),
            SwitchKey::Declaration(ObjectIndex::from_raw(41)),
            SwitchKey::Declaration(ObjectIndex::from_raw(7)),
        ];
        let tag_of = |declaration: ObjectIndex| {
            baml_type::typetag::TypeTag::of_static_index(declaration.raw())
        };
        let table = SwitchTable {
            dispatch: SwitchDispatch::solved(&keys, tag_of),
            key_names: Vec::new(),
        };
        assert_eq!(table.arm_of(baml_type::typetag::INT), Some(0));
        assert_eq!(
            table.arm_of(tag_of(ObjectIndex::from_raw(41)).as_i64()),
            Some(1)
        );
        assert_eq!(
            table.arm_of(tag_of(ObjectIndex::from_raw(7)).as_i64()),
            Some(2)
        );
        assert_eq!(
            table.arm_of(tag_of(ObjectIndex::from_raw(8)).as_i64()),
            None
        );
    }

    #[test]
    fn only_a_solved_table_of_its_stated_shape_dispatches() {
        let entry = |value| Some(SwitchEntry { value, arm: 0 });
        assert!(!SwitchDispatch::Keys(kinds(&[1, 2])).is_dispatchable());
        assert!(
            !SwitchDispatch::Hash {
                multiply: 1,
                shift: 0,
                slots: vec![entry(1), None, entry(2)],
            }
            .is_dispatchable(),
            "three slots are no power of two"
        );
        assert!(
            !SwitchDispatch::Hash {
                multiply: 1,
                shift: 64,
                slots: vec![entry(1), None],
            }
            .is_dispatchable(),
            "a shift of the whole width reads nothing"
        );
        assert!(
            !SwitchDispatch::Hash {
                multiply: 1,
                shift: 0,
                slots: Vec::new(),
            }
            .is_dispatchable()
        );
        assert!(
            !SwitchDispatch::Sorted(vec![
                SwitchEntry { value: 2, arm: 0 },
                SwitchEntry { value: 1, arm: 1 },
            ])
            .is_dispatchable(),
            "bisection needs ascending keys"
        );
    }

    #[test]
    fn block_pcs_are_compile_time_only() {
        let mut bytecode = make_bytecode(vec![Instruction::Return], vec![]);
        let without_positions = borsh::to_vec(&bytecode).unwrap();
        bytecode.block_pcs.push(BlockPcs {
            statements: vec![Some(0)],
            terminator: Some(0),
            start: Some(0),
        });
        let serialized = borsh::to_vec(&bytecode).unwrap();
        assert_eq!(serialized, without_positions);
        let restored: Bytecode = borsh::from_slice(&serialized).unwrap();
        assert!(restored.block_pcs.is_empty());
        assert_eq!(restored.instructions, bytecode.instructions);
    }

    #[test]
    fn trace_call_prefix_survives_serialization() {
        let bytecode = make_bytecode(
            vec![
                Instruction::SetCallTrace,
                Instruction::CallIndirect,
                Instruction::Return,
            ],
            vec![],
        );
        let serialized = borsh::to_vec(&bytecode).unwrap();
        let restored: Bytecode = borsh::from_slice(&serialized).unwrap();
        let compact = restored.lower_to_compact();
        assert_eq!(
            compact.code,
            vec![
                OpCode::SetCallTrace as u8,
                OpCode::CallIndirect as u8,
                OpCode::Return as u8,
            ]
        );
        assert_eq!(
            OpCode::try_from(OpCode::SetCallTrace as u8).unwrap(),
            OpCode::SetCallTrace
        );
    }

    #[test]
    fn call_layouts_survive_serialization_and_compact_pc_translation() {
        let mut bytecode = make_bytecode(
            vec![
                Instruction::LoadConst(0),
                Instruction::CallIndirect,
                Instruction::Return,
            ],
            vec![ConstValue::Int(1)],
        );
        let layout = baml_type::CallLayout(vec![None, Some(baml_base::Name::new("prefix"))]);
        bytecode.call_layouts.insert(1, layout.clone());
        let serialized = borsh::to_vec(&bytecode).unwrap();
        let restored: Bytecode = borsh::from_slice(&serialized).unwrap();
        assert_eq!(restored.call_layouts.get(&1), Some(&layout));
        let compact = restored.lower_to_compact();
        assert_eq!(compact.code[2], OpCode::CallIndirect as u8);
        assert_eq!(
            compact.call_layouts.into_iter().collect::<Vec<_>>(),
            vec![(2, layout)]
        );
    }

    #[test]
    fn encode_load_int_small_and_return() {
        let bc = make_bytecode(
            vec![Instruction::LoadConst(0), Instruction::Return],
            vec![ConstValue::Int(42)],
        );
        let compact = bc.lower_to_compact();
        assert_eq!(compact.code.len(), 3);
        assert_eq!(compact.code[0], OpCode::LoadIntSmall as u8);
        assert_eq!(compact.code[1], 42u8);
        assert_eq!(compact.code[2], OpCode::Return as u8);
    }

    #[test]
    fn conditional_branches_encode_both_directions_and_round_trip() {
        let branches = [(
            Instruction::PopJumpIfTrue as fn(isize) -> Instruction,
            OpCode::PopJumpIfTrue,
        )];
        for (branch, opcode) in branches {
            assert_eq!(opcode.encoded_size(), 5);
            assert_eq!(OpCode::try_from(opcode as u8).unwrap(), opcode);
            let bc = make_bytecode(
                vec![
                    branch(2),
                    Instruction::LoadConst(0),
                    branch(-2),
                    Instruction::Return,
                ],
                vec![ConstValue::Int(42)],
            );
            let code = bc.lower_to_compact().code;
            assert_eq!(code.len(), 13);
            assert_eq!(code[0], opcode as u8);
            assert_eq!(i32::from_le_bytes(code[1..5].try_into().unwrap()), 2);
            assert_eq!(code[7], opcode as u8);
            assert_eq!(i32::from_le_bytes(code[8..12].try_into().unwrap()), -12);
            let encoded = borsh::to_vec(&bc.instructions).unwrap();
            let decoded: Vec<Instruction> = borsh::from_slice(&encoded).unwrap();
            assert_eq!(format!("{decoded:?}"), format!("{:?}", bc.instructions));
        }
    }

    #[test]
    fn encode_virtual_field_ops() {
        let bc = make_bytecode(
            vec![
                Instruction::VirtualLoadField(3),
                Instruction::VirtualStoreField(258),
                Instruction::Return,
            ],
            Vec::new(),
        );
        let compact = bc.lower_to_compact();
        assert_eq!(compact.code.len(), 5 + 5 + 1);
        assert_eq!(compact.code[0], OpCode::VirtualLoadField as u8);
        assert_eq!(
            u32::from_le_bytes(compact.code[1..5].try_into().unwrap()),
            3
        );
        assert_eq!(compact.code[5], OpCode::VirtualStoreField as u8);
        assert_eq!(
            u32::from_le_bytes(compact.code[6..10].try_into().unwrap()),
            258,
        );
        assert_eq!(compact.code[10], OpCode::Return as u8);
    }

    #[test]
    fn encode_tuple_field_read() {
        let bc = make_bytecode(
            vec![Instruction::LoadTupleField(258), Instruction::Return],
            Vec::new(),
        );
        let compact = bc.lower_to_compact();
        assert_eq!(compact.code.len(), 6);
        assert_eq!(compact.code[0], OpCode::LoadTupleField as u8);
        assert_eq!(
            u32::from_le_bytes(compact.code[1..5].try_into().unwrap()),
            258
        );
        assert_eq!(compact.code[5], OpCode::Return as u8);
        let encoded = borsh::to_vec(&bc.instructions).unwrap();
        let decoded: Vec<Instruction> = borsh::from_slice(&encoded).unwrap();
        assert_eq!(format!("{decoded:?}"), format!("{:?}", bc.instructions));
    }

    #[test]
    fn encoded_size_matches_emitted_bytes_for_every_opcode() {
        for (instruction, expected) in [
            (Instruction::UnaryOp(UnaryOp::Truthy), OpCode::Truthy),
            (Instruction::VirtualLoadField(1), OpCode::VirtualLoadField),
            (Instruction::VirtualStoreField(1), OpCode::VirtualStoreField),
            (Instruction::LoadField(1), OpCode::LoadField),
            (Instruction::StoreField(1), OpCode::StoreField),
            (Instruction::LoadFieldLocal(1), OpCode::LoadFieldLocal),
            (Instruction::StoreFieldLocal(1), OpCode::StoreFieldLocal),
            (Instruction::AddLocalSmall(1, 2, -3), OpCode::AddLocalSmall),
            (Instruction::LoadVarField(1, 2), OpCode::LoadVarField),
            (
                Instruction::LoadVarFieldLocal(1, 2),
                OpCode::LoadVarFieldLocal,
            ),
            (
                Instruction::JumpIfLocalsCmp {
                    cmp: CmpOp::Lt,
                    a: 1,
                    b: 2,
                    offset: 0,
                },
                OpCode::JumpIfLocalsCmp,
            ),
            (
                Instruction::JumpIfLocalConstCmp {
                    cmp: CmpOp::GtEq,
                    a: 1,
                    constant: 0,
                    offset: 1,
                },
                OpCode::JumpIfLocalConstCmp,
            ),
            (
                Instruction::LoadArrayElementLocal,
                OpCode::LoadArrayElementLocal,
            ),
            (
                Instruction::StoreArrayElementLocal,
                OpCode::StoreArrayElementLocal,
            ),
            (Instruction::ContainerLenLocal, OpCode::ContainerLenLocal),
            (
                Instruction::CallLocal {
                    callee: GlobalIndex::from_raw(3),
                    ntypeargs: 1,
                },
                OpCode::CallLocal,
            ),
            (Instruction::IsNull, OpCode::IsNull),
            (
                Instruction::CallEquals(GlobalIndex::from_raw(3)),
                OpCode::CallEquals,
            ),
            (Instruction::AllocTuple(2), OpCode::AllocTuple),
            (Instruction::LoadTupleField(1), OpCode::LoadTupleField),
            (
                Instruction::LoadVariant {
                    enum_obj: ObjectIndex::from_raw(3),
                    variant: 2,
                },
                OpCode::LoadVariant,
            ),
            (Instruction::IntToFloat, OpCode::IntToFloat),
            (Instruction::UnaryOp(UnaryOp::FloatAbs), OpCode::FloatAbs),
            (Instruction::UnaryOp(UnaryOp::FloatSqrt), OpCode::FloatSqrt),
            (
                Instruction::UnaryOp(UnaryOp::FloatFloor),
                OpCode::FloatFloor,
            ),
            (Instruction::UnaryOp(UnaryOp::FloatCeil), OpCode::FloatCeil),
            (
                Instruction::UnaryOp(UnaryOp::FloatTrunc),
                OpCode::FloatTrunc,
            ),
            (
                Instruction::UnaryOp(UnaryOp::FloatTruncToInt),
                OpCode::FloatTruncToInt,
            ),
            (Instruction::UnaryOp(UnaryOp::IntClz), OpCode::IntClz),
            (Instruction::UnaryOp(UnaryOp::IntCtz), OpCode::IntCtz),
            (Instruction::UnaryOp(UnaryOp::IntPopcnt), OpCode::IntPopcnt),
        ] {
            let bc = make_bytecode(vec![instruction], Vec::new());
            let op = bc.instruction_to_opcode(&instruction);
            assert_eq!(op, expected, "opcode mapping for {instruction:?}");
            assert_eq!(
                bc.lower_to_compact().code.len(),
                op.encoded_size(),
                "encoded_size disagrees with emitted bytes for {instruction:?}",
            );
            assert_eq!(
                OpCode::try_from(op as u8).expect("opcode round-trips"),
                op,
                "opcode byte round-trip for {instruction:?}",
            );
        }
    }

    #[test]
    fn encode_load_null_true_false() {
        let bc = make_bytecode(
            vec![
                Instruction::LoadConst(0),
                Instruction::LoadConst(1),
                Instruction::LoadConst(2),
            ],
            vec![
                ConstValue::Null,
                ConstValue::Bool(true),
                ConstValue::Bool(false),
            ],
        );
        let compact = bc.lower_to_compact();
        assert_eq!(compact.code.len(), 3);
        assert_eq!(compact.code[0], OpCode::LoadNull as u8);
        assert_eq!(compact.code[1], OpCode::LoadTrue as u8);
        assert_eq!(compact.code[2], OpCode::LoadFalse as u8);
    }

    #[test]
    fn encode_large_const_not_specialized() {
        let bc = make_bytecode(
            vec![Instruction::LoadConst(0)],
            vec![ConstValue::Int(1000)],
        );
        let compact = bc.lower_to_compact();
        assert_eq!(compact.code.len(), 5);
        assert_eq!(compact.code[0], OpCode::LoadConst as u8);
        let idx = u32::from_le_bytes([
            compact.code[1],
            compact.code[2],
            compact.code[3],
            compact.code[4],
        ]);
        assert_eq!(idx, 0);
    }

    #[test]
    fn encode_expanded_binop() {
        let bc = make_bytecode(vec![Instruction::BinOp(BinOp::Add)], vec![]);
        let compact = bc.lower_to_compact();
        assert_eq!(compact.code.len(), 1);
        assert_eq!(compact.code[0], OpCode::Add as u8);
    }

    #[test]
    fn encode_virtual_call_operands() {
        let instruction = Instruction::VirtualCall {
            nargs: 3,
            ntypeargs: 1,
            self_arg: 2,
        };
        let bc = make_bytecode(vec![instruction], vec![]);
        let compact = bc.lower_to_compact();
        assert_eq!(compact.code.len(), OpCode::VirtualCall.encoded_size());
        assert_eq!(compact.code[0], OpCode::VirtualCall as u8);
        assert_eq!(u16::from_le_bytes([compact.code[1], compact.code[2]]), 3);
        assert_eq!(u16::from_le_bytes([compact.code[3], compact.code[4]]), 1);
        assert_eq!(u16::from_le_bytes([compact.code[5], compact.code[6]]), 2);
        assert_eq!(
            instruction.to_string(),
            "VIRTUAL_CALL nargs=3 ntypeargs=1 self_arg=2"
        );
    }

    #[test]
    fn encode_init_instance_operand() {
        let bc = make_bytecode(vec![Instruction::InitInstance(7)], vec![]);
        let compact = bc.lower_to_compact();
        assert_eq!(compact.code.len(), 5);
        assert_eq!(compact.code[0], OpCode::InitInstance as u8);
        let plan_idx = u32::from_le_bytes([
            compact.code[1],
            compact.code[2],
            compact.code[3],
            compact.code[4],
        ]);
        assert_eq!(plan_idx, 7);
        assert_eq!(Instruction::InitInstance(7).to_string(), "INIT_INSTANCE 7");
        assert_eq!(OpCode::try_from(compact.code[0]), Ok(OpCode::InitInstance));
    }

    #[test]
    fn encode_jump_forward() {
        let bc = make_bytecode(
            vec![
                Instruction::Jump(2),
                Instruction::Return,
                Instruction::Return,
                Instruction::Return,
            ],
            vec![],
        );
        let compact = bc.lower_to_compact();
        assert_eq!(compact.code[0], OpCode::Jump as u8);
        let encoded_offset = i32::from_le_bytes([
            compact.code[1],
            compact.code[2],
            compact.code[3],
            compact.code[4],
        ]);
        assert_eq!(encoded_offset, 1);
    }

    #[test]
    fn encode_jump_backward() {
        let bc = make_bytecode(
            vec![
                Instruction::Return,
                Instruction::Jump(-1),
            ],
            vec![],
        );
        let compact = bc.lower_to_compact();
        let encoded_offset = i32::from_le_bytes([
            compact.code[2],
            compact.code[3],
            compact.code[4],
            compact.code[5],
        ]);
        assert_eq!(encoded_offset, -6);
    }

    #[test]
    fn line_table_translated() {
        let bc = Bytecode {
            instructions: vec![
                Instruction::LoadConst(0),
                Instruction::Return,
            ],
            constants: vec![ConstValue::Int(1)],
            call_layouts: BTreeMap::new(),
            resolved_constants: Vec::new(),
            jump_tables: Vec::new(),
            field_copy_sets: Vec::new(),
            class_init_plans: Vec::new(),
            switch_tables: Vec::new(),
            line_table: vec![
                LineTableEntry {
                    pc: 0,
                    span: Span::default(),
                    line: 1,
                    sequence_point: true,
                    discriminator: 0,
                },
                LineTableEntry {
                    pc: 1,
                    span: Span::default(),
                    line: 2,
                    sequence_point: true,
                    discriminator: 0,
                },
            ],
            meta: vec![InstructionMeta { operand: None }; 2],
            exception_table: Vec::new(),
            shield_table: Vec::new(),
            inline_frames: Vec::new(),
            inline_table: Vec::new(),
            block_pcs: Vec::new(),
            handler_context_table: Vec::new(),
            compact: None,
        };
        let compact = bc.lower_to_compact();
        assert_eq!(compact.line_table[0].pc, 0);
        assert_eq!(compact.line_table[1].pc, 2);
    }

    #[test]
    fn exception_table_translated() {
        let bc = Bytecode {
            instructions: vec![
                Instruction::LoadConst(0),
                Instruction::Return,
                Instruction::Return,
            ],
            constants: vec![ConstValue::Int(0)],
            call_layouts: BTreeMap::new(),
            resolved_constants: Vec::new(),
            jump_tables: Vec::new(),
            field_copy_sets: Vec::new(),
            class_init_plans: Vec::new(),
            switch_tables: Vec::new(),
            line_table: Vec::new(),
            meta: vec![InstructionMeta { operand: None }; 3],
            exception_table: vec![ExceptionTableEntry {
                start_pc: 0,
                end_pc: 2,
                handler_pc: 2,
                error_slot: 0,
                context_slot: 1,
            }],
            shield_table: Vec::new(),
            inline_frames: Vec::new(),
            inline_table: Vec::new(),
            block_pcs: Vec::new(),
            handler_context_table: vec![HandlerContextEntry {
                start_pc: 2,
                end_pc: 3,
                handler_pc: 2,
                context_slot: 0,
            }],
            compact: None,
        };
        let compact = bc.lower_to_compact();
        let entry = &compact.exception_table[0];
        assert_eq!(entry.start_pc, 0);
        assert_eq!(entry.end_pc, 3);
        assert_eq!(entry.handler_pc, 3);

        let hc = &compact.handler_context_table[0];
        assert_eq!(hc.start_pc, 3);
        assert_eq!(hc.end_pc, 4);
        assert_eq!(hc.handler_pc, 3);
    }
}
