//! Canonical Borsh serialization for `RuntimeMir` parametric MIR types.

use std::io::{self, Read, Write};

use borsh::{BorshDeserialize, BorshSerialize};

use super::{
    AggregateKind, BasicBlock, BinOp, BlockId, BoundFrame, CallHeapOp, CallLayout, DynamicCallKind,
    InlineHeapOp, InlineScopeId, IntrinsicOp, Landing, Local, LocalDecl, MirBody, Operand,
    OperandKind, Place, RuntimeMir, RuntimeTy, Rvalue, SiteToken, Statement, StatementKind,
    SwitchKey, Terminator, TyTemplate, TyTemplateInterface, TypeTest, UnaryOp,
};
use crate::ids::{BcuSpan, FuncId, GlobalId};

fn invalid_variant(ty: &str, tag: u8) -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        format!("invalid {ty} discriminant: {tag}"),
    )
}

/// Decodes a body's blocks, giving each the id of its position.
fn numbered_blocks<R: Read>(reader: &mut R) -> io::Result<Vec<BasicBlock<RuntimeMir>>> {
    let mut blocks = Vec::<BasicBlock<RuntimeMir>>::deserialize_reader(reader)?;
    for (index, block) in blocks.iter_mut().enumerate() {
        block.id = BlockId(index);
    }
    Ok(blocks)
}

// ============================================================================
// LocalDecl<P>
// ============================================================================

impl BorshSerialize for LocalDecl<RuntimeMir> {
    fn serialize<W: Write>(&self, writer: &mut W) -> io::Result<()> {
        // `meta` is `()` in `RuntimeMir` and intentionally omitted from the wire format.
        self.name.serialize(writer)?;
        self.ty.serialize(writer)?;
        self.is_captured.serialize(writer)?;
        self.maybe_omitted.serialize(writer)?;
        self.checked_unknown.serialize(writer)
    }
}

impl BorshDeserialize for LocalDecl<RuntimeMir> {
    fn deserialize_reader<R: Read>(reader: &mut R) -> io::Result<Self> {
        Ok(Self {
            name: Option::<baml_base::Name>::deserialize_reader(reader)?,
            ty: RuntimeTy::deserialize_reader(reader)?,
            is_captured: bool::deserialize_reader(reader)?,
            maybe_omitted: bool::deserialize_reader(reader)?,
            checked_unknown: bool::deserialize_reader(reader)?,
            meta: (),
        })
    }
}

// ============================================================================
// MirBody<P>
// ============================================================================

impl BorshSerialize for MirBody<RuntimeMir> {
    fn serialize<W: Write>(&self, writer: &mut W) -> io::Result<()> {
        self.blocks.serialize(writer)?;
        self.entry.serialize(writer)?;
        self.locals.serialize(writer)?;
        self.captures.serialize(writer)
    }
}

impl BorshDeserialize for MirBody<RuntimeMir> {
    fn deserialize_reader<R: Read>(reader: &mut R) -> io::Result<Self> {
        Ok(Self {
            blocks: numbered_blocks(reader)?,
            entry: BlockId::deserialize_reader(reader)?,
            locals: Vec::<LocalDecl<RuntimeMir>>::deserialize_reader(reader)?,
            captures: Vec::<Option<RuntimeTy>>::deserialize_reader(reader)?,
        })
    }
}

// ============================================================================
// BasicBlock<P>
// ============================================================================

impl BorshSerialize for BasicBlock<RuntimeMir> {
    fn serialize<W: Write>(&self, writer: &mut W) -> io::Result<()> {
        // `id` is skipped on the wire; `MirBody` numbers blocks on deserialize.
        self.statements.serialize(writer)?;
        self.terminator.serialize(writer)?;
        self.terminator_span.serialize(writer)?;
        self.unwind.serialize(writer)?;
        self.handling.serialize(writer)?;
        self.landing.serialize(writer)?;
        self.shielded.serialize(writer)?;
        self.inline.serialize(writer)
    }
}

impl BorshDeserialize for BasicBlock<RuntimeMir> {
    fn deserialize_reader<R: Read>(reader: &mut R) -> io::Result<Self> {
        Ok(Self {
            id: BlockId::default(),
            statements: Vec::<Statement<RuntimeMir>>::deserialize_reader(reader)?,
            terminator: Option::<Terminator<RuntimeMir>>::deserialize_reader(reader)?,
            terminator_span: Option::<BcuSpan>::deserialize_reader(reader)?,
            unwind: Option::<BlockId>::deserialize_reader(reader)?,
            handling: Option::<BlockId>::deserialize_reader(reader)?,
            landing: Option::<Landing>::deserialize_reader(reader)?,
            shielded: bool::deserialize_reader(reader)?,
            inline: Option::<InlineScopeId>::deserialize_reader(reader)?,
        })
    }
}

// ============================================================================
// Statement<P>
// ============================================================================

impl BorshSerialize for Statement<RuntimeMir> {
    fn serialize<W: Write>(&self, writer: &mut W) -> io::Result<()> {
        self.kind.serialize(writer)?;
        self.span.serialize(writer)
    }
}

impl BorshDeserialize for Statement<RuntimeMir> {
    fn deserialize_reader<R: Read>(reader: &mut R) -> io::Result<Self> {
        Ok(Self {
            kind: StatementKind::<RuntimeMir>::deserialize_reader(reader)?,
            span: Option::<BcuSpan>::deserialize_reader(reader)?,
        })
    }
}

// ============================================================================
// StatementKind<P>
// ============================================================================

impl BorshSerialize for StatementKind<RuntimeMir> {
    fn serialize<W: Write>(&self, writer: &mut W) -> io::Result<()> {
        match self {
            Self::Assign { destination, value } => {
                0u8.serialize(writer)?;
                destination.serialize(writer)?;
                value.serialize(writer)
            }
            Self::FreshCell { local, carry_value } => {
                1u8.serialize(writer)?;
                local.serialize(writer)?;
                carry_value.serialize(writer)
            }
            Self::Intrinsic { op, args } => {
                2u8.serialize(writer)?;
                op.serialize(writer)?;
                args.serialize(writer)
            }
            Self::VirtualFieldStore {
                iface,
                receiver,
                field_index,
                field,
                value,
            } => {
                3u8.serialize(writer)?;
                iface.serialize(writer)?;
                receiver.serialize(writer)?;
                field_index.serialize(writer)?;
                field.serialize(writer)?;
                value.serialize(writer)
            }
            Self::StoreGlobal { global, value } => {
                4u8.serialize(writer)?;
                global.serialize(writer)?;
                value.serialize(writer)
            }
            Self::Nop => 5u8.serialize(writer),
            Self::Phase(never) => match *never {},
        }
    }
}

impl BorshDeserialize for StatementKind<RuntimeMir> {
    fn deserialize_reader<R: Read>(reader: &mut R) -> io::Result<Self> {
        let tag = u8::deserialize_reader(reader)?;
        match tag {
            0 => Ok(Self::Assign {
                destination: Place::deserialize_reader(reader)?,
                value: Rvalue::<RuntimeMir>::deserialize_reader(reader)?,
            }),
            1 => Ok(Self::FreshCell {
                local: Local::deserialize_reader(reader)?,
                carry_value: bool::deserialize_reader(reader)?,
            }),
            2 => Ok(Self::Intrinsic {
                op: IntrinsicOp::deserialize_reader(reader)?,
                args: Vec::<Operand>::deserialize_reader(reader)?,
            }),
            3 => Ok(Self::VirtualFieldStore {
                iface: TyTemplateInterface::deserialize_reader(reader)?,
                receiver: Operand::deserialize_reader(reader)?,
                field_index: u32::deserialize_reader(reader)?,
                field: baml_base::Name::deserialize_reader(reader)?,
                value: Operand::deserialize_reader(reader)?,
            }),
            4 => Ok(Self::StoreGlobal {
                global: GlobalId::deserialize_reader(reader)?,
                value: Operand::deserialize_reader(reader)?,
            }),
            5 => Ok(Self::Nop),
            _ => Err(invalid_variant(stringify!(StatementKind), tag)),
        }
    }
}

// ============================================================================
// DynamicCallKind<P>
// ============================================================================

impl BorshSerialize for DynamicCallKind<RuntimeMir> {
    fn serialize<W: Write>(&self, writer: &mut W) -> io::Result<()> {
        match self {
            Self::Named {
                args_map,
                allow_coercion,
                ret_ty,
            } => {
                0u8.serialize(writer)?;
                args_map.serialize(writer)?;
                allow_coercion.serialize(writer)?;
                ret_ty.serialize(writer)
            }
            Self::Positional {
                args_array,
                marks_array,
            } => {
                1u8.serialize(writer)?;
                args_array.serialize(writer)?;
                marks_array.serialize(writer)
            }
        }
    }
}

impl BorshDeserialize for DynamicCallKind<RuntimeMir> {
    fn deserialize_reader<R: Read>(reader: &mut R) -> io::Result<Self> {
        let tag = u8::deserialize_reader(reader)?;
        match tag {
            0 => Ok(Self::Named {
                args_map: Operand::deserialize_reader(reader)?,
                allow_coercion: Operand::deserialize_reader(reader)?,
                ret_ty: Option::<Operand>::deserialize_reader(reader)?,
            }),
            1 => Ok(Self::Positional {
                args_array: Operand::deserialize_reader(reader)?,
                marks_array: Operand::deserialize_reader(reader)?,
            }),
            _ => Err(invalid_variant(stringify!(DynamicCallKind), tag)),
        }
    }
}

// ============================================================================
// Terminator<P>
// ============================================================================

impl BorshSerialize for Terminator<RuntimeMir> {
    fn serialize<W: Write>(&self, writer: &mut W) -> io::Result<()> {
        match self {
            Self::Goto { target } => {
                0u8.serialize(writer)?;
                target.serialize(writer)
            }
            Self::Branch {
                condition,
                then_block,
                else_block,
            } => {
                1u8.serialize(writer)?;
                condition.serialize(writer)?;
                then_block.serialize(writer)?;
                else_block.serialize(writer)
            }
            Self::NarrowBind {
                source,
                test,
                destination,
                then_block,
                else_block,
            } => {
                2u8.serialize(writer)?;
                source.serialize(writer)?;
                test.serialize(writer)?;
                destination.serialize(writer)?;
                then_block.serialize(writer)?;
                else_block.serialize(writer)
            }
            Self::Switch {
                discriminant,
                arms,
                otherwise,
                exhaustive,
                arm_names,
            } => {
                3u8.serialize(writer)?;
                discriminant.serialize(writer)?;
                arms.serialize(writer)?;
                otherwise.serialize(writer)?;
                exhaustive.serialize(writer)?;
                arm_names.serialize(writer)
            }
            Self::Return => 4u8.serialize(writer),
            Self::Call {
                has_trace,
                callee,
                args,
                ntypeargs,
                destination,
                target,
                unwind,
            } => {
                5u8.serialize(writer)?;
                has_trace.serialize(writer)?;
                callee.serialize(writer)?;
                args.serialize(writer)?;
                ntypeargs.serialize(writer)?;
                destination.serialize(writer)?;
                target.serialize(writer)?;
                unwind.serialize(writer)
            }
            Self::CallValue {
                has_trace,
                layout,
                callee,
                args,
                destination,
                target,
                unwind,
            } => {
                6u8.serialize(writer)?;
                has_trace.serialize(writer)?;
                layout.serialize(writer)?;
                callee.serialize(writer)?;
                args.serialize(writer)?;
                destination.serialize(writer)?;
                target.serialize(writer)?;
                unwind.serialize(writer)
            }
            Self::CallDynamic {
                callee,
                kind,
                destination,
                target,
                unwind,
            } => {
                7u8.serialize(writer)?;
                callee.serialize(writer)?;
                kind.serialize(writer)?;
                destination.serialize(writer)?;
                target.serialize(writer)?;
                unwind.serialize(writer)
            }
            Self::VirtualCall {
                has_trace,
                layout,
                iface,
                method,
                args,
                ntypeargs,
                self_arg,
                destination,
                target,
                unwind,
            } => {
                8u8.serialize(writer)?;
                has_trace.serialize(writer)?;
                layout.serialize(writer)?;
                iface.serialize(writer)?;
                method.serialize(writer)?;
                args.serialize(writer)?;
                ntypeargs.serialize(writer)?;
                self_arg.serialize(writer)?;
                destination.serialize(writer)?;
                target.serialize(writer)?;
                unwind.serialize(writer)
            }
            Self::Unreachable => 9u8.serialize(writer),
            Self::Spawn {
                plan,
                future,
                resume,
                is_global,
            } => {
                10u8.serialize(writer)?;
                plan.serialize(writer)?;
                future.serialize(writer)?;
                resume.serialize(writer)?;
                is_global.serialize(writer)
            }
            Self::Await {
                future,
                destination,
                target,
                unwind,
            } => {
                11u8.serialize(writer)?;
                future.serialize(writer)?;
                destination.serialize(writer)?;
                target.serialize(writer)?;
                unwind.serialize(writer)
            }
            Self::Throw { value } => {
                12u8.serialize(writer)?;
                value.serialize(writer)
            }
            Self::Rethrow { value, context } => {
                13u8.serialize(writer)?;
                value.serialize(writer)?;
                context.serialize(writer)
            }
            Self::HeapCall {
                op,
                type_args,
                args,
                destination,
                target,
                unwind,
            } => {
                14u8.serialize(writer)?;
                op.serialize(writer)?;
                type_args.serialize(writer)?;
                args.serialize(writer)?;
                destination.serialize(writer)?;
                target.serialize(writer)?;
                unwind.serialize(writer)
            }
            Self::Phase(never) => match *never {},
        }
    }
}

impl BorshDeserialize for Terminator<RuntimeMir> {
    fn deserialize_reader<R: Read>(reader: &mut R) -> io::Result<Self> {
        let tag = u8::deserialize_reader(reader)?;
        match tag {
            0 => Ok(Self::Goto {
                target: BlockId::deserialize_reader(reader)?,
            }),
            1 => Ok(Self::Branch {
                condition: Operand::deserialize_reader(reader)?,
                then_block: BlockId::deserialize_reader(reader)?,
                else_block: BlockId::deserialize_reader(reader)?,
            }),
            2 => Ok(Self::NarrowBind {
                source: Operand::deserialize_reader(reader)?,
                test: TypeTest::deserialize_reader(reader)?,
                destination: Local::deserialize_reader(reader)?,
                then_block: BlockId::deserialize_reader(reader)?,
                else_block: BlockId::deserialize_reader(reader)?,
            }),
            3 => Ok(Self::Switch {
                discriminant: Operand::deserialize_reader(reader)?,
                arms: Vec::<(SwitchKey, BlockId)>::deserialize_reader(reader)?,
                otherwise: BlockId::deserialize_reader(reader)?,
                exhaustive: bool::deserialize_reader(reader)?,
                arm_names: Vec::<(SwitchKey, String)>::deserialize_reader(reader)?,
            }),
            4 => Ok(Self::Return),
            5 => Ok(Self::Call {
                has_trace: bool::deserialize_reader(reader)?,
                callee: Operand::deserialize_reader(reader)?,
                args: Vec::<Operand>::deserialize_reader(reader)?,
                ntypeargs: usize::deserialize_reader(reader)?,
                destination: Place::deserialize_reader(reader)?,
                target: BlockId::deserialize_reader(reader)?,
                unwind: Option::<BlockId>::deserialize_reader(reader)?,
            }),
            6 => Ok(Self::CallValue {
                has_trace: bool::deserialize_reader(reader)?,
                layout: CallLayout::deserialize_reader(reader)?,
                callee: Operand::deserialize_reader(reader)?,
                args: Vec::<Operand>::deserialize_reader(reader)?,
                destination: Place::deserialize_reader(reader)?,
                target: BlockId::deserialize_reader(reader)?,
                unwind: Option::<BlockId>::deserialize_reader(reader)?,
            }),
            7 => Ok(Self::CallDynamic {
                callee: Operand::deserialize_reader(reader)?,
                kind: DynamicCallKind::<RuntimeMir>::deserialize_reader(reader)?,
                destination: Place::deserialize_reader(reader)?,
                target: BlockId::deserialize_reader(reader)?,
                unwind: Option::<BlockId>::deserialize_reader(reader)?,
            }),
            8 => Ok(Self::VirtualCall {
                has_trace: bool::deserialize_reader(reader)?,
                layout: CallLayout::deserialize_reader(reader)?,
                iface: TyTemplateInterface::deserialize_reader(reader)?,
                method: String::deserialize_reader(reader)?,
                args: Vec::<Operand>::deserialize_reader(reader)?,
                ntypeargs: usize::deserialize_reader(reader)?,
                self_arg: usize::deserialize_reader(reader)?,
                destination: Place::deserialize_reader(reader)?,
                target: BlockId::deserialize_reader(reader)?,
                unwind: Option::<BlockId>::deserialize_reader(reader)?,
            }),
            9 => Ok(Self::Unreachable),
            10 => Ok(Self::Spawn {
                plan: Operand::deserialize_reader(reader)?,
                future: Place::deserialize_reader(reader)?,
                resume: BlockId::deserialize_reader(reader)?,
                is_global: bool::deserialize_reader(reader)?,
            }),
            11 => Ok(Self::Await {
                future: Place::deserialize_reader(reader)?,
                destination: Place::deserialize_reader(reader)?,
                target: BlockId::deserialize_reader(reader)?,
                unwind: Option::<BlockId>::deserialize_reader(reader)?,
            }),
            12 => Ok(Self::Throw {
                value: Operand::deserialize_reader(reader)?,
            }),
            13 => Ok(Self::Rethrow {
                value: Operand::deserialize_reader(reader)?,
                context: Operand::deserialize_reader(reader)?,
            }),
            14 => Ok(Self::HeapCall {
                op: CallHeapOp::deserialize_reader(reader)?,
                type_args: Vec::<Operand>::deserialize_reader(reader)?,
                args: Vec::<Operand>::deserialize_reader(reader)?,
                destination: Place::deserialize_reader(reader)?,
                target: BlockId::deserialize_reader(reader)?,
                unwind: Option::<BlockId>::deserialize_reader(reader)?,
            }),
            _ => Err(invalid_variant(stringify!(Terminator), tag)),
        }
    }
}

// ============================================================================
// Rvalue<P>
// ============================================================================

impl BorshSerialize for Rvalue<RuntimeMir> {
    fn serialize<W: Write>(&self, writer: &mut W) -> io::Result<()> {
        match self {
            Self::TraceHookSettings { with_settings } => {
                0u8.serialize(writer)?;
                with_settings.serialize(writer)
            }
            Self::Use(op) => {
                1u8.serialize(writer)?;
                op.serialize(writer)
            }
            Self::Narrow(op) => {
                2u8.serialize(writer)?;
                op.serialize(writer)
            }
            Self::Widen(op) => {
                3u8.serialize(writer)?;
                op.serialize(writer)
            }
            Self::IsOmitted(place) => {
                4u8.serialize(writer)?;
                place.serialize(writer)
            }
            Self::Take(place) => {
                5u8.serialize(writer)?;
                place.serialize(writer)
            }
            Self::BinaryOp {
                op,
                kind,
                left,
                right,
            } => {
                6u8.serialize(writer)?;
                op.serialize(writer)?;
                kind.serialize(writer)?;
                left.serialize(writer)?;
                right.serialize(writer)
            }
            Self::UnaryOp { op, operand } => {
                7u8.serialize(writer)?;
                op.serialize(writer)?;
                operand.serialize(writer)
            }
            Self::Convert { from, to, operand } => {
                8u8.serialize(writer)?;
                from.serialize(writer)?;
                to.serialize(writer)?;
                operand.serialize(writer)
            }
            Self::ConcatStrings(ops) => {
                9u8.serialize(writer)?;
                ops.serialize(writer)
            }
            Self::Array(ty, ops) => {
                10u8.serialize(writer)?;
                ty.serialize(writer)?;
                ops.serialize(writer)
            }
            Self::Uint8Array(bytes) => {
                11u8.serialize(writer)?;
                bytes.serialize(writer)
            }
            Self::Map(k, v, entries) => {
                12u8.serialize(writer)?;
                k.serialize(writer)?;
                v.serialize(writer)?;
                entries.serialize(writer)
            }
            Self::Aggregate { kind, fields } => {
                13u8.serialize(writer)?;
                kind.serialize(writer)?;
                fields.serialize(writer)
            }
            Self::Discriminant(place) => {
                14u8.serialize(writer)?;
                place.serialize(writer)
            }
            Self::TypeTag(place) => {
                15u8.serialize(writer)?;
                place.serialize(writer)
            }
            Self::Len(place) => {
                16u8.serialize(writer)?;
                place.serialize(writer)
            }
            Self::IsType { operand, test } => {
                17u8.serialize(writer)?;
                operand.serialize(writer)?;
                test.serialize(writer)
            }
            Self::IsTypeTag { operand, tag } => {
                18u8.serialize(writer)?;
                operand.serialize(writer)?;
                tag.serialize(writer)
            }
            Self::SatisfiesBound { ty, bound } => {
                19u8.serialize(writer)?;
                ty.serialize(writer)?;
                bound.serialize(writer)
            }
            Self::MakeClosure {
                lambda_idx,
                captures,
                type_arg_templates,
            } => {
                20u8.serialize(writer)?;
                lambda_idx.serialize(writer)?;
                captures.serialize(writer)?;
                type_arg_templates.serialize(writer)
            }
            Self::MakeBoundMethod {
                func,
                receiver,
                frame,
            } => {
                21u8.serialize(writer)?;
                func.serialize(writer)?;
                receiver.serialize(writer)?;
                frame.serialize(writer)
            }
            Self::MakeVirtualBoundMethod {
                iface,
                method,
                receiver,
                type_args,
            } => {
                22u8.serialize(writer)?;
                iface.serialize(writer)?;
                method.serialize(writer)?;
                receiver.serialize(writer)?;
                type_args.serialize(writer)
            }
            Self::MakeVirtualFunction {
                self_ty,
                iface,
                method,
                type_args,
            } => {
                23u8.serialize(writer)?;
                self_ty.serialize(writer)?;
                iface.serialize(writer)?;
                method.serialize(writer)?;
                type_args.serialize(writer)
            }
            Self::VirtualFieldAccess {
                iface,
                receiver,
                field_index,
                field,
            } => {
                24u8.serialize(writer)?;
                iface.serialize(writer)?;
                receiver.serialize(writer)?;
                field_index.serialize(writer)?;
                field.serialize(writer)
            }
            Self::MakeGenericFunction {
                func,
                type_arg_templates,
            } => {
                25u8.serialize(writer)?;
                func.serialize(writer)?;
                type_arg_templates.serialize(writer)
            }
            Self::MakeGenericFunctionFromValue {
                value,
                type_arg_templates,
            } => {
                26u8.serialize(writer)?;
                value.serialize(writer)?;
                type_arg_templates.serialize(writer)
            }
            Self::LoadType {
                template,
                scoped_ty,
            } => {
                27u8.serialize(writer)?;
                template.serialize(writer)?;
                scoped_ty.serialize(writer)
            }
            Self::Site(token) => {
                28u8.serialize(writer)?;
                token.serialize(writer)
            }
            Self::PackageConst(slot) => {
                29u8.serialize(writer)?;
                slot.serialize(writer)
            }
            Self::Heap { op, args } => {
                30u8.serialize(writer)?;
                op.serialize(writer)?;
                args.serialize(writer)
            }
        }
    }
}

impl BorshDeserialize for Rvalue<RuntimeMir> {
    fn deserialize_reader<R: Read>(reader: &mut R) -> io::Result<Self> {
        let tag = u8::deserialize_reader(reader)?;
        match tag {
            0 => Ok(Self::TraceHookSettings {
                with_settings: bool::deserialize_reader(reader)?,
            }),
            1 => Ok(Self::Use(Operand::deserialize_reader(reader)?)),
            2 => Ok(Self::Narrow(Operand::deserialize_reader(reader)?)),
            3 => Ok(Self::Widen(Operand::deserialize_reader(reader)?)),
            4 => Ok(Self::IsOmitted(Place::deserialize_reader(reader)?)),
            5 => Ok(Self::Take(Place::deserialize_reader(reader)?)),
            6 => Ok(Self::BinaryOp {
                op: BinOp::deserialize_reader(reader)?,
                kind: OperandKind::deserialize_reader(reader)?,
                left: Operand::deserialize_reader(reader)?,
                right: Operand::deserialize_reader(reader)?,
            }),
            7 => Ok(Self::UnaryOp {
                op: UnaryOp::deserialize_reader(reader)?,
                operand: Operand::deserialize_reader(reader)?,
            }),
            8 => Ok(Self::Convert {
                from: OperandKind::deserialize_reader(reader)?,
                to: OperandKind::deserialize_reader(reader)?,
                operand: Operand::deserialize_reader(reader)?,
            }),
            9 => Ok(Self::ConcatStrings(Vec::<Operand>::deserialize_reader(
                reader,
            )?)),
            10 => Ok(Self::Array(
                TyTemplate::deserialize_reader(reader)?,
                Vec::<Operand>::deserialize_reader(reader)?,
            )),
            11 => Ok(Self::Uint8Array(Vec::<u8>::deserialize_reader(reader)?)),
            12 => Ok(Self::Map(
                TyTemplate::deserialize_reader(reader)?,
                TyTemplate::deserialize_reader(reader)?,
                Vec::<(Operand, Operand)>::deserialize_reader(reader)?,
            )),
            13 => Ok(Self::Aggregate {
                kind: AggregateKind::deserialize_reader(reader)?,
                fields: Vec::<Operand>::deserialize_reader(reader)?,
            }),
            14 => Ok(Self::Discriminant(Place::deserialize_reader(reader)?)),
            15 => Ok(Self::TypeTag(Place::deserialize_reader(reader)?)),
            16 => Ok(Self::Len(Place::deserialize_reader(reader)?)),
            17 => Ok(Self::IsType {
                operand: Operand::deserialize_reader(reader)?,
                test: TypeTest::deserialize_reader(reader)?,
            }),
            18 => Ok(Self::IsTypeTag {
                operand: Operand::deserialize_reader(reader)?,
                tag: i64::deserialize_reader(reader)?,
            }),
            19 => Ok(Self::SatisfiesBound {
                ty: Operand::deserialize_reader(reader)?,
                bound: TyTemplateInterface::deserialize_reader(reader)?,
            }),
            20 => Ok(Self::MakeClosure {
                lambda_idx: usize::deserialize_reader(reader)?,
                captures: Vec::<Operand>::deserialize_reader(reader)?,
                type_arg_templates: Vec::<TyTemplate>::deserialize_reader(reader)?,
            }),
            21 => Ok(Self::MakeBoundMethod {
                func: FuncId::deserialize_reader(reader)?,
                receiver: Operand::deserialize_reader(reader)?,
                frame: BoundFrame::deserialize_reader(reader)?,
            }),
            22 => Ok(Self::MakeVirtualBoundMethod {
                iface: TyTemplateInterface::deserialize_reader(reader)?,
                method: String::deserialize_reader(reader)?,
                receiver: Operand::deserialize_reader(reader)?,
                type_args: Vec::<TyTemplate>::deserialize_reader(reader)?,
            }),
            23 => Ok(Self::MakeVirtualFunction {
                self_ty: TyTemplate::deserialize_reader(reader)?,
                iface: TyTemplateInterface::deserialize_reader(reader)?,
                method: String::deserialize_reader(reader)?,
                type_args: Vec::<Operand>::deserialize_reader(reader)?,
            }),
            24 => Ok(Self::VirtualFieldAccess {
                iface: TyTemplateInterface::deserialize_reader(reader)?,
                receiver: Operand::deserialize_reader(reader)?,
                field_index: u32::deserialize_reader(reader)?,
                field: baml_base::Name::deserialize_reader(reader)?,
            }),
            25 => Ok(Self::MakeGenericFunction {
                func: FuncId::deserialize_reader(reader)?,
                type_arg_templates: Vec::<TyTemplate>::deserialize_reader(reader)?,
            }),
            26 => Ok(Self::MakeGenericFunctionFromValue {
                value: Operand::deserialize_reader(reader)?,
                type_arg_templates: Vec::<TyTemplate>::deserialize_reader(reader)?,
            }),
            27 => Ok(Self::LoadType {
                template: TyTemplate::deserialize_reader(reader)?,
                scoped_ty: Option::<Box<RuntimeTy>>::deserialize_reader(reader)?,
            }),
            28 => Ok(Self::Site(SiteToken::deserialize_reader(reader)?)),
            29 => Ok(Self::PackageConst(
                baml_type::wire::DepSlot::deserialize_reader(reader)?,
            )),
            30 => Ok(Self::Heap {
                op: InlineHeapOp::deserialize_reader(reader)?,
                args: Vec::<Operand>::deserialize_reader(reader)?,
            }),
            _ => Err(invalid_variant(stringify!(Rvalue), tag)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fmt;

    use super::*;
    use crate::mir::{AccessMode, Declared, LocalKind, MirPhase, cfg};

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    struct TestPreMir;

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct TestOperand {
        place: Place,
        mode: AccessMode,
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum TestPhaseStmt {
        Bind(Local, LocalKind),
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum TestPhaseTerm {
        Jump(BlockId),
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct TestLocalMeta {
        kind: LocalKind,
        decl_seq: u32,
    }

    impl MirPhase for TestPreMir {
        type Operand = TestOperand;
        type PhaseStmt = TestPhaseStmt;
        type PhaseTerm = TestPhaseTerm;
        type LocalMeta = TestLocalMeta;
        type Loc = Option<u32>;

        fn phase_term_successors(term: &Self::PhaseTerm) -> Vec<BlockId> {
            match term {
                TestPhaseTerm::Jump(target) => vec![*target],
            }
        }
    }

    fn assert_eq_clone_debug<T: Eq + PartialEq + Clone + fmt::Debug>() {}
    fn assert_partial_eq_clone_debug<T: PartialEq + Clone + fmt::Debug>() {}

    #[test]
    fn pre_mir_body_implements_traits_and_cfg_uses_phase_term_successors() {
        assert_eq_clone_debug::<LocalDecl<TestPreMir>>();
        assert_partial_eq_clone_debug::<MirBody<TestPreMir>>();
        assert_partial_eq_clone_debug::<BasicBlock<TestPreMir>>();
        assert_partial_eq_clone_debug::<Statement<TestPreMir>>();
        assert_partial_eq_clone_debug::<StatementKind<TestPreMir>>();
        assert_partial_eq_clone_debug::<DynamicCallKind<TestPreMir>>();
        assert_partial_eq_clone_debug::<Terminator<TestPreMir>>();
        assert_partial_eq_clone_debug::<Rvalue<TestPreMir>>();

        let mut bb0 = BasicBlock::<TestPreMir>::new(BlockId(0));
        bb0.statements.push(Statement {
            kind: StatementKind::Phase(TestPhaseStmt::Bind(Local(1), LocalKind::Exclusive)),
            span: Some(10),
        });
        bb0.statements.push(Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(1)),
                value: Rvalue::Use(TestOperand {
                    place: Place::Local(Local(0)),
                    mode: AccessMode::Borrow,
                }),
            },
            span: Some(11),
        });
        bb0.terminator = Some(Terminator::Goto { target: BlockId(1) });

        let mut bb1 = BasicBlock::<TestPreMir>::new(BlockId(1));
        bb1.terminator = Some(Terminator::Phase(TestPhaseTerm::Jump(BlockId(1))));

        let body = MirBody::<TestPreMir> {
            blocks: vec![bb0, bb1],
            entry: BlockId(0),
            locals: vec![
                LocalDecl {
                    name: Some(baml_base::Name::new_static("_ret")),
                    ty: RuntimeTy::Unknown,
                    is_captured: false,
                    maybe_omitted: false,
                    checked_unknown: false,
                    meta: TestLocalMeta {
                        kind: LocalKind::Own,
                        decl_seq: 0,
                    },
                },
                LocalDecl {
                    name: Some(baml_base::Name::new_static("x")),
                    ty: RuntimeTy::Unknown,
                    is_captured: false,
                    maybe_omitted: false,
                    checked_unknown: false,
                    meta: TestLocalMeta {
                        kind: LocalKind::Exclusive,
                        decl_seq: 1,
                    },
                },
            ],
            captures: vec![],
        };

        assert_eq!(body.clone(), body);
        assert_eq!(body.local(Local(1)).meta.kind, LocalKind::Exclusive);
        assert_eq!(body.local(Local(1)).meta.decl_seq, 1);
        let declared: Declared<'_, TestPreMir> = body.declared();
        let declared_copy = declared;
        assert_eq!(declared_copy.locals.len(), 2);
        assert_eq!(Declared::<TestPreMir>::NONE.locals.len(), 0);
        assert_eq!(cfg::successors(&body), vec![vec![1], vec![1]]);
        assert_eq!(cfg::loop_headers(&body), vec![false, true]);
        assert!(cfg::LoopCfg::of(&body).is_some());
        assert_eq!(cfg::check(&body), Ok(()));
    }

    #[test]
    fn runtime_mir_borsh_round_trip_numbers_blocks() {
        let mut bb0 = BasicBlock::new(BlockId(0));
        bb0.statements.push(Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Use(Operand::Constant(crate::mir::Constant::Int(42))),
            },
            span: None,
        });
        bb0.terminator = Some(Terminator::Goto { target: BlockId(1) });

        let mut bb1 = BasicBlock::new(BlockId(1));
        bb1.statements.push(Statement {
            kind: StatementKind::Nop,
            span: None,
        });
        bb1.terminator = Some(Terminator::Return);

        let local0 = LocalDecl {
            name: None,
            ty: RuntimeTy::Int,
            is_captured: false,
            maybe_omitted: false,
            checked_unknown: false,
            meta: (),
        };
        let expected_local_bytes = borsh::to_vec(&(
            Option::<baml_base::Name>::None,
            RuntimeTy::Int,
            false,
            false,
            false,
        ))
        .expect("serialize legacy local tuple");
        assert_eq!(
            borsh::to_vec(&local0).expect("serialize runtime LocalDecl"),
            expected_local_bytes,
            "LocalDecl<RuntimeMir> must serialize with zero extra bytes for meta: ()"
        );

        let body = MirBody::<RuntimeMir> {
            blocks: vec![bb0, bb1],
            entry: BlockId(0),
            locals: vec![local0],
            captures: vec![],
        };

        let bytes = borsh::to_vec(&body).expect("serialize runtime MIR body");
        let decoded: MirBody<RuntimeMir> =
            borsh::from_slice(&bytes).expect("deserialize runtime MIR body");
        assert_eq!(decoded, body);
        assert_eq!(decoded.blocks[0].id, BlockId(0));
        assert_eq!(decoded.blocks[1].id, BlockId(1));
    }
}
