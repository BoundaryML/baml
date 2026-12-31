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
use baml_type::{CallKind, Hold, Lends, TyTemplateFunctionParamTy};
use borsh::{BorshDeserialize, BorshSerialize};
pub use heap_op::{
    AllocHeapOp, CallEscapeEffect, CallHeapOp, FallibleHeapOp, HeapEscapeEffect, HeapEscapeReturn,
    InPlaceMutAllocHeapOp, InPlaceMutHeapOp, InlineHeapOp, NATIVE_ESCAPE_EFFECTS, PureHeapOp,
    SuspendHeapOp,
};
pub use visit::{BlockUse, FuncUse, GlobalUse, LocalUse, MirVisitor, MirVisitorMut, PlaceUse};

use crate::ids::{BcuSpan, FuncId, GlobalId, TypeDefId};

pub type RuntimeTy = baml_type::RuntimeTy<TypeDefId>;

pub type RealizedTy = baml_type::RealizedTy<TypeDefId>;

pub type TyTemplate = baml_type::TyTemplate<TypeDefId>;

pub type TyTemplateInterface = baml_type::TyTemplateInterface<TypeDefId>;

pub type RuntimeInterface = baml_type::RuntimeInterface<TypeDefId>;

/// Deterministic Borsh adapter for `f64` constants.
///
/// Standard `borsh` rejects `NaN` on serialize; encoding IEEE-754 bits with a
/// canonical quiet-NaN representation preserves `-0.0`, `+0.0`, infinities,
/// subnormals, and NaN deterministically across platforms.
mod borsh_f64_bits {
    use std::io::{Read, Write};

    use borsh::{BorshDeserialize, BorshSerialize};

    #[allow(clippy::trivially_copy_pass_by_ref)]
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
    pub const fn as_u8(self) -> u8 {
        match self {
            Self::Zero => 0,
            Self::One => 1,
            Self::Two => 2,
        }
    }

    pub const fn from_u8(raw: u8) -> Self {
        match raw {
            0 => Self::Zero,
            1 => Self::One,
            _ => Self::Two,
        }
    }
}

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

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BlockId(pub usize);

borsh_index_as_u32!(BlockId);

impl fmt::Display for BlockId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "bb{}", self.0)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Local(pub usize);

borsh_index_as_u32!(Local);

impl fmt::Display for Local {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "_{}", self.0)
    }
}

#[derive(
    Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, BorshSerialize, BorshDeserialize,
)]
pub struct InlineScopeId(pub u32);

impl InlineScopeId {
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum FunctionMeta {
    ModelInvoke,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum FunctionOrigin {
    #[default]
    UserDefined,
    Internal,
    Builtin,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum SyntheticKind {
    Lambda,
    Tagged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct Landing {
    pub error_local: Local,
    pub context_local: Local,
}

#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
pub struct MirFunctionBody {
    #[borsh(deserialize_with = "numbered_blocks")]
    pub blocks: Vec<BasicBlock>,
    pub entry: BlockId,
    pub locals: Vec<LocalDecl>,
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

#[derive(Clone, Copy)]
pub struct Declared<'a> {
    pub locals: &'a [LocalDecl],
    pub captures: &'a [Option<RuntimeTy>],
}

impl Declared<'static> {
    pub const NONE: Self = Declared {
        locals: &[],
        captures: &[],
    };
}

impl MirFunctionBody {
    pub fn block(&self, id: BlockId) -> &BasicBlock {
        &self.blocks[id.0]
    }

    pub fn local(&self, id: Local) -> &LocalDecl {
        &self.locals[id.0]
    }

    pub fn declared(&self) -> Declared<'_> {
        Declared {
            locals: &self.locals,
            captures: &self.captures,
        }
    }

    pub fn handlers(&self) -> impl Iterator<Item = (BlockId, Landing)> + '_ {
        self.blocks
            .iter()
            .filter_map(|block| block.landing.map(|landing| (block.id, landing)))
    }

    pub fn unwind_error_locals(&self) -> impl Iterator<Item = (BlockId, Local)> + '_ {
        self.handlers()
            .map(|(handler, landing)| (handler, landing.error_local))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct RustFnMeta {
    pub crate_name: Option<Name>,
    pub directives: RustDirectives,
}

#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
#[allow(non_snake_case)]
pub enum MirFunctionKind {
    Bytecode(MirFunctionBody),
    Builtin {
        kind: BuiltinKind,
        native_key__vm_only: Option<String>,
        /// Native metadata for `rust function` declarations (`Some(...)` for
        /// every `rust function`, `None` for `builtin function` compiler
        /// intrinsics).
        rust: Option<RustFnMeta>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct RuntimeSignature {
    pub call: CallKind,
    pub param_names: Vec<String>,
    pub param_holds: Vec<Hold>,
    pub param_types: Vec<TyTemplate>,
    pub param_has_default: Vec<bool>,
    pub return_type: TyTemplate,
    pub lends: Option<Box<Lends<u32>>>,
    pub throws_type: TyTemplate,
    pub docstring: Option<String>,
    pub display_type_params: Vec<String>,
    pub type_param_names: Vec<String>,
    pub generic_param_bounds: Vec<Vec<RuntimeInterfaceBound>>,
    pub display_param_types: Vec<String>,
    pub display_return_type: String,
}

impl RuntimeSignature {
    /// How the parameter at `position` is passed: by name when `layout` names
    /// it. Without a layout for it, by name when it has a default.
    pub fn param_mode(&self, layout: &CallLayout, position: usize) -> FunctionParamMode {
        let by_name = match layout.0.get(position) {
            Some(slot) => slot.is_some(),
            None => self.param_has_default.get(position) == Some(&true),
        };
        if by_name {
            FunctionParamMode::Optional
        } else {
            FunctionParamMode::Required
        }
    }

    /// The whole type of the function.
    pub fn function_type(&self, layout: &CallLayout) -> TyTemplate {
        let params = self
            .param_names
            .iter()
            .zip(&self.param_types)
            .zip(&self.param_holds);
        let params = params
            .enumerate()
            .map(|(at, ((name, ty), hold))| TyTemplateFunctionParamTy {
                name: (!name.is_empty()).then(|| Name::new(name)),
                ty: ty.clone(),
                mode: self.param_mode(layout, at),
                hold: *hold,
            });
        TyTemplate::Function {
            call: self.call,
            params: params.collect(),
            ret: Box::new(self.return_type.clone()),
            lends: self.lends.clone(),
            throws: Box::new(self.throws_type.clone()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, BorshSerialize, BorshDeserialize)]
pub struct RuntimeInterfaceBound {
    pub interface: TypeDefId,
    pub args: Vec<TyTemplate>,
    pub assoc: Vec<(Name, TyTemplate)>,
}

#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
pub struct MirFunction {
    pub arity: usize,
    pub span: Option<BcuSpan>,
    pub kind: MirFunctionKind,
    pub lambdas: Vec<MirFunction>,
    pub synthetic: Option<(SyntheticKind, u32)>,
    /// For a child function, the index of the type parameter of each
    /// `type T = ..` in scope where it was made, in slot order. They hold
    /// the slots of its frame after the enclosing function's own.
    pub scoped_type_params: Vec<u32>,
    pub layout: CallLayout,
    pub signature: Option<RuntimeSignature>,
    pub origin: FunctionOrigin,
    pub body_meta: Option<FunctionMeta>,
    /// Compiler/stdlib forwarding entry: hold controls without an automatic span.
    pub trace_passthrough: bool,
    pub has_trace_hook: bool,
    /// Flat table of inline call scopes referenced by [`BasicBlock::inline`].
    /// Empty at O0; populated post-link by the inliner.
    pub inline_scopes: Vec<InlineScope>,
}

impl MirFunction {
    pub fn push_inline_scope(&mut self, scope: InlineScope) -> InlineScopeId {
        let id = InlineScopeId::new(
            u32::try_from(self.inline_scopes.len()).expect("inline_scopes fit u32"),
        );
        self.inline_scopes.push(scope);
        id
    }
}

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

#[derive(Debug, Clone, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum InlineCallee {
    Func(FuncId),
    Inline {
        name: String,
        file: Option<crate::ids::BcuFileId>,
    },
    Synthetic {
        parent: Box<InlineCallee>,
        kind: SyntheticKind,
        ordinal: u32,
    },
}

impl InlineCallee {
    pub fn synthetic(parent: InlineCallee, kind: SyntheticKind, ordinal: u32) -> Self {
        Self::Synthetic {
            parent: Box::new(parent),
            kind,
            ordinal,
        }
    }

    /// `lambda`, the function at `index` in this one's
    /// [`lambdas`](MirFunction::lambdas). The linker adds one without an
    /// identity to each function written in Rust, for its use as a value: it
    /// is named by its position.
    #[must_use]
    pub fn child(&self, index: usize, lambda: &MirFunction) -> Self {
        let (kind, ordinal) = lambda.synthetic.unwrap_or_else(|| {
            let ordinal = u32::try_from(index).expect("a lambda index fits");
            (SyntheticKind::Lambda, ordinal)
        });
        Self::synthetic(self.clone(), kind, ordinal)
    }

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

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct InlineScope {
    pub callee: InlineCallee,
    pub call_span: Option<BcuSpan>,
    pub parent: Option<InlineScopeId>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct LocalDecl {
    pub name: Option<Name>,
    pub ty: RuntimeTy,
    pub is_captured: bool,
    pub maybe_omitted: bool,
    pub checked_unknown: bool,
}

#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
pub struct BasicBlock {
    /// The block's index in [`MirFunctionBody::blocks`]. It is not stored:
    /// decoding a body numbers its blocks.
    #[borsh(skip)]
    pub id: BlockId,
    pub statements: Vec<Statement>,
    pub terminator: Option<Terminator>,
    pub terminator_span: Option<BcuSpan>,
    pub unwind: Option<BlockId>,
    /// Innermost handler whose body this block is lexically part of.
    pub handling: Option<BlockId>,
    pub landing: Option<Landing>,
    /// Whether this block is part of a `defer` body (shielded from cancellation).
    pub shielded: bool,
    pub inline: Option<InlineScopeId>,
}

impl BasicBlock {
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

    pub fn is_terminated(&self) -> bool {
        self.terminator.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
pub struct Statement {
    pub kind: StatementKind,
    pub span: Option<BcuSpan>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum SiteToken {
    File,
    Line,
    Column,
    Function,
    PackageName,
    /// Stdlib-only `site_package()` (via `//baml:trust_me_bro`, powering
    /// `reflect.Package.current()`): materializes to `Rvalue::PackageConst(DepSlot::SELF)`.
    Package,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum BuiltinTraceHook {
    Hidden,
    Timing,
    Span,
    Rich,
    EmptySpan,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum IntrinsicOp {
    BindType {
        slot: u32,
        param: u32,
    },
    ApplyTraceHook,
    BuiltinTraceHook(BuiltinTraceHook),
    /// Keep the operand's GC root alive in stack maps until this program point
    /// (lexical scope exit for locals that may hold a `baml.Drop` instance).
    KeepAlive,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IntrinsicParam {
    pub name: &'static str,
    pub ty: RuntimeTy,
}

impl IntrinsicOp {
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

#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
#[allow(clippy::large_enum_variant)]
pub enum StatementKind {
    Assign {
        destination: Place,
        value: Rvalue,
    },

    FreshCell {
        local: Local,
        carry_value: bool,
    },

    Intrinsic {
        op: IntrinsicOp,
        args: Vec<Operand>,
    },

    VirtualFieldStore {
        iface: TyTemplateInterface,
        receiver: Operand,
        field_index: u32,
        field: Name,
        value: Operand,
    },

    StoreGlobal {
        global: GlobalId,
        value: Operand,
    },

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum SwitchKey {
    Int(i64),
    Class(TypeDefId),
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum TypeTest {
    Class {
        class: TypeDefId,
        args: Vec<TyTemplate>,
    },
    Enum(TypeDefId),
    Template(TyTemplate),
}

impl TypeTest {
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

#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
pub enum Terminator {
    Goto {
        target: BlockId,
    },

    Branch {
        condition: Operand,
        then_block: BlockId,
        else_block: BlockId,
    },

    NarrowBind {
        source: Operand,
        test: TypeTest,
        destination: Local,
        then_block: BlockId,
        else_block: BlockId,
    },

    Switch {
        discriminant: Operand,
        arms: Vec<(SwitchKey, BlockId)>,
        otherwise: BlockId,
        exhaustive: bool,
        arm_names: Vec<(SwitchKey, String)>,
    },

    Return,

    Call {
        has_trace: bool,
        callee: Operand,
        args: Vec<Operand>,
        ntypeargs: usize,
        destination: Place,
        target: BlockId,
        unwind: Option<BlockId>,
    },

    CallValue {
        has_trace: bool,
        layout: CallLayout,
        callee: Operand,
        args: Vec<Operand>,
        destination: Place,
        target: BlockId,
        unwind: Option<BlockId>,
    },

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

    Unreachable,

    Spawn {
        plan: Operand,
        future: Place,
        resume: BlockId,
    },

    Await {
        future: Place,
        destination: Place,
        target: BlockId,
        unwind: Option<BlockId>,
    },

    Throw {
        value: Operand,
    },

    Rethrow {
        value: Operand,
        context: Operand,
    },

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum IndexKind {
    Array,
    Map,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum CellId {
    Local(Local),
    Capture(usize),
}

impl CellId {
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

#[derive(Debug, Clone, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum Place {
    /// A local variable: `_1`. For a captured local, its cell pointer.
    Local(Local),

    Field {
        base: Box<Place>,
        field: usize,
    },

    Index {
        base: Box<Place>,
        index: Local,
        kind: IndexKind,
    },

    /// The cell pointer in the `idx`-th slot of the enclosing closure's captures.
    Capture(usize),

    Deref(CellId),
}

impl Place {
    pub fn local(local: Local) -> Self {
        Place::Local(local)
    }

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

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum BoundFrame {
    Receiver,
    Explicit(Vec<TyTemplate>),
}

#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
pub enum Rvalue {
    TraceHookSettings {
        with_settings: bool,
    },

    Use(Operand),

    Narrow(Operand),

    Widen(Operand),

    IsOmitted(Place),

    Take(Place),

    BinaryOp {
        op: BinOp,
        kind: OperandKind,
        left: Operand,
        right: Operand,
    },

    UnaryOp {
        op: UnaryOp,
        operand: Operand,
    },

    Convert {
        from: OperandKind,
        to: OperandKind,
        operand: Operand,
    },

    ConcatStrings(Vec<Operand>),

    Array(TyTemplate, Vec<Operand>),

    Uint8Array(Vec<u8>),

    Map(TyTemplate, TyTemplate, Vec<(Operand, Operand)>),

    Aggregate {
        kind: AggregateKind,
        fields: Vec<Operand>,
    },

    Discriminant(Place),

    TypeTag(Place),

    Len(Place),

    IsType {
        operand: Operand,
        test: TypeTest,
    },

    IsTypeTag {
        operand: Operand,
        tag: i64,
    },

    SatisfiesBound {
        ty: Operand,
        bound: TyTemplateInterface,
    },

    MakeClosure {
        lambda_idx: usize,
        captures: Vec<Operand>,
        type_arg_templates: Vec<TyTemplate>,
    },

    MakeBoundMethod {
        func: FuncId,
        receiver: Operand,
        frame: BoundFrame,
    },

    MakeVirtualBoundMethod {
        iface: TyTemplateInterface,
        method: String,
        receiver: Operand,
        type_args: Vec<TyTemplate>,
    },

    MakeVirtualFunction {
        self_ty: TyTemplate,
        iface: TyTemplateInterface,
        method: String,
        type_args: Vec<Operand>,
    },

    VirtualFieldAccess {
        iface: TyTemplateInterface,
        receiver: Operand,
        field_index: u32,
        field: Name,
    },

    MakeGenericFunction {
        func: FuncId,
        type_arg_templates: Vec<TyTemplate>,
    },

    MakeGenericFunctionFromValue {
        value: Operand,
        type_arg_templates: Vec<TyTemplate>,
    },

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

    Heap {
        op: InlineHeapOp,
        args: Vec<Operand>,
    },
}

impl Rvalue {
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

    pub fn null_test(&self) -> Option<&Operand> {
        match self {
            Self::IsType {
                operand,
                test: TypeTest::Template(TyTemplate::Null),
            } => Some(operand),
            _ => None,
        }
    }

    pub fn can_discard(&self) -> bool {
        // An index can be out of bounds.
        fn read(place: &Place) -> bool {
            match place {
                Place::Local(_) | Place::Capture(_) | Place::Deref(_) => true,
                Place::Field { base, .. } => read(base),
                Place::Index { .. } => false,
            }
        }
        let operand = |op: &Operand| match op {
            Operand::Constant(_) => true,
            Operand::Copy(place) | Operand::Move(place) => read(place),
        };
        match self {
            Self::Use(op) | Self::Narrow(op) | Self::Widen(op) => operand(op),
            Self::BinaryOp {
                op,
                kind,
                left,
                right,
            } => !op.can_trap(*kind) && operand(left) && operand(right),
            Self::UnaryOp { operand: arg, .. }
            | Self::Convert { operand: arg, .. }
            | Self::IsType { operand: arg, .. }
            | Self::IsTypeTag { operand: arg, .. } => operand(arg),
            Self::SatisfiesBound { ty, .. } => operand(ty),
            Self::TypeTag(place) | Self::Discriminant(place) | Self::Len(place) => read(place),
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

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub enum AggregateKind {
    Array,
    Class {
        class: TypeDefId,
        type_arg_templates: Vec<TyTemplate>,
        finalizable: bool,
    },
    Tuple {
        element_templates: Vec<TyTemplate>,
    },
}

#[derive(Debug, Clone, PartialEq, BorshSerialize, BorshDeserialize)]
pub enum Operand {
    Copy(Place),
    Move(Place),
    Constant(Constant),
}

impl Operand {
    pub fn copy_local(local: Local) -> Self {
        Operand::Copy(Place::Local(local))
    }
}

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
    OmittedArg,
    Function(FuncId),
    GlobalItem(GlobalId),
    GlobalInitializer(FuncId),
    GenericFunction {
        func: FuncId,
        type_args: Vec<RealizedTy>,
    },
    EnumVariant {
        enum_ref: TypeDefId,
        index: u32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub struct ImplKey {
    pub interface: TypeDefId,
    pub for_ty_pattern: TyTemplate,
    pub interface_args: Vec<TyTemplate>,
    pub generic_param_bounds: Vec<Vec<RuntimeInterfaceBound>>,
}

#[derive(Debug, Clone, PartialEq, Eq, BorshSerialize, BorshDeserialize)]
pub struct ImplRule {
    pub interface: TypeDefId,
    pub for_ty_pattern: TyTemplate,
    pub generic_param_bounds: Vec<Vec<RuntimeInterfaceBound>>,
    pub interface_args: Vec<TyTemplate>,
    pub interface_assoc: Vec<(Name, TyTemplate)>,
    pub generic_arity: usize,
    pub methods: Vec<(Name, FuncId)>,
    /// Per declared interface field, in the interface's field order, the class
    /// slot it reads.
    pub field_links: Box<[u32]>,
}

impl ImplRule {
    pub fn key(&self) -> ImplKey {
        ImplKey {
            interface: self.interface,
            for_ty_pattern: self.for_ty_pattern.clone(),
            interface_args: self.interface_args.clone(),
            generic_param_bounds: self.generic_param_bounds.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Mod,

    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,

    BitAnd,
    BitOr,
    BitXor,
    Shl,
    Shr,
}

impl BinOp {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum UnaryOp {
    Not,
    Neg(OperandKind),
    Truthy,
    FloatAbs,
    FloatSqrt,
    FloatFloor,
    FloatCeil,
    /// `float_trunc`: IEEE-754 `f64::trunc` (`float -> float`).
    FloatTrunc,
    FloatTruncToInt,
    IntClz,
    IntCtz,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, BorshSerialize, BorshDeserialize)]
pub enum OperandKind {
    Int,
    Bigint,
    Float,
    String,
    Bool,
}

impl OperandKind {
    pub fn ty(self) -> RuntimeTy {
        match self {
            OperandKind::Int => RuntimeTy::Int,
            OperandKind::Bigint => RuntimeTy::Bigint,
            OperandKind::Float => RuntimeTy::Float,
            OperandKind::String => RuntimeTy::String,
            OperandKind::Bool => RuntimeTy::Bool,
        }
    }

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
