//! Pull-model bytecode emission with stackification.
//!
//! This module implements the code generation phase that uses the analysis
//! results to emit optimized bytecode. Virtual locals are inlined at their
//! use sites instead of being stored to stack slots.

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

// ============================================================================
// Switch Strategy Analysis
// ============================================================================

/// Strategy for emitting a switch statement.
#[derive(Debug)]
enum SwitchStrategy {
    /// Use jump table (O(1) lookup) for dense integer ranges.
    JumpTable { min: i64, max: i64 },
    /// Use a switch table + dense jump table for a sparse switch of 4+ arms,
    /// and for every switch with a declaration key: a declaration's tag is
    /// known only to whoever lays it into an image, and every other strategy
    /// bakes key VALUES as constants nothing can relocate. The table states
    /// the keys; the linker or grafter solves it
    /// ([`SwitchDispatch::solved`](bex_vm_types::bytecode::SwitchDispatch::solved)).
    Table,
    /// Use linear if-else chain (O(n) comparisons).
    IfElseChain,
}

// Tunable thresholds for switch emission strategy
const JUMP_TABLE_MIN_ARMS: usize = 4; // Minimum arms to consider jump table
const JUMP_TABLE_MIN_DENSITY: f64 = 0.5; // Minimum density for jump table
const JUMP_TABLE_MAX_SIZE: usize = 256; // Maximum jump table size
const SWITCH_TABLE_MIN_ARMS: usize = 4; // Minimum arms for a switch table

/// Unwrap a `Result` whose error type is `Infallible`.
#[inline]
fn unwrap_infallible<T>(result: Result<T, Infallible>) -> T {
    match result {
        Ok(value) => value,
        Err(never) => match never {},
    }
}

/// Analyze a switch's arms to determine the best emission strategy.
///
/// The thresholds are tunable constants that balance code size, memory usage,
/// and runtime performance.
#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]
fn analyze_switch(arms: &[(SwitchKey, BlockId)]) -> SwitchStrategy {
    // No arms - use if-else (will just jump to otherwise)
    if arms.is_empty() {
        return SwitchStrategy::IfElseChain;
    }
    // A declaration key has no value here.
    if arms
        .iter()
        .any(|(key, _)| matches!(key, SwitchKey::Declaration(_)))
    {
        return SwitchStrategy::Table;
    }
    let values: Vec<i64> = arms.iter().map(|(key, _)| kind_value(*key)).collect();

    // Find min and max values
    let min = values.iter().copied().min().unwrap();
    let max = values.iter().copied().max().unwrap();
    // max >= min always. The span is computed wide: keys at both ends of the
    // int range span more than an i64.
    let range = usize::try_from(i128::from(max) - i128::from(min) + 1).unwrap_or(usize::MAX);

    // Calculate density (how much of the range is covered)
    // Safety: precision loss acceptable for density calculation
    let density = arms.len() as f64 / range as f64;

    // Use jump table for dense ranges
    if arms.len() >= JUMP_TABLE_MIN_ARMS
        && density >= JUMP_TABLE_MIN_DENSITY
        && range <= JUMP_TABLE_MAX_SIZE
    {
        SwitchStrategy::JumpTable { min, max }
    }
    // Use a switch table for a sparse but large switch. Only reached when
    // density is too low for JumpTable, so it won't interfere with dense enum
    // discriminant switches.
    else if arms.len() >= SWITCH_TABLE_MIN_ARMS {
        SwitchStrategy::Table
    }
    // Default to if-else chain for small switches
    else {
        SwitchStrategy::IfElseChain
    }
}

/// Number of times the emission strategy chosen by [`analyze_switch`] pulls
/// the discriminant operand. Derived from the same `SwitchStrategy` value the
/// emitter dispatches on, so the stack-carry simulation (`stack_carry`) and
/// the emitters cannot disagree about pull counts:
///
/// - `JumpTable` / `Table` pull exactly once;
/// - `IfElseChain` re-loads the discriminant once per emitted comparison —
///   `arms.len()` minus the exhaustive-final elision — including ZERO pulls
///   for its no-comparison forms (no arms; a single exhaustive arm).
///
/// A stack-carried discriminant is only sound at exactly one pull: the carried
/// value is consumed by the first pull, so later pulls would pop unrelated
/// stack slots and a zero-pull form would orphan it (see `stack_carry`'s
/// `Terminator::Switch` arm, the sole consumer).
pub(crate) fn switch_discriminant_pulls(
    arms: &[(MirSwitchKey, BlockId)],
    exhaustive: bool,
) -> usize {
    // A class arm dispatches through the switch table in every lane (a value
    // for it exists in no lane's analysis), which pulls exactly once.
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

/// The value of a kind key. A declaration key never reaches a value-keyed
/// strategy ([`analyze_switch`] routes it to the switch table).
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

// ============================================================================
// Salsa-Free EmitTarget Abstraction
// ============================================================================

/// Metadata describing one inlined call frame for `Bytecode::inline_frames`.
pub(crate) struct InlineFrameInfo {
    pub function: bex_vm_types::types::FunctionIdentity,
    pub package: Option<baml_base::Name>,
    pub source_file: String,
}

/// Output buffers and lambda/capture context passed into [`compile_mir_function_with`].
pub(crate) struct EmitBuffers<'ctx, 'obj> {
    pub objects: &'obj mut ObjectPool,
    pub objects_base: usize,
    pub lambda_object_indices: &'ctx [usize],
    pub lambda_names: &'ctx [String],
    pub spawn_capture_indices: &'ctx HashSet<usize>,
    pub type_param_names: &'ctx [String],
}

/// Salsa-free symbol/layout/span resolution surface consumed by [`StackifyCodegen`].
///
/// Zero `<'db>` lifetime and zero Salsa, HIR, or `baml_compiler2_mir::Db` types appear in
/// this trait, allowing 100% of bytecode instruction selection, stackification,
/// superinstruction fusion, switch lowering, exception/shield tables, debug
/// metadata, and verifier checks to be shared between:
/// - `PackageEmitTarget` (per-package `emit_package` via Salsa `BcuLookup` + `PackageRefs`)
/// - `LinkedEmitTarget` (whole-program `emit_linked_program` over `&LinkedMirProgram`)
pub(crate) trait EmitTarget {
    /// Resolve a [`BcuSpan`] into a [`Span`] for line tables and debug scopes.
    fn resolve_span(&self, span: BcuSpan) -> Option<Span>;

    /// Line-start byte offsets for the file identified by `span.file_id`.
    fn line_starts_of(&self, span: Span) -> &[u32];

    /// Describe one [`InlineScope`] for `Bytecode::inline_frames` (and cache its
    /// file's line starts if loaded lazily).
    fn inline_frame_info(&mut self, scope: &InlineScope) -> InlineFrameInfo;

    /// Anchor a MIR [`TyTemplate`] into a runtime [`bex_vm_types::TyTemplate`].
    fn anchor_template(&mut self, template: &TyTemplate) -> bex_vm_types::TyTemplate;

    /// Anchor a MIR [`RealizedTy`] into a runtime [`bex_vm_types::RealizedTy`].
    fn anchor_realized(&mut self, ty: &RealizedTy) -> bex_vm_types::RealizedTy;

    /// Canonical display rendering of a [`TyTemplate`] (operand metadata only).
    fn spell_template(&self, template: &TyTemplate) -> String;

    /// Canonical display rendering of a [`RealizedTy`] (operand metadata only).
    fn spell_realized(&self, ty: &RealizedTy) -> String;

    /// Resolve a class [`TypeDefId`] to its `ObjectIndex` and display name
    /// (for `AllocInstance` / `InitInstance`).
    fn class_object(&mut self, class: TypeDefId) -> (ObjectIndex, String);

    /// Resolve a class [`TypeDefId`] to its `ObjectIndex` and canonical head spelling
    /// (for `IsType`).
    fn class_type_test_object(&mut self, class: TypeDefId) -> (ObjectIndex, String);

    /// Resolve an enum [`TypeDefId`] to its `ObjectIndex` and display name
    /// (for `AllocVariant`).
    fn enum_object(&mut self, enum_id: TypeDefId) -> (ObjectIndex, String);

    /// Resolve an enum [`TypeDefId`] to its `ObjectIndex` and canonical head spelling
    /// (for `IsType`).
    fn enum_type_test_object(&mut self, enum_id: TypeDefId) -> (ObjectIndex, String);

    /// Variant display name of an enum variant by discriminant index (operand metadata only).
    fn enum_variant_name(&self, enum_id: TypeDefId, index: u32) -> String;

    /// Field display name of a class by field index (operand metadata only).
    fn class_field_name(&self, class: TypeDefId, field_idx: usize) -> Option<String>;

    /// Field display name for a `Place::Field { base, field: field_idx }` (operand metadata only).
    fn resolve_place_field_name(
        &self,
        body: &MirFunctionBody,
        base: &Place,
        field_idx: usize,
        const_index: &dyn Fn(Local) -> Option<i64>,
    ) -> Option<String>;

    /// Resolve a MIR switch key into a bytecode [`SwitchKey`].
    fn resolve_switch_key(&mut self, key: MirSwitchKey) -> SwitchKey;

    /// Resolve a top-level global (`let`/`const`) to its `GlobalIndex` and display name.
    fn global_slot(&mut self, global: GlobalId) -> (GlobalIndex, String);

    /// Resolve a `Constant::GlobalInitializer(init_id)` callee to its `GlobalIndex` and helper name.
    fn global_initializer_call(&mut self, init_id: FuncId) -> (GlobalIndex, String);

    /// Resolve a function [`FuncId`] to its `GlobalIndex` and display name, or `None` if unslotted.
    fn try_function_slot(&mut self, func: FuncId) -> Option<(GlobalIndex, String)>;

    /// Resolve a function [`FuncId`] to its `GlobalIndex` and display name, panicking with `what` if missing.
    fn function_slot(&mut self, func: FuncId, what: &str) -> (GlobalIndex, String);

    /// Whether a direct call to `func` (with `has_trace: false, ntypeargs: 0`) emits `Instruction::SysOp`.
    fn is_io_function(&self, func: FuncId) -> bool;

    /// Whether a direct call to `func` emits `Instruction::CallHooked`.
    fn is_hooked_function(&self, func: FuncId) -> bool;

    /// Whether `func` is `baml.ops.equals_equals` (`Instruction::CallEquals`).
    fn is_equals_driver(&self, func: FuncId) -> bool;

    /// The `baml.deep_copy` function slot and display name (used by `alloc_uint8array`).
    fn deep_copy_function(&mut self) -> (GlobalIndex, String);

    /// Package ordinal emitted into `Instruction::LoadCurrentPackage(ordinal)`.
    fn current_package_ordinal(&self) -> usize;

    /// Optional escape-analysis facts for thread-local access specialization.
    fn escape_facts(
        &self,
        body: &MirFunctionBody,
        arity: usize,
        opt: crate::analysis::OptLevel,
    ) -> Option<baml_compiler2_mir::escape::EscapeFacts>;
}

// ============================================================================
// Stackification Codegen
// ============================================================================

/// Pending jump table that needs offset patching after all blocks are emitted.
struct PendingJumpTable {
    /// Index of the jump table in `bytecode.jump_tables`.
    table_idx: usize,
    /// Instruction index where the `JumpTable` instruction is.
    jump_table_pc: usize,
    /// Arms with their target blocks (values will be patched to offsets).
    arms: Vec<(i64, PendingJumpTarget)>,
    /// Default target block.
    otherwise: PendingJumpTarget,
    /// The jump table data being built.
    table: JumpTableData,
}

/// Target kind for a pending jump patch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PendingJumpTarget {
    /// A normal emitted MIR block target.
    Block(BlockId),
    /// Shared trap target for dead-unreachable MIR targets.
    Trap,
}

/// MIR to bytecode compiler with stackification (100% Salsa-free via [`EmitTarget`]).
struct StackifyCodegen<'ctx, 'obj, T: EmitTarget> {
    /// MIR body being compiled.
    body: &'ctx MirFunctionBody,
    /// Flat table of inline call scopes referenced by `BasicBlock::inline`.
    inline_scopes: &'ctx [InlineScope],
    /// Arity (parameter count) of the function being compiled.
    arity: usize,
    /// Per MIR block, the inlined call it belongs to, as an index into
    /// `Bytecode::inline_frames`.
    block_inline: Vec<Option<u32>>,
    /// The inlined call the instructions being emitted belong to.
    current_inline: Option<u32>,
    /// Target-specific resolution surface (Salsa package target or Salsa-free linked target).
    target: &'obj mut T,
    /// Object pool this function's codegen mints into: the package's code
    /// bucket, or a worker-local fragment of it under parallel emit.
    objects: &'obj mut ObjectPool,
    /// Base index of `objects[0]`.
    objects_base: usize,
    /// String objects this function has minted, by content: a string
    /// constant is minted once per function however many sites load it
    /// (`string_object`). Strings compare by value, so sharing is unobservable.
    string_objects: HashMap<String, usize>,

    /// Analysis results (classifications, def-use, etc.).
    analysis: AnalysisResult,

    /// Maps MIR Local -> stack slot index (only for Real locals).
    local_slots: HashMap<Local, usize>,

    /// Number of extra local slots required for this function frame.
    real_local_count: usize,

    /// Maps `BlockId` -> bytecode instruction index (for jump patching).
    block_addresses: HashMap<BlockId, usize>,

    /// Maps `BlockId` -> instruction index just past the block's last
    /// instruction (its exclusive end). Used to compute catch handler-body PC
    /// extents for the BEP-042 cause chain.
    block_end_addresses: HashMap<BlockId, usize>,

    /// Pending jumps that need patching: (`instruction_index`, `target_block`).
    pending_jumps: Vec<(usize, PendingJumpTarget)>,

    /// Pending jump tables that need patching after all blocks are emitted.
    pending_jump_tables: Vec<PendingJumpTable>,

    /// Dead-unreachable MIR blocks for this function.
    dead_unreachable_blocks: HashSet<BlockId>,

    /// Shared trap PC used when pending jumps target dead-unreachable MIR blocks.
    trap_pc: Option<usize>,

    /// Bytecode being generated.
    bytecode: Bytecode,

    /// Current source span for emitted instructions.
    current_debug_span: Option<Span>,
    /// Whether the next emitted instruction should create a sequence point
    /// line-table entry.
    pending_sequence_point: bool,
    /// Per-line discriminator counters for sequence points.
    next_line_discriminator: HashMap<usize, u32>,

    /// The next block in RPO order (for fall-through optimization).
    next_block: Option<BlockId>,

    /// Instruction index where the currently emitted basic block starts.
    current_block_start: usize,

    /// The instruction performing the terminator being emitted (a call, a
    /// suspension, a raise, a return), for `Bytecode::block_pcs`.
    terminator_pc: Option<usize>,
    /// The `block_pcs` statement slots set in the current block since its
    /// start or the last superinstruction fusion, as `(block, statement)`:
    /// the only ones a later fusion can still replace (see `fuse_tail`).
    current_block_statement_pcs: Vec<(usize, usize)>,

    /// Slot index → variable name mapping for debug metadata.
    slot_names: Vec<String>,

    /// Maps MIR lambda index (index into parent `MirFunction.lambdas`) to the
    /// `ObjectIndex` of the compiled lambda `Function` object in `program.objects`.
    lambda_object_indices: Vec<usize>,

    /// Names for each lambda (parallel to `lambda_object_indices`).
    /// Used for debug metadata in `MakeClosure` instructions.
    lambda_names: Vec<String>,

    /// Set of locals that are captured by child lambdas and need cell wrapping.
    /// Derived from `LocalDecl.is_captured` during `compile()`.
    /// Reads/writes of these locals use `LoadDeref`/`StoreDeref` instead of
    /// `LoadVar`/`StoreVar`.
    captured_locals: HashSet<Local>,

    /// Locals whose cell may be read or written by a spawned thread.
    spawn_captured_locals: HashSet<Local>,

    /// Capture slots whose cell may be read or written by a spawned thread.
    spawn_captured_captures: HashSet<usize>,
    /// Type parameter names in declaration order for the current function.
    type_param_names: &'ctx [String],
    /// Which objects only this thread can reach, whose container accesses
    /// skip the lock. `None` at O0 or when escape analysis is disabled.
    escape: Option<baml_compiler2_mir::escape::EscapeFacts>,
}

impl<'ctx, 'obj, T: EmitTarget> StackifyCodegen<'ctx, 'obj, T> {
    fn resolve_span(&self, span: Option<BcuSpan>) -> Option<Span> {
        span.and_then(|s| self.target.resolve_span(s))
    }

    fn display_string_operand(value: &str) -> String {
        format!("{value:?}")
    }

    /// Create a new stackification codegen instance.
    #[allow(clippy::needless_pass_by_value)] // buffers is destructured into self fields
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
            .map(|b| b.statements.len() + 1) // +1 for the terminator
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

    /// Whether the object `place` evaluates to is provably thread-local.
    fn thread_local(&self, place: &Place) -> bool {
        self.escape
            .as_ref()
            .is_some_and(|facts| facts.object_is_thread_local(place))
    }

    /// Append an object to the pool, returning its program-absolute index
    /// (`objects_base` + local position). The ONLY way codegen adds pool
    /// objects: parallel emit relies on every minted index being expressed
    /// relative to the shared watermark.
    fn mint_object(&mut self, object: Object) -> usize {
        let idx = self.objects_base + self.objects.len();
        self.objects.push(object);
        idx
    }

    /// The program-absolute index of the string object holding `value`,
    /// minted on first use in this function and shared by every later load.
    fn string_object(&mut self, value: &str) -> usize {
        if let Some(&idx) = self.string_objects.get(value) {
            return idx;
        }
        let idx = self.mint_object(Object::String(value.into()));
        self.string_objects.insert(value.to_owned(), idx);
        idx
    }

    fn constant_index(&self, index: Local) -> Option<i64> {
        let index = self.analysis.resolve_copy_source(index);
        if let Some(baml_compiler2_mir::RuntimeTy::Literal(baml_type::Literal::Int(value), _)) =
            self.body.locals.get(index.0).map(|decl| &decl.ty)
        {
            return Some(*value);
        }
        let du = self.analysis.def_use.get(&index)?;
        if du.all_defs.len() != 1 {
            return None;
        }
        match &du.def.as_ref()?.rvalue {
            Rvalue::Use(Operand::Constant(Constant::Int(value))) => Some(*value),
            _ => None,
        }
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
            // A bare capture is a pointer, never an arithmetic operand.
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

    /// The instruction for the typed operator `op` on operands of `kind`:
    /// the specialized one the kind names, or the generic one where the
    /// interpreter has no specialized form (`int` bitwise, `float %`,
    /// `string`, `bool`). An operand read from a cell a spawned closure can
    /// write takes the generic instruction too: another task may store into
    /// the cell between the operator's reads, and only the generic
    /// instructions check what they read.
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

    /// Give the statement defining the virtual `local`, which emitted
    /// nothing, the PC of its value inlined here from `start` on: the last
    /// instruction, as for any statement (`emit_block`), at its first use.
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

    /// Compile a MIR function to bytecode.
    fn compile(mut self, identity: bex_vm_types::types::FunctionIdentity) -> Function {
        let mir = self.body;
        self.collect_inline_frames(mir);
        // 1. Allocate stack slots only for real locals
        self.allocate_real_locals(mir);

        // Collect captured locals for LoadDeref/StoreDeref emission.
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

        // Build slot name mapping for debug metadata.
        self.slot_names = Self::build_local_names(mir, &self.local_slots);

        // Wrap each captured parameter's value in a cell at entry. A parameter
        // is the one binding created without a `FreshCell` — the caller wrote
        // its value into the slot — so the frame preamble is where it gets its
        // cell. Every other captured local's cell comes from its `FreshCell`.
        // Emitted after the slot names exist so the instructions carry them.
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

        // 2. Emit blocks in RPO order.
        //
        // We skip:
        // - dead unreachable blocks, and
        // - non-entry redirect-source blocks (threaded through by analysis).
        //
        // Redirect-source blocks are effectively empty at bytecode level and keeping
        // them would emit dead jumps. We intentionally do not assign those blocks
        // bytecode addresses so unresolved references fail loudly during patching.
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
            // Track the next *emitted* block for fall-through optimization.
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

        // If any pending edges target dead-unreachable MIR blocks, patch them
        // through a shared trap target instead of assigning fake block addresses.
        self.ensure_trap_pc_if_needed();

        // 3. Patch all jump targets and jump tables
        self.patch_jumps();
        self.patch_jump_tables();

        // 4. Build exception table from the blocks' handler edges
        self.build_exception_table(mir);
        self.build_shield_table(mir);

        let debug_locals = self.build_debug_locals(mir, &self.local_slots);

        // 5. Build the Function
        // `span` is set by `compile_mir_function` from the MIR function span.
        Function {
            identity,
            source_file: String::new(), // caller sets this after compile_mir_function returns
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

    /// Allocate stack slots only for Real locals.
    ///
    /// Virtual locals don't get slots - they're inlined at use sites.
    fn allocate_real_locals(&mut self, mir: &MirFunctionBody) {
        self.local_slots.clear();
        self.real_local_count = 0;
        let arity = self.arity;

        // Count how many real locals we need to pre-allocate
        let mut next_slot = arity + 1; // Start after params (slot 0 is fn ref, 1..=arity are params)
        let mut slots_to_allocate = 0;

        for (idx, _) in mir.locals.iter().enumerate() {
            let local = Local(idx);
            let classification = self.analysis.classifications[&local];

            match classification {
                LocalClassification::Parameter => {
                    // Parameters map to slots 1..=arity
                    self.local_slots.insert(local, idx);
                }
                LocalClassification::Real => {
                    // Real locals (including non-virtual _0) get slots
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
                    // Virtual, stack-carried, copy-of, and dead locals don't get slots.
                }
            }
        }

        // VM pre-allocates these slots when entering the frame.
        self.real_local_count = slots_to_allocate;
    }

    /// Get current program counter (next instruction index).
    fn current_pc(&self) -> usize {
        self.bytecode.instructions.len()
    }

    /// The line index of the file `span` is in: this function's own, or that
    /// of a file code was inlined from.
    fn line_starts_of(&self, span: Span) -> &[u32] {
        self.target.line_starts_of(span)
    }

    /// Convert a byte offset to a 1-indexed line number.
    fn offset_to_line(line_starts: &[u32], offset: u32) -> usize {
        match line_starts.binary_search(&offset) {
            Ok(idx) => idx + 1,
            Err(idx) => idx,
        }
    }

    /// Normalize a span start offset to avoid leading-newline attribution.
    ///
    /// Some statement spans start at the newline byte preceding the real token.
    /// If `start + 1` is a known line start, prefer that offset.
    fn normalize_span_start_offset(line_starts: &[u32], start: u32) -> u32 {
        if line_starts.binary_search(&(start + 1)).is_ok() {
            start + 1
        } else {
            start
        }
    }

    /// Number the inlined calls `mir`'s blocks belong to and describe each as
    /// the frame a stack trace shows for it (`Bytecode::inline_frames`).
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

    /// The index of `scope_id`'s frame, describing it and its ancestors first
    /// when they are new.
    fn inline_frame(&mut self, scope_id: InlineScopeId, indices: &mut [Option<u32>]) -> u32 {
        if let Some(index) = indices[scope_id.as_usize()] {
            return index;
        }
        let scope = &self.inline_scopes[scope_id.as_usize()];
        // The parent first: the call's line is read in the parent's file.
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

    /// Convert a source span to a display line number.
    ///
    /// Sequence points (statement/terminator boundaries) use normalized start
    /// lines. Non-sequence expression entries fall back to end-line attribution
    /// when a span crosses lines, which avoids collapsing multiline operand
    /// spans to the previous line.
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

    /// Set the current debug span used for subsequent emitted instructions.
    fn set_debug_span(&mut self, span: Option<Span>, sequence_point: bool) {
        self.current_debug_span = span;
        self.pending_sequence_point = sequence_point;
    }

    /// Put back a span saved before pulling operands. A pull that emitted no
    /// instruction has not used the pending sequence point, so it stays.
    fn restore_debug_span(&mut self, span: Option<Span>) {
        self.current_debug_span = span;
    }

    /// Emit a line-table entry for an instruction if needed.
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

    /// Emit an instruction and return its index.
    fn emit(&mut self, instruction: Instruction) -> usize {
        let index = self.bytecode.instructions.len();
        self.bytecode.instructions.push(instruction);
        self.bytecode.meta.push(InstructionMeta { operand: None });
        self.emit_line_table_entry(index);
        // Run-length, like the line table: an entry where the inlined call
        // changes, and none at all in a function nothing was inlined into.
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
        // Superinstruction peepholes (CPython-style, operand-movement only),
        // confined to the current basic block so jump targets / block addresses
        // are never affected:
        //  - StoreVar(slot); LoadVar(slot)  -> StoreVarLoadVar(slot)   (store-keep)
        //  - LoadVar(a);     LoadVar(slot)  -> LoadVar2(a, slot)       (load pair)
        //
        // Skip fusion when a sequence point is pending: the rewrite happens in
        // place on the previous instruction, so it would swallow the new op's
        // sequence point / line entry (the standalone `emit` path below records
        // it). Cheap correctness guard for debugger stepping & line attribution.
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

    /// Emit a store to a (non-captured) local slot, folding `StoreVar(a);
    /// StoreVar(slot)` into `StoreVar2(a, slot)` (`STORE_FAST_STORE_FAST`).
    /// In-place rewrite confined to the current basic block, like
    /// [`Self::emit_load_var`]. `LoadVar(src); LoadConst(k); AddInt;
    /// StoreVar(slot)` with a small int `k` becomes
    /// `AddLocalSmall(slot, src, k)` instead.
    fn emit_store_var(&mut self, slot: usize) {
        if self.try_fuse_add_local_small(slot) {
            return;
        }
        // See `emit_load_var`: don't fuse across a pending sequence point.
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

    /// Fuse the `LoadVar(src); LoadConst(k); AddInt` just emitted, `k` an
    /// int that fits `i8`, with the `StoreVar(dst)` being emitted into
    /// `AddLocalSmall(dst, src, k)`: the shape of `i += 1`.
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
        // `AddInt` is the step that can raise.
        let span = self.span_at(n - 1);
        let inline = self.inline_at(n - 1);
        self.fuse_tail(
            first,
            Instruction::AddLocalSmall(dst, src, addend),
            span,
            inline,
        )
    }

    /// The span a fused instruction that cannot raise a user-visible error
    /// takes when it starts at `first`: the span of a sequence point there,
    /// which it must keep, else `span`.
    fn span_keeping_sequence_point(&self, first: usize, span: Option<Span>) -> Option<Span> {
        self.bytecode
            .line_table
            .iter()
            .rev()
            .take_while(|entry| entry.pc >= first)
            .find(|entry| entry.pc == first && entry.sequence_point)
            .map_or(span, |entry| Some(entry.span))
    }

    /// The source span in effect for the instruction at `index`.
    fn span_at(&self, index: usize) -> Option<Span> {
        self.bytecode
            .line_table
            .iter()
            .rev()
            .find(|entry| entry.pc <= index)
            .map(|entry| entry.span)
    }

    /// The inlined call the instruction at `index` belongs to.
    fn inline_at(&self, index: usize) -> Option<u32> {
        self.bytecode.inline_frame_for_pc(index)
    }

    /// Replace the instructions from `first` on, all in the current basic
    /// block, with the superinstruction `fused`, which takes `span`: the
    /// span of the one replaced step that can raise, so errors keep their
    /// source location. `inline` is the inlined call that step belongs to;
    /// a superinstruction that keeps a sequence point at `first` keeps that
    /// instruction's inlined call with its span. Declines, changing nothing,
    /// when that would drop a sequence point or move one to another span.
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
        // The span and the inlined call come from the same replaced step: a
        // stack trace reads the line from one and the file from the other.
        let inline = if sequence_point.is_some() {
            self.inline_at(first)
        } else {
            inline
        };
        // A statement whose final instruction was replaced now ends in the
        // superinstruction, which runs that instruction's operation.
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
        // No later fusion reaches back past the superinstruction at `first`:
        // every fused shape is made of plain instructions only. The slots
        // seen so far are settled, so each is visited at most once.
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
        // The replaced instructions' entries go with them, and the
        // superinstruction gets one where its inlined call differs from the
        // code before it, as `emit` would have recorded.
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

    /// Set the resolved operand metadata for an already-emitted instruction.
    fn set_operand(&mut self, index: usize, operand: OperandMeta) {
        self.bytecode.meta[index].operand = Some(operand);
    }

    /// Record the slots an already-emitted call through a value or an
    /// interface pushed, which the run time reconciles with its callee's.
    fn record_call_layout(&mut self, index: usize, layout: &baml_type::CallLayout) {
        self.bytecode.call_layouts.insert(index, layout.clone());
    }

    /// Set `OperandMeta::Var` for an instruction if the slot has a name.
    fn set_var_operand(&mut self, inst_idx: usize, slot: usize) {
        if let Some(name) = self.slot_names.get(slot).filter(|n| !n.is_empty()) {
            self.set_operand(inst_idx, OperandMeta::Var(name.clone()));
        }
    }

    /// Add a constant to the pool and return its index.
    fn add_constant(&mut self, value: ConstValue) -> usize {
        // Try to find existing constant
        for (i, existing) in self.bytecode.constants.iter().enumerate() {
            if *existing == value {
                return i;
            }
        }
        self.bytecode.constants.push(value);
        self.bytecode.constants.len() - 1
    }

    /// Emit a jump to target, unless it's a fall-through to the next block.
    ///
    /// Applies jump threading: if the target is an empty goto-only block,
    /// jump directly to its final destination instead.
    ///
    /// Returns true if a jump was emitted, false if it was elided.
    fn emit_jump_unless_fallthrough(&mut self, target: BlockId) -> bool {
        let target = self.resolve_pending_target(target);
        // Check if we can fall through to the next emitted block directly.
        let can_fall_through = match target {
            PendingJumpTarget::Block(block_id) => {
                self.next_block.is_some_and(|next| block_id == next)
            }
            PendingJumpTarget::Trap => false,
        };

        if can_fall_through {
            // No jump needed - fall through will get us there
            false
        } else {
            let jump_idx = self.emit(Instruction::Jump(0));
            self.pending_jumps.push((jump_idx, target));
            true
        }
    }

    /// Select polarity from the actual layout, after redirect resolution.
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

    /// Emit `PopJumpIfTrue` (`jump_if`) or `PopJumpIfFalse`, to be patched,
    /// and return its index. An int comparison just emitted on two locals
    /// (`LoadVar2(a, b); CmpIntOp`) or on a local and a constant
    /// (`LoadVar(a); LoadConst(c); CmpIntOp`) fuses with it into one
    /// compare-and-branch; `PopJumpIfFalse` becomes the negated comparison.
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
                // Nothing in it can raise; it takes the comparison's span,
                // or that of a sequence point it starts with.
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

    /// Emit an unconditional jump to a target, even when the target is the
    /// next emitted MIR block.
    ///
    /// Switch sub-emitters generate multiple bytecode branches inside a single
    /// MIR terminator before the next MIR block is emitted. In that context,
    /// `next_block` fall-through is not valid for an arm body because later
    /// in-terminator comparison/default code sits between the current PC and
    /// the next MIR block.
    fn emit_jump_always(&mut self, target: BlockId) {
        let target = self.resolve_pending_target(target);
        let jump_idx = self.emit(Instruction::Jump(0));
        self.pending_jumps.push((jump_idx, target));
    }

    /// Resolve a MIR block target into an emitted patch target.
    fn resolve_pending_target(&self, target: BlockId) -> PendingJumpTarget {
        let resolved = self.analysis.resolve_jump_target(target);
        if self.dead_unreachable_blocks.contains(&resolved) {
            PendingJumpTarget::Trap
        } else {
            PendingJumpTarget::Block(resolved)
        }
    }

    /// Ensure a shared trap PC exists if any pending targets require it.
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

    // ========================================================================
    // Block Emission
    // ========================================================================

    /// Emit a basic block, recording where its statements and terminator
    /// landed (`Bytecode::block_pcs`).
    fn emit_block(&mut self, block: &BasicBlock) {
        self.current_inline = self.block_inline[block.id.0];
        // Emit all statements. A statement's PC is its last instruction,
        // where its final operation runs: the line bytecode reports for an
        // error it raises. One that emits nothing (a definition inlined at its
        // use) gets its PC where it is inlined (`pull_local`).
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

        // Emit terminator
        if let Some(term) = &block.terminator {
            self.set_debug_span(self.resolve_span(block.terminator_span), true);
            self.terminator_pc = None;
            self.emit_terminator(block.id, term);
            self.bytecode.block_pcs[block.id.0].terminator = self.terminator_pc.take();
        }
    }

    /// Emit a statement (with virtual assignment skipping).
    fn emit_statement(&mut self, kind: &StatementKind) {
        match kind {
            StatementKind::Assign { destination, value } => {
                // Check if this is an assignment to a Virtual, PhiLike, or Dead local
                if let Place::Local(local) = destination {
                    let class = self.analysis.classifications[local];
                    match pull_semantics::local_assign_behavior(class) {
                        LocalAssignBehavior::Skip => {
                            // Skip! Value will be inlined (Virtual/CopyOf) or discarded (Dead).
                            return;
                        }
                        LocalAssignBehavior::EvalNoStore => {
                            // PhiLike/ReturnPhi: evaluate value and keep it on stack.
                            let dest_ty = self.body.locals.get(local.0).map(|decl| decl.ty.clone());
                            self.emit_rvalue_pull(value, dest_ty.as_ref());
                            return;
                        }
                        LocalAssignBehavior::EvalAndStore => {}
                    }
                }

                if self.emit_copy_aware_field_store(destination, value) {
                    return;
                }

                // For field/index stores, push the base object first, then emit the value
                // This sets up the stack correctly for StoreField/StoreArrayElement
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
                        // Evaluate the rvalue, then store to the slot or through the cell.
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
                // Stack: receiver, value, then the interface type — the opcode pops
                // the interface, the value, and the receiver in that order.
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
                    IntrinsicOp::BindType(slot) => {
                        let [value] = args.as_slice() else {
                            unreachable!("`BindType` carries exactly one operand")
                        };
                        self.emit_operand_pull(value);
                        self.emit(Instruction::BindType(*slot as usize));
                    }
                    IntrinsicOp::Log(level) => {
                        // Emit the reserved "$baml_log" event with payload
                        // { level: "<level>", data: <user_arg>, event_name }, where
                        // <user_arg> may be any BAML value.

                        // Save call-site span — walking args may overwrite current_debug_span
                        let call_site_span = self.current_debug_span;

                        // 1. Push event name "$baml_log"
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

                        // 2. Push level value string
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

                        // 3. Push user data argument
                        unwrap_infallible(pull_semantics::walk_call_direct_args(self, args));

                        // 4. Push key "level"
                        let level_key_idx = self.string_object("level");
                        let level_key_const_idx = self
                            .add_constant(ConstValue::Object(ObjectIndex::from_raw(level_key_idx)));
                        let inst = self.emit(Instruction::LoadConst(level_key_const_idx));
                        self.set_operand(
                            inst,
                            OperandMeta::Const(Self::display_string_operand("level")),
                        );

                        // 5. Push key "data"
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

                        // 6. Push the payload map's key/value type tags, then
                        //    allocate the three-entry event envelope.
                        //    The event is a `map<string, unknown>` (string keys;
                        //    heterogeneous values). The VM's `AllocMap` pops the
                        //    value type (top of stack) then the key type (below it)
                        //    before draining the entries, so push key first, value
                        //    second — mirroring the `alloc_map` helper. Omitting
                        //    these tags makes the VM read the entry keys as types.
                        unwrap_infallible(self.load_type(&TyTemplate::from(RealizedTy::string())));
                        unwrap_infallible(self.load_type(&TyTemplate::from(RealizedTy::unknown())));
                        self.emit(Instruction::AllocMap(3));

                        // 7. Restore call-site span and emit SendEvent
                        self.set_debug_span(call_site_span, true);
                        self.emit(Instruction::SendEvent);
                        // The engine pushes `null` after resuming from SendEvent.
                        // Since this is a statement (not an rvalue), discard it.
                        self.emit(Instruction::Pop(1));
                    }
                }
            }
            StatementKind::Nop => {}
        }
    }

    // ========================================================================
    // Pull-Model Emission
    // ========================================================================

    /// Emit an operand using the pull model.
    ///
    /// For Virtual locals, this recursively emits the definition's rvalue inline.
    /// For Real locals, this emits a `LoadVar` instruction.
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

            if self.place_mentions_stack_carried_local(base) {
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

    /// Emit `base.field = base.field <op> rhs` as:
    ///
    /// `base; copy 0; load_field; rhs; op; store_field`
    ///
    /// The generic projection-store path evaluates the destination receiver and
    /// then independently pulls the full rvalue, which re-emits the receiver for
    /// lowered compound assignments. Keeping the receiver on the stack and
    /// duplicating it avoids that second receiver evaluation without changing
    /// the VM's existing `StoreField` stack contract.
    fn emit_copy_aware_field_store(&mut self, destination: &Place, value: &Rvalue) -> bool {
        let Place::Field { base, field } = destination else {
            return false;
        };

        let Rvalue::BinaryOp {
            op,
            kind,
            left,
            right,
        } = value
        else {
            return false;
        };

        match left {
            Operand::Copy(place) | Operand::Move(place) if place == destination => {}
            _ => return false,
        }

        let name = self.resolve_field_name(base, *field);
        unwrap_infallible(pull_semantics::walk_place_pull(self, base));
        self.emit(Instruction::Copy(0));
        unwrap_infallible(self.load_field(*field, &name, base));
        self.emit_operand_pull(right);
        let instruction = self.binary_instruction(*op, *kind, left, right);
        self.emit(instruction);
        unwrap_infallible(self.store_field_value(*field, &name, base));
        true
    }

    /// Emit an rvalue using the pull model.
    fn emit_rvalue_pull(
        &mut self,
        rvalue: &Rvalue,
        dest_ty: Option<&baml_compiler2_mir::RuntimeTy>,
    ) {
        // MakeClosure is handled specially: capture operands must load the cell
        // pointer itself (LoadVar), not dereference through the cell (LoadDeref).
        // Set the flag so pull_local emits LoadVar for captured locals.
        if let Rvalue::MakeClosure {
            lambda_idx,
            captures,
            type_arg_templates,
        } = rvalue
        {
            // Emit LoadType for each type-arg template first (not in closure-capture mode).
            for template in type_arg_templates {
                unwrap_infallible(self.load_type(template));
            }
            // Each capture operand is a bare cell pointer: a captured local's
            // slot (`LoadVar`) or one of this closure's captures (`CaptureRef`).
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
                    // The frame (each slot resolved against the enclosing
                    // frame by `LoadType`), then the receiver on top - the
                    // opcode pops in reverse.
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
            // Stack layout mirrors `VirtualCall`: receiver, then the method-level
            // type args, then the interface type (each resolved against the frame
            // by `LoadType`), then the method name — the opcode pops in reverse.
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
            // Stack layout mirrors `MakeVirtualBoundMethod` with the `Self`
            // TYPE in the receiver's slot: `Self`, then the method-level type
            // args (already `Object::Type` OPERANDS — every one of them a
            // `LoadType` temp, a scoped `let type T = …` slot included),
            // then the interface type, then the method name — the opcode pops
            // in reverse.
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
            // Stack: receiver, then the interface type (resolved against the frame
            // by `LoadType`) — the opcode pops the interface, then the receiver.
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
            let (kind, native_key) =
                baml_bcu::mir::legacy_vm_bridge::inline_op_legacy_vm_builtin(*op);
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
        // `MakeGenericFunction` needs no special handling here (it has no value
        // captures) — `walk_rvalue_pull` emits it uniformly for both the direct
        // and inlined paths.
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

    /// Synthesize legacy VM type arguments for generic container heap ops
    /// whose codegen wrappers tag newly-allocated arrays/maps from
    /// `vm.current_call_type_args()`.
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

    /// Emit a legacy VM call (`CallIndirect`) for an [`baml_bcu::mir::InlineHeapOp`]
    /// or [`baml_bcu::mir::CallHeapOp`].
    ///
    /// Bridges `Rvalue::Heap` and `Terminator::HeapCall` to the untouched
    /// `bex_vm` by minting (and deduplicating) the corresponding builtin
    /// `Object::Function` in the object pool, optionally specializing it with
    /// `type_args` via `MakeGenericFunctionFromValue`, and invoking it via
    /// `CallIndirect`.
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
        // Push value args first (bottom of the `CallIndirect` frame).
        for arg in args {
            self.emit_operand_pull(arg);
        }
        // If generic type args are present, push them beneath the callable so
        // `MakeGenericFunctionFromValue` pops callable then type args and leaves
        // the specialized closure on top of the value args.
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

    /// Push a function reference as a value: a pooled, interned
    /// `Object::GenericFunction` wrapper over the function's global slot
    /// (empty `type_args` for a plain reference). Interning by
    /// (function, `type_args`) over the shared object pool makes identical
    /// references share ONE pooled object → pointer-stable identity
    /// (`greet === greet`, `foo<int> === foo<int>`).
    fn emit_pooled_function_value(
        &mut self,
        func: FuncId,
        type_args: &[baml_compiler2_mir::RealizedTy],
    ) {
        let (gidx, name_str) = self.target.function_slot(func, "undefined function");
        // The pooled object carries runtime heads; anchor once and compare in
        // that space so an existing instantiation is actually recognized.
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
                // Bigints are heap-allocated objects like strings.
                // Push an Object::Bigint into the compile-time objects pool and
                // reference it via ConstValue::Object so that `to_value()` can
                // resolve it to a HeapPtr at load time.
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
                // A plain function reference as a VALUE. Pooled exactly like
                // `Constant::GenericFunction`, with EMPTY type args.
                self.emit_pooled_function_value(*func, &[]);
            }
            Constant::GlobalItem(binding) => {
                // A global variable: read
                // the value `$init` stored in its slot, unwrapped.
                let (slot, name_str) = self.target.global_slot(*binding);
                let inst = self.emit(Instruction::LoadGlobal(slot));
                self.set_operand(inst, OperandMeta::Global(name_str));
            }
            Constant::GlobalInitializer(_) => {
                unreachable!("an initializer is only ever a callee, never a value")
            }
            Constant::GenericFunction { func, type_args } => {
                // `foo<int>` as a value: the same pooled wrapper, carrying its
                // concrete type arguments so calling it seeds `frame.type_args`.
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

    // ========================================================================
    // Store Emission
    // ========================================================================

    /// Emit code to store the top-of-stack value to a place.
    ///
    /// Note: Field and Index stores from statements are handled directly in
    /// `emit_statement` to emit base/index before the value. This function
    /// is primarily used for Call/Await destinations which are always locals.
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
                        // Direct slot store (folds a preceding StoreVar into StoreVar2).
                        self.emit_store_var(self.local_slots[local]);
                    }
                    LocalStoreBehavior::KeepOnStack => {
                        // PhiLike/ReturnPhi: keep value on stack (no-op) - value goes to join/return.
                        // CallResultImmediate: keep value on stack (no-op) - value used immediately.
                    }
                    LocalStoreBehavior::PopValue => {
                        // Virtual, CopyOf, or Dead local - just pop the value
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

    /// A type test of a template that names no class and no enum: a tag
    /// where one exactly represents the test, else the value matcher.
    fn is_type_template(&mut self, ty_template: &TyTemplate) {
        let emit_true = |this: &mut Self| {
            this.emit(Instruction::Pop(1));
            let idx = this.add_constant(ConstValue::Bool(true));
            let inst = this.emit(Instruction::LoadConst(idx));
            this.set_operand(inst, OperandMeta::Const("true".to_string()));
        };
        // Hand the whole template to the VM's value matcher
        // (`type_match::value_matches_template`) via a raw `ConstValue::Type`:
        // it resolves the template's frame refs against `frame.type_args` and
        // relates *invariantly* at generic-argument positions — the element- and
        // arg-discriminating check a coarse type tag cannot express (`int[]` ≠
        // `string[]`, `map<string,int>` ≠ `map<string,string>`, a realized `T[]`).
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
            // Lowering states a class test by declaration
            // (`TypeTest::Class`).
            TyTemplate::Class(..) => {
                unreachable!("a class test reaches the emitter as `TypeTest::Class`")
            }

            // ── Structural (value matcher) ───────────────────────────────────
            // A container (element/key/value may discriminate — a coarse tag
            // would conflate `int[]` with `string[]`; the proven-sufficient
            // coarse test is its own `is_type_tag` sink), a bare frame
            // reference (`T`), an interface existential (membership resolved at
            // runtime against the impl registry — never a compile-time
            // implementor enumeration), an associated projection over a frame
            // base (`(#0 as Holder).Item` — `substitute` reduces it through
            // the registry at test time, which is total: every baked rule
            // carries a binding for every declared member, pinned or
            // defaulted), or a union that may carry any of these: the VM
            // value matcher.
            //
            // Media (`image` / `audio` / `video` / `pdf`) belongs here rather
            // than with the tagless leaves below: there is no type tag for
            // media, but `value_concrete_ty` reports the *primitive*
            // `ConcreteRealizedTy::Media(kind)`, so the value matcher
            // discriminates `image` from `audio` exactly. Routing it to the
            // tagless-leaf fallback instead compiles to constant-FALSE — `v is
            // image` false for every value, and a `match`'s media arm never
            // firing (the last arm swallows the value).
            TyTemplate::List(..)
            | TyTemplate::Map { .. }
            | TyTemplate::Future(..)
            | TyTemplate::TypeArgRef(_)
            | TyTemplate::Interface(..)
            | TyTemplate::AssociatedTypeProjection { .. }
            | TyTemplate::Union(..)
            | TyTemplate::Tuple(..) => emit_structural(self, ty_template),

            // ── Function signatures ──────────────────────────────────────────
            // Signature-precise, via the same value matcher every other
            // structural template uses: it applies the canonical function
            // relation (contravariant parameters, covariant return and
            // throws), and every callable value now reconstructs a faithful
            // function type to compare against — a closure, generic function,
            // or bound method materializes its stored signature templates
            // against the frame it carries. A coarse "is it callable" tag test
            // would answer `true` for a callable of the wrong signature.
            TyTemplate::Function { .. } => emit_structural(self, ty_template),

            // `unknown` is the top type: every value inhabits it, so the test is
            // constant-true. It is a realized *leaf* with no type tag, so without
            // this arm it falls into the tagless-leaf fallback below and compiles
            // to constant-FALSE — silently misrouting every value, not just the
            // valueless ones. (Only refutable positions reach here at all: an
            // exhaustive final `let v: unknown` arm has its test elided.)
            TyTemplate::Unknown => emit_true(self),

            // ── Singleton (literal) ──────────────────────────────────────────
            // A literal type is a set of one, so membership is decided against
            // the value itself, not against a type tag: every tag a literal
            // could name is its *base* type's, which answers `true` for every
            // other inhabitant of that base (`x is One` matching every int when
            // `type One = 1`). `ConstValue::Literal` is the exact test — the
            // specialization of the `ConstValue::Type(Literal)` structural form
            // the algebra would otherwise decide, minus the reconstruction.
            TyTemplate::Literal(literal, _) => {
                let c = self.add_constant(ConstValue::Literal(literal.clone()));
                let inst = self.emit(Instruction::IsType(c));
                self.set_operand(inst, OperandMeta::Const(literal.to_string()));
            }

            // Fully realized leaves keep their exact identity/tag fast path,
            // then use structural matching when no exact fast path exists.
            // This list is exhaustive on purpose: a new template variant must
            // choose its type-test strategy here.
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
                // A fully-realized leaf (primitive, enum, alias, literal, ...):
                // enum-pointer identity for an `Enum`, otherwise its type tag
                // when one exactly represents the test. Tagless leaves use
                // the canonical structural matcher instead of silently
                // compiling to false.
                let realized = <&RealizedTy>::try_from(other)
                    .expect("exhaustive realized-leaf template classification");
                if let RealizedTy::TypeAlias(_) = realized {
                    // Only a RECURSIVE alias survives lowering as a head (a
                    // non-recursive one was expanded); membership in it is
                    // the equirecursive set its definition unfolds to, which
                    // the VM's matcher decides by unfolding the pooled
                    // `Object::TypeAlias` the head binds to at load. An alias
                    // is not a class: the class-object identity test this
                    // arm used to attempt could never find one, so `v is
                    // Tree` compiled to constant false.
                    emit_structural(self, other);
                } else if let RealizedTy::Enum(_) = realized {
                    // Lowering states an enum test by declaration
                    // (`TypeTest::Enum`).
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

    // ========================================================================
    // Terminator Emission
    // ========================================================================

    fn emit_narrow_bind(&mut self, test: &TypeTest, destination: Local) {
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
        }
    }

    /// Emit a terminator.
    fn emit_terminator(&mut self, block: baml_compiler2_mir::BlockId, term: &Terminator) {
        match term {
            Terminator::Goto { target } => {
                // Skip jump if target is the next block (fall-through)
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
                self.emit_narrow_bind(test, *destination);
                self.emit_branch(*then_block, *else_block);
            }

            Terminator::Switch {
                discriminant,
                arms,
                otherwise,
                exhaustive,
                arm_names,
            } => {
                // Each arm's key: a kind's fixed tag, or a class declaration
                // by operand.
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
                        // Value-keyed strategies: every key is a kind.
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
                // Use pull model for return value - if _0 is Virtual, inline it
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
                    // `$init` calling a global's initializer: a direct call
                    // of the slot the tail placed it at.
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
                        // `==`: the VM decides the common pairs in place and
                        // calls the driver for the rest.
                        Instruction::CallEquals(global_callee)
                    } else if thread_local {
                        // A builtin on a thread-local receiver: its lock-free twin.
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
                    // Pulling nested argument producers may install their own
                    // debug spans. Restore the terminator's enclosing call span
                    // on the actual call opcode so native diagnostics identify
                    // the offending call rather than its final nested operand.
                    self.set_debug_span(call_span, false);
                    let inst = self.emit(instruction);
                    self.terminator_pc = Some(inst);
                    self.set_operand(inst, OperandMeta::Callable(func_name));
                    self.emit_store_place(destination);
                    self.emit_jump_unless_fallthrough(*target);
                } else {
                    // A function constant with no global slot here is called
                    // as a value, its arguments already in its own slots.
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
                // The run time reconciles these slots with the callee's.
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
                // Push the method type args then the value args (declared
                // order), then the interface type, then the method name — the
                // layout `OpCode::VirtualCall` expects: it pops the method name,
                // then the interface, then the `ntypeargs` method type args, then
                // reads value arg `self_arg` to resolve the impl at runtime.
                let value_args = &args[..args.len() - usize::from(*has_trace)];
                unwrap_infallible(pull_semantics::walk_call_direct_args(self, value_args));
                // The VM picks the impl from the interface and its input
                // arguments; associated-type bindings are outputs and select
                // nothing, so the operand leaves them out. Without them it is
                // a constant type wherever the input arguments are: an
                // iterator adapter's `self.source.next()` names
                // `Iterator<Item = T>`, which otherwise rebuilds from the
                // frame's type arguments on every call.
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
                // Emit an instruction that will panic at runtime if reached.
                // This should never happen - if it does, there's a bug in the
                // compiler or type system (e.g., non-exhaustive match incorrectly
                // marked as exhaustive).
                self.terminator_pc = Some(self.emit(Instruction::Unreachable));
            }

            Terminator::Spawn {
                plan,
                future,
                resume,
            } => {
                // `Spawn` pops the plan and pushes the task's future. As for
                // calls: the operand may install nested spans; the spawn
                // opcode belongs to the whole spawn expression.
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

            // The raising opcode belongs to the throw itself, not to the last
            // nested span its operand installed.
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
                let (kind, native_key) =
                    baml_bcu::mir::legacy_vm_bridge::call_op_legacy_vm_builtin(*op);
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

    // ========================================================================
    // Jump Patching
    // ========================================================================

    /// Patch all pending jumps with actual addresses.
    fn patch_jumps(&mut self) {
        for (instruction_idx, target) in self.pending_jumps.clone() {
            let target_pc = self.resolve_pending_target_pc(target);
            self.patch_jump_to(instruction_idx, target_pc);
        }
    }

    /// Resolve a pending jump target to a concrete bytecode PC.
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

    /// Patch a specific jump to a specific destination.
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

    /// Patch all pending jump tables with actual offsets.
    #[allow(clippy::cast_possible_wrap)]
    fn patch_jump_tables(&mut self) {
        for pending in std::mem::take(&mut self.pending_jump_tables) {
            let jump_table_pc = pending.jump_table_pc;
            let mut table = pending.table;

            // Patch each arm's offset
            for (value, target) in &pending.arms {
                let target_pc = self.resolve_pending_target_pc(*target);
                let offset = target_pc as isize - jump_table_pc as isize;
                table.set(*value, offset);
            }

            // Patch default offset
            let otherwise_pc = self.resolve_pending_target_pc(pending.otherwise);
            let default_offset = otherwise_pc as isize - jump_table_pc as isize;

            // Store default in the table metadata, not in the instruction
            table.default = default_offset;

            // Update the instruction to reference the final table index
            self.bytecode.instructions[jump_table_pc] = Instruction::JumpTable(pending.table_idx);

            // Store the completed table
            self.bytecode.jump_tables.push(table);
        }
    }

    /// Build the bytecode exception table from the blocks' handler edges.
    ///
    /// Every block names the handler a throw or panic inside it unwinds to
    /// (`BasicBlock::unwind`), so each block contributes one entry over its
    /// exact PC range (adjacent ranges to the same handler are coalesced).
    /// Coverage therefore does not depend on layout: a direct-throw block
    /// that sinks past its handler, or a call-free panic-capable block with
    /// no unwind edge to anchor it, is covered by its own range. Entries
    /// never overlap — a block has one handler — so the VM's innermost-entry
    /// selection has exactly one candidate at any PC.
    ///
    /// `BasicBlock::handling` gives one `HandlerContextEntry` per block the
    /// same way, for the BEP-042 cause chain: a throw there is "during
    /// handling of" the error whose context lives in that handler's landing.
    fn build_exception_table(&mut self, mir: &MirFunctionBody) {
        use bex_vm_types::bytecode::{ExceptionTableEntry, HandlerContextEntry};

        // (start, end, handler) per emitted, non-empty block.
        let mut protected: Vec<(usize, usize, BlockId)> = Vec::new();
        let mut handling: Vec<(usize, usize, BlockId)> = Vec::new();
        for block in &mir.blocks {
            let (Some(&start), Some(&end)) = (
                self.block_addresses.get(&block.id),
                self.block_end_addresses.get(&block.id),
            ) else {
                continue; // block dropped by layout / DCE
            };
            if start >= end {
                continue; // empty block — nothing to cover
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
            // A landing can be an empty redirect block. Native catches need
            // the same resolved handler address as the exception table.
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

    /// Build the bytecode's shield table from the blocks stamped `shielded`
    /// (the bodies of `defer`s): one exact PC range per emitted block,
    /// coalesced where the layout put them back-to-back, sorted by start.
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

    /// Where the VM lands for `handler`: its PC and the slots of its error
    /// and context locals (landing locals are always `Real`).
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

    // ========================================================================
    // Switch Emission Strategies
    // ========================================================================

    /// Emit switch using if-else chain (O(n) comparisons).
    ///
    /// This is the original linear emission strategy.
    ///
    /// If `exhaustive` is true, the last arm's comparison is skipped since
    /// if all previous comparisons failed, the discriminant must match.
    fn emit_switch_if_else(
        &mut self,
        discriminant: &Operand,
        arms: &[(i64, BlockId)],
        otherwise: BlockId,
        exhaustive: bool,
        name_map: &std::collections::HashMap<i64, &str>,
    ) {
        // Single exhaustive arm: no comparison needed, skip the discriminant entirely.
        if exhaustive && arms.len() == 1 {
            self.emit_jump_unless_fallthrough(arms[0].1);
            return;
        }

        // Each arm re-loads the discriminant from the operand instead of
        // keeping it on the stack with copy/pop. This makes each arm
        // self-contained and avoids stack cleanup instructions.
        let num_arms = arms.len();
        for (i, (value, target)) in arms.iter().enumerate() {
            let is_last = i == num_arms - 1;

            // For exhaustive switches, skip the last arm's comparison.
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

    /// Emit switch using jump table (O(1) lookup).
    ///
    /// Creates a jump table for dense integer ranges.
    fn emit_switch_jump_table(
        &mut self,
        discriminant: &Operand,
        arms: &[(i64, BlockId)],
        otherwise: BlockId,
        min: i64,
        max: i64,
        name_map: &std::collections::HashMap<i64, &str>,
    ) {
        // 1. Push discriminant onto stack
        self.emit_operand_pull(discriminant);

        // 2. Create jump table data structure with placeholder offsets
        let table_idx = self.pending_jump_tables.len();
        let mut table = JumpTableData::new(min, max);

        // Populate symbolic names from arm_names
        for (&value, &name) in name_map {
            table.set_name(value, name.to_string());
        }

        // Resolve all jump targets through redirect threading so we don't retain
        // references to skipped redirect-source blocks.
        let resolved_arms: Vec<(i64, PendingJumpTarget)> = arms
            .iter()
            .map(|(value, target)| (*value, self.resolve_pending_target(*target)))
            .collect();
        let resolved_otherwise = self.resolve_pending_target(otherwise);

        // 3. Emit JumpTable instruction (default is stored in JumpTableData, patched later)
        let jump_table_pc = self.emit(Instruction::JumpTable(table_idx));

        // 4. Record pending jump table for patching
        self.pending_jump_tables.push(PendingJumpTable {
            table_idx,
            jump_table_pc,
            arms: resolved_arms,
            otherwise: resolved_otherwise,
            table,
        });
    }

    /// Emit switch through a switch table + dense jump table.
    ///
    /// `DenseTag` remaps the sparse value to the dense `[0, K-1]` index of
    /// its arm through the table; a subsequent `JumpTable` dispatches on the
    /// dense index. `DenseTag` pushes `-1` for a value no key matches, which
    /// falls to the jump table's default arm.
    ///
    /// The table states the keys in arm order and nothing else: whoever lays
    /// the unit into an image solves it
    /// ([`SwitchDispatch::solved`](bex_vm_types::bytecode::SwitchDispatch::solved))
    /// after relocating the keys, so a kind key and a declaration key take
    /// one road.
    #[allow(clippy::cast_possible_wrap)]
    fn emit_switch_table(
        &mut self,
        discriminant: &Operand,
        arms: &[(SwitchKey, BlockId)],
        otherwise: BlockId,
        name_map: &std::collections::HashMap<SwitchKey, &str>,
    ) {
        // 1. Push discriminant (type tag) onto stack — consumed by DenseTag.
        self.emit_operand_pull(discriminant);

        // 2. Store the table in bytecode and emit the DenseTag instruction.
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

        // 3. Emit a dense JumpTable over [0, K-1].
        //    The DenseTag output is dense by construction, so this is always
        //    a compact table with no holes. We emit the JumpTable directly
        //    (not via emit_switch_jump_table) because the dense index is
        //    already on the stack from DenseTag — we must not re-push the
        //    original discriminant.
        let k = arms.len();
        let dense_min = 0i64;
        let dense_max = (k - 1) as i64;

        let jt_table_idx = self.pending_jump_tables.len();
        let mut jt = JumpTableData::new(dense_min, dense_max);

        // Set symbolic names from the original arm names.
        for (dense_idx, (key, _)) in arms.iter().enumerate() {
            if let Some(&name) = name_map.get(key) {
                jt.set_name(dense_idx as i64, name.to_string());
            }
        }

        // Build dense arm mapping: dense_index → original BlockId.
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

    // ========================================================================
    // Switch helpers
    // ========================================================================

    /// Resolve a label for a switch arm value from the name map,
    /// falling back to the integer's string representation.
    fn switch_label(value: i64, name_map: &std::collections::HashMap<i64, &str>) -> String {
        name_map
            .get(&value)
            .map(|n| (*n).to_string())
            .unwrap_or_else(|| value.to_string())
    }

    // ========================================================================
    // Helpers
    // ========================================================================

    /// Convert MIR `BinOp` to VM instruction.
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

    /// Convert MIR `UnaryOp` to VM instruction.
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

    /// Build local variable name mapping from MIR and slot assignments.
    ///
    /// Returns a flat `Vec<String>` mapping slot indices to variable names.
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

    /// Build lexical-scope metadata for user-visible locals.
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

    /// Emit a `MakeClosure` bytecode instruction with the given counts.
    ///
    /// This is the underlying implementation called by both the `PullSink`
    /// trait methods (`make_closure` and `make_closure_with_type_args`).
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
                // Attribute inlined virtual loads to their defining statement,
                // then give the consumer back its own span: the instruction that
                // uses this operand (a division, a call) belongs to the consuming
                // expression, not to its last inlined operand.
                let consumer_span = self.current_debug_span;
                self.set_debug_span(self.def_span_for_local(local), false);
                // Likewise the inlined call: an error the definition raises
                // is raised by the code it was written in.
                let consumer_inline = self.current_inline;
                if let Some(def) = self.analysis.def_use[&local].def.as_ref() {
                    self.current_inline = self.block_inline[def.block.0];
                }
                let start = self.current_pc();
                // Inline the definition rvalue at use site.
                let rvalue = self.analysis.def_use[&local]
                    .def
                    .as_ref()
                    .map(|def| def.rvalue.clone())
                    .unwrap_or_else(|| panic!("virtual local {local} without definition"));
                // MakeClosure, MakeBoundMethod, MakeVirtualBoundMethod, and
                // VirtualFieldAccess are materialized only by `emit_rvalue_pull`
                // (`walk_rvalue_pull` panics on them), so route through it.
                // Class aggregates may use emitter-only spread helpers, so they
                // also need to flow through `emit_rvalue_pull` when inlined.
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
                // Copy propagation: load from source slot directly.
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
                // The slot's value; for a captured local that is its cell
                // pointer, which only a closure capture operand reads bare.
                self.emit_load_var(self.local_slots[&local]);
                LocalPullAction::Done
            }
        };

        Ok(action)
    }

    fn load_field(&mut self, field: usize, name: &str, base: &Place) -> Result<(), Self::Error> {
        let thread_local = self.thread_local(base);
        // `LoadVar(slot); LoadField(field)` becomes `LoadVarField(slot,
        // field)`, which takes the field load's span. A field load raises
        // only internal errors (a well-typed program cannot reach them), so
        // a statement-start sequence point on the `LoadVar` keeps its span.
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

    fn load_index(
        &mut self,
        kind: IndexKind,
        base: &Place,
        index: Local,
    ) -> Result<(), Self::Error> {
        match kind {
            IndexKind::Tuple => {
                let slot = self
                    .constant_index(index)
                    .and_then(|index| usize::try_from(index).ok())
                    .expect("tuple projection has a constant slot");
                self.emit(Instruction::LoadTupleField(slot));
            }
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

    /// `int_to_bigint` is a move: the bigint instructions accept an `int`
    /// operand.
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
        // Push the (frame-resolved) element type on top of the `len` elements;
        // the VM's `AllocArray` pops it before draining the values, mirroring how
        // `AllocInstance` consumes its leading type args.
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
        // Store the byte data as a compile-time constant template, then deep-copy
        // it to produce a mutable TLAB allocation (matching array literal semantics).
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
        // Push key then value type on top of the entries; the VM's `AllocMap`
        // pops value then key before processing the pairs.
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
        // MIR `Rvalue::Len` → dedicated ContainerLen opcode (no function call overhead).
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
            // ── Class check ──────────────────────────────────────────────────
            // Every class (monomorphic `Foo`, concrete `Foo<int>`, or generic
            // `Foo<T>`) is tested against the declaration lowering resolved.
            // Non-empty args → `ClassWithTypeArgs` so the VM compares each arg
            // invariantly; empty args → class-pointer identity.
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
            // Enum-pointer identity: `is Color` tests the value's enum object,
            // so it discriminates `Color` from `Status` — the shared `ENUM`
            // type tag cannot.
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
        // The proven coarse-tag test: identical `IsType`-against-`Int` bytecode
        // to the tag checks `is_type` emits for realized leaves. The operand
        // meta reproduces the strings the wildcarded container templates used
        // to render (`_[]` / `map<_, _>`) so bytecode display stays stable
        // across the `IsTypeTag` re-home; `PANIC` is a catch's panic test.
        let c = self.add_constant(ConstValue::Int(tag));
        let inst = self.emit(Instruction::IsType(c));
        let meta = match tag {
            baml_type::typetag::LIST => "_[]".to_string(),
            baml_type::typetag::MAP => "map<_, _>".to_string(),
            baml_type::typetag::PANIC => "baml.errors.Panic".to_string(),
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
        // For per-package emit this is `0` (rewritten by the linker); for
        // linked-program emit it is the final package ordinal.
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
        // The callable value and `ntypeargs` `Object::Type` values are already
        // on the stack (pushed by `walk_rvalue_pull`); just emit the opcode.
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
            .resolve_place_field_name(self.body, base, field_idx, &|index| {
                self.constant_index(index)
            })
            .unwrap_or_else(|| format!("{field_idx}"))
    }

    fn class_field_name(&self, class: TypeDefId, field_idx: usize) -> String {
        self.target
            .class_field_name(class, field_idx)
            .unwrap_or_else(|| format!("{field_idx}"))
    }
}

impl<T: EmitTarget> StackifyCodegen<'_, '_, T> {
    /// `AllocInstance` for `class`: the `PullSink::alloc_class_instance`
    /// implementation above and the field-copy-set route share it.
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
            IndexKind::Tuple => {
                unreachable!("tuple slots are immutable: the checker rejects a store to one")
            }
        };
        Ok(())
    }

    fn pop_values(&mut self, n: usize) -> Result<(), Self::Error> {
        self.emit(Instruction::Pop(n));
        Ok(())
    }
}

pub(crate) fn tuple_slot_type<N: Clone + PartialEq>(
    base: &baml_type::RuntimeTy<N>,
    index: Option<i64>,
) -> Option<baml_type::RuntimeTy<N>> {
    match base {
        baml_type::RuntimeTy::Tuple(elements) => match index {
            Some(index) => elements.get(usize::try_from(index).ok()?).cloned(),
            None => {
                let (first, rest) = elements.split_first()?;
                rest.iter().all(|e| e == first).then(|| first.clone())
            }
        },
        baml_type::RuntimeTy::Union(members) => {
            let mut slots: Vec<baml_type::RuntimeTy<N>> = Vec::new();
            for member in members {
                let slot = tuple_slot_type(member, index)?;
                if !slots.contains(&slot) {
                    slots.push(slot);
                }
            }
            match slots.len() {
                0 => None,
                1 => slots.pop(),
                _ => Some(baml_type::RuntimeTy::Union(slots.into())),
            }
        }
        _ => None,
    }
}

/// The coarse `IsType` type tag for a realized leaf type, or `None` for a type
/// with no representable tag (classes take the pointer-identity path instead).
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
        // A literal type has no type tag. Tags name base types, and a literal
        // is a strict subset of its base, so its base's tag over-accepts every
        // other inhabitant — `1` would admit any int. Literal membership is
        // decided by `ConstValue::Literal` in `is_type` above, which never
        // reaches here; returning `None` keeps that the only answer rather than
        // leaving a wrong one for the next caller to find.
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

// ============================================================================
// Public Entry Points & Salsa PackageEmitTarget
// ============================================================================

/// Whether `term` is a call the emitter runs with `SysOp`: its callee is a
/// function declared IO `rust function`, and its operands are that
/// function's own layout (no checked layout, no trace, no leading type
/// arguments).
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

/// Compile a MIR function body to bytecode using stackification over any
/// Salsa-free [`EmitTarget`].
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

/// Salsa-backed [`EmitTarget`] used by per-package [`crate::emit_package`].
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

    fn resolve_place_type(
        &self,
        body: &MirFunctionBody,
        place: &Place,
        const_index: &dyn Fn(Local) -> Option<i64>,
    ) -> Option<DeclRuntimeTy> {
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
                let base_ty = self.resolve_place_type(body, base, const_index)?;
                match &base_ty {
                    DeclRuntimeTy::Class(tn, _) => self
                        .class_fields_for(self.refs.class_ref(tn)?)?
                        .get(*field)
                        .map(|(_, field_type)| field_type.clone()),
                    _ => None,
                }
            }
            Place::Index {
                base,
                index,
                kind: IndexKind::Tuple,
            } => {
                let base_ty = self
                    .resolve_place_type(body, base, const_index)?
                    .strip_null();
                tuple_slot_type(&base_ty, const_index(*index))
            }
            Place::Index { base, .. } => {
                let base_ty = self.resolve_place_type(body, base, const_index)?;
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
            source_file: crate::relative_source_path(db, file),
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
        const_index: &dyn Fn(Local) -> Option<i64>,
    ) -> Option<String> {
        let class = match self.resolve_place_type(body, base, const_index) {
            Some(DeclRuntimeTy::Class(tn, _)) => self.refs.class_ref(&tn),
            _ => None,
        }?;
        self.lookup_class_field_name(class, field_idx)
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

/// Compile a MIR function body to bytecode using stackification (per-package Salsa lane).
///
/// This is the entry point for `emit_package`; delegates 100% of instruction
/// selection to [`compile_mir_function_with`] via [`PackageEmitTarget`].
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

    /// Pin `switch_discriminant_pulls` to each strategy's emitted pull count —
    /// the contract the stack-carry simulation rejects candidates against. A
    /// drift here (a strategy pulling more or less than reported) recreates
    /// the stray-pop miscompile: pulls 2..N of an if-else chain popping
    /// unrelated stack slots under a stack-carried discriminant.
    #[test]
    fn switch_discriminant_pull_counts_per_strategy() {
        use super::{MirSwitchKey, switch_discriminant_pulls};
        let arms = |values: &[i64]| -> Vec<(MirSwitchKey, BlockId)> {
            values
                .iter()
                .map(|&v| (MirSwitchKey::Int(v), BlockId(0)))
                .collect()
        };

        // If-else chain (< 4 arms): one pull per emitted comparison; the
        // exhaustive final arm is elided, and its no-comparison forms (no
        // arms; a single exhaustive arm) pull zero times.
        assert_eq!(switch_discriminant_pulls(&arms(&[0, 1, 2]), false), 3);
        assert_eq!(switch_discriminant_pulls(&arms(&[0, 1, 2]), true), 2);
        assert_eq!(switch_discriminant_pulls(&arms(&[0, 1]), true), 1);
        assert_eq!(switch_discriminant_pulls(&arms(&[0]), true), 0);
        assert_eq!(switch_discriminant_pulls(&arms(&[]), false), 0);
        assert_eq!(switch_discriminant_pulls(&arms(&[]), true), 0);

        // Dense 4+ arms: jump table, single pull.
        assert_eq!(switch_discriminant_pulls(&arms(&[0, 1, 2, 3]), false), 1);
        // Sparse 4+ arms: switch table, single pull.
        assert_eq!(
            switch_discriminant_pulls(&arms(&[10, 2000, 300_000, 40_000_000]), false),
            1
        );
    }

    #[test]
    fn tuple_slot_type_selects_and_joins_slots() {
        use baml_compiler2_mir::RuntimeTy;

        use super::tuple_slot_type;
        let pair = |a: RuntimeTy, b: RuntimeTy| RuntimeTy::Tuple(vec![a, b].into());

        let direct = pair(RuntimeTy::int(), RuntimeTy::string());
        assert_eq!(tuple_slot_type(&direct, Some(0)), Some(RuntimeTy::int()));
        assert_eq!(tuple_slot_type(&direct, Some(1)), Some(RuntimeTy::string()));
        assert_eq!(tuple_slot_type(&direct, Some(2)), None);
        assert_eq!(tuple_slot_type(&direct, Some(-1)), None);
        assert_eq!(tuple_slot_type(&direct, None), None);
        assert_eq!(
            tuple_slot_type(&pair(RuntimeTy::int(), RuntimeTy::int()), None),
            Some(RuntimeTy::int())
        );

        let agreeing = RuntimeTy::union([
            direct.clone(),
            RuntimeTy::Tuple(vec![RuntimeTy::int()].into()),
        ]);
        assert_eq!(tuple_slot_type(&agreeing, Some(0)), Some(RuntimeTy::int()));
        assert_eq!(tuple_slot_type(&agreeing, Some(1)), None);

        let differing = RuntimeTy::union([direct, pair(RuntimeTy::float(), RuntimeTy::string())]);
        assert_eq!(
            tuple_slot_type(&differing, Some(0)),
            Some(RuntimeTy::union([RuntimeTy::int(), RuntimeTy::float()]))
        );
        assert_eq!(
            tuple_slot_type(&differing, Some(1)),
            Some(RuntimeTy::string())
        );

        let mixed = RuntimeTy::union([
            pair(RuntimeTy::int(), RuntimeTy::int()),
            RuntimeTy::string(),
        ]);
        assert_eq!(tuple_slot_type(&mixed, Some(0)), None);
    }
}
