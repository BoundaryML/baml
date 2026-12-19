use std::{
    collections::{HashMap, HashSet},
    convert::Infallible,
};

use baml_base::Span;
use baml_compiler2_hir::loc::DeclRef;
use baml_compiler2_hir_ty::{
    extern_loc::{ClassRef, EnumRef, FunctionRef},
    layout,
    render::Viewpoint,
};
use baml_compiler2_mir::{
    BasicBlock, BcuLookup, BcuSpan, BinOp, BlockId, Constant, FuncId, GlobalId, IndexKind,
    InlineScope, InlineScopeId, IntrinsicOp, Local, LogLevel, MirFunctionBody, Operand,
    OperandKind, Place, RealizedTy, ResolvedFunc, Rvalue, StatementKind, SwitchKey as MirSwitchKey,
    Terminator, TyTemplate, TypeDefId, TypeTest, UnaryOp,
    memory::{self, CellId},
};
use baml_type::DeclName;
use bex_vm_types::{
    BinOp as VmBinOp, Bytecode, CmpOp, ConstValue, FloatBits, Function, FunctionKind,
    FunctionOrigin, GlobalIndex, Instruction, Object, ObjectIndex, ObjectPool,
    UnaryOp as VmUnaryOp,
    bytecode::{
        BlockPcs, ClassInitPlan, DebugLocalScope, FieldCopy, FieldCopySet, InstructionMeta,
        JumpTableData, LineTableEntry, OperandMeta, SwitchKey, SwitchTable,
    },
};

type DeclRuntimeTy = baml_type::RuntimeTy<DeclName>;

#[derive(Debug)]
enum SwitchStrategy {
    JumpTable { min: i64, max: i64 },
    Table,
    IfElseChain,
}

const JUMP_TABLE_MIN_ARMS: usize = 4;
const JUMP_TABLE_MIN_DENSITY: f64 = 0.5;
const JUMP_TABLE_MAX_SIZE: usize = 256;
const SWITCH_TABLE_MIN_ARMS: usize = 4;

#[inline]
fn unwrap_infallible<T>(result: Result<T, Infallible>) -> T {
    match result {
        Ok(value) => value,
        Err(never) => match never {},
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn analyze_switch(arms: &[(SwitchKey, BlockId)]) -> SwitchStrategy {
    if arms.is_empty() {
        return SwitchStrategy::IfElseChain;
    }
    if arms
        .iter()
        .any(|(key, _)| matches!(key, SwitchKey::Declaration(_)))
    {
        return SwitchStrategy::Table;
    }
    let values: Vec<i64> = arms.iter().map(|(key, _)| kind_value(*key)).collect();

    let min = values.iter().copied().min().unwrap();
    let max = values.iter().copied().max().unwrap();
    let range = usize::try_from(i128::from(max) - i128::from(min) + 1).unwrap_or(usize::MAX);

    let density = arms.len() as f64 / range as f64;

    if arms.len() >= JUMP_TABLE_MIN_ARMS
        && density >= JUMP_TABLE_MIN_DENSITY
        && range <= JUMP_TABLE_MAX_SIZE
    {
        SwitchStrategy::JumpTable { min, max }
    }
    else if arms.len() >= SWITCH_TABLE_MIN_ARMS {
        SwitchStrategy::Table
    }
    else {
        SwitchStrategy::IfElseChain
    }
}

pub(crate) fn switch_discriminant_pulls(
    arms: &[(MirSwitchKey, BlockId)],
    exhaustive: bool,
) -> usize {
    let mut kinds = Vec::with_capacity(arms.len());
    for (key, block) in arms {
        match key {
            MirSwitchKey::Int(value) => kinds.push((SwitchKey::Kind(*value), *block)),
            MirSwitchKey::Class(_) => return 1,
        }
    }
    match analyze_switch(&kinds) {
        SwitchStrategy::JumpTable { .. } | SwitchStrategy::Table => 1,
        SwitchStrategy::IfElseChain => arms.len().saturating_sub(usize::from(exhaustive)),
    }
}

fn kind_value(key: SwitchKey) -> i64 {
    match key {
        SwitchKey::Kind(value) => value,
        SwitchKey::Declaration(_) => unreachable!("a declaration key has no value at emit"),
    }
}

use crate::{
    MirCodegenContext,
    analysis::{AnalysisResult, LocalClassification, StatementRef},
    pull_semantics::{
        self, LocalAssignBehavior, LocalPullAction, LocalStoreBehavior, PullSink, StackEffectSink,
    },
    refs::PackageRefs,
};

pub(crate) struct InlineFrameInfo {
    pub function: bex_vm_types::types::FunctionIdentity,
    pub package: Option<baml_base::Name>,
    pub source_file: String,
}

pub(crate) struct EmitBuffers<'ctx, 'obj> {
    pub objects: &'obj mut ObjectPool,
    pub objects_base: usize,
    pub lambda_object_indices: &'ctx [usize],
    pub lambda_names: &'ctx [String],
    pub spawn_capture_indices: &'ctx HashSet<usize>,
    pub type_param_names: &'ctx [String],
}

pub(crate) trait EmitTarget {
    fn resolve_span(&self, span: BcuSpan) -> Option<Span>;

    fn line_starts_of(&self, span: Span) -> &[u32];

    fn inline_frame_info(&mut self, scope: &InlineScope) -> InlineFrameInfo;

    fn anchor_template(&mut self, template: &TyTemplate) -> bex_vm_types::TyTemplate;

    fn anchor_realized(&mut self, ty: &RealizedTy) -> bex_vm_types::RealizedTy;

    fn spell_template(&self, template: &TyTemplate) -> String;

    fn spell_realized(&self, ty: &RealizedTy) -> String;

    fn class_object(&mut self, class: TypeDefId) -> (ObjectIndex, String);

    fn class_type_test_object(&mut self, class: TypeDefId) -> (ObjectIndex, String);

    fn enum_object(&mut self, enum_id: TypeDefId) -> (ObjectIndex, String);

    fn enum_type_test_object(&mut self, enum_id: TypeDefId) -> (ObjectIndex, String);

    fn enum_variant_name(&self, enum_id: TypeDefId, index: u32) -> String;

    fn class_field_name(&self, class: TypeDefId, field_idx: usize) -> Option<String>;

    fn resolve_place_field_name(
        &self,
        body: &MirFunctionBody,
        base: &Place,
        field_idx: usize,
    ) -> Option<String>;

    fn place_is_tuple(&self, body: &MirFunctionBody, place: &Place) -> bool;

    fn resolve_switch_key(&mut self, key: MirSwitchKey) -> SwitchKey;

    fn global_slot(&mut self, global: GlobalId) -> (GlobalIndex, String);

    fn global_initializer_call(&mut self, init_id: FuncId) -> (GlobalIndex, String);

    fn try_function_slot(&mut self, func: FuncId) -> Option<(GlobalIndex, String)>;

    fn function_slot(&mut self, func: FuncId, what: &str) -> (GlobalIndex, String);

    fn is_io_function(&self, func: FuncId) -> bool;

    fn is_hooked_function(&self, func: FuncId) -> bool;

    fn is_equals_driver(&self, func: FuncId) -> bool;

    fn deep_copy_function(&mut self) -> (GlobalIndex, String);

    fn current_package_ordinal(&self) -> usize;

    fn escape_facts(
        &self,
        body: &MirFunctionBody,
        arity: usize,
        opt: crate::analysis::OptLevel,
    ) -> Option<baml_compiler2_mir::escape::EscapeFacts>;
}

struct PendingJumpTable {
    table_idx: usize,
    jump_table_pc: usize,
    arms: Vec<(i64, PendingJumpTarget)>,
    otherwise: PendingJumpTarget,
    table: JumpTableData,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingJumpTarget {
    Block(BlockId),
    Trap,
}

struct StackifyCodegen<'ctx, 'obj, T: EmitTarget> {
    body: &'ctx MirFunctionBody,
    inline_scopes: &'ctx [InlineScope],
    arity: usize,
    block_inline: Vec<Option<u32>>,
    current_inline: Option<u32>,
    target: &'obj mut T,
    objects: &'obj mut ObjectPool,
    objects_base: usize,
    string_objects: HashMap<String, usize>,

    analysis: AnalysisResult,

    local_slots: HashMap<Local, usize>,

    real_local_count: usize,

    block_addresses: HashMap<BlockId, usize>,

    block_end_addresses: HashMap<BlockId, usize>,

    pending_jumps: Vec<(usize, PendingJumpTarget)>,

    pending_jump_tables: Vec<PendingJumpTable>,

    dead_unreachable_blocks: HashSet<BlockId>,

    trap_pc: Option<usize>,

    bytecode: Bytecode,

    current_debug_span: Option<Span>,
    pending_sequence_point: bool,
    next_line_discriminator: HashMap<usize, u32>,

    next_block: Option<BlockId>,

    current_block_start: usize,

    terminator_pc: Option<usize>,
    current_block_statement_pcs: Vec<(usize, usize)>,

    slot_names: Vec<String>,

    lambda_object_indices: Vec<usize>,

    lambda_names: Vec<String>,

    captured_locals: HashSet<Local>,

    spawn_captured_locals: HashSet<Local>,

    spawn_captured_captures: HashSet<usize>,
    type_param_names: &'ctx [String],
    escape: Option<baml_compiler2_mir::escape::EscapeFacts>,
}

impl<'ctx, 'obj, T: EmitTarget> StackifyCodegen<'ctx, 'obj, T> {
    fn resolve_span(&self, span: Option<BcuSpan>) -> Option<Span> {
        span.and_then(|s| self.target.resolve_span(s))
    }

    fn display_string_operand(value: &str) -> String {
        format!("{value:?}")
    }

    #[allow(clippy::needless_pass_by_value)]
    fn new(
        body: &'ctx MirFunctionBody,
        inline_scopes: &'ctx [InlineScope],
        arity: usize,
        target: &'obj mut T,
        buffers: EmitBuffers<'ctx, 'obj>,
        analysis: AnalysisResult,
        escape: Option<baml_compiler2_mir::escape::EscapeFacts>,
    ) -> Self {
        let stmt_count: usize = body
            .blocks
            .iter()
            .map(|b| b.statements.len() + 1)
            .sum();
        let est_instructions = stmt_count * 3;
        let mut bytecode = Bytecode::new();
        bytecode.instructions.reserve(est_instructions);
        bytecode.meta.reserve(est_instructions);

        Self {
            body,
            inline_scopes,
            arity,
            block_inline: Vec::new(),
            current_inline: None,
            target,
            objects: buffers.objects,
            objects_base: buffers.objects_base,
            string_objects: HashMap::new(),
            analysis,
            local_slots: HashMap::with_capacity(body.locals.len()),
            real_local_count: 0,
            block_addresses: HashMap::with_capacity(body.blocks.len()),
            block_end_addresses: HashMap::with_capacity(body.blocks.len()),
            pending_jumps: Vec::new(),
            pending_jump_tables: Vec::new(),
            dead_unreachable_blocks: HashSet::new(),
            trap_pc: None,
            bytecode,
            current_debug_span: None,
            pending_sequence_point: false,
            next_line_discriminator: HashMap::new(),
            next_block: None,
            current_block_start: 0,
            terminator_pc: None,
            current_block_statement_pcs: Vec::new(),
            slot_names: Vec::new(),
            lambda_object_indices: buffers.lambda_object_indices.to_vec(),
            lambda_names: buffers.lambda_names.to_vec(),
            captured_locals: HashSet::new(),
            spawn_captured_locals: HashSet::new(),
            spawn_captured_captures: buffers.spawn_capture_indices.clone(),
            type_param_names: buffers.type_param_names,
            escape,
        }
    }

    fn thread_local(&self, place: &Place) -> bool {
        self.escape
            .as_ref()
            .is_some_and(|facts| facts.object_is_thread_local(place))
    }

    fn mint_object(&mut self, object: Object) -> usize {
        let idx = self.objects_base + self.objects.len();
        self.objects.push(object);
        idx
    }

    fn string_object(&mut self, value: &str) -> usize {
        if let Some(&idx) = self.string_objects.get(value) {
            return idx;
        }
        let idx = self.mint_object(Object::String(value.into()));
        self.string_objects.insert(value.to_owned(), idx);
        idx
    }

    fn local_reads_spawn_captured_local(&self, local: Local, seen: &mut HashSet<Local>) -> bool {
        if self.spawn_captured_locals.contains(&local) {
            return true;
        }
        if !seen.insert(local) {
            return false;
        }

        match self.analysis.classifications.get(&local).copied() {
            Some(LocalClassification::CopyOf) => {
                let source = self.analysis.resolve_copy_source(local);
                self.local_reads_spawn_captured_local(source, seen)
            }
            Some(LocalClassification::Virtual) => self
                .analysis
                .def_use
                .get(&local)
                .and_then(|du| du.def.as_ref())
                .is_some_and(|def| self.rvalue_reads_spawn_captured_local(&def.rvalue, seen)),
            _ => false,
        }
    }

    fn place_reads_spawn_captured_local(&self, place: &Place, seen: &mut HashSet<Local>) -> bool {
        match place {
            Place::Local(local) => self.local_reads_spawn_captured_local(*local, seen),
            Place::Capture(_) => false,
            Place::Deref(CellId::Local(local)) => self.spawn_captured_locals.contains(local),
            Place::Deref(CellId::Capture(idx)) => self.spawn_captured_captures.contains(idx),
            Place::Field { base, .. } => self.place_reads_spawn_captured_local(base, seen),
            Place::Index { base, index, .. } => {
                self.place_reads_spawn_captured_local(base, seen)
                    || self.local_reads_spawn_captured_local(*index, seen)
            }
        }
    }

    fn operand_reads_spawn_captured_local(
        &self,
        operand: &Operand,
        seen: &mut HashSet<Local>,
    ) -> bool {
        match operand {
            Operand::Copy(place) | Operand::Move(place) => {
                self.place_reads_spawn_captured_local(place, seen)
            }
            Operand::Constant(_) => false,
        }
    }

    fn rvalue_reads_spawn_captured_local(
        &self,
        rvalue: &Rvalue,
        seen: &mut HashSet<Local>,
    ) -> bool {
        match rvalue {
            Rvalue::Use(operand)
            | Rvalue::Narrow(operand)
            | Rvalue::Widen(operand)
            | Rvalue::UnaryOp { operand, .. }
            | Rvalue::Convert { operand, .. } => {
                self.operand_reads_spawn_captured_local(operand, seen)
            }
            Rvalue::BinaryOp { left, right, .. } => {
                self.operand_reads_spawn_captured_local(left, seen)
                    || self.operand_reads_spawn_captured_local(right, seen)
            }
            Rvalue::Array(_, elements)
            | Rvalue::ConcatStrings(elements)
            | Rvalue::Aggregate {
                fields: elements, ..
            } => elements
                .iter()
                .any(|operand| self.operand_reads_spawn_captured_local(operand, seen)),
            Rvalue::MakeVirtualFunction { type_args, .. } => type_args
                .iter()
                .any(|arg| self.operand_reads_spawn_captured_local(arg, seen)),
            Rvalue::Uint8Array(_)
            | Rvalue::LoadType { .. }
            | Rvalue::TraceHookSettings { .. }
            | Rvalue::CurrentPackage
            | Rvalue::MakeGenericFunction { .. } => false,
            Rvalue::MakeGenericFunctionFromValue { value, .. } => {
                self.operand_reads_spawn_captured_local(value, seen)
            }
            Rvalue::Map(_, _, entries) => entries.iter().any(|(key, value)| {
                self.operand_reads_spawn_captured_local(key, seen)
                    || self.operand_reads_spawn_captured_local(value, seen)
            }),
            Rvalue::Discriminant(place)
            | Rvalue::TypeTag(place)
            | Rvalue::Len(place)
            | Rvalue::IsOmitted(place)
            | Rvalue::Take(place) => self.place_reads_spawn_captured_local(place, seen),
            Rvalue::IsType { operand, .. }
            | Rvalue::IsTypeTag { operand, .. }
            | Rvalue::SatisfiesBound { ty: operand, .. }
            | Rvalue::MakeBoundMethod {
                receiver: operand, ..
            }
            | Rvalue::MakeVirtualBoundMethod {
                receiver: operand, ..
            }
            | Rvalue::VirtualFieldAccess {
                receiver: operand, ..
            } => self.operand_reads_spawn_captured_local(operand, seen),
            Rvalue::MakeClosure { captures, .. } => captures
                .iter()
                .any(|operand| self.operand_reads_spawn_captured_local(operand, seen)),
            Rvalue::Heap { args, .. } => args
                .iter()
                .any(|operand| self.operand_reads_spawn_captured_local(operand, seen)),
        }
    }

    fn binary_operands_can_use_specialized_op(&self, left: &Operand, right: &Operand) -> bool {
        let mut seen = HashSet::new();
        !self.operand_reads_spawn_captured_local(left, &mut seen)
            && !self.operand_reads_spawn_captured_local(right, &mut seen)
    }

    fn binary_instruction(
        &self,
        op: BinOp,
        kind: OperandKind,
        left: &Operand,
        right: &Operand,
    ) -> Instruction {
        if !self.binary_operands_can_use_specialized_op(left, right) {
            return Self::binop_instruction(op);
        }
        let cmp = |op| match op {
            BinOp::Eq => CmpOp::Eq,
            BinOp::Ne => CmpOp::NotEq,
            BinOp::Lt => CmpOp::Lt,
            BinOp::Le => CmpOp::LtEq,
            BinOp::Gt => CmpOp::Gt,
            _ => CmpOp::GtEq,
        };
        match (kind, op) {
            (_, op) if op.is_comparison() => match kind {
                OperandKind::Int => Instruction::CmpIntOp(cmp(op)),
                OperandKind::Float => Instruction::CmpFloatOp(cmp(op)),
                OperandKind::Bigint => Instruction::CmpBigintOp(cmp(op)),
                OperandKind::String | OperandKind::Bool => Self::binop_instruction(op),
            },
            (OperandKind::Int, BinOp::Add) => Instruction::AddInt,
            (OperandKind::Int, BinOp::Sub) => Instruction::SubInt,
            (OperandKind::Int, BinOp::Mul) => Instruction::MulInt,
            (OperandKind::Int, BinOp::Div) => Instruction::DivInt,
            (OperandKind::Int, BinOp::Mod) => Instruction::ModInt,
            (OperandKind::Float, BinOp::Add) => Instruction::AddFloat,
            (OperandKind::Float, BinOp::Sub) => Instruction::SubFloat,
            (OperandKind::Float, BinOp::Mul) => Instruction::MulFloat,
            (OperandKind::Float, BinOp::Div) => Instruction::DivFloat,
            (OperandKind::Bigint, BinOp::Add) => Instruction::AddBigint,
            (OperandKind::Bigint, BinOp::Sub) => Instruction::SubBigint,
            (OperandKind::Bigint, BinOp::Mul) => Instruction::MulBigint,
            (OperandKind::Bigint, BinOp::Div) => Instruction::DivBigint,
            (OperandKind::Bigint, BinOp::Mod) => Instruction::ModBigint,
            (OperandKind::Bigint, BinOp::BitAnd) => Instruction::BitAndBigint,
            (OperandKind::Bigint, BinOp::BitOr) => Instruction::BitOrBigint,
            (OperandKind::Bigint, BinOp::BitXor) => Instruction::BitXorBigint,
            (OperandKind::Bigint, BinOp::Shl) => Instruction::ShlBigint,
            (OperandKind::Bigint, BinOp::Shr) => Instruction::ShrBigint,
            _ => Self::binop_instruction(op),
        }
    }

    fn span_for_statement_ref(&self, block: BlockId, statement_ref: StatementRef) -> Option<Span> {
        let block = self.body.block(block);
        let span = match statement_ref {
            StatementRef::Statement(index) => block.statements.get(index).and_then(|s| s.span),
            StatementRef::Terminator => block.terminator_span,
        };
        self.resolve_span(span)
    }

    fn def_span_for_local(&self, local: Local) -> Option<Span> {
        self.analysis
            .def_use
            .get(&local)
            .and_then(|du| du.def.as_ref())
            .and_then(|def| self.span_for_statement_ref(def.block, def.statement_ref))
    }

    fn note_inlined_definition(&mut self, local: Local, start: usize) {
        let end = self.current_pc();
        let def = self
            .analysis
            .def_use
            .get(&local)
            .and_then(|du| du.def.as_ref());
        if let Some(def) = def
            && let StatementRef::Statement(index) = def.statement_ref
            && end > start
        {
            self.bytecode.block_pcs[def.block.0].statements[index].get_or_insert(end - 1);
            self.current_block_statement_pcs.push((def.block.0, index));
        }
    }

    fn compile(mut self, identity: bex_vm_types::types::FunctionIdentity) -> Function {
        let mir = self.body;
        self.collect_inline_frames(mir);
        self.allocate_real_locals(mir);

        self.captured_locals = mir
            .locals
            .iter()
            .enumerate()
            .filter(|(_, decl)| decl.is_captured)
            .filter_map(|(i, _)| {
                let local = Local(i);
                self.local_slots.contains_key(&local).then_some(local)
            })
            .collect();
        for cell in memory::spawn_shared_cells(mir) {
            match cell {
                CellId::Local(local) => {
                    self.spawn_captured_locals.insert(local);
                }
                CellId::Capture(idx) => {
                    self.spawn_captured_captures.insert(idx);
                }
            }
        }

        self.slot_names = Self::build_local_names(mir, &self.local_slots);

        for local in (1..=self.arity).map(Local) {
            if !mir.local(local).is_captured {
                continue;
            }
            let Some(&slot) = self.local_slots.get(&local) else {
                unreachable!("a captured parameter is always Real");
            };
            let inst = self.emit(Instruction::LoadVar(slot));
            self.set_var_operand(inst, slot);
            self.emit(Instruction::MakeCell);
            let inst = self.emit(Instruction::StoreVar(slot));
            self.set_var_operand(inst, slot);
        }

        let rpo = self.analysis.rpo.clone();
        let is_dead_unreachable: Vec<bool> = rpo
            .iter()
            .map(|&block_id| crate::analysis::is_dead_unreachable_block(mir.block(block_id)))
            .collect();
        self.dead_unreachable_blocks = rpo
            .iter()
            .enumerate()
            .filter_map(|(i, &block_id)| is_dead_unreachable[i].then_some(block_id))
            .collect();
        let should_emit: Vec<bool> = rpo
            .iter()
            .enumerate()
            .map(|(i, &block_id)| {
                !is_dead_unreachable[i]
                    && (block_id == mir.entry
                        || !self.analysis.redirect_targets.contains_key(&block_id))
            })
            .collect();

        let mut next_emitted_after: Vec<Option<BlockId>> = vec![None; rpo.len()];
        let mut next_emitted = None;
        for i in (0..rpo.len()).rev() {
            next_emitted_after[i] = next_emitted;
            if should_emit[i] {
                next_emitted = Some(rpo[i]);
            }
        }

        self.bytecode.block_pcs = mir
            .blocks
            .iter()
            .map(|block| BlockPcs {
                statements: vec![None; block.statements.len()],
                ..BlockPcs::default()
            })
            .collect();
        for (i, &block_id) in rpo.iter().enumerate() {
            self.next_block = next_emitted_after[i];

            if is_dead_unreachable[i] {
                continue;
            }

            if !should_emit[i] {
                continue;
            }

            let block_start = self.current_pc();
            self.block_addresses.insert(block_id, block_start);
            self.current_block_start = block_start;
            self.current_block_statement_pcs.clear();
            let block = mir.block(block_id);
            self.emit_block(block);
            let block_end = self.current_pc();
            self.block_end_addresses.insert(block_id, block_end);
            if block_end > block_start {
                self.bytecode.block_pcs[block_id.0].start = Some(block_start);
            }
        }

        self.ensure_trap_pc_if_needed();

        self.patch_jumps();
        self.patch_jump_tables();

        self.build_exception_table(mir);
        self.build_shield_table(mir);

        let debug_locals = self.build_debug_locals(mir, &self.local_slots);

        Function {
            identity,
            source_file: String::new(),
            docstring: None,
            arity: self.arity,
            real_local_count: self.real_local_count,
            bytecode: self.bytecode,
            kind: FunctionKind::Bytecode,
            telemetry_function_id: None,
            telemetry_registration: bex_vm_types::FunctionRegistration::default(),
            telemetry_policy_id: bex_vm_types::TelemetryPolicyId::none(),
            hotswap_redirect: bex_vm_types::types::HotswapRedirect::default(),
            local_names: self.slot_names,
            debug_locals,
            span: Span::fake(),
            return_type: bex_vm_types::TyTemplate::Null,
            param_names: Vec::new(),
            param_types: Vec::new(),
            param_has_default: Vec::new(),
            display_type_params: Vec::new(),
            type_param_names: Vec::new(),
            generic_param_bounds: Vec::new(),
            display_param_types: Vec::new(),
            display_return_type: "null".to_string(),
            throws_type: bex_vm_types::TyTemplate::Never,
            origin: FunctionOrigin::Internal,
            native_key: None,
            body_meta: None,
            trace_passthrough: false,
            owner: bex_vm_types::HeapPtr::null(),
        }
    }

    fn allocate_real_locals(&mut self, mir: &MirFunctionBody) {
        self.local_slots.clear();
        self.real_local_count = 0;
        let arity = self.arity;

        let mut next_slot = arity + 1;
        let mut slots_to_allocate = 0;

        for (idx, _) in mir.locals.iter().enumerate() {
            let local = Local(idx);
            let classification = self.analysis.classifications[&local];

            match classification {
                LocalClassification::Parameter => {
                    self.local_slots.insert(local, idx);
                }
                LocalClassification::Real => {
                    self.local_slots.insert(local, next_slot);
                    next_slot += 1;
                    slots_to_allocate += 1;
                }
                LocalClassification::Virtual
                | LocalClassification::PhiLike
                | LocalClassification::ReturnPhi
                | LocalClassification::CallResultImmediate
                | LocalClassification::AggregateOperand
                | LocalClassification::CopyOf
                | LocalClassification::Dead => {
                }
            }
        }

        self.real_local_count = slots_to_allocate;
    }

    fn current_pc(&self) -> usize {
        self.bytecode.instructions.len()
    }

    fn line_starts_of(&self, span: Span) -> &[u32] {
        self.target.line_starts_of(span)
    }

    fn offset_to_line(line_starts: &[u32], offset: u32) -> usize {
        match line_starts.binary_search(&offset) {
            Ok(idx) => idx + 1,
            Err(idx) => idx,
        }
    }

    fn normalize_span_start_offset(line_starts: &[u32], start: u32) -> u32 {
        if line_starts.binary_search(&(start + 1)).is_ok() {
            start + 1
        } else {
            start
        }
    }

    fn collect_inline_frames(&mut self, mir: &MirFunctionBody) {
        let mut indices: Vec<Option<u32>> = vec![None; self.inline_scopes.len()];
        self.block_inline = mir
            .blocks
            .iter()
            .map(|block| {
                block
                    .inline
                    .map(|scope_id| self.inline_frame(scope_id, &mut indices))
            })
            .collect();
    }

    fn inline_frame(&mut self, scope_id: InlineScopeId, indices: &mut [Option<u32>]) -> u32 {
        if let Some(index) = indices[scope_id.as_usize()] {
            return index;
        }
        let scope = &self.inline_scopes[scope_id.as_usize()];
        let parent = scope
            .parent
            .map(|parent_id| self.inline_frame(parent_id, indices));
        let call_line = self
            .resolve_span(scope.call_span)
            .map_or(0, |span| self.span_to_line(span, true));
        let frame_info = self.target.inline_frame_info(scope);
        let index = u32::try_from(self.bytecode.inline_frames.len())
            .unwrap_or_else(|_| unreachable!("a function's inlined calls fit in u32"));
        self.bytecode
            .inline_frames
            .push(bex_vm_types::bytecode::InlineFrame {
                function: frame_info.function,
                package: frame_info.package,
                source_file: frame_info.source_file,
                call_line,
                parent,
            });
        indices[scope_id.as_usize()] = Some(index);
        index
    }

    fn span_to_line(&self, span: Span, sequence_point: bool) -> usize {
        let line_starts = self.line_starts_of(span);
        let start: u32 = span.range.start().into();
        let start = Self::normalize_span_start_offset(line_starts, start);
        let start_line = Self::offset_to_line(line_starts, start);

        if sequence_point {
            return start_line;
        }

        let start_u32: u32 = span.range.start().into();
        let end_u32: u32 = span.range.end().into();
        if end_u32 > start_u32 {
            let end_minus_one = end_u32 - 1;
            let end_line = Self::offset_to_line(line_starts, end_minus_one);
            if end_line > start_line && end_line - start_line <= 1 {
                return end_line;
            }
        }

        start_line
    }

    fn set_debug_span(&mut self, span: Option<Span>, sequence_point: bool) {
        self.current_debug_span = span;
        self.pending_sequence_point = sequence_point;
    }

    fn restore_debug_span(&mut self, span: Option<Span>) {
        self.current_debug_span = span;
    }

    fn emit_line_table_entry(&mut self, pc: usize) {
        let Some(span) = self.current_debug_span else {
            self.pending_sequence_point = false;
            return;
        };

        let line = self.span_to_line(span, self.pending_sequence_point);
        let must_emit = match self.bytecode.line_table.last() {
            None => true,
            Some(last) => last.span != span || self.pending_sequence_point,
        };

        if must_emit {
            let discriminator = if self.pending_sequence_point {
                let counter = self.next_line_discriminator.entry(line).or_insert(0);
                let out = *counter;
                *counter += 1;
                out
            } else {
                0
            };
            self.bytecode.line_table.push(LineTableEntry {
                pc,
                span,
                line,
                sequence_point: self.pending_sequence_point,
                discriminator,
            });
        }

        self.pending_sequence_point = false;
    }

    fn emit(&mut self, instruction: Instruction) -> usize {
        let index = self.bytecode.instructions.len();
        self.bytecode.instructions.push(instruction);
        self.bytecode.meta.push(InstructionMeta { operand: None });
        self.emit_line_table_entry(index);
        let recorded = self
            .bytecode
            .inline_table
            .last()
            .and_then(|entry| entry.frame);
        if recorded != self.current_inline {
            self.bytecode
                .inline_table
                .push(bex_vm_types::bytecode::InlineTableEntry {
                    pc: index,
                    frame: self.current_inline,
                });
        }
        index
    }

    fn emit_load_var(&mut self, slot: usize) {
        let n = self.bytecode.instructions.len();
        if n > self.current_block_start && !self.pending_sequence_point {
            match self.bytecode.instructions[n - 1] {
                Instruction::StoreVar(prev) if prev == slot => {
                    self.bytecode.instructions[n - 1] = Instruction::StoreVarLoadVar(slot);
                    self.set_var_operand(n - 1, slot);
                    return;
                }
                Instruction::LoadVar(a) => {
                    self.bytecode.instructions[n - 1] = Instruction::LoadVar2(a, slot);
                    return;
                }
                _ => {}
            }
        }

        let inst = self.emit(Instruction::LoadVar(slot));
        self.set_var_operand(inst, slot);
    }

    fn emit_store_var(&mut self, slot: usize) {
        if self.try_fuse_add_local_small(slot) {
            return;
        }
        let n = self.bytecode.instructions.len();
        if n > self.current_block_start && !self.pending_sequence_point {
            if let Instruction::StoreVar(a) = self.bytecode.instructions[n - 1] {
                self.bytecode.instructions[n - 1] = Instruction::StoreVar2(a, slot);
                self.set_var_operand(n - 1, slot);
                return;
            }
        }
        let inst = self.emit(Instruction::StoreVar(slot));
        self.set_var_operand(inst, slot);
    }

    fn try_fuse_add_local_small(&mut self, dst: usize) -> bool {
        let n = self.bytecode.instructions.len();
        if self.pending_sequence_point || n < self.current_block_start + 3 {
            return false;
        }
        let first = n - 3;
        let [
            Instruction::LoadVar(src),
            Instruction::LoadConst(constant),
            Instruction::AddInt,
        ] = self.bytecode.instructions[first..]
        else {
            return false;
        };
        let Some(&ConstValue::Int(addend)) = self.bytecode.constants.get(constant) else {
            return false;
        };
        let Ok(addend) = i8::try_from(addend) else {
            return false;
        };
        let span = self.span_at(n - 1);
        let inline = self.inline_at(n - 1);
        self.fuse_tail(
            first,
            Instruction::AddLocalSmall(dst, src, addend),
            span,
            inline,
        )
    }

    fn span_keeping_sequence_point(&self, first: usize, span: Option<Span>) -> Option<Span> {
        self.bytecode
            .line_table
            .iter()
            .rev()
            .take_while(|entry| entry.pc >= first)
            .find(|entry| entry.pc == first && entry.sequence_point)
            .map_or(span, |entry| Some(entry.span))
    }

    fn span_at(&self, index: usize) -> Option<Span> {
        self.bytecode
            .line_table
            .iter()
            .rev()
            .find(|entry| entry.pc <= index)
            .map(|entry| entry.span)
    }

    fn inline_at(&self, index: usize) -> Option<u32> {
        self.bytecode.inline_frame_for_pc(index)
    }

    fn fuse_tail(
        &mut self,
        first: usize,
        fused: Instruction,
        span: Option<Span>,
        inline: Option<u32>,
    ) -> bool {
        debug_assert!(first >= self.current_block_start);
        let from = self
            .bytecode
            .line_table
            .partition_point(|entry| entry.pc < first);
        let replaced = &self.bytecode.line_table[from..];
        if replaced
            .iter()
            .any(|entry| entry.sequence_point && (entry.pc != first || Some(entry.span) != span))
        {
            return false;
        }
        let sequence_point = replaced
            .first()
            .filter(|entry| entry.sequence_point)
            .cloned();
        let inline = if sequence_point.is_some() {
            self.inline_at(first)
        } else {
            inline
        };
        let end = self.bytecode.instructions.len();
        let replaced_pcs = first + 1..end;
        if !replaced_pcs.is_empty() {
            for &(block, statement) in &self.current_block_statement_pcs {
                if let Some(pc) = &mut self.bytecode.block_pcs[block].statements[statement]
                    && replaced_pcs.contains(pc)
                {
                    *pc = first;
                }
            }
        }
        self.current_block_statement_pcs.clear();
        if let Some(pc) = &mut self.terminator_pc
            && replaced_pcs.contains(pc)
        {
            *pc = first;
        }
        self.bytecode.line_table.truncate(from);
        self.bytecode.instructions.truncate(first);
        self.bytecode.meta.truncate(first);
        self.bytecode.instructions.push(fused);
        self.bytecode.meta.push(InstructionMeta { operand: None });
        let kept = self
            .bytecode
            .inline_table
            .partition_point(|entry| entry.pc < first);
        self.bytecode.inline_table.truncate(kept);
        if self
            .bytecode
            .inline_table
            .last()
            .and_then(|entry| entry.frame)
            != inline
        {
            self.bytecode
                .inline_table
                .push(bex_vm_types::bytecode::InlineTableEntry {
                    pc: first,
                    frame: inline,
                });
        }
        if let Some(entry) = sequence_point {
            self.bytecode.line_table.push(entry);
        } else if let Some(span) = span
            && self
                .bytecode
                .line_table
                .last()
                .is_none_or(|entry| entry.span != span)
        {
            let line = self.span_to_line(span, false);
            self.bytecode.line_table.push(LineTableEntry {
                pc: first,
                span,
                line,
                sequence_point: false,
                discriminator: 0,
            });
        }
        true
    }

    fn set_operand(&mut self, index: usize, operand: OperandMeta) {
        self.bytecode.meta[index].operand = Some(operand);
    }

    fn record_call_layout(&mut self, index: usize, layout: &baml_type::CallLayout) {
        self.bytecode.call_layouts.insert(index, layout.clone());
    }

    fn set_var_operand(&mut self, inst_idx: usize, slot: usize) {
        if let Some(name) = self.slot_names.get(slot).filter(|n| !n.is_empty()) {
            self.set_operand(inst_idx, OperandMeta::Var(name.clone()));
        }
    }

    fn add_constant(&mut self, value: ConstValue) -> usize {
        for (i, existing) in self.bytecode.constants.iter().enumerate() {
            if *existing == value {
                return i;
            }
        }
        self.bytecode.constants.push(value);
        self.bytecode.constants.len() - 1
    }

    fn emit_jump_unless_fallthrough(&mut self, target: BlockId) -> bool {
        let target = self.resolve_pending_target(target);
        let can_fall_through = match target {
            PendingJumpTarget::Block(block_id) => {
                self.next_block.is_some_and(|next| block_id == next)
            }
            PendingJumpTarget::Trap => false,
        };

        if can_fall_through {
            false
        } else {
            let jump_idx = self.emit(Instruction::Jump(0));
            self.pending_jumps.push((jump_idx, target));
            true
        }
    }

    fn emit_branch(&mut self, then_block: BlockId, else_block: BlockId) {
        let resolved_else = self.resolve_pending_target(else_block);
        if matches!(resolved_else, PendingJumpTarget::Block(block) if Some(block) == self.next_block)
        {
            let target = self.resolve_pending_target(then_block);
            let jump = self.emit_conditional_jump(true);
            self.pending_jumps.push((jump, target));
        } else {
            let jump = self.emit_conditional_jump(false);
            self.pending_jumps.push((jump, resolved_else));
            self.emit_jump_unless_fallthrough(then_block);
        }
    }

    fn emit_conditional_jump(&mut self, jump_if: bool) -> usize {
        let n = self.bytecode.instructions.len();
        if !self.pending_sequence_point {
            let cmp_for = |cmp: CmpOp| if jump_if { cmp } else { cmp.negated_int() };
            let tail = &self.bytecode.instructions[self.current_block_start..];
            let fused = match tail {
                [.., Instruction::LoadVar2(a, b), Instruction::CmpIntOp(cmp)] => Some((
                    n - 2,
                    Instruction::JumpIfLocalsCmp {
                        cmp: cmp_for(*cmp),
                        a: *a,
                        b: *b,
                        offset: 0,
                    },
                )),
                [
                    ..,
                    Instruction::LoadVar(a),
                    Instruction::LoadConst(constant),
                    Instruction::CmpIntOp(cmp),
                ] if matches!(
                    self.bytecode.constants.get(*constant),
                    Some(ConstValue::Int(_))
                ) =>
                {
                    Some((
                        n - 3,
                        Instruction::JumpIfLocalConstCmp {
                            cmp: cmp_for(*cmp),
                            a: *a,
                            constant: *constant,
                            offset: 0,
                        },
                    ))
                }
                _ => None,
            };
            if let Some((first, branch)) = fused {
                let span = self.span_keeping_sequence_point(first, self.span_at(n - 1));
                let inline = self.inline_at(n - 1);
                if self.fuse_tail(first, branch, span, inline) {
                    return first;
                }
            }
        }
        self.emit(if jump_if {
            Instruction::PopJumpIfTrue(0)
        } else {
            Instruction::PopJumpIfFalse(0)
        })
    }

    fn emit_jump_always(&mut self, target: BlockId) {
        let target = self.resolve_pending_target(target);
        let jump_idx = self.emit(Instruction::Jump(0));
        self.pending_jumps.push((jump_idx, target));
    }

    fn resolve_pending_target(&self, target: BlockId) -> PendingJumpTarget {
        let resolved = self.analysis.resolve_jump_target(target);
        if self.dead_unreachable_blocks.contains(&resolved) {
            PendingJumpTarget::Trap
        } else {
            PendingJumpTarget::Block(resolved)
        }
    }

    fn ensure_trap_pc_if_needed(&mut self) {
        if self.trap_pc.is_some() {
            return;
        }
        let needs_trap = self
            .pending_jumps
            .iter()
            .any(|(_, target)| matches!(target, PendingJumpTarget::Trap))
            || self.pending_jump_tables.iter().any(|pending| {
                matches!(pending.otherwise, PendingJumpTarget::Trap)
                    || pending
                        .arms
                        .iter()
                        .any(|(_, target)| matches!(target, PendingJumpTarget::Trap))
            });
        if needs_trap {
            self.set_debug_span(None, false);
            self.trap_pc = Some(self.emit(Instruction::Unreachable));
        }
    }

    fn emit_block(&mut self, block: &BasicBlock) {
        self.current_inline = self.block_inline[block.id.0];
        for (index, stmt) in block.statements.iter().enumerate() {
            self.set_debug_span(self.resolve_span(stmt.span), true);
            let start = self.current_pc();
            self.emit_statement(&stmt.kind);
            let end = self.current_pc();
            if end > start {
                self.bytecode.block_pcs[block.id.0].statements[index] = Some(end - 1);
                self.current_block_statement_pcs.push((block.id.0, index));
            }
        }

        if let Some(term) = &block.terminator {
            self.set_debug_span(self.resolve_span(block.terminator_span), true);
            self.terminator_pc = None;
            self.emit_terminator(block.id, term);
            self.bytecode.block_pcs[block.id.0].terminator = self.terminator_pc.take();
        }
    }

    fn emit_statement(&mut self, kind: &StatementKind) {
        match kind {
            StatementKind::Assign { destination, value } => {
                if let Place::Local(local) = destination {
                    let class = self.analysis.classifications[local];
                    match pull_semantics::local_assign_behavior(class) {
                        LocalAssignBehavior::Skip => {
                            return;
                        }
                        LocalAssignBehavior::EvalNoStore => {
                            let dest_ty = self.body.locals.get(local.0).map(|decl| decl.ty.clone());
                            self.emit_rvalue_pull(value, dest_ty.as_ref());
                            return;
                        }
                        LocalAssignBehavior::EvalAndStore => {}
                    }
                }

                if unwrap_infallible(pull_semantics::walk_projection_store(
                    self,
                    destination,
                    value,
                    |sink, value| {
                        sink.emit_rvalue_pull(value, None);
                        Ok(())
                    },
                )) {
                    return;
                }

                match destination {
                    Place::Local(local) => {
                        let dest_ty = self.body.locals.get(local.0).map(|decl| decl.ty.clone());
                        self.emit_rvalue_pull(value, dest_ty.as_ref());
                        self.emit_store_place(destination);
                    }
                    Place::Deref(_) => {
                        self.emit_rvalue_pull(value, None);
                        self.emit_store_place(destination);
                    }
                    Place::Capture(_) => {
                        unreachable!("a bare capture is a pointer nothing stores to")
                    }
                    Place::Field { .. } | Place::Index { .. } => unreachable!(),
                }
            }
            StatementKind::VirtualFieldStore {
                iface,
                receiver,
                field_index,
                field,
                value,
            } => {
                self.emit_operand_pull(receiver);
                self.emit_operand_pull(value);
                let raw_template = iface.to_template();
                let iface_template = self.target.anchor_template(&raw_template);
                let iface_const = self.add_constant(ConstValue::Type(iface_template));
                let inst = self.emit(Instruction::LoadType(iface_const));
                self.set_operand(
                    inst,
                    OperandMeta::Const(self.target.spell_template(&raw_template)),
                );
                let inst = self.emit(Instruction::VirtualStoreField(*field_index as usize));
                self.set_operand(inst, OperandMeta::Field(field.to_string()));
            }
            StatementKind::StoreGlobal { global, value } => {
                self.emit_operand_pull(value);
                let (slot, name) = self.target.global_slot(*global);
                let inst = self.emit(Instruction::StoreGlobal(slot));
                self.set_operand(inst, OperandMeta::Global(name));
            }
            StatementKind::Drop(place) => {
                unwrap_infallible(pull_semantics::walk_drop_statement(self, place));
            }
            StatementKind::FreshCell { local, carry_value } => {
                debug_assert!(
                    self.captured_locals.contains(local),
                    "fresh_cell on {local}, which no closure captures"
                );
                let Some(&slot) = self.local_slots.get(local) else {
                    unreachable!("a captured local is always Real");
                };
                if *carry_value {
                    let inst = self.emit(Instruction::LoadDeref(slot));
                    self.set_var_operand(inst, slot);
                } else {
                    let null_idx = self.add_constant(ConstValue::Null);
                    let inst = self.emit(Instruction::LoadConst(null_idx));
                    self.set_operand(inst, OperandMeta::Const("null".to_string()));
                }
                self.emit(Instruction::MakeCell);
                let inst = self.emit(Instruction::StoreVar(slot));
                self.set_var_operand(inst, slot);
            }
            StatementKind::Intrinsic { op, args } => {
                match op {
                    IntrinsicOp::BuiltinTraceHook(mode) => {
                        use baml_compiler2_mir::BuiltinTraceHook;
                        self.emit(match mode {
                            BuiltinTraceHook::Hidden => Instruction::TraceHookHidden,
                            BuiltinTraceHook::Timing => Instruction::TraceHookTiming,
                            BuiltinTraceHook::Span => Instruction::TraceHookSpan,
                            BuiltinTraceHook::Rich => Instruction::TraceHookRich,
                            BuiltinTraceHook::EmptySpan => Instruction::TraceHookEmptySpan,
                        });
                    }
                    IntrinsicOp::ApplyTraceHook => {
                        self.emit_operand_pull(&args[0]);
                        self.emit(Instruction::EndTraceHook);
                    }
                    IntrinsicOp::BindType { slot, .. } => {
                        let [value] = args.as_slice() else {
                            unreachable!("`BindType` carries exactly one operand")
                        };
                        self.emit_operand_pull(value);
                        self.emit(Instruction::BindType(*slot as usize));
                    }
                    IntrinsicOp::Log(level) => {

                        let call_site_span = self.current_debug_span;

                        let log_str_idx = self.string_object(bex_vm_types::bytecode::LOG_EVENT);
                        let log_const_idx = self
                            .add_constant(ConstValue::Object(ObjectIndex::from_raw(log_str_idx)));
                        let inst = self.emit(Instruction::LoadConst(log_const_idx));
                        self.set_operand(
                            inst,
                            OperandMeta::Const(Self::display_string_operand(
                                bex_vm_types::bytecode::LOG_EVENT,
                            )),
                        );

                        let level_str = match level {
                            LogLevel::Info => "info",
                            LogLevel::Debug => "debug",
                            LogLevel::Warn => "warn",
                            LogLevel::Error => "error",
                        };
                        let level_val_idx = self.string_object(level_str);
                        let level_val_const_idx = self
                            .add_constant(ConstValue::Object(ObjectIndex::from_raw(level_val_idx)));
                        let inst = self.emit(Instruction::LoadConst(level_val_const_idx));
                        self.set_operand(
                            inst,
                            OperandMeta::Const(Self::display_string_operand(level_str)),
                        );

                        unwrap_infallible(pull_semantics::walk_call_direct_args(self, args));

                        let level_key_idx = self.string_object("level");
                        let level_key_const_idx = self
                            .add_constant(ConstValue::Object(ObjectIndex::from_raw(level_key_idx)));
                        let inst = self.emit(Instruction::LoadConst(level_key_const_idx));
                        self.set_operand(
                            inst,
                            OperandMeta::Const(Self::display_string_operand("level")),
                        );

                        let data_key_idx = self.string_object("data");
                        let data_key_const_idx = self
                            .add_constant(ConstValue::Object(ObjectIndex::from_raw(data_key_idx)));
                        let inst = self.emit(Instruction::LoadConst(data_key_const_idx));
                        self.set_operand(
                            inst,
                            OperandMeta::Const(Self::display_string_operand("data")),
                        );

                        let name_key_idx = self.mint_object(Object::String("event_name".into()));
                        let name_key_const_idx = self
                            .add_constant(ConstValue::Object(ObjectIndex::from_raw(name_key_idx)));
                        let inst = self.emit(Instruction::LoadConst(name_key_const_idx));
                        self.set_operand(
                            inst,
                            OperandMeta::Const(Self::display_string_operand("event_name")),
                        );

                        unwrap_infallible(self.load_type(&TyTemplate::from(RealizedTy::string())));
                        unwrap_infallible(self.load_type(&TyTemplate::from(RealizedTy::unknown())));
                        self.emit(Instruction::AllocMap(3));

                        self.set_debug_span(call_site_span, true);
                        self.emit(Instruction::SendEvent);
                        self.emit(Instruction::Pop(1));
                    }
                }
            }
            StatementKind::Nop => {}
        }
    }

    fn emit_operand_pull(&mut self, operand: &Operand) {
        unwrap_infallible(pull_semantics::walk_operand_pull(self, operand));
    }

    fn emit_init_spread(&mut self, fields: Vec<FieldCopy>, display_fields: &[String]) {
        let set_idx = self.bytecode.field_copy_sets.len();
        self.bytecode.field_copy_sets.push(FieldCopySet { fields });
        let inst = self.emit(Instruction::InitSpread(set_idx));
        self.set_operand(inst, OperandMeta::Field(display_fields.join(", ")));
    }

    fn emit_init_instance(&mut self, class_id: TypeDefId, ntypeargs: u16, field_count: usize) {
        let (class_obj_idx, class_name) = self.target.class_object(class_id);
        let fields = (0..field_count).collect::<Vec<_>>();
        let display_fields = fields
            .iter()
            .map(|field_idx| {
                let name = self
                    .target
                    .class_field_name(class_id, *field_idx)
                    .unwrap_or_else(|| format!("{field_idx}"));
                format!(".{name}")
            })
            .collect::<Vec<_>>();
        let plan_idx = self.bytecode.class_init_plans.len();
        self.bytecode.class_init_plans.push(ClassInitPlan {
            class_obj: class_obj_idx,
            ntypeargs,
            fields,
        });
        let inst = self.emit(Instruction::InitInstance(plan_idx));
        self.set_operand(
            inst,
            OperandMeta::Object(format!("{class_name} {}", display_fields.join(", "))),
        );
    }

    fn field_copy_operand(operand: &Operand) -> Option<(&Place, usize)> {
        let place = match operand {
            Operand::Copy(place) | Operand::Move(place) => place,
            Operand::Constant(_) => return None,
        };
        let Place::Field { base, field } = place else {
            return None;
        };
        Some((base, *field))
    }

    fn try_emit_class_aggregate_init_instance(
        &mut self,
        class: TypeDefId,
        type_arg_templates: &[TyTemplate],
        fields: &[Operand],
    ) -> bool {
        if fields.is_empty()
            || fields
                .iter()
                .any(|field| Self::field_copy_operand(field).is_some())
        {
            return false;
        }

        for field in fields {
            self.emit_operand_pull(field);
        }

        let ntypeargs =
            u16::try_from(type_arg_templates.len()).expect("type_arg_templates count fits in u16");
        for template in type_arg_templates {
            unwrap_infallible(self.load_type(template));
        }
        self.emit_init_instance(class, ntypeargs, fields.len());
        true
    }

    fn place_mentions_stack_carried_local(&self, place: &Place) -> bool {
        match place {
            Place::Local(local) => matches!(
                self.analysis
                    .classifications
                    .get(local)
                    .copied()
                    .unwrap_or(LocalClassification::Real),
                LocalClassification::PhiLike
                    | LocalClassification::ReturnPhi
                    | LocalClassification::CallResultImmediate
                    | LocalClassification::AggregateOperand
            ),
            Place::Field { base, .. } => self.place_mentions_stack_carried_local(base),
            Place::Index { base, index, .. } => {
                self.place_mentions_stack_carried_local(base)
                    || matches!(
                        self.analysis
                            .classifications
                            .get(index)
                            .copied()
                            .unwrap_or(LocalClassification::Real),
                        LocalClassification::PhiLike
                            | LocalClassification::ReturnPhi
                            | LocalClassification::CallResultImmediate
                            | LocalClassification::AggregateOperand
                    )
            }
            Place::Deref(_) | Place::Capture(_) => false,
        }
    }

    fn try_emit_class_aggregate_field_copy_sets(
        &mut self,
        class: TypeDefId,
        type_arg_templates: &[TyTemplate],
        fields: &[Operand],
    ) -> bool {
        if !fields
            .iter()
            .any(|field| Self::field_copy_operand(field).is_some())
        {
            return false;
        }

        let ntypeargs =
            u16::try_from(type_arg_templates.len()).expect("type_arg_templates count fits in u16");
        for template in type_arg_templates {
            unwrap_infallible(self.load_type(template));
        }
        self.alloc_instance_of(class, ntypeargs);

        let mut field_idx = 0usize;
        while field_idx < fields.len() {
            let Some((base, source_field)) = Self::field_copy_operand(&fields[field_idx]) else {
                let name = self.class_field_name(class, field_idx);
                self.emit_operand_pull(&fields[field_idx]);
                unwrap_infallible(self.init_field(field_idx, &name));
                field_idx += 1;
                continue;
            };

            if self.place_mentions_stack_carried_local(base)
                || self.target.place_is_tuple(self.body, base)
            {
                let name = self.class_field_name(class, field_idx);
                self.emit_operand_pull(&fields[field_idx]);
                unwrap_infallible(self.init_field(field_idx, &name));
                field_idx += 1;
                continue;
            }

            let mut copies = vec![FieldCopy {
                source: source_field,
                dest: field_idx,
            }];
            let mut display_fields = vec![format!(".{}", self.class_field_name(class, field_idx))];
            field_idx += 1;

            while field_idx < fields.len() {
                let Some((next_base, next_source_field)) =
                    Self::field_copy_operand(&fields[field_idx])
                else {
                    break;
                };
                if next_base != base || self.place_mentions_stack_carried_local(next_base) {
                    break;
                }
                copies.push(FieldCopy {
                    source: next_source_field,
                    dest: field_idx,
                });
                display_fields.push(format!(".{}", self.class_field_name(class, field_idx)));
                field_idx += 1;
            }

            unwrap_infallible(pull_semantics::walk_place_pull(self, base));
            self.emit_init_spread(copies, &display_fields);
        }

        true
    }

    fn emit_rvalue_pull(
        &mut self,
        rvalue: &Rvalue,
        dest_ty: Option<&baml_compiler2_mir::RuntimeTy>,
    ) {
        if let Rvalue::MakeClosure {
            lambda_idx,
            captures,
            type_arg_templates,
        } = rvalue
        {
            for template in type_arg_templates {
                unwrap_infallible(self.load_type(template));
            }
            for capture in captures {
                self.emit_operand_pull(capture);
            }
            unwrap_infallible(self.make_closure_with_type_args(
                *lambda_idx,
                captures.len(),
                type_arg_templates.len(),
            ));
            return;
        }
        if let Rvalue::Aggregate {
            kind:
                baml_compiler2_mir::AggregateKind::Class {
                    class,
                    type_arg_templates,
                    ..
                },
            fields,
        } = rvalue
        {
            if self.try_emit_class_aggregate_init_instance(*class, type_arg_templates, fields) {
                return;
            }
            if self.try_emit_class_aggregate_field_copy_sets(*class, type_arg_templates, fields) {
                return;
            }
        }
        if let Rvalue::MakeBoundMethod {
            func,
            receiver,
            frame,
        } = rvalue
        {
            let (function, func_name) = self
                .target
                .function_slot(*func, "MakeBoundMethod: global not found");
            let inst = match frame {
                baml_compiler2_mir::BoundFrame::Receiver => {
                    self.emit_operand_pull(receiver);
                    self.emit(Instruction::MakeBoundMethod(function))
                }
                baml_compiler2_mir::BoundFrame::Explicit(type_arg_templates) => {
                    for template in type_arg_templates {
                        let anchored = self.target.anchor_template(template);
                        let const_idx = self.add_constant(ConstValue::Type(anchored));
                        let inst = self.emit(Instruction::LoadType(const_idx));
                        self.set_operand(
                            inst,
                            OperandMeta::Const(self.target.spell_template(template)),
                        );
                    }
                    self.emit_operand_pull(receiver);
                    self.emit(Instruction::MakeGenericBoundMethod {
                        function,
                        ntypeargs: u16::try_from(type_arg_templates.len())
                            .expect("ntypeargs fits in u16"),
                    })
                }
            };
            self.set_operand(inst, OperandMeta::Global(func_name));
            return;
        }
        if let Rvalue::MakeVirtualBoundMethod {
            iface,
            method,
            receiver,
            type_args,
        } = rvalue
        {
            self.emit_operand_pull(receiver);
            for template in type_args {
                let anchored = self.target.anchor_template(template);
                let const_idx = self.add_constant(ConstValue::Type(anchored));
                let inst = self.emit(Instruction::LoadType(const_idx));
                self.set_operand(
                    inst,
                    OperandMeta::Const(self.target.spell_template(template)),
                );
            }
            let raw_iface = iface.to_template();
            let iface_template = self.target.anchor_template(&raw_iface);
            let iface_const = self.add_constant(ConstValue::Type(iface_template));
            let inst = self.emit(Instruction::LoadType(iface_const));
            self.set_operand(
                inst,
                OperandMeta::Const(self.target.spell_template(&raw_iface)),
            );
            self.emit_constant(&Constant::String(method.clone()));
            let inst = self.emit(Instruction::MakeVirtualBoundMethod {
                ntypeargs: u16::try_from(type_args.len()).expect("ntypeargs fits in u16"),
            });
            self.set_operand(inst, OperandMeta::Callable(method.clone()));
            return;
        }
        if let Rvalue::MakeVirtualFunction {
            self_ty,
            iface,
            method,
            type_args,
        } = rvalue
        {
            let self_template = self.target.anchor_template(self_ty);
            let self_const = self.add_constant(ConstValue::Type(self_template));
            let inst = self.emit(Instruction::LoadType(self_const));
            self.set_operand(
                inst,
                OperandMeta::Const(self.target.spell_template(self_ty)),
            );
            for arg in type_args {
                self.emit_operand_pull(arg);
            }
            let raw_iface = iface.to_template();
            let iface_template = self.target.anchor_template(&raw_iface);
            let iface_const = self.add_constant(ConstValue::Type(iface_template));
            let inst = self.emit(Instruction::LoadType(iface_const));
            self.set_operand(
                inst,
                OperandMeta::Const(self.target.spell_template(&raw_iface)),
            );
            self.emit_constant(&Constant::String(method.clone()));
            let inst = self.emit(Instruction::MakeVirtualFunction {
                ntypeargs: u16::try_from(type_args.len()).expect("ntypeargs fits in u16"),
            });
            self.set_operand(inst, OperandMeta::Callable(method.clone()));
            return;
        }
        if let Rvalue::VirtualFieldAccess {
            iface,
            receiver,
            field_index,
            field,
        } = rvalue
        {
            self.emit_operand_pull(receiver);
            let raw_iface = iface.to_template();
            let iface_template = self.target.anchor_template(&raw_iface);
            let iface_const = self.add_constant(ConstValue::Type(iface_template));
            let inst = self.emit(Instruction::LoadType(iface_const));
            self.set_operand(
                inst,
                OperandMeta::Const(self.target.spell_template(&raw_iface)),
            );
            let inst = self.emit(Instruction::VirtualLoadField(*field_index as usize));
            self.set_operand(inst, OperandMeta::Field(field.to_string()));
            return;
        }
        if let Rvalue::Heap { op, args } = rvalue {
            let call_span = self.current_debug_span;
            let Some((kind, native_key)) =
                baml_bcu::mir::legacy_vm_bridge::inline_op_legacy_vm_builtin(*op)
            else {
                let msg_obj = self.mint_object(Object::String(
                    format!("heap op `{}` requires the native bex2 runtime", op.name()).into(),
                ));
                let msg = self.add_constant(ConstValue::Object(ObjectIndex::from_raw(msg_obj)));
                self.emit(Instruction::LoadConst(msg));
                self.emit(Instruction::Throw);
                return;
            };
            let inferred_type_args = self.inferred_heap_op_type_args(op.name(), args, dest_ty);
            self.emit_heap_op_call(
                op.name(),
                kind,
                native_key,
                op.value_arity(),
                &[],
                &inferred_type_args,
                args,
                None,
                call_span,
            );
            return;
        }
        unwrap_infallible(pull_semantics::walk_rvalue_pull(self, rvalue));
    }

    fn runtime_ty_to_template(&self, ty: &baml_compiler2_mir::RuntimeTy) -> TyTemplate {
        use baml_compiler2_mir::RuntimeTy;
        match ty {
            RuntimeTy::Null => TyTemplate::Null,
            RuntimeTy::Bool => TyTemplate::Bool,
            RuntimeTy::Int => TyTemplate::Int,
            RuntimeTy::Float => TyTemplate::Float,
            RuntimeTy::String => TyTemplate::String,
            RuntimeTy::Uint8Array => TyTemplate::Uint8Array,
            RuntimeTy::Bigint => TyTemplate::Bigint,
            RuntimeTy::Literal(lit, freshness) => TyTemplate::Literal(lit.clone(), *freshness),
            RuntimeTy::Class(id, args) => TyTemplate::Class(
                *id,
                args.iter()
                    .map(|a| self.runtime_ty_to_template(a))
                    .collect(),
            ),
            RuntimeTy::Enum(id) => TyTemplate::Enum(*id),
            RuntimeTy::EnumVariant(id, v) => TyTemplate::EnumVariant(*id, v.clone()),
            RuntimeTy::Interface(id, args, assoc) => TyTemplate::Interface(
                *id,
                args.iter()
                    .map(|a| self.runtime_ty_to_template(a))
                    .collect(),
                assoc
                    .iter()
                    .map(|(n, t)| (n.clone(), self.runtime_ty_to_template(t)))
                    .collect(),
            ),
            RuntimeTy::List(inner) => {
                TyTemplate::List(Box::new(self.runtime_ty_to_template(inner)))
            }
            RuntimeTy::Map { key, value } => TyTemplate::Map {
                key: Box::new(self.runtime_ty_to_template(key)),
                value: Box::new(self.runtime_ty_to_template(value)),
            },
            RuntimeTy::Tuple(elems) => TyTemplate::Tuple(
                elems
                    .iter()
                    .map(|e| self.runtime_ty_to_template(e))
                    .collect(),
            ),
            RuntimeTy::Union(members) => TyTemplate::Union(
                members
                    .iter()
                    .map(|m| self.runtime_ty_to_template(m))
                    .collect(),
            ),
            RuntimeTy::Function {
                params,
                ret,
                throws,
            } => TyTemplate::Function {
                params: params
                    .iter()
                    .map(|p| baml_type::TyTemplateFunctionParamTy {
                        name: p.name.clone(),
                        ty: self.runtime_ty_to_template(&p.ty),
                        mode: p.mode,
                    })
                    .collect(),
                ret: Box::new(self.runtime_ty_to_template(ret)),
                throws: Box::new(self.runtime_ty_to_template(throws)),
            },
            RuntimeTy::Future(ok, err) => TyTemplate::Future(
                Box::new(self.runtime_ty_to_template(ok)),
                Box::new(self.runtime_ty_to_template(err)),
            ),
            RuntimeTy::TypeAlias(id) => TyTemplate::TypeAlias(*id),
            RuntimeTy::Type => TyTemplate::Type,
            RuntimeTy::Resource => TyTemplate::Resource,
            RuntimeTy::PromptAst => TyTemplate::PromptAst,
            RuntimeTy::Never => TyTemplate::Never,
            RuntimeTy::TypeVar(p) if !p.is_scoped() => self
                .type_param_names
                .iter()
                .position(|n| n.as_str() == p.name().as_str())
                .and_then(|idx| u32::try_from(idx).ok())
                .map_or(TyTemplate::Unknown, TyTemplate::TypeArgRef),
            RuntimeTy::TypeVar(_)
            | RuntimeTy::AssociatedTypeProjection { .. }
            | RuntimeTy::Unknown => TyTemplate::Unknown,
        }
    }

    fn operand_runtime_ty(&self, operand: &Operand) -> Option<&baml_compiler2_mir::RuntimeTy> {
        match operand {
            Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local)) => {
                self.body.locals.get(local.0).map(|decl| &decl.ty)
            }
            _ => None,
        }
    }

    fn inferred_heap_op_type_args(
        &self,
        op_name: &str,
        args: &[Operand],
        dest_ty: Option<&baml_compiler2_mir::RuntimeTy>,
    ) -> Vec<TyTemplate> {
        use baml_compiler2_mir::RuntimeTy;
        match op_name {
            "array_concat" | "array_reverse" | "array_slice" | "array_splice" => {
                let elem = dest_ty
                    .and_then(|ty| match ty {
                        RuntimeTy::List(inner) => Some(inner.as_ref()),
                        _ => None,
                    })
                    .or_else(|| {
                        args.first()
                            .and_then(|arg| self.operand_runtime_ty(arg))
                            .and_then(|ty| match ty {
                                RuntimeTy::List(inner) => Some(inner.as_ref()),
                                _ => None,
                            })
                    });
                elem.map(|ty| vec![self.runtime_ty_to_template(ty)])
                    .unwrap_or_default()
            }
            "array_filled" => {
                let elem = dest_ty
                    .and_then(|ty| match ty {
                        RuntimeTy::List(inner) => Some(inner.as_ref()),
                        _ => None,
                    })
                    .or_else(|| args.get(1).and_then(|arg| self.operand_runtime_ty(arg)));
                elem.map(|ty| vec![self.runtime_ty_to_template(ty)])
                    .unwrap_or_default()
            }
            "map_entries" | "map_entry_at" => args
                .first()
                .and_then(|arg| self.operand_runtime_ty(arg))
                .and_then(|ty| match ty {
                    RuntimeTy::Map { key, value } => Some(vec![
                        self.runtime_ty_to_template(key),
                        self.runtime_ty_to_template(value),
                    ]),
                    _ => None,
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_heap_op_call(
        &mut self,
        op_name: &'static str,
        kind: baml_bcu::mir::BuiltinKind,
        native_key: &'static str,
        arity: usize,
        type_args: &[Operand],
        inferred_type_args: &[TyTemplate],
        args: &[Operand],
        destination: Option<&Place>,
        call_span: Option<baml_base::Span>,
    ) -> usize {
        debug_assert_eq!(
            args.len(),
            arity,
            "heap op `{op_name}` expects {arity} value args, got {}",
            args.len(),
        );
        for arg in args {
            self.emit_operand_pull(arg);
        }
        let type_arg_count = if !type_args.is_empty() {
            for ty_arg in type_args {
                self.emit_operand_pull(ty_arg);
            }
            type_args.len()
        } else {
            for template in inferred_type_args {
                unwrap_infallible(self.load_type(template));
            }
            inferred_type_args.len()
        };
        let expected_sys_op = (kind == baml_bcu::mir::BuiltinKind::Io).then(|| {
            bex_vm_types::sys_op_for_path(native_key)
                .unwrap_or_else(|| panic!("unknown sys_op path: {native_key}"))
        });
        let sys_op_return = if expected_sys_op.is_some() {
            let dest_ty = destination
                .and_then(|place| match place {
                    Place::Local(local) => self.body.locals.get(local.0).map(|decl| &decl.ty),
                    _ => None,
                })
                .map(
                    |runtime_ty| match RealizedTy::try_from(runtime_ty.clone()) {
                        Ok(realized) => {
                            let raw = TyTemplate::from(realized);
                            (
                                self.target.anchor_template(&raw),
                                self.target.spell_template(&raw),
                            )
                        }
                        Err(_) => (bex_vm_types::TyTemplate::Unknown, "unknown".to_string()),
                    },
                );
            Some(dest_ty.unwrap_or((bex_vm_types::TyTemplate::Null, "null".to_string())))
        } else {
            None
        };
        let existing = self
            .objects
            .iter()
            .position(|o| match o {
                Object::Function(f) => match (&f.kind, expected_sys_op, &sys_op_return) {
                    (FunctionKind::SysOp(s), Some(exp), Some((ret_ty, _))) => {
                        *s == exp && f.arity == arity && f.return_type == *ret_ty
                    }
                    (FunctionKind::NativeUnresolved, None, None) => {
                        f.native_key.as_deref() == Some(native_key) && f.arity == arity
                    }
                    _ => false,
                },
                _ => false,
            })
            .map(|local| self.objects_base + local);
        let pool_idx = match existing {
            Some(idx) => idx,
            None => {
                let identity = bex_vm_types::types::FunctionIdentity::Declared(
                    bex_vm_types::types::FnPath::Free(bex_vm_types::types::LocalName::new(
                        Vec::new(),
                        baml_base::Name::new(native_key),
                    )),
                );
                let mut func = crate::builtin_emit_function(kind, identity, native_key, arity)
                    .unwrap_or_else(|| panic!("non-callable heap op builtin `{native_key}`"));
                if let Some((ret_ty, display_ret_ty)) = sys_op_return {
                    func.return_type = ret_ty;
                    func.display_return_type = display_ret_ty;
                }
                self.mint_object(Object::Function(Box::new(func)))
            }
        };
        let const_idx = self.add_constant(ConstValue::Object(ObjectIndex::from_raw(pool_idx)));
        let load_inst = self.emit(Instruction::LoadConst(const_idx));
        self.set_operand(load_inst, OperandMeta::Callable(native_key.to_string()));
        if type_arg_count > 0 {
            let ntypeargs =
                u16::try_from(type_arg_count).expect("heap op type_args count fits in u16");
            self.emit(Instruction::MakeGenericFunctionFromValue { ntypeargs });
        }
        self.set_debug_span(call_span, false);
        let inst = self.emit(Instruction::CallIndirect);
        self.record_call_layout(inst, &baml_type::CallLayout(vec![None; arity]));
        self.set_operand(inst, OperandMeta::Callable(native_key.to_string()));
        inst
    }

    fn emit_pooled_function_value(
        &mut self,
        func: FuncId,
        type_args: &[baml_compiler2_mir::RealizedTy],
    ) {
        let (gidx, name_str) = self.target.function_slot(func, "undefined function");
        let anchored_args: Box<[bex_vm_types::RealizedTy]> = type_args
            .iter()
            .map(|ty| self.target.anchor_realized(ty))
            .collect();
        let existing = self
            .objects
            .iter()
            .position(|o| {
                matches!(o, Object::GenericFunction(gf)
                if gf.function == gidx && gf.type_args == anchored_args)
            })
            .map(|local| self.objects_base + local);
        let pool_idx = match existing {
            Some(idx) => idx,
            None => self.mint_object(Object::GenericFunction(bex_vm_types::GenericFunction {
                function: gidx,
                type_args: anchored_args,
                runtime_package: bex_vm_types::HeapPtr::null(),
            })),
        };
        let const_idx = self.add_constant(ConstValue::Object(ObjectIndex::from_raw(pool_idx)));
        let inst = self.emit(Instruction::LoadConst(const_idx));
        let meta = if type_args.is_empty() {
            name_str
        } else {
            format!("{name_str}<...>")
        };
        self.set_operand(inst, OperandMeta::Const(meta));
    }

    fn emit_constant(&mut self, constant: &Constant) {
        match constant {
            Constant::Int(v) => {
                let idx = self.add_constant(ConstValue::Int(*v));
                let inst = self.emit(Instruction::LoadConst(idx));
                self.set_operand(inst, OperandMeta::Const(v.to_string()));
            }
            Constant::Bigint(v) => {
                let operand_str = format!("{v}n");
                let obj_idx = self.mint_object(Object::Bigint(std::sync::Arc::new(v.clone())));
                let const_idx =
                    self.add_constant(ConstValue::Object(ObjectIndex::from_raw(obj_idx)));
                let inst = self.emit(Instruction::LoadConst(const_idx));
                self.set_operand(inst, OperandMeta::Const(operand_str));
            }
            Constant::Float(v) => {
                let idx = self.add_constant(ConstValue::Float(FloatBits::new(*v)));
                let inst = self.emit(Instruction::LoadConst(idx));
                self.set_operand(inst, OperandMeta::Const(bex_vm_types::format_float(*v)));
            }
            Constant::String(s) => {
                let display = Self::display_string_operand(s);
                let obj_idx = self.string_object(s);
                let idx = self.add_constant(ConstValue::Object(ObjectIndex::from_raw(obj_idx)));
                let inst = self.emit(Instruction::LoadConst(idx));
                self.set_operand(inst, OperandMeta::Const(display));
            }
            Constant::Bool(v) => {
                let idx = self.add_constant(ConstValue::Bool(*v));
                let inst = self.emit(Instruction::LoadConst(idx));
                self.set_operand(inst, OperandMeta::Const(v.to_string()));
            }
            Constant::Null => {
                let idx = self.add_constant(ConstValue::Null);
                let inst = self.emit(Instruction::LoadConst(idx));
                self.set_operand(inst, OperandMeta::Const("null".to_string()));
            }
            Constant::OmittedArg => {
                let idx = self.add_constant(ConstValue::OmittedArg);
                let inst = self.emit(Instruction::LoadConst(idx));
                self.set_operand(inst, OperandMeta::Const("<omitted>".to_string()));
            }
            Constant::Function(func) => {
                self.emit_pooled_function_value(*func, &[]);
            }
            Constant::GlobalItem(binding) => {
                let (slot, name_str) = self.target.global_slot(*binding);
                let inst = self.emit(Instruction::LoadGlobal(slot));
                self.set_operand(inst, OperandMeta::Global(name_str));
            }
            Constant::GlobalInitializer(_) => {
                unreachable!("an initializer is only ever a callee, never a value")
            }
            Constant::GenericFunction { func, type_args } => {
                self.emit_pooled_function_value(*func, type_args);
            }
            Constant::EnumVariant { enum_ref, index } => {
                let (enum_obj_idx, enum_name_str) = self.target.enum_object(*enum_ref);
                let variant = usize::try_from(*index).expect("u32 fits usize");
                let variant_str = self.target.enum_variant_name(*enum_ref, *index);

                let inst = self.emit(Instruction::LoadVariant {
                    enum_obj: enum_obj_idx,
                    variant,
                });
                self.set_operand(
                    inst,
                    OperandMeta::Const(format!("{enum_name_str}.{variant_str}")),
                );
            }
        }
    }

    fn emit_store_place(&mut self, place: &Place) {
        match place {
            Place::Local(local) => {
                let classification = self.analysis.classifications[local];
                match pull_semantics::local_store_behavior(classification) {
                    LocalStoreBehavior::StoreSlot => {
                        debug_assert!(
                            !self.captured_locals.contains(local),
                            "bare store to captured {local}"
                        );
                        self.emit_store_var(self.local_slots[local]);
                    }
                    LocalStoreBehavior::KeepOnStack => {
                    }
                    LocalStoreBehavior::PopValue => {
                        self.emit(Instruction::Pop(1));
                    }
                }
            }
            Place::Deref(CellId::Local(local)) => {
                debug_assert!(
                    self.captured_locals.contains(local),
                    "deref of uncaptured {local}"
                );
                self.emit(Instruction::StoreDeref(self.local_slots[local]));
            }
            Place::Deref(CellId::Capture(idx)) => {
                self.emit(Instruction::StoreCapture(*idx));
            }
            Place::Capture(_) => unreachable!("a bare capture is a pointer nothing stores to"),
            Place::Field { .. } | Place::Index { .. } => {
                unreachable!(
                    "Field/Index stores are handled in emit_statement, not emit_store_place"
                );
            }
        }
    }

    fn is_type_template(&mut self, ty_template: &TyTemplate) {
        let emit_true = |this: &mut Self| {
            this.emit(Instruction::Pop(1));
            let idx = this.add_constant(ConstValue::Bool(true));
            let inst = this.emit(Instruction::LoadConst(idx));
            this.set_operand(inst, OperandMeta::Const("true".to_string()));
        };
        let emit_structural = |this: &mut Self, template: &TyTemplate| {
            let anchored = this.target.anchor_template(template);
            let c = this.add_constant(ConstValue::Type(anchored));
            let inst = this.emit(Instruction::IsType(c));
            this.set_operand(
                inst,
                OperandMeta::Const(this.target.spell_template(template)),
            );
        };
        match ty_template {
            TyTemplate::Class(..) => {
                unreachable!("a class test reaches the emitter as `TypeTest::Class`")
            }

            TyTemplate::List(..)
            | TyTemplate::Map { .. }
            | TyTemplate::Future(..)
            | TyTemplate::TypeArgRef(_)
            | TyTemplate::Interface(..)
            | TyTemplate::AssociatedTypeProjection { .. }
            | TyTemplate::Union(..)
            | TyTemplate::Tuple(..) => emit_structural(self, ty_template),

            TyTemplate::Function { .. } => emit_structural(self, ty_template),

            TyTemplate::Unknown => emit_true(self),

            TyTemplate::Literal(literal, _) => {
                let c = self.add_constant(ConstValue::Literal(literal.clone()));
                let inst = self.emit(Instruction::IsType(c));
                self.set_operand(inst, OperandMeta::Const(literal.to_string()));
            }

            other @ (TyTemplate::Int
            | TyTemplate::Bigint
            | TyTemplate::Float
            | TyTemplate::String
            | TyTemplate::Bool
            | TyTemplate::Null
            | TyTemplate::Uint8Array
            | TyTemplate::Enum(..)
            | TyTemplate::EnumVariant(..)
            | TyTemplate::Type
            | TyTemplate::Resource
            | TyTemplate::PromptAst
            | TyTemplate::TypeAlias(..)
            | TyTemplate::Never) => {
                let realized = <&RealizedTy>::try_from(other)
                    .expect("exhaustive realized-leaf template classification");
                if let RealizedTy::TypeAlias(_) = realized {
                    emit_structural(self, other);
                } else if let RealizedTy::Enum(_) = realized {
                    unreachable!("an enum test reaches the emitter as `TypeTest::Enum`")
                } else if let Some(tag) = realized_type_tag(realized) {
                    let c = self.add_constant(ConstValue::Int(tag));
                    let inst = self.emit(Instruction::IsType(c));
                    self.set_operand(
                        inst,
                        OperandMeta::Const(self.target.spell_realized(realized)),
                    );
                } else {
                    emit_structural(self, other);
                }
            }
        }
    }

    fn emit_narrow_bind(&mut self, test: &TypeTest, destination: Local, in_place: bool) {
        if matches!(test, TypeTest::Template(TyTemplate::Unknown)) {
            self.emit(Instruction::StoreVar(self.local_slots[&destination]));
            let always = self.add_constant(ConstValue::Bool(true));
            let inst = self.emit(Instruction::LoadConst(always));
            self.set_operand(inst, OperandMeta::Const("true".to_string()));
            return;
        }
        unwrap_infallible(PullSink::is_type(self, test));
        let last = self
            .bytecode
            .instructions
            .last_mut()
            .expect("is_type emits bytecode");
        if let Instruction::IsType(ty) = *last {
            debug_assert!(!self.captured_locals.contains(&destination));
            *last = Instruction::NarrowBind {
                ty,
                destination: self.local_slots[&destination],
            };
        } else {
            assert!(
                in_place,
                "a `narrow_bind` into another local needs a test that is one `is_type`: {test:?}"
            );
        }
    }

    fn emit_terminator(&mut self, block: baml_compiler2_mir::BlockId, term: &Terminator) {
        match term {
            Terminator::Goto { target } => {
                self.emit_jump_unless_fallthrough(*target);
            }

            Terminator::Branch {
                condition,
                then_block,
                else_block,
            } => {
                self.emit_operand_pull(condition);
                self.emit_branch(*then_block, *else_block);
            }

            Terminator::NarrowBind {
                source,
                test,
                destination,
                then_block,
                else_block,
            } => {
                self.emit_operand_pull(source);
                let in_place = matches!(
                    source,
                    Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local))
                        if local == destination
                );
                self.emit_narrow_bind(test, *destination, in_place);
                self.emit_branch(*then_block, *else_block);
            }

            Terminator::Switch {
                discriminant,
                arms,
                otherwise,
                exhaustive,
                arm_names,
            } => {
                let resolved: Vec<(SwitchKey, BlockId)> = arms
                    .iter()
                    .map(|(key, block)| (self.target.resolve_switch_key(*key), *block))
                    .collect();
                let name_map: std::collections::HashMap<SwitchKey, &str> = arm_names
                    .iter()
                    .map(|(key, name)| (self.target.resolve_switch_key(*key), name.as_str()))
                    .collect();

                match analyze_switch(&resolved) {
                    SwitchStrategy::Table => {
                        self.emit_switch_table(discriminant, &resolved, *otherwise, &name_map);
                    }
                    strategy @ (SwitchStrategy::JumpTable { .. } | SwitchStrategy::IfElseChain) => {
                        let int_arms: Vec<(i64, BlockId)> = resolved
                            .iter()
                            .map(|(key, block)| (kind_value(*key), *block))
                            .collect();
                        let int_names: std::collections::HashMap<i64, &str> = name_map
                            .iter()
                            .map(|(key, name)| (kind_value(*key), *name))
                            .collect();
                        match strategy {
                            SwitchStrategy::JumpTable { min, max } => self.emit_switch_jump_table(
                                discriminant,
                                &int_arms,
                                *otherwise,
                                min,
                                max,
                                &int_names,
                            ),
                            SwitchStrategy::IfElseChain => self.emit_switch_if_else(
                                discriminant,
                                &int_arms,
                                *otherwise,
                                *exhaustive,
                                &int_names,
                            ),
                            SwitchStrategy::Table => unreachable!("matched above"),
                        }
                    }
                }
            }

            Terminator::Return => {
                unwrap_infallible(pull_semantics::walk_return_value(self));
                self.terminator_pc = Some(self.emit(Instruction::Return));
            }

            Terminator::Call {
                has_trace,
                callee,
                args,
                ntypeargs,

                destination,
                target,
                unwind: _,
            } => {
                let ntypeargs = u16::try_from(*ntypeargs)
                    .unwrap_or_else(|_| unreachable!("a call's type-argument count fits in u16"));
                let call_span = self.current_debug_span;
                if let Operand::Constant(Constant::GlobalInitializer(init_id)) = callee {
                    let (slot, helper_name) = self.target.global_initializer_call(*init_id);
                    let inst = self.emit(Instruction::Call {
                        callee: slot,
                        ntypeargs,
                    });
                    self.terminator_pc = Some(inst);
                    self.set_operand(inst, OperandMeta::Callable(helper_name));
                    self.emit_store_place(destination);
                    self.emit_jump_unless_fallthrough(*target);
                    return;
                }
                let callee_func_id = match callee {
                    Operand::Constant(Constant::Function(func)) => Some(*func),
                    _ => None,
                };
                let global_callee_info =
                    callee_func_id.and_then(|func| self.target.try_function_slot(func));

                if is_io_call(self.target, term) {
                    let Some((global_callee, func_name)) = global_callee_info else {
                        panic!("an I/O function called directly has a global: {callee:?}")
                    };
                    unwrap_infallible(pull_semantics::walk_call_direct_args(self, args));
                    let inst = self.emit(Instruction::SysOp(global_callee));
                    self.terminator_pc = Some(inst);
                    self.set_operand(inst, OperandMeta::Callable(func_name));
                    self.emit_store_place(destination);
                    self.emit_jump_unless_fallthrough(*target);
                    return;
                }

                if let Some((global_callee, func_name)) = global_callee_info {
                    unwrap_infallible(pull_semantics::walk_call_direct_args(self, args));
                    if *has_trace {
                        self.emit(Instruction::SetCallTrace);
                    }

                    let hooked =
                        callee_func_id.is_some_and(|func| self.target.is_hooked_function(func));
                    let thread_local = self
                        .escape
                        .as_ref()
                        .is_some_and(|facts| facts.calls_thread_local_twin(block));
                    let instruction = if hooked {
                        Instruction::CallHooked {
                            callee: global_callee,
                            ntypeargs,
                        }
                    } else if !*has_trace
                        && ntypeargs == 0
                        && args.len() == 2
                        && callee_func_id.is_some_and(|func| self.target.is_equals_driver(func))
                    {
                        Instruction::CallEquals(global_callee)
                    } else if thread_local {
                        Instruction::CallLocal {
                            callee: global_callee,
                            ntypeargs,
                        }
                    } else {
                        Instruction::Call {
                            callee: global_callee,
                            ntypeargs,
                        }
                    };
                    self.set_debug_span(call_span, false);
                    let inst = self.emit(instruction);
                    self.terminator_pc = Some(inst);
                    self.set_operand(inst, OperandMeta::Callable(func_name));
                    self.emit_store_place(destination);
                    self.emit_jump_unless_fallthrough(*target);
                } else {
                    unwrap_infallible(pull_semantics::walk_call_indirect_operands(
                        self, callee, args, *has_trace,
                    ));
                    if *has_trace {
                        self.emit(Instruction::SetCallTrace);
                    }
                    self.set_debug_span(call_span, false);
                    let inst = self.emit(Instruction::CallIndirect);
                    self.terminator_pc = Some(inst);
                    self.emit_store_place(destination);
                    self.emit_jump_unless_fallthrough(*target);
                }
            }

            Terminator::CallValue {
                has_trace,
                layout,
                callee,
                args,
                destination,
                target,
                unwind: _,
            } => {
                let call_span = self.current_debug_span;
                unwrap_infallible(pull_semantics::walk_call_indirect_operands(
                    self, callee, args, *has_trace,
                ));
                if *has_trace {
                    self.emit(Instruction::SetCallTrace);
                }
                self.set_debug_span(call_span, false);
                let inst = self.emit(Instruction::CallIndirect);
                self.terminator_pc = Some(inst);
                self.record_call_layout(inst, layout);
                self.emit_store_place(destination);
                self.emit_jump_unless_fallthrough(*target);
            }

            Terminator::VirtualCall {
                has_trace,
                layout,
                iface,
                method,
                args,
                ntypeargs,
                self_arg,
                destination,
                target,
                unwind: _,
            } => {
                let value_args = &args[..args.len() - usize::from(*has_trace)];
                unwrap_infallible(pull_semantics::walk_call_direct_args(self, value_args));
                let dispatch_iface =
                    TyTemplate::interface(iface.name, iface.generics.clone(), Box::default());
                let iface_template = self.target.anchor_template(&dispatch_iface);
                let iface_const = self.add_constant(ConstValue::Type(iface_template));
                let inst = self.emit(Instruction::LoadType(iface_const));
                self.set_operand(
                    inst,
                    OperandMeta::Const(self.target.spell_template(&dispatch_iface)),
                );
                self.emit_constant(&Constant::String(method.clone()));
                if *has_trace {
                    self.emit_operand_pull(args.last().expect("trace attachment"));
                    self.emit(Instruction::SetCallTrace);
                }

                let nargs = value_args.len() - ntypeargs;
                let nargs = u16::try_from(nargs)
                    .unwrap_or_else(|_| unreachable!("a call's argument count fits in u16"));
                let ntypeargs = u16::try_from(*ntypeargs)
                    .unwrap_or_else(|_| unreachable!("a call's type-argument count fits in u16"));
                let self_arg = u16::try_from(*self_arg).unwrap_or_else(|_| {
                    unreachable!("a virtual call's dispatch index fits in u16")
                });
                let instruction = Instruction::VirtualCall {
                    nargs,
                    ntypeargs,
                    self_arg,
                };
                let inst = self.emit(instruction);
                self.terminator_pc = Some(inst);
                self.record_call_layout(inst, layout);
                self.set_operand(inst, OperandMeta::Callable(method.clone()));
                self.emit_store_place(destination);
                self.emit_jump_unless_fallthrough(*target);
            }

            Terminator::Unreachable => {
                self.terminator_pc = Some(self.emit(Instruction::Unreachable));
            }

            Terminator::Spawn {
                plan,
                future,
                resume,
            } => {
                let spawn_span = self.current_debug_span;
                self.emit_operand_pull(plan);
                self.restore_debug_span(spawn_span);
                self.terminator_pc = Some(self.emit(Instruction::Spawn));
                self.emit_store_place(future);
                self.emit_jump_unless_fallthrough(*resume);
            }

            Terminator::Await {
                future,
                destination,
                target,
                unwind: _,
            } => {
                let await_span = self.current_debug_span;
                unwrap_infallible(pull_semantics::walk_await_future(self, future));
                self.restore_debug_span(await_span);
                self.terminator_pc = Some(self.emit(Instruction::Await));

                self.emit_store_place(destination);
                self.emit_jump_unless_fallthrough(*target);
            }

            Terminator::Throw { value } => {
                let throw_span = self.current_debug_span;
                self.emit_operand_pull(value);
                self.restore_debug_span(throw_span);
                self.terminator_pc = Some(self.emit(Instruction::Throw));
            }
            Terminator::Rethrow { value, context } => {
                let throw_span = self.current_debug_span;
                self.emit_operand_pull(value);
                self.emit_operand_pull(context);
                self.restore_debug_span(throw_span);
                self.terminator_pc = Some(self.emit(Instruction::Rethrow));
            }
            Terminator::HeapCall {
                op,
                type_args,
                args,
                destination,
                target,
                unwind: _,
            } => {
                let call_span = self.current_debug_span;
                let Some((kind, native_key)) =
                    baml_bcu::mir::legacy_vm_bridge::call_op_legacy_vm_builtin(*op)
                else {
                    let msg_obj = self.mint_object(Object::String(
                        format!("heap op `{}` requires the native bex2 runtime", op.name()).into(),
                    ));
                    let msg = self.add_constant(ConstValue::Object(ObjectIndex::from_raw(msg_obj)));
                    self.emit(Instruction::LoadConst(msg));
                    self.terminator_pc = Some(self.emit(Instruction::Throw));
                    return;
                };
                let dest_ty = match destination {
                    Place::Local(local) => {
                        self.body.locals.get(local.0).map(|decl| decl.ty.clone())
                    }
                    _ => None,
                };
                let inferred_type_args = if type_args.is_empty() {
                    self.inferred_heap_op_type_args(op.name(), args, dest_ty.as_ref())
                } else {
                    Vec::new()
                };
                let inst = self.emit_heap_op_call(
                    op.name(),
                    kind,
                    native_key,
                    op.value_arity(),
                    type_args,
                    &inferred_type_args,
                    args,
                    Some(destination),
                    call_span,
                );
                self.terminator_pc = Some(inst);
                self.emit_store_place(destination);
                self.emit_jump_unless_fallthrough(*target);
            }
        }
    }

    fn patch_jumps(&mut self) {
        for (instruction_idx, target) in self.pending_jumps.clone() {
            let target_pc = self.resolve_pending_target_pc(target);
            self.patch_jump_to(instruction_idx, target_pc);
        }
    }

    fn resolve_pending_target_pc(&self, target: PendingJumpTarget) -> usize {
        match target {
            PendingJumpTarget::Block(target_block) => {
                *self.block_addresses.get(&target_block).unwrap_or_else(|| {
                    panic!(
                        "missing block address for jump target {target_block:?}; target may have been skipped without redirect resolution"
                    )
                })
            }
            PendingJumpTarget::Trap => self.trap_pc.unwrap_or_else(|| {
                panic!("missing trap PC for dead-unreachable jump target")
            }),
        }
    }

    #[allow(clippy::cast_possible_wrap)]
    fn patch_jump_to(&mut self, instruction_idx: usize, destination: usize) {
        let offset = destination as isize - instruction_idx as isize;
        match self.bytecode.instructions[instruction_idx] {
            Instruction::Jump(_) => {
                self.bytecode.instructions[instruction_idx] = Instruction::Jump(offset);
            }
            Instruction::PopJumpIfFalse(_) => {
                self.bytecode.instructions[instruction_idx] = Instruction::PopJumpIfFalse(offset);
            }
            Instruction::JumpIfFalse(_) => {
                self.bytecode.instructions[instruction_idx] = Instruction::JumpIfFalse(offset);
            }
            Instruction::PopJumpIfTrue(_) => {
                self.bytecode.instructions[instruction_idx] = Instruction::PopJumpIfTrue(offset);
            }
            Instruction::JumpIfLocalsCmp { cmp, a, b, .. } => {
                self.bytecode.instructions[instruction_idx] =
                    Instruction::JumpIfLocalsCmp { cmp, a, b, offset };
            }
            Instruction::JumpIfLocalConstCmp {
                cmp, a, constant, ..
            } => {
                self.bytecode.instructions[instruction_idx] = Instruction::JumpIfLocalConstCmp {
                    cmp,
                    a,
                    constant,
                    offset,
                };
            }
            _ => panic!("expected jump instruction at index {instruction_idx}"),
        }
    }

    #[allow(clippy::cast_possible_wrap)]
    fn patch_jump_tables(&mut self) {
        for pending in std::mem::take(&mut self.pending_jump_tables) {
            let jump_table_pc = pending.jump_table_pc;
            let mut table = pending.table;

            for (value, target) in &pending.arms {
                let target_pc = self.resolve_pending_target_pc(*target);
                let offset = target_pc as isize - jump_table_pc as isize;
                table.set(*value, offset);
            }

            let otherwise_pc = self.resolve_pending_target_pc(pending.otherwise);
            let default_offset = otherwise_pc as isize - jump_table_pc as isize;

            table.default = default_offset;

            self.bytecode.instructions[jump_table_pc] = Instruction::JumpTable(pending.table_idx);

            self.bytecode.jump_tables.push(table);
        }
    }

    fn build_exception_table(&mut self, mir: &MirFunctionBody) {
        use bex_vm_types::bytecode::{ExceptionTableEntry, HandlerContextEntry};

        let mut protected: Vec<(usize, usize, BlockId)> = Vec::new();
        let mut handling: Vec<(usize, usize, BlockId)> = Vec::new();
        for block in &mir.blocks {
            let (Some(&start), Some(&end)) = (
                self.block_addresses.get(&block.id),
                self.block_end_addresses.get(&block.id),
            ) else {
                continue;
            };
            if start >= end {
                continue;
            }
            if let Some(handler) = block.unwind {
                protected.push((start, end, handler));
            }
            if let Some(handler) = block.handling {
                handling.push((start, end, handler));
            }
        }
        protected.sort_unstable_by_key(|&(start, end, _)| (start, end));
        let mut coalesced: Vec<(usize, usize, BlockId)> = Vec::new();
        for (start, end, handler) in protected {
            match coalesced.last_mut() {
                Some(last) if last.2 == handler && start <= last.1 => last.1 = last.1.max(end),
                _ => coalesced.push((start, end, handler)),
            }
        }
        for (start_pc, end_pc, handler) in coalesced {
            let (handler_pc, error_slot, context_slot) = self.landing_slots(mir, handler);
            self.bytecode.block_pcs[handler.0].start = Some(handler_pc);
            self.bytecode.exception_table.push(ExceptionTableEntry {
                start_pc,
                end_pc,
                handler_pc,
                error_slot,
                context_slot,
            });
        }
        for (start_pc, end_pc, handler) in handling {
            let (handler_pc, _, context_slot) = self.landing_slots(mir, handler);
            self.bytecode
                .handler_context_table
                .push(HandlerContextEntry {
                    start_pc,
                    end_pc,
                    handler_pc,
                    context_slot,
                });
        }
        self.bytecode.exception_table.sort_by_key(|e| e.start_pc);
    }

    fn build_shield_table(&mut self, mir: &MirFunctionBody) {
        use bex_vm_types::bytecode::ShieldRange;

        let mut ranges: Vec<(usize, usize)> = mir
            .blocks
            .iter()
            .filter(|block| block.shielded)
            .filter_map(|block| {
                let &start = self.block_addresses.get(&block.id)?;
                let &end = self.block_end_addresses.get(&block.id)?;
                (start < end).then_some((start, end))
            })
            .collect();
        ranges.sort_unstable();
        for (start_pc, end_pc) in ranges {
            match self.bytecode.shield_table.last_mut() {
                Some(last) if start_pc <= last.end_pc => last.end_pc = last.end_pc.max(end_pc),
                _ => self
                    .bytecode
                    .shield_table
                    .push(ShieldRange { start_pc, end_pc }),
            }
        }
    }

    fn landing_slots(&self, mir: &MirFunctionBody, handler: BlockId) -> (usize, usize, usize) {
        let landing = mir
            .block(handler)
            .landing
            .unwrap_or_else(|| unreachable!("{handler:?} is not a handler block"));
        let resolved = self.analysis.resolve_jump_target(handler);
        let &handler_pc = self.block_addresses.get(&resolved).unwrap_or_else(|| {
            unreachable!(
                "exception table: handler block {handler:?} has no PC address — \
                 a block unwinds to it but it was dropped"
            )
        });
        let slot_of = |local: Local| {
            *self.local_slots.get(&local).unwrap_or_else(|| {
                unreachable!("landing local {local:?} of handler {handler:?} has no slot")
            })
        };
        (
            handler_pc,
            slot_of(landing.error_local),
            slot_of(landing.context_local),
        )
    }

    fn emit_switch_if_else(
        &mut self,
        discriminant: &Operand,
        arms: &[(i64, BlockId)],
        otherwise: BlockId,
        exhaustive: bool,
        name_map: &std::collections::HashMap<i64, &str>,
    ) {
        if exhaustive && arms.len() == 1 {
            self.emit_jump_unless_fallthrough(arms[0].1);
            return;
        }

        let num_arms = arms.len();
        for (i, (value, target)) in arms.iter().enumerate() {
            let is_last = i == num_arms - 1;

            if exhaustive && is_last {
                self.emit_jump_unless_fallthrough(*target);
                return;
            }

            let label = Self::switch_label(*value, name_map);
            self.emit_operand_pull(discriminant);
            let idx = self.add_constant(ConstValue::Int(*value));
            let inst = self.emit(Instruction::LoadConst(idx));
            self.set_operand(inst, OperandMeta::Const(label));
            self.emit(Instruction::CmpIntOp(CmpOp::Eq));
            let jump_idx = self.emit(Instruction::PopJumpIfFalse(0));
            self.emit_jump_always(*target);
            let skip_to = self.current_pc();
            self.patch_jump_to(jump_idx, skip_to);
        }

        self.emit_jump_unless_fallthrough(otherwise);
    }

    fn emit_switch_jump_table(
        &mut self,
        discriminant: &Operand,
        arms: &[(i64, BlockId)],
        otherwise: BlockId,
        min: i64,
        max: i64,
        name_map: &std::collections::HashMap<i64, &str>,
    ) {
        self.emit_operand_pull(discriminant);

        let table_idx = self.pending_jump_tables.len();
        let mut table = JumpTableData::new(min, max);

        for (&value, &name) in name_map {
            table.set_name(value, name.to_string());
        }

        let resolved_arms: Vec<(i64, PendingJumpTarget)> = arms
            .iter()
            .map(|(value, target)| (*value, self.resolve_pending_target(*target)))
            .collect();
        let resolved_otherwise = self.resolve_pending_target(otherwise);

        let jump_table_pc = self.emit(Instruction::JumpTable(table_idx));

        self.pending_jump_tables.push(PendingJumpTable {
            table_idx,
            jump_table_pc,
            arms: resolved_arms,
            otherwise: resolved_otherwise,
            table,
        });
    }

    #[allow(clippy::cast_possible_wrap)]
    fn emit_switch_table(
        &mut self,
        discriminant: &Operand,
        arms: &[(SwitchKey, BlockId)],
        otherwise: BlockId,
        name_map: &std::collections::HashMap<SwitchKey, &str>,
    ) {
        self.emit_operand_pull(discriminant);

        let label = |key: &SwitchKey| -> String {
            name_map
                .get(key)
                .map(ToString::to_string)
                .unwrap_or_else(|| match key {
                    SwitchKey::Kind(value) => value.to_string(),
                    SwitchKey::Declaration(declaration) => format!("class @{}", declaration.raw()),
                })
        };
        let table = SwitchTable::of_keys(
            arms.iter().map(|(key, _)| *key).collect(),
            arms.iter().map(|(key, _)| label(key)).collect(),
        );
        let switch_table_idx = self.bytecode.switch_tables.len();
        self.bytecode.switch_tables.push(table);
        self.emit(Instruction::DenseTag(switch_table_idx));

        let k = arms.len();
        let dense_min = 0i64;
        let dense_max = (k - 1) as i64;

        let jt_table_idx = self.pending_jump_tables.len();
        let mut jt = JumpTableData::new(dense_min, dense_max);

        for (dense_idx, (key, _)) in arms.iter().enumerate() {
            if let Some(&name) = name_map.get(key) {
                jt.set_name(dense_idx as i64, name.to_string());
            }
        }

        let resolved_arms: Vec<(i64, PendingJumpTarget)> = arms
            .iter()
            .enumerate()
            .map(|(dense_idx, (_, target))| {
                (dense_idx as i64, self.resolve_pending_target(*target))
            })
            .collect();
        let resolved_otherwise = self.resolve_pending_target(otherwise);

        let jump_table_pc = self.emit(Instruction::JumpTable(jt_table_idx));

        self.pending_jump_tables.push(PendingJumpTable {
            table_idx: jt_table_idx,
            jump_table_pc,
            arms: resolved_arms,
            otherwise: resolved_otherwise,
            table: jt,
        });
    }

    fn switch_label(value: i64, name_map: &std::collections::HashMap<i64, &str>) -> String {
        name_map
            .get(&value)
            .map(|n| (*n).to_string())
            .unwrap_or_else(|| value.to_string())
    }

    fn binop_instruction(op: BinOp) -> Instruction {
        match op {
            BinOp::Add => Instruction::BinOp(VmBinOp::Add),
            BinOp::Sub => Instruction::BinOp(VmBinOp::Sub),
            BinOp::Mul => Instruction::BinOp(VmBinOp::Mul),
            BinOp::Div => Instruction::BinOp(VmBinOp::Div),
            BinOp::Mod => Instruction::BinOp(VmBinOp::Mod),
            BinOp::Eq => Instruction::CmpOp(CmpOp::Eq),
            BinOp::Ne => Instruction::CmpOp(CmpOp::NotEq),
            BinOp::Lt => Instruction::CmpOp(CmpOp::Lt),
            BinOp::Le => Instruction::CmpOp(CmpOp::LtEq),
            BinOp::Gt => Instruction::CmpOp(CmpOp::Gt),
            BinOp::Ge => Instruction::CmpOp(CmpOp::GtEq),
            BinOp::BitAnd => Instruction::BinOp(VmBinOp::BitAnd),
            BinOp::BitOr => Instruction::BinOp(VmBinOp::BitOr),
            BinOp::BitXor => Instruction::BinOp(VmBinOp::BitXor),
            BinOp::Shl => Instruction::BinOp(VmBinOp::Shl),
            BinOp::Shr => Instruction::BinOp(VmBinOp::Shr),
        }
    }

    fn unaryop_instruction(op: UnaryOp) -> Instruction {
        match op {
            UnaryOp::Not => Instruction::UnaryOp(VmUnaryOp::Not),
            UnaryOp::Neg(_) => Instruction::UnaryOp(VmUnaryOp::Neg),
            UnaryOp::Truthy => Instruction::UnaryOp(VmUnaryOp::Truthy),
            UnaryOp::FloatAbs => Instruction::UnaryOp(VmUnaryOp::FloatAbs),
            UnaryOp::FloatSqrt => Instruction::UnaryOp(VmUnaryOp::FloatSqrt),
            UnaryOp::FloatFloor => Instruction::UnaryOp(VmUnaryOp::FloatFloor),
            UnaryOp::FloatCeil => Instruction::UnaryOp(VmUnaryOp::FloatCeil),
            UnaryOp::FloatTrunc => Instruction::UnaryOp(VmUnaryOp::FloatTrunc),
            UnaryOp::FloatTruncToInt => Instruction::UnaryOp(VmUnaryOp::FloatTruncToInt),
            UnaryOp::IntClz => Instruction::UnaryOp(VmUnaryOp::IntClz),
            UnaryOp::IntCtz => Instruction::UnaryOp(VmUnaryOp::IntCtz),
            UnaryOp::IntPopcnt => Instruction::UnaryOp(VmUnaryOp::IntPopcnt),
        }
    }

    fn build_local_names(
        mir: &MirFunctionBody,
        local_slots: &HashMap<Local, usize>,
    ) -> Vec<String> {
        let max_slot = local_slots.values().max().copied().unwrap_or(0);
        let mut names = vec![String::new(); max_slot + 1];

        for (&local, &slot) in local_slots {
            let local_decl = mir.local(local);
            let name = local_decl
                .name
                .as_ref()
                .map(std::string::ToString::to_string)
                .unwrap_or_else(|| format!("_{}", local.0));
            names[slot] = name;
        }

        names
    }

    fn build_debug_locals(
        &self,
        mir: &MirFunctionBody,
        local_slots: &HashMap<Local, usize>,
    ) -> Vec<DebugLocalScope> {
        let mut locals = Vec::new();

        for (&local, &slot) in local_slots {
            let decl = mir.local(local);
            let Some(name) = decl.name.as_ref() else {
                continue;
            };
            let Some(scope_span) = self.resolve_span(decl.scope_span) else {
                continue;
            };
            if name.as_str() == "_" {
                continue;
            }
            locals.push(DebugLocalScope {
                slot,
                name: name.to_string(),
                scope_span,
            });
        }

        locals.sort_by(|a, b| {
            (
                a.scope_span.file_id.as_u32(),
                u32::from(a.scope_span.range.start()),
                a.slot,
            )
                .cmp(&(
                    b.scope_span.file_id.as_u32(),
                    u32::from(b.scope_span.range.start()),
                    b.slot,
                ))
        });

        locals
    }

    fn emit_make_closure_bytecode(
        &mut self,
        lambda_idx: usize,
        capture_count: usize,
        ntypeargs: usize,
    ) {
        let obj_idx = *self
            .lambda_object_indices
            .get(lambda_idx)
            .unwrap_or_else(|| panic!("make_closure: lambda_idx {lambda_idx} out of range"));
        let name = self
            .lambda_names
            .get(lambda_idx)
            .cloned()
            .unwrap_or_else(|| format!("<lambda {lambda_idx}>"));
        let inst = self.emit(Instruction::MakeClosure {
            obj_idx: ObjectIndex::from_raw(obj_idx),
            capture_count,
            ntypeargs,
        });
        self.set_operand(inst, OperandMeta::Object(name));
    }
}

impl<T: EmitTarget> PullSink for StackifyCodegen<'_, '_, T> {
    type Error = Infallible;

    fn pull_constant(&mut self, constant: &Constant) -> Result<(), Self::Error> {
        self.emit_constant(constant);
        Ok(())
    }

    fn pull_local(&mut self, local: Local) -> Result<LocalPullAction, Self::Error> {
        let classification = self.analysis.classifications[&local];

        let action = match classification {
            LocalClassification::Virtual => {
                let consumer_span = self.current_debug_span;
                self.set_debug_span(self.def_span_for_local(local), false);
                let consumer_inline = self.current_inline;
                if let Some(def) = self.analysis.def_use[&local].def.as_ref() {
                    self.current_inline = self.block_inline[def.block.0];
                }
                let start = self.current_pc();
                let rvalue = self.analysis.def_use[&local]
                    .def
                    .as_ref()
                    .map(|def| def.rvalue.clone())
                    .unwrap_or_else(|| panic!("virtual local {local} without definition"));
                if matches!(
                    rvalue,
                    Rvalue::MakeClosure { .. }
                        | Rvalue::MakeBoundMethod { .. }
                        | Rvalue::MakeVirtualBoundMethod { .. }
                        | Rvalue::MakeVirtualFunction { .. }
                        | Rvalue::VirtualFieldAccess { .. }
                        | Rvalue::Heap { .. }
                        | Rvalue::Aggregate {
                            kind: baml_compiler2_mir::AggregateKind::Class { .. },
                            ..
                        }
                ) {
                    let dest_ty = self.body.locals.get(local.0).map(|decl| decl.ty.clone());
                    self.emit_rvalue_pull(&rvalue, dest_ty.as_ref());
                } else {
                    pull_semantics::walk_rvalue_pull(self, &rvalue)?;
                }
                self.note_inlined_definition(local, start);
                self.restore_debug_span(consumer_span);
                self.current_inline = consumer_inline;
                LocalPullAction::Done
            }
            LocalClassification::PhiLike
            | LocalClassification::ReturnPhi
            | LocalClassification::CallResultImmediate
            | LocalClassification::AggregateOperand => LocalPullAction::Done,
            LocalClassification::CopyOf => {
                let source = self.analysis.resolve_copy_source(local);
                debug_assert!(
                    !self.captured_locals.contains(&source),
                    "copy of captured {source}"
                );
                self.emit_load_var(self.local_slots[&source]);
                LocalPullAction::Done
            }
            LocalClassification::Parameter
            | LocalClassification::Real
            | LocalClassification::Dead => {
                self.emit_load_var(self.local_slots[&local]);
                LocalPullAction::Done
            }
        };

        Ok(action)
    }

    fn load_field(&mut self, field: usize, name: &str, base: &Place) -> Result<(), Self::Error> {
        if self.target.place_is_tuple(self.body, base) {
            self.emit(Instruction::LoadTupleField(field));
            return Ok(());
        }
        let thread_local = self.thread_local(base);
        let n = self.bytecode.instructions.len();
        if !self.pending_sequence_point
            && n > self.current_block_start
            && let Instruction::LoadVar(slot) = self.bytecode.instructions[n - 1]
        {
            let fused = if thread_local {
                Instruction::LoadVarFieldLocal(slot, field)
            } else {
                Instruction::LoadVarField(slot, field)
            };
            let span = self.span_keeping_sequence_point(n - 1, self.current_debug_span);
            if self.fuse_tail(n - 1, fused, span, self.current_inline) {
                self.set_operand(n - 1, OperandMeta::Field(name.to_string()));
                return Ok(());
            }
        }
        let idx = self.emit(if thread_local {
            Instruction::LoadFieldLocal(field)
        } else {
            Instruction::LoadField(field)
        });
        self.set_operand(idx, OperandMeta::Field(name.to_string()));
        Ok(())
    }

    fn load_index(&mut self, kind: IndexKind, base: &Place) -> Result<(), Self::Error> {
        match kind {
            IndexKind::Array if self.thread_local(base) => {
                self.emit(Instruction::LoadArrayElementLocal);
            }
            IndexKind::Array => {
                self.emit(Instruction::LoadArrayElement);
            }
            IndexKind::Map => {
                self.emit(Instruction::LoadMapElement);
            }
        }
        Ok(())
    }

    fn binary_op(
        &mut self,
        op: BinOp,
        kind: OperandKind,
        left: &Operand,
        right: &Operand,
    ) -> Result<(), Self::Error> {
        let instruction = self.binary_instruction(op, kind, left, right);
        self.emit(instruction);
        Ok(())
    }

    fn unary_op(&mut self, op: UnaryOp) -> Result<(), Self::Error> {
        self.emit(Self::unaryop_instruction(op));
        Ok(())
    }

    fn convert(&mut self, from: OperandKind, to: OperandKind) -> Result<(), Self::Error> {
        match (from, to) {
            (OperandKind::Int, OperandKind::Float) => {
                self.emit(Instruction::IntToFloat);
            }
            (OperandKind::Int, OperandKind::Bigint) => {}
            _ => unreachable!("no conversion from {from} to {to}"),
        }
        Ok(())
    }

    fn omitted_test(&mut self) -> Result<(), Self::Error> {
        self.emit(Instruction::CmpOp(CmpOp::Eq));
        Ok(())
    }

    fn null_test(&mut self) -> Result<(), Self::Error> {
        self.emit(Instruction::IsNull);
        Ok(())
    }

    fn concat_strings(&mut self, len: usize) -> Result<(), Self::Error> {
        self.emit(Instruction::ConcatStrings(len));
        Ok(())
    }

    fn alloc_array(&mut self, element_ty: &TyTemplate, len: usize) -> Result<(), Self::Error> {
        self.load_type(element_ty)?;
        self.emit(Instruction::AllocArray(len));
        Ok(())
    }

    fn alloc_tuple(&mut self, tuple_ty: &TyTemplate, len: usize) -> Result<(), Self::Error> {
        self.load_type(tuple_ty)?;
        self.emit(Instruction::AllocTuple(len));
        Ok(())
    }

    fn alloc_uint8array(&mut self, bytes: &[u8]) -> Result<(), Self::Error> {
        use std::fmt::Write;
        let mut display = String::from("b\"");
        for b in bytes {
            write!(display, "\\x{b:02x}").unwrap();
        }
        display.push('"');
        let obj_idx = self.mint_object(Object::Uint8Array(bytes.to_vec().into()));
        let idx = self.add_constant(ConstValue::Object(ObjectIndex::from_raw(obj_idx)));
        let inst = self.emit(Instruction::LoadConst(idx));
        self.set_operand(inst, OperandMeta::Const(display));
        let (deep_copy_slot, deep_copy_name) = self.target.deep_copy_function();
        let inst = self.emit(Instruction::Call {
            callee: deep_copy_slot,
            ntypeargs: 0,
        });
        self.set_operand(inst, OperandMeta::Callable(deep_copy_name));
        Ok(())
    }

    fn alloc_map(
        &mut self,
        key_ty: &TyTemplate,
        value_ty: &TyTemplate,
        len: usize,
    ) -> Result<(), Self::Error> {
        self.load_type(key_ty)?;
        self.load_type(value_ty)?;
        self.emit(Instruction::AllocMap(len));
        Ok(())
    }

    fn alloc_class_instance(
        &mut self,
        class: TypeDefId,
        ntypeargs: u16,
    ) -> Result<(), Self::Error> {
        self.alloc_instance_of(class, ntypeargs);
        Ok(())
    }

    fn init_class_instance(
        &mut self,
        class: TypeDefId,
        ntypeargs: u16,
        field_count: usize,
    ) -> Result<(), Self::Error> {
        self.emit_init_instance(class, ntypeargs, field_count);
        Ok(())
    }

    fn init_field(&mut self, field_idx: usize, name: &str) -> Result<(), Self::Error> {
        let idx = self.emit(Instruction::InitField(field_idx));
        self.set_operand(idx, OperandMeta::Field(name.to_string()));
        Ok(())
    }

    fn discriminant(&mut self) -> Result<(), Self::Error> {
        self.emit(Instruction::Discriminant);
        Ok(())
    }

    fn type_tag(&mut self) -> Result<(), Self::Error> {
        self.emit(Instruction::TypeTag);
        Ok(())
    }

    fn len_of_place(&mut self, place: &Place) -> Result<(), Self::Error> {
        pull_semantics::walk_place_pull(self, place)?;
        self.emit(if self.thread_local(place) {
            Instruction::ContainerLenLocal
        } else {
            Instruction::ContainerLen
        });
        Ok(())
    }

    fn is_type(&mut self, test: &TypeTest) -> Result<(), Self::Error> {
        match test {
            TypeTest::Class { class, args } => {
                let (class_obj, class_name) = self.target.class_type_test_object(*class);
                if args.is_empty() {
                    let c = self.add_constant(ConstValue::Object(class_obj));
                    let inst = self.emit(Instruction::IsType(c));
                    self.set_operand(inst, OperandMeta::Const(class_name));
                } else {
                    let type_args_templates = args
                        .iter()
                        .map(|template| self.target.anchor_template(template))
                        .collect();
                    let c = self.add_constant(ConstValue::ClassWithTypeArgs {
                        class_obj,
                        type_args_templates,
                    });
                    let inst = self.emit(Instruction::IsType(c));
                    self.set_operand(inst, OperandMeta::Const(format!("{class_name}<...>")));
                }
            }
            TypeTest::Enum(enum_ref) => {
                let (enum_obj, enum_name) = self.target.enum_type_test_object(*enum_ref);
                let c = self.add_constant(ConstValue::Object(enum_obj));
                let inst = self.emit(Instruction::IsType(c));
                self.set_operand(inst, OperandMeta::Const(enum_name));
            }
            TypeTest::Template(template) => self.is_type_template(template),
        }
        Ok(())
    }

    fn is_type_tag(&mut self, tag: i64) -> Result<(), Self::Error> {
        let c = self.add_constant(ConstValue::Int(tag));
        let inst = self.emit(Instruction::IsType(c));
        let meta = match tag {
            baml_type::typetag::LIST => "_[]".to_string(),
            baml_type::typetag::MAP => "map<_, _>".to_string(),
            baml_type::typetag::PANIC => "baml.panics.Panic".to_string(),
            baml_type::typetag::NULL => "null".to_string(),
            other => format!("type tag {other}"),
        };
        self.set_operand(inst, OperandMeta::Const(meta));
        Ok(())
    }

    fn load_type(&mut self, template: &TyTemplate) -> Result<(), Self::Error> {
        let anchored = self.target.anchor_template(template);
        let const_idx = self.add_constant(ConstValue::Type(anchored));
        let inst = self.emit(Instruction::LoadType(const_idx));
        self.set_operand(
            inst,
            OperandMeta::Const(self.target.spell_template(template)),
        );
        Ok(())
    }

    fn trace_hook_settings(&mut self, with_settings: bool) -> Result<(), Self::Error> {
        self.emit(Instruction::BeginTraceHook(with_settings));
        Ok(())
    }

    fn satisfies_bound(&mut self) -> Result<(), Self::Error> {
        self.emit(Instruction::SatisfiesBound);
        Ok(())
    }

    fn load_current_package(&mut self) -> Result<(), Self::Error> {
        let ordinal = self.target.current_package_ordinal();
        let inst = self.emit(Instruction::LoadCurrentPackage(ordinal));
        self.set_operand(
            inst,
            OperandMeta::Const(baml_compiler2_hir::package::ROOT_SEGMENT.to_string()),
        );
        Ok(())
    }

    fn make_closure(&mut self, lambda_idx: usize, capture_count: usize) -> Result<(), Self::Error> {
        self.emit_make_closure_bytecode(lambda_idx, capture_count, 0);
        Ok(())
    }

    fn make_closure_with_type_args(
        &mut self,
        lambda_idx: usize,
        capture_count: usize,
        ntypeargs: usize,
    ) -> Result<(), Self::Error> {
        self.emit_make_closure_bytecode(lambda_idx, capture_count, ntypeargs);
        Ok(())
    }

    fn make_generic_function(&mut self, func: FuncId, ntypeargs: usize) -> Result<(), Self::Error> {
        let (function, func_name) = self
            .target
            .function_slot(func, "MakeGenericFunction: global not found");
        let ntypeargs = u16::try_from(ntypeargs).expect("ntypeargs fits u16");
        let inst = self.emit(Instruction::MakeGenericFunction {
            function,
            ntypeargs,
        });
        self.set_operand(inst, OperandMeta::Global(func_name));
        Ok(())
    }

    fn make_generic_function_from_value(&mut self, ntypeargs: usize) -> Result<(), Self::Error> {
        let ntypeargs = u16::try_from(ntypeargs).expect("ntypeargs fits u16");
        self.emit(Instruction::MakeGenericFunctionFromValue { ntypeargs });
        Ok(())
    }

    fn load_deref_local(&mut self, local: Local) -> Result<(), Self::Error> {
        debug_assert!(
            self.captured_locals.contains(&local),
            "deref of uncaptured {local}"
        );
        self.emit(Instruction::LoadDeref(self.local_slots[&local]));
        Ok(())
    }

    fn load_capture_value(&mut self, idx: usize) -> Result<(), Self::Error> {
        self.emit(Instruction::LoadCapture(idx));
        Ok(())
    }

    fn load_capture_ref(&mut self, idx: usize) -> Result<(), Self::Error> {
        self.emit(Instruction::CaptureRef(idx));
        Ok(())
    }

    fn resolve_field_name(&self, base: &Place, field_idx: usize) -> String {
        self.target
            .resolve_place_field_name(self.body, base, field_idx)
            .unwrap_or_else(|| format!("{field_idx}"))
    }

    fn class_field_name(&self, class: TypeDefId, field_idx: usize) -> String {
        self.target
            .class_field_name(class, field_idx)
            .unwrap_or_else(|| format!("{field_idx}"))
    }
}

impl<T: EmitTarget> StackifyCodegen<'_, '_, T> {
    fn alloc_instance_of(&mut self, class: TypeDefId, ntypeargs: u16) {
        let (class_obj_idx, class_name) = self.target.class_object(class);
        let inst = self.emit(Instruction::AllocInstance {
            class_obj: class_obj_idx,
            ntypeargs,
        });
        self.set_operand(inst, OperandMeta::Object(class_name));
    }
}

impl<T: EmitTarget> StackEffectSink for StackifyCodegen<'_, '_, T> {
    fn store_field_value(
        &mut self,
        field: usize,
        name: &str,
        base: &Place,
    ) -> Result<(), Self::Error> {
        let idx = self.emit(if self.thread_local(base) {
            Instruction::StoreFieldLocal(field)
        } else {
            Instruction::StoreField(field)
        });
        self.set_operand(idx, OperandMeta::Field(name.to_string()));
        Ok(())
    }

    fn store_index_value(&mut self, kind: IndexKind, base: &Place) -> Result<(), Self::Error> {
        match kind {
            IndexKind::Array if self.thread_local(base) => {
                self.emit(Instruction::StoreArrayElementLocal)
            }
            IndexKind::Array => self.emit(Instruction::StoreArrayElement),
            IndexKind::Map => self.emit(Instruction::StoreMapElement),
        };
        Ok(())
    }

    fn pop_values(&mut self, n: usize) -> Result<(), Self::Error> {
        self.emit(Instruction::Pop(n));
        Ok(())
    }
}

fn realized_type_tag(ty: &RealizedTy) -> Option<i64> {
    match ty {
        RealizedTy::Int => Some(baml_type::typetag::INT),
        RealizedTy::Bigint => Some(baml_type::typetag::BIGINT),
        RealizedTy::String => Some(baml_type::typetag::STRING),
        RealizedTy::Bool => Some(baml_type::typetag::BOOL),
        RealizedTy::Null => Some(baml_type::typetag::NULL),
        RealizedTy::Float => Some(baml_type::typetag::FLOAT),
        RealizedTy::Enum(..) => Some(baml_type::typetag::ENUM),
        RealizedTy::List(..) => Some(baml_type::typetag::LIST),
        RealizedTy::Map { .. } => Some(baml_type::typetag::MAP),
        RealizedTy::Function { .. } => Some(baml_type::typetag::FUNCTION),
        RealizedTy::Type => Some(baml_type::typetag::TYPE),
        RealizedTy::Uint8Array => Some(baml_type::typetag::UINT8ARRAY),
        RealizedTy::Literal(..) => None,
        RealizedTy::Tuple(..) => None,
        RealizedTy::Class(..)
        | RealizedTy::Interface(..)
        | RealizedTy::Union(..)
        | RealizedTy::Future(..)
        | RealizedTy::Resource
        | RealizedTy::PromptAst
        | RealizedTy::TypeAlias(..)
        | RealizedTy::Unknown
        | RealizedTy::Never
        | RealizedTy::EnumVariant(..) => None,
    }
}

fn is_io_call<T: EmitTarget>(target: &T, term: &Terminator) -> bool {
    matches!(
        term,
        Terminator::Call {
            has_trace: false,
            callee: Operand::Constant(Constant::Function(func)),
            ntypeargs: 0,
            ..
        } if target.is_io_function(*func)
    )
}

#[expect(clippy::too_many_arguments)]
pub(crate) fn compile_mir_function_with<T: EmitTarget>(
    body: &MirFunctionBody,
    inline_scopes: &[InlineScope],
    arity: usize,
    identity: bex_vm_types::types::FunctionIdentity,
    mir_span: Option<BcuSpan>,
    target: &mut T,
    buffers: EmitBuffers<'_, '_>,
    opt: crate::analysis::OptLevel,
) -> Function {
    let analysis = AnalysisResult::analyze(body, arity, opt);
    #[cfg(any(debug_assertions, test))]
    crate::verifier::verify_mir_emit_invariants(body, arity, &analysis);

    let resolved_span = mir_span.and_then(|s| target.resolve_span(s));
    let escape = target.escape_facts(body, arity, opt);
    let codegen = StackifyCodegen::new(
        body,
        inline_scopes,
        arity,
        target,
        buffers,
        analysis,
        escape,
    );
    let mut f = codegen.compile(identity);
    if let Some(span) = resolved_span {
        f.span = span;
    }
    f
}

struct PackageEmitTarget<'db: 'ctx, 'ctx, 'obj, 'w> {
    lookup: &'ctx dyn BcuLookup<'db>,
    refs: &'obj mut PackageRefs<'w, 'db>,
    class_fields: &'ctx crate::ClassFieldSnapshot<'db>,
    line_starts: &'ctx [u32],
    own_file: Option<baml_base::FileId>,
    inlined_line_starts: HashMap<baml_base::FileId, Vec<u32>>,
}

impl<'db: 'ctx, 'ctx> PackageEmitTarget<'db, 'ctx, '_, '_> {
    fn db(&self) -> &'db dyn baml_compiler2_mir::Db {
        self.lookup.db()
    }

    fn resolve_class(&self, id: TypeDefId) -> ClassRef<'db> {
        self.lookup
            .resolve_class(id)
            .unwrap_or_else(|| unreachable!("unresolved class TypeDefId({})", id.raw()))
    }

    fn resolve_enum(&self, id: TypeDefId) -> EnumRef<'db> {
        self.lookup
            .resolve_enum(id)
            .unwrap_or_else(|| unreachable!("unresolved enum TypeDefId({})", id.raw()))
    }

    fn resolve_function(&self, id: FuncId) -> FunctionRef<'db> {
        self.lookup
            .resolve_function_ref(id)
            .unwrap_or_else(|| unreachable!("unresolved function FuncId({})", id.raw()))
    }

    fn spelled_head(&self, head: &DeclName) -> String {
        Viewpoint::canonical(self.db())
            .wire_head(head)
            .display_name()
            .to_string()
    }

    fn class_fields_for<'s, 'a>(
        &'s self,
        class: ClassRef<'a>,
    ) -> Option<&'s [(String, DeclRuntimeTy)]>
    where
        'db: 'a,
        'a: 's,
    {
        let fields: &'s HashMap<ClassRef<'a>, Vec<(String, DeclRuntimeTy)>> = self.class_fields;
        fields.get(&class).map(Vec::as_slice)
    }

    fn lookup_class_field_name<'s, 'a>(
        &'s self,
        class: ClassRef<'a>,
        field_idx: usize,
    ) -> Option<String>
    where
        'db: 'a,
        'a: 's,
    {
        self.class_fields_for(class)?
            .get(field_idx)
            .map(|(name, _)| name.clone())
    }

    fn resolve_place_type(&self, body: &MirFunctionBody, place: &Place) -> Option<DeclRuntimeTy> {
        match place {
            Place::Local(local) | Place::Deref(CellId::Local(local)) => body
                .locals
                .get(local.0)
                .map(|decl| self.lookup.resolve_runtime_ty(&decl.ty)),
            Place::Capture(idx) | Place::Deref(CellId::Capture(idx)) => {
                body.captures.get(*idx).map(|ty| {
                    ty.as_ref().map_or(DeclRuntimeTy::Unknown, |t| {
                        self.lookup.resolve_runtime_ty(t)
                    })
                })
            }
            Place::Field { base, field } => {
                let base_ty = self.resolve_place_type(body, base)?;
                match &base_ty {
                    DeclRuntimeTy::Class(tn, _) => self
                        .class_fields_for(self.refs.class_ref(tn)?)?
                        .get(*field)
                        .map(|(_, field_type)| field_type.clone()),
                    DeclRuntimeTy::Tuple(slots) => slots.get(*field).cloned(),
                    _ => None,
                }
            }
            Place::Index { base, .. } => {
                let base_ty = self.resolve_place_type(body, base)?;
                match base_ty {
                    DeclRuntimeTy::List(inner) => Some(*inner),
                    DeclRuntimeTy::Map { value, .. } => Some(*value),
                    _ => None,
                }
            }
        }
    }

    fn try_function_global_index(&mut self, func: FunctionRef<'db>) -> Option<GlobalIndex> {
        let slot = self.refs.function_slot(func);
        if slot.is_none()
            && let DeclRef::Source(decl) = func
            && baml_compiler2_mir::function_is_interface_body(self.db(), decl)
        {
            panic!(
                "interface body has no Pass-1 slot: {}",
                baml_compiler2_mir::function_display_name(self.db(), func)
            );
        }
        slot
    }
}

impl EmitTarget for PackageEmitTarget<'_, '_, '_, '_> {
    fn resolve_span(&self, span: BcuSpan) -> Option<Span> {
        self.lookup.resolve_span(span)
    }

    fn line_starts_of(&self, span: Span) -> &[u32] {
        self.inlined_line_starts
            .get(&span.file_id)
            .map_or(self.line_starts, Vec::as_slice)
    }

    fn inline_frame_info(&mut self, scope: &InlineScope) -> InlineFrameInfo {
        let Some(file) = self.lookup.inline_callee_file(&scope.callee) else {
            unreachable!("only a function written in a file is inlined")
        };
        let db = self.db();
        let file_id = file.file_id(db);
        if self.own_file != Some(file_id) {
            self.inlined_line_starts
                .entry(file_id)
                .or_insert_with(|| crate::build_line_starts(file.text(db)));
        }
        InlineFrameInfo {
            function: crate::refs::function_identity(self.lookup, &scope.callee),
            package: (file.source_root(db) != self.refs.root).then(|| {
                baml_compiler2_hir_ty::render::Viewpoint::canonical(db)
                    .display_label(file.source_root(db))
            }),
            source_file: baml_compiler2_hir::file_package::artifact_source_path(db, file),
        }
    }

    fn anchor_template(&mut self, template: &TyTemplate) -> bex_vm_types::TyTemplate {
        self.refs.anchor_mir_template(self.lookup, template)
    }

    fn anchor_realized(&mut self, ty: &RealizedTy) -> bex_vm_types::RealizedTy {
        self.refs.anchor_mir_realized(self.lookup, ty)
    }

    fn spell_template(&self, template: &TyTemplate) -> String {
        let viewpoint = Viewpoint::canonical(self.db());
        template
            .map_heads(&mut |id: &TypeDefId| {
                let decl = self
                    .lookup
                    .resolve_type_def(*id)
                    .unwrap_or_else(|| unreachable!("unresolved TypeDefId({})", id.raw()));
                viewpoint.wire_head(&decl)
            })
            .to_string()
    }

    fn spell_realized(&self, ty: &RealizedTy) -> String {
        let viewpoint = Viewpoint::canonical(self.db());
        ty.map_heads(&mut |id: &TypeDefId| {
            let decl = self
                .lookup
                .resolve_type_def(*id)
                .unwrap_or_else(|| unreachable!("unresolved TypeDefId({})", id.raw()));
            viewpoint.wire_head(&decl)
        })
        .to_string()
    }

    fn class_object(&mut self, class: TypeDefId) -> (ObjectIndex, String) {
        let class = self.resolve_class(class);
        let name = baml_compiler2_mir::class_display_name(self.db(), class);
        let obj = self.refs.class(class);
        (obj, name)
    }

    fn class_type_test_object(&mut self, class: TypeDefId) -> (ObjectIndex, String) {
        let class = self.resolve_class(class);
        let name = self.spelled_head(&layout::class_head(self.db(), class));
        let obj = self.refs.class(class);
        (obj, name)
    }

    fn enum_object(&mut self, enum_id: TypeDefId) -> (ObjectIndex, String) {
        let enum_ref = self.resolve_enum(enum_id);
        let name = baml_compiler2_mir::enum_display_name(self.db(), enum_ref);
        let obj = self.refs.enum_(enum_ref);
        (obj, name)
    }

    fn enum_type_test_object(&mut self, enum_id: TypeDefId) -> (ObjectIndex, String) {
        let enum_ref = self.resolve_enum(enum_id);
        let name = self.spelled_head(&layout::enum_head(self.db(), enum_ref));
        let obj = self.refs.enum_(enum_ref);
        (obj, name)
    }

    fn enum_variant_name(&self, enum_id: TypeDefId, index: u32) -> String {
        let enum_ref = self.resolve_enum(enum_id);
        let enum_name_str = baml_compiler2_mir::enum_display_name(self.db(), enum_ref);
        layout::enum_variants(self.db(), enum_ref)
            .get(usize::try_from(index).expect("u32 fits usize"))
            .map(ToString::to_string)
            .unwrap_or_else(|| {
                panic!("internal error: `{enum_name_str}` declares no variant #{index}")
            })
    }

    fn class_field_name(&self, class: TypeDefId, field_idx: usize) -> Option<String> {
        let class = self.resolve_class(class);
        self.lookup_class_field_name(class, field_idx)
    }

    fn resolve_place_field_name(
        &self,
        body: &MirFunctionBody,
        base: &Place,
        field_idx: usize,
    ) -> Option<String> {
        let class = match self.resolve_place_type(body, base) {
            Some(DeclRuntimeTy::Class(tn, _)) => self.refs.class_ref(&tn),
            _ => None,
        }?;
        self.lookup_class_field_name(class, field_idx)
    }

    fn place_is_tuple(&self, body: &MirFunctionBody, place: &Place) -> bool {
        matches!(
            self.resolve_place_type(body, place),
            Some(DeclRuntimeTy::Tuple(_))
        )
    }

    fn resolve_switch_key(&mut self, key: MirSwitchKey) -> SwitchKey {
        match key {
            MirSwitchKey::Int(value) => SwitchKey::Kind(value),
            MirSwitchKey::Class(class) => {
                let class = self.resolve_class(class);
                self.refs.switch_key(class)
            }
        }
    }

    fn global_slot(&mut self, global: GlobalId) -> (GlobalIndex, String) {
        let global_ref = self
            .lookup
            .resolve_global(global)
            .unwrap_or_else(|| unreachable!("unresolved GlobalId({})", global.raw()));
        let name = baml_compiler2_mir::global_display_name(self.db(), global_ref);
        let slot = self.refs.let_global(global_ref);
        (slot, name)
    }

    fn global_initializer_call(&mut self, init_id: FuncId) -> (GlobalIndex, String) {
        let Some(ResolvedFunc::GlobalInit(DeclRef::Source(binding))) =
            self.lookup.resolve_func(init_id)
        else {
            unreachable!(
                "GlobalInitializer FuncId({}) did not resolve to a local global",
                init_id.raw()
            );
        };
        let Some(&slot) = self.refs.initializers.get(&binding) else {
            unreachable!("an initializer `$init` calls was not placed")
        };
        let global = baml_compiler2_mir::definition_display_name(
            self.db(),
            baml_compiler2_hir::contributions::Definition::Let(binding),
        );
        (slot, bex_vm_types::init_let_helper_name(&global))
    }

    fn try_function_slot(&mut self, func: FuncId) -> Option<(GlobalIndex, String)> {
        let func_ref = self.resolve_function(func);
        let slot = self.try_function_global_index(func_ref)?;
        let name = baml_compiler2_mir::function_display_name(self.db(), func_ref);
        Some((slot, name))
    }

    fn function_slot(&mut self, func: FuncId, what: &str) -> (GlobalIndex, String) {
        let func_ref = self.resolve_function(func);
        let slot = self.try_function_global_index(func_ref).unwrap_or_else(|| {
            panic!(
                "{what}: {}",
                baml_compiler2_mir::function_display_name(self.db(), func_ref)
            )
        });
        let name = baml_compiler2_mir::function_display_name(self.db(), func_ref);
        (slot, name)
    }

    fn is_io_function(&self, func: FuncId) -> bool {
        self.lookup
            .resolve_function_ref(func)
            .is_some_and(|func_ref| baml_compiler2_mir::is_io_function(self.db(), func_ref))
    }

    fn is_hooked_function(&self, func: FuncId) -> bool {
        match self.resolve_function(func) {
            DeclRef::Source(function) => {
                baml_compiler2_hir::item_data::function_trace_hook(self.db(), function).is_some()
            }
            DeclRef::External(_) => false,
        }
    }

    fn is_equals_driver(&self, func: FuncId) -> bool {
        let func_ref = self.resolve_function(func);
        baml_compiler2_hir_ty::callable::lang_function(
            self.db(),
            baml_base::LangPackage::Baml,
            &["ops"],
            "equals_equals",
        ) == Some(func_ref)
    }

    fn deep_copy_function(&mut self) -> (GlobalIndex, String) {
        let deep_copy = baml_compiler2_hir_ty::callable::lang_function(
            self.db(),
            baml_base::LangPackage::Baml,
            &[],
            "deep_copy",
        )
        .unwrap_or_else(|| {
            panic!("internal compiler error: the stdlib exports no `baml.deep_copy`")
        });
        let slot = self
            .try_function_global_index(deep_copy)
            .unwrap_or_else(|| {
                panic!(
                    "undefined function: {}",
                    baml_compiler2_mir::function_display_name(self.db(), deep_copy)
                )
            });
        let name = baml_compiler2_mir::function_display_name(self.db(), deep_copy);
        (slot, name)
    }

    fn current_package_ordinal(&self) -> usize {
        0
    }

    fn escape_facts(
        &self,
        body: &MirFunctionBody,
        arity: usize,
        opt: crate::analysis::OptLevel,
    ) -> Option<baml_compiler2_mir::escape::EscapeFacts> {
        (opt != crate::analysis::OptLevel::Zero)
            .then(|| baml_compiler2_mir::escape::analyze(self.lookup, body, arity, opt))
    }
}

#[expect(clippy::too_many_arguments)]
#[allow(clippy::needless_pass_by_value)]
pub(crate) fn compile_mir_function<'db: 'mir, 'mir>(
    body: &'mir MirFunctionBody,
    inline_scopes: &'mir [InlineScope],
    arity: usize,
    identity: bex_vm_types::types::FunctionIdentity,
    mir_span: Option<BcuSpan>,
    line_starts: &'mir [u32],
    ctx: MirCodegenContext<'db, 'mir, '_, '_>,
    opt: crate::analysis::OptLevel,
) -> Function {
    let own_file = mir_span
        .and_then(|s| ctx.lookup.resolve_span(s))
        .map(|span| span.file_id);
    let mut target = PackageEmitTarget {
        lookup: ctx.lookup,
        refs: ctx.refs,
        class_fields: ctx.class_fields,
        line_starts,
        own_file,
        inlined_line_starts: HashMap::new(),
    };
    let buffers = EmitBuffers {
        objects: ctx.objects,
        objects_base: ctx.objects_base,
        lambda_object_indices: ctx.lambda_object_indices,
        lambda_names: ctx.lambda_names,
        spawn_capture_indices: ctx.spawn_capture_indices,
        type_param_names: ctx.type_param_names,
    };
    compile_mir_function_with(
        body,
        inline_scopes,
        arity,
        identity,
        mir_span,
        &mut target,
        buffers,
        opt,
    )
}

#[cfg(test)]
mod tests {
    use std::collections::{HashMap, HashSet};

    use baml_compiler2_mir::{
        BasicBlock, BlockId, Constant, Local, LocalDecl, MirFunctionBody, Operand, Place,
        RuntimeTy, Rvalue, Statement, StatementKind, Terminator,
    };
    use bex_vm_types::{Instruction, ObjectPool};

    use super::compile_mir_function;
    use crate::{MirCodegenContext, analysis::OptLevel};

    fn local(ty: RuntimeTy) -> LocalDecl {
        LocalDecl {
            name: None,
            ty,
            span: None,
            scope_span: None,
            is_captured: false,
            maybe_omitted: false,
            checked_unknown: false,
        }
    }

    #[test]
    fn branch_condition_is_emitted_even_when_else_is_unreachable() {
        let mut entry = BasicBlock::new(BlockId(0));
        entry.terminator = Some(Terminator::Branch {
            condition: Operand::copy_local(Local(1)),
            then_block: BlockId(1),
            else_block: BlockId(2),
        });

        let mut then_block = BasicBlock::new(BlockId(1));
        then_block.statements.push(Statement {
            kind: StatementKind::Assign {
                destination: Place::local(Local(0)),
                value: Rvalue::Use(Operand::constant(Constant::Int(1))),
            },
            span: None,
        });
        then_block.terminator = Some(Terminator::Goto { target: BlockId(3) });

        let mut unreachable_else = BasicBlock::new(BlockId(2));
        unreachable_else.terminator = Some(Terminator::Unreachable);

        let mut return_block = BasicBlock::new(BlockId(3));
        return_block.terminator = Some(Terminator::Return);

        let body = MirFunctionBody {
            blocks: vec![entry, then_block, unreachable_else, return_block],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![local(RuntimeTy::int()), local(RuntimeTy::bool())],
        };

        let class_fields = HashMap::new();
        let mut objects = ObjectPool::default();
        let lambda_object_indices = Vec::new();
        let lambda_names = Vec::new();
        let spawn_capture_indices = HashSet::new();
        let line_starts = [0];

        let db = crate::tests::TestDb::default();
        let module = baml_compiler2_mir::lower_package(&db, db.workspace(), OptLevel::One)
            .as_ref()
            .expect("empty package lowers");
        let resolver =
            baml_compiler2_mir::BcuResolver::new(&db, db.workspace(), module).expect("resolver");
        let mut refs = crate::refs::PackageRefs::new(&db, db.workspace(), crate::refs::Own::Tail);
        let function = compile_mir_function(
            &body,
            &[],
            1,
            bex_vm_types::types::FunctionIdentity::Init,
            None,
            &line_starts,
            MirCodegenContext {
                lookup: &resolver,
                refs: &mut refs,
                class_fields: &class_fields,
                objects: &mut objects,
                objects_base: 0,
                lambda_object_indices: &lambda_object_indices,
                lambda_names: &lambda_names,
                spawn_capture_indices: &spawn_capture_indices,
                type_param_names: &[],
            },
            OptLevel::One,
        );

        assert!(
            function
                .bytecode
                .instructions
                .windows(2)
                .any(|window| matches!(
                    window,
                    [Instruction::LoadVar(1), Instruction::PopJumpIfFalse(_)]
                )),
            "expected branch bytecode to load the condition before PopJumpIfFalse, got: {:?}",
            function.bytecode.instructions
        );
    }

    #[test]
    fn switch_discriminant_pull_counts_per_strategy() {
        use super::{MirSwitchKey, switch_discriminant_pulls};
        let arms = |values: &[i64]| -> Vec<(MirSwitchKey, BlockId)> {
            values
                .iter()
                .map(|&v| (MirSwitchKey::Int(v), BlockId(0)))
                .collect()
        };

        assert_eq!(switch_discriminant_pulls(&arms(&[0, 1, 2]), false), 3);
        assert_eq!(switch_discriminant_pulls(&arms(&[0, 1, 2]), true), 2);
        assert_eq!(switch_discriminant_pulls(&arms(&[0, 1]), true), 1);
        assert_eq!(switch_discriminant_pulls(&arms(&[0]), true), 0);
        assert_eq!(switch_discriminant_pulls(&arms(&[]), false), 0);
        assert_eq!(switch_discriminant_pulls(&arms(&[]), true), 0);

        assert_eq!(switch_discriminant_pulls(&arms(&[0, 1, 2, 3]), false), 1);
        assert_eq!(
            switch_discriminant_pulls(&arms(&[10, 2000, 300_000, 40_000_000]), false),
            1
        );
    }
}
