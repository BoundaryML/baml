//! Concrete, Salsa-free, `'static` MIR data structures for `.bcu` modules.
//!
//! Mirrors `baml_compiler2_mir::ir` and `impl_rules` 1-to-1 with every
//! database-bound identity replaced by a `u32` symbol table index
//! ([`TypeDefId`], [`GlobalId`], [`FuncId`]) and every `baml_base::Span`
//! replaced by [`BcuSpan`].

pub mod cfg;
pub mod heap_op;
pub mod memory;
pub mod passes;
pub mod text;
pub mod visit;

use std::fmt;

use baml_base::{Name, RustDirectives};
pub use baml_type::{BuiltinKind, CallLayout, ClassCrossing, FunctionParamMode};
use borsh::{BorshDeserialize, BorshSerialize};
pub use heap_op::{
    AllocHeapOp, BuiltinEscapeEffect, CallHeapOp, FallibleHeapOp, HeapEscapeEffect,
    HeapEscapeReturn, InPlaceMutAllocHeapOp, InPlaceMutHeapOp, InlineHeapOp, PureHeapOp,
    SuspendHeapOp, builtin_escape_effect, builtin_escape_effects,
};
pub use visit::{BlockUse, FuncUse, GlobalUse, LocalUse, MirVisitor, MirVisitorMut, PlaceUse};

use crate::ids::{BcuSpan, FuncId, GlobalId, TypeDefId};

/// MIR's runtime type, headed by a module-local/imported [`TypeDefId`].
pub type RuntimeTy = baml_type::RuntimeTy<TypeDefId>;

/// Concrete (type-variable-free) runtime type, headed by [`TypeDefId`].
pub type RealizedTy = baml_type::RealizedTy<TypeDefId>;

/// Frame-parameterized type template, headed by [`TypeDefId`].
pub type TyTemplate = baml_type::TyTemplate<TypeDefId>;

/// Frame-parameterized interface template, headed by [`TypeDefId`].
pub type TyTemplateInterface = baml_type::TyTemplateInterface<TypeDefId>;

/// Runtime interface constraint, headed by [`TypeDefId`].
pub type RuntimeInterface = baml_type::RuntimeInterface<TypeDefId>;

/// Deterministic Borsh adapter for `f64` constants.
///
/// Standard `borsh` rejects `NaN` on serialize; encoding IEEE-754 bits with a
/// canonical quiet-NaN representation preserves `-0.0`, `+0.0`, infinities,
/// subnormals, and NaN deterministically across platforms.
mod borsh_f64_bits {
    use std::io::{Read, Write};

    use borsh::{BorshDeserialize, BorshSerialize};

    #[allow(clippy::trivially_copy_pass_by_ref)] // Required by borsh `serialize_with` signature.
    pub(super) fn serialize<W: Write>(value: &f64, writer: &mut W) -> std::io::Result<()> {
        let bits = if value.is_nan() {
            f64::NAN.to_bits()
        } else {
            value.to_bits()
        };
        BorshSerialize::serialize(&bits, writer)
    }

    pub(super) fn deserialize<R: Read>(reader: &mut R) -> std::io::Result<f64> {
        let bits = u64::deserialize_reader(reader)?;
        Ok(f64::from_bits(bits))
    }
}

// ============================================================================
// Optimization Level
// ============================================================================

/// Optimization level controlling MIR lowering and bytecode emission.
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    BorshSerialize,
    BorshDeserialize,
)]
pub enum OptLevel {
    Zero,
    #[default]
    One,
    Two,
}

impl OptLevel {
    /// Compact `u8` tag for crossing Salsa/FFI boundaries without depending on `salsa`.
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Zero => 0,
            Self::One => 1,
            Self::Two => 2,
        }
    }

    /// Reconstruct an [`OptLevel`] from [`Self::as_u8`].
    pub const fn from_u8(raw: u8) -> Self {
        match raw {
            0 => Self::Zero,
            1 => Self::One,
            _ => Self::Two,
        }
    }
}

// ============================================================================
// Identifiers
// ============================================================================

/// Borsh for a `usize` index that is stored as a `u32`.
macro_rules! borsh_index_as_u32 {
    ($index:ident) => {
        impl BorshSerialize for $index {
            fn serialize<W: std::io::Write>(&self, writer: &mut W) -> std::io::Result<()> {
                let index = u32::try_from(self.0)
                    .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
                index.serialize(writer)
            }
        }

        impl BorshDeserialize for $index {
            fn deserialize_reader<R: std::io::Read>(reader: &mut R) -> std::io::Result<Self> {
                Ok(Self(u32::deserialize_reader(reader)? as usize))
            }
        }
    };
}

/// Unique identifier for a basic block within a function.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockId(pub usize);

borsh_index_as_u32!(BlockId);

impl fmt::Display for BlockId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "bb{}", self.0)
    }
}

/// Unique identifier for a local variable or temporary.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Local(pub usize);

borsh_index_as_u32!(Local);

impl fmt::Display for Local {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "_{}", self.0)
    }
}

/// Index into [`MirFunction::inline_scopes`].
#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize,
)]
pub struct InlineScopeId(pub u32);

impl InlineScopeId {
    /// Construct an inline-scope index.
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    /// Index as a `usize` for slice lookup.
    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }
}

// ============================================================================
// Function Metadata Leaf Enums
// ============================================================================

/// What kind of model-facing function this is, when it is one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum FunctionMeta {
    /// An `ai.Client.invoke` implementation, or the step that settles a
    /// stream's turn.
    ModelInvoke,
}

/// Provenance of a function in the compiler/runtime pipeline.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum FunctionOrigin {
    #[default]
    UserDefined,
    Internal,
    Builtin,
    /// Synthesized by the auto-derive pass (e.g. `to_json` / `from_json`).
    AutoDerive,
    /// A `macro function`: only the compiler calls it, when it compiles the code
    /// that uses it. That code can be of another package.
    Macro,
}

impl FunctionOrigin {
    /// Whether users can list this function and call it by its name.
    pub const fn is_user_callable(self) -> bool {
        matches!(self, Self::UserDefined | Self::AutoDerive)
    }

    /// Whether another package can link to this function by its name.
    pub const fn is_exported(self) -> bool {
        !matches!(self, Self::Internal)
    }

    pub const fn is_auto_derived(self) -> bool {
        matches!(self, Self::AutoDerive)
    }
}

/// What a synthetic child function was lowered from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum SyntheticKind {
    /// A lambda expression.
    Lambda,
    /// A tagged template's body closure.
    Tagged,
}

// ============================================================================
// Function
// ============================================================================

/// What the VM lands in a handler block with: the frame slots it writes the
/// caught error and its `baml.errors.Context` into before jumping to the
/// block.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct Landing {
    pub error_local: Local,
    pub context_local: Local,
}

/// The bytecode body of a MIR function — blocks, locals, and capture types.
#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
pub struct MirFunctionBody {
    /// All basic blocks in the function.
    #[borsh(deserialize_with = "numbered_blocks")]
    pub blocks: Vec<BasicBlock>,
    /// Entry block index (always `BlockId(0)` by convention).
    pub entry: BlockId,
    /// Local variable declarations.
    pub locals: Vec<LocalDecl>,
    /// The declared type of the value behind each capture (`*capture[i]`) a
    /// lambda's body reads or writes, by capture index.
    pub captures: Vec<Option<RuntimeTy>>,
}

/// Decodes a body's blocks, giving each the id of its position.
fn numbered_blocks<R: std::io::Read>(reader: &mut R) -> std::io::Result<Vec<BasicBlock>> {
    let mut blocks = Vec::<BasicBlock>::deserialize_reader(reader)?;
    for (index, block) in blocks.iter_mut().enumerate() {
        block.id = BlockId(index);
    }
    Ok(blocks)
}

/// The declarations a body's places are typed by: its locals and the values
/// behind its captures.
#[derive(Clone, Copy)]
pub struct Declared<'a> {
    pub locals: &'a [LocalDecl],
    pub captures: &'a [Option<RuntimeTy>],
}

impl Declared<'static> {
    /// No declarations: what a constant's type is read with.
    pub const NONE: Self = Declared {
        locals: &[],
        captures: &[],
    };
}

impl MirFunctionBody {
    /// Get a basic block by ID.
    pub fn block(&self, id: BlockId) -> &BasicBlock {
        &self.blocks[id.0]
    }

    /// Get a local declaration by ID.
    pub fn local(&self, id: Local) -> &LocalDecl {
        &self.locals[id.0]
    }

    /// The declarations this body's places are typed by.
    pub fn declared(&self) -> Declared<'_> {
        Declared {
            locals: &self.locals,
            captures: &self.captures,
        }
    }

    /// The handler blocks — those some block unwinds to — with what the VM
    /// lands in each with.
    pub fn handlers(&self) -> impl Iterator<Item = (BlockId, Landing)> + '_ {
        self.blocks
            .iter()
            .filter_map(|block| block.landing.map(|landing| (block.id, landing)))
    }

    /// Iterate `(handler_block, error_local)` pairs, one per handler.
    pub fn unwind_error_locals(&self) -> impl Iterator<Item = (BlockId, Local)> + '_ {
        self.handlers()
            .map(|(handler, landing)| (handler, landing.error_local))
    }
}

/// Disjoint native metadata for a `rust function` declaration.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct RustFnMeta {
    /// `None` for bare `rust function` (default crate); `Some(name)` for `rust "<name>" function`.
    pub crate_name: Option<Name>,
    /// `//rust:async`, `//rust:allow_object_writes`
    pub directives: RustDirectives,
}

/// Whether a MIR function has a bytecode body or is a Rust-bound builtin.
#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
#[allow(non_snake_case)]
pub enum MirFunctionKind {
    /// Has a body that will be compiled to bytecode.
    Bytecode(MirFunctionBody),
    /// Rust-bound builtin — `SysOp` (Io) or `NativeUnresolved` (Vm).
    Builtin {
        kind: BuiltinKind,
        /// Native-dispatch key for `rust function` / IO `rust function`
        /// bodies, carried here so backends do not need Salsa `native_key_for`.
        native_key__vm_only: Option<String>,
        /// Native metadata for `rust function` declarations (`Some(...)` for
        /// every `rust function`, `None` for `builtin function` compiler
        /// intrinsics).
        rust: Option<RustFnMeta>,
    },
}

/// Runtime signature metadata stamped onto a compiled `Function` object.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct RuntimeSignature {
    /// Parameter names, in declaration order.
    pub param_names: Vec<String>,
    /// Parameter types, parallel to `param_names`, as templates over the
    /// callee frame's De Bruijn type-arg slots.
    pub param_types: Vec<TyTemplate>,
    /// Whether each parameter has a default, parallel to `param_names`.
    pub param_has_default: Vec<bool>,
    /// The return type, as a template over the callee frame's type-arg slots.
    pub return_type: TyTemplate,
    /// The throws type, as a template over the callee frame's type-arg slots.
    pub throws_type: TyTemplate,
    /// The declaration's joined `///` doc-comment lines, if any.
    pub docstring: Option<String>,
    /// Display strings for the generic type parameters (`T extends Bound`).
    pub display_type_params: Vec<String>,
    /// Name of each type-argument slot in the callee frame, in slot order.
    pub type_param_names: Vec<String>,
    /// Interface bounds, parallel to the callee frame's De Bruijn generic
    /// parameter slots.
    pub generic_param_bounds: Vec<Vec<RuntimeInterfaceBound>>,
    /// Display strings for the parameter types, parallel to `param_names`.
    pub display_param_types: Vec<String>,
    /// Display string for the return type.
    pub display_return_type: String,
}

/// Loc-free, templated form of one declared generic interface bound.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize)]
pub struct RuntimeInterfaceBound {
    pub interface: TypeDefId,
    pub args: Vec<TyTemplate>,
    pub assoc: Vec<(Name, TyTemplate)>,
}

/// A function represented as a control flow graph.
#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
pub struct MirFunction {
    /// Parameter count.
    pub arity: usize,
    /// Source span for error reporting.
    pub span: Option<BcuSpan>,
    /// Whether this function has bytecode or is a builtin.
    pub kind: MirFunctionKind,
    /// Child lambda / tagged-template functions defined inside this function's
    /// body, indexed by `lambda_idx` in [`Rvalue::MakeClosure`].
    pub lambdas: Vec<MirFunction>,
    /// For a child function stored inside `lambdas`, its `(kind, ordinal)`
    /// within its enclosing parent (`None` for top-level module functions).
    pub synthetic: Option<(SyntheticKind, u32)>,
    /// For a child function, the index of the type parameter of each
    /// `let type T = ..` in scope where it was made, in slot order. They hold
    /// the slots of its frame after the enclosing function's own.
    pub scoped_type_params: Vec<u32>,
    /// The value slots the function reads, one per declared parameter.
    pub layout: CallLayout,
    /// Runtime signature metadata, populated for all local functions and
    /// lambdas so backends do not need Salsa `runtime_signature` queries.
    pub signature: Option<RuntimeSignature>,
    /// Provenance of this function in the compiler/runtime pipeline.
    pub origin: FunctionOrigin,
    /// Model-facing function metadata (`ModelInvoke`), if any.
    pub body_meta: Option<FunctionMeta>,
    /// Compiler/stdlib forwarding entry: hold controls without an automatic span.
    pub trace_passthrough: bool,
    /// Whether this function carries a `@trace(...)` declaration hook
    /// (direct calls emit `Instruction::CallHooked`).
    pub has_trace_hook: bool,
    /// Flat table of inline call scopes referenced by [`BasicBlock::inline`].
    /// Empty at O0; populated post-link by the inliner.
    pub inline_scopes: Vec<InlineScope>,
}

impl MirFunction {
    /// Append an [`InlineScope`] to this function's table and return its ID.
    pub fn push_inline_scope(&mut self, scope: InlineScope) -> InlineScopeId {
        let id = InlineScopeId::new(
            u32::try_from(self.inline_scopes.len()).expect("inline_scopes fit u32"),
        );
        self.inline_scopes.push(scope);
        id
    }
}

/// Walk `scope_id` and its ancestors in `scopes` (innermost first), bounded
/// against cycles even on unvalidated input.
pub fn inline_scope_chain(
    scopes: &[InlineScope],
    scope_id: InlineScopeId,
) -> impl Iterator<Item = &InlineScope> {
    let mut current = Some(scope_id);
    let mut remaining = scopes.len();
    std::iter::from_fn(move || {
        let id = current?;
        if remaining == 0 {
            return None;
        }
        remaining -= 1;
        let scope = scopes.get(id.as_usize())?;
        current = scope.parent;
        Some(scope)
    })
}

/// Identifies the callee of an [`InlineScope`]: a module-level function or a
/// synthetic child closure inside one.
#[derive(Debug, Clone, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum InlineCallee {
    /// A module-level function ([`FuncId`]).
    Func(FuncId),
    /// A call-site-sensitive `inline function` (which has no standalone `.bcu` slot).
    Inline {
        /// Display name for stack traces (e.g. `"my_pkg.assert_positive"`).
        name: String,
        /// Source file of the `inline function` definition, if available.
        file: Option<crate::ids::BcuFileId>,
    },
    /// The `ordinal`-th synthetic child of `kind` lowered inside `parent`.
    Synthetic {
        parent: Box<InlineCallee>,
        kind: SyntheticKind,
        ordinal: u32,
    },
}

impl InlineCallee {
    /// Construct a synthetic child callee under `parent`.
    pub fn synthetic(parent: InlineCallee, kind: SyntheticKind, ordinal: u32) -> Self {
        Self::Synthetic {
            parent: Box::new(parent),
            kind,
            ordinal,
        }
    }

    /// The top-level module [`FuncId`] enclosing this callee, if backed by a `.bcu` slot.
    pub fn root_func(&self) -> Option<FuncId> {
        let mut current = self;
        loop {
            match current {
                Self::Func(id) => return Some(*id),
                Self::Inline { .. } => return None,
                Self::Synthetic { parent, .. } => current = parent,
            }
        }
    }
}

/// The call an inlined basic block stands in for.
///
/// Stored flat in [`MirFunction::inline_scopes`] and linked by [`InlineScopeId`].
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct InlineScope {
    /// The function the block was copied from.
    pub callee: InlineCallee,
    /// The span of the call the copy replaced, in the caller's source.
    pub call_span: Option<BcuSpan>,
    /// The scope of the block that held the call, when that block was itself
    /// inlined (index into [`MirFunction::inline_scopes`]).
    pub parent: Option<InlineScopeId>,
}

// ============================================================================
// Local Declaration
// ============================================================================

/// Declaration of a local variable or temporary.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalDecl {
    /// Variable name (`None` for compiler temporaries).
    pub name: Option<Name>,
    /// Type of this local.
    pub ty: RuntimeTy,
    /// Whether a nested closure captures this local.
    pub is_captured: bool,
    /// Whether the caller may have passed nothing here (defaulted parameter).
    pub maybe_omitted: bool,
    /// Whether this local is declared `unknown` because the program gives the
    /// value it holds the type `unknown`.
    pub checked_unknown: bool,
}

// ============================================================================
// Basic Block
// ============================================================================

/// A basic block: a sequence of statements ending with a terminator.
#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
pub struct BasicBlock {
    /// The block's index in [`MirFunctionBody::blocks`]. It is not stored:
    /// decoding a body numbers its blocks.
    #[borsh(skip)]
    pub id: BlockId,
    /// Statements executed in order.
    pub statements: Vec<Statement>,
    /// How this block exits (required after construction).
    pub terminator: Option<Terminator>,
    /// Source span for the terminator.
    pub terminator_span: Option<BcuSpan>,
    /// Handler a throw or panic raised anywhere in this block unwinds to.
    pub unwind: Option<BlockId>,
    /// Innermost handler whose body this block is lexically part of.
    pub handling: Option<BlockId>,
    /// Set on a handler block: what the VM lands here with.
    pub landing: Option<Landing>,
    /// Whether this block is part of a `defer` body (shielded from cancellation).
    pub shielded: bool,
    /// Set on a block copied by the inliner: index into
    /// [`MirFunction::inline_scopes`]. `None` for the function's own code.
    pub inline: Option<InlineScopeId>,
}

impl BasicBlock {
    /// Create a new empty basic block.
    pub fn new(id: BlockId) -> Self {
        Self {
            id,
            statements: Vec::new(),
            terminator: None,
            terminator_span: None,
            unwind: None,
            handling: None,
            landing: None,
            shielded: false,
            inline: None,
        }
    }

    /// Check if this block has been terminated.
    pub fn is_terminated(&self) -> bool {
        self.terminator.is_some()
    }
}

// ============================================================================
// Statement
// ============================================================================

/// A single MIR statement (does not transfer control).
#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
pub struct Statement {
    pub kind: StatementKind,
    pub span: Option<BcuSpan>,
}

/// Compile-time site token deferred inside an `inline function` (BEP-105).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum SiteToken {
    File,
    Line,
    Column,
    Function,
    /// User-facing `__PACKAGE_NAME__`: materializes to `Constant::String(package_name)`.
    PackageName,
    /// Stdlib-only `site_package()` (via `//baml:trust_me_bro`, powering
    /// `reflect.Package.current()`): materializes to `Rvalue::PackageConst(DepSlot::SELF)`.
    Package,
}

/// Built-in telemetry trace hook mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum BuiltinTraceHook {
    Hidden,
    Timing,
    Span,
    Rich,
    EmptySpan,
}

/// Compiler intrinsic operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum IntrinsicOp {
    /// `let type T = ..`: bind an exact runtime type value into this bytecode
    /// frame's type slot `slot`, which holds `T` from here until it is bound
    /// again. `param` is the index of `T`'s type parameter, which tells it
    /// from any other a type of the body names.
    BindType { slot: u32, param: u32 },
    /// Resolve a declaration hook and begin the target after it returns.
    ApplyTraceHook,
    /// Apply a standard mode hook directly, without a callable or Options value.
    BuiltinTraceHook(BuiltinTraceHook),
    /// Keep the operand's GC root alive in stack maps until this program point
    /// (lexical scope exit for locals that may hold a `baml.Cleanup` instance).
    KeepAlive,
}

/// One operand an intrinsic takes: its name and the type of every value it may be.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntrinsicParam {
    pub name: &'static str,
    pub ty: RuntimeTy,
}

impl IntrinsicOp {
    /// The operands this intrinsic takes, in order.
    pub fn signature(self) -> Vec<IntrinsicParam> {
        let param = |name, ty| IntrinsicParam { name, ty };
        match self {
            IntrinsicOp::BindType { .. } => vec![param("type", RuntimeTy::Type)],
            IntrinsicOp::ApplyTraceHook => vec![param("hook_result", RuntimeTy::Unknown)],
            IntrinsicOp::BuiltinTraceHook(_) => Vec::new(),
            IntrinsicOp::KeepAlive => vec![param("value", RuntimeTy::Unknown)],
        }
    }
}

/// The kind of a MIR statement.
#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
#[allow(clippy::large_enum_variant)]
pub enum StatementKind {
    /// Assign a value to a place: `_1 = <rvalue>`.
    Assign { destination: Place, value: Rvalue },

    /// Drop a value (run destructor if any).
    Drop(Place),

    /// Give a captured local a new cell.
    FreshCell { local: Local, carry_value: bool },

    /// Compiler intrinsic — a void side effect (log, bind type, trace hook).
    Intrinsic { op: IntrinsicOp, args: Vec<Operand> },

    /// Write an interface field on a receiver whose concrete type is unknown statically.
    VirtualFieldStore {
        iface: TyTemplateInterface,
        receiver: Operand,
        field_index: u32,
        field: Name,
        value: Operand,
    },

    /// Write `value` into a global's slot.
    StoreGlobal { global: GlobalId, value: Operand },

    /// No-op (placeholder for removed statements).
    Nop,
}

impl StatementKind {
    /// Whether this is the `trace.hidden` hook: all it does is leave the
    /// running frame out of the trace, so a function with no other hook means
    /// the same copied into its caller without it. The copy must drop it, or
    /// it would hide the caller.
    pub fn is_hidden_trace_hook(&self) -> bool {
        matches!(
            self,
            StatementKind::Intrinsic {
                op: IntrinsicOp::BuiltinTraceHook(BuiltinTraceHook::Hidden),
                ..
            }
        )
    }
}

// ============================================================================
// Terminator
// ============================================================================

/// One arm key of a [`Terminator::Switch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum SwitchKey {
    /// A fixed integer: an int literal, an enum discriminant, or a primitive kind's tag.
    Int(i64),
    /// The tag of this class declaration.
    Class(TypeDefId),
}

/// What a type test decides membership in, as lowering determined it.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum TypeTest {
    /// An instance of `class` at `args`; with none, any instance of it.
    Class {
        class: TypeDefId,
        args: Vec<TyTemplate>,
    },
    /// A value of this enum.
    Enum(TypeDefId),
    /// Any other type, decided against the template.
    Template(TyTemplate),
}

impl TypeTest {
    /// The type the test decides membership in, as a [`TyTemplate`].
    pub fn template(&self) -> TyTemplate {
        match self {
            Self::Class { class, args } => {
                TyTemplate::Class(*class, args.clone().into_boxed_slice())
            }
            Self::Enum(enum_ref) => TyTemplate::Enum(*enum_ref),
            Self::Template(template) => template.clone(),
        }
    }
}

/// How a basic block transfers control.
#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
pub enum Terminator {
    /// Unconditional jump to another block.
    Goto { target: BlockId },

    /// Conditional branch based on a boolean.
    Branch {
        condition: Operand,
        then_block: BlockId,
        else_block: BlockId,
    },

    /// Test one value and bind that same value to `destination` on success.
    NarrowBind {
        source: Operand,
        test: TypeTest,
        destination: Local,
        then_block: BlockId,
        else_block: BlockId,
    },

    /// Multi-way branch on an integer discriminant or a value's type tag.
    Switch {
        discriminant: Operand,
        /// Arms: `(key, target block)`.
        arms: Vec<(SwitchKey, BlockId)>,
        /// Default target if no arm matches.
        otherwise: BlockId,
        /// Whether this switch is exhaustive.
        exhaustive: bool,
        /// Symbolic names for arm keys (debug metadata only).
        arm_names: Vec<(SwitchKey, String)>,
    },

    /// Return from function (return value is in `_0`).
    Return,

    /// Direct call to a known function.
    Call {
        has_trace: bool,
        callee: Operand,
        args: Vec<Operand>,
        ntypeargs: usize,
        destination: Place,
        target: BlockId,
        unwind: Option<BlockId>,
    },

    /// Indirect call to a function value.
    CallValue {
        has_trace: bool,
        layout: CallLayout,
        callee: Operand,
        args: Vec<Operand>,
        destination: Place,
        target: BlockId,
        unwind: Option<BlockId>,
    },

    /// Open-world virtual interface-method dispatch.
    VirtualCall {
        has_trace: bool,
        layout: CallLayout,
        iface: TyTemplateInterface,
        method: String,
        args: Vec<Operand>,
        ntypeargs: usize,
        self_arg: usize,
        destination: Place,
        target: BlockId,
        unwind: Option<BlockId>,
    },

    /// Unreachable code.
    Unreachable,

    /// Launch a `baml.spawn.Plan<T, E>` as a new task.
    Spawn {
        plan: Operand,
        future: Place,
        resume: BlockId,
    },

    /// Await a future — suspend until result is ready.
    Await {
        future: Place,
        destination: Place,
        target: BlockId,
        unwind: Option<BlockId>,
    },

    /// Throw an error value, unwinding to the nearest catch handler.
    Throw { value: Operand },

    /// Re-throw a caught error value with the context it was caught with.
    Rethrow { value: Operand, context: Operand },

    /// Direct heap/runtime operation that may throw or suspend.
    HeapCall {
        op: CallHeapOp,
        type_args: Vec<Operand>,
        args: Vec<Operand>,
        destination: Place,
        target: BlockId,
        unwind: Option<BlockId>,
    },
}

impl Terminator {
    /// The function a [`Terminator::Call`] names as a constant callee.
    pub fn direct_callee(&self) -> Option<FuncId> {
        match self {
            Terminator::Call {
                callee:
                    Operand::Constant(
                        Constant::Function(func)
                        | Constant::GenericFunction { func, .. }
                        | Constant::GlobalInitializer(func),
                    ),
                ..
            } => Some(*func),
            _ => None,
        }
    }

    /// Get all successor block IDs.
    pub fn successors(&self) -> Vec<BlockId> {
        match self {
            Terminator::Goto { target } => vec![*target],
            Terminator::Branch {
                then_block,
                else_block,
                ..
            }
            | Terminator::NarrowBind {
                then_block,
                else_block,
                ..
            } => vec![*then_block, *else_block],
            Terminator::Switch {
                arms, otherwise, ..
            } => {
                let mut succs: Vec<BlockId> = arms.iter().map(|(_, b)| *b).collect();
                succs.push(*otherwise);
                succs
            }
            Terminator::Return
            | Terminator::Unreachable
            | Terminator::Throw { .. }
            | Terminator::Rethrow { .. } => vec![],
            Terminator::Spawn { resume, .. } => vec![*resume],
            Terminator::Call { target, unwind, .. }
            | Terminator::CallValue { target, unwind, .. }
            | Terminator::VirtualCall { target, unwind, .. }
            | Terminator::Await { target, unwind, .. }
            | Terminator::HeapCall { target, unwind, .. } => {
                let mut succs = vec![*target];
                if let Some(u) = unwind {
                    succs.push(*u);
                }
                succs
            }
        }
    }
}

// ============================================================================
// Place & CellId
// ============================================================================

/// The kind of indexing operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum IndexKind {
    /// Array indexing: `arr[i]` (array or `uint8array`).
    Array,
    /// Map indexing: `map[key]`.
    Map,
}

/// Identity of a heap cell holding a captured variable: either a local's cell
/// or a closure's capture slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum CellId {
    Local(Local),
    Capture(usize),
}

impl CellId {
    /// The local whose slot holds this cell's pointer, if it is a local's cell.
    pub fn local(&self) -> Option<Local> {
        match self {
            CellId::Local(local) => Some(*local),
            CellId::Capture(_) => None,
        }
    }
}

impl fmt::Display for CellId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CellId::Local(l) => write!(f, "{l}"),
            CellId::Capture(idx) => write!(f, "capture[{idx}]"),
        }
    }
}

impl From<CellId> for Place {
    fn from(cell: CellId) -> Self {
        match cell {
            CellId::Local(l) => Place::Local(l),
            CellId::Capture(idx) => Place::Capture(idx),
        }
    }
}

impl TryFrom<Place> for CellId {
    type Error = Place;

    fn try_from(place: Place) -> Result<Self, Self::Error> {
        match place {
            Place::Local(l) => Ok(CellId::Local(l)),
            Place::Capture(idx) => Ok(CellId::Capture(idx)),
            other => Err(other),
        }
    }
}

/// A place in memory (lvalue).
#[derive(Debug, Clone, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum Place {
    /// A local variable: `_1`. For a captured local, its cell pointer.
    Local(Local),

    /// A class field, or a slot of a tuple: `_1.field_idx`. The base is
    /// declared that class or tuple.
    Field { base: Box<Place>, field: usize },

    /// Indexing: `_1[_2]`.
    Index {
        base: Box<Place>,
        index: Local,
        kind: IndexKind,
    },

    /// The cell pointer in the `idx`-th slot of the enclosing closure's captures.
    Capture(usize),

    /// The value in a cell: `*_1`, `*capture[0]`.
    Deref(CellId),
}

impl Place {
    /// Create a place for a local variable.
    pub fn local(local: Local) -> Self {
        Place::Local(local)
    }

    /// Get the base local of this place, if it is rooted in a local.
    pub fn base_local(&self) -> Option<Local> {
        match self {
            Place::Local(l) => Some(*l),
            Place::Field { base, .. } | Place::Index { base, .. } => base.base_local(),
            Place::Deref(cell) => cell.local(),
            Place::Capture(_) => None,
        }
    }
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Place::Local(l) => write!(f, "{l}"),
            Place::Field { base, field } => write!(f, "{base}.{field}"),
            Place::Index { base, index, .. } => write!(f, "{base}[{index}]"),
            Place::Capture(idx) => write!(f, "capture[{idx}]"),
            Place::Deref(cell) => write!(f, "*{cell}"),
        }
    }
}

// ============================================================================
// Rvalue
// ============================================================================

/// Where a bound method's frame type arguments come from.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum BoundFrame {
    /// Curried from the receiver at bind time (`MakeBoundMethod`).
    Receiver,
    /// Supplied by the reference site, one template per frame slot (`MakeGenericBoundMethod`).
    Explicit(Vec<TyTemplate>),
}

/// Rvalues are computations that produce values.
#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
pub enum Rvalue {
    /// Detached settings, or null when hook selection is suppressed.
    TraceHookSettings { with_settings: bool },

    /// Use an operand directly.
    Use(Operand),

    /// The operand's value at a narrower destination type.
    Narrow(Operand),

    /// The operand's value at a wider destination type.
    Widen(Operand),

    /// Whether the caller passed nothing for a `maybe_omitted` parameter.
    IsOmitted(Place),

    /// The value of a `maybe_omitted` parameter the caller passed.
    Take(Place),

    /// Typed binary instruction on two values of `kind`.
    BinaryOp {
        op: BinOp,
        kind: OperandKind,
        left: Operand,
        right: Operand,
    },

    /// Typed unary instruction.
    UnaryOp { op: UnaryOp, operand: Operand },

    /// Primitive numeric conversion (`int_to_float`, `int_to_bigint`).
    Convert {
        from: OperandKind,
        to: OperandKind,
        operand: Operand,
    },

    /// Strings joined left to right, in one step.
    ConcatStrings(Vec<Operand>),

    /// Create an array with static element-type template.
    Array(TyTemplate, Vec<Operand>),

    /// Create a byte array from a literal.
    Uint8Array(Vec<u8>),

    /// Create a map with static key/value type templates.
    Map(TyTemplate, TyTemplate, Vec<(Operand, Operand)>),

    /// Create an aggregate (array, class instance, or tuple).
    Aggregate {
        kind: AggregateKind,
        fields: Vec<Operand>,
    },

    /// Read discriminant of enum/union.
    Discriminant(Place),

    /// Extract runtime type tag from any value.
    TypeTag(Place),

    /// Length of array/string/map/bytes.
    Len(Place),

    /// Type check for pattern matching.
    IsType { operand: Operand, test: TypeTest },

    /// Coarse runtime type-tag test.
    IsTypeTag { operand: Operand, tag: i64 },

    /// Whether a runtime `Type` value satisfies an interface bound.
    SatisfiesBound {
        ty: Operand,
        bound: TyTemplateInterface,
    },

    /// Allocate a closure object from a child lambda function.
    MakeClosure {
        lambda_idx: usize,
        captures: Vec<Operand>,
        type_arg_templates: Vec<TyTemplate>,
    },

    /// Create a bound method value from a statically-known method and receiver.
    MakeBoundMethod {
        func: FuncId,
        receiver: Operand,
        frame: BoundFrame,
    },

    /// Create a bound method value for an interface method resolved at runtime.
    MakeVirtualBoundMethod {
        iface: TyTemplateInterface,
        method: String,
        receiver: Operand,
        type_args: Vec<TyTemplate>,
    },

    /// Resolve an interface method to an unbound callable from a `Self` type.
    MakeVirtualFunction {
        self_ty: TyTemplate,
        iface: TyTemplateInterface,
        method: String,
        type_args: Vec<Operand>,
    },

    /// Read an interface field from a receiver whose concrete type is unknown statically.
    VirtualFieldAccess {
        iface: TyTemplateInterface,
        receiver: Operand,
        field_index: u32,
        field: Name,
    },

    /// Create a generic-function value whose type arguments depend on the frame.
    MakeGenericFunction {
        func: FuncId,
        type_arg_templates: Vec<TyTemplate>,
    },

    /// Specialize a runtime callable value with explicit type arguments.
    MakeGenericFunctionFromValue {
        value: Operand,
        type_arg_templates: Vec<TyTemplate>,
    },

    /// Materialize a `Ty` from a `TyTemplate`.
    LoadType {
        template: TyTemplate,
        /// The symbolic type at the load site when scoped bindings are in
        /// force. A frame slot alone cannot identify a lexical binding.
        scoped_ty: Option<Box<RuntimeTy>>,
    },

    /// Deferred compile-time site token inside an `inline function` (BEP-105).
    /// Materialized to a constant (`string` / `int`) or [`Self::PackageConst`]
    /// when expanded into a non-`inline` caller. Never allowed in finalized `.bcu`.
    Site(SiteToken),

    /// Pinned package identity (`DepSlot::SELF` in `.bcu`, relocated to
    /// `DepSlot(PackageIdx::raw)` by `baml_mir_linker`). Unlike floating
    /// `CurrentPackage`, remains invariant under optimizer cross-package inlining.
    PackageConst(baml_type::wire::DepSlot),

    /// Direct non-unwinding heap/runtime operation.
    Heap {
        op: InlineHeapOp,
        args: Vec<Operand>,
    },
}

impl Rvalue {
    /// The local whose value this moves unchanged, at its own type or another.
    pub fn moved_local(&self) -> Option<Local> {
        match self {
            Rvalue::Use(
                Operand::Copy(Place::Local(source)) | Operand::Move(Place::Local(source)),
            )
            | Rvalue::Narrow(
                Operand::Copy(Place::Local(source)) | Operand::Move(Place::Local(source)),
            )
            | Rvalue::Widen(
                Operand::Copy(Place::Local(source)) | Operand::Move(Place::Local(source)),
            ) => Some(*source),
            _ => None,
        }
    }

    /// For `is_type(x, null)`: `x`.
    pub fn null_test(&self) -> Option<&Operand> {
        match self {
            Self::IsType {
                operand,
                test: TypeTest::Template(TyTemplate::Null),
            } => Some(operand),
            _ => None,
        }
    }

    /// Whether an unused evaluation can be erased, including its operand reads.
    /// `in_bounds` decides whether an indexed place is known to be in bounds.
    pub fn can_discard_with(&self, in_bounds: impl Fn(&Place) -> bool) -> bool {
        fn read(place: &Place, in_bounds: &impl Fn(&Place) -> bool) -> bool {
            match place {
                Place::Local(_) | Place::Capture(_) | Place::Deref(_) => true,
                Place::Field { base, .. } => read(base, in_bounds),
                Place::Index { base, .. } => read(base, in_bounds) && in_bounds(place),
            }
        }
        let operand = |op: &Operand| match op {
            Operand::Constant(_) => true,
            Operand::Copy(place) | Operand::Move(place) => read(place, &in_bounds),
        };
        match self {
            Self::Use(op) | Self::Narrow(op) | Self::Widen(op) => operand(op),
            Self::BinaryOp {
                op,
                kind,
                left,
                right,
            } => !op.can_trap(*kind) && operand(left) && operand(right),
            Self::UnaryOp { op, operand: arg } => {
                matches!(
                    op,
                    UnaryOp::Not
                        | UnaryOp::Truthy
                        | UnaryOp::FloatAbs
                        | UnaryOp::FloatSqrt
                        | UnaryOp::FloatFloor
                        | UnaryOp::FloatCeil
                        | UnaryOp::FloatTrunc
                        | UnaryOp::FloatTruncToInt
                        | UnaryOp::IntClz
                        | UnaryOp::IntCtz
                        | UnaryOp::IntPopcnt
                ) && operand(arg)
            }
            Self::Convert { operand: arg, .. }
            | Self::IsType { operand: arg, .. }
            | Self::IsTypeTag { operand: arg, .. } => operand(arg),
            Self::SatisfiesBound { ty, .. } => operand(ty),
            Self::TypeTag(place) | Self::Discriminant(place) | Self::Len(place) => {
                read(place, &in_bounds)
            }
            Self::TraceHookSettings { .. } => false,
            Self::LoadType { .. }
            | Self::Site(_)
            | Self::PackageConst(_)
            | Self::Uint8Array(_)
            | Self::IsOmitted(_)
            | Self::Take(_)
            | Self::MakeGenericFunction { .. } => true,
            Self::Aggregate {
                kind:
                    AggregateKind::Class {
                        finalizable: true, ..
                    },
                ..
            } => false,
            Self::Array(_, elements)
            | Self::ConcatStrings(elements)
            | Self::Aggregate {
                fields: elements, ..
            } => elements.iter().all(operand),
            Self::Map(_, _, entries) => entries
                .iter()
                .all(|(key, value)| operand(key) && operand(value)),
            Self::MakeClosure { captures, .. } => captures.iter().all(operand),
            Self::MakeBoundMethod { receiver, .. } | Self::VirtualFieldAccess { receiver, .. } => {
                operand(receiver)
            }
            Self::MakeVirtualBoundMethod { .. }
            | Self::MakeVirtualFunction { .. }
            | Self::MakeGenericFunctionFromValue { .. } => false,
            Self::Heap {
                op: InlineHeapOp::Alloc(AllocHeapOp::DeepCopy),
                ..
            } => false,
            Self::Heap { op, args } => !op.has_side_effects() && args.iter().all(operand),
        }
    }
}

/// The kind of aggregate being constructed.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum AggregateKind {
    /// An array.
    Array,
    /// A class instance with optional type-arg templates.
    Class {
        class: TypeDefId,
        type_arg_templates: Vec<TyTemplate>,
        finalizable: bool,
    },
    /// A tuple with static element type templates.
    Tuple { element_templates: Vec<TyTemplate> },
}

// ============================================================================
// Operand & Constant
// ============================================================================

/// An operand: either a place (read) or a constant.
#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
pub enum Operand {
    /// Copy value from place.
    Copy(Place),
    /// Move value from place (consume it).
    Move(Place),
    /// A constant value.
    Constant(Constant),
}

impl Operand {
    /// Create a copy operand from a local.
    pub fn copy_local(local: Local) -> Self {
        Operand::Copy(Place::Local(local))
    }
}

/// A constant value in MIR.
#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
pub enum Constant {
    Int(i64),
    Bigint(
        #[borsh(
            serialize_with = "baml_base::core_types::borsh_bigint::serialize",
            deserialize_with = "baml_base::core_types::borsh_bigint::deserialize"
        )]
        num_bigint::BigInt,
    ),
    Float(
        #[borsh(
            serialize_with = "borsh_f64_bits::serialize",
            deserialize_with = "borsh_f64_bits::deserialize"
        )]
        f64,
    ),
    String(String),
    Bool(bool),
    Null,
    /// Omitted optional argument sentinel.
    OmittedArg,
    /// A function reference ([`FuncId`]).
    Function(FuncId),
    /// A global variable read ([`GlobalId`]).
    GlobalItem(GlobalId),
    /// A global's initializer function ([`FuncId`] whose key is `FuncKey::GlobalInit`).
    GlobalInitializer(FuncId),
    /// A generic function instantiated with concrete type arguments.
    GenericFunction {
        func: FuncId,
        type_args: Vec<RealizedTy>,
    },
    /// An enum variant value (declaring enum [`TypeDefId`] + variant discriminant index).
    EnumVariant {
        enum_ref: TypeDefId,
        index: u32,
    },
}

// ============================================================================
// Impl Rules & Coherence Keys
// ============================================================================

/// Coherence identity of an `implements` block, using [`TypeDefId`] (zero
/// rendered names).
#[derive(Debug, Clone, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct ImplKey {
    /// The implemented interface ([`TypeDefId`]).
    pub interface: TypeDefId,
    /// The implementor pattern over the block's own generic frame.
    pub for_ty_pattern: TyTemplate,
    /// The interface's type arguments.
    pub interface_args: Vec<TyTemplate>,
    /// Per impl-frame generic parameter, that parameter's canonically sorted bounds.
    pub generic_param_bounds: Vec<Vec<RuntimeInterfaceBound>>,
}

/// One package-local `implements` block's rule.
#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ImplRule {
    /// The implemented interface ([`TypeDefId`]).
    pub interface: TypeDefId,
    /// The implementor, as a template over the block's own generics.
    pub for_ty_pattern: TyTemplate,
    /// Each declared generic parameter's bound conjunction, in frame order,
    /// canonically sorted.
    pub generic_param_bounds: Vec<Vec<RuntimeInterfaceBound>>,
    /// The interface's arguments as the target writes them.
    pub interface_args: Vec<TyTemplate>,
    /// Every declared associated member (written pins, block bindings, and
    /// completed interface defaults).
    pub interface_assoc: Vec<(Name, TyTemplate)>,
    /// How many type arguments every provided body is compiled against.
    pub generic_arity: usize,
    /// The block's provided methods, by name, in declaration order.
    pub methods: Vec<(Name, FuncId)>,
    /// Per declared interface field, in the interface's field order, the class
    /// slot it reads.
    pub field_links: Box<[u32]>,
}

impl ImplRule {
    /// Extract this rule's coherence identity ([`ImplKey`]).
    pub fn key(&self) -> ImplKey {
        ImplKey {
            interface: self.interface,
            for_ty_pattern: self.for_ty_pattern.clone(),
            interface_args: self.interface_args.clone(),
            generic_param_bounds: self.generic_param_bounds.clone(),
        }
    }
}

// ============================================================================
// Operations
// ============================================================================

/// Binary operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum BinOp {
    // Arithmetic
    Add,
    Sub,
    Mul,
    Div,
    Mod,

    // Comparison
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,

    // Bitwise
    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
}

impl BinOp {
    /// Whether the operator compares, so its result is `bool`.
    pub const fn is_comparison(self) -> bool {
        matches!(
            self,
            BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge
        )
    }

    /// Whether evaluating this operator on operands of `kind` can raise a
    /// catchable panic (`baml.panics.*`). The optimizer keeps an evaluation
    /// that can, and every backend checks for the panic after one.
    ///
    /// On `int` and `bigint`, `/` and `%` raise `DivisionByZero` for a zero
    /// divisor, and `<<` and `>>` raise `NegativeBitShift` for a negative
    /// count. A `bigint` `+`, `-`, `*` or `<<` whose result is past
    /// `MAX_BIGINT_BITS` raises `AllocFailure`; the operands decide that, so
    /// it is a panic like the others. `bigint` `/`, `%` and `>>` never give a
    /// result wider than their operands, and the runtime does not cap bitwise
    /// and/or/xor, whose result is at most one bit wider.
    /// `int` arithmetic wraps, `float` arithmetic gives `±Infinity` or `NaN`,
    /// `string + string` concatenates, and a comparison gives a `bool`.
    pub const fn can_trap(self, kind: OperandKind) -> bool {
        match self {
            BinOp::Div | BinOp::Mod | BinOp::Shl | BinOp::Shr => {
                matches!(kind, OperandKind::Int | OperandKind::Bigint)
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul => matches!(kind, OperandKind::Bigint),
            BinOp::Eq
            | BinOp::Ne
            | BinOp::Lt
            | BinOp::Le
            | BinOp::Gt
            | BinOp::Ge
            | BinOp::BitAnd
            | BinOp::BitOr
            | BinOp::BitXor => false,
        }
    }

    /// The name of the typed instruction this operator is on operands of `kind`,
    /// or `None` when no such instruction exists.
    pub const fn typed_name(self, kind: OperandKind) -> Option<&'static str> {
        use OperandKind::{Bigint, Bool, Float, Int, String};
        Some(match (kind, self) {
            (Int, BinOp::Add) => "int_add",
            (Int, BinOp::Sub) => "int_sub",
            (Int, BinOp::Mul) => "int_mul",
            (Int, BinOp::Div) => "int_div",
            (Int, BinOp::Mod) => "int_rem",
            (Int, BinOp::BitAnd) => "int_and",
            (Int, BinOp::BitOr) => "int_or",
            (Int, BinOp::BitXor) => "int_xor",
            (Int, BinOp::Shl) => "int_shl",
            (Int, BinOp::Shr) => "int_shr",
            (Int, BinOp::Eq) => "int_eq",
            (Int, BinOp::Ne) => "int_ne",
            (Int, BinOp::Lt) => "int_lt",
            (Int, BinOp::Le) => "int_le",
            (Int, BinOp::Gt) => "int_gt",
            (Int, BinOp::Ge) => "int_ge",
            (Float, BinOp::Add) => "float_add",
            (Float, BinOp::Sub) => "float_sub",
            (Float, BinOp::Mul) => "float_mul",
            (Float, BinOp::Div) => "float_div",
            (Float, BinOp::Mod) => "float_rem",
            (Float, BinOp::Eq) => "float_eq",
            (Float, BinOp::Ne) => "float_ne",
            (Float, BinOp::Lt) => "float_lt",
            (Float, BinOp::Le) => "float_le",
            (Float, BinOp::Gt) => "float_gt",
            (Float, BinOp::Ge) => "float_ge",
            (Bigint, BinOp::Add) => "bigint_add",
            (Bigint, BinOp::Sub) => "bigint_sub",
            (Bigint, BinOp::Mul) => "bigint_mul",
            (Bigint, BinOp::Div) => "bigint_div",
            (Bigint, BinOp::Mod) => "bigint_rem",
            (Bigint, BinOp::BitAnd) => "bigint_and",
            (Bigint, BinOp::BitOr) => "bigint_or",
            (Bigint, BinOp::BitXor) => "bigint_xor",
            (Bigint, BinOp::Shl) => "bigint_shl",
            (Bigint, BinOp::Shr) => "bigint_shr",
            (Bigint, BinOp::Eq) => "bigint_eq",
            (Bigint, BinOp::Ne) => "bigint_ne",
            (Bigint, BinOp::Lt) => "bigint_lt",
            (Bigint, BinOp::Le) => "bigint_le",
            (Bigint, BinOp::Gt) => "bigint_gt",
            (Bigint, BinOp::Ge) => "bigint_ge",
            (String, BinOp::Add) => "string_concat",
            (String, BinOp::Eq) => "string_eq",
            (String, BinOp::Ne) => "string_ne",
            (String, BinOp::Lt) => "string_lt",
            (String, BinOp::Le) => "string_le",
            (String, BinOp::Gt) => "string_gt",
            (String, BinOp::Ge) => "string_ge",
            (Bool, BinOp::Eq) => "bool_eq",
            (Bool, BinOp::Ne) => "bool_ne",
            _ => return None,
        })
    }

    /// The type of the instruction's result on operands of `kind`.
    pub fn result_ty(self, kind: OperandKind) -> RuntimeTy {
        if self.is_comparison() {
            RuntimeTy::Bool
        } else {
            kind.ty()
        }
    }
}

impl fmt::Display for BinOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s = match self {
            BinOp::Add => "+",
            BinOp::Sub => "-",
            BinOp::Mul => "*",
            BinOp::Div => "/",
            BinOp::Mod => "%",
            BinOp::Eq => "==",
            BinOp::Ne => "!=",
            BinOp::Lt => "<",
            BinOp::Le => "<=",
            BinOp::Gt => ">",
            BinOp::Ge => ">=",
            BinOp::BitAnd => "&",
            BinOp::BitOr => "|",
            BinOp::BitXor => "^",
            BinOp::Shl => "<<",
            BinOp::Shr => ">>",
        };
        write!(f, "{s}")
    }
}

/// Unary operations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum UnaryOp {
    /// `bool_not`: the negation of a `bool`.
    Not,
    /// `int_neg`, `float_neg`, `bigint_neg`: numeric negation.
    Neg(OperandKind),
    /// Truthiness coercion: `bool(value)`.
    Truthy,
    /// `float_abs`: IEEE-754 `f64::abs` (`float -> float`).
    FloatAbs,
    /// `float_sqrt`: IEEE-754 `f64::sqrt` (`float -> float`).
    FloatSqrt,
    /// `float_floor`: IEEE-754 `f64::floor` (`float -> float`).
    FloatFloor,
    /// `float_ceil`: IEEE-754 `f64::ceil` (`float -> float`).
    FloatCeil,
    /// `float_trunc`: IEEE-754 `f64::trunc` (`float -> float`).
    FloatTrunc,
    /// `float_trunc_to_int`: saturating truncation toward zero (`float -> int`, NaN -> `0`).
    FloatTruncToInt,
    /// `int_clz`: count leading zero bits (`int -> int`).
    IntClz,
    /// `int_ctz`: count trailing zero bits (`int -> int`).
    IntCtz,
    /// `int_popcnt`: count one bits (`int -> int`).
    IntPopcnt,
}

impl fmt::Display for UnaryOp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            UnaryOp::Not => f.write_str("bool_not"),
            UnaryOp::Neg(kind) => write!(f, "{kind}_neg"),
            UnaryOp::Truthy => f.write_str("truthy"),
            UnaryOp::FloatAbs => f.write_str("float_abs"),
            UnaryOp::FloatSqrt => f.write_str("float_sqrt"),
            UnaryOp::FloatFloor => f.write_str("float_floor"),
            UnaryOp::FloatCeil => f.write_str("float_ceil"),
            UnaryOp::FloatTrunc => f.write_str("float_trunc"),
            UnaryOp::FloatTruncToInt => f.write_str("float_trunc_to_int"),
            UnaryOp::IntClz => f.write_str("int_clz"),
            UnaryOp::IntCtz => f.write_str("int_ctz"),
            UnaryOp::IntPopcnt => f.write_str("int_popcnt"),
        }
    }
}

/// The primitive kind a value of a type is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum OperandKind {
    Int,
    Bigint,
    Float,
    String,
    Bool,
}

impl OperandKind {
    /// The primitive type of this kind.
    pub fn ty(self) -> RuntimeTy {
        match self {
            OperandKind::Int => RuntimeTy::Int,
            OperandKind::Bigint => RuntimeTy::Bigint,
            OperandKind::Float => RuntimeTy::Float,
            OperandKind::String => RuntimeTy::String,
            OperandKind::Bool => RuntimeTy::Bool,
        }
    }

    /// Whether [`Rvalue::Convert`] takes a value of this kind to one of `to`.
    pub const fn converts_to(self, to: OperandKind) -> bool {
        matches!(
            (self, to),
            (OperandKind::Int, OperandKind::Float | OperandKind::Bigint)
        )
    }
}

impl fmt::Display for OperandKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            OperandKind::Int => "int",
            OperandKind::Bigint => "bigint",
            OperandKind::Float => "float",
            OperandKind::String => "string",
            OperandKind::Bool => "bool",
        })
    }
}
