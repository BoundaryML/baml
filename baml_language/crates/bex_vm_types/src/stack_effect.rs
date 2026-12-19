use std::fmt;

use crate::{
    GlobalIndex,
    bytecode::{Bytecode, CompactCode, Instruction},
};

pub const MAX_OPERAND_DEPTH: usize = 1 << 20;

pub const UNVERIFIED_MAX_STACK: usize = usize::MAX / 4;

pub const NO_DEPTH: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StackEffect {
    pub pops: usize,
    pub pushes: usize,
    pub reads: usize,
}

impl StackEffect {
    const fn new(pops: usize, pushes: usize) -> Self {
        Self {
            pops,
            pushes,
            reads: pops,
        }
    }

    const fn reading(self, reads: usize) -> Self {
        Self { reads, ..self }
    }
}

pub struct StackContext<'a> {
    pub entry_depth: usize,
    pub global_arity: &'a dyn Fn(GlobalIndex) -> Option<usize>,
    pub indirect_args: Option<usize>,
}

impl<'a> StackContext<'a> {
    pub fn new(global_arity: &'a dyn Fn(GlobalIndex) -> Option<usize>) -> Self {
        Self {
            entry_depth: 0,
            global_arity,
            indirect_args: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StackError {
    UnknownArity { index: usize },
    BadOperand { index: usize },
    BadTarget { index: usize, target: isize },
    FallsOffEnd { index: usize },
    Underflow {
        index: usize,
        depth: usize,
        needs: usize,
    },
    Mismatch {
        index: usize,
        depth: usize,
        other: usize,
    },
    TooDeep { index: usize, depth: usize },
}

impl fmt::Display for StackError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::UnknownArity { index } => {
                write!(
                    f,
                    "instruction {index}: a call whose argument count is unknown"
                )
            }
            Self::BadOperand { index } => {
                write!(f, "instruction {index}: an operand names no table entry")
            }
            Self::BadTarget { index, target } => {
                write!(
                    f,
                    "instruction {index}: control target {target} is outside the function"
                )
            }
            Self::FallsOffEnd { index } => {
                write!(
                    f,
                    "instruction {index}: control runs past the last instruction"
                )
            }
            Self::Underflow {
                index,
                depth,
                needs,
            } => write!(
                f,
                "instruction {index}: needs {needs} operand(s) on a stack of {depth}"
            ),
            Self::Mismatch {
                index,
                depth,
                other,
            } => write!(
                f,
                "instruction {index}: reached with operand depths {depth} and {other}"
            ),
            Self::TooDeep { index, depth } => write!(
                f,
                "instruction {index}: operand depth {depth} exceeds {MAX_OPERAND_DEPTH}"
            ),
        }
    }
}

impl std::error::Error for StackError {}

#[derive(Clone, Copy)]
enum Flow {
    Next,
    Jump(isize),
    Branch(isize),
    Table(usize),
    Stop,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StackLayout {
    pub max: usize,
    pub depths: Vec<Option<u32>>,
}

struct Walk {
    depths: Vec<Option<u32>>,
    pending: Vec<usize>,
    max: usize,
}

impl Walk {
    fn reach(&mut self, from: usize, target: isize, depth: usize) -> Result<(), StackError> {
        let index = usize::try_from(target)
            .ok()
            .filter(|&index| index < self.depths.len())
            .ok_or(StackError::BadTarget {
                index: from,
                target,
            })?;
        if depth > MAX_OPERAND_DEPTH {
            return Err(StackError::TooDeep { index, depth });
        }
        #[allow(clippy::cast_possible_truncation)]
        let encoded = depth as u32;
        match self.depths[index] {
            None => {
                self.depths[index] = Some(encoded);
                self.max = self.max.max(depth);
                self.pending.push(index);
                Ok(())
            }
            Some(seen) if seen == encoded => Ok(()),
            Some(seen) => Err(StackError::Mismatch {
                index,
                depth: seen as usize,
                other: depth,
            }),
        }
    }
}

impl Bytecode {
    #[allow(clippy::too_many_lines)]
    pub fn stack_effect(
        &self,
        index: usize,
        ctx: &StackContext<'_>,
    ) -> Result<StackEffect, StackError> {
        use Instruction as I;
        let layout = || self.call_layouts.get(&index).map(|layout| layout.0.len());
        let reading = |effect: StackEffect, reads| Ok(effect.reading(reads));
        let callee_args = |callee: GlobalIndex| {
            layout()
                .or_else(|| (ctx.global_arity)(callee))
                .ok_or(StackError::UnknownArity { index })
        };
        let effect = |pops, pushes| Ok(StackEffect::new(pops, pushes));
        match self.instructions[index] {
            I::LoadConst(_)
            | I::LoadVar(_)
            | I::LoadGlobal(_)
            | I::LoadCurrentPackage(_)
            | I::LoadType(_)
            | I::LoadDeref(_)
            | I::LoadCapture(_)
            | I::CaptureRef(_)
            | I::LoadVarField(..)
            | I::LoadVarFieldLocal(..)
            | I::LoadVariant { .. }
            | I::BeginTraceHook(_) => effect(0, 1),
            I::Copy(n) => reading(StackEffect::new(0, 1), n.saturating_add(1)),
            I::LoadVar2(..) => effect(0, 2),
            I::StoreVarLoadVar(_) | I::JumpIfFalse(_) => reading(StackEffect::new(0, 0), 1),
            I::AddLocalSmall(..)
            | I::TraceHookHidden
            | I::TraceHookTiming
            | I::TraceHookSpan
            | I::TraceHookRich
            | I::TraceHookEmptySpan
            | I::Jump(_)
            | I::JumpIfLocalsCmp { .. }
            | I::JumpIfLocalConstCmp { .. }
            | I::Unreachable => effect(0, 0),
            I::InitSpread(_) => reading(StackEffect::new(1, 0), 2),
            I::StoreVar(_)
            | I::StoreGlobal(_)
            | I::StoreDeref(_)
            | I::StoreCapture(_)
            | I::BindType(_)
            | I::SetCallTrace
            | I::EndTraceHook
            | I::PopJumpIfFalse(_)
            | I::PopJumpIfTrue(_)
            | I::JumpTable(_)
            | I::Return
            | I::Throw => effect(1, 0),
            I::StoreVar2(..) | I::StoreField(_) | I::StoreFieldLocal(_) | I::Rethrow => {
                effect(2, 0)
            }
            I::VirtualStoreField(_)
            | I::StoreArrayElement
            | I::StoreArrayElementLocal
            | I::StoreMapElement => effect(3, 0),
            I::Pop(n) => effect(n, 0),
            I::LoadField(_)
            | I::LoadFieldLocal(_)
            | I::LoadTupleField(_)
            | I::UnaryOp(_)
            | I::TypeTag
            | I::Discriminant
            | I::IsType(_)
            | I::NarrowBind { .. }
            | I::DenseTag(_)
            | I::ContainerLen
            | I::ContainerLenLocal
            | I::IsNull
            | I::IntToFloat
            | I::MakeCell
            | I::MakeBoundMethod(_)
            | I::AllocVariant(_)
            | I::Await
            | I::Spawn => effect(1, 1),
            I::BinOp(_)
            | I::CmpOp(_)
            | I::AddInt
            | I::SubInt
            | I::MulInt
            | I::DivInt
            | I::ModInt
            | I::AddFloat
            | I::SubFloat
            | I::MulFloat
            | I::DivFloat
            | I::AddBigint
            | I::SubBigint
            | I::MulBigint
            | I::DivBigint
            | I::ModBigint
            | I::BitAndBigint
            | I::BitOrBigint
            | I::BitXorBigint
            | I::ShlBigint
            | I::ShrBigint
            | I::CmpIntOp(_)
            | I::CmpFloatOp(_)
            | I::CmpBigintOp(_)
            | I::LoadArrayElement
            | I::LoadArrayElementLocal
            | I::LoadMapElement
            | I::VirtualLoadField(_)
            | I::InitField(_)
            | I::SatisfiesBound
            | I::CallEquals(_)
            | I::SendEvent => effect(2, 1),
            I::AllocArray(n) | I::AllocTuple(n) => effect(n.saturating_add(1), 1),
            I::AllocMap(n) => effect(n.saturating_mul(2).saturating_add(2), 1),
            I::ConcatStrings(n) => effect(n, 1),
            I::AllocInstance { ntypeargs, .. } | I::MakeGenericFunction { ntypeargs, .. } => {
                effect(usize::from(ntypeargs), 1)
            }
            I::InitInstance(plan) => {
                let plan = self
                    .class_init_plans
                    .get(plan)
                    .ok_or(StackError::BadOperand { index })?;
                effect(plan.fields.len().saturating_add(usize::from(plan.ntypeargs)), 1)
            }
            I::MakeClosure {
                capture_count,
                ntypeargs,
                ..
            } => effect(capture_count.saturating_add(ntypeargs), 1),
            I::MakeGenericFunctionFromValue { ntypeargs }
            | I::MakeGenericBoundMethod { ntypeargs, .. } => effect(usize::from(ntypeargs) + 1, 1),
            I::MakeVirtualBoundMethod { ntypeargs } | I::MakeVirtualFunction { ntypeargs } => {
                effect(usize::from(ntypeargs) + 3, 1)
            }
            I::Call { callee, ntypeargs }
            | I::CallLocal { callee, ntypeargs }
            | I::CallHooked { callee, ntypeargs } => {
                effect(usize::from(ntypeargs).saturating_add(callee_args(callee)?), 1)
            }
            I::SysOp(callee) => effect(
                (ctx.global_arity)(callee).ok_or(StackError::UnknownArity { index })?,
                1,
            ),
            I::CallIndirect => {
                let args = layout()
                    .or(ctx.indirect_args)
                    .ok_or(StackError::UnknownArity { index })?;
                effect(args.saturating_add(1), 1)
            }
            I::VirtualCall {
                nargs, ntypeargs, ..
            } => effect(usize::from(nargs) + usize::from(ntypeargs) + 2, 1),
        }
    }

    fn flow(&self, index: usize) -> Flow {
        use Instruction as I;
        match self.instructions[index] {
            I::Jump(offset) => Flow::Jump(offset),
            I::PopJumpIfFalse(offset)
            | I::PopJumpIfTrue(offset)
            | I::JumpIfFalse(offset)
            | I::JumpIfLocalsCmp { offset, .. }
            | I::JumpIfLocalConstCmp { offset, .. } => Flow::Branch(offset),
            I::JumpTable(table) => Flow::Table(table),
            I::Return | I::Throw | I::Rethrow | I::Unreachable => Flow::Stop,
            _ => Flow::Next,
        }
    }

    pub fn verify_stack(&self, ctx: &StackContext<'_>) -> Result<StackLayout, StackError> {
        let count = self.instructions.len();
        let mut walk = Walk {
            depths: vec![None; count],
            pending: Vec::new(),
            max: 0,
        };
        let at = |index: usize| isize::try_from(index).unwrap_or(isize::MAX);

        if count > 0 {
            walk.reach(0, 0, ctx.entry_depth)?;
        }
        for entry in &self.exception_table {
            walk.reach(entry.start_pc, at(entry.handler_pc), 0)?;
        }
        if let Some(finish) = self
            .instructions
            .iter()
            .position(|instruction| matches!(instruction, Instruction::EndTraceHook))
        {
            walk.reach(finish, at(finish), 1)?;
        }

        while let Some(index) = walk.pending.pop() {
            let depth = walk.depths[index].expect("queued instructions have a depth") as usize;
            let after = || -> Result<usize, StackError> {
                let StackEffect {
                    pops,
                    pushes,
                    reads,
                } = self.stack_effect(index, ctx)?;
                let needs = reads.max(pops);
                if depth < needs {
                    return Err(StackError::Underflow {
                        index,
                        depth,
                        needs,
                    });
                }
                Ok(depth - pops + pushes)
            };
            let next = || {
                if index + 1 == count {
                    Err(StackError::FallsOffEnd { index })
                } else {
                    Ok(at(index) + 1)
                }
            };
            let target = |offset: isize| at(index).saturating_add(offset);
            match self.flow(index) {
                Flow::Next => walk.reach(index, next()?, after()?)?,
                Flow::Jump(offset) => walk.reach(index, target(offset), after()?)?,
                Flow::Branch(offset) => {
                    let after = after()?;
                    walk.reach(index, next()?, after)?;
                    walk.reach(index, target(offset), after)?;
                }
                Flow::Table(table) => {
                    let after = after()?;
                    let table = self
                        .jump_tables
                        .get(table)
                        .ok_or(StackError::BadOperand { index })?;
                    for &offset in table.offsets.iter().flatten().chain([&table.default]) {
                        walk.reach(index, target(offset), after)?;
                    }
                }
                Flow::Stop => {
                    after()?;
                }
            }
        }
        Ok(StackLayout {
            max: walk.max,
            depths: walk.depths,
        })
    }

    pub fn lower_verified(
        &self,
        ctx: &StackContext<'_>,
        locals: usize,
    ) -> Result<CompactCode, StackError> {
        let layout = self.verify_stack(ctx)?;
        let (mut compact, offsets) = self.lower_with_layout();
        compact.max_stack = layout.max;
        compact.frame_slots = locals.saturating_add(layout.max);
        #[cfg(debug_assertions)]
        {
            let mut depths = vec![NO_DEPTH; compact.code.len()];
            for (index, depth) in layout.depths.iter().enumerate() {
                if let Some(depth) = depth {
                    depths[offsets[index]] = *depth;
                }
            }
            compact.operand_depths = depths;
        }
        #[cfg(not(debug_assertions))]
        let _ = offsets;
        Ok(compact)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::{
        bytecode::{ClassInitPlan, CmpOp, ExceptionTableEntry, InstructionMeta, JumpTableData},
        types::ConstValue,
    };

    fn bytecode(instructions: Vec<Instruction>) -> Bytecode {
        let meta = vec![InstructionMeta { operand: None }; instructions.len()];
        Bytecode {
            instructions,
            constants: vec![ConstValue::Null, ConstValue::Int(1)],
            call_layouts: BTreeMap::new(),
            meta,
            ..Bytecode::default()
        }
    }

    fn no_arity(_: GlobalIndex) -> Option<usize> {
        None
    }

    fn verify(bc: &Bytecode) -> Result<StackLayout, StackError> {
        bc.verify_stack(&StackContext::new(&no_arity))
    }

    #[test]
    fn straight_line_code_is_as_deep_as_its_deepest_expression() {
        let bc = bytecode(vec![
            Instruction::LoadVar(1),
            Instruction::LoadVar(2),
            Instruction::LoadVar(3),
            Instruction::MulInt,
            Instruction::AddInt,
            Instruction::StoreVar(4),
            Instruction::LoadVar2(1, 2),
            Instruction::Pop(2),
            Instruction::LoadConst(0),
            Instruction::Return,
        ]);
        let layout = verify(&bc).unwrap();
        assert_eq!(layout.max, 3);
        assert_eq!(
            layout.depths,
            [0, 1, 2, 3, 2, 1, 0, 2, 0, 1].map(Some).to_vec()
        );
        let compact = bc.lower_verified(&StackContext::new(&no_arity), 0).unwrap();
        assert_eq!(compact.max_stack, 3);
        assert_eq!(bc.lower_to_compact().max_stack, UNVERIFIED_MAX_STACK);
    }

    #[test]
    fn loops_and_branches_settle_on_one_depth() {
        let bc = bytecode(vec![
            Instruction::JumpIfLocalsCmp {
                cmp: CmpOp::GtEq,
                a: 1,
                b: 2,
                offset: 11,
            },
             Instruction::LoadVar(3),
             Instruction::PopJumpIfTrue(3),
             Instruction::LoadVar(4),
             Instruction::PopJumpIfFalse(5),
             Instruction::LoadVar(5),
             Instruction::LoadConst(1),
             Instruction::AddInt,
             Instruction::StoreVar(5),
             Instruction::AddLocalSmall(1, 1, 1),
             Instruction::Jump(-10),
             Instruction::LoadVar(5),
             Instruction::Return,
        ]);
        let layout = verify(&bc).unwrap();
        assert_eq!(layout.max, 2);
        assert_eq!(layout.depths[4], Some(1));
        assert_eq!(layout.depths[3], Some(0));
        assert_eq!(layout.depths[5], Some(0));
    }

    #[test]
    fn a_loop_that_grows_the_stack_is_rejected() {
        let bc = bytecode(vec![Instruction::LoadConst(1), Instruction::Jump(-1)]);
        assert_eq!(
            verify(&bc),
            Err(StackError::Mismatch {
                index: 0,
                depth: 0,
                other: 1
            })
        );
    }

    #[test]
    fn underflow_overflow_bad_targets_and_falling_off_are_rejected() {
        assert_eq!(
            verify(&bytecode(vec![Instruction::AddInt, Instruction::Return])),
            Err(StackError::Underflow {
                index: 0,
                depth: 0,
                needs: 2
            })
        );
        assert_eq!(
            verify(&bytecode(vec![Instruction::Jump(7)])),
            Err(StackError::BadTarget {
                index: 0,
                target: 7
            })
        );
        assert_eq!(
            verify(&bytecode(vec![Instruction::LoadConst(0)])),
            Err(StackError::FallsOffEnd { index: 0 })
        );
        let mut deep = vec![Instruction::LoadConst(1); MAX_OPERAND_DEPTH + 1];
        deep.push(Instruction::Return);
        assert_eq!(
            verify(&bytecode(deep)),
            Err(StackError::TooDeep {
                index: MAX_OPERAND_DEPTH + 1,
                depth: MAX_OPERAND_DEPTH + 1
            })
        );
    }

    #[test]
    fn instructions_that_read_without_popping_need_their_operands() {
        for (instructions, index, depth, needs) in [
            (
                vec![
                    Instruction::LoadVar(1),
                    Instruction::Copy(1),
                    Instruction::Return,
                ],
                1,
                1,
                2,
            ),
            (
                vec![
                    Instruction::JumpIfFalse(1),
                    Instruction::LoadConst(0),
                    Instruction::Return,
                ],
                0,
                0,
                1,
            ),
            (
                vec![
                    Instruction::LoadVar(1),
                    Instruction::InitSpread(0),
                    Instruction::Return,
                ],
                1,
                1,
                2,
            ),
        ] {
            assert_eq!(
                verify(&bytecode(instructions)),
                Err(StackError::Underflow {
                    index,
                    depth,
                    needs
                })
            );
        }
        assert!(matches!(
            verify(&bytecode(vec![
                Instruction::AllocMap(usize::MAX),
                Instruction::Return
            ])),
            Err(StackError::Underflow { .. })
        ));
    }

    #[test]
    fn handlers_start_empty_and_the_hook_boundary_holds_one_null() {
        let mut bc = bytecode(vec![
             Instruction::LoadVar(1),
             Instruction::LoadVar(2),
             Instruction::Throw,
            Instruction::LoadVar(4),
             Instruction::Return,
        ]);
        bc.exception_table.push(ExceptionTableEntry {
            start_pc: 0,
            end_pc: 3,
            handler_pc: 3,
            error_slot: 4,
            context_slot: 5,
        });
        let layout = verify(&bc).unwrap();
        assert_eq!(layout.depths[3], Some(0));
        assert_eq!(layout.max, 2);

        let bc = bytecode(vec![
            Instruction::BeginTraceHook(false),
            Instruction::EndTraceHook,
            Instruction::LoadVar(1),
            Instruction::Return,
        ]);
        assert_eq!(verify(&bc).unwrap().depths[1], Some(1));
    }

    #[test]
    fn call_arguments_come_from_the_layout_or_the_callee() {
        let call = |layout: Option<usize>, arity: Option<usize>| {
            let mut bc = bytecode(vec![
                Instruction::LoadVar(1),
                Instruction::LoadVar(2),
                Instruction::Call {
                    callee: GlobalIndex::from_raw(0),
                    ntypeargs: 0,
                },
                Instruction::Return,
            ]);
            if let Some(slots) = layout {
                bc.call_layouts
                    .insert(2, baml_type::CallLayout(vec![None; slots]));
            }
            let arity_of = move |_: GlobalIndex| arity;
            bc.verify_stack(&StackContext::new(&arity_of))
                .map(|layout| layout.depths[3])
        };
        assert_eq!(call(Some(2), None), Ok(Some(1)));
        assert_eq!(call(None, Some(2)), Ok(Some(1)));
        assert_eq!(call(None, None), Err(StackError::UnknownArity { index: 2 }));
        let bc = bytecode(vec![Instruction::CallIndirect, Instruction::Return]);
        let ctx = StackContext {
            entry_depth: 3,
            global_arity: &no_arity,
            indirect_args: Some(2),
        };
        assert_eq!(bc.verify_stack(&ctx).unwrap().depths[1], Some(1));
    }

    #[test]
    fn variable_arity_instructions_count_their_operands() {
        let mut bc = bytecode(vec![
            Instruction::LoadVar(1),
            Instruction::LoadVar(2),
            Instruction::LoadType(0),
            Instruction::AllocArray(2),
            Instruction::LoadVar(1),
            Instruction::LoadVar(2),
            Instruction::InitInstance(0),
            Instruction::Pop(2),
            Instruction::LoadVar(1),
            Instruction::JumpTable(0),
            Instruction::LoadConst(0),
            Instruction::Return,
        ]);
        bc.class_init_plans.push(ClassInitPlan {
            class_obj: crate::ObjectIndex::from_raw(0),
            ntypeargs: 1,
            fields: vec![0],
        });
        let mut table = JumpTableData::new(0, 0);
        table.set(0, 1);
        table.default = 1;
        bc.jump_tables.push(table);
        let layout = verify(&bc).unwrap();
        assert_eq!(layout.depths[4], Some(1));
        assert_eq!(layout.depths[7], Some(2));
        assert_eq!(layout.max, 3);
    }
}
