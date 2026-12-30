//! Body type inference: `infer_body` walks one body owner's expression tree
//! with an `InferenceContext` over an [`unify::InferenceTable`].
//!
//! S9 state: bidirectional checking. `infer_expr` synthesizes with an
//! `Expectation` flowing down (informing shape: container elements,
//! if-branch pass-through, lambda signature deduction); `check_expr`
//! additionally emits a `Sub` constraint, discharged eagerly per the settled
//! design - invariant heads decay to `Eq`, ground pairs ask the canonical
//! oracle, var-headed pairs deposit bounds, the irreducible residue defers
//! to finish. Control-flow merge points join through `union_of` - the
//! canonical union when members are var-free, syntactic until resolution
//! otherwise (never fabricated at variables - ruling 1);
//! `Diverges` tracks never-propagation. Value paths resolve through one
//! entry (`resolve_value_path`); lambdas deduce unwritten signature slots
//! from the expected function type and their bodies type in the owner's
//! table under the lambda's scope. Constructs the engine does not handle
//! yet still record the `Error` sentinel and upgrade slice by slice.

pub(crate) mod flow;
mod frames;
pub(crate) mod obligations;
pub(crate) mod pat;
mod reachability;
pub mod trace_hooks;
pub(crate) mod truthy;
pub mod unify;

use std::{cell::RefCell, sync::Arc};

use baml_compiler2_ast::{
    ArrayExprElement, Expr, ExprBody, ExprId, MapExprMember, ObjectExprField, PatId, Pattern,
    PropertySyntax, Stmt, StmtId, traverse::BodyNode,
};
use baml_compiler2_hir::{
    body::BodyOwnerId,
    body_type_refs::{BodyTypeRefId, BodyTypeRefs},
    contributions::Definition,
    loc::DeclRef,
    package::PathHead,
    scope::FileScopeId,
    semantic_index::{
        BindingId, BindingKind, ExprMetadataKey, ExprMetadataScope, FileSemanticIndex,
        PathResolution,
    },
};
/// Re-exported for the sibling modules that ask whether a parameter is a
/// block-scoped binding; the bit itself is defined with `ParamTy`.
pub(crate) use baml_type::SCOPED_PARAM_BIT;
use baml_type::{
    Freshness, Literal, Name,
    interned::{ClosedTy, InferInterface, InferTy, Ty, TyVocabulary as _},
    normalize::canonical_union_interned,
};
use rustc_hash::{FxBuildHasher, FxHashMap, FxHashSet};

use self::{
    flow::{CondFacts, ShortCircuit, TestPosition},
    frames::{FrameKind, ReturnFrame, Returned},
};
use crate::{
    callable::{
        callable_display_name, callable_generic_frame, callable_owner_type, callable_signature,
        callable_takes_self, callable_throws_of, callable_user_generic_params,
        instantiate_callable_signature,
    },
    diagnostics::{
        ImplicitUnitForm, LoopHeaderSlot, ScopedTypeEscapeKind, SpreadContainer, UnitContext,
    },
    extern_loc::{
        ClassRef, EnumRef, FunctionRef, ImplRef, InterfaceRef, extern_class_method,
        extern_class_row, extern_function_row, extern_interface_method, mounted_class_loc,
    },
    facts::Facts,
    infer::unify::InferenceTable,
    lower::{
        LowerCtx, function_generic_frame, function_signature, lower_ctx_for_file, substitute_params,
    },
    package_interface::ResolvedValue,
    render::Spell,
    type_source::{TypeSource, TypeSources, is_fully_written},
};

/// Negate a numeric literal into the negative literal TYPE (ruling 2:
/// `-1` is a type, TS parity). Freshness carries through. `None` skips
/// the fold for non-numeric literals. Int negation wraps as the VM's does:
/// `-int.min_value()` is `int.min_value()`.
/// Where a type-qualified reference's OWN generic args come from -
/// r-a's `substs_from_path` split: the call site's turbofish channel,
/// or fresh variables for a value-position reference.
#[derive(Clone, Copy)]
enum OwnArgs {
    Call(ExprId),
    /// A call whose first `usize` explicit type arguments were already
    /// consumed by a generic class-alias qualifier (e.g. `Box<int>.new(1)`).
    CallSkip(ExprId, usize),
    Fresh,
}

impl OwnArgs {
    fn call_id(self) -> Option<ExprId> {
        match self {
            OwnArgs::Call(call) | OwnArgs::CallSkip(call, _) => Some(call),
            OwnArgs::Fresh => None,
        }
    }

    fn call_with_skip(self) -> Option<(ExprId, usize)> {
        match self {
            OwnArgs::Call(call) => Some((call, 0)),
            OwnArgs::CallSkip(call, skip) => Some((call, skip)),
            OwnArgs::Fresh => None,
        }
    }
}

/// A hole-carrying body annotation whose generic-argument well-formedness check
/// is deferred until the fulfillment fixpoint has solved its holes.
struct DeferredAnnotationWf {
    type_ref: BodyTypeRefId,
    ty: Ty,
    extra_alias_checks: Vec<Ty>,
    scoped_bounds: Vec<(baml_type::ParamTy, Vec<baml_type::Interface>)>,
}

/// Cached body-annotation lowering plus any intrinsic annotation diagnostics
/// captured during a silent pattern probe so the committed walk still reports
/// them exactly once.
struct CachedAnnotation<'db> {
    ty: Ty,
    diags: Vec<PendingDiag<'db>>,
    diags_emitted: bool,
}

/// The generic parameters, bounds, and body of a resolved type alias.
struct ResolvedTypeAliasInfo {
    params: Vec<baml_type::ParamTy>,
    bounds: FxHashMap<baml_type::ParamTy, Vec<baml_type::Interface>>,
    body: baml_type::Ty,
}

/// The written/alias-carried halves of a qualified item reference's qualifier:
/// an optional written `Self` type (present in `(Base as I).item` and impl
/// statics, absent in `Alias.item`), plus any pinned interface generic
/// arguments and associated-type bindings.
struct WrittenQualifier {
    qself: Option<Ty>,
    generics: Vec<Ty>,
    associated_types: Vec<(baml_type::Name, Ty)>,
}

fn negate_literal(lit: &Literal, freshness: Freshness) -> Option<Ty> {
    let negated = match lit {
        Literal::Int(n) => Literal::Int(n.wrapping_neg()),
        Literal::Bigint(n) => Literal::Bigint(-n.clone()),
        // The float's WRITTEN digits are preserved exactly: negation is a
        // sign-prefix toggle, never a parse/format round trip.
        Literal::Float(text) => Literal::Float(match text.strip_prefix('-') {
            Some(rest) => rest.to_owned(),
            None => format!("-{text}"),
        }),
        Literal::String(_) | Literal::Bool(_) => return None,
    };
    Some(Ty::intern(InferTy::Literal(negated, freshness)))
}

/// Fold a binary operator over two literal TYPES into the literal
/// result - literal types are closed under the builtin operators
/// (RULING 2026-08-07; TIR's `try_fold_binary` lifted to the interned
/// layer; a deliberate divergence from TS, which never folds).
/// Freshness merges - fresh operands make a fresh result, so bindings
/// still widen (`let x = 1n + 2n` is `bigint`; only checked positions
/// see `3n`). `None` skips the fold: non-literal operands, mixed
/// bases, and any result the VM could not materialize (the bigint
/// allocation cap, division by zero, non-finite floats) -
/// the unfolded dispatch result stands and the runtime raises the
/// same catchable error the through-a-variable path gets.
fn const_fold_binary(op: baml_compiler2_ast::BinaryOp, lhs: &Ty, rhs: &Ty) -> Option<Ty> {
    use baml_compiler2_ast::BinaryOp;
    let (InferTy::Literal(a, a_fresh), InferTy::Literal(b, b_fresh)) = (lhs.kind(), rhs.kind())
    else {
        return None;
    };
    let freshness = match (a_fresh, b_fresh) {
        (Freshness::Regular, Freshness::Regular) => Freshness::Regular,
        _ => Freshness::Fresh,
    };
    let lit = |value: Literal| Ty::intern(InferTy::Literal(value, freshness));
    let boolean = |value: bool| Some(lit(Literal::Bool(value)));
    let int = |value: i64| Some(lit(Literal::Int(value)));
    match (a, b) {
        (Literal::Int(a), Literal::Int(b)) => {
            let (a, b) = (*a, *b);
            match op {
                // Int arithmetic wraps, as the VM's does.
                BinaryOp::Add => int(a.wrapping_add(b)),
                BinaryOp::Sub => int(a.wrapping_sub(b)),
                BinaryOp::Mul => int(a.wrapping_mul(b)),
                BinaryOp::Div if b != 0 => int(a.wrapping_div(b)),
                BinaryOp::Mod if b != 0 => int(a.wrapping_rem(b)),
                BinaryOp::BitAnd => Some(lit(Literal::Int(a & b))),
                BinaryOp::BitOr => Some(lit(Literal::Int(a | b))),
                BinaryOp::BitXor => Some(lit(Literal::Int(a ^ b))),
                // The same semantic value used by the VM defines folding.
                // Negative counts remain unfolded so runtime dispatch raises
                // the typed `NegativeBitShift` panic.
                BinaryOp::Shl => int(baml_type::int::shl(a, b).ok()?),
                BinaryOp::Shr => int(baml_type::int::shr(a, b).ok()?),
                BinaryOp::Eq => boolean(a == b),
                BinaryOp::Ne => boolean(a != b),
                BinaryOp::Lt => boolean(a < b),
                BinaryOp::Le => boolean(a <= b),
                BinaryOp::Gt => boolean(a > b),
                BinaryOp::Ge => boolean(a >= b),
                _ => None,
            }
        }
        (Literal::Bigint(a), Literal::Bigint(b)) => {
            use num_bigint::{BigInt, Sign};
            let capped = |value: BigInt| {
                (value.bits() <= baml_type::MAX_BIGINT_BITS).then(|| lit(Literal::Bigint(value)))
            };
            match op {
                BinaryOp::Add => capped(a + b),
                BinaryOp::Sub => capped(a - b),
                BinaryOp::Mul => {
                    // Pre-flight matching `Instruction::MulBigint`.
                    if a.bits().saturating_add(b.bits()) > baml_type::MAX_BIGINT_BITS {
                        return None;
                    }
                    capped(a * b)
                }
                BinaryOp::Div if b.sign() != Sign::NoSign => capped(a / b),
                BinaryOp::Mod if b.sign() != Sign::NoSign => capped(a % b),
                BinaryOp::BitAnd => capped(a & b),
                BinaryOp::BitOr => capped(a | b),
                BinaryOp::BitXor => capped(a ^ b),
                // Shl growth is bounded by the allocation cap; a count
                // past `usize` (or past the cap) defers to the runtime
                // AllocFailure. Shr cannot grow: huge counts saturate
                // to `0n` / `-1n`, mirroring `Instruction::ShrBigint`.
                BinaryOp::Shl if b.sign() != Sign::Minus => {
                    let shift = usize::try_from(b).ok()?;
                    if a.bits().saturating_add(u64::try_from(shift).ok()?)
                        > baml_type::MAX_BIGINT_BITS
                    {
                        return None;
                    }
                    capped(a << shift)
                }
                BinaryOp::Shr if b.sign() != Sign::Minus => match usize::try_from(b) {
                    Ok(shift) => capped(a >> shift),
                    Err(_) => capped(if a.sign() == Sign::Minus {
                        BigInt::from(-1)
                    } else {
                        BigInt::ZERO
                    }),
                },
                BinaryOp::Eq => boolean(a == b),
                BinaryOp::Ne => boolean(a != b),
                BinaryOp::Lt => boolean(a < b),
                BinaryOp::Le => boolean(a <= b),
                BinaryOp::Gt => boolean(a > b),
                BinaryOp::Ge => boolean(a >= b),
                _ => None,
            }
        }
        (Literal::Float(a_text), Literal::Float(b_text)) => {
            let a: f64 = a_text.parse().ok()?;
            let b: f64 = b_text.parse().ok()?;
            let float = |value: f64| Some(lit(Literal::Float(format_float(value)?)));
            // The comparisons below are plain IEEE, not BAML's total float
            // order (`bex_vm_types::float_order`, which the runtime opcodes
            // use). The two agree on every finite value — they differ only on
            // NaN — and a float LITERAL is always finite: source has no NaN
            // spelling and `format_float` refuses to fold a non-finite result.
            // A NaN-valued literal type would break that, so it would have to
            // route these six through the total order instead.
            match op {
                BinaryOp::Add => float(a + b),
                BinaryOp::Sub => float(a - b),
                BinaryOp::Mul => float(a * b),
                BinaryOp::Div if b != 0.0 => float(a / b),
                BinaryOp::Mod if b != 0.0 => float(a % b),
                #[allow(clippy::float_cmp)] // Intentional: literal float equality.
                BinaryOp::Eq => boolean(a == b),
                #[allow(clippy::float_cmp)] // Intentional: literal float inequality.
                BinaryOp::Ne => boolean(a != b),
                BinaryOp::Lt => boolean(a < b),
                BinaryOp::Le => boolean(a <= b),
                BinaryOp::Gt => boolean(a > b),
                BinaryOp::Ge => boolean(a >= b),
                _ => None,
            }
        }
        (Literal::Bool(a), Literal::Bool(b)) => match op {
            BinaryOp::And => boolean(*a && *b),
            BinaryOp::Or => boolean(*a || *b),
            BinaryOp::Eq => boolean(a == b),
            BinaryOp::Ne => boolean(a != b),
            _ => None,
        },
        (Literal::String(a), Literal::String(b)) => match op {
            BinaryOp::Add => Some(lit(Literal::String(format!("{a}{b}")))),
            BinaryOp::Eq => boolean(a == b),
            BinaryOp::Ne => boolean(a != b),
            BinaryOp::Lt => boolean(a < b),
            BinaryOp::Le => boolean(a <= b),
            BinaryOp::Gt => boolean(a > b),
            BinaryOp::Ge => boolean(a >= b),
            _ => None,
        },
        _ => None,
    }
}

/// A folded float formatted so it always reads back as a float (a
/// trailing `.0` when the value prints integral); non-finite results
/// refuse the fold.
fn format_float(value: f64) -> Option<String> {
    if !value.is_finite() {
        return None;
    }
    let text = format!("{value}");
    if text.contains('.') {
        Some(text)
    } else {
        Some(format!("{text}.0"))
    }
}

/// A union of members that may still contain inference variables: canonical
/// when every member is closed, structural until then.
pub(crate) fn union_of_tys(facts: &crate::facts::Facts<'_>, members: &[Ty]) -> Ty {
    let closed: Result<Vec<_>, _> = members
        .iter()
        .map(baml_type::interned::ClosedTy::try_from)
        .collect();
    match closed {
        Ok(closed) => canonical_union_interned(&closed, facts).into_ty(),
        Err(baml_type::interned::OpenTy) => syntactic_union(members),
    }
}

/// The STRUCTURAL third of union canonicalization, safe on
/// var-carrying members: flatten nested unions, drop `never`, dedup
/// identical members, collapse the empty union to `never` and the
/// singleton to its member. rustc keeps aggregate constructors
/// invariant-preserving the same way (a `dyn` existential-predicate
/// list is sorted and deduped BY CONSTRUCTION), and TS's
/// `getUnionType` flattens/dedups structurally before any semantic
/// work. The SEMANTIC pieces - absorption, literal-into-base - stay
/// with the oracle-consulting canonical path, which requires var-free
/// input. Without the collapse, `Union([?0])` leaks into unification,
/// whose union arm is positional - it could never unify with the
/// solved member.
fn syntactic_union(members: &[Ty]) -> Ty {
    fn push(flat: &mut Vec<Ty>, ty: &Ty) {
        match ty.kind() {
            InferTy::Union(inner) => {
                for member in inner {
                    push(flat, member);
                }
            }
            InferTy::Never => {}
            _ => {
                if !flat.contains(ty) {
                    flat.push(ty.clone());
                }
            }
        }
    }
    let mut flat: Vec<Ty> = Vec::new();
    for member in members {
        push(&mut flat, member);
    }
    match flat.len() {
        0 => Ty::never(),
        1 => flat.pop().expect("length checked"),
        _ => Ty::union(flat),
    }
}

/// Reduction budget for the finalize-time projection pass: bounds a
/// reduction CHAIN (`(A as I).X` -> `(B as J).Y` -> ...), the same
/// discipline as the canonical walk's fuel. Any real chain is far
/// shorter; a cyclic binding is a declaration-level error caught
/// elsewhere.
pub(crate) const PROJECTION_FINALIZE_FUEL: u32 = 32;

/// Depth budget for the role-marker walk over an interpolated type; a
/// recursive alias (`baml.json.json`) would otherwise never bottom out.
const ROLE_MARKER_FUEL: u8 = 16;

/// One member access's resolution: which declaration the member refers
/// to, through which dispatch mode - TIR's `MemberResolution` shape,
/// proven by MIR's consumption. The rust-analyzer equivalent is the
/// `method_resolutions`/`field_resolutions`/`variant_resolutions`/
/// `assoc_resolutions` table family; BAML expresses it as one enum
/// because virtual interface dispatch adds modes Rust encodes elsewhere,
/// and splitting would lose the mode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemberResolution<'db, T = baml_type::Ty> {
    /// A class field access (`p.name`).
    Field {
        class: ClassRef<'db>,
        field: baml_type::Name,
    },
    /// An enum variant access (`Status.Active`).
    Variant {
        enum_loc: EnumRef<'db>,
        variant: baml_type::Name,
    },
    /// A free function named by a package/namespace path.
    Free { func: FunctionRef<'db> },
    /// A method access, by WHAT is called and whether the access binds its
    /// `self` - two independent axes. `recv.m(..)` binds the receiver;
    /// `Type.m(..)`, `I.m(recv, ..)` and `(C as I).m(recv, ..)` do not:
    /// there `self`, when the callee takes one, is the written first
    /// argument.
    Method {
        callee: MethodCallee<'db, T>,
        receiver: Receiver,
    },
    /// A VIRTUAL interface-field access: read through the realized
    /// declaring-interface view (`view`, the runtime resolver's key)
    /// at `field_index` in that interface's own declared field list.
    InterfaceVirtualField {
        interface: InterfaceRef<'db>,
        view: T,
        field_index: u32,
        field: baml_type::Name,
    },
}

/// What a method access calls, by dispatch: the class-inherent method
/// itself, an interface's VIRTUAL slot (only interface + member are
/// statically known; the receiver's runtime impl answers), or a CONCRETE
/// interface method through a statically-matched impl.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MethodCallee<'db, T = baml_type::Ty> {
    /// A class-inherent method. The owning class is the method's own
    /// (`callable_owner_type`), never carried alongside it.
    Inherent(FunctionRef<'db>),
    /// A virtual interface slot: dispatch resolves to the receiver's
    /// runtime impl, keyed on the realized declaring-interface view
    /// (`view`) the access was checked through.
    Virtual {
        interface: InterfaceRef<'db>,
        view: T,
        method: baml_type::Name,
    },
    /// A statically-matched impl's method: the method the impl provides,
    /// or the interface's default body when adopted.
    Concrete {
        impl_block: ImplRef<'db>,
        func: FunctionRef<'db>,
        /// The instantiation of `func`'s OWNER frame, carried from
        /// resolution (see `MemberDeclarer::ImplMethod::frame_type_args`):
        /// the impl's generic bindings for a method the impl provides,
        /// `[Self, interface generics..]` for an adopted default. Which
        /// shape it is IS `func`'s owner kind (impl-owned or
        /// interface-owned), never a separate fact.
        frame_type_args: Vec<T>,
    },
}

/// Whether a method access supplies `self` from its root value. Taking
/// `self` at all is the CALLEE's property (`callable_takes_self`), never
/// the access's: an `Unbound` access to a `self`-taking method passes the
/// receiver as the written first argument (`I.m(recv, ..)`); an `Unbound`
/// access to a `self`-less one passes nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Receiver {
    /// The root value is bound as `self` (`recv.m(..)`): the access's type
    /// has `self` stripped.
    Bound,
    /// No receiver is bound (`Type.m(..)`, `I.m(..)`, `(C as I).m(..)`):
    /// the access's type keeps `self` when the callee takes one.
    Unbound,
}

impl<'db, T> MethodCallee<'db, T> {
    /// The callable statically named, wherever it is declared: the
    /// inherent or impl-provided (or adopted) method itself, or - for a
    /// virtual slot - the interface's own declaration of the method.
    pub fn callable(&self, db: &'db dyn baml_compiler2_hir::Db) -> Option<FunctionRef<'db>> {
        match self {
            MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. } => Some(*func),
            MethodCallee::Virtual {
                interface, method, ..
            } => match interface {
                DeclRef::Source(interface) => {
                    baml_compiler2_hir::item_data::interface_data(db, *interface)
                        .methods
                        .iter()
                        .copied()
                        .find(|&func| {
                            baml_compiler2_hir::item_data::function_data(db, func).name == *method
                        })
                        .map(DeclRef::Source)
                }
                DeclRef::External(interface) => {
                    extern_interface_method(db, interface.head(db), method).map(DeclRef::External)
                }
            },
        }
    }
}

impl<'db, T> MemberResolution<'db, T> {
    /// The callable a resolution statically names, wherever it is
    /// declared: a free function, or a method's [`MethodCallee::callable`].
    /// Fields and variants name none.
    pub fn callable(&self, db: &'db dyn baml_compiler2_hir::Db) -> Option<FunctionRef<'db>> {
        match self {
            MemberResolution::Free { func } => Some(*func),
            MemberResolution::Method { callee, .. } => callee.callable(db),
            MemberResolution::Field { .. }
            | MemberResolution::Variant { .. }
            | MemberResolution::InterfaceVirtualField { .. } => None,
        }
    }
}

/// A path expression that starts at a value (`a.b.c`: one `Expr::Path`
/// node, unnumbered segments): the value its leading segments name, then one
/// member access per remaining segment. rustc keys per-segment info by
/// `HirId` because every segment has one; BAML's flat path AST does not, so
/// the whole path lives in one entry per path expression. A path that names
/// a declaration and stops there (a static, a free item, a variant with
/// nothing after it) resolves as a whole and records only a
/// `MemberResolution`.
///
/// Recorded for every path that starts at a global, for a path that goes on
/// after an enum variant, and for a path that starts at a local when it has
/// members: a bare local is fully described by name resolution.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedPath<'db, T = baml_type::Ty> {
    /// The value the members are read from.
    pub base: PathBase<'db>,
    /// The base value's type.
    pub base_ty: T,
    /// One entry per written segment after the base.
    pub members: Vec<ResolvedPathSegment<'db, T>>,
}

/// The value a path's leading written segments name. Recorded by the checker
/// so MIR reads the base without re-resolving the spelling, and so the
/// initialization-order analysis reads its edges from resolved references
/// rather than names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathBase<'db> {
    /// A local binding, a parameter, or a tagged-template body parameter.
    Local,
    /// A top-level `let` (a global variable or a client): bare `x` in the
    /// binding's own namespace, `root.ns.x` / `dep.ns.x` elsewhere.
    Global {
        /// The binding: a source `let`, or an exported row of a package
        /// served from its interface.
        binding: crate::extern_loc::GlobalRef<'db>,
        /// How many written segments name the binding (`1` for a bare name).
        segments: usize,
    },
    /// An enum variant (`Side.Left`), when the path goes on after it. A path
    /// that ends at the variant resolves as a whole
    /// ([`MemberResolution::Variant`]).
    Variant {
        enum_loc: crate::extern_loc::EnumRef<'db>,
        variant: Name,
        /// How many written segments name the variant (`2` for `Side.Left`).
        segments: usize,
    },
}

impl<'db> PathBase<'db> {
    /// How many written segments name the base.
    pub fn written_segments(&self) -> usize {
        match self {
            PathBase::Local => 1,
            PathBase::Global { segments, .. } | PathBase::Variant { segments, .. } => *segments,
        }
    }

    /// The top-level `let` the base is, if it is one.
    pub fn global(&self) -> Option<crate::extern_loc::GlobalRef<'db>> {
        match self {
            PathBase::Local | PathBase::Variant { .. } => None,
            PathBase::Global { binding, .. } => Some(*binding),
        }
    }
}

/// One member access of a [`ResolvedPath`].
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedPathSegment<'db, T = baml_type::Ty> {
    /// The value's type AFTER this segment.
    pub ty: T,
    /// What the segment names; `None` when it did not resolve.
    pub resolution: Option<MemberResolution<'db, T>>,
}

/// What one written segment of a [`ResolvedPath`] is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WrittenSegment<'a, 'db, T> {
    /// A package, namespace or enum name before the segment that names the
    /// base.
    Qualifier,
    /// The segment that names the base ([`ResolvedPath::base`]).
    Base,
    /// A member access.
    Member(&'a ResolvedPathSegment<'db, T>),
}

impl<'db, T> ResolvedPath<'db, T> {
    /// The members, when every one of them resolved: a partially resolved
    /// path still types each segment, but its members cannot be consumed
    /// positionally.
    fn resolved_members(&self) -> Option<&[ResolvedPathSegment<'db, T>]> {
        self.members
            .iter()
            .all(|segment| segment.resolution.is_some())
            .then_some(&self.members[..])
    }

    /// The type of the value after each step: the base, then every member.
    pub fn tys(&self) -> impl DoubleEndedIterator<Item = &T> {
        std::iter::once(&self.base_ty).chain(self.members.iter().map(|member| &member.ty))
    }

    /// What every member that resolved names.
    pub fn resolutions(&self) -> impl Iterator<Item = &MemberResolution<'db, T>> {
        self.members
            .iter()
            .filter_map(|member| member.resolution.as_ref())
    }

    /// What WRITTEN segment `written` is, or `None` past the end of what was
    /// recorded.
    pub fn segment_at_written(&self, written: usize) -> Option<WrittenSegment<'_, 'db, T>> {
        let base_segments = self.base.written_segments();
        match (written + 1).cmp(&base_segments) {
            std::cmp::Ordering::Less => Some(WrittenSegment::Qualifier),
            std::cmp::Ordering::Equal => Some(WrittenSegment::Base),
            std::cmp::Ordering::Greater => self
                .members
                .get(written - base_segments)
                .map(WrittenSegment::Member),
        }
    }

    /// The type of the value WRITTEN segment `written` ends at: `None` for
    /// a qualifier, which names no value.
    pub fn ty_at_written(&self, written: usize) -> Option<&T> {
        match self.segment_at_written(written)? {
            WrittenSegment::Qualifier => None,
            WrittenSegment::Base => Some(&self.base_ty),
            WrittenSegment::Member(member) => Some(&member.ty),
        }
    }

    /// The resolution of member `member_index` (0 = the first segment after
    /// the base), or `None` when any member is unresolved.
    pub fn member_resolution(&self, member_index: usize) -> Option<&MemberResolution<'db, T>> {
        self.resolved_members()?
            .get(member_index)?
            .resolution
            .as_ref()
    }

    /// The final member's resolution, or `None` when any member is
    /// unresolved.
    pub fn final_member_resolution(&self) -> Option<&MemberResolution<'db, T>> {
        self.resolved_members()?.last()?.resolution.as_ref()
    }
}

/// A recorded coercion step at an expression, consumed structurally by
/// MIR lowering - rust-analyzer's `Adjustment { kind, target }` exactly
/// (their infer.rs Adjust family: NeverToAny/Deref/Borrow/Pointer; BAML
/// has ONE adjustment kind today). The source shape is `type_of_expr`;
/// the target shape is here - TIR's bespoke `FunctionCoercion` struct
/// carried both redundantly.
#[derive(Debug, Clone, PartialEq)]
pub struct Adjustment<T = baml_type::Ty> {
    pub kind: Adjust,
    /// The post-adjustment type (the expectation the value was adapted
    /// to).
    pub target: T,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Adjust {
    /// A condition position holding a non-`bool` value (B-1563): lowering
    /// synthesizes the truthiness test (`null`/`false`/zero/empty are
    /// falsy) so the branch itself stays strict-bool.
    Truthy,
}

/// One call's argument-to-parameter matching and solved instantiation -
/// TIR's `CallPlan` minus its dead fields (`instantiated_throws` was
/// TIR-internal; `call_type_instantiations` had no consumer). Rust needs
/// no analog (no named/default arguments); the prior art is Swift's
/// Sema-recorded argument matching consumed by `SILGen`. Keyed by the CALL
/// expression.
#[derive(Debug, Clone, PartialEq)]
pub struct CallPlan<T = baml_type::Ty> {
    /// Parameter-ordered bindings over the callee's parameter list MINUS
    /// any bound receiver slot (the list written arguments match).
    /// Required parameters with no argument get no entry (the arity
    /// diagnostic is S17's).
    pub bindings: Vec<ParamBinding>,
    /// The value slots the arguments were matched against (a bound receiver
    /// excluded): the shape the call site pushes, which dispatch maps onto
    /// the executing callee's own parameter list.
    pub argument_layout: baml_type::CallLayout,
    /// The callee's solved generic instantiation in declared De Bruijn
    /// order (owner frame prefix + own suffix). Recorded raw at the
    /// instantiation site; ground after writeback.
    pub type_args: Vec<T>,
    /// How many leading `type_args` are the OWNER frame's (receiver
    /// class args for bound methods, the interface frame for virtual
    /// calls). The runtime call convention threads only the suffix as
    /// call operands - the receiver/impl frame supplies the prefix - so
    /// consumers slice here (TIR records the suffix alone; recording the
    /// full instantiation plus the split keeps the whole solution
    /// available, r-a's `node_args` shape).
    pub own_offset: usize,
    /// Whether written turbofish filled the args. The runtime plan then
    /// carries none: MIR lowers the WRITTEN types itself (TIR gates its
    /// recording on `!explicit_args_used`), and a plan entry would
    /// double-emit the operands.
    pub explicit: bool,
    /// Every WRITTEN type-argument slot, in source order, with the written
    /// shape MIR emits alongside the solved type.
    pub slots: Vec<CallTypeArgPlan<T>>,
}

// Hand-written: the derive would bound `T: Default`, which neither type
// vocabulary provides (or needs — no field holds a bare `T`).
impl<T> Default for CallPlan<T> {
    fn default() -> Self {
        CallPlan {
            bindings: Vec::new(),
            argument_layout: baml_type::CallLayout::default(),
            type_args: Vec::new(),
            own_offset: 0,
            explicit: false,
            slots: Vec::new(),
        }
    }
}

impl<T> CallPlan<T> {
    /// The written arguments the plan bound, in parameter order.
    pub fn provided_args(&self) -> impl Iterator<Item = ExprId> + '_ {
        self.bindings.iter().filter_map(|binding| match binding {
            ParamBinding::Provided { arg, .. } => Some(*arg),
            ParamBinding::OmittedDefault { .. } => None,
        })
    }
}

/// One written generic slot after its sole lowering pass.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallTypeArgPlan<T = baml_type::Ty> {
    /// Solved canonical type used by inference, equality, and digests.
    pub ty: T,
    /// Written type shape used only when MIR emits `LoadType`. It is
    /// resolved without union set-algebra so coercion try-order survives.
    pub emission_ty: T,
}

/// One lexical `let type T = …` binding: a rigid parameter whose identity is
/// the binding statement, bound in the enclosing frame from `operand` when the
/// statement runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedTypeBinding {
    pub name: baml_type::Name,
    pub parameter: baml_type::ParamTy,
    /// The `reflect.Type` or `reflect.TypeView` the slot is bound from,
    /// evaluated once when the statement runs.
    pub operand: ExprId,
    /// The declared `extends` bounds, in written order. The statement checks
    /// each one at run time, and `T` satisfies them statically afterwards. A
    /// bound that is not an interface (already diagnosed) is left out.
    pub bounds: Vec<baml_type::Interface>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParamBinding {
    Provided {
        param_index: usize,
        arg: ExprId,
    },
    OmittedDefault {
        param_index: usize,
        param_name: baml_type::Name,
    },
}

/// Inference side tables for one body owner, keyed by arena ids, mirroring
/// rust-analyzer's `InferenceResult`. Generic over the type vocabulary: the
/// public artifact (the default `T = baml_type::Ty`) is PLAIN-NATIVE —
/// `finish` disposes of every inference variable and materializes through
/// the one seam (`materialize_ty`), so no interned handle escapes
/// inference. The engine itself records in the working instantiation
/// ([`WorkingResult`], `T =` interned `Ty`), its native vocabulary.
/// Which BEP-049 SS10 rule a tagged-template tag broke.
#[derive(Debug, Clone, Copy, PartialEq)]
enum TaggedTagIssue {
    NotAFunction,
    NotMarked,
    BadBodyParam,
}

/// What the lowering→inference ingestion does with a written `_` hole.
#[derive(Debug, Clone, Copy, PartialEq)]
enum IngestHoles {
    /// An annotation-position hole: legal, anchored for unsolved reporting.
    Anchored(HoleAnchor),
    /// An expression-position hole: unconditionally diagnosed (E0147),
    /// instantiated only for recovery.
    ExprPosition(ExprId),
}

/// Where a written `_` hole sits: a body-position type annotation's ref.
#[derive(Debug, Clone, Copy, PartialEq)]
enum HoleAnchor {
    TypeRef(BodyTypeRefId),
}

/// Where an inference variable came from and the user-facing type that
/// contains it. Writeback uses this to report unsolved variables before
/// replacing them with the error sentinel.
#[derive(Debug, Clone, PartialEq, Eq)]
enum InferVarOrigin {
    TypeMustBeKnown {
        location: crate::diagnostics::DiagnosticLocation,
        containing_type: Ty,
    },
    LambdaParameter {
        lambda: ExprId,
        parameter_index: usize,
        name: baml_type::Name,
    },
    /// A generic parameter's instantiation slot at a use site that wrote
    /// no argument for it - a call, a construction, a member value. Left
    /// unsolved, it is E0002 (cannot infer type parameter) at the site.
    /// The parameter is its frame identity: two parameters spelled alike
    /// (an owner's and a method's) are two slots. An `effect` slot is a
    /// generic that occurs only in `throws` positions, which defaults to
    /// `never` instead of reporting; a class holding a value slot never
    /// defaults, whatever else it holds.
    TypeParameter {
        site: ExprId,
        param: baml_type::ParamTy,
        effect: bool,
    },
}

/// The accumulators the walk writes through, which a probe marks and
/// truncates as one value: each grows at its end, so a mark is a length
/// and the rollback a truncation (an entry may be amended in place before
/// finish; none is removed from the middle).
///
/// A probe relates types to learn whether they COULD relate and must leave
/// no trace of the attempt. The table's snapshot covers the union-find and
/// the bound ledger; these cover what the relation writes through on the
/// way - `sub` reports scoped escapes and registers obligations, resolution
/// defers pairs it cannot decide yet, checking stashes provisional
/// re-checks, and every road queues diagnostics. [`Journals::mark`] and
/// [`Journals::truncate_to`] destructure the whole struct, so a new journal
/// cannot be added without deciding its rollback.
#[derive(Default)]
struct Journals<'db> {
    /// The irreducible `Sub` residue: pairs that were neither ground nor
    /// var-headed nor decomposable when emitted; re-examined at finish once
    /// resolution has run.
    deferred_subs: Vec<(Ty, Ty, Option<ExprId>)>,
    /// The obligation worklist: registered during the walk, discharged at
    /// finish interleaved with bound resolution.
    obligations: Vec<obligations::Pending>,
    /// Pending diagnostics: anchored on arena ids, interned payloads;
    /// finalized into `InferenceResult::diagnostics` (plain types) at
    /// finish - r-a's `InferenceDiagnostic` discipline.
    pending_diags: Vec<PendingDiag<'db>>,
    /// Escapes refused with no anchor to report at (a relation reached from
    /// a pattern walk or a bound replay): each waits for the block that
    /// binds its parameter to close and is reported at that block's tail.
    anchorless_escapes: Vec<(baml_type::ParamTy, Ty)>,
    /// Ground values that checked against then-open expectations by
    /// depositing bounds; re-judged once the vars solve.
    provisional_checks: Vec<(ExprId, Ty, Ty)>,
    /// User-source origins for ordinary inference variables that require a
    /// concrete solution, in registration order: the order makes diagnostic
    /// selection stable when several source variables unify into one
    /// unresolved class.
    infer_var_origins:
        indexmap::IndexMap<baml_type::interned::InferVar, InferVarOrigin, FxBuildHasher>,
}

/// The length of every journal when a probe opened.
#[derive(Clone, Copy)]
struct JournalMark {
    deferred_subs: usize,
    obligations: usize,
    pending_diags: usize,
    anchorless_escapes: usize,
    provisional_checks: usize,
    infer_var_origins: usize,
}

impl Journals<'_> {
    fn mark(&self) -> JournalMark {
        let Journals {
            deferred_subs,
            obligations,
            pending_diags,
            anchorless_escapes,
            provisional_checks,
            infer_var_origins,
        } = self;
        JournalMark {
            deferred_subs: deferred_subs.len(),
            obligations: obligations.len(),
            pending_diags: pending_diags.len(),
            anchorless_escapes: anchorless_escapes.len(),
            provisional_checks: provisional_checks.len(),
            infer_var_origins: infer_var_origins.len(),
        }
    }

    /// Discards everything appended since `mark`.
    fn truncate_to(&mut self, mark: JournalMark) {
        let JournalMark {
            deferred_subs,
            obligations,
            pending_diags,
            anchorless_escapes,
            provisional_checks,
            infer_var_origins,
        } = mark;
        self.deferred_subs.truncate(deferred_subs);
        self.obligations.truncate(obligations);
        self.pending_diags.truncate(pending_diags);
        self.anchorless_escapes.truncate(anchorless_escapes);
        self.provisional_checks.truncate(provisional_checks);
        self.infer_var_origins.truncate(infer_var_origins);
    }
}

/// Where a speculative probe started; see [`Journals`].
///
/// `type_mismatches` is a keyed, first-writer-wins map rather than a
/// journal, so it cannot be truncated; nothing on a probe road writes it
/// (its only writer is the checking road, which a probe does not take) and
/// the rollback asserts as much.
struct ProbeCheckpoint {
    table: unify::Snapshot,
    journals: JournalMark,
    type_mismatches: usize,
}

/// What a channel's contributions are judged against: the `throws` clause
/// of the callable that owns the channel - written on the owner or a lambda,
/// taken from the expected function type for a lambda without one - or
/// nothing, for a channel that only collects (a `catch` base, a tagged
/// template's flatten block).
#[derive(Debug, Clone, Default)]
enum ThrowsClause {
    /// No closed clause: the effect is inferred from the contributions.
    #[default]
    Inferred,
    /// `throws T | _` (spec Functions rule 3): `named` joins the inferred
    /// remainder on the surface, and the contract check is suspended.
    Open { named: Ty },
    /// `throws T`: the contract every contribution is checked against, and
    /// the surface verbatim.
    Closed(Ty),
}

impl ThrowsClause {
    /// The clause as a contract, when it is one.
    fn closed(&self) -> Option<&Ty> {
        match self {
            ThrowsClause::Closed(declared) => Some(declared),
            ThrowsClause::Inferred | ThrowsClause::Open { .. } => None,
        }
    }
}

/// The effects one callable (or one `catch` base) accumulates: `throw`
/// sites and callee throws contribute into the innermost open channel.
#[derive(Debug, Clone, Default)]
struct ThrowsChannel {
    clause: ThrowsClause,
    contributions: Vec<(ExprId, Ty)>,
}

#[derive(Debug, Clone)]
struct ThrowsContract {
    declared: Ty,
    contributions: Vec<(ExprId, Ty)>,
    at: ExprId,
}

/// A kind of report the walk holds quiet while inside a construct that
/// will judge it later, or that makes it noise.
#[derive(Debug, Clone, Copy)]
enum Suppress {
    /// A member lookup that is a PROBE (TIR's `suppress_member_lookup_errors`
    /// discipline): a failed lookup reports only when no fallback tier
    /// remains - probes stay silent, the committed frame reports.
    MemberProbe,
    /// An optional-call callee inferred as an ordinary expression. Its
    /// arguments still provide specialization evidence after the callee
    /// has been typed, so a generic value diagnostic must remain
    /// conditional until the whole call has been checked.
    OptionalCallee,
    /// An or-pattern alternative, where the dead-pattern overlap check
    /// probes SILENTLY: one alt that can't match is fine (rustc's rule);
    /// only the whole `|` chain failing to overlap reports, from the chain's
    /// own frame.
    OrPattern,
    /// A silent `is` test: a disjoint runtime type test is legal and
    /// answers `false`, so the dead-pattern checks are quiet under it too -
    /// except the tuple type test, which reports for a plain test, silent
    /// or not, and is quiet only inside an alternative or a rejected rest.
    SilentTest,
    /// The subtree of an already-REJECTED rest sub-pattern. The subtree
    /// still lowers (bindings must record, no unresolved-name cascades)
    /// but further rest-shape reports and dead-pattern mismatches inside
    /// it are noise after the one rejection at the outermost structural
    /// link.
    RestReject,
}

/// An `OptionalChain` while its links are typed.
#[derive(Default)]
struct ChainFrame {
    /// Whether some `?.` link's base was nullable: the boundary unions
    /// `null` back into the chain's result.
    nullable: bool,
    /// The state after the first `?.` link's base ran, which is where the
    /// rest of the chain is skipped from when that base is null; set by the
    /// link, rejoined at the boundary ([`InferenceContext::rejoin_skipped`]).
    skip: Option<flow::SkipPoint>,
}

/// How many constructs of each [`Suppress`] kind enclose the current point.
#[derive(Debug, Default)]
struct Suppressions {
    member_probe: u32,
    optional_callee: u32,
    or_pattern: u32,
    silent_test: u32,
    rest_reject: u32,
}

impl Suppressions {
    fn depth(&self, what: Suppress) -> u32 {
        match what {
            Suppress::MemberProbe => self.member_probe,
            Suppress::OptionalCallee => self.optional_callee,
            Suppress::OrPattern => self.or_pattern,
            Suppress::SilentTest => self.silent_test,
            Suppress::RestReject => self.rest_reject,
        }
    }

    fn depth_mut(&mut self, what: Suppress) -> &mut u32 {
        match what {
            Suppress::MemberProbe => &mut self.member_probe,
            Suppress::OptionalCallee => &mut self.optional_callee,
            Suppress::OrPattern => &mut self.or_pattern,
            Suppress::SilentTest => &mut self.silent_test,
            Suppress::RestReject => &mut self.rest_reject,
        }
    }
}

/// Why a written constructor head yields no class to construct.
enum ConstructorMiss {
    /// The head resolves to nothing, or to an item that is neither a class
    /// nor an alias: reported as an unresolved constructor type.
    Unresolved,
    /// The head is a type parameter or a scoped `type` binding: it shadows
    /// every item and denotes no class to construct.
    TypeParameter,
    /// The head is an alias of a type no object literal can construct:
    /// already reported precisely.
    Reported,
}

/// S17 pending diagnostic (engine-internal): arena-anchored, payload
/// types interned (still var-carrying until finish); finalized into the
/// shared vocabulary with PLAIN types at writeback. Short-lived and
/// vec-collected, so variant size disparity is immaterial.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
enum PendingDiag<'db> {
    NonExhaustiveMatch {
        expr: ExprId,
        scrutinee: Ty,
        missing: Vec<String>,
    },
    /// A `catch_all` / `catch_all_panics` clause leaving `missing` unhandled
    /// out of the (widened) errors it `caught`.
    NonExhaustiveCatchAll {
        expr: ExprId,
        keyword: &'static str,
        caught: baml_type::Ty,
        missing: Vec<String>,
    },
    UnreachableArm {
        expr: ExprId,
        /// Catch-road unreachability is advisory (a warning); a match
        /// matrix's unreachable arm is an error (canary's split).
        warning: bool,
    },
    UnresolvedName {
        expr: ExprId,
        name: baml_type::Name,
        suggestions: Box<[baml_type::Name]>,
    },
    /// A `return` in an expression that is not a function body
    /// ([`frames::ReturnEscape::Outside`]).
    ReturnOutsideFunctionBody {
        at: crate::diagnostics::DiagnosticLocation,
        context: crate::diagnostics::ReturnContext,
    },
    /// An assignment whose target is a top-level binding.
    AssignmentToGlobal {
        target: ExprId,
        name: baml_type::Name,
    },
    UnresolvedMember {
        expr: ExprId,
        base: Ty,
        member: baml_type::Name,
    },
    /// Member lookup ran while the base was still an inference variable.
    ReceiverTypeMustBeKnown {
        expr: ExprId,
        member: baml_type::Name,
    },
    /// A body annotation failing the written-type well-formedness
    /// judgment (generic-argument bounds).
    AnnotWf {
        type_ref: BodyTypeRefId,
        error: crate::diagnostics::TirTypeError,
    },
    /// A tagged-template tag failing BEP-049 SS10's contract.
    TaggedTagInvalid {
        at: ExprId,
        name: baml_type::Name,
        func: Option<baml_compiler2_hir::loc::FunctionLoc<'db>>,
        kind: TaggedTagIssue,
    },
    /// E0147: a written `_` in an expression-position type argument.
    ExprPositionHole {
        expr: ExprId,
    },
    /// BEP-044 method disambiguation: `member` on `base` is declared by
    /// two or more realized-distinct interfaces (rustc's E0034 shape) -
    /// resolving would silently pick one, so the access must qualify
    /// with `upcast<I>()`.
    AmbiguousMember {
        expr: ExprId,
        base: Ty,
        member: baml_type::Name,
        sources: Vec<baml_type::interned::InferInterface>,
        is_field: bool,
        includes_inherent: bool,
    },
    /// An interface FIELD reached on a concrete receiver: reachable only
    /// through an explicit `obj.upcast<I>().field` projection.
    FieldRequiresProjection {
        expr: ExprId,
        base: Ty,
        member: baml_type::Name,
        interface: baml_type::interned::InferInterface,
    },
    /// A method declared with `Self` outside the receiver position,
    /// called through an existential/union receiver (Rust's `dyn`
    /// object-safety split).
    SelfRestrictedMember {
        expr: ExprId,
        interface: baml_type::interned::InferInterface,
        member: baml_type::Name,
        position: crate::diagnostics::SelfCallPosition,
    },
    /// A `self`-less interface method reached through a VALUE receiver.
    SelflessInstanceMember {
        expr: ExprId,
        interface_name: Option<baml_type::Name>,
        member: baml_type::Name,
    },
    /// An item projection's `Self` slot, judged once inference resolves it:
    /// erased (existential/union) `Self` is admitted only where the method
    /// can dispatch on it — its one required `Self`-typed parameter, whose
    /// argument the VM reads `Self` from. Pushed for EVERY item projection;
    /// a concrete or typevar slot passes silently.
    ItemProjectionSelfSlot {
        expr: ExprId,
        var: Ty,
        interface: baml_type::interned::InferInterface,
        member: baml_type::Name,
        dispatch: crate::callable::SelfDispatch,
        /// Whether the reference is a VALUE (uncalled). A receiver method
        /// with an erased `Self` dispatches fine when CALLED (the receiver
        /// value carries the concrete type), but a reified value has no
        /// resolution moment — there is no thunk carrier yet, so it is
        /// rejected.
        value_position: bool,
    },
    /// A member on a union receiver with no interface shared by every
    /// arm declaring it.
    UnionNoCommonInterface {
        expr: ExprId,
        base: Ty,
        member: baml_type::Name,
    },
    /// A member on a union receiver whose type needs one answer where the
    /// arms bind an associated type differently.
    UnionAssociatedTypeConflict {
        expr: ExprId,
        base: Ty,
        member: baml_type::Name,
        is_method: bool,
        types: Vec<Ty>,
    },
    /// An abstract type (union or interface existential) instantiating an
    /// interface-bounded generic parameter - no single runtime type to
    /// dispatch on (E0001).
    BoundedArgNotConcrete {
        expr: ExprId,
        arg: Ty,
        bound: baml_type::interned::InferInterface,
        required_for: Vec<obligations::RequiredFor>,
    },
    /// A constructor entry naming an implemented interface's FIELD; the
    /// backing class field is the constructor's key.
    InterfaceFieldInConstruction {
        object: ExprId,
        name: baml_type::Name,
        class_field: baml_type::Name,
    },
    /// A written interface qualifier that is not an interface at all:
    /// `.upcast<T>()`, or `(Base as T).item`.
    QualifierNotInterface {
        expr: ExprId,
        target: Ty,
    },
    /// `value` does not implement `interface` (an existential): a written
    /// qualifier the subject does not implement (`x.upcast<I>()`, `(Base as
    /// I).item`), or a failed `Implements` goal - the nominal verdict,
    /// never re-judged by subtyping.
    DoesNotImplement {
        expr: ExprId,
        value: Ty,
        interface: Ty,
        required_for: Vec<obligations::RequiredFor>,
    },
    /// An `Implements` goal on a known subject still pending at
    /// quiescence: more than one impl or bound could prove it, and nothing
    /// left to solve picks one.
    AmbiguousImplementation {
        expr: ExprId,
        value: Ty,
        interface: Ty,
        required_for: Vec<obligations::RequiredFor>,
    },
    /// Explicit turbofish count disagrees with the callee's declared
    /// (writable) generic params.
    WrongTypeArgArity {
        expr: ExprId,
        callee: baml_type::Name,
        expected: usize,
        got: usize,
    },
    GenericFunctionValueNotSpecialized {
        expr: ExprId,
        name: baml_type::Name,
        reference: String,
        inference_evidence: Vec<Ty>,
        specialization_args: Option<Vec<Ty>>,
        unconditional: bool,
        had_expected_type: bool,
        generic_params: Vec<baml_type::Name>,
        binding_name: Option<baml_type::Name>,
        function_shape: Option<String>,
        annotation_ty: Option<Ty>,
        specialization_example_is_safe: bool,
        specialization_syntax_available: bool,
    },
    ComputedGenericArgumentRequiresLetType {
        expr: ExprId,
        name: baml_type::Name,
    },
    /// A `let type T extends … = …` statement without an `else` block: its
    /// bounds are checked when it runs, so a miss needs somewhere to go.
    BoundedLetTypeRequiresElse {
        stmt: StmtId,
        name: baml_type::Name,
    },
    /// A `let type` operand that is a class builder's pending type.
    LetTypePendingOperand {
        expr: ExprId,
    },
    /// A constant pattern argument that does not compile.
    InvalidRegexPattern {
        expr: ExprId,
        kind: sys_regex::ErrorKind,
        message: String,
        offset: Option<usize>,
    },
    MountedPackageCallUnsupported {
        expr: ExprId,
        path: baml_type::Name,
    },
    InvalidAssignmentTarget {
        expr: ExprId,
        path: baml_type::Name,
    },
    /// A value typed by a block-scoped `let type T = …` binding would be
    /// observable outside its block: the block's value (anchored at the
    /// tail), or a thrown type an inferred clause would publish (anchored
    /// at the throw). `value` is the escaping type, `name` the binding's.
    ScopedTypeEscapesBlock {
        at: ExprId,
        name: baml_type::Name,
        value: Ty,
        kind: crate::diagnostics::ScopedTypeEscapeKind,
    },
    CannotConstructReflectionKind {
        expr: ExprId,
        class_name: baml_type::DeclName,
    },
    CannotConstructBuiltinCompanion {
        expr: ExprId,
        class_name: baml_type::DeclName,
        companion: baml_type::type_kind::BuiltinCompanion,
    },
    /// A class literal for a `rust class`.
    CannotConstructOpaqueClass {
        expr: ExprId,
        class_name: baml_type::DeclName,
    },
    NotCallable {
        expr: ExprId,
        ty: Ty,
    },
    /// The operand of a `...spread` in a list or map literal is statically
    /// no list (no map).
    InvalidSpreadOperand {
        expr: ExprId,
        ty: Ty,
        container: SpreadContainer,
    },
    ArgCountMismatch {
        expr: ExprId,
        expected: usize,
        got: usize,
    },
    UnknownNamedArg {
        expr: ExprId,
        name: baml_type::Name,
    },
    TraceUnsupportedCall {
        expr: ExprId,
    },
    RefutableLet {
        pat: PatId,
        context: crate::diagnostics::IrrefutableContextKind,
    },
    LetElseMustDiverge {
        expr: ExprId,
        got: Ty,
    },
    /// A NAMED call leaving a required parameter unfilled - reported by
    /// name, not count.
    MissingNamedArg {
        expr: ExprId,
        name: baml_type::Name,
    },
    /// A positional argument landing on a DEFAULTED (by-name-only)
    /// parameter.
    PositionalDefaultedArg {
        expr: ExprId,
        name: baml_type::Name,
    },
    /// A constructor head naming no class (with near-matches).
    UnresolvedCtor {
        expr: ExprId,
        name: baml_type::Name,
        suggestions: Box<[baml_type::Name]>,
    },
    /// A path that failed to resolve started at an item of this namespace
    /// spelled like a package: the hint that the package is out of reach.
    ItemShadowsPackage {
        expr: ExprId,
        name: baml_type::Name,
    },
    /// A constructor head that is a type parameter or a scoped `type`
    /// binding.
    ConstructedTypeParameter {
        expr: ExprId,
        name: baml_type::Name,
    },
    /// A constructor head that is an alias of a type no object literal can
    /// construct.
    AliasNotConstructible {
        expr: ExprId,
        name: baml_type::Name,
        denotes: baml_type::Ty,
    },
    /// Type arguments written on an alias, which takes none: the class's
    /// come from the alias's definition.
    AliasTakesNoTypeArgs {
        expr: ExprId,
        name: baml_type::Name,
        got: usize,
    },
    /// A positional argument after a named one.
    PositionalAfterNamed {
        expr: ExprId,
    },
    TupleElementAssign {
        expr: ExprId,
    },
    FunctionFieldNeedsParens {
        expr: ExprId,
    },
    ExplicitCleanupCall {
        expr: ExprId,
    },
    TupleIndexOutOfRange {
        expr: ExprId,
        index: i64,
        tuple: Ty,
        variant: Option<Ty>,
    },
    /// The same argument name supplied twice.
    DuplicateNamedArg {
        expr: ExprId,
        name: baml_type::Name,
    },
    /// A `match` whose scrutinee type was still open when the arms were
    /// judged: usefulness needs the type at that point, so the match is
    /// refused there whatever the variable later solves to (rustc's
    /// structural resolution at the scrutinee).
    ScrutineeTypeMustBeKnown {
        expr: ExprId,
        /// The scrutinee's type as it was at the match.
        full_type: baml_type::Ty,
    },
    /// A list pattern against a scrutinee none of whose values is a list.
    ListPatternNeverMatches {
        pat: PatId,
        scrutinee: Ty,
    },
    /// An interface pattern whose instantiation leaves the associated type
    /// `name` unpinned: nothing determines it.
    UninferredPatternAssociatedType {
        pat: PatId,
        name: baml_type::Name,
    },
    /// An interface pattern that wrote no type arguments and could adopt
    /// none from the scrutinee: nothing determines the interface's `name`.
    UninferredPatternTypeParam {
        pat: PatId,
        name: baml_type::Name,
    },
    /// E0097: declared throws members the body can never throw.
    ExtraneousThrows {
        at: ExprId,
        extra_types: Vec<String>,
    },
    /// E0097: an `unknown`-containing contract without an escaping `unknown`.
    ImpreciseUnknownThrows {
        at: ExprId,
        /// What the function actually throws, as ONE type; `None` when it
        /// throws nothing.
        inferred: Option<baml_type::Ty>,
        /// Some inferred member is a scoped thrown type's relaxation: the
        /// clause is required (removing it is E0172), only its spelling is
        /// wrong.
        needs_declaration: bool,
    },
    /// Control flow that would escape a `defer` body (BEP-042): `return`
    /// always; `break`/`continue` unless a loop opened INSIDE the defer.
    DeferEscape {
        at: crate::diagnostics::DiagnosticLocation,
        keyword: &'static str,
    },
    /// A `break`/`continue` with no loop open in its frame; `barrier` is
    /// why ([`crate::diagnostics::LoopControlBarrier`]).
    LoopControlOutsideLoop {
        stmt: StmtId,
        keyword: &'static str,
        barrier: crate::diagnostics::LoopControlBarrier,
    },
    /// A `break`/`continue` written in a header slot of the loop it binds
    /// to; a loop is left from its body.
    LoopControlInLoopHeader {
        stmt: StmtId,
        keyword: &'static str,
        slot: crate::diagnostics::LoopHeaderSlot,
    },
    /// An implicit unit met a context that is not (or not yet known to be)
    /// the unit type; judged at finish on the finalized context. See
    /// [`InferenceContext::unit_verdict`].
    ImplicitUnit {
        site: UnitSite,
        demand: UnitDemand,
    },
    /// An untyped-object property shorthand naming no in-scope value -
    /// the specialized spelling of unresolved-name, with near-matches.
    UnresolvedShorthand {
        expr: ExprId,
        name: baml_type::Name,
        suggestions: Vec<baml_type::Name>,
    },
    /// The comparison rules (TIR's family): a provably-disjoint `==`/`!=`
    /// pair warns (the comparison is a constant), and the ordering
    /// operators demand SAME-typed, `baml.ops.Compare`-implementing
    /// operands.
    ComparisonAlwaysDisjoint {
        at: ExprId,
        op: baml_compiler2_ast::BinaryOp,
        lhs: Ty,
        rhs: Ty,
    },
    OrderingDifferentTypes {
        at: ExprId,
        op: baml_compiler2_ast::BinaryOp,
        lhs: Ty,
        rhs: Ty,
    },
    OrderingRequiresCompare {
        at: ExprId,
        op: baml_compiler2_ast::BinaryOp,
        ty: Ty,
    },
    /// An object-literal entry naming no declared field of the constructed
    /// class - the plain spelling and the property-shorthand spelling get
    /// their own messages (TIR's pair). Shorthand is detected structurally
    /// (the value is a bare path spelling the field name), keeping
    /// inference span-free.
    UnknownObjectField {
        object: ExprId,
        value: ExprId,
        class_name: baml_type::DeclName,
        declared: Vec<baml_type::Name>,
        name: baml_type::Name,
        shorthand: bool,
    },
    /// A constructor without a spread omitted fields whose resolved types do
    /// not admit `null`.
    MissingRequiredObjectFields {
        object: ExprId,
        class_name: baml_type::DeclName,
        field_names: Vec<baml_type::Name>,
    },

    /// A throw site (or a callee's propagated effect) whose contribution
    /// escapes the CLOSED declared clause: TIR's throws-contract family,
    /// rendered as the dedicated E-code rather than a generic mismatch.
    ThrowsViolation {
        at: ExprId,
        declared: Ty,
        extra: Ty,
    },
    /// A `match`/`is` type pattern PROVABLY dead against its scrutinee - no
    /// realization of the in-scope rigid type variables gives them a common
    /// value (the overlap oracle's `No`). Reported like any concrete
    /// pattern/scrutinee mismatch (TIR's policy and message).
    PatternScrutMismatch {
        pat: PatId,
        expected: Ty,
        found: Ty,
    },
    TupleTypeTestNeverMatches {
        pat: PatId,
        scrutinee: Ty,
        tested: Ty,
    },
    OperatorNotApplicable {
        expr: ExprId,
        interface: &'static str,
        lhs: Ty,
        rhs: Option<Ty>,
    },
    BodyAnnot {
        type_ref: BodyTypeRefId,
        kind: crate::lower::LoweringDiagKind,
    },
    InterpolatedMaybeNull {
        expr: ExprId,
        ty: Ty,
    },
    InterpolatedRoleMarker {
        expr: ExprId,
        ty: Ty,
    },
    BareOutputFormatReference {
        expr: ExprId,
    },
    /// B-1563 truthiness: a NON-literal condition whose static type
    /// decides the branch (`if (some_fn)`, `if (instance)`) - a likely
    /// bug, warned like TS 5.6's 2872/2873.
    ConditionAlwaysConst {
        expr: ExprId,
        ty: Ty,
        always_true: bool,
    },
    GenericDestructureNoArgs {
        pat: PatId,
        class_name: baml_type::Name,
    },
    RestNotBinding {
        pat: PatId,
    },
    UnresolvedPatternName {
        pat: PatId,
        name: baml_type::Name,
        suggestions: Box<[baml_type::Name]>,
    },
    UnknownPatternField {
        pat: PatId,
        class_name: baml_type::DeclName,
        field_name: baml_type::Name,
        declared: Vec<baml_type::Name>,
    },
    UnnecessaryOptionalChain {
        expr: ExprId,
        expr_text: String,
        base_text: String,
    },
    OrBindingConflict {
        pat: PatId,
        name: baml_type::Name,
        first: Ty,
        other: Ty,
    },
    TagArgNotConstant {
        expr: ExprId,
    },
}

/// Grows one map per slice; consumers must treat a missing entry as "not
/// inferred", never as an error.
#[derive(Debug, Clone, PartialEq)]
pub struct InferenceResult<'db, T = baml_type::Ty> {
    pub type_of_expr: FxHashMap<ExprId, T>,
    pub type_of_pat: FxHashMap<PatId, T>,
    /// The owner's effect: the declared clause when written, else the
    /// canonical union of the body's throw sites and callee throws
    /// (`never` when nothing throws) - S12.
    pub throws: T,
    /// Definite check failures, keyed by the checked expression:
    /// `(expected, actual)`. Recorded always (rust-analyzer's discipline);
    /// rendered as diagnostics in S17.
    pub type_mismatches: FxHashMap<ExprId, (T, T)>,
    /// Match expressions whose unguarded arms do not cover the scrutinee.
    /// The expression types as Error; S17 renders E0062 with witnesses.
    pub non_exhaustive_matches: rustc_hash::FxHashSet<ExprId>,
    /// USER-FACING diagnostics (S17): the shared vocabulary, payloads
    /// finalized to plain types at finish. The check layer resolves the
    /// arena-ID anchors to spans and hands them to the one message stack.
    pub diagnostics: Vec<crate::diagnostics::TirDiagnostic<'db>>,
    /// Member accesses and callees resolved to their declarations, keyed
    /// by the accessing expression (a call's entry sits on the CALLEE
    /// expr, TIR's keying). S16: MIR consumes this instead of re-running
    /// resolution.
    pub member_resolutions: FxHashMap<ExprId, MemberResolution<'db, T>>,
    /// Paths that start at a value, keyed by the path expression. MIR loads
    /// a global base and makes its field-chain-vs-method decisions from
    /// here instead of re-resolving; the init-order analysis reads its
    /// dependency edges from here.
    pub path_resolutions: FxHashMap<ExprId, ResolvedPath<'db, T>>,
    /// Per-call argument matching and solved instantiations, keyed by the
    /// CALL expression. S16: MIR's argument emission and `LoadType`
    /// operands read this instead of re-planning.
    pub call_plans: FxHashMap<ExprId, CallPlan<T>>,
    /// Durable lexical `let type T = …` bindings, keyed by the statement that
    /// evaluates and installs them. MIR consumes this identity instead of
    /// rebuilding a synthetic parameter from syntax.
    pub type_bindings: FxHashMap<StmtId, ScopedTypeBinding>,
    /// Coercion steps per expression (r-a's `expr_adjustments` shape).
    /// S16: MIR synthesizes the recorded coercions instead of re-deciding.
    pub expr_adjustments: FxHashMap<ExprId, Box<[Adjustment<T>]>>,
    /// The type a null test leaves, keyed by the expression that tests:
    /// for each optional link (`a?.b`, `a?.[i]`, `f?.(..)`, `a?.m(..)`'s
    /// callee) the type of the value it reads past the test, and for
    /// `a ?? b` the type of `a` without `null`. MIR declares the local the
    /// value moves into after the test with it. A variable `x` in `x += v`
    /// has the type it is read at here, which a test may have narrowed.
    pub present_types: FxHashMap<ExprId, T>,
    /// Each `==` or `!=` that is a type test of one operand, with that
    /// operand: the other one is a single value that nothing else equals
    /// (`x == null`, `c == Color.Red`). MIR lowers it as that test, so what
    /// the checker narrows by it holds whatever `Equals` is loaded later.
    pub equality_tests: FxHashMap<ExprId, ExprId>,
    /// The owner's own parameter that every `unknown` in its INFERRED
    /// effect traces to: each contribution carrying `unknown` is a call
    /// of that one parameter, whose written clause is `throws unknown`.
    /// `None` when the clause is closed, when nothing throws `unknown`, or
    /// when any `unknown` enters elsewhere. A caller's E0096 help names the
    /// parameter only from here.
    pub unknown_throws_param: Option<Name>,
}

/// The working instantiation: the engine records in its native interned
/// vocabulary; `finish` finalizes in place and then materializes into the
/// public plain `InferenceResult` through the `materialize_ty` seam.
pub(crate) type WorkingResult<'db> = InferenceResult<'db, Ty>;

impl<T> InferenceResult<'_, T> {
    /// The empty result at the given effect seed — shared by the per-
    /// vocabulary `Default`s, whose only difference is which `never` they
    /// can spell.
    fn empty(throws: T) -> Self {
        InferenceResult {
            type_of_expr: FxHashMap::default(),
            type_of_pat: FxHashMap::default(),
            throws,
            type_mismatches: FxHashMap::default(),
            non_exhaustive_matches: rustc_hash::FxHashSet::default(),
            diagnostics: Vec::new(),
            member_resolutions: FxHashMap::default(),
            path_resolutions: FxHashMap::default(),
            call_plans: FxHashMap::default(),
            type_bindings: FxHashMap::default(),
            expr_adjustments: FxHashMap::default(),
            present_types: FxHashMap::default(),
            equality_tests: FxHashMap::default(),
            unknown_throws_param: None,
        }
    }
}

impl<'db, T> MemberResolution<'db, T> {
    /// This resolution with each type it carries converted by `convert`.
    fn try_map_types<U, E>(
        self,
        convert: &mut impl FnMut(T) -> Result<U, E>,
    ) -> Result<MemberResolution<'db, U>, E> {
        Ok(match self {
            MemberResolution::Field { class, field } => MemberResolution::Field { class, field },
            MemberResolution::Variant { enum_loc, variant } => {
                MemberResolution::Variant { enum_loc, variant }
            }
            MemberResolution::Free { func } => MemberResolution::Free { func },
            MemberResolution::Method { callee, receiver } => MemberResolution::Method {
                callee: match callee {
                    MethodCallee::Inherent(func) => MethodCallee::Inherent(func),
                    MethodCallee::Virtual {
                        interface,
                        view,
                        method,
                    } => MethodCallee::Virtual {
                        interface,
                        view: convert(view)?,
                        method,
                    },
                    MethodCallee::Concrete {
                        impl_block,
                        func,
                        frame_type_args,
                    } => MethodCallee::Concrete {
                        impl_block,
                        func,
                        frame_type_args: frame_type_args
                            .into_iter()
                            .map(&mut *convert)
                            .collect::<Result<_, E>>()?,
                    },
                },
                receiver,
            },
            MemberResolution::InterfaceVirtualField {
                interface,
                view,
                field_index,
                field,
            } => MemberResolution::InterfaceVirtualField {
                interface,
                view: convert(view)?,
                field_index,
                field,
            },
        })
    }
}

impl<T> CallPlan<T> {
    /// This plan with each type it carries converted by `convert`.
    fn try_map_types<U, E>(
        self,
        convert: &mut impl FnMut(T) -> Result<U, E>,
    ) -> Result<CallPlan<U>, E> {
        let CallPlan {
            bindings,
            argument_layout,
            type_args,
            own_offset,
            explicit,
            slots,
        } = self;
        Ok(CallPlan {
            bindings,
            argument_layout,
            type_args: type_args
                .into_iter()
                .map(&mut *convert)
                .collect::<Result<_, E>>()?,
            own_offset,
            explicit,
            slots: slots
                .into_iter()
                .map(|CallTypeArgPlan { ty, emission_ty }| {
                    Ok(CallTypeArgPlan {
                        ty: convert(ty)?,
                        emission_ty: convert(emission_ty)?,
                    })
                })
                .collect::<Result<_, E>>()?,
        })
    }
}

impl<'db, T> InferenceResult<'db, T> {
    /// This result in another type vocabulary: every type it records
    /// converted by `convert`, everything else as it was. Each struct
    /// converts by exhaustive match or field list, so a type-carrying field
    /// cannot be added without its conversion appearing here.
    pub fn try_map_types<U, E>(
        self,
        mut convert: impl FnMut(T) -> Result<U, E>,
    ) -> Result<InferenceResult<'db, U>, E> {
        fn table<K: std::hash::Hash + Eq, T, U, E>(
            table: FxHashMap<K, T>,
            convert: &mut impl FnMut(T) -> Result<U, E>,
        ) -> Result<FxHashMap<K, U>, E> {
            table
                .into_iter()
                .map(|(key, ty)| Ok((key, convert(ty)?)))
                .collect()
        }
        let InferenceResult {
            type_of_expr,
            type_of_pat,
            throws,
            type_mismatches,
            non_exhaustive_matches,
            diagnostics,
            member_resolutions,
            path_resolutions,
            call_plans,
            type_bindings,
            expr_adjustments,
            present_types,
            equality_tests,
            unknown_throws_param,
        } = self;
        Ok(InferenceResult {
            type_of_expr: table(type_of_expr, &mut convert)?,
            type_of_pat: table(type_of_pat, &mut convert)?,
            throws: convert(throws)?,
            type_mismatches: type_mismatches
                .into_iter()
                .map(|(expr, (expected, actual))| {
                    Ok((expr, (convert(expected)?, convert(actual)?)))
                })
                .collect::<Result<_, E>>()?,
            non_exhaustive_matches,
            diagnostics,
            member_resolutions: member_resolutions
                .into_iter()
                .map(|(expr, resolution)| Ok((expr, resolution.try_map_types(&mut convert)?)))
                .collect::<Result<_, E>>()?,
            path_resolutions: path_resolutions
                .into_iter()
                .map(|(expr, path)| {
                    let base_ty = convert(path.base_ty)?;
                    let members = path
                        .members
                        .into_iter()
                        .map(|segment| {
                            Ok(ResolvedPathSegment {
                                ty: convert(segment.ty)?,
                                resolution: segment
                                    .resolution
                                    .map(|resolution| resolution.try_map_types(&mut convert))
                                    .transpose()?,
                            })
                        })
                        .collect::<Result<_, E>>()?;
                    Ok((
                        expr,
                        ResolvedPath {
                            base: path.base,
                            base_ty,
                            members,
                        },
                    ))
                })
                .collect::<Result<_, E>>()?,
            call_plans: call_plans
                .into_iter()
                .map(|(expr, plan)| Ok((expr, plan.try_map_types(&mut convert)?)))
                .collect::<Result<_, E>>()?,
            type_bindings,
            expr_adjustments: expr_adjustments
                .into_iter()
                .map(|(expr, adjustments)| {
                    let adjustments = Vec::from(adjustments)
                        .into_iter()
                        .map(|adjustment| {
                            Ok(Adjustment {
                                kind: adjustment.kind,
                                target: convert(adjustment.target)?,
                            })
                        })
                        .collect::<Result<_, E>>()?;
                    Ok((expr, adjustments))
                })
                .collect::<Result<_, E>>()?,
            present_types: table(present_types, &mut convert)?,
            equality_tests,
            unknown_throws_param,
        })
    }

    /// What the callee expression of a call resolves to. A value-rooted
    /// `a.b.c()` records its members in `path_resolutions`, and the call
    /// targets the last one.
    pub fn callee_resolution(&self, callee: ExprId) -> Option<&MemberResolution<'db, T>> {
        self.member_resolutions.get(&callee).or_else(|| {
            self.path_resolutions
                .get(&callee)
                .and_then(|path| path.members.last())
                .and_then(|segment| segment.resolution.as_ref())
        })
    }

    /// Whether `expr` holds a condition the checker marked for truthiness
    /// coercion ([`Adjust::Truthy`]).
    pub fn is_truthy_condition(&self, expr: ExprId) -> bool {
        self.expr_adjustments.get(&expr).is_some_and(|adjustments| {
            adjustments
                .iter()
                .any(|adjustment| matches!(adjustment.kind, Adjust::Truthy))
        })
    }

    /// Whether the `match` at `expr` was proved exhaustive: absence from
    /// [`Self::non_exhaustive_matches`] is the proof.
    pub fn is_exhaustive_match(&self, expr: ExprId) -> bool {
        !self.non_exhaustive_matches.contains(&expr)
    }

    /// Every type this result records, with where it sits: table by table
    /// in a fixed order, each table in id order. The one enumeration of
    /// the recorded types - writeback's backstop asks it which types still
    /// carry an open class, and nothing reads a recorded type it misses.
    pub fn recorded_types(&self) -> Vec<(RecordedSite, &T)> {
        fn sorted<K: Ord + Copy, V>(table: &FxHashMap<K, V>) -> Vec<(K, &V)> {
            let mut entries: Vec<(K, &V)> =
                table.iter().map(|(key, value)| (*key, value)).collect();
            entries.sort_by_key(|(key, _)| *key);
            entries
        }
        fn resolution_types<'a, T>(resolution: &'a MemberResolution<'_, T>, out: &mut Vec<&'a T>) {
            match resolution {
                MemberResolution::InterfaceVirtualField { view, .. }
                | MemberResolution::Method {
                    callee: MethodCallee::Virtual { view, .. },
                    ..
                } => out.push(view),
                MemberResolution::Method {
                    callee:
                        MethodCallee::Concrete {
                            frame_type_args, ..
                        },
                    ..
                } => out.extend(frame_type_args.iter()),
                MemberResolution::Method {
                    callee: MethodCallee::Inherent(_),
                    ..
                }
                | MemberResolution::Field { .. }
                | MemberResolution::Variant { .. }
                | MemberResolution::Free { .. } => {}
            }
        }
        let mut recorded: Vec<(RecordedSite, &T)> = Vec::new();
        for (expr, ty) in sorted(&self.type_of_expr) {
            recorded.push((RecordedSite::Expr(expr), ty));
        }
        for (pat, ty) in sorted(&self.type_of_pat) {
            recorded.push((RecordedSite::Pat(pat), ty));
        }
        for (expr, resolution) in sorted(&self.member_resolutions) {
            let mut tys = Vec::new();
            resolution_types(resolution, &mut tys);
            recorded.extend(
                tys.into_iter()
                    .map(|ty| (RecordedSite::MemberResolution(expr), ty)),
            );
        }
        for (expr, path) in sorted(&self.path_resolutions) {
            recorded.push((RecordedSite::PathSegment(expr), &path.base_ty));
            for segment in &path.members {
                recorded.push((RecordedSite::PathSegment(expr), &segment.ty));
                if let Some(resolution) = &segment.resolution {
                    let mut tys = Vec::new();
                    resolution_types(resolution, &mut tys);
                    recorded.extend(
                        tys.into_iter()
                            .map(|ty| (RecordedSite::PathSegment(expr), ty)),
                    );
                }
            }
        }
        for (expr, plan) in sorted(&self.call_plans) {
            recorded.extend(
                plan.type_args
                    .iter()
                    .map(|ty| (RecordedSite::CallPlan(expr), ty)),
            );
            for CallTypeArgPlan { ty, emission_ty } in &plan.slots {
                recorded.push((RecordedSite::CallPlan(expr), ty));
                recorded.push((RecordedSite::CallPlan(expr), emission_ty));
            }
        }
        for (expr, adjustments) in sorted(&self.expr_adjustments) {
            recorded.extend(
                adjustments
                    .iter()
                    .map(|adjustment| (RecordedSite::Adjustment(expr), &adjustment.target)),
            );
        }
        recorded.push((RecordedSite::Throws, &self.throws));
        recorded
    }
}

impl InferenceResult<'_, baml_type::Ty> {
    /// The first recorded type that carries the error sentinel, with where it
    /// sits - `None` when none does. A body whose program has no error
    /// diagnostic records none (`erase_infer`'s precondition), and code
    /// generation probes that before it reads the tables.
    pub fn first_error_site(&self) -> Option<(RecordedSite, &baml_type::Ty)> {
        self.recorded_types()
            .into_iter()
            .find(|(_, ty)| baml_type::contains_error(ty))
    }
}

/// Where a type an [`InferenceResult`] records sits
/// ([`InferenceResult::recorded_types`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordedSite {
    /// An expression's type.
    Expr(ExprId),
    /// A pattern's type.
    Pat(PatId),
    /// A member resolution on the accessing expression: a method's frame
    /// arguments, a virtual field's interface view.
    MemberResolution(ExprId),
    /// A segment of the value-rooted path at the expression: its type, or
    /// its member resolution's.
    PathSegment(ExprId),
    /// The instantiation of the call at the expression: its type arguments
    /// and written slots.
    CallPlan(ExprId),
    /// A coercion step's target at the expression.
    Adjustment(ExprId),
    /// The owner's thrown type.
    Throws,
}

impl RecordedSite {
    /// The expression or pattern a report about the type anchors at; the
    /// owner's thrown type has none of its own.
    pub fn location(self) -> Option<crate::diagnostics::DiagnosticLocation> {
        use crate::diagnostics::DiagnosticLocation;
        match self {
            Self::Expr(expr)
            | Self::MemberResolution(expr)
            | Self::PathSegment(expr)
            | Self::CallPlan(expr)
            | Self::Adjustment(expr) => Some(DiagnosticLocation::Expr(expr)),
            Self::Pat(pat) => Some(DiagnosticLocation::Pat(pat)),
            Self::Throws => None,
        }
    }
}

impl Default for InferenceResult<'_> {
    fn default() -> Self {
        InferenceResult::empty(baml_type::Ty::never())
    }
}

impl Default for WorkingResult<'_> {
    fn default() -> Self {
        InferenceResult::empty(Ty::never())
    }
}

// SAFETY: This type owns its data. Its database lifetime only appears
// in Salsa identities; it contains no references into query storage.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for InferenceResult<'_> {}

fn infer_function_body_cycle_initial<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> InferenceResult<'db> {
    // The fixpoint seed for the signature/throws cycle
    // (`infer_body -> function_signature -> callable_throws ->
    // infer_body`): an empty result whose effect is `never`, consistent
    // with `callable_throws`' own seed.
    InferenceResult::default()
}

type LetOwnerKey = (baml_base::SourceFile, u32);

thread_local! {
    static IN_FLIGHT_LET_OWNERS: RefCell<std::collections::HashSet<LetOwnerKey>> =
        RefCell::new(std::collections::HashSet::new());
}

fn let_owner_key(
    db: &dyn baml_compiler2_hir::Db,
    let_binding: baml_compiler2_hir::loc::LetLoc<'_>,
) -> LetOwnerKey {
    (let_binding.file(db), let_binding.id(db).as_u32())
}

fn let_owner_is_in_flight(
    db: &dyn baml_compiler2_hir::Db,
    let_binding: baml_compiler2_hir::loc::LetLoc<'_>,
) -> bool {
    let key = let_owner_key(db, let_binding);
    IN_FLIGHT_LET_OWNERS.with(|owners| owners.borrow().contains(&key))
}

struct InFlightLetOwner {
    key: LetOwnerKey,
    inserted: bool,
}

impl InFlightLetOwner {
    fn enter(
        db: &dyn baml_compiler2_hir::Db,
        let_binding: baml_compiler2_hir::loc::LetLoc<'_>,
    ) -> Self {
        let key = let_owner_key(db, let_binding);
        let inserted = IN_FLIGHT_LET_OWNERS.with(|owners| owners.borrow_mut().insert(key));
        Self { key, inserted }
    }
}

impl Drop for InFlightLetOwner {
    fn drop(&mut self) {
        if self.inserted {
            IN_FLIGHT_LET_OWNERS.with(|owners| {
                owners.borrow_mut().remove(&self.key);
            });
        }
    }
}

fn infer_let_body_cycle_initial<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    let_binding: baml_compiler2_hir::loc::LetLoc<'db>,
) -> InferenceResult<'db> {
    use crate::diagnostics::{DiagnosticLocation, DiagnosticSeverity, TirDiagnostic, TirTypeError};

    let mut result = InferenceResult::default();
    let body = baml_compiler2_hir::body::let_body(db, let_binding);
    if let baml_compiler2_hir::body::LetBody::Expr(body) = body.as_ref()
        && let Some(root) = body.root_expr
    {
        result.type_of_expr.insert(root, baml_type::Ty::error());
        result.diagnostics.push(TirDiagnostic {
            error: TirTypeError::CannotInferType,
            severity: DiagnosticSeverity::Error,
            primary: DiagnosticLocation::Expr(root),
            related: Vec::new(),
            sources: TypeSources::default(),
        });
    }
    result
}

/// TRACKED (S2/S3): the crate's central query, per function. Inputs are
/// span-free by construction - the HIR body, the item type refs, the
/// body type refs, and the semantic index's structural joins (the
/// lambda-scope map replaced the last span dependence) - and the
/// `PartialEq` comparison gives downstream consumers early cutoff on
/// unchanged results.
#[salsa::tracked(returns(ref), cycle_initial = infer_function_body_cycle_initial)]
fn infer_function_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> InferenceResult<'db> {
    infer_body_impl(db, BodyOwnerId::Function(function))
}

/// TRACKED (S2/S3): top-level `let` bodies. Mutually recursive lets are an
/// error, so the query has an error-typed cycle seed while the explicit
/// in-flight set normally diagnoses before Salsa must recover.
#[salsa::tracked(returns(ref), cycle_initial = infer_let_body_cycle_initial)]
fn infer_let_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    let_binding: baml_compiler2_hir::loc::LetLoc<'db>,
) -> InferenceResult<'db> {
    let _in_flight = InFlightLetOwner::enter(db, let_binding);
    infer_body_impl(db, BodyOwnerId::Let(let_binding))
}

/// TRACKED: a function's parameter-default arena as its own inference
/// root (r-a's `DefWithBodyId::VariantId` shape - small expression
/// contexts are ordinary body owners). No cycle seed: nothing on the
/// signature road consults default inference.
#[salsa::tracked(returns(ref))]
fn infer_parameter_defaults<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> InferenceResult<'db> {
    infer_body_impl(db, BodyOwnerId::ParameterDefaults(function))
}

/// TRACKED: a class's typed-tag argument expressions as its own inference root.
#[salsa::tracked(returns(ref))]
fn infer_class_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: baml_compiler2_hir::loc::ClassLoc<'db>,
) -> InferenceResult<'db> {
    if crate::tags::checked_class_tags(db, class)
        .arg_checks
        .is_empty()
    {
        return InferenceResult::empty(baml_type::Ty::Never);
    }
    infer_body_impl(db, BodyOwnerId::ClassTags(class))
}

/// TRACKED: an enum's typed-tag argument expressions as its own inference root.
#[salsa::tracked(returns(ref))]
fn infer_enum_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enm: baml_compiler2_hir::loc::EnumLoc<'db>,
) -> InferenceResult<'db> {
    if crate::tags::checked_enum_tags(db, enm)
        .arg_checks
        .is_empty()
    {
        return InferenceResult::empty(baml_type::Ty::Never);
    }
    infer_body_impl(db, BodyOwnerId::EnumTags(enm))
}

/// The bounds the owner declared — the param env a body owner's inference
/// runs in (each rigid type variable's declared bound conjunction), in the
/// declaration side's own plain vocabulary (the lowering ctx and the fact
/// oracle take it directly).
pub(crate) fn owner_declared_bounds<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> FxHashMap<baml_type::ParamTy, Vec<baml_type::Interface>> {
    match owner {
        BodyOwnerId::Function(function) | BodyOwnerId::ParameterDefaults(function) => {
            crate::lower::function_generic_bounds(db, function)
        }
        BodyOwnerId::Let(_) | BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_) => {
            FxHashMap::default()
        }
    }
}

/// Infers types for one body owner (function or top-level let), keyed by
/// the S1 `BodyOwnerId` (rust-analyzer's `DefWithBodyId` shape). Lambdas
/// are typed inside their owner's run; parameter defaults get their own
/// inference root later. A plain dispatcher over the per-loc tracked
/// queries (HIR's `body`/`body_scope` shape - `BodyOwnerId` is an
/// ordinary enum, not a salsa struct).
pub fn infer_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> &'db InferenceResult<'db> {
    match owner {
        BodyOwnerId::Function(function) => infer_function_body(db, function),
        BodyOwnerId::Let(let_binding) => infer_let_body(db, let_binding),
        BodyOwnerId::ParameterDefaults(function) => infer_parameter_defaults(db, function),
        BodyOwnerId::ClassTags(class) => infer_class_tags(db, class),
        BodyOwnerId::EnumTags(enm) => infer_enum_tags(db, enm),
    }
}

/// A body's inference result in the run-time type vocabulary: what code
/// generation lowers from.
pub type CheckedInferenceResult<'db> =
    InferenceResult<'db, baml_type::RuntimeTy<baml_type::DeclName>>;

// SAFETY: This type owns its data. Its database lifetime only appears
// in Salsa identities; it contains no references into query storage.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for CheckedInferenceResult<'_> {}

/// Why a body has no [`CheckedInferenceResult`]: it did not check clean.
#[derive(Debug, Clone, PartialEq)]
pub enum UncheckedBody {
    /// The body has an error diagnostic.
    ErrorDiagnostic,
    /// A recorded type carries the error sentinel, the trace of a report.
    ErrorSentinel {
        site: RecordedSite,
        ty: baml_type::Ty,
    },
}

// SAFETY: This type owns its data and names no database lifetime.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for UncheckedBody {}

impl std::fmt::Display for UncheckedBody {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UncheckedBody::ErrorDiagnostic => {
                f.write_str("code generation reached a body with an error diagnostic")
            }
            UncheckedBody::ErrorSentinel { site, ty } => write!(
                f,
                "the error sentinel survived to code generation at {site:?}: {ty:?}"
            ),
        }
    }
}

/// [`infer_body`]'s result for a body that checked clean, with every type
/// it records in the run-time vocabulary. A body with an error diagnostic,
/// or one that records the error sentinel, has none: code generation runs
/// only for a world that checked clean, so reaching it with such a body is
/// an internal inconsistency the caller reports.
pub fn checked_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> Result<&'db CheckedInferenceResult<'db>, &'db UncheckedBody> {
    match owner {
        BodyOwnerId::Function(function) => checked_function_body(db, function),
        BodyOwnerId::Let(let_binding) => checked_let_body(db, let_binding),
        BodyOwnerId::ParameterDefaults(function) => checked_parameter_defaults(db, function),
        BodyOwnerId::ClassTags(class) => checked_class_tags_body(db, class),
        BodyOwnerId::EnumTags(enm) => checked_enum_tags_body(db, enm),
    }
    .as_ref()
}

#[salsa::tracked(returns(ref))]
fn checked_function_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> Result<CheckedInferenceResult<'db>, UncheckedBody> {
    checked_body_impl(db, infer_function_body(db, function))
}

#[salsa::tracked(returns(ref))]
fn checked_let_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    let_binding: baml_compiler2_hir::loc::LetLoc<'db>,
) -> Result<CheckedInferenceResult<'db>, UncheckedBody> {
    checked_body_impl(db, infer_let_body(db, let_binding))
}

#[salsa::tracked(returns(ref))]
fn checked_parameter_defaults<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
) -> Result<CheckedInferenceResult<'db>, UncheckedBody> {
    checked_body_impl(db, infer_parameter_defaults(db, function))
}

#[salsa::tracked(returns(ref))]
fn checked_class_tags_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    class: baml_compiler2_hir::loc::ClassLoc<'db>,
) -> Result<CheckedInferenceResult<'db>, UncheckedBody> {
    checked_body_impl(db, infer_class_tags(db, class))
}

#[salsa::tracked(returns(ref))]
fn checked_enum_tags_body<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    enm: baml_compiler2_hir::loc::EnumLoc<'db>,
) -> Result<CheckedInferenceResult<'db>, UncheckedBody> {
    checked_body_impl(db, infer_enum_tags(db, enm))
}

fn checked_body_impl<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    result: &InferenceResult<'db>,
) -> Result<CheckedInferenceResult<'db>, UncheckedBody> {
    if result
        .diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == crate::diagnostics::DiagnosticSeverity::Error)
    {
        return Err(UncheckedBody::ErrorDiagnostic);
    }
    // The run-time vocabulary is the plain one without the error sentinel,
    // so the narrowing refuses exactly the types `first_error_site` finds.
    if let Some((site, ty)) = result.first_error_site() {
        return Err(UncheckedBody::ErrorSentinel {
            site,
            ty: ty.clone(),
        });
    }
    Ok(result
        .clone()
        .try_map_types(|ty| {
            let expanded = crate::facts::expand_generic_aliases(db, &ty);
            baml_type::RuntimeTy::try_from(expanded)
        })
        .unwrap_or_else(|_| unreachable!("no recorded type carries the error sentinel")))
}

fn infer_body_impl<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> InferenceResult<'db> {
    let body = baml_compiler2_hir::body::body(db, owner);
    // The owner's generic frame makes `T` in body annotations resolve; the
    // signature gives parameter references their types and the body its
    // return expectation.
    let (frame, param_tys, return_ty, declared) = match owner {
        BodyOwnerId::Function(function) => {
            let signature = function_signature(db, function);
            let return_ty = crate::impls::interned_ty(&signature.ret);
            (
                function_generic_frame(db, function),
                signature
                    .params
                    .iter()
                    .map(|param| crate::impls::interned_ty(&param.ty))
                    .collect(),
                Some(return_ty),
                // The owner checks its throw sites against the WRITTEN
                // clause (a partial clause opens the contract), never the
                // caller-facing surface, which for a partial clause is
                // derived FROM those sites.
                Some(crate::lower::declared_throws(db, function)),
            )
        }
        // Defaults type in the FUNCTION's environment (its frame makes
        // `T` in a default resolve; its parameter types are each
        // default's expectation) with no return expectation and no
        // declared throws clause of their own.
        BodyOwnerId::ParameterDefaults(function) => {
            let signature = function_signature(db, function);
            (
                function_generic_frame(db, function),
                signature
                    .params
                    .iter()
                    .map(|param| crate::impls::interned_ty(&param.ty))
                    .collect(),
                None,
                None,
            )
        }
        // A global's initializer checks against its annotation the way a
        // function body checks against its declared return type.
        BodyOwnerId::Let(binding) => (
            Vec::new(),
            Vec::new(),
            crate::lower::let_declared_type(db, binding)
                .as_ref()
                .map(crate::impls::interned_ty),
            None,
        ),
        BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_) => {
            (Vec::new(), Vec::new(), None, None)
        }
    };
    let concrete_self = match owner {
        BodyOwnerId::Function(function) | BodyOwnerId::ParameterDefaults(function) => {
            // BODY-position `Self` is a PLAIN-class-method error (the
            // ratified rule: signatures resolve it, bodies do not);
            // implements-block bodies (`Self` substitutes to the subject,
            // and they are Impl-owned — in-class and out-of-body alike)
            // and interface default bodies (frame slot 0) keep theirs.
            match baml_compiler2_hir::item_data::method_owner(db, function) {
                Some(baml_compiler2_hir::item_data::MethodOwner::Class(_)) => {
                    debug_assert!(
                        baml_compiler2_hir::item_data::method_interface_target(db, function)
                            .is_none(),
                        "interface targets are recorded on impl-block methods, which are \
                         Impl-owned",
                    );
                    None
                }
                _ => crate::lower::owner_self_ty(db, function),
            }
        }
        BodyOwnerId::Let(_) | BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_) => None,
    };
    let impl_target = match owner {
        BodyOwnerId::Function(function) | BodyOwnerId::ParameterDefaults(function) => {
            crate::lower::owner_impl_target(db, function, &frame)
        }
        BodyOwnerId::Let(_) | BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_) => None,
    };
    let lower = lower_ctx_for_file(db, owner.file(db))
        .with_frame(frame)
        .with_bounds(owner_declared_bounds(db, owner))
        .with_self_ty(concrete_self)
        .with_impl_target(impl_target);
    let clause = match declared {
        Some(crate::lower::DeclaredThrows::Closed(declared)) => {
            ThrowsClause::Closed(Ty::from_plain(declared))
        }
        Some(crate::lower::DeclaredThrows::Partial { named }) => ThrowsClause::Open {
            named: Ty::from_plain(named),
        },
        Some(crate::lower::DeclaredThrows::Omitted) | None => ThrowsClause::Inferred,
    };
    let mut ctx = InferenceContext::new(db, owner, lower, param_tys, return_ty, clause);
    if let BodyOwnerId::ParameterDefaults(function) = owner {
        // The defaults arena has no single root: each parameter's default
        // checks against that parameter's declared type (its expectation
        // at the call boundary, the rule MIR's callee-entry prologue
        // relies on).
        let defaults = baml_compiler2_hir::signature::function_parameter_defaults(db, function);
        if let Some(arena) = body.expr_body() {
            ctx.register_property_shorthands(arena);
            for (index, default) in defaults.params.iter().enumerate() {
                let Some(default) = default else { continue };
                match ctx.param_tys.get(index).cloned() {
                    Some(param_ty) if !param_ty.has_error() => {
                        let source = Some(TypeSource::Param(function, index));
                        ctx.check_expr_written(arena, default.expr.expr(), &param_ty, source);
                    }
                    _ => {
                        ctx.infer_expr(arena, default.expr.expr(), &Expectation::None);
                    }
                }
            }
            ctx.check_tag_values(arena);
            ctx.backfill_untyped_patterns(arena);
        }
    } else if matches!(owner, BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_)) {
        // The tag arena has no single root: each matched tag argument checks
        // against its `build_tag` parameter's declared type and must satisfy
        // the compile-time constant expression gate.
        let arg_checks: &[(ExprId, Option<baml_type::Ty>)] = match owner {
            BodyOwnerId::ClassTags(class) => &crate::tags::checked_class_tags(db, class).arg_checks,
            BodyOwnerId::EnumTags(enm) => &crate::tags::checked_enum_tags(db, enm).arg_checks,
            _ => unreachable!(),
        };
        if let Some(arena) = body.expr_body() {
            ctx.register_property_shorthands(arena);
            for (expr_id, expected) in arg_checks {
                match expected {
                    Some(ty) => {
                        let expected_ty = crate::impls::interned_ty(ty);
                        if expected_ty.has_error() {
                            ctx.infer_expr(arena, *expr_id, &Expectation::None);
                        } else {
                            ctx.check_expr(arena, *expr_id, &expected_ty);
                        }
                    }
                    None => {
                        ctx.infer_expr(arena, *expr_id, &Expectation::None);
                    }
                }
                if !crate::tags::is_const_tag_expr(db, arena, *expr_id, &ctx.result, |ty| {
                    ty.has_error()
                }) {
                    ctx.report(PendingDiag::TagArgNotConstant { expr: *expr_id });
                }
            }
            ctx.check_tag_values(arena);
            ctx.backfill_untyped_patterns(arena);
        }
    } else if let BodyOwnerId::Function(function) = owner
        && baml_compiler2_hir::item_data::function_data(db, function)
            .trust_me_bro
            .is_some()
    {
        let invalid_anchor = body.expr_body().and_then(|expr_body| {
            let valid = expr_body.root_expr.is_some_and(|root| {
                matches!(
                    &expr_body.exprs[root],
                    Expr::Block {
                        stmts,
                        tail_expr: Some(tail),
                        ..
                    } if stmts.is_empty()
                        && match &expr_body.exprs[*tail] {
                            Expr::Literal(Literal::String(_)) => true,
                            Expr::Template {
                                tag: baml_compiler2_ast::TemplateTag::Default { .. },
                                segments,
                            } => segments
                                .iter()
                                .all(|seg| matches!(seg, baml_compiler2_ast::TemplateSegment::Text(_))),
                            _ => false,
                        }
                )
            });
            (!valid).then(|| {
                expr_body.root_expr.map_or_else(
                    || {
                        crate::diagnostics::DiagnosticLocation::Span(
                            baml_compiler2_hir::item_data::function_source_map(db, function).span,
                        )
                    },
                    crate::diagnostics::DiagnosticLocation::Expr,
                )
            })
        });
        let mut result = ctx.finish(None);
        if let Some(anchor) = invalid_anchor {
            result.diagnostics.push(crate::diagnostics::TirDiagnostic {
                error: crate::diagnostics::TirTypeError::InvalidTrustMeBroBody {
                    message: "`//baml:trust_me_bro` function body must be a single string or plain backtick literal containing inline MIR".to_string(),
                },
                severity: crate::diagnostics::DiagnosticSeverity::Error,
                primary: anchor,
                related: Vec::new(),
                sources: TypeSources::default(),
            });
        }
        return result;
    } else if let Some(expr_body) = body.expr_body() {
        ctx.infer_expr_body(expr_body);
    }
    ctx.finish(body.expr_body())
}

/// Which bounded-var classes a finish-fixpoint round may commit: the
/// eager tier solves fully-ground classes only; the ground-subset tier
/// is the quiescence-only fallback (see `finish`). Demand points
/// (`structurally_resolve`) bypass the tiers - a structure demand
/// commits from whatever has accumulated, rustc's semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SolveTier {
    Ground,
    GroundSubset,
}

/// An implicit unit (a block with no final expression, an `if` with no
/// `else`, a bare `return;`) and where it reports.
#[derive(Debug, Clone, PartialEq)]
struct UnitSite {
    at: crate::diagnostics::DiagnosticLocation,
    form: UnitSiteForm,
}

/// An [`ImplicitUnitForm`] as inference meets it, before the type expected
/// of it is known.
#[derive(Debug, Clone, Copy, PartialEq)]
enum UnitSiteForm {
    BlockWithoutTail {
        /// The block's last statement, when it is an expression: the value
        /// its `;` discards may be the one the author meant the block to
        /// have.
        last_value: Option<(StmtId, ExprId)>,
    },
    IfWithoutElse,
    BareReturn,
}

/// What its context makes of an implicit unit. See
/// [`InferenceContext::unit_verdict`].
enum UnitVerdict {
    /// The context is the unit type itself, or is already diagnosed.
    Admitted,
    /// Nothing is expected of it: what its value joins decides
    /// ([`InferenceContext::join_units`]).
    Unjudged,
    /// The context may still solve to the unit type: judged at finish.
    Pending(Ty),
    /// The context rules the unit type out.
    Refused(Ty),
}

/// What an implicit unit must agree with, judged at finish on the solved
/// types.
#[derive(Debug, Clone, PartialEq)]
enum UnitDemand {
    /// Its value flows into this type, which must be the unit type itself.
    Expected(Ty),
    /// Its value joins these others, which must hold nothing but `null`.
    Joined(Ty),
}

/// Whether execution can proceed past the current point. `Maybe & Maybe`
/// branch-combines to `Maybe`; a `return`/`throw` sets `Always`, and a block
/// whose statements always diverge types as `never`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Diverges {
    Maybe,
    Always,
}

impl Diverges {
    /// Sequential combination: diverged stays diverged.
    fn or(self, other: Diverges) -> Diverges {
        if self == Diverges::Always || other == Diverges::Always {
            Diverges::Always
        } else {
            Diverges::Maybe
        }
    }

    /// Branch combination: all branches must diverge.
    fn and(self, other: Diverges) -> Diverges {
        if self == Diverges::Always && other == Diverges::Always {
            Diverges::Always
        } else {
            Diverges::Maybe
        }
    }
}

/// Contextual type information flowing DOWN the walk - the "check" half of
/// bidirectional inference. Not a bare `Option<Ty>`: the methods encode when
/// context may CONSTRAIN (emit `Sub`) versus merely INFORM (shape container
/// literals, branch pass-through).
#[derive(Debug, Clone)]
enum Expectation<'db> {
    None,
    /// The type, and where it was written when it is an annotation's own.
    /// The source follows the expectation to whichever branch or tail ends up
    /// checked against it; an expectation DERIVED from this one (an element
    /// of the list, a field) is another type and starts without.
    HasType(Ty, Option<TypeSource<'db>>),
    /// The value is not observed: a statement expression, a loop or
    /// `defer` body. It constrains nothing,
    /// and nothing typed by a block-scoped `let type T = …` binding can leave
    /// a block through it.
    Discarded,
    /// The context is an error-recovery sentinel, already diagnosed: the
    /// value is checked against nothing and reports nothing of its own,
    /// so a single mistake in a signature does not cascade into the body.
    Erroneous,
}

impl<'db> Expectation<'db> {
    /// The `Error` sentinel is never propagated as context. Top-level only
    /// (rust-analyzer's `Expectation::has_type` discipline): a nested
    /// sentinel - e.g. the `throws Error` placeholder inside a function
    /// type until S12 - must not discard the useful structure around it.
    fn has_type(ty: Ty) -> Self {
        Self::written(ty, None)
    }

    /// [`Self::has_type`] for a type `source` wrote.
    fn written(ty: Ty, source: Option<TypeSource<'db>>) -> Self {
        if matches!(ty.kind(), InferTy::Error) {
            Expectation::Erroneous
        } else {
            let source = source.filter(|_| is_fully_written(&ty));
            Expectation::HasType(ty, source)
        }
    }

    fn only_has_type(&self) -> Option<&Ty> {
        match self {
            Expectation::HasType(ty, _) => Some(ty),
            Expectation::None | Expectation::Discarded | Expectation::Erroneous => None,
        }
    }

    fn source(&self) -> Option<TypeSource<'db>> {
        match self {
            Expectation::HasType(_, source) => *source,
            Expectation::None | Expectation::Discarded | Expectation::Erroneous => None,
        }
    }

    /// For if/match arms: drop the expectation when it resolves to a bare
    /// unsolved variable, so the first arm cannot over-constrain the rest -
    /// the arms JOIN at the merge point instead.
    fn adjust_for_branches(&self, table: &mut InferenceTable) -> Self {
        match self {
            Expectation::HasType(ty, source) => {
                let resolved = table.shallow_resolve(ty);
                if matches!(resolved.kind(), InferTy::InferVar { .. }) {
                    Expectation::None
                } else {
                    Expectation::HasType(resolved, *source)
                }
            }
            Expectation::None => Expectation::None,
            Expectation::Discarded => Expectation::Discarded,
            Expectation::Erroneous => Expectation::Erroneous,
        }
    }
}

/// One inference run over one body owner: the table, the accumulating
/// result, and the bidirectional expression walk.
struct InferenceContext<'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    facts: Facts<'db>,
    index: &'db FileSemanticIndex<'db>,
    /// The owner body's scope: the key half mapping this body's `ExprId`s
    /// into the semantic index's per-file tables, and the guard that keeps
    /// parameter lookups from crossing into lambda scopes.
    owner_scope: Option<FileScopeId>,
    /// Parameter types for each lambda scope this run has walked, deduced by
    /// `infer_lambda`; the lambda-scope analog of `param_tys`.
    lambda_params: FxHashMap<FileScopeId, Vec<Ty>>,
    /// The flow-narrowing overlay: a binding's refined type where a fact
    /// about it is in force, consulted before `type_of_pat`. Grown eagerly
    /// along the structured walk; see [`flow`].
    flow: flow::Flow,
    /// Lowering for body-position type annotations, carrying the owner's
    /// generic frame.
    lower: LowerCtx<'db>,
    /// Active lexical runtime type names, innermost last. The declaration
    /// lowering context remains immutable; body-owned type lowering forks it
    /// with these rigid parameters.
    scoped_type_bindings: Vec<ScopedTypeBinding>,
    /// The body this run infers. The full identity, not just its function,
    /// lets a top-level let's malformed self-reference fail closed
    /// instead of recursively asking Salsa for the inference result being
    /// built, and tells a defaults arena from its function's body.
    owner: BodyOwnerId<'db>,
    /// The owner's parameter types, from its lowered signature, indexed by
    /// declaration position.
    param_tys: Vec<Ty>,
    /// Every type annotation written in this body, pre-lowered to span-free
    /// `TypeRef`s (the rust-analyzer bodies-own-their-type-refs shape).
    type_refs: Arc<BodyTypeRefs>,
    /// The control frames the walk is inside, innermost last; the bottom
    /// frame is the body owner's. See [`frames::ControlFrame`].
    frames: nunny::Vec<frames::ControlFrame<'db>>,
    /// The effect-channel stack: contributions from `throw` sites and
    /// callee throws accumulate into the top. The bottom entry is the
    /// owner's channel, carrying its declared clause; lambdas and `catch`
    /// bases push their own.
    throws_channels: Vec<ThrowsChannel>,
    /// Explicit, closed contracts whose coverage is checked after inference.
    throws_contracts: Vec<ThrowsContract>,
    /// Calls (keyed by call and by callee expression) whose `unknown` effect
    /// enters through a function-typed parameter that writes `throws
    /// unknown`: the parameter an E0096 at that expression names.
    unknown_throws_params: FxHashMap<ExprId, crate::diagnostics::UnknownThrowsParam>,
    /// Callee expressions of direct calls to the owner's own parameter
    /// whose written clause is `throws unknown`, keyed by the CALLEE only:
    /// the contribution recorded there is that call's effect alone. A
    /// `catch` re-records its merged remainder at the call or base
    /// expression, never here, so a merged fact is never attributed.
    own_unknown_param_callees: FxHashMap<ExprId, Name>,
    /// Every `_` hole instantiated as a fresh table variable, with the
    /// site it was written at. A hole whose class is still unsolved at
    /// finalize reports E0147 `CannotInferType` there (rustc's E0282
    /// discipline) instead of leaking a bare `Infer` into lowering.
    hole_vars: Vec<(baml_type::interned::InferVar, HoleAnchor)>,
    diagnosed_infer_vars: rustc_hash::FxHashSet<baml_type::interned::InferVar>,
    /// One lowering per written body annotation (rust-analyzer's
    /// discipline): the let rule, the pattern walk, and the backfill all
    /// read the SAME lowered type - and so the same instantiated hole
    /// vars - for one `BodyTypeRefId`. Without this, a `_` hole instantiates
    /// once per consumer and only the demand-connected copy solves.
    annotation_cache: FxHashMap<BodyTypeRefId, CachedAnnotation<'db>>,
    /// Nesting depth of silent pattern probes (e.g. catch-arm claim probing)
    /// that truncate `journals.pending_diags` after running. Annotations first
    /// lowered inside a silent probe stash their intrinsic diagnostics in
    /// `annotation_cache` and flush them on the committed walk.
    silent_probe_depth: u32,
    /// Hole-carrying body annotations whose generic-argument bounds could not
    /// be judged at lowering time: re-checked at `finish` once inference solves
    /// their holes, with the lexical `let type` bounds active at the site.
    deferred_annotation_wf: Vec<DeferredAnnotationWf>,
    /// Per-body memoization of ground canonical forms. Inference-bearing types
    /// bypass it because their meaning changes as the table solves variables.
    canonical_cache: baml_type::normalize::InternedCanonicalCache,
    /// The reports held quiet at the current point; see [`Suppress`].
    suppressions: Suppressions,
    table: InferenceTable,
    /// The accumulators a probe rolls back; see [`Journals`].
    journals: Journals<'db>,
    /// The expression whose CHECK is currently relating types - r-a's
    /// `ObligationCause`: obligations born inside a structural `sub`
    /// recursion anchor their eventual diagnostic here.
    obligation_anchor: Option<ExprId>,
    /// One frame per enclosing `OptionalChain` (chains nest through
    /// arguments), owned by the chain BOUNDARY - TS short-circuit
    /// semantics, where intermediate links see the non-null type.
    chains: Vec<ChainFrame>,
    /// Shorthand value expressions and the exact property name they require.
    /// Populated from the structural AST before inference so the ordinary path
    /// resolver can select the specialized unresolved-name diagnostic.
    property_shorthand_values: FxHashMap<ExprId, baml_type::Name>,
    /// Per open block, the bindings its `defer`s armed so far assign. The
    /// block's normal exit and every `break`/`continue` edge through it run
    /// those defers, so the facts about those bindings end there.
    block_defer_writes: Vec<FxHashSet<BindingId>>,
    /// What the walk decided about loops without an exit and jumps without
    /// a loop, for the reachability pass.
    loop_verdicts: flow::LoopVerdicts,
    /// The body's root expression, kept for finish-time anchors (the
    /// extraneous-throws warning has no arena node of its own).
    body_root: Option<ExprId>,
    /// Conditions and `!` operands whose type still carried an inference
    /// variable at check time; decided at finish on the final type.
    pending_truthy_conditions: Vec<crate::infer::truthy::PendingCondition>,
    /// Expressions checked where only the unit type is admitted, with the
    /// expression that produces their value and why the position is unit.
    /// A mismatch recorded at one of them is a value that would be dropped
    /// silently: it reports at the producer, naming the remedy, instead of
    /// as a bare mismatch on the whole expression.
    unit_positions: FxHashMap<ExprId, (ExprId, UnitContext)>,
    /// Where the type each expression was last checked against was written,
    /// with that type: a mismatch reads its source here when it reports
    /// against the same type.
    expected_sources: FxHashMap<ExprId, (Ty, TypeSource<'db>)>,
    /// Operands of a `...spread` in a list or map literal whose element (or
    /// key and value) types were checked against the literal's expectation.
    /// A mismatch recorded at one of them compares those contributed types,
    /// not the operand's own type, and reports as such.
    spread_sites: FxHashMap<ExprId, SpreadContainer>,
    /// Implicit units that met no expectation, keyed by the expression whose
    /// value they are: a block carries its tail's, and a join of nothing but
    /// unit values carries its branches'. [`Self::join_units`] reports one
    /// that joins any other value.
    unjudged_units: FxHashMap<ExprId, Vec<UnitSite>>,
    /// The file whose body this context infers: the viewer every visibility
    /// question is asked from, and the home of package-scoped lookups (the
    /// overlap oracle's alias map enumerates its package plus the
    /// dependency closure).
    owner_file: baml_base::SourceFile,
    /// The enclosing scope's PLAIN bound env for the written-type
    /// well-formedness judgment on body annotations, built lazily like
    /// the overlap aliases.
    wf_scope_env:
        std::cell::OnceCell<rustc_hash::FxHashMap<baml_type::ParamTy, Vec<baml_type::Interface>>>,
    /// The pattern-reachability oracle's pre-folded alias map, built once
    /// per inference on first use (TIR's `normalized_overlap_aliases`).
    overlap_aliases:
        std::cell::OnceCell<std::collections::HashMap<baml_type::DeclName, baml_type::Ty>>,
    /// A binding's runtime operand can be reached by more than one inference
    /// road (for example the claim and body passes over a catch arm). Its
    /// expression effects and diagnostics must still be inferred once.
    validated_runtime_operands: rustc_hash::FxHashSet<ExprId>,
    result: WorkingResult<'db>,
}

impl<'db> InferenceContext<'db> {
    /// A context for `owner`'s body, typed in `lower`'s environment with
    /// its signature's parameter types, return expectation and `throws`
    /// clause.
    fn new(
        db: &'db dyn baml_compiler2_hir::Db,
        owner: BodyOwnerId<'db>,
        lower: LowerCtx<'db>,
        param_tys: Vec<Ty>,
        return_ty: Option<Ty>,
        clause: ThrowsClause,
    ) -> InferenceContext<'db> {
        let owner_file = owner.file(db);
        let owner_scope =
            baml_compiler2_hir::body::body_scope(db, owner).map(|scope| scope.file_scope_id(db));
        InferenceContext {
            db,
            facts: Facts::with_bounds(
                db,
                owner.file(db).source_root(db),
                owner_declared_bounds(db, owner),
            ),
            index: baml_compiler2_hir::file_semantic_index(db, owner_file),
            owner_scope,
            lambda_params: FxHashMap::default(),
            flow: FxHashMap::default(),
            lower,
            scoped_type_bindings: Vec::new(),
            owner,
            param_tys,
            type_refs: baml_compiler2_hir::body_type_refs::body_type_refs(db, owner),
            frames: nunny::Vec::of(frames::ControlFrame::owner(
                return_ty,
                match owner {
                    BodyOwnerId::Function(function) => Some(TypeSource::Return(function)),
                    _ => None,
                },
                owner_scope,
            )),
            throws_channels: vec![ThrowsChannel {
                clause,
                contributions: Vec::new(),
            }],
            throws_contracts: Vec::new(),
            unknown_throws_params: FxHashMap::default(),
            own_unknown_param_callees: FxHashMap::default(),
            hole_vars: Vec::new(),
            diagnosed_infer_vars: rustc_hash::FxHashSet::default(),
            annotation_cache: FxHashMap::default(),
            silent_probe_depth: 0,
            deferred_annotation_wf: Vec::new(),
            canonical_cache: baml_type::normalize::InternedCanonicalCache::default(),
            suppressions: Suppressions::default(),
            table: InferenceTable::new(),
            journals: Journals::default(),
            obligation_anchor: None,
            chains: Vec::new(),
            property_shorthand_values: FxHashMap::default(),
            block_defer_writes: Vec::new(),
            loop_verdicts: flow::LoopVerdicts::default(),
            body_root: None,
            pending_truthy_conditions: Vec::new(),
            unit_positions: FxHashMap::default(),
            expected_sources: FxHashMap::default(),
            spread_sites: FxHashMap::default(),
            unjudged_units: FxHashMap::default(),
            owner_file,
            overlap_aliases: std::cell::OnceCell::new(),
            wf_scope_env: std::cell::OnceCell::new(),
            validated_runtime_operands: rustc_hash::FxHashSet::default(),
            result: WorkingResult::default(),
        }
    }

    /// The semantic-index key for an expression under the CURRENT scope:
    /// `ParameterDefault` when this run infers a default arena and the
    /// walk sits at the owner scope (the builder's `walk_parameter_defaults`
    /// keys those expressions so), `Body` everywhere else (lambda bodies
    /// included - their frame names their scope).
    fn metadata_key(&self, expr: ExprId) -> Option<ExprMetadataKey> {
        let scope = self.current_scope()?;
        let metadata_scope = if Some(scope) == self.owner_scope {
            match self.owner {
                BodyOwnerId::ParameterDefaults(_) => ExprMetadataScope::ParameterDefault(scope),
                BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_) => {
                    ExprMetadataScope::TagArg(scope)
                }
                BodyOwnerId::Function(_) | BodyOwnerId::Let(_) => ExprMetadataScope::Body(scope),
            }
        } else {
            ExprMetadataScope::Body(scope)
        };
        Some(ExprMetadataKey::new(metadata_scope, expr))
    }

    fn infer_expr_body(&mut self, body: &ExprBody) {
        self.register_property_shorthands(body);
        self.body_root = body.root_expr;
        if let Some(root) = body.root_expr {
            let return_ty = self.return_frame().expected.clone();
            match return_ty {
                Some(return_ty) if !return_ty.has_error() => {
                    self.check_expr_written(body, root, &return_ty, self.return_frame().source);
                }
                Some(_) => {
                    self.infer_expr(body, root, &Expectation::Erroneous);
                }
                None => {
                    self.infer_expr(body, root, &Expectation::None);
                }
            }
        }
        self.check_tag_values(body);
        self.backfill_untyped_patterns(body);
    }

    /// Backfills patterns the walk did not type. A TYPE-EXPRESSION node
    /// (an annotation or ascription, or an OR of them) records the type
    /// it DENOTES - typed coverage, TIR's convention (A2); everything
    /// else records the sentinel so gaps stay visible. Shared by the
    /// body drive and the parameter-defaults drive.
    fn backfill_untyped_patterns(&mut self, body: &ExprBody) {
        let unfilled: Vec<PatId> = body
            .patterns
            .iter()
            .map(|(pat_id, _)| pat_id)
            .filter(|pat_id| !self.result.type_of_pat.contains_key(pat_id))
            .collect();
        for pat_id in unfilled {
            let ty = self
                .pattern_ascription_ty(body, pat_id)
                .unwrap_or_else(Ty::error);
            self.result.type_of_pat.insert(pat_id, ty);
        }
    }

    fn register_property_shorthands(&mut self, body: &ExprBody) {
        for (_, expr) in body.exprs.iter() {
            if let Expr::Object { fields, .. } = expr {
                for field in fields {
                    if field.syntax == PropertySyntax::Shorthand {
                        self.property_shorthand_values
                            .insert(field.value, field.name.clone());
                    }
                }
            }
        }
    }

    /// Checking mode: infer with the expectation, then constrain -
    /// `Sub(actual, expected)`, discharged eagerly. Definite failures are
    /// recorded against the checked expression, never dropped.
    ///
    /// A block that ends in a value where the unit type is expected is
    /// marked as a [`Self::unit_positions`] entry: the value would be
    /// dropped silently, so its mismatch reports at the expression that
    /// produces it and names the remedy.
    fn check_expr(&mut self, body: &ExprBody, expr: ExprId, expected: &Ty) -> Ty {
        self.check_expr_written(body, expr, expected, None)
    }

    /// [`Self::check_expr`] against a type `source` wrote.
    fn check_expr_written(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        expected: &Ty,
        source: Option<TypeSource<'db>>,
    ) -> Ty {
        self.check_expr_fits(body, expr, expected, source).0
    }

    /// [`Self::check_expr`], also answering whether the expression fits as
    /// far as is known now.
    fn check_expr_fits(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        expected: &Ty,
        source: Option<TypeSource<'db>>,
    ) -> (Ty, bool) {
        let expectation = Expectation::written(expected.clone(), source);
        let ty = self.infer_expr(body, expr, &expectation);
        // Whether the unit type is what was expected is asked when the
        // mismatch reports: the expectation may not be solved yet.
        let tail = value_tail(body, expr);
        if tail != expr {
            self.unit_positions.insert(expr, (tail, UnitContext::Block));
        }
        let fits = self.check_fits(expr, &ty, expected, expectation.source());
        (ty, fits)
    }

    /// Types one branch of an `if`, `match` or `catch`. A hard expectation
    /// CHECKS each branch (rustc coerces every arm to the expectation): a
    /// failing one reports at ITSELF and recovers as the expectation, so the
    /// join does not report the same mismatch again on the whole expression,
    /// nor one branch's mistake hide another's. A passing one keeps its
    /// ACTUAL type (literal grain survives the join).
    fn infer_branch(&mut self, body: &ExprBody, branch: ExprId, expected: &Expectation<'db>) -> Ty {
        match expected.only_has_type() {
            Some(expected_ty) => {
                let (actual, fits) =
                    self.check_expr_fits(body, branch, expected_ty, expected.source());
                if fits { actual } else { expected_ty.clone() }
            }
            None => self.infer_expr(body, branch, expected),
        }
    }

    /// The checking half of [`Self::check_expr`]: relate an already inferred
    /// `ty` to `expected` at `expr`, recording the mismatch or the adapter.
    fn check_inferred(
        &mut self,
        expr: ExprId,
        ty: Ty,
        expected: &Ty,
        source: Option<TypeSource<'db>>,
    ) -> Ty {
        self.check_fits(expr, &ty, expected, source);
        ty
    }

    /// The function a call to `callee` runs, when source declares it.
    fn source_callee(&self, callee: ExprId) -> Option<baml_compiler2_hir::loc::FunctionLoc<'db>> {
        match self.result.callee_resolution(callee)?.callable(self.db)? {
            DeclRef::Source(function) => Some(function),
            DeclRef::External(_) => None,
        }
    }

    /// The declaration of `function`'s parameter `index` as the source of
    /// `ty`, unless the call instantiated it to another type.
    fn param_source(
        &self,
        function: baml_compiler2_hir::loc::FunctionLoc<'db>,
        index: usize,
        ty: &Ty,
    ) -> Option<TypeSource<'db>> {
        let param = function_signature(self.db, function).params.get(index)?;
        (crate::impls::interned_ty(&param.ty) == *ty).then_some(TypeSource::Param(function, index))
    }

    /// The sources of a mismatch recorded at `expr`.
    fn mismatch_sources(
        &self,
        body: Option<&ExprBody>,
        result: &WorkingResult<'db>,
        expr: ExprId,
        expected: &Ty,
        actual: &Ty,
    ) -> TypeSources<'db> {
        TypeSources {
            expected: self
                .expected_sources
                .get(&expr)
                .filter(|(written, _)| written == expected)
                .map(|(_, source)| *source),
            found: body
                .and_then(|body| self.value_source(body, result, value_tail(body, expr), actual)),
        }
    }

    /// Where the type `ty` of the value `expr` was written: at the literal
    /// itself, or at the declaration of the binding or function it reads.
    /// The declared type is compared with `ty`, so a narrowed binding or an
    /// instantiated return type has no source.
    fn value_source(
        &self,
        body: &ExprBody,
        result: &WorkingResult<'db>,
        expr: ExprId,
        ty: &Ty,
    ) -> Option<TypeSource<'db>> {
        if !is_fully_written(ty) {
            return None;
        }
        match &body.exprs[expr] {
            Expr::Null => Some(TypeSource::UnitLiteral(expr)),
            Expr::Call { callee, .. } => {
                let resolution = result.callee_resolution(*callee)?;
                let DeclRef::Source(function) = resolution.callable(self.db)? else {
                    return None;
                };
                let ret = &function_signature(self.db, function).ret;
                (crate::impls::interned_ty(ret) == *ty).then_some(TypeSource::Return(function))
            }
            Expr::Path(segments) if segments.len() == 1 => {
                let Some(PathResolution::Local(binding)) =
                    self.index.path_resolution(self.metadata_key(expr)?)
                else {
                    return None;
                };
                match binding.kind {
                    BindingKind::Parameter(index) if Some(binding.scope) == self.owner_scope => {
                        let (BodyOwnerId::Function(function)
                        | BodyOwnerId::ParameterDefaults(function)) = self.owner
                        else {
                            return None;
                        };
                        self.param_source(function, index, ty)
                    }
                    BindingKind::Parameter(_) => None,
                    BindingKind::Local(index) => {
                        let bindings = self
                            .index
                            .scope_bindings
                            .get(binding.scope.index() as usize)?;
                        let bind = bindings.bindings.get(index as usize)?.bind_pattern;
                        let Pattern::Bind {
                            subpat: Some(annotation),
                            ..
                        } = body.patterns[bind]
                        else {
                            return None;
                        };
                        let id = *self.type_refs.pattern_types.get(&annotation)?;
                        (self.annotation_cache.get(&id)?.ty == *ty)
                            .then_some(TypeSource::Ascription(annotation))
                    }
                }
            }
            _ => None,
        }
    }

    /// [`Self::check_inferred`], answering whether `ty` fits as far as is
    /// known now.
    fn check_fits(
        &mut self,
        expr: ExprId,
        ty: &Ty,
        expected: &Ty,
        source: Option<TypeSource<'db>>,
    ) -> bool {
        match source {
            Some(source) => self
                .expected_sources
                .insert(expr, (expected.clone(), source)),
            None => self.expected_sources.remove(&expr),
        };
        let saved_anchor = self.obligation_anchor.replace(expr);
        let fits = self.sub(ty, expected);
        self.obligation_anchor = saved_anchor;
        if !fits {
            self.result
                .type_mismatches
                .insert(expr, (expected.clone(), ty.clone()));
        } else {
            // A GROUND value checked against a still-open expectation
            // passed by DEPOSITING a bound; whether it actually fits is
            // only known once the var solves. Stash for the finalize
            // re-check (the establishment-order road: a later push's
            // incompatible element reports here).
            if (expected.has_infer() || ty.has_infer()) && !ty.has_error() {
                self.journals
                    .provisional_checks
                    .push((expr, expected.clone(), ty.clone()));
            }
        }
        fits
    }

    /// Supply value context without checking the outer relation. Return values
    /// use `check_expr`; thrown values need effect diagnostics and panic filtering
    /// instead, but share the same contextual inference.
    fn infer_expr_with_hint(&mut self, body: &ExprBody, expr: ExprId, expected: Option<&Ty>) -> Ty {
        let expectation = expected
            .cloned()
            .map_or(Expectation::None, Expectation::has_type);
        self.infer_expr(body, expr, &expectation)
    }

    fn infer_throw(&mut self, body: &ExprBody, value: ExprId) {
        let expected = self
            .throws_channels
            .last()
            .and_then(|channel| channel.clause.closed().cloned());
        let thrown = self.infer_expr_with_hint(body, value, expected.as_ref());
        self.record_throw(value, &thrown);
    }

    /// `at` is the `return` itself, for a bare `return;` to report at. A
    /// `return` that leaves a `defer` body or an expression context
    /// ([`Self::return_escape`]) is rejected and still typed against the
    /// innermost callable, so its value gets no second report.
    fn infer_return(
        &mut self,
        body: &ExprBody,
        value: Option<ExprId>,
        at: crate::diagnostics::DiagnosticLocation,
    ) {
        match self.return_escape() {
            Some(frames::ReturnEscape::Defer) => {
                self.report(PendingDiag::DeferEscape {
                    at: at.clone(),
                    keyword: "return",
                });
            }
            Some(frames::ReturnEscape::Outside(context)) => {
                self.report(PendingDiag::ReturnOutsideFunctionBody {
                    at: at.clone(),
                    context,
                });
            }
            None => {}
        }
        let frame = self.return_frame();
        let (expected, source, floor) = (
            frame.expected.clone(),
            frame.source,
            frame.scoped_bindings_floor,
        );
        let returned = match value {
            Some(value) => {
                let context = expected.as_ref().filter(|expected| !expected.has_error());
                let expectation = match (&expected, context) {
                    (_, Some(context)) => Expectation::written(context.clone(), source),
                    (Some(_), None) => Expectation::Erroneous,
                    (None, None) => Expectation::None,
                };
                let ty = self.infer_expr(body, value, &expectation);
                let units = self.take_units(value);
                let ty = match self.frame_scoped_param(&ty, floor) {
                    // A context already diagnosed suppresses the escape too.
                    Some(_) if expected.as_ref().is_some_and(Ty::has_error) => ty,
                    // A `return` leaves every block of its frame at once, so a
                    // value typed by a binding the frame opened is judged
                    // here, at the return, the way a declared `throws` judges
                    // a throw: the binding is still in scope, so the closing
                    // brace would never see it, and a frame candidate carries
                    // no anchor to report at.
                    Some(escaped) => {
                        let context = context
                            .map(|context| self.table.resolve_completely(context))
                            .filter(|context| self.frame_scoped_param(context, floor).is_none());
                        self.publish_scoped_value(value, &escaped, &ty, context)
                    }
                    None => match context {
                        Some(context) => {
                            self.check_inferred(value, ty, context, expectation.source())
                        }
                        None => ty,
                    },
                };
                Returned { ty, units }
            }
            // `return;` is shorthand for `return null;`.
            None => {
                let site = UnitSite {
                    at,
                    form: UnitSiteForm::BareReturn,
                };
                let verdict = self.unit_verdict(expected.as_ref());
                let (ty, unjudged) = self.settle_unit(site, verdict);
                if let Some(expected) = &expected
                    && !ty.has_error()
                {
                    self.sub(&ty, expected);
                }
                Returned {
                    ty,
                    units: unjudged.into_iter().collect(),
                }
            }
        };
        self.return_frame_mut().candidates.push(returned);
    }

    /// What its context makes of an *implicit unit*: a block with no final
    /// expression, an `if` with no `else`, or a bare `return;`. Each
    /// evaluates to the unit value without the author writing it, so it is
    /// admitted only where the unit type itself is expected. Subtyping alone
    /// would be too permissive: `null <: int?`, so a forgotten value would
    /// become a silent `null`. Where nothing is expected the form is unit as
    /// long as nothing else joins it, which its join decides.
    fn unit_verdict(&mut self, expected: Option<&Ty>) -> UnitVerdict {
        let Some(expected) = expected else {
            return UnitVerdict::Unjudged;
        };
        let expected = self.table.resolve_completely(expected);
        let expanded = if matches!(
            expected.kind(),
            InferTy::TypeAlias(..) | InferTy::GenericTypeAlias(..)
        ) {
            self.expand_alias_ty(&expected)
        } else {
            expected.clone()
        };
        if matches!(expanded.kind(), InferTy::Error) {
            return UnitVerdict::Admitted;
        }
        if may_become_unit(&expanded) {
            UnitVerdict::Pending(expected)
        } else if self.cached_equivalent(&expected, &Ty::null()) {
            UnitVerdict::Admitted
        } else {
            UnitVerdict::Refused(expected)
        }
    }

    /// Records `verdict` for the implicit unit at `site`. Returns its type,
    /// the error sentinel when refused so the one mistake does not report
    /// again as a mismatch against the same context, and the site itself
    /// when it is left to its join.
    fn settle_unit(&mut self, site: UnitSite, verdict: UnitVerdict) -> (Ty, Option<UnitSite>) {
        match verdict {
            UnitVerdict::Admitted => (Ty::null(), None),
            UnitVerdict::Unjudged => (Ty::null(), Some(site)),
            UnitVerdict::Pending(expected) => {
                self.report(PendingDiag::ImplicitUnit {
                    site,
                    demand: UnitDemand::Expected(expected),
                });
                (Ty::null(), None)
            }
            UnitVerdict::Refused(expected) => {
                self.report(PendingDiag::ImplicitUnit {
                    site,
                    demand: UnitDemand::Expected(expected),
                });
                (Ty::error(), None)
            }
        }
    }

    /// [`Self::settle_unit`] for an implicit unit that is an expression: a
    /// tail-less block or a lone `if`. One left to its join is carried as
    /// that expression's value.
    fn implicit_unit(&mut self, expr: ExprId, form: UnitSiteForm, verdict: UnitVerdict) -> Ty {
        let site = UnitSite {
            at: crate::diagnostics::DiagnosticLocation::Expr(expr),
            form,
        };
        let (ty, unjudged) = self.settle_unit(site, verdict);
        if let Some(site) = unjudged {
            self.unjudged_units.insert(expr, vec![site]);
        }
        ty
    }

    /// The implicit units `expr`'s value carries, unjudged.
    fn take_units(&mut self, expr: ExprId) -> Vec<UnitSite> {
        self.unjudged_units.remove(&expr).unwrap_or_default()
    }

    /// Judges the implicit units among the values a join combines (the
    /// branches of an `if`, the arms of a `match` or `catch`, a literal's
    /// elements, a lambda's returns) that met no expectation on their way
    /// to it. A join of nothing but unit values is itself unit, so its units
    /// are returned to be carried on; beside any other value, each is a
    /// silent `null` and is reported. The join's own expectation judges them
    /// too: the branches did not see it when it was an inference variable,
    /// held back so the first branch cannot fix it for the rest.
    fn join_units(
        &mut self,
        parts: Vec<(Ty, Vec<UnitSite>)>,
        expected: &Expectation<'db>,
    ) -> Vec<UnitSite> {
        let mut others = Vec::new();
        let mut sites = Vec::new();
        for (ty, units) in parts {
            if units.is_empty() {
                others.push(ty);
            } else {
                sites.extend(units);
            }
        }
        if sites.is_empty() {
            return sites;
        }
        let expected = match expected {
            Expectation::None => None,
            Expectation::HasType(expected, _) => Some(expected.clone()),
            // Nothing reads the join, or its context is already diagnosed.
            Expectation::Discarded | Expectation::Erroneous => return Vec::new(),
        };
        let others = self.join(&others);
        let others = self.widen_fresh(&others);
        let resolved = self.table.resolve_completely(&others);
        let all_unit = !resolved.has_infer() && self.cached_subtype(&resolved, &Ty::null());
        if !all_unit {
            for site in &sites {
                self.report(PendingDiag::ImplicitUnit {
                    site: site.clone(),
                    demand: UnitDemand::Joined(others.clone()),
                });
            }
        }
        match expected {
            Some(expected) => {
                for site in sites {
                    self.report(PendingDiag::ImplicitUnit {
                        site,
                        demand: UnitDemand::Expected(expected.clone()),
                    });
                }
                Vec::new()
            }
            None if all_unit => sites,
            None => Vec::new(),
        }
    }

    /// Whether `ty` is the unit type itself, as opposed to a type that
    /// merely admits the unit value (`int?`) or one not yet solved.
    fn is_unit_ty(&mut self, ty: &Ty) -> bool {
        let ty = self.table.resolve_completely(ty);
        !ty.has_infer() && !ty.has_error() && self.cached_equivalent(&ty, &Ty::null())
    }

    /// The branches of an `if` / `if let`, after its condition, each under
    /// what the condition proves on its side.
    fn infer_if_branches(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        then_branch: ExprId,
        else_branch: Option<ExprId>,
        expected: &Expectation<'db>,
        facts: &CondFacts,
    ) -> Ty {
        let condition_diverges = self.diverges();
        let branch_expectation = expected.adjust_for_branches(&mut self.table);
        let base_flow = self.flow.clone();

        self.apply_facts(&facts.when_true);
        self.set_diverges(Diverges::Maybe);
        // With no `else`, this is the type of the whole `if`.
        let then_ty = match else_branch {
            Some(_) => self.infer_branch(body, then_branch, &branch_expectation),
            None => self.infer_lone_if(body, expr, then_branch, expected),
        };
        let then_diverges = self.diverges();
        let then_flow = self.end_branch(base_flow.clone());

        // The else path (written or implicit fall-through) carries the
        // condition's false facts; the divergence-aware merge makes
        // guard-with-early-return narrowing the ordinary rule (B-688), no
        // special case.
        self.apply_facts(&facts.when_false);
        let Some(else_branch) = else_branch else {
            let else_flow = std::mem::replace(&mut self.flow, base_flow);
            self.set_diverges(condition_diverges);
            self.flow = self.merge_flows(else_flow, then_flow);
            return then_ty;
        };
        self.set_diverges(Diverges::Maybe);
        let else_ty = self.infer_branch(body, else_branch, &branch_expectation);
        let else_diverges = self.diverges();
        let else_flow = self.end_branch(base_flow.clone());
        self.set_diverges(condition_diverges.or(then_diverges.and(else_diverges)));
        // Both branches diverged: everything after is unreachable; keep entry.
        self.flow = self
            .merge_reaching(then_flow.into_iter().chain(else_flow).collect())
            .unwrap_or(base_flow);
        let parts = vec![
            (then_ty.clone(), self.take_units(then_branch)),
            (else_ty.clone(), self.take_units(else_branch)),
        ];
        let units = self.join_units(parts, expected);
        if !units.is_empty() {
            self.unjudged_units.insert(expr, units);
        }
        // The merge point: a canonical union, never a forced equality
        // (joins happen at generation sites).
        self.join(&[then_ty, else_ty])
    }

    /// The type of an `if` / `if let` with no `else`, given its branch.
    /// Where the `if` is observed it is an implicit unit, so its branch must
    /// be unit too. A branch that produces a value anyway is the author
    /// reading the `if` as one: that is the mistake reported, and the `if`
    /// takes the error sentinel rather than report again wherever its `null`
    /// then fails to fit.
    fn infer_lone_if(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        branch: ExprId,
        expected: &Expectation<'db>,
    ) -> Ty {
        let verdict = match expected {
            Expectation::None | Expectation::HasType(..) => {
                self.unit_verdict(expected.only_has_type())
            }
            // Nothing reads it (a statement), or its context is already
            // diagnosed: the slot is typed by what it can hold, the
            // branch's value or `null` when the branch did not run.
            Expectation::Discarded | Expectation::Erroneous => {
                let branch_ty = self.infer_expr(body, branch, expected);
                return self.join(&[branch_ty, Ty::null()]);
            }
        };
        if let UnitVerdict::Refused(_) = verdict {
            // The context refused the `if`; its branch owes nothing.
            self.infer_expr(body, branch, &Expectation::Erroneous);
            return self.implicit_unit(expr, UnitSiteForm::IfWithoutElse, verdict);
        }
        let unit = Ty::null();
        let ty = self.infer_expr(body, branch, &Expectation::has_type(unit.clone()));
        // Discarding the branch's value is a remedy only where the `if`
        // itself is meant to be unit, not where its value is used.
        let context = match verdict {
            UnitVerdict::Admitted => UnitContext::IfWithoutElse,
            UnitVerdict::Unjudged | UnitVerdict::Pending(_) | UnitVerdict::Refused(_) => {
                UnitContext::UsedIfWithoutElse
            }
        };
        self.unit_positions
            .insert(branch, (value_tail(body, branch), context));
        if !self.check_fits(branch, &ty, &unit, None) {
            return Ty::error();
        }
        self.implicit_unit(expr, UnitSiteForm::IfWithoutElse, verdict)
    }

    /// Opens a speculative probe: relate freely, then discard the whole
    /// attempt with [`InferenceContext::rollback_probe`]. See
    /// [`ProbeCheckpoint`].
    fn probe(&mut self) -> ProbeCheckpoint {
        ProbeCheckpoint {
            table: self.table.snapshot(),
            journals: self.journals.mark(),
            type_mismatches: self.result.type_mismatches.len(),
        }
    }

    /// Discards everything a probe did, in the order the state depends on:
    /// the accumulators first (they name variables), then the table, whose
    /// rollback frees those variables' keys for reuse.
    fn rollback_probe(&mut self, probe: ProbeCheckpoint) {
        self.journals.truncate_to(probe.journals);
        debug_assert_eq!(
            self.result.type_mismatches.len(),
            probe.type_mismatches,
            "a probe must not record a type mismatch: the attempt is discarded, \
             and the map is keyed rather than journalled, so the entry would outlive it"
        );
        self.table.rollback_to(probe.table);
    }

    /// The function whose body this run infers, when the owner is one (a
    /// defaults arena types in its function's environment too) - the
    /// resolver for owner-scoped receivers (`default` inside an
    /// `implements` block, like `self`).
    fn owner_function(&self) -> Option<baml_compiler2_hir::loc::FunctionLoc<'db>> {
        match self.owner {
            BodyOwnerId::Function(function) | BodyOwnerId::ParameterDefaults(function) => {
                Some(function)
            }
            BodyOwnerId::Let(_) | BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_) => None,
        }
    }

    /// The global's name when this run checks a source global variable's
    /// initializer: the owner whose top-level `return` is refused.
    fn global_initializer(&self) -> Option<baml_type::Name> {
        let BodyOwnerId::Let(binding) = self.owner else {
            return None;
        };
        let data = baml_compiler2_hir::item_data::let_data(self.db, binding);
        (data.origin == baml_compiler2_ast::LetOrigin::Source).then(|| data.name.clone())
    }

    /// Whether reports of `what`'s kind stay quiet at the current point.
    fn suppressed(&self, what: Suppress) -> bool {
        self.suppressions.depth(what) > 0
    }

    /// Runs `f` with reports of `what`'s kind held quiet; nesting counts.
    fn with_suppressed<R>(&mut self, what: Suppress, f: impl FnOnce(&mut Self) -> R) -> R {
        *self.suppressions.depth_mut(what) += 1;
        let out = f(self);
        *self.suppressions.depth_mut(what) -= 1;
        out
    }

    /// Queues a diagnostic; it is finalized at finish.
    fn report(&mut self, diag: PendingDiag<'db>) {
        self.journals.pending_diags.push(diag);
    }

    fn infer_expr(&mut self, body: &ExprBody, expr: ExprId, expected: &Expectation<'db>) -> Ty {
        let ty = match &body.exprs[expr] {
            Expr::Literal(lit) => Ty::intern(InferTy::Literal(lit.clone(), Freshness::Fresh)),
            Expr::SiteToken(token) => match token {
                baml_compiler2_ast::SiteToken::File
                | baml_compiler2_ast::SiteToken::Function
                | baml_compiler2_ast::SiteToken::PackageName => Ty::intern(InferTy::String),
                baml_compiler2_ast::SiteToken::Line | baml_compiler2_ast::SiteToken::Column => {
                    Ty::intern(InferTy::Int)
                }
            },
            Expr::Null => Ty::null(),
            // A byte-string literal (`b"..."`) IS a `uint8array` value -
            // its own expr kind, not a `Literal` (no literal TYPE per
            // byte-string; TIR agrees).
            Expr::ByteStringLiteral(_) => Ty::intern(InferTy::Uint8Array),
            Expr::Path(segments) => self.resolve_value_path(body, expr, segments, expected),
            Expr::Index { base, index } => {
                self.infer_index(body, expr, *base, *index, false, false)
            }
            Expr::Await { future } => self.infer_await(body, expr, *future),
            Expr::OptionalIndex { base, index } => {
                self.infer_index(body, expr, *base, *index, true, false)
            }
            Expr::Block { stmts, tail_expr } => {
                let type_scope = self.scoped_type_bindings.len();
                let entry_diverges = self.diverges();
                self.block_defer_writes.push(FxHashSet::default());
                let mut deferred_diverges = false;
                for stmt in stmts {
                    if let Stmt::Defer { body: deferred } = body.stmts[*stmt] {
                        let writes = self.assigned_bindings(body, deferred);
                        self.block_defer_writes
                            .last_mut()
                            .unwrap_or_else(|| unreachable!("pushed above"))
                            .extend(writes);
                    }
                    self.infer_stmt(body, *stmt);
                    if let Stmt::Defer { body: deferred } = body.stmts[*stmt] {
                        deferred_diverges |= self
                            .result
                            .type_of_expr
                            .get(&deferred)
                            .is_some_and(|ty| matches!(ty.kind(), InferTy::Never));
                    }
                }
                let ty = match tail_expr {
                    Some(tail) => {
                        let ty = self.infer_expr(body, *tail, expected);
                        let units = self.take_units(*tail);
                        if !units.is_empty() {
                            self.unjudged_units.insert(expr, units);
                        }
                        ty
                    }
                    // A tail-less block that always diverged - in its
                    // statements, or in a `defer` it registered, which runs
                    // before the block yields - is never; otherwise it is
                    // an implicit unit.
                    None if deferred_diverges
                        || (self.diverges() == Diverges::Always
                            && entry_diverges == Diverges::Maybe) =>
                    {
                        Ty::never()
                    }
                    None => {
                        let last_value = stmts.last().and_then(|&last| match body.stmts[last] {
                            Stmt::Expr(value) => Some((last, value)),
                            _ => None,
                        });
                        let verdict = self.unit_verdict(expected.only_has_type());
                        self.implicit_unit(
                            expr,
                            UnitSiteForm::BlockWithoutTail { last_value },
                            verdict,
                        )
                    }
                };
                // Defers run after the tail value is evaluated. Their writes
                // may change outer locals before the enclosing code resumes.
                let deferred_writes = self
                    .block_defer_writes
                    .pop()
                    .unwrap_or_else(|| unreachable!("pushed above"));
                for binding in deferred_writes {
                    self.flow.remove(&binding);
                }
                let ty = if deferred_diverges {
                    self.set_diverges(Diverges::Always);
                    self.unjudged_units.remove(&expr);
                    Ty::never()
                } else {
                    ty
                };
                self.finish_scoped_type_bindings(body, type_scope, expr, *tail_expr, ty, expected)
            }
            Expr::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let (_, facts) = self.check_condition(body, *condition);
                self.infer_if_branches(body, expr, *then_branch, *else_branch, expected, &facts)
            }
            // `if let PAT = scrut`: the pattern types its bindings (the S10
            // walk), and the branches follow the If arm under what the match
            // proves.
            Expr::IfLet {
                pattern,
                scrutinee,
                then_branch,
                else_branch,
            } => {
                let facts = self.infer_pattern_test(body, *scrutinee, *pattern, false);
                self.infer_if_branches(body, expr, *then_branch, *else_branch, expected, &facts)
            }
            Expr::QualifiedPath { member, .. } => {
                // A fully-qualified item reference used as a VALUE. Its own
                // generic suffix is fresh: only a call site can spell a
                // turbofish, exactly as for the two path spellings.
                let member = member.clone();
                self.qualified_path_value(expr, &member, OwnArgs::Fresh, Some(expr))
            }
            Expr::Upcast { base, .. } => {
                // Rust's qualified trait path (`<X as Parent<i32>>`,
                // r-a's trait-object coercion): the value viewed through
                // a WRITTEN interface. The base proves the view - ground
                // pairs through the implements oracle, var-carrying
                // targets as an Implements obligation anchored HERE -
                // and the result IS the target, so members flow through
                // the existential road with exactly the requested
                // args/pins (what disambiguates same-name members across
                // instantiations). Interface views only (TIR's rule);
                // the non-interface diagnostic is S17's.
                let base_ty = self.infer_expr(body, *base, &Expectation::None);
                let target =
                    if let Some(target_ref) = self.type_refs.upcast_targets.get(&expr).copied() {
                        let (lowered, diagnostics) = self.lower_body_type_ref_at(
                            target_ref,
                            crate::lower::TypePosition::Existential,
                            crate::lower::HolePolicy::Allowed,
                        );
                        self.queue_body_lowering_diagnostics(diagnostics);
                        self.check_body_type_ref_wf(target_ref, &lowered);
                        self.reject_expr_position_holes(&lowered, expr)
                    } else {
                        Ty::error()
                    };
                // The interface-view gate is a STRUCTURE demand: an
                // alias naming an interface answers as the interface.
                let target = self.expand_alias_ty(&target);
                if target.has_error() {
                    Ty::error()
                } else if !matches!(target.kind(), InferTy::Interface(..)) {
                    self.report(PendingDiag::QualifierNotInterface {
                        expr,
                        target: target.clone(),
                    });
                    Ty::error()
                } else {
                    // BEP-104: an interface with an unconditional universal
                    // `default implements<T> I for T` is implemented by every
                    // runtime value, so explicit `.upcast<I>()` succeeds
                    // unconditionally without adding a subtype upper bound onto
                    // inference variables (e.g. `identity(x).upcast<Check>()`
                    // where `x: unknown`).
                    let has_default = matches!(
                        target.kind(),
                        InferTy::Interface(name, args, pins)
                            if crate::impls::has_unconditional_default(
                                self.db,
                                &baml_type::interned::InferInterface::new(
                                    name.clone(),
                                    args.clone(),
                                    pins.clone(),
                                ),
                            )
                    );
                    let fits = if has_default {
                        true
                    } else {
                        let saved_anchor = self.obligation_anchor.replace(expr);
                        let fits = self.sub(&base_ty, &target);
                        self.obligation_anchor = saved_anchor;
                        fits
                    };
                    if !fits {
                        // BEP-044's dedicated form: the value's type does
                        // not implement the requested interface - clearer
                        // than the generic mismatch.
                        self.report(PendingDiag::DoesNotImplement {
                            expr,
                            value: base_ty,
                            interface: target.clone(),
                            required_for: Vec::new(),
                        });
                    }
                    target
                }
            }
            Expr::GenericApply { base, .. } => {
                // Value-position turbofish (rustc's `let f =
                // identity::<i32>`; r-a's `substs_from_path`): the SAME
                // resolution ladder a call's callee takes, reading the
                // written type args keyed at THIS expression (the
                // `instantiation_args` channel), minus the call. A
                // resolved METHOD binds its receiver like any
                // instance-accessed method value.
                let (fn_ty, bound) = self.infer_callee(body, expr, *base);
                if bound { bind_receiver(fn_ty) } else { fn_ty }
            }
            Expr::Template { tag, segments } => match tag {
                baml_compiler2_ast::TemplateTag::Default { elaborated } => {
                    // Untagged backtick (BEP-049 §11): the value IS the
                    // desugared `string.from`-wrapped `+` concat, which
                    // types every `${expr}` in place on its original span.
                    let segments = segments.clone();
                    let result = self.infer_expr(body, *elaborated, &Expectation::None);
                    // §11 strict stringify: a NULLABLE interpolated value
                    // errors at check time (the structured segments exist
                    // exactly for these per-`${...}` diagnostics on the
                    // original spans).
                    self.check_template_interps_strict(&segments);
                    result
                }
                baml_compiler2_ast::TemplateTag::Custom { tag, body: flatten } => {
                    // Tagged template (BEP-049 §10): the result is the TAG
                    // fn's return type (`prompt` yields the `(Context) ->
                    // PromptAst` render closure). The desugared flatten
                    // block types under the template's synthetic Lambda
                    // scope with the tag's body-lambda params name-visible;
                    // its effects and divergence stay the deferred
                    // closure's, not the enclosing function's - the
                    // `infer_lambda` discipline.
                    let tag_ty = self.infer_expr(body, *tag, &Expectation::None);
                    let resolved = self.table.resolve_completely(&tag_ty);
                    let tag_name = match &body.exprs[*tag] {
                        Expr::Path(segments) => segments.last().cloned(),
                        _ => None,
                    }
                    .unwrap_or_else(|| baml_type::Name::new("<tag>"));
                    // BEP-049 SS10 tag validation (TIR's rules): the tag must
                    // be a `//baml:tagged_string`-marked function whose first
                    // parameter is `body: (...) -> baml.TaggedString`. The
                    // body-lambda params scope into the interpolations only
                    // when the tag validated; an unresolved tag already
                    // reported UnresolvedName and stays quiet here.
                    let (result, template_params) = match resolved.kind() {
                        InferTy::Function { params, ret, .. } => {
                            let func = match self.result.member_resolutions.get(tag) {
                                Some(MemberResolution::Free {
                                    func: DeclRef::Source(func),
                                }) => Some(*func),
                                _ => None,
                            };
                            let is_tagged = func.is_some_and(|func| {
                                baml_compiler2_hir::item_data::function_data(self.db, func)
                                    .is_tagged_template_tag
                            });
                            let body_param_ok = params.first().is_some_and(|param| {
                                param.name.as_ref().is_some_and(|n| n.as_str() == "body")
                                    && matches!(
                                        param.ty.kind(),
                                        InferTy::Function { ret: body_ret, .. }
                                            if matches!(
                                                body_ret.kind(),
                                                InferTy::Class(qtn, _)
                                                    if qtn.is_lang_root_type(self.lang(), baml_base::LangPackage::Baml, "TaggedString")
                                            )
                                    )
                            });
                            if !is_tagged {
                                self.report(PendingDiag::TaggedTagInvalid {
                                    at: *tag,
                                    name: tag_name,
                                    func,
                                    kind: TaggedTagIssue::NotMarked,
                                });
                                (Ty::error(), FxHashMap::default())
                            } else if !body_param_ok {
                                self.report(PendingDiag::TaggedTagInvalid {
                                    at: *tag,
                                    name: tag_name,
                                    func,
                                    kind: TaggedTagIssue::BadBodyParam,
                                });
                                (Ty::error(), FxHashMap::default())
                            } else {
                                let mut template_params = FxHashMap::default();
                                if let Some(first) = params.first()
                                    && let InferTy::Function {
                                        params: body_params,
                                        ..
                                    } = first.ty.kind()
                                {
                                    for param in body_params {
                                        if let Some(name) = &param.name {
                                            template_params.insert(name.clone(), param.ty.clone());
                                        }
                                    }
                                }
                                (ret.clone(), template_params)
                            }
                        }
                        // Unresolved: `UnresolvedName` already reported for a
                        // bare-path tag - no double report.
                        _ if resolved.has_error() => (Ty::error(), FxHashMap::default()),
                        _ => {
                            self.report(PendingDiag::TaggedTagInvalid {
                                at: *tag,
                                name: tag_name,
                                func: None,
                                kind: TaggedTagIssue::NotAFunction,
                            });
                            (Ty::error(), FxHashMap::default())
                        }
                    };
                    // NO scope switch: the builder marks the template's
                    // Lambda scope `is_template_body` - a capture boundary
                    // for MIR, but its expressions register in the
                    // ENCLOSING metadata namespace (TIR's
                    // `inference_owner_scope` climbs past it the same way).
                    // Entering it here would key every lookup into a
                    // namespace nothing was registered under.
                    self.enter_frame(FrameKind::Template {
                        params: template_params,
                    });
                    self.throws_channels.push(ThrowsChannel::default());
                    self.infer_expr(body, *flatten, &Expectation::None);
                    // The tag's `body` param declares the flatten block's
                    // effect contract (`throws never` for `prompt`); the
                    // contract diagnostic is S17's, so the channel drops.
                    self.throws_channels.pop();
                    self.leave_frame();
                    result
                }
            },
            Expr::Array { elements } => {
                // With an expected element type, elements are CHECKED against
                // it; otherwise they synthesize and JOIN (fresh literals
                // widening at the join, per ruling 1's generation-site rule).
                //
                // A spread (`...xs`) follows the same rule through its
                // operand's ELEMENT type: `xs: S[]` contributes `S` exactly
                // as a plain element of type `S` would. The literal is a
                // fresh list that the operand's elements are copied into,
                // so it never aliases the operand, and invariance (spec:
                // Variance) is not in play between `S[]` and the literal's
                // own type: `[...dogs]` checked against `Animal[]` needs
                // `Dog <: Animal`, not `Dog[] <: Animal[]`.
                let expected_element = self.expected_list_element(expected);
                match expected_element {
                    Some(element_ty) => {
                        for element in elements {
                            match *element {
                                ArrayExprElement::Item(item) => {
                                    self.check_expr(body, item, &element_ty);
                                }
                                ArrayExprElement::Spread(operand) => {
                                    if let Some(source) = self.infer_list_spread(body, operand) {
                                        self.check_spread_part(
                                            operand,
                                            &source,
                                            &element_ty,
                                            SpreadContainer::List,
                                        );
                                    }
                                }
                            }
                        }
                        Ty::list(element_ty)
                    }
                    None if elements.is_empty() => {
                        // `[]`: a list over a fresh element variable - the
                        // honest replacement for TIR's evolving-list sentinel.
                        self.untyped_empty_container_ty(expr, Ty::list)
                    }
                    None => {
                        let joined: Vec<Ty> = elements
                            .iter()
                            .map(|element| {
                                let ty = match *element {
                                    ArrayExprElement::Item(item) => {
                                        self.infer_expr(body, item, &Expectation::None)
                                    }
                                    // A rejected operand was reported; the
                                    // error type keeps the join quiet.
                                    ArrayExprElement::Spread(operand) => self
                                        .infer_list_spread(body, operand)
                                        .unwrap_or_else(Ty::error),
                                };
                                self.widen_fresh(&ty)
                            })
                            .collect();
                        let parts = elements
                            .iter()
                            .zip(&joined)
                            .map(|(element, ty)| {
                                // A spread operand's own value is no element:
                                // only a plain element can be a silent `null`.
                                let units = match *element {
                                    ArrayExprElement::Item(item) => self.take_units(item),
                                    ArrayExprElement::Spread(_) => Vec::new(),
                                };
                                (ty.clone(), units)
                            })
                            .collect();
                        self.join_units(parts, &Expectation::None);
                        // TS's best-common-type adoption (rustc likewise
                        // unifies vec elements; E0282 needs NO evidence):
                        // an element still carrying inference vars takes
                        // the join of its GROUND siblings as an upper
                        // bound, so `[[1], []]` is `int[][]` - the empty
                        // list's element solves from the siblings instead
                        // of erasing under the rustc-strict rule, which
                        // remains for genuinely unconstrained literals
                        // (`[[], []]` has no evidence and stays strict).
                        let (ground, open): (Vec<Ty>, Vec<Ty>) = joined
                            .iter()
                            .cloned()
                            .partition(|ty| !self.table.resolve_completely(ty).has_infer());
                        if !ground.is_empty() && !open.is_empty() {
                            let evidence = self.join(&ground);
                            for ty in &open {
                                self.sub(ty, &evidence);
                            }
                        }
                        Ty::list(self.union_of(&joined))
                    }
                }
            }
            Expr::Tuple { elements } => {
                match self.expected_tuple_elements(expected, elements.len()) {
                    Some(slots) => {
                        for (element, slot) in elements.iter().zip(&slots) {
                            self.check_expr(body, *element, slot);
                        }
                        Ty::tuple(slots)
                    }
                    None => {
                        let element_tys: Vec<Ty> = elements
                            .iter()
                            .map(|element| {
                                let ty = self.infer_expr(body, *element, &Expectation::None);
                                self.widen_fresh(&ty)
                            })
                            .collect();
                        Ty::tuple(element_tys)
                    }
                }
            }
            Expr::Map { members } => {
                // With an expected map type, entries are CHECKED against
                // its key/value (the Array arm's rule; r-a's
                // expectation-driven literal typing) - `{"input": s}` in
                // a `map<string, unknown>` position IS that map, not a
                // synthesized `map<string, string>` tripping invariance.
                //
                // A spread (`...m`) follows the same rule through its
                // operand's key and value types: `m: map<K, V>` contributes
                // `K` and `V` exactly as an entry `k: v` of those types
                // would. The literal is a fresh map the entries are copied
                // into (the Array arm's reasoning).
                let expected_entry = self.expected_map_entry(expected);
                if let Some((key_ty, value_ty)) = expected_entry {
                    for member in members {
                        match member {
                            MapExprMember::Entry(entry) => {
                                self.check_expr(body, entry.key, &key_ty);
                                self.check_expr(body, entry.value, &value_ty);
                            }
                            MapExprMember::Spread(operand) => {
                                if let Some((key, value)) = self.infer_map_spread(body, *operand) {
                                    // One mismatch is recorded per operand:
                                    // the key's, else the value's.
                                    if self.check_spread_part(
                                        *operand,
                                        &key,
                                        &key_ty,
                                        SpreadContainer::Map,
                                    ) {
                                        self.check_spread_part(
                                            *operand,
                                            &value,
                                            &value_ty,
                                            SpreadContainer::Map,
                                        );
                                    }
                                }
                            }
                        }
                    }
                    Ty::intern(InferTy::Map {
                        key: key_ty,
                        value: value_ty,
                    })
                } else if members.is_empty() {
                    let key = self.table.new_var_ty_of(unify::VarPolicy::MapKeySlot);
                    self.untyped_empty_container_ty(expr, |value| {
                        Ty::intern(InferTy::Map { key, value })
                    })
                } else {
                    let (keys, values): (Vec<Ty>, Vec<Ty>) = members
                        .iter()
                        .map(|member| {
                            let (key_ty, value_ty) = match member {
                                MapExprMember::Entry(entry) => (
                                    self.infer_expr(body, entry.key, &Expectation::None),
                                    self.infer_expr(body, entry.value, &Expectation::None),
                                ),
                                // A rejected operand was reported; the error
                                // type keeps the joins quiet.
                                MapExprMember::Spread(operand) => self
                                    .infer_map_spread(body, *operand)
                                    .unwrap_or_else(|| (Ty::error(), Ty::error())),
                            };
                            (self.widen_fresh(&key_ty), self.widen_fresh(&value_ty))
                        })
                        .unzip();
                    // A spread operand's own value is neither a key nor a
                    // value: only an entry's can be a silent `null`.
                    let key_parts = members
                        .iter()
                        .zip(&keys)
                        .map(|(member, ty)| {
                            let units = match member {
                                MapExprMember::Entry(entry) => self.take_units(entry.key),
                                MapExprMember::Spread(_) => Vec::new(),
                            };
                            (ty.clone(), units)
                        })
                        .collect();
                    self.join_units(key_parts, &Expectation::None);
                    let value_parts = members
                        .iter()
                        .zip(&values)
                        .map(|(member, ty)| {
                            let units = match member {
                                MapExprMember::Entry(entry) => self.take_units(entry.value),
                                MapExprMember::Spread(_) => Vec::new(),
                            };
                            (ty.clone(), units)
                        })
                        .collect();
                    self.join_units(value_parts, &Expectation::None);
                    Ty::intern(InferTy::Map {
                        key: self.union_of(&keys),
                        value: self.union_of(&values),
                    })
                }
            }
            Expr::Return { value } => {
                self.infer_return(
                    body,
                    *value,
                    crate::diagnostics::DiagnosticLocation::Expr(expr),
                );
                self.set_diverges(Diverges::Always);
                Ty::never()
            }
            Expr::Throw { value } => {
                self.infer_throw(body, *value);
                self.set_diverges(Diverges::Always);
                Ty::never()
            }
            Expr::Binary { op, lhs, rhs } => {
                self.infer_binary(body, expr, expected, *op, *lhs, *rhs)
            }
            Expr::Unary { op, expr: operand } => self.infer_unary(body, *op, *operand),
            Expr::Call { callee, args, .. } => self.infer_call(body, expr, *callee, args),
            Expr::Object {
                type_name,
                fields,
                spreads,
                ..
            } => self.infer_object(body, expr, expected, type_name, fields, spreads),
            Expr::MemberAccess { base, member } => {
                let base_ty = self.infer_expr(body, *base, &Expectation::None);
                self.field_access(expr, &base_ty, member)
            }
            // TS short-circuit chains: the boundary owns the `| null`, and
            // is where the links skipped by a null base rejoin the flow.
            Expr::OptionalChain { expr: inner } => {
                self.chains.push(ChainFrame::default());
                let ty = self.infer_expr(body, *inner, &Expectation::None);
                let ChainFrame { nullable, skip } = self
                    .chains
                    .pop()
                    .unwrap_or_else(|| unreachable!("pushed above"));
                let skip = skip.unwrap_or_else(|| {
                    unreachable!("an `OptionalChain` wraps at least one `?.` link")
                });
                let reassigned = self.assigned_bindings(body, *inner);
                self.rejoin_skipped(skip, &reassigned);
                if nullable {
                    self.union_of(&[ty, Ty::null()])
                } else {
                    ty
                }
            }
            Expr::OptionalMemberAccess { base, member } => {
                let base_ty = self.infer_expr(body, *base, &Expectation::None);
                self.check_needless_chain(body, expr, *base, &base_ty);
                let nonnull = self.peel_chain_null(expr, &base_ty);
                self.field_access(expr, &nonnull, member)
            }
            Expr::OptionalCall { callee, args } => {
                let callee_ty = self.with_suppressed(Suppress::OptionalCallee, |this| {
                    this.infer_expr(body, *callee, &Expectation::None)
                });
                self.report_mounted_reserved_call(expr, *callee);
                self.check_needless_chain(body, expr, *callee, &callee_ty);
                let nonnull = self.peel_chain_null(expr, &callee_ty);
                let args = args.clone();
                self.check_call_args(body, expr, *callee, &nonnull, false, &args)
            }
            Expr::Lambda(def) => self.infer_lambda(body, expr, def, expected),
            Expr::Match {
                scrutinee, arms, ..
            } => {
                let arms = arms.clone();
                self.infer_match(body, expr, *scrutinee, &arms, expected)
            }
            Expr::Is { scrutinee, pattern } => {
                self.infer_is(body, *scrutinee, *pattern, TestPosition::Value)
                    .0
            }
            Expr::Catch { base, clause } => {
                let clause = clause.clone();
                self.infer_catch(body, expr, *base, &clause, expected)
            }
            // The parse-recovery hole: no children in practice; the
            // generic visit stays as recovery if that ever changes.
            Expr::Missing => {
                let mut children = Vec::new();
                body.expr_children(expr, &mut children);
                for node in children {
                    match node {
                        BodyNode::Expr(child) => {
                            self.infer_expr(body, child, &Expectation::None);
                        }
                        BodyNode::Stmt(child) => self.infer_stmt(body, child),
                    }
                }
                Ty::error()
            }
        };
        // Any expression whose resolved type is the uninhabited `never` type
        // (e.g. a call to a `-> never` function like `baml.sys.panic`) cannot
        // return normally, so control flow after it diverges — matching
        // `return` and `throw` for flow-sensitive narrowing (`NB-134`).
        // `Ty::error()` is `InferTy::Error`, not `InferTy::Never`, so parse/type
        // errors never falsely diverge.
        let resolved = self.table.resolve_completely(&ty);
        let is_never = matches!(resolved.kind(), InferTy::Never)
            || (matches!(
                resolved.kind(),
                InferTy::TypeAlias(_) | InferTy::GenericTypeAlias(..)
            ) && {
                let expanded = self.expand_alias_ty(&resolved);
                matches!(expanded.kind(), InferTy::Never)
                    || (!expanded.has_error()
                        && matches!(expanded.kind(), InferTy::Union(..))
                        && ClosedTy::try_from(&expanded).is_ok_and(|closed| {
                            matches!(
                                self.canonical_cache
                                    .normalize(&closed, &self.facts)
                                    .as_ty()
                                    .kind(),
                                InferTy::Never
                            )
                        }))
            });
        if is_never {
            self.set_diverges(Diverges::Always);
        }
        self.report_unspecialized_generic_method_value(body, expr, expected, &ty);
        self.result.type_of_expr.insert(expr, ty.clone());
        ty
    }

    fn infer_stmt(&mut self, body: &ExprBody, stmt: StmtId) {
        match &body.stmts[stmt] {
            Stmt::Expr(expr) => {
                self.infer_expr(body, *expr, &Expectation::Discarded);
            }
            Stmt::TypeBinding {
                name,
                operand,
                bounds,
                else_branch,
            } => {
                if !bounds.is_empty() && else_branch.is_none() {
                    self.report(PendingDiag::BoundedLetTypeRequiresElse {
                        stmt,
                        name: name.clone(),
                    });
                }
                self.bind_scoped_type(body, stmt, name.clone(), *operand, *else_branch);
            }
            Stmt::Let {
                pattern,
                initializer,
                else_branch,
                ..
            } => {
                self.infer_let(body, *pattern, *initializer, *else_branch);
            }
            Stmt::Return(value) => {
                self.infer_return(
                    body,
                    *value,
                    crate::diagnostics::DiagnosticLocation::Stmt(stmt),
                );
                self.set_diverges(Diverges::Always);
            }
            Stmt::Throw { value } => {
                self.infer_throw(body, *value);
                self.set_diverges(Diverges::Always);
            }
            // Loop-local terminators: the path past them is dead, and the
            // flow where they are taken is an edge of the innermost loop -
            // into its exit (`break`) or its update slot (`continue`). With
            // no loop open in the frame there is no edge, only an error:
            // MIR has no target to jump to.
            Stmt::Break | Stmt::Continue => {
                let edge = if matches!(body.stmts[stmt], Stmt::Break) {
                    flow::LoopEdge::Break
                } else {
                    flow::LoopEdge::Continue
                };
                // A rejected jump still ends the flow as written, but records
                // no edge, and the reachability pass does not report the
                // code after it: the rejection is the only report it gets.
                let rejected = match self.loop_control_escape() {
                    Some(frames::LoopControlEscape::Defer) => Some(PendingDiag::DeferEscape {
                        at: crate::diagnostics::DiagnosticLocation::Stmt(stmt),
                        keyword: edge.keyword(),
                    }),
                    Some(frames::LoopControlEscape::OutsideLoop(barrier)) => {
                        Some(PendingDiag::LoopControlOutsideLoop {
                            stmt,
                            keyword: edge.keyword(),
                            barrier,
                        })
                    }
                    // A loop is left from its body: a jump in a header slot
                    // (rustc's E0590 rule) is refused.
                    None => self
                        .loop_header()
                        .map(|slot| PendingDiag::LoopControlInLoopHeader {
                            stmt,
                            keyword: edge.keyword(),
                            slot,
                        }),
                };
                match rejected {
                    Some(diag) => {
                        self.report(diag);
                        self.loop_verdicts.rejected_jumps.insert(stmt);
                        self.mark_rejected_jump();
                    }
                    None => self.record_loop_edge(edge),
                }
                self.set_diverges(Diverges::Always);
            }
            Stmt::Defer { body: defer_body } => {
                // BEP-042: the defer body runs at scope exit; escaping
                // control flow is rejected (loop-aware - a loop opened
                // inside the defer may break/continue freely).
                // Registration-time facts need not hold when the defer runs,
                // and its writes and divergence do not happen at registration.
                let saved_flow = std::mem::take(&mut self.flow);
                self.enter_frame(FrameKind::Defer);
                self.infer_expr(body, *defer_body, &Expectation::Discarded);
                self.leave_frame();
                self.flow = saved_flow;
            }
            Stmt::Assign { target, value } => {
                self.infer_assign(body, *target, *value, None);
            }
            Stmt::AssignOp { target, op, value } => {
                self.infer_assign(body, *target, *value, Some(*op));
            }
            Stmt::While {
                condition,
                body: loop_body,
                after,
                ..
            } => {
                let roots = [BodyNode::Expr(*condition), BodyNode::Expr(*loop_body)]
                    .into_iter()
                    .chain(after.map(BodyNode::Stmt));
                self.infer_while(body, stmt, roots, *loop_body, *after, |this| {
                    this.set_loop_header(Some(LoopHeaderSlot::WhileCondition));
                    let (_, facts) = this.check_condition(body, *condition);
                    this.set_loop_header(None);
                    // A statically true condition has no false edge.
                    let misses = !this.condition_is_statically_true(body, *condition);
                    (facts, misses)
                });
            }
            Stmt::WhileLet {
                pattern,
                scrutinee,
                body: loop_body,
            } => {
                let roots = [BodyNode::Expr(*scrutinee), BodyNode::Expr(*loop_body)];
                self.infer_while(body, stmt, roots, *loop_body, None, |this| {
                    this.set_loop_header(Some(LoopHeaderSlot::WhileLetScrutinee));
                    let facts = this.infer_pattern_test(body, *scrutinee, *pattern, false);
                    this.set_loop_header(None);
                    (facts, true)
                });
            }
            Stmt::For {
                binding,
                collection,
                body: loop_body,
            } => {
                // The collection is evaluated once, at loop entry, so it is
                // typed in the entry flow.
                let collection_ty = self.infer_expr(body, *collection, &Expectation::None);
                let resolved = self.table.resolve_completely(&collection_ty);
                let collection_ty = self.matrix_scrut(&resolved);
                // List elements directly; a collection that never produces
                // a value yields no element (the bottom type is iterable, as
                // it is everything); everything else through the Iterator
                // protocol (the `iter.Iterable` Item projection).
                let element = match collection_ty.kind() {
                    InferTy::List(element) => element.clone(),
                    InferTy::Never => Ty::never(),
                    _ => self.iteration_item(&collection_ty, *collection),
                };
                let outcome = self.lower_pattern(body, *binding, &element);
                if !outcome.covers_type
                    && !outcome.matched_ty.has_error()
                    && !element.has_error()
                    && !element.has_infer()
                {
                    self.report(PendingDiag::RefutableLet {
                        pat: *binding,
                        context: crate::diagnostics::IrrefutableContextKind::ForLet,
                    });
                }
                // The exits: zero iterations (the entry flow, where the
                // collection completes), the end of the last iteration, every
                // `continue` (the header it returns to may end the loop) and
                // every `break`. The body is typed with the facts about the
                // bindings it assigns dropped, which covers every iteration
                // after the first, and where the collection completes: a
                // collection that never does leaves the body dead.
                let entry_edge = (self.diverges() == Diverges::Maybe).then(|| self.flow.clone());
                for havoced in self.assigned_bindings(body, *loop_body) {
                    self.flow.remove(&havoced);
                }
                self.enter_loop();
                self.infer_expr(body, *loop_body, &Expectation::Discarded);
                let body_end = (self.diverges() == Diverges::Maybe).then(|| self.flow.clone());
                let frame = self.leave_loop();
                let exits = entry_edge
                    .into_iter()
                    .chain(body_end)
                    .chain(frame.continues)
                    .chain(frame.breaks)
                    .collect();
                // Only a diverging collection leaves no exit; the code
                // after the loop is as unreachable as after it.
                self.continue_from(exits);
            }
            Stmt::Missing => {
                let mut children = Vec::new();
                body.stmt_children(stmt, &mut children);
                for node in children {
                    match node {
                        BodyNode::Expr(child) => {
                            self.infer_expr(body, child, &Expectation::None);
                        }
                        BodyNode::Stmt(child) => self.infer_stmt(body, child),
                    }
                }
            }
        }
    }

    /// A `while` or `while let` loop. The loop discipline (no fixpoint):
    /// drop the facts about every binding the loop assigns anywhere (`roots`:
    /// its header, body and update slot), since each evaluation after the
    /// first follows the earlier writes; then type each once. `header` types
    /// the test in that flow and returns its facts, and whether it can miss.
    /// The body runs under the true facts, the update slot where the body
    /// completes and where every `continue` lands. The loop's exits are the
    /// header's miss edge (its false facts) and the body's `break`s (a header
    /// holds no jump: E0188); the post-loop flow is their merge, and the code
    /// after the loop is reachable exactly when some exit is. The miss edge
    /// leaves the havoced flow, so a zero-iteration loop keeps no body
    /// narrowing (B-735).
    fn infer_while(
        &mut self,
        body: &ExprBody,
        stmt: StmtId,
        roots: impl IntoIterator<Item = BodyNode>,
        loop_body: ExprId,
        after: Option<StmtId>,
        header: impl FnOnce(&mut Self) -> (CondFacts, bool),
    ) {
        for binding in self.assigned_bindings_in(body, roots) {
            self.flow.remove(&binding);
        }
        self.enter_loop();
        let (facts, misses) = header(self);
        // The miss edge exists only where the header completes: a header
        // that always returns leaves none, and its body is dead code that
        // records no edge.
        let header_completes = self.diverges() == Diverges::Maybe;
        let header_flow = self.flow.clone();
        self.apply_facts(&facts.when_true);
        self.infer_expr(body, loop_body, &Expectation::Discarded);
        if let Some(after) = after {
            let mut reaching = self.take_continues();
            if self.diverges() == Diverges::Maybe {
                reaching.push(self.flow.clone());
            }
            // Nothing reaching the update slot leaves it dead code.
            self.continue_from(reaching);
            self.set_loop_header(Some(LoopHeaderSlot::ForUpdate));
            self.infer_stmt(body, after);
            self.set_loop_header(None);
        }
        let frame = self.leave_loop();
        let mut exits = frame.breaks;
        if header_completes && misses {
            let mut miss_edge = header_flow.clone();
            miss_edge.extend(facts.when_false);
            exits.push(miss_edge);
        }
        // An exit is reached exactly when the loop is entered (the header is
        // typed under the entry divergence, and a dead body records no edge),
        // so some exit means the entry point was live.
        if !self.continue_from(exits) {
            // No exit edge at all: the loop never completes, and everything
            // after it is unreachable - unless the exit the author wrote was
            // rejected, which is report enough.
            self.flow = header_flow;
            if frame.has_rejected_jump {
                self.set_diverges(Diverges::Maybe);
            } else {
                self.loop_verdicts.diverging_loops.insert(stmt);
            }
        }
    }

    /// Whether a loop condition is `true` on every iteration.
    ///
    /// The oracle is the condition's INFERRED TYPE, not its syntax, so its
    /// reach is wider than the literal `while (true)`. Anything that lands on
    /// the literal type `true` answers yes:
    ///
    /// - the literal itself, which is also matched syntactically so the
    ///   answer never depends on inference succeeding;
    /// - a constant fold — comparisons over literal operands close under
    ///   `const_fold_binary`, so `while (1 == 1)` qualifies;
    /// - a flow-narrowed binding — after `if (c is true)`, `while (c)` sees
    ///   the narrowed `true`;
    /// - a call whose return type is declared `-> true`.
    ///
    /// All of those are genuinely true on every iteration, which is what
    /// divergence needs. Narrowed bindings stay sound because a loop havocs
    /// every binding it assigns before the condition is checked, so a
    /// binding the loop can falsify is no longer narrowed here. A condition
    /// that merely happens to be true at runtime is not, and must not be,
    /// recognized. `for (;;)` is out of scope: its empty condition lowers to
    /// `Expr::Missing`, not to a literal.
    fn condition_is_statically_true(&mut self, body: &ExprBody, condition: ExprId) -> bool {
        // Truthiness (B-1563) widens "statically true" beyond the literal
        // `true`: any always-truthy condition (`while ("x")`, an instance,
        // a closure, `flag || true`) has no exit edge. The walk is
        // reachability's, on the types resolved so far.
        reachability::static_condition(
            body,
            &mut |expr| {
                self.result
                    .type_of_expr
                    .get(&expr)
                    .map(|ty| self.table.resolve_completely(ty))
            },
            condition,
        ) == Some(true)
    }

    /// `let type T extends … = operand else { … };`: mint the block-scoped
    /// rigid parameter, give it its declared bounds, and record where its
    /// runtime type comes from. The operand, the bounds and the `else` block
    /// are judged BEFORE the new name enters scope, so none of them can refer
    /// to `T`.
    fn bind_scoped_type(
        &mut self,
        body: &ExprBody,
        stmt: StmtId,
        name: baml_type::Name,
        operand: ExprId,
        else_branch: Option<ExprId>,
    ) {
        self.validate_runtime_type_operand(body, operand);
        let bounds = self.scoped_type_bounds(stmt);
        // The statement checks each bound at run time. A miss runs the
        // `else` block, which must diverge like a `let … else`; a bounded
        // statement without one is reported where it is visited.
        self.finish_let_else(body, else_branch, &FxHashMap::default());
        // The parameter's identity is its statement's index in the body:
        // exact (two statements never share an index) and source-derived,
        // so it is stable across runs. A scoped parameter never leaves its
        // body, so no cross-body component is needed.
        let index = stmt.into_raw().into_u32();
        debug_assert_eq!(
            index & SCOPED_PARAM_BIT,
            0,
            "a body's statement arena stays below the scoped-parameter bit"
        );
        let binding = ScopedTypeBinding {
            name: name.clone(),
            parameter: baml_type::ParamTy::new(SCOPED_PARAM_BIT | index, name),
            operand,
            bounds,
        };
        // The bounds join the param env exactly as a declared generic
        // parameter's do: obligations, member lookup, and the written-type
        // well-formedness judgment all read `T`'s conjunction from there.
        if !binding.bounds.is_empty() {
            self.facts
                .add_bounds(binding.parameter.clone(), binding.bounds.clone());
            self.lower
                .add_bounds(binding.parameter.clone(), binding.bounds.clone());
        }
        self.result.type_bindings.insert(stmt, binding.clone());
        self.table.bind_scoped_param(&binding.parameter);
        self.scoped_type_bindings.push(binding);
    }

    /// The written `extends` bounds of a `let type` statement as interface
    /// constraints. Each is judged like a generic parameter's bound: an
    /// unresolved name or a `_` reports at the bound, and a type that is not
    /// an interface (or is `reflect.AnyFunction`) reports and is left out.
    fn scoped_type_bounds(&mut self, stmt: StmtId) -> Vec<baml_type::Interface> {
        let Some(type_refs) = self.type_refs.stmt_type_binding_bounds.get(&stmt).cloned() else {
            return Vec::new();
        };
        let mut bounds = Vec::with_capacity(type_refs.len());
        for type_ref in type_refs.iter().copied() {
            let (lowered, diagnostics) = self.lower_body_type_ref_at(
                type_ref,
                crate::lower::TypePosition::ConstraintHead,
                crate::lower::HolePolicy::Forbidden(crate::lower::NoInferReason::TypeBinding),
            );
            self.queue_body_lowering_diagnostics(diagnostics);
            let diagnosed = lowered.contains_error();
            let lowered = crate::lower::reject_holes(&lowered);
            match lowered.as_interface() {
                // As for a generic parameter, the reflection-only function
                // interface is not a bound.
                Some(bound)
                    if bound.name.is_lang_root_type(
                        self.lang(),
                        baml_base::LangPackage::Reflect,
                        "AnyFunction",
                    ) =>
                {
                    self.report(PendingDiag::AnnotWf {
                        type_ref,
                        error: crate::diagnostics::TirTypeError::BuiltinInterfaceNotABound {
                            interface: bound.name,
                        },
                    });
                }
                Some(bound) => bounds.push(bound),
                None if diagnosed => {}
                None => self.report(PendingDiag::AnnotWf {
                    type_ref,
                    error: crate::diagnostics::TirTypeError::GenericBoundNotInterface {
                        bound: lowered,
                    },
                }),
            }
        }
        bounds
    }

    /// Close the `let type T = …` bindings this block introduced. Nothing typed
    /// by a closed binding may be observable afterwards: the binding
    /// re-executes on every pass through its block and may bind `T` to a
    /// different type each time, so a `T`-typed value that outlived the
    /// block could enter a container whose element type it no longer
    /// satisfies. Hence:
    /// - the block's VALUE leaves only through an expected type that
    ///   mentions no closed binding and admits it (`-> unknown`,
    ///   `let v: unknown = { … }`), or not at all when the value is
    ///   discarded; otherwise E0172 at the tail and the `Error` fill;
    /// - flow narrowings typed by a closed binding end here (the binding
    ///   reverts to its declared type);
    /// - the effect channel is judged where it is consumed
    ///   ([`Self::drop_escaping_effects`]): a declared clause already judged
    ///   each contribution at its throw and publishes nothing.
    ///
    /// Interior expression and pattern tables keep the rigid identity: MIR
    /// binds the frame slot from them.
    fn finish_scoped_type_bindings(
        &mut self,
        body: &ExprBody,
        checkpoint: usize,
        block: ExprId,
        tail: Option<ExprId>,
        block_ty: Ty,
        expected: &Expectation<'db>,
    ) -> Ty {
        if self.scoped_type_bindings.len() == checkpoint {
            return block_ty;
        }
        let outer_universe = u32::try_from(checkpoint)
            .unwrap_or_else(|_| unreachable!("a body's open scoped bindings fit in u32"));
        let at = tail.unwrap_or(block);
        let closing: Vec<baml_type::ParamTy> = self.scoped_type_bindings[checkpoint..]
            .iter()
            .map(|binding| binding.parameter.clone())
            .collect();
        self.generalize_closing_scope(outer_universe, &closing, at);
        // After the leak check, not before: the check itself relates types and
        // may refuse one on a road with no anchor, and this block's tail is the
        // last place such a refusal can be reported against the binding it
        // names.
        for (param, value) in std::mem::take(&mut self.journals.anchorless_escapes) {
            if closing.contains(&param) {
                self.report_scoped_type_escape(at, &param, &value, ScopedTypeEscapeKind::Inferred);
            } else {
                self.journals.anchorless_escapes.push((param, value));
            }
        }
        self.scoped_type_bindings.truncate(checkpoint);
        self.table.close_scopes_to(outer_universe);
        let narrowed: Vec<(BindingId, Ty)> = self
            .flow
            .iter()
            .filter(|(_, ty)| ty.has_typevar() || ty.has_infer())
            .map(|(binding, ty)| (*binding, ty.clone()))
            .collect();
        for (binding, ty) in narrowed {
            if self.escaping_scoped_param(&ty).is_some() {
                self.flow.remove(&binding);
            }
        }
        let Some(escaped) = self.escaping_scoped_param(&block_ty) else {
            return block_ty;
        };
        match expected {
            // Nobody reads the value, so its slot takes the top type: no
            // reader can observe the binding through it.
            //
            // The top type rather than `null`, which would be a claim: the
            // block DID produce a value of some type, and MIR still lowers the
            // expression that made it. `unknown` says "something, and nobody
            // is looking", which is what a discarded position means; `null`
            // would say the expression yields the unit value and put every
            // later reader of this slot's type at odds with the code. Nothing is
            // erased by it either - the interior tables keep the rigid type,
            // and this fills only the discarded slot.
            Expectation::Discarded => Ty::intern(InferTy::Unknown),
            Expectation::HasType(context, source) => {
                let context = self.table.resolve_completely(context);
                // Where the unit type is expected the value is not leaving
                // at all: it is one the author did not discard, and reports
                // as that.
                if let Some(tail) = tail
                    && self.is_unit_ty(&context)
                {
                    self.unit_positions
                        .insert(tail, (value_tail(body, tail), UnitContext::Block));
                    self.check_fits(tail, &block_ty, &context, *source);
                    return Ty::error();
                }
                let context = self
                    .escaping_scoped_param(&context)
                    .is_none()
                    .then_some(context);
                self.publish_scoped_value(at, &escaped, &block_ty, context)
            }
            Expectation::None => self.publish_scoped_value(at, &escaped, &block_ty, None),
            // The context is already diagnosed; a second report here would
            // only cascade.
            Expectation::Erroneous => Ty::error(),
        }
    }

    /// A value typed by a binding that is closing leaves only through a
    /// context that admits it and is ground — an open one would SOLVE to the
    /// escaping type — and that the caller has vetted as free of the closing
    /// binding; the value then takes the context's type. Otherwise E0172 at
    /// `at` and the `Error` fill. Shared by a block's tail and a `return`.
    fn publish_scoped_value(
        &mut self,
        at: ExprId,
        escaped: &baml_type::ParamTy,
        value: &Ty,
        context: Option<Ty>,
    ) -> Ty {
        if let Some(context) = context
            && !context.has_infer()
        {
            let saved_anchor = self.obligation_anchor.replace(at);
            let fits = self.sub(value, &context);
            self.obligation_anchor = saved_anchor;
            if fits {
                return context;
            }
        }
        self.report_scoped_type_escape(at, escaped, value, ScopedTypeEscapeKind::Value)
    }

    /// The first binding `ty` mentions (through solved variables) that the
    /// return frame with `floor` opened — at or past `floor` in the binding
    /// stack — and so closes before the frame publishes its value.
    fn frame_scoped_param(&mut self, ty: &Ty, floor: usize) -> Option<baml_type::ParamTy> {
        debug_assert!(floor <= self.scoped_type_bindings.len());
        let ty = self.table.resolve_completely(ty);
        let mut escaped = None;
        scoped_params_in(&ty, &mut |param| {
            if escaped.is_none()
                && self.scoped_type_bindings[floor..]
                    .iter()
                    .any(|binding| &binding.parameter == param)
            {
                escaped = Some(param.clone());
            }
        });
        escaped
    }

    /// rustc's leak check at a scope exit. A variable minted inside the
    /// block outlives it (as the block's value, in an outer binding's
    /// bounds, in a deferred obligation), so once the block's parameters
    /// die it may not be solved to one of them. A variable whose bounds
    /// already mention a closing parameter IS a value of that parameter and
    /// is solved now, while the parameter is still open, so the block's
    /// value check sees it; every other open variable the block minted
    /// moves out to the enclosing universe. Then every open class is
    /// judged once more: a bound naming a parameter the class may not take
    /// (deposited while the class was still inner, or carried into an
    /// outer class by a deposit, a union, or an assignment, and decided
    /// only now) is an escape, reported at the bound's own deposit and
    /// filled with `Error`. This is the same universe rule the deposit
    /// applies eagerly, applied at the last moment the bound's anchor is
    /// still the right place to report.
    fn generalize_closing_scope(
        &mut self,
        outer_universe: u32,
        closing: &[baml_type::ParamTy],
        at: ExprId,
    ) {
        loop {
            let mut progressed = false;
            for var in self.table.unsolved_vars_deeper_than(outer_universe) {
                let bounds = self.table.var_bounds(var);
                let decides_a_closing_param = bounds
                    .lowers
                    .iter()
                    .chain(bounds.uppers.iter())
                    .any(|bound| self.closing_param_in(&bound.ty, closing).is_some());
                if decides_a_closing_param && self.try_solve_bounded_var(var, &bounds) {
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
        }
        for var in self.table.unsolved_vars_deeper_than(outer_universe) {
            self.table.demote_to(var, outer_universe);
        }
        for (var, bounds) in self.table.unsolved_bounded_vars() {
            let escaped = bounds
                .lowers
                .iter()
                .chain(bounds.uppers.iter())
                .find_map(|bound| {
                    self.table
                        .escaping_scoped_param(var, &bound.ty)
                        .map(|param| (param, bound.clone()))
                });
            let Some((param, bound)) = escaped else {
                continue;
            };
            let value = self.table.resolve_completely(&bound.ty);
            self.report_scoped_type_escape(
                bound.anchor.unwrap_or(at),
                &param,
                &value,
                ScopedTypeEscapeKind::Inferred,
            );
            self.refuse_with_error_fill(var);
        }
    }

    /// The first parameter of `closing` that `ty` mentions through solved
    /// variables.
    fn closing_param_in(
        &mut self,
        ty: &Ty,
        closing: &[baml_type::ParamTy],
    ) -> Option<baml_type::ParamTy> {
        let ty = self.table.resolve_completely(ty);
        let mut found = None;
        scoped_params_in(&ty, &mut |param| {
            if found.is_none() && closing.contains(param) {
                found = Some(param.clone());
            }
        });
        found
    }

    /// The first block-scoped parameter `ty` mentions (through solved
    /// variables) whose binding is no longer in scope.
    fn escaping_scoped_param(&mut self, ty: &Ty) -> Option<baml_type::ParamTy> {
        let ty = self.table.resolve_completely(ty);
        let mut escaped = None;
        scoped_params_in(&ty, &mut |param| {
            if escaped.is_none()
                && !self
                    .scoped_type_bindings
                    .iter()
                    .any(|binding| &binding.parameter == param)
            {
                escaped = Some(param.clone());
            }
        });
        escaped
    }

    /// Fills a class an escape refusal just reported on with `Error`: a
    /// solved class owes no "cannot infer" of its own, so the refusal's
    /// report stands alone.
    fn refuse_with_error_fill(&mut self, var: baml_type::interned::InferVar) {
        self.table.solve(var, Ty::error());
    }

    fn report_scoped_type_escape(
        &mut self,
        at: ExprId,
        param: &baml_type::ParamTy,
        value: &Ty,
        kind: ScopedTypeEscapeKind,
    ) -> Ty {
        self.report(PendingDiag::ScopedTypeEscapesBlock {
            at,
            name: param.name().clone(),
            value: value.clone(),
            kind,
        });
        Ty::error()
    }

    /// The effect channel's escape rule: whoever consumes a channel
    /// PUBLISHES its contributions - an inferred owner or lambda clause as
    /// its surface, a `catch` as its arms' bindings - so a contribution
    /// typed by a scoped binding whose block has closed is reported at its
    /// throw (E0172) and dropped.
    ///
    /// `declared` is the clause's own NAMED half, which only a PARTIAL
    /// clause (`throws X | _`) brings here: a closed clause judged every
    /// contribution at the throw and publishes nothing, and an omitted one
    /// names nothing. A name the author wrote that already admits the
    /// contribution says everything a caller needs, so the surface carries
    /// the name and the contribution needs no entry of its own - it is not
    /// an escape. That is the same verdict, by the same relation, that a
    /// closed clause reaches at the throw; an open clause can only reach it
    /// here, where its named half is known. Deciding by the relation rather
    /// than by the contribution's nearest relaxation is equivalent and
    /// needs no relaxation: the relaxation is the LEAST supertype free of
    /// the binding, so it fits a binding-free name exactly when the
    /// contribution itself does.
    fn drop_escaping_effects(
        &mut self,
        channel: Vec<(ExprId, Ty)>,
        declared: Option<&Ty>,
    ) -> Vec<(ExprId, Ty)> {
        let mut kept = Vec::with_capacity(channel.len());
        for (at, contribution) in channel {
            let Some(param) = self.escaping_scoped_param(&contribution) else {
                kept.push((at, contribution));
                continue;
            };
            if let Some(declared) = declared
                && self.declared_name_publishes(&contribution, declared)
            {
                continue;
            }
            self.report_scoped_type_escape(
                at,
                &param,
                &contribution,
                ScopedTypeEscapeKind::Thrown { relaxation: None },
            );
            // Only the members that NAME the binding are unpublishable. A
            // `throw` of `string | T` still tells the caller a `string` can
            // come out, and dropping the whole contribution would lose that
            // fact from an inferred clause and from a `catch`'s arm set, where
            // a missing fact changes arm reachability rather than just wording.
            let members = match self.table.resolve_completely(&contribution).kind() {
                InferTy::Union(members) => members.to_vec(),
                _ => continue,
            };
            let publishable: Vec<Ty> = members
                .into_iter()
                .filter(|member| self.escaping_scoped_param(member).is_none())
                .collect();
            if !publishable.is_empty() {
                let publishable = self.union_of(&publishable);
                kept.push((at, publishable));
            }
        }
        kept
    }

    /// Whether the names a clause WROTE already admit `contribution`, so a
    /// caller reading the surface learns nothing more from the contribution
    /// itself.
    ///
    /// A clause's open remainder is not a name: `_` is instantiated as an
    /// effect variable that the body's own contributions fill, so it is
    /// stripped before the question is asked - otherwise every clause would
    /// "admit" everything through its own hole. What is left must be ground,
    /// or the answer is not provable and the contribution is treated as
    /// escaping (the conservative direction: the author can always widen the
    /// name they wrote).
    fn declared_name_publishes(&mut self, contribution: &Ty, declared: &Ty) -> bool {
        let contribution = self.table.resolve_completely(contribution);
        if contribution.has_infer() {
            return false;
        }
        let declared = self.table.resolve_completely(declared);
        let named = match declared.kind() {
            InferTy::Union(members) => {
                let named: Vec<Ty> = members
                    .iter()
                    .filter(|member| !member.has_infer())
                    .cloned()
                    .collect();
                if named.is_empty() {
                    return false;
                }
                self.union_of(&named)
            }
            _ => declared,
        };
        !named.has_infer() && !named.has_error() && self.cached_subtype(&contribution, &named)
    }

    fn scoped_type_params(&self) -> Vec<baml_type::ParamTy> {
        self.scoped_type_bindings
            .iter()
            .map(|binding| binding.parameter.clone())
            .collect()
    }

    /// Whether a lexical name claims the head of a path — a body `type`
    /// binding or a generic parameter in scope — and so shadows every item
    /// and package of that spelling, as in Rust. The one answer every path
    /// form reads: type paths, value paths, constructors, patterns. Nothing
    /// shadows a package the compiler named by identity.
    fn scoped_type_param_heads(&self, head: PathHead, segments: &[baml_type::Name]) -> bool {
        match head {
            PathHead::Lang(_) => false,
            PathHead::Package(_) | PathHead::Plain => segments.first().is_some_and(|name| {
                self.scoped_type_param(name).is_some() || self.lower.lexical_generic(name).is_some()
            }),
        }
    }

    fn scoped_type_param(&self, name: &baml_type::Name) -> Option<&baml_type::ParamTy> {
        self.scoped_type_bindings
            .iter()
            .rev()
            .find(|binding| &binding.name == name)
            .map(|binding| &binding.parameter)
    }

    /// Lower a body-owned type reference through the lexical `let type T = …`
    /// overlay, so a scoped name resolves to its rigid parameter.
    fn lower_scoped_type_ref_at(
        &mut self,
        store: &baml_compiler2_hir::type_ref::TypeRefStore,
        type_ref: baml_compiler2_hir::type_ref::TypeRefId,
        position: crate::lower::TypePosition,
        holes: crate::lower::HolePolicy,
    ) -> (baml_type::LoweringTy, Vec<crate::lower::LoweringDiag>) {
        self.lower.lower_type_ref_with_overlay_and_diagnostics(
            store,
            type_ref,
            position,
            &self.scoped_type_params(),
            holes,
        )
    }

    fn queue_body_lowering_diagnostics(&mut self, diagnostics: Vec<crate::lower::LoweringDiag>) {
        self.journals
            .pending_diags
            .extend(
                diagnostics
                    .into_iter()
                    .map(|diagnostic| PendingDiag::BodyAnnot {
                        type_ref: self.type_refs.diagnostic_id(diagnostic.type_ref),
                        kind: diagnostic.kind,
                    }),
            );
    }

    /// Lower a body type reference at `position`; `holes` says whether the
    /// position has something to infer a `_` from (a `let` annotation does,
    /// a `let type T extends I = …` bound does not).
    fn lower_body_type_ref_at(
        &mut self,
        type_ref: BodyTypeRefId,
        position: crate::lower::TypePosition,
        holes: crate::lower::HolePolicy,
    ) -> (baml_type::LoweringTy, Vec<crate::lower::LoweringDiag>) {
        let type_refs = Arc::clone(&self.type_refs);
        self.lower_scoped_type_ref_at(
            &type_refs.store,
            type_refs.raw_id(type_ref),
            position,
            holes,
        )
    }

    /// Lower a body-position annotation (`let`, pattern, lambda slot) with
    /// pinned hole-carrying interface aliases preserved for deferred bound
    /// checking and existential completion.
    fn lower_body_annotation_type_ref(
        &mut self,
        type_ref: BodyTypeRefId,
    ) -> (baml_type::LoweringTy, Vec<crate::lower::LoweringDiag>) {
        let type_refs = Arc::clone(&self.type_refs);
        self.lower.lower_body_annotation_type_ref(
            &type_refs.store,
            type_refs.raw_id(type_ref),
            &self.scoped_type_params(),
        )
    }

    fn lower_scoped_type_path(
        &self,
        head: PathHead,
        segments: &[baml_type::Name],
    ) -> baml_type::LoweringTy {
        self.lower
            .lower_type_path_with_overlay(head, segments, &self.scoped_type_params())
    }

    /// The `let` rule: with an annotation, the initializer is CHECKED
    /// against it (`_` holes as fresh vars, filled by the resulting bounds);
    /// without one, the initializer synthesizes and fresh literals widen at
    /// the binding site.
    fn infer_let(
        &mut self,
        body: &ExprBody,
        pattern: PatId,
        initializer: Option<ExprId>,
        else_branch: Option<ExprId>,
    ) {
        if else_branch.is_some() {
            // let-else is REFUTABLE (Rust's let-else): every pattern -
            // the ascribed-bind form (`let o: Ok = r else ..`) included
            // - is a pattern TEST against the synthesized initializer,
            // narrowing to the matched type; the else arm covers the
            // residual, so the initializer is never CHECKED against the
            // written type.
            let outcome = self.infer_let_destructure(body, pattern, initializer, true);
            let binding = initializer.and_then(|init| self.narrowable_binding(body, init));
            let facts = self.pattern_facts(binding, &outcome);
            self.finish_let_else(body, else_branch, &facts.when_false);
            self.apply_facts(&facts.when_true);
            return;
        }
        match &body.patterns[pattern] {
            Pattern::Bind { subpat, .. } => {
                // The `let` rule decides check-vs-synthesize from the
                // leading ascription alone; the pattern itself then
                // lowers through the ONE recursive walk match arms use
                // (r-a's `infer_top_pat` shape) - so chains
                // (`let x: let y`) and structural subpatterns
                // (`let xs: [..]: int[]`) record every binding.
                let subpat = *subpat;
                let annotation = subpat.and_then(|sub| self.pattern_ascription_ty(body, sub));
                let settled = match annotation {
                    Some(annotation_ty) => {
                        if let Some(init) = initializer {
                            let source = subpat.map(TypeSource::Ascription);
                            self.check_expr_written(body, init, &annotation_ty, source);
                        }
                        annotation_ty
                    }
                    None => match initializer {
                        Some(init) => {
                            let init_ty = self.infer_expr(body, init, &Expectation::None);
                            self.widen_fresh(&init_ty)
                        }
                        None => Ty::error(),
                    },
                };
                self.lower_pattern(body, pattern, &settled);
            }
            // Typed wildcard `let _: T = expr` (lowered to a pure type
            // ascription pattern): check the initializer against the written
            // type just like `let x: T = expr`, without introducing a binding.
            Pattern::Type(_) | Pattern::Or(_) => {
                if let Some(annotation_ty) = self.pattern_ascription_ty(body, pattern) {
                    if let Some(init) = initializer {
                        let source = Some(TypeSource::Ascription(pattern));
                        self.check_expr_written(body, init, &annotation_ty, source);
                    }
                    self.lower_pattern(body, pattern, &annotation_ty);
                } else {
                    self.infer_let_destructure(body, pattern, initializer, false);
                }
            }
            // Destructures: the pattern walk records each binding's type
            // itself; the let-level entry keeps the initializer type for
            // the pattern node (refutability is S17's diagnostic).
            _ => {
                self.infer_let_destructure(body, pattern, initializer, false);
            }
        }
    }

    /// Assignment typing. The value checks against the DECLARED binding
    /// type - never the narrowed overlay (B-618: a narrowed local may be
    /// re-assigned anything its declaration admits) - then the overlay
    /// re-narrows to the assigned value when it provably fits (the
    /// narrow-on-assign rule), else clears to declared.
    fn infer_assign(
        &mut self,
        body: &ExprBody,
        target: ExprId,
        value: ExprId,
        op: Option<baml_compiler2_ast::AssignOp>,
    ) {
        let mut place = target;
        if let Expr::OptionalChain { expr } = body.exprs[place] {
            place = expr;
        }
        if let Expr::MemberAccess { member, .. } | Expr::OptionalMemberAccess { member, .. } =
            &body.exprs[place]
        {
            if member.as_str().parse::<u32>().is_ok() {
                self.infer_expr(body, target, &Expectation::None);
                self.infer_expr(body, value, &Expectation::None);
                self.report(PendingDiag::TupleElementAssign { expr: target });
                return;
            }
        }
        // An INDEX target (`xs[0] = v`, `xs[0] += v`): the element type
        // comes from the same `baml.ops.Index` dispatch as a read, the
        // value checks against it (expectation propagation - an empty
        // literal on the right adopts the element type), and a compound
        // op dispatches on (element, value) with the result checked
        // against the element. No binding narrows: the container's
        // declared element type is the contract.
        if let Expr::Index { base, index } = &body.exprs[target] {
            let (base, index) = (*base, *index);
            let element = self.infer_index(body, target, base, index, false, true);
            self.result.type_of_expr.insert(target, element.clone());
            match op {
                None => {
                    if !element.has_error() {
                        self.check_expr(body, value, &element);
                    } else {
                        self.infer_expr(body, value, &Expectation::None);
                    }
                }
                Some(op) => {
                    let rhs = self.infer_expr(body, value, &Expectation::None);
                    let result = self.compound_op_result(value, op, &element, &rhs);
                    if !element.has_error() && !self.sub(&result, &element) {
                        self.result.type_mismatches.insert(value, (element, result));
                    }
                }
            }
            return;
        }
        let binding = self.narrowable_binding(body, target);
        let declared = binding.map(|binding| self.binding_declared_ty(binding));
        // A MEMBER/PLACE target (`a.b[i].f = v`) types as an ordinary
        // place expression (r-a's `infer_assignee_expr` mirrors
        // expression inference for assignee position): the chain's types
        // and resolutions RECORD - MIR's field-slot road resolves the
        // store through them instead of falling to the dynamic
        // string-keyed store - and the place's type is the value's
        // expectation (TIR checks the assigned value against the field
        // type the same way).
        let place_ty = (binding.is_none() && op.is_none())
            .then(|| self.infer_expr(body, target, &Expectation::None));
        let assigned = match op {
            None => match (&declared, &place_ty) {
                (Some(declared), _) if !declared.has_error() => {
                    self.check_expr(body, value, declared)
                }
                (_, Some(place)) if !place.has_error() => self.check_expr(body, value, place),
                (Some(_), _) | (_, Some(_)) => {
                    self.infer_expr(body, value, &Expectation::Erroneous)
                }
                (None, None) => self.infer_expr(body, value, &Expectation::None),
            },
            Some(op) => {
                // Compound assignment: `target op value` through the same
                // operator machinery, the result checked against declared.

                let lhs = binding
                    .map(|binding| self.binding_flow_ty(binding))
                    .unwrap_or_else(|| self.infer_expr(body, target, &Expectation::None));
                // An optional-chain place (`user?.id += 1`) SKIPS on
                // null - the op only runs when the chain produces a
                // value, so it dispatches on the peeled type (the
                // corpus pins the skip semantics).
                let lhs = if matches!(body.exprs[target], Expr::OptionalChain { .. }) {
                    // Outside the chain's own frame, so the null is removed
                    // here; MIR reads the place at this type.
                    let resolved = self.structurally_resolve(&lhs);
                    let present = self.remove_null(&resolved);
                    self.result.present_types.insert(target, present.clone());
                    present
                } else {
                    // The place is recorded at its declared type, the one it
                    // is written at; MIR reads it at this one.
                    if binding.is_some() {
                        self.result.present_types.insert(target, lhs.clone());
                    }
                    lhs
                };
                let rhs = self.infer_expr(body, value, &Expectation::None);
                let result = self.compound_op_result(value, op, &lhs, &rhs);
                if let Some(declared) = &declared
                    && !declared.has_error()
                    && !self.sub(&result, declared)
                {
                    self.result
                        .type_mismatches
                        .insert(value, (declared.clone(), result.clone()));
                }
                result
            }
        };
        // A top-level binding is written once, by `$init`, and then shared by
        // every call: the binding itself never changes. Only a target that
        // IS the global (`x = v`, `root.ns.x += v`) is refused — `x.f = v` and
        // `x[i] = v` change what the global holds, not the binding.
        if binding.is_none()
            && let Expr::Path(segments) = &body.exprs[target]
            && let Some(path) = self.result.path_resolutions.get(&target)
            && let PathBase::Global {
                binding: global,
                segments: base_segments,
            } = path.base
            && base_segments == segments.len()
        {
            let name = match global {
                DeclRef::Source(binding) => {
                    baml_compiler2_hir::item_data::let_data(self.db, binding)
                        .name
                        .clone()
                }
                DeclRef::External(binding) => binding.head(self.db).name().clone(),
            };
            self.report(PendingDiag::AssignmentToGlobal { target, name });
        }
        if let Some(declared) = &declared {
            self.result.type_of_expr.insert(target, declared.clone());
        }
        self.check_assignment_target(body, target);
        if let Some(binding) = binding {
            // The overlay narrows to the assigned value's OWN type
            // (B-618's rule; TS narrows assignments to the literal the
            // same way): an assignment is a flow fact, not a binding
            // site, so ruling 1's widening does not apply - the fresh
            // literal survives into the overlay and still widens
            // wherever it later reaches a real binding or join.
            let narrowed = self.table.resolve_completely(&assigned);
            let fits = match &declared {
                Some(declared) if !declared.has_error() => {
                    self.provable_subtype(&narrowed, declared)
                }
                _ => false,
            };
            if fits {
                self.flow.insert(binding, narrowed);
            } else {
                self.flow.remove(&binding);
            }
        }
    }

    /// Reports a target that names something other than a place: a method, or a
    /// path to a declaration.
    fn check_assignment_target(&mut self, body: &ExprBody, target: ExprId) {
        let names_a_method = match self.result.member_resolutions.get(&target) {
            Some(MemberResolution::Method { .. }) => true,
            Some(
                MemberResolution::Field { .. }
                | MemberResolution::InterfaceVirtualField { .. }
                | MemberResolution::Variant { .. }
                | MemberResolution::Free { .. },
            )
            | None => false,
        };
        if names_a_method {
            let path = match &body.exprs[target] {
                Expr::Path(segments) => segments
                    .last()
                    .unwrap_or_else(|| unreachable!("a path has a segment"))
                    .clone(),
                Expr::MemberAccess { member, .. }
                | Expr::OptionalMemberAccess { member, .. }
                | Expr::QualifiedPath { member, .. } => member.clone(),
                other => unreachable!("only a member access resolves to a method, not {other:?}"),
            };
            self.report(PendingDiag::InvalidAssignmentTarget { expr: target, path });
            return;
        }
        let Expr::Path(segments) = &body.exprs[target] else {
            return;
        };
        match self
            .result
            .path_resolutions
            .get(&target)
            .map(|path| &path.base)
        {
            Some(PathBase::Global { .. } | PathBase::Variant { .. }) => return,
            Some(PathBase::Local) | None => {}
        }
        let resolves_to_local = self
            .metadata_key(target)
            .and_then(|key| self.index.path_resolution(key))
            .is_some_and(|resolution| {
                matches!(
                    resolution,
                    baml_compiler2_hir::semantic_index::PathResolution::Local(_)
                )
            });
        if resolves_to_local
            || self
                .result
                .type_of_expr
                .get(&target)
                .is_none_or(Ty::has_error)
        {
            return;
        }
        let path = dotted(segments);
        self.report(PendingDiag::InvalidAssignmentTarget { expr: target, path });
    }

    /// The TYPE a binding's `:`-ascribed sub-pattern denotes, when it is
    /// a pure type ascription: a `Pattern::Type`, or an OR of type
    /// ascriptions - `let v: int | string` parses its annotation as an
    /// or-pattern, and the binding's recorded type is the WRITTEN union
    /// (ruling 3: bindings record what the user wrote; narrowing is for
    /// uses). Structural sub-patterns return None (the destructure walk
    /// owns those).
    fn pattern_ascription_ty(&mut self, body: &ExprBody, sub: PatId) -> Option<Ty> {
        match &body.patterns[sub] {
            Pattern::Type(_) => {
                let type_ref = self.type_refs.pattern_types.get(&sub).copied()?;
                Some(self.lower_body_annotation(type_ref))
            }
            Pattern::Or(alternatives) => {
                let alternatives = alternatives.clone();
                let mut members = Vec::new();
                for alt in alternatives {
                    members.push(self.pattern_ascription_ty(body, alt)?);
                }
                Some(Ty::union(members))
            }
            _ => None,
        }
    }

    /// The `let ... else` tail: the else branch runs where the pattern
    /// failed (`when_false`) and must diverge; the check itself is an S17
    /// diagnostic. Its divergence does not leak past the let.
    fn finish_let_else(
        &mut self,
        body: &ExprBody,
        else_branch: Option<ExprId>,
        when_false: &FxHashMap<BindingId, Ty>,
    ) {
        if let Some(else_expr) = else_branch {
            let saved_flow = self.flow.clone();
            self.apply_facts(when_false);
            let saved = self.diverges();
            self.set_diverges(Diverges::Maybe);
            let got = self.infer_expr(body, else_expr, &Expectation::None);
            let branch_diverges = self.diverges();
            self.set_diverges(saved);
            self.flow = saved_flow;
            let resolved = self.table.resolve_completely(&got);
            if branch_diverges != Diverges::Always
                && !resolved.has_error()
                && !matches!(resolved.kind(), InferTy::Never)
            {
                self.report(PendingDiag::LetElseMustDiverge {
                    expr: else_expr,
                    got,
                });
            }
        }
    }

    /// `Sub(actual, expected)` - eager discharge per the settled design:
    /// invariant same-heads decay to `Eq`; function types relate contra/co;
    /// var-headed pairs deposit bounds; ground pairs ask the canonical
    /// oracle; the irreducible residue defers to finish. Returns `false` on
    /// a DEFINITE mismatch (callers record it); undecided is `true`.
    fn sub(&mut self, actual: &Ty, expected: &Ty) -> bool {
        let mut actual = self.table.shallow_resolve(actual);
        let mut expected = self.table.shallow_resolve(expected);
        // A function-type alias used as contextual type information must
        // expose its parameter/return slots so they can determine a generic
        // function value's instantiation (`let f: StringCallback = identity`).
        // Keep the normalization shape-directed: expanding every alias here
        // would erase nominal alias identity from unrelated diagnostics.
        if matches!(actual.kind(), InferTy::Function { .. })
            && matches!(
                expected.kind(),
                InferTy::TypeAlias(..) | InferTy::GenericTypeAlias(..)
            )
        {
            expected = self.expand_alias_ty(&expected);
        }
        if matches!(
            actual.kind(),
            InferTy::TypeAlias(..) | InferTy::GenericTypeAlias(..)
        ) && matches!(expected.kind(), InferTy::Function { .. })
        {
            actual = self.expand_alias_ty(&actual);
        }
        // Generic type aliases are always acyclic and transparent; when
        // inference variables are present and neither side is a bare var
        // (which should preserve the alias name as its bound), unfold
        // generic aliases so structural rules (union arms, classes, lists,
        // tuples, etc.) can infer through them.
        if !matches!(actual.kind(), InferTy::InferVar { .. })
            && !matches!(expected.kind(), InferTy::InferVar { .. })
            && (actual.has_infer() || expected.has_infer())
        {
            if matches!(actual.kind(), InferTy::GenericTypeAlias(..)) {
                actual = self.expand_alias_ty(&actual);
            }
            if matches!(expected.kind(), InferTy::GenericTypeAlias(..)) {
                expected = self.expand_alias_ty(&expected);
            }
        }
        // Normalize-then-relate (rustc's FnCtxt normalize-before-unify;
        // r-a's `normalize_projection_ty` during unification): a GROUND
        // projection the oracle can already determine reduces before the
        // pair is related, so `(Iterator<Item = int> as Iterable).Item[]`
        // meets `int[]`. VAR-CARRYING projections must not enter the
        // reduction (the oracle speaks the plain algebra, whose
        // conversion erases inference vars); they relate as lazy
        // predicates through the deferred residue (`eq_piece`).
        if actual.has_projection()
            && let Ok(closed) = ClosedTy::try_from(&actual)
        {
            actual = self
                .reduce_projections(&closed, PROJECTION_FINALIZE_FUEL)
                .into_ty();
        }
        if expected.has_projection()
            && let Ok(closed) = ClosedTy::try_from(&expected)
        {
            expected = self
                .reduce_projections(&closed, PROJECTION_FINALIZE_FUEL)
                .into_ty();
        }
        // Interned identity first: it is a pointer compare, and re-spelling a
        // union is a deep walk. Only a pair that is NOT already identical can
        // need the canonical spelling.
        if actual == expected {
            return true;
        }
        // The sentinel relates to everything, and the open classes on the
        // other side are tainted by it: the evidence that would have
        // determined them was the error (`VarValue::Unsolved::tainted`).
        if actual.has_error() {
            self.table.taint_vars_in(&expected);
            return true;
        }
        if expected.has_error() {
            self.table.taint_vars_in(&actual);
            return true;
        }
        // Relate through the canonical spelling of a union whose members
        // resolution has since ground out (see `canonical_if_ground`).
        if actual.has_union() {
            actual = self.deduped_unions(&actual);
        }
        if expected.has_union() {
            expected = self.deduped_unions(&expected);
        }
        if actual == expected {
            return true;
        }
        // An `unknown` demand commits empty-container value slots, but
        // not key slots or ordinary inference variables. Keys still need
        // a hashable type; unconstrained map keys default to string.
        // A bare inference variable still records its upper bound through
        // the Infer arm below (an `unknown` upper participates in bounds
        // resolution); only STRUCTURED actuals take the fast path.
        if matches!(expected.kind(), InferTy::Unknown)
            && !matches!(actual.kind(), InferTy::InferVar { .. })
        {
            self.commit_establishments_to_unknown(&actual);
            return true;
        }
        match (actual.kind(), expected.kind()) {
            // A variable flowing into a context: upper bound. A value
            // flowing into a variable: lower bound. (Var-var records on
            // both sides; resolution sees through whichever solves first.)
            (InferTy::InferVar { var, .. }, _) => {
                if self.reject_scoped_escape_into_var(*var, &expected) {
                    return false;
                }
                let anchor = self.obligation_anchor;
                self.table.add_upper_bound(*var, expected.clone(), anchor);
                if let InferTy::InferVar { var: other, .. } = expected.kind() {
                    if self.reject_scoped_escape_into_var(*other, &actual) {
                        return false;
                    }
                    self.table.add_lower_bound(*other, actual.clone(), anchor);
                }
                true
            }
            (_, InferTy::InferVar { var, .. }) => {
                if self.reject_scoped_escape_into_var(*var, &actual) {
                    return false;
                }
                let anchor = self.obligation_anchor;
                self.table.add_lower_bound(*var, actual.clone(), anchor);
                true
            }
            // A union flowing into a context decomposes universally:
            // `A | B <: C` iff `A <: C` and `B <: C` (set semantics -
            // sound and complete regardless of variables). Decomposing
            // lets a VAR-CARRYING member meet the expectation instead of
            // deferring the whole pair to the residue, where the member's
            // variable would never receive a bound and erase (B-616: a
            // catch arm's `?E[]` member gets `?E := int` from the return
            // check here). Ground unions skip this arm and keep the
            // single oracle verdict below.
            (InferTy::Union(members), _) if actual.has_infer() => {
                let members: Vec<Ty> = members.to_vec();
                let mut ok = true;
                for member in members {
                    ok &= self.sub(&member, &expected);
                }
                ok
            }
            // A var-carrying value flowing into a GROUND union can use a
            // single structurally compatible arm as context. This is the
            // optional-callback case: a function can only inhabit the
            // function arm of `Callback | null`, so that arm may determine
            // its generic slots. Multiple compatible arms remain ambiguous
            // and stay deferred (`Fn<int> | Fn<string>` must not guess).
            (_, InferTy::Union(members)) if actual.has_infer() && !expected.has_infer() => {
                let targets: Vec<Ty> = members
                    .iter()
                    .map(|member| self.expand_alias_ty(member))
                    .filter(|member| same_head_constructor(&actual, member))
                    .collect();
                if let [target] = targets.as_slice() {
                    let target = target.clone();
                    return self.sub(&actual, &target);
                }
                self.journals
                    .deferred_subs
                    .push((actual, expected, self.obligation_anchor));
                true
            }
            // A var-carrying union TARGET: TypeScript's
            // `inferToMultipleTypes`, the union-position inference rule
            // (`int | null <: ?R | null` must conclude `?R := int`;
            // BAML's `R?` is a bare union, so no constructor exists for
            // plain unification to match on). Constituents IDENTICAL on
            // both sides match and drop; then:
            // - exactly ONE naked variable left in the target takes the
            //   whole remaining source as a lower bound (the ordinary
            //   var arm);
            // - no naked variable, a single-member remainder, and a
            //   UNIQUE structurally-matching target constituent recurse
            //   (`int[] <: ?R[] | null` solves through the list pair);
            // - anything else - several naked variables, no unique home
            //   - defers. Forced answers only, the unique-candidate
            //   discipline; TS likewise refuses to partition a source
            //   across several naked variables.
            (_, InferTy::Union(members)) if expected.has_infer() => {
                let members: Vec<Ty> = members.to_vec();
                let actual_members: Vec<Ty> = match actual.kind() {
                    InferTy::Union(actual_members) => actual_members.to_vec(),
                    _ => vec![actual.clone()],
                };
                let (naked, targets): (Vec<Ty>, Vec<Ty>) = members
                    .into_iter()
                    .partition(|member| matches!(member.kind(), InferTy::InferVar { .. }));
                let closed_targets: Vec<Ty> = if naked.is_empty() {
                    targets
                        .iter()
                        .filter(|target| !target.has_infer())
                        .cloned()
                        .collect()
                } else {
                    Vec::new()
                };
                let has_alias = |ty: &Ty| {
                    matches!(
                        ty.kind(),
                        InferTy::TypeAlias(_) | InferTy::GenericTypeAlias(..)
                    )
                };
                let expanded_targets: Vec<Ty> = if !naked.is_empty()
                    && (targets.iter().any(has_alias) || actual_members.iter().any(has_alias))
                {
                    targets
                        .iter()
                        .map(|target| self.expand_alias_ty(target))
                        .collect()
                } else {
                    Vec::new()
                };
                let mut closed_union: Option<Ty> = None;
                let remainder: Vec<Ty> = actual_members
                    .into_iter()
                    .filter(|member| {
                        if targets.contains(member) {
                            return false;
                        }
                        if !expanded_targets.is_empty() {
                            let expanded_member = self.expand_alias_ty(member);
                            if expanded_targets.contains(&expanded_member) {
                                return false;
                            }
                        }
                        if !naked.is_empty() || member.has_infer() {
                            return true;
                        }
                        if closed_targets
                            .iter()
                            .any(|target| self.cached_subtype(member, target))
                        {
                            return false;
                        }
                        if closed_targets.len() > 1 {
                            let union = closed_union
                                .get_or_insert_with(|| union_of_tys(&self.facts, &closed_targets));
                            if self.cached_subtype(member, union) {
                                return false;
                            }
                        }
                        true
                    })
                    .collect();
                if remainder.is_empty() {
                    // Every source constituent found an identical target
                    // member: the pair holds with no inference.
                    return true;
                }
                if let [naked_var] = naked.as_slice() {
                    let naked_var = naked_var.clone();
                    // `join`, not `union_of`: the remainder flows on as a
                    // LOWER BOUND, and the canonical algebra would erase
                    // literal freshness - `fmu_pick(7, 0)` must leave
                    // `?R`'s lowers fresh so they widen and agree.
                    let source = self.join(&remainder);
                    return self.sub(&source, &naked_var);
                }
                if naked.is_empty()
                    && let [source] = remainder.as_slice()
                {
                    let expanded_source = if matches!(source.kind(), InferTy::GenericTypeAlias(..))
                    {
                        self.expand_alias_ty(source)
                    } else {
                        source.clone()
                    };
                    let matching: Vec<Ty> = targets
                        .iter()
                        .filter(|target| {
                            if !target.has_infer() {
                                return false;
                            }
                            let expanded_target =
                                if matches!(target.kind(), InferTy::GenericTypeAlias(..)) {
                                    self.expand_alias_ty(target)
                                } else {
                                    (*target).clone()
                                };
                            same_head_constructor(&expanded_source, &expanded_target)
                        })
                        .cloned()
                        .collect();
                    if let [target] = matching.as_slice() {
                        let source = source.clone();
                        let target = target.clone();
                        return self.sub(&source, &target);
                    }
                }
                self.journals
                    .deferred_subs
                    .push((actual, expected, self.obligation_anchor));
                true
            }
            // Invariant constructors: Sub decays to Eq of the pieces.
            (InferTy::Class(a_name, a_args), InferTy::Class(b_name, b_args))
                if a_name == b_name && a_args.len() == b_args.len() =>
            {
                let pairs: Vec<(Ty, Ty)> =
                    a_args.iter().cloned().zip(b_args.iter().cloned()).collect();
                let mut ok = true;
                for (a, b) in pairs {
                    ok &= self.eq_piece(&a, &b);
                }
                ok
            }
            (InferTy::List(a), InferTy::List(b)) => {
                let (a, b) = (a.clone(), b.clone());
                self.eq_piece(&a, &b)
            }
            (
                InferTy::Map {
                    key: ak, value: av, ..
                },
                InferTy::Map {
                    key: bk, value: bv, ..
                },
            ) => {
                let (ak, av, bk, bv) = (ak.clone(), av.clone(), bk.clone(), bv.clone());
                let key_ok = self.eq_piece(&ak, &bk);
                let value_ok = self.eq_piece(&av, &bv);
                key_ok && value_ok
            }
            (InferTy::Future(av, ae), InferTy::Future(bv, be)) => {
                let (av, ae, bv, be) = (av.clone(), ae.clone(), bv.clone(), be.clone());
                let value_ok = self.eq_piece(&av, &bv);
                let error_ok = self.eq_piece(&ae, &be);
                value_ok && error_ok
            }
            (InferTy::Tuple(a_elems), InferTy::Tuple(b_elems))
                if a_elems.len() == b_elems.len() =>
            {
                let pairs: Vec<(Ty, Ty)> = a_elems
                    .iter()
                    .cloned()
                    .zip(b_elems.iter().cloned())
                    .collect();
                let mut ok = true;
                for (a, b) in pairs {
                    ok &= self.eq_piece(&a, &b);
                }
                ok
            }
            // Function types: contravariant params, covariant ret/throws.
            // The parameter lists pair by the spec's rule (required
            // positionally, optional by name, the actual free to carry
            // extra optionals); a pair of lists that does not fit it is
            // the oracle's verdict below.
            (
                InferTy::Function {
                    params: a_params,
                    ret: a_ret,
                    throws: a_throws,
                    ..
                },
                InferTy::Function {
                    params: b_params,
                    ret: b_ret,
                    throws: b_throws,
                    ..
                },
            ) => {
                let Some(param_pairs) = function_param_pairs(a_params, b_params) else {
                    return self.sub_residue(&actual, &expected);
                };
                let rets = (a_ret.clone(), b_ret.clone());
                let throws = (a_throws.clone(), b_throws.clone());
                let mut ok = true;
                for (b, a) in param_pairs {
                    ok &= self.sub(&b, &a);
                }
                ok &= self.sub(&rets.0, &rets.1);
                ok &= self.sub(&throws.0, &throws.1);
                ok
            }
            // `reflect.AnyFunction` is compiler-derived for concrete function
            // values, rather than an ordinary impl obligation.  When a
            // generic consumer such as `reflect.call_any<R, E>` receives a
            // function value directly, carry its output channels into the
            // requested associated pins so `R`/`E` are inferred from the
            // function signature.  The generic-interface fallback below can
            // prove conformance, but it has no way to recover these pins and
            // leaves the call's type arguments as `Error`.
            (
                InferTy::Function {
                    ret: actual_ret,
                    throws: actual_throws,
                    ..
                },
                InferTy::Interface(name, _, expected_pins),
            ) if name.is_lang_root_type(
                self.lang(),
                baml_base::LangPackage::Reflect,
                "AnyFunction",
            ) =>
            {
                let mut ok = true;
                for (pin, expected_pin) in expected_pins {
                    let Some(actual_pin) = (match pin.as_str() {
                        "Returns" => Some(actual_ret),
                        "Throws" => Some(actual_throws),
                        _ => None,
                    }) else {
                        continue;
                    };
                    ok &= self.sub(actual_pin, expected_pin);
                }
                ok
            }
            _ => self.sub_residue(&actual, &expected),
        }
    }

    /// The pair no structural arm decided: ground on both sides, one
    /// oracle verdict; otherwise the deferred residue, an Implements goal
    /// for an interface expectation, or invariant identity for a
    /// same-interface pair.
    fn sub_residue(&mut self, actual: &Ty, expected: &Ty) -> bool {
        // Ground on both sides: one oracle verdict. Otherwise the
        // pair is the deferred residue.
        let actual = self.table.resolve_completely(actual);
        let expected = self.table.resolve_completely(expected);
        if !actual.has_infer() && !expected.has_infer() {
            self.cached_subtype(&actual, &expected)
        } else {
            // A SAME-INTERFACE pair with variables: identity is
            // INVARIANT (args positional, pins by name) - rustc
            // unifies `dyn Trait<X>` against `Trait<?R>`
            // directly. Requires-closure upcasts between
            // DIFFERENT interfaces keep the oracle/obligation
            // road; a requested pin the actual side lacks falls
            // through (the fill-at-reference default is the
            // oracle's business).
            if let (
                InferTy::Interface(a_name, a_args, a_pins),
                InferTy::Interface(b_name, b_args, b_pins),
            ) = (actual.kind(), expected.kind())
                && a_name == b_name
                && a_args.len() == b_args.len()
                && (a_name.is_lang_root_type(
                    self.lang(),
                    baml_base::LangPackage::Reflect,
                    "AnyFunction",
                ) || b_pins
                    .iter()
                    .all(|(pin, _)| a_pins.iter().any(|(a_pin, _)| a_pin == pin)))
            {
                let arg_pairs: Vec<(Ty, Ty)> =
                    a_args.iter().cloned().zip(b_args.iter().cloned()).collect();
                // An `AnyFunction` pin the actual side leaves unwritten
                // reads as its declared `unknown` default (BEP-062), so
                // a bare value binds the expectation's pin variables to
                // `unknown` instead of stranding them.
                let pin_pairs: Vec<(Ty, Ty)> = b_pins
                    .iter()
                    .map(
                        |(pin, b_ty)| match a_pins.iter().find(|(a_pin, _)| a_pin == pin) {
                            Some((_, a_ty)) => (a_ty.clone(), b_ty.clone()),
                            None => (Ty::intern(InferTy::Unknown), b_ty.clone()),
                        },
                    )
                    .collect();
                let mut ok = true;
                for (a, b) in arg_pairs.into_iter().chain(pin_pairs) {
                    ok &= self.eq_piece(&a, &b);
                }
                return ok;
            }
            // An interface EXPECTATION in a var-carrying pair is
            // an Implements GOAL, not an inert pair: rustc
            // registers the trait obligation and confirmation
            // unifies, which both proves the goal and BINDS the
            // expectation's variables (`int[] <: Iterable<Item =
            // ?R>` confirms through the `T[]` impl, pinning `?R
            // := int`). Fulfillment handles ground goals, var
            // goals via selection, and ambiguity by stalling.
            if let InferTy::Interface(name, args, pins) = expected.kind()
                && !matches!(actual.kind(), InferTy::InferVar { .. })
                && let Some(anchor) = self.obligation_anchor
            {
                let interface = baml_type::interned::InferInterface::new(
                    name.clone(),
                    args.clone(),
                    pins.clone(),
                );
                // A union is a subtype of an existential iff ALL
                // members are (spec: Variance rule 2.1) - and
                // only concrete types implement, so the goal
                // decomposes per member before registration.
                let goals: Vec<Ty> = match actual.kind() {
                    InferTy::Union(members) => members.to_vec(),
                    _ => vec![actual],
                };
                for goal in goals {
                    self.register_obligation(obligations::Obligation::implements(
                        goal,
                        interface.clone(),
                        anchor,
                        obligations::GoalPurpose::Coercion,
                    ));
                }
                return true;
            }
            self.journals
                .deferred_subs
                .push((actual, expected, self.obligation_anchor));
            true
        }
    }

    /// Solves every ESTABLISHMENT variable inside `ty` to the top type -
    /// the commitment a ground `unknown` demand makes on an empty
    /// container literal's slots. Ordinary inference vars are untouched.
    fn commit_establishments_to_unknown(&mut self, ty: &Ty) {
        if !ty.has_infer() {
            return;
        }
        let resolved = self.table.shallow_resolve(ty);
        if let InferTy::InferVar { var, .. } = resolved.kind() {
            if self
                .table
                .unsolved_policy(*var)
                .is_some_and(unify::VarPolicy::absorbs_unknown)
            {
                self.table.solve(*var, Ty::intern(InferTy::Unknown));
            }
            return;
        }
        let mut children = Vec::new();
        baml_type::interned::for_each_child(resolved.kind(), |child| children.push(child.clone()));
        for child in children {
            self.commit_establishments_to_unknown(&child);
        }
    }

    /// One invariant piece of a decayed Sub: SEMANTIC equality. A ground
    /// pair asks the canonical oracle (`equivalent` reduces projections,
    /// expands aliases, normalizes unions - `(C as I).Item` IS `int` when
    /// the impl binds it); a variable-carrying pair unifies through the
    /// table. Structural table unification on ground pairs was a real
    /// bug: it judged `(IntStore as Store).Item[] </: int[]` and recorded
    /// a mismatch whose two sides FINALIZE to the same type - the first
    /// catch of the error-channel contract.
    fn eq_piece(&mut self, a: &Ty, b: &Ty) -> bool {
        let mut a = self.table.resolve_completely(a);
        let mut b = self.table.resolve_completely(b);
        if !a.has_infer() && !b.has_infer() {
            return self.cached_equivalent(&a, &b);
        }
        let bare_var = |ty: &Ty| matches!(ty.kind(), InferTy::InferVar { .. });
        if !bare_var(&a) && !bare_var(&b) {
            a = self.expand_generic_aliases_deep(&a, 16);
            b = self.expand_generic_aliases_deep(&b, 16);
        }
        // A projection whose base still carries variables cannot relate
        // structurally - rustc keeps the pair as a lazy `Projection`
        // predicate and discharges it once inference progresses. The
        // deferred `Sub` residue is that ledger here: both directions
        // (this is Eq), re-examined at finish after resolution.
        if a.has_projection() || b.has_projection() {
            self.journals
                .deferred_subs
                .push((a.clone(), b.clone(), self.obligation_anchor));
            self.journals
                .deferred_subs
                .push((b, a, self.obligation_anchor));
            return true;
        }
        // A union against a NON-union has no unification arm, and it cannot
        // grow one: `A | B ≡ C` does not entail `A ≡ C` (`true | false` is
        // `bool`). While a member carries a variable the union is the
        // spelling `union_of` deferred, so the exact equality is not yet
        // decidable — `[f(), g()]` joins two open members that resolution
        // makes identical. What IS entailed is CONTAINMENT of every member,
        // so relate those: that lands the bounds a demand point later needs
        // (`?T` of `f<T>()` reaching the other side's slot), without guessing
        // the equality. The pair itself defers both directions, and the
        // finish drain judges it against the canonical spelling.
        // Union-against-union keeps unifying positionally, which is what
        // determines a `T?` target's slot. A union against a BARE variable
        // is no such pair: equality entails exactly that the variable is the
        // union, so it unifies - rustc equates an invariant argument the
        // moment it relates (`Box<int | string> <: Box<?O>` solves `?O`
        // there, not at the fixpoint).
        let union_members = |ty: &Ty| match ty.kind() {
            InferTy::Union(members) => Some(members.to_vec()),
            _ => None,
        };
        let bare_var = |ty: &Ty| matches!(ty.kind(), InferTy::InferVar { .. });
        let one_sided = match (union_members(&a), union_members(&b)) {
            (Some(members), None) if !bare_var(&b) => Some((members, b.clone())),
            (None, Some(members)) if !bare_var(&a) => Some((members, a.clone())),
            _ => None,
        };
        if let Some((members, other)) = one_sided {
            for member in members {
                // Report-only: the deferred pair below is the judge, so a
                // failure here follows the anchorless-drop rule.
                let _ = self.sub(&member, &other);
            }
            self.journals
                .deferred_subs
                .push((a.clone(), b.clone(), self.obligation_anchor));
            self.journals
                .deferred_subs
                .push((b, a, self.obligation_anchor));
            return true;
        }
        match self.table.unify(&a, &b) {
            Ok(()) => true,
            Err(unify::UnifyError {
                left,
                right,
                escaped: Some(param),
            }) => {
                // The variable side is `left` (the table's `bind` reports
                // the variable first); it takes the `Error` fill so the
                // failure does not cascade into an unresolved-type report.
                if let Some(at) = self.obligation_anchor {
                    self.report_scoped_type_escape(at, &param, &right, ScopedTypeEscapeKind::Value);
                }
                if let InferTy::InferVar { var, .. } = left.kind() {
                    self.refuse_with_error_fill(*var);
                }
                false
            }
            Err(unify::UnifyError { escaped: None, .. }) => false,
        }
    }

    /// rustc's universe check at a bound's deposit point: a variable minted
    /// outside a block may not be solved to a type mentioning a binding the
    /// block introduced (an outer `let xs = []` must not become `T[]`
    /// through a `push` inside the block). Reported at the current anchor
    /// (E0172); the variable takes the `Error` fill so the failure does not
    /// cascade into an unresolved-type report.
    fn reject_scoped_escape_into_var(
        &mut self,
        var: baml_type::interned::InferVar,
        ty: &Ty,
    ) -> bool {
        let Some(param) = self.table.escaping_scoped_param(var, ty) else {
            return false;
        };
        match self.obligation_anchor {
            Some(at) => {
                self.report_scoped_type_escape(at, &param, ty, ScopedTypeEscapeKind::Inferred);
            }
            // Reached from a road with no anchor (a pattern walk, a bound
            // replay): the block that binds the parameter reports it when
            // it closes rather than filling `Error` in silence.
            None => self.journals.anchorless_escapes.push((param, ty.clone())),
        }
        self.refuse_with_error_fill(var);
        true
    }

    fn cached_equivalent(&self, a: &Ty, b: &Ty) -> bool {
        use baml_type::interned::ClosedTy;
        match (ClosedTy::try_from(a), ClosedTy::try_from(b)) {
            (Ok(a), Ok(b)) => self.canonical_cache.equivalent(&a, &b, &self.facts),
            // An OPEN operand: only shallow identity decides before
            // resolution — fail closed (a mismatch recorded mid-flight is
            // re-judged at finish on the finalized types).
            _ => a == b,
        }
    }

    fn cached_subtype(&self, sub: &Ty, sup: &Ty) -> bool {
        use baml_type::interned::ClosedTy;
        match (ClosedTy::try_from(sub), ClosedTy::try_from(sup)) {
            (Ok(sub), Ok(sup)) => self.canonical_cache.is_subtype(&sub, &sup, &self.facts),
            _ => sub == sup,
        }
    }

    /// A PROVABLE subtype verdict: ground on both sides and confirmed by this
    /// inference body's paired facts and canonical cache. Rigid or unresolved
    /// pairs are not provable, the conservative direction for coverage and
    /// claiming.
    fn provable_subtype(&self, sub: &Ty, sup: &Ty) -> bool {
        if sub == sup {
            return true;
        }
        if sub.has_error() || sup.has_error() {
            return false;
        }
        let (Ok(sub), Ok(sup)) = (
            baml_type::interned::ClosedTy::try_from(sub),
            baml_type::interned::ClosedTy::try_from(sup),
        ) else {
            // Unresolved pairs are not provable — the conservative
            // direction for coverage and claiming.
            return false;
        };
        // Rigid variables go to the oracle too: its typevar arms are already
        // conservative (`T <: T`, `T <: unknown`, `never <: T` prove; a rigid
        // against an unrelated concrete does not - which is exactly the B-633
        // rule). The corpus pins the case this matters for: a synthetic effect
        // var IS covered by `throws unknown`.
        self.canonical_cache.is_subtype(&sub, &sup, &self.facts)
    }

    /// A union of members that may still contain inference variables. The
    /// canonical algebra consults the semantic oracle and REQUIRES
    /// var-free input (the normalizer's invariant), so a var-containing
    /// join stays syntactic until resolution - the S13 finalize pass
    /// re-canonicalizes once every variable is solved or ruled an error.
    fn union_of(&mut self, members: &[Ty]) -> Ty {
        union_of_tys(&self.facts, members)
    }

    /// The control-flow join: a canonical union that PRESERVES literal
    /// freshness across the round-trip (the canonical algebra erases
    /// freshness as identity-irrelevant, but widening at the eventual
    /// binding site still needs it: `if c { 1 } else { 2 }` is the fresh
    /// `1 | 2`, widening to `int` at a binding - while `true | false`
    /// collapses to `bool` here, where freshness no longer matters).
    fn join(&mut self, members: &[Ty]) -> Ty {
        // Collect literal witnesses by freshness (top-level members and
        // one union layer - the shapes arm joins produce). A value with
        // a RIGID witness stays rigid: TS's union-widening rule (a
        // union widens only when ALL constituents are widening
        // literals), and the same non-widening-witness preference
        // `try_solve_bounded_var` applies - one merge policy, two
        // sites.
        let mut fresh: Vec<Ty> = Vec::new();
        let mut regular: Vec<Ty> = Vec::new();
        let mut collect = |ty: &Ty| {
            if ty.is_fresh_literal() {
                fresh.push(ty.with_freshness(Freshness::Regular));
            } else {
                regular.push(ty.clone());
            }
        };
        for member in members {
            match member.kind() {
                InferTy::Union(inner) => inner.iter().for_each(&mut collect),
                _ => collect(member),
            }
        }
        let joined = self.union_of(members);
        if fresh.is_empty() {
            return joined;
        }
        let remark = |ty: &Ty| -> Ty {
            if fresh.contains(ty) && !regular.contains(ty) {
                ty.with_freshness(Freshness::Fresh)
            } else {
                ty.clone()
            }
        };
        match joined.kind() {
            InferTy::Union(joined_members) => {
                Ty::intern(InferTy::Union(joined_members.iter().map(remark).collect()))
            }
            _ => remark(&joined),
        }
    }

    fn join_return_candidates(&mut self, candidates: &[Ty]) -> Ty {
        let mut candidates = candidates
            .iter()
            .filter(|candidate| !matches!(candidate.kind(), InferTy::Never));
        let Some(first) = candidates.next() else {
            return Ty::never();
        };
        let rest: Vec<_> = candidates.collect();
        if rest.iter().all(|candidate| *candidate == first) {
            return first.clone();
        }
        let mut members = Vec::with_capacity(rest.len() + 1);
        members.push(first.clone());
        members.extend(rest.into_iter().cloned());
        self.join(&members)
    }

    /// Fresh literals widen to their base (a primitive, or the enum of a
    /// variant) at binding sites and joins; a union of fresh literals widens member-wise and
    /// re-canonicalizes (`1 | 2` at a binding is `int`).
    fn widen_fresh(&mut self, ty: &Ty) -> Ty {
        match ty.kind() {
            InferTy::Union(members) if members.iter().any(Ty::is_fresh_literal) => {
                let widened: Vec<Ty> = members.iter().map(widen_fresh_literal).collect();
                self.union_of(&widened)
            }
            _ => widen_fresh_literal(ty),
        }
    }

    /// Binary operator typing. Dispatching operators (arithmetic, ordered
    /// comparison) go through the interfaces - decision 3B, matching TIR's
    /// arithmetic arm; the structural ones (`&&`/`||` short-circuit
    /// control flow, `==`/`!=` structural equality over `Concrete`, `??`
    /// null-algebra) are type algebra, not dispatch. Operand-validity
    /// diagnostics are S17's; the Compare obligation on ordered
    /// comparisons lands with I4.
    fn infer_binary(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        expected: &Expectation<'db>,
        op: baml_compiler2_ast::BinaryOp,
        lhs: ExprId,
        rhs: ExprId,
    ) -> Ty {
        use baml_compiler2_ast::BinaryOp;
        match op {
            BinaryOp::And => {
                self.infer_short_circuit(body, ShortCircuit::And, lhs, rhs, TestPosition::Value)
                    .0
            }
            BinaryOp::Or => {
                self.infer_short_circuit(body, ShortCircuit::Or, lhs, rhs, TestPosition::Value)
                    .0
            }
            BinaryOp::Eq | BinaryOp::Ne => {
                let lhs_ty = self.infer_expr(body, lhs, &Expectation::None);
                let rhs_ty = self.infer_expr(body, rhs, &Expectation::None);
                let lhs_ty = self.table.resolve_completely(&lhs_ty);
                let rhs_ty = self.table.resolve_completely(&rhs_ty);
                // Equality folds whenever compile time can DECIDE it
                // (ruling 2026-08-07), in TIR's layering: the literal
                // VALUE table first (same-base pairs, floats included),
                // then the shared algebra's `constant_equality` - false
                // for provably-DISJOINT operands (`int`, `float` and
                // `bigint` share no value; a non-nullable type never
                // equals `null`), true for equal unoverridable singletons.
                // A test of one operand for a single value
                // ([`Self::equals_only_itself`]) is also decided when that
                // operand's type holds nothing but the value, or lacks it.
                // Everything else is `bool`.
                // Aliases only spell a type, so all of this reads through them.
                let lhs_shape = self.expand_alias_ty(&lhs_ty);
                let rhs_shape = self.expand_alias_ty(&rhs_ty);
                let test = [(lhs, &lhs_shape, &rhs_shape), (rhs, &rhs_shape, &lhs_shape)]
                    .into_iter()
                    .find(|(_, _, value)| self.equals_only_itself(value));
                if let Some((tested, ..)) = test {
                    self.result.equality_tests.insert(expr, tested);
                }
                if let Some(folded) = const_fold_binary(op, &lhs_shape, &rhs_shape) {
                    return folded;
                }
                if !lhs_ty.has_error()
                    && !rhs_ty.has_error()
                    && let (Ok(lhs_closed), Ok(rhs_closed)) =
                        (ClosedTy::try_from(&lhs_ty), ClosedTy::try_from(&rhs_ty))
                    && let Some(equal) = baml_type::normalize::TypeContext::constant_equality(
                        &self.facts,
                        &lhs_closed.to_plain(),
                        &rhs_closed.to_plain(),
                    )
                    .or_else(|| test.and_then(|(_, scrut, value)| self.decided_test(scrut, value)))
                {
                    if !equal {
                        // Disjoint operands: the comparison is pointless.
                        self.report(PendingDiag::ComparisonAlwaysDisjoint {
                            at: expr,
                            op,
                            lhs: lhs_ty,
                            rhs: rhs_ty,
                        });
                    }
                    let value = if matches!(op, BinaryOp::Eq) {
                        equal
                    } else {
                        !equal
                    };
                    return Ty::intern(InferTy::Literal(Literal::Bool(value), Freshness::Fresh));
                }
                Ty::bool()
            }
            BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
                let lhs_ty = self.infer_expr(body, lhs, &Expectation::None);
                let rhs_ty = self.infer_expr(body, rhs, &Expectation::None);
                let lhs_ty = self.table.resolve_completely(&lhs_ty);
                let rhs_ty = self.table.resolve_completely(&rhs_ty);
                // Exact-type ordering (TIR's rule): both operands widen
                // (literal -> base, variant -> enum) and must be the SAME
                // type - subtyping is not enough - and that type must
                // implement `baml.ops.Compare`. Open/error operands skip
                // (cascades; a var may still solve either way) - but the
                // `unknown` top type does NOT skip: it is a type the reader
                // wrote, not a cascade, and it orders against nothing, so it
                // reports here like any other non-comparable operand.
                if !lhs_ty.has_infer()
                    && !rhs_ty.has_infer()
                    && !lhs_ty.has_error()
                    && !rhs_ty.has_error()
                {
                    let widen = |this: &mut Self, ty: &Ty| -> baml_type::Ty {
                        use baml_base::Literal as Lit;
                        let expanded = this.expand_alias_ty(ty);
                        let plain = this.materialize_ty(&expanded);
                        match plain {
                            baml_type::Ty::Literal(Lit::Int(_), _) => baml_type::Ty::Int,
                            baml_type::Ty::Literal(Lit::Bigint(_), _) => baml_type::Ty::Bigint,
                            baml_type::Ty::Literal(Lit::Float(_), _) => baml_type::Ty::Float,
                            baml_type::Ty::Literal(Lit::String(_), _) => baml_type::Ty::String,
                            baml_type::Ty::Literal(Lit::Bool(_), _) => baml_type::Ty::Bool,
                            baml_type::Ty::EnumVariant(name, _) => baml_type::Ty::Enum(name),
                            other => other,
                        }
                    };
                    let lhs_base = widen(self, &lhs_ty);
                    let rhs_base = widen(self, &rhs_ty);
                    if !baml_type::normalize::equivalent(&lhs_base, &rhs_base, &self.facts) {
                        self.report(PendingDiag::OrderingDifferentTypes {
                            at: expr,
                            op,
                            lhs: lhs_ty.clone(),
                            rhs: rhs_ty.clone(),
                        });
                    } else {
                        // Ordering needs a SINGLE concrete type (or a
                        // bounded rigid realizing to one) implementing
                        // `baml.ops.Compare`; unions and existentials are
                        // not orderable even member-wise (TIR's rule).
                        let compare_existential = self
                            .lang_decl(baml_base::LangPackage::Baml, &["ops"], "Compare")
                            .map(|compare| {
                                baml_type::Ty::Interface(compare, Box::new([]), Box::new([]))
                            });
                        let comparable =
                            !matches!(
                                lhs_base,
                                baml_type::Ty::Union(..) | baml_type::Ty::Interface(..)
                            ) && compare_existential.is_some_and(|compare_existential| {
                                baml_type::normalize::is_subtype(
                                    &lhs_base,
                                    &compare_existential,
                                    &self.facts,
                                )
                            });
                        if !comparable {
                            self.report(PendingDiag::OrderingRequiresCompare {
                                at: expr,
                                op,
                                ty: Ty::from_plain(&lhs_base),
                            });
                        }
                    }
                }
                const_fold_binary(op, &lhs_ty, &rhs_ty).unwrap_or_else(Ty::bool)
            }
            BinaryOp::NullCoalesce => {
                let lhs_ty = self.infer_expr(body, lhs, &Expectation::None);
                // B-1135: the unwrapped lhs INFORMS the rhs, so `xs ?? []`
                // adopts the element type instead of leaving a hole. It
                // does not CONSTRAIN it - `v ?? "fallback"` is a join, not
                // a mismatch - which is exactly Expectation's inform/
                // constrain split (same as if-branches).
                //
                // The ENCLOSING expectation informs it first: the fallback
                // flows to the same place as the whole expression, so
                // `null ?? [1]` returned as `(int | string)[]` builds the
                // literal at that type (the if-branch rule). The unwrapped
                // lhs is the context when the enclosing one is absent or
                // gives the fallback no shape: `cb ?? (x) -> { x }`
                // returned as `unknown` still types `x` from `cb`.
                let inner = self.remove_null(&lhs_ty);
                self.result.present_types.insert(expr, inner.clone());
                let rhs_expectation = match expected.adjust_for_branches(&mut self.table) {
                    enclosing @ Expectation::HasType(..)
                        if self.expectation_shapes(body, rhs, &enclosing) =>
                    {
                        enclosing
                    }
                    _ => Expectation::has_type(inner.clone()),
                };
                // The fallback runs only when the lhs is null: it may be
                // skipped, so neither its divergence nor its writes are the
                // expression's outright.
                let skip = self.skip_point();
                let rhs_ty = self.infer_expr(body, rhs, &rhs_expectation);
                let reassigned = self.assigned_bindings(body, rhs);
                self.rejoin_skipped(skip, &reassigned);
                self.null_coalesce(inner, &rhs_ty)
            }
            BinaryOp::Add | BinaryOp::Sub | BinaryOp::Mul | BinaryOp::Div | BinaryOp::Mod => {
                let lhs_ty = self.infer_expr(body, lhs, &Expectation::None);
                let rhs_ty = self.infer_expr(body, rhs, &Expectation::None);
                let lhs_ty = self.table.resolve_completely(&lhs_ty);
                let rhs_ty = self.table.resolve_completely(&rhs_ty);
                if let Some(folded) = const_fold_binary(op, &lhs_ty, &rhs_ty) {
                    return folded;
                }
                let dispatch = crate::ops::binary_operator(op)
                    .unwrap_or_else(|| unreachable!("outer match arm covers dispatching ops"));
                self.operator_or_obligation(expr, dispatch.interface, &lhs_ty, Some(&rhs_ty))
            }
            // Bitwise dispatches through the `baml.ops` interfaces like
            // every other operator (decision 3B); the stdlib grew them
            // with B-1075 and the hack table is gone.
            BinaryOp::BitAnd
            | BinaryOp::BitOr
            | BinaryOp::BitXor
            | BinaryOp::Shl
            | BinaryOp::Shr => {
                let lhs_ty = self.infer_expr(body, lhs, &Expectation::None);
                let rhs_ty = self.infer_expr(body, rhs, &Expectation::None);
                let lhs_ty = self.table.resolve_completely(&lhs_ty);
                let rhs_ty = self.table.resolve_completely(&rhs_ty);
                if let Some(folded) = const_fold_binary(op, &lhs_ty, &rhs_ty) {
                    return folded;
                }
                let dispatch = crate::ops::binary_operator(op)
                    .unwrap_or_else(|| unreachable!("outer match arm covers dispatching ops"));
                self.operator_or_obligation(expr, dispatch.interface, &lhs_ty, Some(&rhs_ty))
            }
        }
    }

    /// `await e : T` for `e : Future<T, E>`; `E` joins the effect
    /// channel like any throw site. DISTRIBUTES over a union of futures
    /// (BEP-034: `Future` is invariant, so mixed spawns join as a union
    /// of futures, not a future of unions) - values union, each error
    /// side contributes. `never` passes through (an unreachable await);
    /// a still-unsolved operand is DEMANDED structurally (unified with
    /// `Future<?V, ?E>`); a non-future records the mismatch against
    /// `Future<unknown, unknown>` (TIR's expected render).
    fn infer_await(&mut self, body: &ExprBody, expr: ExprId, future: ExprId) -> Ty {
        let fut = self.infer_expr(body, future, &Expectation::None);
        let resolved = self.structurally_resolve(&fut);
        // An await demands the future's ARGUMENTS, not only its head: `E`
        // joins the effect channel right here, and an enclosing `catch`
        // closes that channel during the walk, long before the finish
        // fixpoint. A `Future<T, ?E>` whose `?E` is still pinned behind a
        // pending obligation (`spawn with m { .. }` solves `Error` through
        // `m`'s impl) would contribute a variable the catch cannot subtract
        // from, and the error would never reach the enclosing surface.
        let resolved = if resolved.has_infer() {
            self.force_occurring_vars(&resolved)
        } else {
            resolved
        };
        match resolved.kind() {
            InferTy::Future(value, error) => {
                let (value, error) = (value.clone(), error.clone());
                self.record_throw(expr, &error);
                value
            }
            InferTy::Union(members)
                if !members.is_empty()
                    && members
                        .iter()
                        .all(|member| matches!(member.kind(), InferTy::Future(..))) =>
            {
                let mut values = Vec::new();
                for member in members {
                    if let InferTy::Future(value, error) = member.kind() {
                        values.push(value.clone());
                        let error = error.clone();
                        self.record_throw(expr, &error);
                    }
                }
                self.union_of(&values)
            }
            InferTy::Never => resolved,
            InferTy::InferVar { .. } => {
                let value = self.table.new_var_ty();
                let error = self.table.new_var_ty_of(unify::VarPolicy::Effect);
                let demanded = Ty::intern(InferTy::Future(value.clone(), error.clone()));
                let _ = self.table.unify(&resolved, &demanded);
                self.record_throw(expr, &error);
                value
            }
            _ if resolved.has_error() => resolved,
            _ => {
                let unknown = || Ty::intern(InferTy::Unknown);
                let expected = Ty::intern(InferTy::Future(unknown(), unknown()));
                self.result
                    .type_mismatches
                    .insert(expr, (expected, resolved));
                Ty::error()
            }
        }
    }

    /// One compound-assignment step: `lhs op rhs` through the operator
    /// machinery, shared by binding and index targets.
    fn compound_op_result(
        &mut self,
        at: ExprId,
        op: baml_compiler2_ast::AssignOp,
        lhs: &Ty,
        rhs: &Ty,
    ) -> Ty {
        // The reporting road (an inapplicable compound operator is the
        // same E0004 the binary spelling gets), anchored at the value.
        let dispatch = crate::ops::assign_operator(op);
        self.operator_or_obligation(at, dispatch.interface, lhs, Some(rhs))
    }

    /// `base[idx]` dispatches through `baml.ops.Index` (the ruling:
    /// Rust's `ops::Index` shape - stdlib blankets cover lists, maps,
    /// and uint8array; MIR rewrites statically-typed cases to direct
    /// instructions). The OPTIONAL form (`base?[idx]`) unwraps a
    /// nullable base, dispatches on the payload, and rewraps the result
    /// with `| null`; a nullable base in the PLAIN form reaches dispatch
    /// as the union, whose `null` member has no impl - the mismatch
    /// records (TIR's `NullableMemberAccess`, rendered at S17).
    fn infer_index(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        base: ExprId,
        index: ExprId,
        optional: bool,
        _write: bool,
    ) -> Ty {
        let base_ty = self.infer_expr(body, base, &Expectation::None);
        let subject = if optional {
            // Chain semantics: the base's null peels here and the
            // enclosing OptionalChain boundary re-unions it.
            self.peel_chain_null(expr, &base_ty)
        } else {
            base_ty
        };
        // Builtin indexing first (rustc's `try_index_step` order: the
        // structural forms index directly - the bytecode special case
        // TIR shares), the `baml.ops.Index` interface otherwise (generic
        // `T extends Index<..>` bounds). The structural tier is what lets
        // a rigid-element `T[]` index without `root.Concrete` evidence.
        let resolved_subject = self.structurally_resolve(&subject);
        // `?.[]` short-circuits on a null INDEX too (`arr?.[i]` with
        // `i: int?` is null), so the optional form's key check admits
        // null; the plain form stays strict.
        let key_expectation = |this: &mut Self, key: Ty| {
            if optional {
                this.union_of(&[key, Ty::null()])
            } else {
                key
            }
        };
        let element = match resolved_subject.kind() {
            InferTy::List(element) => {
                let element = element.clone();
                let expectation = key_expectation(self, Ty::int());
                self.check_expr(body, index, &expectation);
                element
            }
            InferTy::Map { key, value, .. } => {
                let key = key.clone();
                let value = value.clone();
                let expectation = key_expectation(self, key);
                self.check_expr(body, index, &expectation);
                value
            }
            InferTy::Uint8Array => {
                let expectation = key_expectation(self, Ty::int());
                self.check_expr(body, index, &expectation);
                Ty::int()
            }
            _ => {
                let index_ty = self.infer_expr(body, index, &Expectation::None);
                self.operator_or_obligation(expr, "Index", &resolved_subject, Some(&index_ty))
            }
        };
        if optional {
            // A nullable INDEX short-circuits too (`arr?.[i]` with
            // `i: int?` is null at runtime when `i` is): mark the chain
            // frame; the boundary owns the `| null`.
            let index_ty = self
                .result
                .type_of_expr
                .get(&index)
                .cloned()
                .map(|ty| self.structurally_resolve(&ty));
            let index_nullable = index_ty
                .map(|ty| self.remove_null(&ty) != ty)
                .unwrap_or(false);
            if index_nullable {
                self.chains
                    .last_mut()
                    .unwrap_or_else(|| unreachable!("a `?.[]` link is inside an `OptionalChain`"))
                    .nullable = true;
            }
        }
        element
    }

    /// `!operand`: its type, and the operand's facts with the outcomes
    /// swapped.
    fn infer_not(
        &mut self,
        body: &ExprBody,
        operand: ExprId,
        position: TestPosition,
    ) -> (Ty, CondFacts) {
        let (ty, facts) = self.check_truthy_operand(body, operand, false, position);
        let facts = facts.swapped();
        // `!` on a LITERAL constant-FOLDS through its truthiness
        // (TIR's `try_fold_unary`, extended to the non-bool
        // literals truthiness admits), freshness preserved.
        let resolved = self.table.resolve_completely(&ty);
        if let InferTy::Literal(_, freshness) = resolved.kind() {
            let negated = match crate::infer::truthy::truthiness(&resolved) {
                crate::infer::truthy::Truthiness::AlwaysTruthy => false,
                crate::infer::truthy::Truthiness::AlwaysFalsy => true,
                crate::infer::truthy::Truthiness::Runtime => return (Ty::bool(), facts),
            };
            let folded = Ty::intern(InferTy::Literal(Literal::Bool(negated), *freshness));
            return (folded, facts);
        }
        (Ty::bool(), facts)
    }

    fn infer_unary(
        &mut self,
        body: &ExprBody,
        op: baml_compiler2_ast::UnaryOp,
        operand: ExprId,
    ) -> Ty {
        match op {
            baml_compiler2_ast::UnaryOp::Not => {
                self.infer_not(body, operand, TestPosition::Value).0
            }
            baml_compiler2_ast::UnaryOp::Neg => {
                let ty = self.infer_expr(body, operand, &Expectation::None);
                let dispatched = self.operator_or_obligation(operand, "Negate", &ty, None);
                // Negative LITERAL types (ruling 2, TS parity, TIR's
                // discipline): dispatch through `Negate` is the semantic
                // gate above; a literal operand then constant-FOLDS to
                // the negated literal, preserving freshness, so `-1` has
                // type `-1`.
                let resolved = self.table.resolve_completely(&ty);
                if let InferTy::Literal(lit, freshness) = resolved.kind()
                    && !dispatched.has_error()
                    && let Some(folded) = negate_literal(lit, *freshness)
                {
                    return folded;
                }
                dispatched
            }
        }
    }

    /// Operator typing at a use site: ground operands dispatch now;
    /// operands still carrying inference variables REGISTER an operator
    /// obligation (I4 - rust-analyzer's register-and-fulfill, never
    /// guess-or-fail early) whose fresh output variable stands for the
    /// result until discharge.
    fn operator_or_obligation(
        &mut self,
        at: ExprId,
        interface: &'static str,
        lhs: &Ty,
        rhs: Option<&Ty>,
    ) -> Ty {
        let lhs_resolved = self.table.resolve_completely(lhs);
        let rhs_resolved = rhs.map(|ty| self.table.resolve_completely(ty));
        if lhs_resolved.has_infer() || rhs_resolved.as_ref().is_some_and(Ty::has_infer) {
            let out = self.table.new_var_ty();
            self.register_obligation(obligations::Obligation::Operator {
                interface,
                lhs: lhs_resolved,
                rhs: rhs_resolved,
                out: out.clone(),
                at,
            });
            return out;
        }
        let result = self.dispatch_operator(interface, &lhs_resolved, rhs_resolved.as_ref());
        if result.has_error() {
            self.report_operator_failure(at, interface, &lhs_resolved, rhs_resolved.as_ref());
        }
        result
    }

    /// A ground operator dispatch found NO impl for clean operands - the
    /// committed E0004 (an error or inference-var operand is a cascade and
    /// stays silent, the same `tainted_by_errors` rule everywhere).
    pub(super) fn report_operator_failure(
        &mut self,
        at: ExprId,
        interface: &'static str,
        lhs: &Ty,
        rhs: Option<&Ty>,
    ) {
        // SHALLOW error screening (TIR's gate): a nested error slot (an
        // incomplete existential's recovered pin) does not silence the
        // operator report - the operand as written still has no impl, and
        // that is this diagnostic's claim.
        //
        // The `unknown` top type is NOT screened: it is a type the reader
        // wrote, not a cascade from an earlier failure, and it implements
        // no operator - so `a + 1` on an `unknown` is a real E0004 rather
        // than something to stay quiet about. Only the error sentinel and
        // an unresolved inference var are cascades. (`dispatch_operator`
        // still suppresses the RESULT to the sentinel for unknown - that is
        // the ordinary diagnose-then-fill split, not a disagreement.)
        let dirty = |ty: &Ty| matches!(ty.kind(), InferTy::Error) || ty.has_infer();
        if dirty(lhs) || rhs.is_some_and(dirty) {
            return;
        }
        self.report(PendingDiag::OperatorNotApplicable {
            expr: at,
            interface,
            lhs: lhs.clone(),
            rhs: rhs.cloned(),
        });
    }

    /// The GROUND dispatch: every (lhs alternative, rhs alternative) pair
    /// of the operands' union members must have an impl of
    /// `baml.ops.<interface>`; the result is the join of the Outputs.
    /// Literals widen to their bases for lookup (folding literal
    /// arithmetic is a later refinement). `never` propagates
    /// (unreachable-operand rule); Error/unknown operands suppress to the
    /// sentinel. Also the discharge rule for operator obligations.
    pub(super) fn dispatch_operator(&mut self, interface: &str, lhs: &Ty, rhs: Option<&Ty>) -> Ty {
        // Normalize-then-dispatch (rustc normalizes obligations before
        // selection): operands resolve through the ONE structure demand
        // - ground projections reduce (`(T as Source).Item + ":"`
        // dispatches Add on `string`) and weak aliases expand (a union
        // alias splits pairwise like the union it names).
        let lhs_resolved = self.structurally_resolve(lhs);
        let lhs = &lhs_resolved;
        let rhs_resolved = rhs.map(|rhs_ty| self.structurally_resolve(rhs_ty));
        let rhs = rhs_resolved.as_ref();
        let lhs = self.table.resolve_completely(lhs);
        let rhs = rhs.map(|ty| self.table.resolve_completely(ty));
        if matches!(lhs.kind(), InferTy::Never)
            || rhs
                .as_ref()
                .is_some_and(|ty| matches!(ty.kind(), InferTy::Never))
        {
            return Ty::never();
        }
        let undispatchable =
            |ty: &Ty| ty.has_error() || ty.has_infer() || matches!(ty.kind(), InferTy::Unknown);
        if undispatchable(&lhs) || rhs.as_ref().is_some_and(undispatchable) {
            return Ty::error();
        }
        let mut outputs = Vec::new();
        for lhs_member in operand_members(self.lang(), &lhs) {
            match &rhs {
                Some(rhs) => {
                    for rhs_member in operand_members(self.lang(), rhs) {
                        match self.member_operator_output(interface, &lhs_member, Some(&rhs_member))
                        {
                            Some(output) => outputs.push(output),
                            None => return Ty::error(),
                        }
                    }
                }
                None => match self.member_operator_output(interface, &lhs_member, None) {
                    Some(output) => outputs.push(output),
                    None => return Ty::error(),
                },
            }
        }
        self.union_of(&outputs)
    }

    /// One operand pair's operator result: a rigid operand dispatches
    /// through its CARRIED bound (I2 - the spec's `T extends
    /// baml.ops.Add<O>` example), yielding the bound's `Output` pin or
    /// the symbolic projection; everything else asks the impl registry.
    fn member_operator_output(
        &mut self,
        interface: &str,
        lhs: &Ty,
        rhs: Option<&Ty>,
    ) -> Option<Ty> {
        if let InferTy::TypeVar(param) = lhs.kind() {
            let bounds = baml_type::normalize::TypeContext::type_var_bound(&self.facts, param);
            let bound = bounds.iter().find(|bound| {
                self.lang()
                    .is(baml_base::LangPackage::Baml, bound.name.root())
                    && bound.name.namespace().len() == 1
                    && bound.name.namespace()[0].as_str() == "ops"
                    && bound.name.name().as_str() == interface
                    && match rhs {
                        Some(rhs) => {
                            bound.generics.len() == 1 && Ty::from_plain(&bound.generics[0]) == *rhs
                        }
                        None => bound.generics.is_empty(),
                    }
            })?;
            if let Some((_, pinned)) = bound
                .associated_types
                .iter()
                .find(|(name, _)| name.as_str() == "Output")
            {
                return Some(Ty::from_plain(pinned));
            }
            // No `Output` pin: a bound whose args are still SYMBOLIC keeps
            // the canonical projection (the spec's `T extends Add<O>`
            // example - `T.Output` is the signature's own name for it). A
            // fully GROUND bound (`T extends Add<int>`) leaves the result
            // genuinely underdetermined - each implementor picks its own
            // `Output` - so the operand must pin it (the fixture rule).
            if !bound
                .generics
                .iter()
                .any(baml_type_runtime::contains_typevar)
            {
                return None;
            }
            return Some(Ty::intern(InferTy::AssociatedTypeProjection {
                base: lhs.clone(),
                interface: baml_type::interned::InferInterface::new(
                    bound.name.clone(),
                    bound.generics.iter().map(Ty::from_plain).collect(),
                    bound
                        .associated_types
                        .iter()
                        .map(|(name, ty)| (name.clone(), Ty::from_plain(ty)))
                        .collect(),
                ),
                member: baml_type::Name::new("Output"),
            }));
        }
        // An interface-EXISTENTIAL operand dispatches through its own
        // interface (or one it `requires`): `x: baml.ops.Add<int, Output =
        // int>` adds like the virtual `x.add(rhs)` call it desugars to.
        // The pin is the result; a recovered error pin surfaces as the
        // operator failure (the completeness check already named it).
        if let InferTy::Interface(qtn, args, pins) = lhs.kind() {
            let root =
                baml_type::interned::InferInterface::new(qtn.clone(), args.clone(), pins.clone());
            let mut heads = vec![root.clone()];
            heads.extend(crate::impls::direct_requires_closure(
                self.db, &root, lhs, 8,
            ));
            let head = heads.into_iter().find(|head| {
                self.lang()
                    .is(baml_base::LangPackage::Baml, head.name.root())
                    && head.name.namespace().len() == 1
                    && head.name.namespace()[0].as_str() == "ops"
                    && head.name.name().as_str() == interface
                    && match rhs {
                        Some(rhs) => head.generics.len() == 1 && head.generics[0] == *rhs,
                        None => head.generics.is_empty(),
                    }
            })?;
            let (_, pinned) = head
                .associated_types
                .iter()
                .find(|(name, _)| name.as_str() == "Output")?;
            return Some(pinned.clone());
        }
        crate::ops::operator_output(self.db, interface, lhs, rhs)
    }

    /// The non-null part of a type: `Null` drops from unions (an all-null
    /// type leaves `never`).
    /// A `?.` link's base, just typed: null peels off (marking the enclosing
    /// chain frame so the BOUNDARY re-unions it) and the link proceeds on
    /// the non-null part - TS short-circuit semantics. The rest of the
    /// chain is skipped when the base is null, so the chain's first `?.`
    /// link sets the point the boundary rejoins from.
    fn peel_chain_null(&mut self, link: ExprId, ty: &Ty) -> Ty {
        let resolved = self.structurally_resolve(ty);
        let nonnull = self.remove_null(&resolved);
        let chain = self
            .chains
            .len()
            .checked_sub(1)
            .unwrap_or_else(|| unreachable!("a `?.` link is inside an `OptionalChain`"));
        if nonnull != resolved {
            self.chains[chain].nullable = true;
        }
        if self.chains[chain].skip.is_none() {
            let skip = self.skip_point();
            self.chains[chain].skip = Some(skip);
        }
        self.result.present_types.insert(link, nonnull.clone());
        nonnull
    }

    fn remove_null(&mut self, ty: &Ty) -> Ty {
        // Null-peeling is a STRUCTURE demand (r-a resolves before every
        // such match): an aliased nullable answers as its union.
        let resolved = self.structurally_resolve(ty);
        self.refine_values(&resolved, |_, value| {
            (!matches!(value.kind(), InferTy::Null)).then(|| value.clone())
        })
    }

    /// `a ?? b`: given the already-unwrapped lhs, the canonical-unwrap fast
    /// paths (TIR's rule) - `rhs <: inner` keeps the unwrapped lhs, `inner
    /// <: rhs` keeps rhs - else the freshness-preserving join.
    fn null_coalesce(&mut self, inner: Ty, rhs: &Ty) -> Ty {
        let rhs = self.table.resolve_completely(rhs);
        let ground =
            |ty: &Ty| !ty.has_infer() && !ty.has_error() && !matches!(ty.kind(), InferTy::Never);
        if ground(&inner) && ground(&rhs) {
            if self.cached_subtype(&rhs, &inner) {
                return inner;
            }
            if self.cached_subtype(&inner, &rhs) {
                return rhs;
            }
        }
        self.join(&[inner, rhs])
    }

    /// Call typing: direct calls to resolved functions instantiate the
    /// signature (explicit turbofish args, else fresh variables per generic
    /// param - the equality regime resolves them from argument bounds);
    /// calls through function-typed VALUES check against the value's type.
    /// Two argument passes: non-lambda args first, so lambda signatures can
    /// be deduced from already-resolved param types (S9).
    fn infer_call(
        &mut self,
        body: &ExprBody,
        call: ExprId,
        callee: ExprId,
        args: &[baml_compiler2_ast::CallArg],
    ) -> Ty {
        let (callee_fn_ty, bound_receiver) = self.infer_callee(body, call, callee);
        self.report_mounted_reserved_call(call, callee);
        let ret = self.check_call_args(body, call, callee, &callee_fn_ty, bound_receiver, args);
        self.report_constant_regex_pattern(body, call, callee);
        ret
    }

    /// Whether `callee` names `baml.regex.new`.
    ///
    /// Both resolution roads are checked. Compiled from source (the usual case
    /// — the stdlib type-checks alongside user files) the callee is a
    /// `Free { func }` whose source `FunctionLoc` equals the one
    /// `baml.regex.new` resolves to. From a source-less package, its
    /// external declaration address identifies the trusted builtin slot.
    ///
    fn is_regex_new(&mut self, callee: ExprId) -> bool {
        let resolution = self.result.callee_resolution(callee).cloned();
        match resolution {
            Some(MemberResolution::Free {
                func: DeclRef::Source(func),
            }) => {
                matches!(
                    self.lang_value(baml_base::LangPackage::Baml, &["regex"], "new"),
                    Some(ResolvedValue::Source(Definition::Function(target)))
                        if target == func
                )
            }
            Some(MemberResolution::Free {
                func: DeclRef::External(external),
            }) => matches!(
                external.slot(self.db),
                crate::callable::ExternalCallTarget::Free { function }
                    if self.lang().is(baml_base::LangPackage::Baml, function.root())
                        && function.namespace().len() == 1
                        && function.namespace()[0].as_str() == "regex"
                        && function.name().as_str() == "new"
            ),
            _ => false,
        }
    }

    /// Compile a constant `baml.regex.new` pattern now, so a typo in a
    /// literal is a source diagnostic instead of a throw the program has to
    /// reach to discover.
    ///
    /// The check goes through the same `sys_regex::Program::compile` the
    /// runtime uses, so it cannot drift: a pattern accepted here is accepted
    /// there, with the same classification and message. A dynamically built
    /// pattern is left alone — `baml.regex.Error` and its span are what that
    /// case has.
    fn report_constant_regex_pattern(&mut self, body: &ExprBody, call: ExprId, callee: ExprId) {
        // Use the same parameter bindings as lowering, including reordered
        // named arguments. An unbound duplicate must not replace the pattern
        // or dialect that the call will actually use.
        let Some(plan) = self.result.call_plans.get(&call) else {
            return;
        };
        let provided = |index| {
            plan.bindings.iter().find_map(|binding| match binding {
                ParamBinding::Provided { param_index, arg } if *param_index == index => Some(*arg),
                _ => None,
            })
        };
        let (Some(expr), backtracking_arg) = (provided(0), provided(1)) else {
            return;
        };
        let Expr::Literal(Literal::String(pattern)) = &body.exprs[expr] else {
            return;
        };
        if !self.is_regex_new(callee) {
            return;
        }

        // The dialect follows the `backtracking` argument when it is itself
        // constant. When it is computed, only a pattern *both* dialects reject
        // is reported — flagging one that a `backtracking = true` call would
        // have accepted would be a false positive.
        let backtracking = backtracking_arg.map_or(Some(false), |arg| match &body.exprs[arg] {
            Expr::Literal(Literal::Bool(value)) => Some(*value),
            _ => None,
        });
        let error = match backtracking {
            Some(backtracking) => sys_regex::Program::compile(pattern, backtracking).err(),
            None => sys_regex::Program::compile(pattern, false)
                .err()
                .and_then(|_| sys_regex::Program::compile(pattern, true).err()),
        };
        let Some(error) = error else {
            return;
        };
        // The engine reports a byte offset into the pattern; the user reads
        // characters, and `baml.regex.Error` reports codepoints too.
        let offset = error
            .span
            .map(|(start, _)| sys_regex::char_offsets(pattern, &[start])[0]);
        self.report(PendingDiag::InvalidRegexPattern {
            expr,
            kind: error.kind,
            message: error.message,
            offset,
        });
    }

    fn report_mounted_reserved_call(&mut self, call: ExprId, callee: ExprId) {
        let Some(DeclRef::External(function)) = self
            .result
            .member_resolutions
            .get(&callee)
            .and_then(|resolution| resolution.callable(self.db))
        else {
            return;
        };
        let row = extern_function_row(self.db, function);
        // Trust is decided by the package the row's ADDRESS lives in, never
        // by the heads the row's own `target` spells.
        let trusted_callsite_lowering = row
            .builtin_kind
            .is_some_and(baml_compiler2_ast::BuiltinKind::lowers_at_call_site)
            && baml_compiler2_hir::package::is_precompiled_stdlib(
                self.db,
                function.package(self.db),
            );
        if row.linkability == crate::callable::ExternalLinkability::ReservedBuiltin
            && !trusted_callsite_lowering
        {
            self.report(PendingDiag::MountedPackageCallUnsupported {
                expr: call,
                path: external_target_path(&self.viewpoint(), &function.slot(self.db)),
            });
        }
    }

    fn validate_runtime_type_operand(&mut self, body: &ExprBody, operand: ExprId) {
        if !self.validated_runtime_operands.insert(operand) {
            return;
        }
        let got = self.infer_expr(body, operand, &Expectation::None);
        // A diagnosed operand stays quiet. Nothing else is exempt: an
        // `unknown` must be narrowed to a type with `match` or `is` before it
        // binds, since a value the checker has not typed may not be erased
        // into the frame and fail at run time. An open operand deposits the
        // contract as a bound and is re-judged here once it solves.
        if got.has_error() {
            return;
        }
        // A builder's pending type is not a type until the builder is built,
        // and binding it then could fail at run time; it gets its own message
        // naming the fix.
        let pending_type = matches!(got.kind(), InferTy::Class(name, _)
            if self
                .lang_decl(baml_base::LangPackage::Reflect, &["class"], "PendingType")
                .is_some_and(|pending| pending == *name));
        if pending_type {
            self.report(PendingDiag::LetTypePendingOperand { expr: operand });
            return;
        }
        // The operand contract is `reflect.Type | reflect.TypeView`: a kind
        // view is accepted and converts to the `type` value it wraps at the
        // VM's type-operand boundary — the same explicit-computation-point
        // model as `int + float`, never a subtyping edge.
        let expected = Ty::intern(InferTy::Union(Box::new([
            Ty::intern(InferTy::Type),
            self.lang_interface_ty(baml_base::LangPackage::Reflect, &[], "TypeView"),
        ])));
        // The ordinary checking road: a ground mismatch is recorded here, an
        // open operand is re-judged at finish once its variable solves.
        self.check_inferred(operand, got, &expected, None);
    }

    /// The argument/return half of a call, shared by ordinary calls and
    /// `?.()` (which strips the callee's null first): labeled args match
    /// by name, lambdas check in the second pass, the callee's throws
    /// join the effect channel.
    fn check_call_args(
        &mut self,
        body: &ExprBody,
        call: ExprId,
        callee: ExprId,
        callee_fn_ty: &Ty,
        bound_receiver: bool,
        args: &[baml_compiler2_ast::CallArg],
    ) -> Ty {
        let mut seen_trace = false;
        let mut ordinary_args = Vec::with_capacity(args.len());
        for arg in args {
            if arg
                .label
                .as_ref()
                .is_some_and(|label| label.as_str() == "$trace")
            {
                if seen_trace {
                    self.report(PendingDiag::DuplicateNamedArg {
                        expr: arg.expr,
                        name: Name::new("$trace"),
                    });
                }
                seen_trace = true;
                let expected =
                    self.lang()
                        .get(baml_base::LangPackage::Trace)
                        .map_or_else(Ty::error, |root| {
                            syntactic_union(&["Options", "ReservedSpan"].map(|name| {
                                crate::lower::class_ty(
                                    self.lang(),
                                    baml_type::DeclName::in_root(root, vec![], Name::new(name)),
                                    Vec::new(),
                                )
                            }))
                        });
                self.check_expr(body, arg.expr, &expected);
            } else {
                if seen_trace && arg.label.is_none() {
                    self.report(PendingDiag::PositionalAfterNamed { expr: arg.expr });
                }
                ordinary_args.push(arg.clone());
            }
        }
        if seen_trace {
            let callable = self
                .result
                .callee_resolution(callee)
                .and_then(|resolution| resolution.callable(self.db));
            let unsupported = match callable {
                Some(DeclRef::Source(function)) => matches!(
                    baml_compiler2_hir::body::function_body(self.db, function).as_ref(),
                    baml_compiler2_hir::body::FunctionBody::Builtin(_)
                ),
                Some(DeclRef::External(function)) => extern_function_row(self.db, function)
                    .builtin_kind
                    .is_some(),
                None => false,
            };
            if unsupported {
                self.report(PendingDiag::TraceUnsupportedCall { expr: call });
            }
        }
        let args = ordinary_args.as_slice();
        // The call is a STRUCTURE demand on the callee (rustc's
        // `check_call` structurally resolves before matching
        // callability): `inc2` holding a still-unsolved `?T` bounded
        // by a function type forces here, exactly as a method
        // receiver would.
        let callee_fn_ty = &self.structurally_resolve(callee_fn_ty);
        let InferTy::Function {
            params,
            ret,
            throws,
            ..
        } = callee_fn_ty.kind()
        else {
            // Not callable (or not yet typed): visit the args, sentinel out.
            // A callee already carrying error/vars is a cascade, not a
            // second finding - EXCEPT a union whose error members are mere
            // recovery arms: the concrete remainder (`int` of `int |
            // <unresolved>`) is still provably not callable, and that
            // finding stands on its own (E0006).
            let concrete_uncallable_union = || match callee_fn_ty.kind() {
                InferTy::Union(members) => {
                    let clean: Vec<Ty> = members
                        .iter()
                        .filter(|member| !member.has_error())
                        .cloned()
                        .collect();
                    (!clean.is_empty()
                        && clean.iter().all(|member| {
                            !member.has_infer()
                                && !matches!(
                                    member.kind(),
                                    InferTy::Function { .. } | InferTy::Unknown
                                )
                        }))
                    .then(|| syntactic_union(&clean))
                }
                _ => None,
            };
            // A value typed `unknown` is not callable, and saying so is
            // this diagnostic's whole job - the top type is not a cascade.
            // Only a genuine one (an errored callee, or one still carrying
            // inference vars) stays quiet.
            if !callee_fn_ty.has_error() && !callee_fn_ty.has_infer() {
                self.report(PendingDiag::NotCallable {
                    expr: callee,
                    ty: callee_fn_ty.clone(),
                });
            } else if let Some(clean) = concrete_uncallable_union() {
                self.report(PendingDiag::NotCallable {
                    expr: callee,
                    ty: clean,
                });
            }
            for arg in args {
                self.infer_expr(body, arg.expr, &Expectation::None);
            }
            return Ty::error();
        };
        let callee_throws = throws.clone();
        // An `unknown` effect is worth explaining if a closed clause later
        // refuses it (E0096). The violation reports at the callee, or at the
        // call when an enclosing `catch` re-records what its arms left.
        if matches!(callee_throws.kind(), InferTy::Unknown)
            && let Some(param) = self.unknown_throws_param_of_callee(callee)
        {
            if param.callee.is_none() {
                self.own_unknown_param_callees
                    .insert(callee, param.param.clone());
            }
            self.unknown_throws_params.insert(callee, param.clone());
            self.unknown_throws_params.insert(call, param);
        }
        self.record_throw(callee, &callee_throws);
        // A bound method call: the receiver already fills the `self` slot,
        // so written arguments match against the remaining parameters.
        let params: Vec<baml_type::interned::InferFunctionParamTy> = params
            .iter()
            .skip(usize::from(bound_receiver))
            .cloned()
            .collect();
        let ret = ret.clone();
        let param_specs: Vec<crate::call_args::CallParamSpec<'_>> = params
            .iter()
            .map(|param| crate::call_args::CallParamSpec {
                name: param.name.as_ref(),
                mode: param.mode,
            })
            .collect();
        let match_result = crate::call_args::match_call_args(args, &param_specs);
        let is_lambda_arg =
            |arg: &baml_compiler2_ast::CallArg| matches!(body.exprs[arg.expr], Expr::Lambda(_));
        let source_callee = self.source_callee(callee);
        for pass in 0..2 {
            for (index, arg) in args.iter().enumerate() {
                if (pass == 0) == is_lambda_arg(arg) {
                    continue;
                }
                match match_result.matched[index] {
                    Some(param_index) => {
                        let expected = &params[param_index].ty;
                        let source = source_callee.and_then(|function| {
                            let index = param_index + usize::from(bound_receiver);
                            self.param_source(function, index, expected)
                        });
                        self.check_expr_written(body, arg.expr, expected, source);
                    }
                    None => {
                        // Extra argument: the arity diagnostic is S17's.
                        self.infer_expr(body, arg.expr, &Expectation::None);
                    }
                }
            }
        }
        {
            if !match_result.arity_issues.is_empty() {
                for issue in &match_result.arity_issues {
                    match issue {
                        crate::call_args::CallArgIssue::ArgCountMismatch { expected, got } => {
                            self.report(PendingDiag::ArgCountMismatch {
                                expr: call,
                                expected: *expected,
                                got: *got,
                            });
                        }
                        crate::call_args::CallArgIssue::MissingNamedArg { name } => {
                            self.report(PendingDiag::MissingNamedArg {
                                expr: call,
                                name: name.clone(),
                            });
                        }
                        _ => {}
                    }
                }
                // The arity report owns every class the parameters carry:
                // a slot only a missing argument would have determined is
                // its cascade, not a "cannot infer" of its own.
                for param in &params {
                    self.table.taint_vars_in(&param.ty);
                }
            }
            for issue in &match_result.form_issues {
                match issue {
                    crate::call_args::CallArgIssue::DuplicateNamedArg { expr, name, .. } => {
                        self.report(PendingDiag::DuplicateNamedArg {
                            expr: *expr,
                            name: name.clone(),
                        });
                    }
                    crate::call_args::CallArgIssue::PositionalAfterNamed { expr, .. } => {
                        self.report(PendingDiag::PositionalAfterNamed { expr: *expr });
                    }
                    crate::call_args::CallArgIssue::PositionalDefaultedArg {
                        expr, name, ..
                    } => {
                        self.report(PendingDiag::PositionalDefaultedArg {
                            expr: *expr,
                            name: name.clone(),
                        });
                    }
                    crate::call_args::CallArgIssue::UnknownNamedArg { name, .. } => {
                        self.report(PendingDiag::UnknownNamedArg {
                            expr: call,
                            name: name.clone(),
                        });
                    }
                    _ => {}
                }
            }
        }
        let slots = match_result.slots;
        let bindings: Vec<ParamBinding> = slots
            .iter()
            .enumerate()
            .filter_map(|(param_index, slot)| match slot {
                Some(arg) => Some(ParamBinding::Provided {
                    param_index,
                    arg: *arg,
                }),
                None => match &params[param_index] {
                    param if param.mode == baml_type::FunctionParamMode::Optional => param
                        .name
                        .clone()
                        .map(|param_name| ParamBinding::OmittedDefault {
                            param_index,
                            param_name,
                        }),
                    _ => None,
                },
            })
            .collect();
        let plan = self.result.call_plans.entry(call).or_default();
        plan.argument_layout =
            baml_type::CallLayout::from_modes(params.iter().map(|p| (p.name.clone(), p.mode)));
        plan.bindings = bindings;
        ret
    }

    /// The callee's (instantiated) function type, plus whether its first
    /// parameter is already bound to a receiver (`xs.push(1)` checks `1`
    /// against `item`, not `self`). Direct function references and
    /// type-qualified method paths instantiate here because their
    /// instantiation reads the CALL site's turbofish, which a bare value
    /// does not have; bound method callees resolve through
    /// `method_resolution`; everything else is whatever the expression
    /// infers to.
    fn infer_callee(&mut self, body: &ExprBody, call: ExprId, callee: ExprId) -> (Ty, bool) {
        // A FULLY-qualified direct call (`(Box as Sized).pick(a, b)`): the
        // call site supplies the turbofish, and `self` stays the written
        // first argument (no bound receiver), the UFCS shape.
        if let Expr::QualifiedPath { member, .. } = &body.exprs[callee] {
            let member = member.clone();
            let fn_ty =
                self.qualified_path_value(callee, &member, OwnArgs::Call(call), Some(callee));
            self.result.type_of_expr.insert(callee, fn_ty.clone());
            return (fn_ty, false);
        }
        // An INTERFACE-qualified direct call
        // (`IqDescribable.describe(t)`): turbofish-aware instantiation
        // with bounds registered - `Self`'s implements-bound becomes an
        // obligation the argument discharges.
        if let Expr::Path(segments) = &body.exprs[callee]
            && segments.len() >= 2
            && (!self.path_resolves_locally(callee)
                || self.qualified_path_root_is_top_level_let(segments))
        {
            let segments = segments.clone();
            let head = self.item_head(callee, &segments);
            let (prefix, member) = segments.split_at(segments.len() - 1);
            if let Some(fn_ty) = self.interface_static_value(
                head,
                prefix,
                &member[0],
                OwnArgs::Call(call),
                call,
                Some(callee),
            ) {
                self.result.type_of_expr.insert(callee, fn_ty.clone());
                return (fn_ty, false);
            }
        }
        // `default.m(..)` inside an `implements` block: delegation to
        // the interface's DEFAULT implementation - a scoped receiver
        // like `self`, resolved from the body owner, never the value
        // namespace. A local named `default` shadows it.
        if let Expr::Path(segments) = &body.exprs[callee]
            && let [root, member] = segments.segments()
            && root.as_str() == "default"
            && !self.path_resolves_locally(callee)
        {
            let member = member.clone();
            if let Some(interface_member) = self.default_member(&member) {
                let (ty, bound) = self.interface_member_callee(interface_member, call, true);
                self.result.type_of_expr.insert(callee, ty.clone());
                return (ty, bound);
            }
        }
        if let Expr::Path(segments) = &body.exprs[callee]
            && (!self.path_resolves_locally(callee)
                || self.qualified_path_root_is_top_level_let(segments))
            && let head = self.item_head(callee, segments)
            && !self.template_param_heads(head, segments)
        {
            // A type parameter or scoped `type` binding at the head shadows
            // every item, as in Rust: the path names no package's function,
            // so the head is read as a plain name below.
            let head = if self.scoped_type_param_heads(head, segments) {
                PathHead::Plain
            } else {
                head
            };
            // A path that names a function is a direct call.
            if let Some(ResolvedValue::Source(
                baml_compiler2_hir::contributions::Definition::Function(function),
            )) = self.lower.resolve_value(head, segments)
            {
                let signature = function_signature(self.db, function);
                let callee_name = baml_compiler2_hir::item_data::function_data(self.db, function)
                    .name
                    .clone();
                let instantiation = self.instantiation_args_at(
                    call,
                    &signature.generic_params,
                    Some(&callee_name),
                    crate::lower::TypePosition::Existential,
                );
                let instantiation = self.write_call_type_args(call, &instantiation, 0);
                self.register_callable_instantiation(
                    DeclRef::Source(function),
                    &instantiation,
                    call,
                );
                let fn_ty = instantiate_callable_signature(
                    self.db,
                    DeclRef::Source(function),
                    &instantiation,
                );
                self.result.type_of_expr.insert(callee, fn_ty.clone());
                self.write_member_resolution(
                    callee,
                    MemberResolution::Free {
                        func: DeclRef::Source(function),
                    },
                );
                return (fn_ty, false);
            }
            if let Some(ResolvedValue::External(function)) =
                self.lower.resolve_value(head, segments)
            {
                let callable = DeclRef::External(function);
                let row = extern_function_row(self.db, function);
                let instantiation = self.instantiation_args_at(
                    call,
                    &row.generic_params,
                    Some(&row.name),
                    crate::lower::TypePosition::Existential,
                );
                let instantiation = self.write_call_type_args(call, &instantiation, 0);
                self.register_callable_instantiation(callable, &instantiation, call);
                let fn_ty = instantiate_callable_signature(self.db, callable, &instantiation);
                self.result.type_of_expr.insert(callee, fn_ty.clone());
                self.write_member_resolution(callee, MemberResolution::Free { func: callable });
                return (fn_ty, false);
            }
            // A type-qualified method path (`Array.filled(3, 0)`,
            // `baml.Array.generate(...)`): statics call directly, and the
            // UFCS spelling of an instance method takes the receiver as
            // its written first argument - either way the declared
            // parameter list matches the written arguments (no bound
            // receiver). Class generics have no receiver to pin them, so
            // they instantiate fresh alongside the method's own.
            if segments.len() >= 2 {
                let (prefix, member) = segments.split_at(segments.len() - 1);
                if let Some(fn_ty) = self.class_static_value(
                    head,
                    prefix,
                    &member[0],
                    OwnArgs::Call(call),
                    call,
                    Some(callee),
                ) {
                    self.result.type_of_expr.insert(callee, fn_ty.clone());
                    return (fn_ty, false);
                }
            }
        }
        // A bound method callee, in either AST spelling: `expr.name(..)`
        // parses as MemberAccess, `local.name(..)` as a multi-segment Path
        // (the AST cannot split paths before name resolution).
        match &body.exprs[callee] {
            Expr::MemberAccess { base, member } => {
                let member = member.clone();
                // TYPE-qualified member spelling: when the receiver
                // carries written type args (`Box<int>.from_json(j)`),
                // lowering keeps the callee a MemberAccess and hoists
                // the `<int>` onto the CALL's type-arg channel
                // (BEP-039) - so this is the path ladder's static road
                // in member clothing. One ladder, two spellings.
                if let Expr::Path(segments) = &body.exprs[*base]
                    && !self.path_resolves_locally(*base)
                {
                    let base_expr = *base;
                    let segments = segments.clone();
                    let head = self.item_head(base_expr, &segments);
                    if let Some(fn_ty) = self.type_qualified_member_callee(
                        call, base_expr, head, &segments, &member, callee,
                    ) {
                        self.result.type_of_expr.insert(callee, fn_ty.clone());
                        return (fn_ty, false);
                    }
                }

                let receiver = self.infer_expr(body, *base, &Expectation::None);
                let (ty, bound, resolution) = self.member_callee(call, callee, &receiver, &member);
                self.result.type_of_expr.insert(callee, ty.clone());
                if let Some(resolution) = resolution {
                    self.write_member_resolution(callee, resolution);
                }
                return (ty, bound);
            }
            // `x?.method(..)`: the link peels the receiver's null (the
            // chain boundary re-unions it) and dispatches on the rest.
            Expr::OptionalMemberAccess { base, member } => {
                let member = member.clone();

                let receiver = self.infer_expr(body, *base, &Expectation::None);
                let nonnull = self.peel_chain_null(callee, &receiver);
                let (ty, bound, resolution) = self.member_callee(call, callee, &nonnull, &member);
                self.result.type_of_expr.insert(callee, ty.clone());
                if let Some(resolution) = resolution {
                    self.write_member_resolution(callee, resolution);
                }
                return (ty, bound);
            }
            Expr::Path(segments)
                if segments.len() >= 2
                    && (self.path_resolves_locally(callee)
                        || self
                            .template_param_heads(self.item_head(callee, segments), segments)) =>
            {
                let segments = segments.clone();
                let base_ty = if self.path_resolves_locally(callee) {
                    self.infer_path(callee)
                } else {
                    // Guard admitted a tagged-template body param root.
                    segments
                        .first()
                        .and_then(|root| self.template_param_ty(root))
                        .unwrap_or_else(Ty::error)
                };
                // Intermediate segments walk the ladder; the FINAL member
                // resolves as the callee, and its step completes the
                // recorded path.
                let (receiver, mut members) = self.walk_path_members(
                    callee,
                    base_ty.clone(),
                    &segments[1..segments.len() - 1],
                );
                let member = segments.last().expect("checked len");
                let (ty, bound, resolution) = self.member_callee(call, callee, &receiver, member);
                self.result.type_of_expr.insert(callee, ty.clone());
                members.push(ResolvedPathSegment {
                    ty: ty.clone(),
                    resolution,
                });
                self.write_resolved_path(callee, PathBase::Local, base_ty, members);
                return (ty, bound);
            }
            // A method called on a global (`G.m(..)`, `root.ns.G.field.m(..)`):
            // the same road as a local receiver, so the call site's turbofish
            // and arguments instantiate the method. Typing the callee as a
            // bound-method VALUE instead would demand a generic method be
            // specialized before the call could supply its type arguments.
            Expr::Path(segments) if segments.len() >= 2 => {
                let segments = segments.clone();
                let (receiver_segments, member) = segments.split_at(segments.len() - 1);
                let head = self.item_head(callee, &segments);
                if let Some((base, base_ty)) = self.value_base(head, receiver_segments) {
                    // A global whose type depends on itself is still recorded:
                    // the reference is an edge the initialization-order
                    // analysis must see.
                    let base_ty = base_ty.unwrap_or_else(Ty::error);
                    let (receiver, mut members) = self.walk_path_members(
                        callee,
                        base_ty.clone(),
                        &receiver_segments[base.written_segments()..],
                    );
                    let (ty, bound, resolution) =
                        self.member_callee(call, callee, &receiver, &member[0]);
                    self.result.type_of_expr.insert(callee, ty.clone());
                    members.push(ResolvedPathSegment {
                        ty: ty.clone(),
                        resolution,
                    });
                    self.write_resolved_path(callee, base, base_ty, members);
                    return (ty, bound);
                }
            }
            _ => {}
        }
        (self.infer_expr(body, callee, &Expectation::None), false)
    }

    /// `receiver.member` in callee position: a method (instantiated - the
    /// receiver pins the class generics, the call site's turbofish or
    /// fresh variables fill the method's own; bound iff it takes `self`),
    /// or a field holding a function value.
    fn member_callee(
        &mut self,
        call: ExprId,
        // The member-access expression itself - the E0121/E0122 anchor
        // (rustc anchors ambiguity at the method segment, not the whole
        // call with its arguments).
        member_expr: ExprId,
        receiver: &Ty,
        member: &baml_type::Name,
    ) -> (Ty, bool, Option<MemberResolution<'db, Ty>>) {
        let resolved = self.structurally_resolve(receiver);
        let candidate =
            crate::method_resolution::lookup_method(self.db, &self.facts, &resolved, member);
        if member.as_str().parse::<u32>().is_ok() {
            self.report(PendingDiag::FunctionFieldNeedsParens { expr: member_expr });
            return (Ty::error(), false, None);
        }
        // Callee position on a UNION: the member resolves through the
        // single interface every arm shares (TIR's rule - the union as
        // the intersection existential), `Self` bound to the union.
        if let InferTy::Union(union_members) = resolved.kind() {
            let union_members = union_members.to_vec();
            match crate::method_resolution::lookup_union_member(
                self.db,
                self.viewer(),
                &self.facts,
                &resolved,
                &union_members,
                member,
            ) {
                crate::method_resolution::UnionMemberLookup::Found(interface_member) => {
                    // A union receiver is ERASED: a `self`-less member has
                    // no value-derived dispatch key, exactly as through an
                    // existential — same rejection as the value road's.
                    if self.reject_selfless_instance_member(&interface_member, member, member_expr)
                    {
                        return (Ty::error(), false, None);
                    }
                    let resolution = self.declarer_resolution(
                        &interface_member.declarer,
                        member,
                        Receiver::Bound,
                    );
                    let (ty, bound) = self.interface_member_callee(interface_member, call, true);
                    return (ty, bound, resolution);
                }
                crate::method_resolution::UnionMemberLookup::AssociatedTypeConflict {
                    is_method,
                    types,
                } => {
                    if !self.suppressed(Suppress::MemberProbe) {
                        self.report(PendingDiag::UnionAssociatedTypeConflict {
                            expr: member_expr,
                            base: resolved.clone(),
                            member: member.clone(),
                            is_method,
                            types,
                        });
                    }
                    return (Ty::error(), false, None);
                }
                crate::method_resolution::UnionMemberLookup::Ambiguous { sources, is_field } => {
                    if !self.suppressed(Suppress::MemberProbe) {
                        self.report(PendingDiag::AmbiguousMember {
                            expr: member_expr,
                            base: resolved.clone(),
                            member: member.clone(),
                            sources,
                            is_field,
                            includes_inherent: false,
                        });
                    }
                    return (Ty::error(), false, None);
                }
                crate::method_resolution::UnionMemberLookup::SelfRestricted {
                    interface,
                    position,
                } => {
                    if !self.suppressed(Suppress::MemberProbe) {
                        self.report(PendingDiag::SelfRestrictedMember {
                            expr: member_expr,
                            interface,
                            member: member.clone(),
                            position,
                        });
                    }
                    return (Ty::error(), false, None);
                }
                crate::method_resolution::UnionMemberLookup::NoCommonInterface => {}
            }
        }
        // An own method does not arbitrate an interface clash: two
        // implemented interfaces declaring `member` still make the
        // unqualified access ambiguous (E0121), own method or not.
        if candidate.is_some()
            && let Some((sources, is_field, includes_inherent)) =
                crate::method_resolution::concrete_member_ambiguity(
                    self.db,
                    self.viewer(),
                    &self.facts,
                    &resolved,
                    member,
                )
        {
            if !self.suppressed(Suppress::MemberProbe) {
                self.report(PendingDiag::AmbiguousMember {
                    expr: member_expr,
                    base: resolved.clone(),
                    member: member.clone(),
                    sources,
                    is_field,
                    includes_inherent,
                });
            }
            return (Ty::error(), false, None);
        }
        let Some(candidate) = candidate else {
            // Interface members (I3): existential and bounded-var
            // receivers dispatch virtually; methods bind their receiver.
            // A receiver still CARRYING inference variables probes the
            // impls by unification instead (r-a's snapshot probe; the
            // ground registry fails safe on such types).
            match crate::method_resolution::lookup_interface_member(
                self.db,
                self.viewer(),
                &self.facts,
                &resolved,
                member,
            ) {
                crate::method_resolution::InterfaceMemberLookup::Found(interface_member) => {
                    if self.reject_selfless_instance_member(&interface_member, member, member_expr)
                    {
                        return (Ty::error(), false, None);
                    }
                    let resolution = self.declarer_resolution(
                        &interface_member.declarer,
                        member,
                        Receiver::Bound,
                    );
                    let (ty, bound) = self.interface_member_callee(interface_member, call, true);
                    return (ty, bound, resolution);
                }
                crate::method_resolution::InterfaceMemberLookup::Ambiguous {
                    sources,
                    is_field,
                } => {
                    if !self.suppressed(Suppress::MemberProbe) {
                        self.report(PendingDiag::AmbiguousMember {
                            expr: member_expr,
                            base: resolved.clone(),
                            member: member.clone(),
                            sources,
                            is_field,
                            includes_inherent: false,
                        });
                    }
                    return (Ty::error(), false, None);
                }
                crate::method_resolution::InterfaceMemberLookup::FieldRequiresProjection {
                    interface,
                } => {
                    if !self.suppressed(Suppress::MemberProbe) {
                        self.report(PendingDiag::FieldRequiresProjection {
                            expr: member_expr,
                            base: resolved.clone(),
                            member: member.clone(),
                            interface,
                        });
                    }
                    // Reported above: `Error` taints the expression so the
                    // missing view is not restated as a type mismatch.
                    return (Ty::error(), false, None);
                }
                crate::method_resolution::InterfaceMemberLookup::SelfRestricted {
                    interface,
                    position,
                } => {
                    if !self.suppressed(Suppress::MemberProbe) {
                        self.report(PendingDiag::SelfRestrictedMember {
                            expr: member_expr,
                            interface,
                            member: member.clone(),
                            position,
                        });
                    }
                    return (Ty::error(), false, None);
                }
                crate::method_resolution::InterfaceMemberLookup::NotFound => {}
            }
            // The var-carrying probe resolves through an impl candidate
            // whose block loc `ImplFacts` does not carry yet, so its
            // declarer would mislabel concrete dispatch as virtual -
            // no recorded entry rather than a wrong one (S16 follow-up:
            // thread the block loc through `ImplFacts`).
            if resolved.has_infer()
                && let Some(interface_member) = self.probe_impl_member(&resolved, member, call)
            {
                // This fallback intentionally omits recording a member resolution
                // (see above), so check the explicit-cleanup ban here before
                // returning `None`.
                if !self.suppressed(Suppress::MemberProbe)
                    && self
                        .declarer_resolution(&interface_member.declarer, member, Receiver::Bound)
                        .is_some_and(|res| is_cleanup_method_resolution(self.db, &res))
                {
                    self.report(PendingDiag::ExplicitCleanupCall { expr: member_expr });
                }
                let (ty, bound) = self.interface_member_callee(interface_member, call, true);
                return (ty, bound, None);
            }
            let (field, field_resolution) = self.with_suppressed(Suppress::MemberProbe, |this| {
                this.field_access_resolved(call, &resolved, member)
            });
            if matches!(
                field_resolution,
                Some(
                    MemberResolution::Field { .. } | MemberResolution::InterfaceVirtualField { .. }
                )
            ) {
                self.report(PendingDiag::FunctionFieldNeedsParens { expr: member_expr });
                return (Ty::error(), false, None);
            }
            // Every tier exhausted: the COMMITTED member failure reports
            // here (probes above stayed silent). A union base says "no
            // common interface" - each arm may well declare `member` via
            // different interfaces, so the bare "no member" would mislead.
            if field.has_error() && !self.suppressed(Suppress::MemberProbe) && !resolved.has_error()
            {
                if resolved.has_infer() {
                    // Not a cascade: nothing failed, the receiver is just
                    // not inferred yet. The call is already typed `Error`
                    // with no member recorded, so a later solve cannot
                    // repair it - report rather than reach lowering.
                    self.table.taint_vars_in(&resolved);
                    self.report(PendingDiag::ReceiverTypeMustBeKnown {
                        expr: member_expr,
                        member: member.clone(),
                    });
                } else if matches!(resolved.kind(), InferTy::Union(..)) {
                    self.report(PendingDiag::UnionNoCommonInterface {
                        expr: call,
                        base: resolved.clone(),
                        member: member.clone(),
                    });
                } else {
                    self.report(PendingDiag::UnresolvedMember {
                        expr: call,
                        base: resolved.clone(),
                        member: member.clone(),
                    });
                }
            }
            return (field, false, field_resolution);
        };
        let crate::method_resolution::MethodCandidate { method, class_args } = candidate;
        if self.reject_selfless_inherent_method(method, member, member_expr) {
            return (Ty::error(), false, None);
        }
        let own_params = callable_signature(self.db, method).generic_params.clone();
        let method_name = callable_display_name(self.db, method).clone();
        let class_count = class_args.len();
        let mut instantiation = class_args;
        let position = if self.is_reflect_package_function_lookup(method) {
            crate::lower::TypePosition::ExtractionContract
        } else {
            crate::lower::TypePosition::Existential
        };
        instantiation.extend(self.instantiation_args_at(
            call,
            &own_params,
            Some(&method_name),
            position,
        ));
        let instantiation = self.write_call_type_args(call, &instantiation, class_count);
        self.register_callable_instantiation(method, &instantiation, call);
        let fn_ty = instantiate_callable_signature(self.db, method, &instantiation);
        let bound = callable_takes_self(self.db, method);
        let resolution = MemberResolution::Method {
            callee: MethodCallee::Inherent(method),
            receiver: if bound {
                Receiver::Bound
            } else {
                Receiver::Unbound
            },
        };
        (fn_ty, bound, Some(resolution))
    }

    /// The `default` receiver's meaning inside an `implements` block:
    /// the block's target interface (its written args and associated
    /// bindings lowered in the owner's frame) plus the IMPLEMENTOR as
    /// `Self`, off the uniform [`impl_self_ty`](crate::lower::impl_self_ty)
    /// surface. `None` anywhere else; the caller falls back to ordinary
    /// resolution.
    fn default_receiver_target(&mut self) -> Option<(InferInterface, Ty)> {
        let function = self.owner_function()?;
        let target =
            baml_compiler2_hir::item_data::method_interface_target(self.db, function).as_ref()?;
        let target_ty = self.lower.lower_type_ref_at(
            &target.type_refs,
            target.target,
            crate::lower::TypePosition::ConstraintHead,
        );
        let target_interned = crate::impls::interned_ty(&crate::lower::reject_holes(&target_ty));
        let InferTy::Interface(name, args, pins) = target_interned.kind() else {
            return None;
        };
        let self_ty = match baml_compiler2_hir::item_data::method_owner(self.db, function) {
            Some(baml_compiler2_hir::item_data::MethodOwner::Impl(impl_loc)) => {
                crate::impls::interned_ty(&crate::lower::impl_self_ty(self.db, impl_loc))
            }
            // A recorded interface target pairs with an Impl owner —
            // class-owned methods never carry one, and interface default
            // bodies have no target.
            _ => return None,
        };
        Some((
            InferInterface::new(name.clone(), args.clone(), pins.clone()),
            self_ty,
        ))
    }

    /// `default.member` - delegation to the interface's DEFAULT
    /// implementation (Java's `I.super.m()`): resolved on the enclosing
    /// implements block's interface with `Self` = the implementor,
    /// restricted to DEFAULT-BODIED members (a required signature has
    /// no body to delegate to).
    fn default_member(
        &mut self,
        member: &baml_type::Name,
    ) -> Option<crate::method_resolution::InterfaceMember<'db>> {
        let (target, self_ty) = self.default_receiver_target()?;
        // BUG: only a SOURCE interface's default is reachable here. An impl
        // of a MOUNTED interface cannot delegate to that interface's default
        // body (`default.m()` reports E0003, unresolved name), although the
        // exported row carries the method and the runtime loader binds a
        // mounted default body (`DeclPath::InterfaceBody(BodyKey::Default)`
        // at the mount's dependency slot) — resolve the member from the row.
        let Some(baml_compiler2_hir::contributions::Definition::Interface(interface)) =
            self.facts.definition_of(&target.name)
        else {
            return None;
        };
        // The interface side must give the member MEANING: a declared
        // field (contract state, read through the interface view) or a
        // default-bodied method (delegation). Bodyless required methods
        // have nothing to delegate to.
        let data = baml_compiler2_hir::item_data::interface_data(self.db, interface);
        let provided = data.fields.iter().any(|field| field.name == *member)
            || data.methods.iter().any(|&method| {
                baml_compiler2_hir::item_data::function_has_body(self.db, method)
                    && baml_compiler2_hir::item_data::function_data(self.db, method).name == *member
            });
        if !provided {
            return None;
        }
        crate::method_resolution::member_on_interface(
            self.db,
            &self.facts,
            &target,
            &self_ty,
            member,
            false,
        )
    }

    /// An interface member in CALLEE position: a default method's OWN
    /// generics fill from the call site (turbofish or fresh vars) on
    /// top of the receiver-pinned interface prefix - the same
    /// owner-prefix + own-suffix instantiation the class-method path
    /// performs. Shared by the ground interface road and the probe.
    fn interface_member_callee(
        &mut self,
        interface_member: crate::method_resolution::InterfaceMember<'db>,
        call: ExprId,
        bind_self: bool,
    ) -> (Ty, bool) {
        if !interface_member.is_method {
            self.report(PendingDiag::FunctionFieldNeedsParens { expr: call });
            return (Ty::error(), false);
        }
        // A `self`-LESS method binds no receiver whatever the spelling: the
        // receiver named where to find the member, it is not an argument.
        let bound = interface_member.is_method
            && bind_self
            && self.interface_member_takes_self(&interface_member);
        if let Some(crate::method_resolution::PendingOwnGenerics {
            callable,
            prefix,
            arms,
        }) = interface_member.pending_own
        {
            let own_params = callable_signature(self.db, callable).generic_params.clone();
            let method_name = callable_display_name(self.db, callable).clone();
            let own_offset = prefix.len();
            let mut instantiation = prefix;
            instantiation.extend(self.instantiation_args_at(
                call,
                &own_params,
                Some(&method_name),
                crate::lower::TypePosition::Existential,
            ));
            let instantiation = self.write_call_type_args(call, &instantiation, own_offset);
            self.register_callable_instantiation(callable, &instantiation, call);
            return (
                crate::method_resolution::instantiate_member_signature(
                    self.db,
                    &self.facts,
                    callable,
                    &instantiation,
                    arms.as_deref(),
                ),
                bound,
            );
        }
        // A matched impl's method with no generics of its own still runs in
        // the impl's frame, and the plan carries every statically resolved
        // callee's whole frame: the impl's bindings are its owner prefix.
        if let crate::method_resolution::MemberDeclarer::ImplMethod {
            frame_type_args, ..
        } = &interface_member.declarer
        {
            let frame_type_args = frame_type_args.clone();
            self.write_call_type_args(call, &frame_type_args, frame_type_args.len());
        } else if matches!(
            &interface_member.declarer,
            crate::method_resolution::MemberDeclarer::VirtualMethod {
                method: DeclRef::External(_),
                ..
            }
        ) {
            // A served callee's call keeps a plan entry even without
            // instantiation data (MIR reads the entry's presence).
            self.result.call_plans.entry(call).or_default();
        }
        (interface_member.ty, bound)
    }

    /// Generic methods follow the same realization rule as free functions:
    /// a bare value needs either explicit type arguments or enough contextual
    /// function type information to determine them. Direct method calls do not
    /// reach this path (their call site owns inference), and `GenericApply`
    /// already carries an explicit specialization.
    fn report_unspecialized_generic_method_value(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        expected: &Expectation<'db>,
        inferred: &Ty,
    ) {
        if matches!(body.exprs[expr], Expr::GenericApply { .. }) {
            return;
        }
        let Some(resolution) = self.result.member_resolutions.get(&expr).cloned() else {
            return;
        };
        let reference = body.display_expr(expr);
        let had_context =
            expected.only_has_type().is_some() || self.suppressed(Suppress::OptionalCallee);
        let callable = match &resolution {
            MemberResolution::Method { callee, receiver } => callee
                .callable(self.db)
                .map(|func| (func, *receiver == Receiver::Bound)),
            MemberResolution::Field { .. }
            | MemberResolution::Variant { .. }
            | MemberResolution::Free { .. }
            | MemberResolution::InterfaceVirtualField { .. } => None,
        };
        let Some((method, receiver_is_bound)) = callable else {
            return;
        };
        let user_params = callable_user_generic_params(self.db, method);
        if user_params.is_empty() {
            return;
        }
        let generic_params = user_params
            .iter()
            .map(|(param, _)| param.name().clone())
            .collect();
        let specialization_example_is_safe =
            user_params.iter().all(|(_, bounds)| bounds.is_empty());
        let user_param_tys: Vec<baml_type::ParamTy> =
            user_params.into_iter().map(|(param, _)| param).collect();
        let signature = callable_signature(self.db, method);
        let throws = callable_throws_of(self.db, method);
        let has_phantom_param = user_param_tys
            .iter()
            .any(|param| !signature_mentions_param(signature, throws, param));
        let specialization_syntax_available = matches!(body.exprs[expr], Expr::Path(_));
        // The value's type, and its recorded instantiation of the user
        // parameters: a phantom parameter appears in no part of the type.
        let mut inference_evidence = vec![inferred.clone()];
        if let Some(plan) = self.result.call_plans.get(&expr) {
            inference_evidence.extend(
                user_param_tys
                    .iter()
                    .filter_map(|param| plan.type_args.get(param.index() as usize).cloned()),
            );
        }
        self.report(PendingDiag::GenericFunctionValueNotSpecialized {
            expr,
            name: callable_display_name(self.db, method).clone(),
            reference,
            inference_evidence,
            specialization_args: None,
            unconditional: !had_context || has_phantom_param,
            had_expected_type: had_context,
            generic_params,
            binding_name: initializer_binding_name(body, expr),
            function_shape: (!has_phantom_param)
                .then(|| {
                    generic_function_value_shape(
                        &self.viewpoint(),
                        self.db,
                        method,
                        &user_param_tys,
                        receiver_is_bound,
                        false,
                    )
                })
                .flatten(),
            annotation_ty: (specialization_example_is_safe && !has_phantom_param)
                .then(|| inferred.clone()),
            specialization_example_is_safe,
            specialization_syntax_available,
        });
    }

    /// The one home for value-position path typing (rust-analyzer's
    /// `infer/path.rs` shape): a local/parameter root followed by field
    /// accesses, or a package-level FUNCTION as a first-class value (`let c:
    /// (x: int) -> int throws never = inc;`), instantiated with fresh
    /// variables per generic param. A contextual function type may resolve
    /// those variables; without one, a generic function must be explicitly
    /// specialized before it can become a value.
    /// Constants and enum variants join as later slices land.
    fn resolve_value_path(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        segments: &[baml_type::Name],
        expected: &Expectation<'db>,
    ) -> Ty {
        let head = self.item_head(expr, segments);
        // A type parameter or scoped `type` binding at the head shadows
        // every item, as in Rust: the path names members of that type
        // variable, never a package's or namespace's items — so below, the
        // head is read as a plain name and no package lane answers.
        let lexical_head = self.scoped_type_param_heads(head, segments);
        let head = if lexical_head { PathHead::Plain } else { head };
        let top_level_let_qualified_item = self.qualified_path_root_is_top_level_let(segments)
            && matches!(
                self.lower.resolve_value(head, segments),
                Some(ResolvedValue::Source(Definition::Function(_)) | ResolvedValue::External(_))
            );
        if self.path_resolves_locally(expr) && !top_level_let_qualified_item {
            // The root resolves through the semantic index; the remaining
            // segments are member accesses (the AST cannot split `b.v` into
            // base+member before name resolution).
            let base_ty = self.infer_path(expr);
            let (ty, members) = self.walk_path_members(expr, base_ty.clone(), &segments[1..]);
            self.write_resolved_path(expr, PathBase::Local, base_ty, members);
            return ty;
        }
        // Tagged-template body params (`prompt`'s `role`/`ctx`): the
        // semantic index cannot register them (the tag is a cross-file
        // item), so they resolve here, shadowing package items exactly as
        // locals do, with the same root + member-access fold.
        if self.template_param_heads(head, segments)
            && let Some(base_ty) = segments
                .first()
                .and_then(|root| self.template_param_ty(root))
        {
            let (ty, members) = self.walk_path_members(expr, base_ty.clone(), &segments[1..]);
            self.write_resolved_path(expr, PathBase::Local, base_ty, members);
            return ty;
        }
        if let Some(ResolvedValue::Source(
            baml_compiler2_hir::contributions::Definition::Function(function),
        )) = self.lower.resolve_value(head, segments)
        {
            let had_context =
                expected.only_has_type().is_some() || self.suppressed(Suppress::OptionalCallee);
            let signature = function_signature(self.db, function);
            let instantiation: Vec<Ty> = signature
                .generic_params
                .iter()
                .map(|param| self.fresh_generic_arg(param))
                .collect();
            let data = baml_compiler2_hir::item_data::function_data(self.db, function);
            if data.generic_params.is_empty() {
                // Synthetic callback-effect parameters are inference-only;
                // they do not make an otherwise non-generic function value
                // require explicit specialization.
            } else {
                let user_params = function_user_generic_params(self.db, function, signature);
                let generic_params = user_params
                    .iter()
                    .map(|param| param.name().clone())
                    .collect();
                let specialization_example_is_safe = data
                    .generic_params
                    .iter()
                    .all(|param| param.bounds.is_empty());
                let has_phantom_param = user_params.iter().any(|param| {
                    !signature_mentions_param(
                        callable_signature(self.db, DeclRef::Source(function)),
                        &signature.throws,
                        param,
                    )
                });
                let inference_evidence = user_params
                    .iter()
                    .filter_map(|param| instantiation.get(param.index() as usize).cloned())
                    .collect();
                self.report(PendingDiag::GenericFunctionValueNotSpecialized {
                    expr,
                    name: data.name.clone(),
                    reference: segments
                        .iter()
                        .map(baml_type::Name::as_str)
                        .collect::<Vec<_>>()
                        .join("."),
                    inference_evidence,
                    specialization_args: Some(
                        user_params
                            .iter()
                            .filter_map(|param| instantiation.get(param.index() as usize).cloned())
                            .collect(),
                    ),
                    unconditional: !had_context,
                    had_expected_type: had_context,
                    generic_params,
                    binding_name: initializer_binding_name(body, expr),
                    function_shape: (!has_phantom_param)
                        .then(|| {
                            generic_function_value_shape(
                                &self.viewpoint(),
                                self.db,
                                DeclRef::Source(function),
                                user_params,
                                false,
                                false,
                            )
                        })
                        .flatten(),
                    annotation_ty: (specialization_example_is_safe && !has_phantom_param).then(
                        || {
                            instantiate_callable_signature(
                                self.db,
                                DeclRef::Source(function),
                                &instantiation,
                            )
                        },
                    ),
                    specialization_example_is_safe,
                    specialization_syntax_available: true,
                });
            }
            if !data.generic_params.is_empty() {
                // A function VALUE has no call site to seed its frame: the
                // instantiation inference settles rides with the value, and
                // its bounds are judged where the value is taken, as a
                // call's are at the call.
                self.write_call_type_args(expr, &instantiation, 0);
                self.register_callable_instantiation(
                    DeclRef::Source(function),
                    &instantiation,
                    expr,
                );
            }
            self.write_member_resolution(
                expr,
                MemberResolution::Free {
                    func: DeclRef::Source(function),
                },
            );
            return instantiate_callable_signature(
                self.db,
                DeclRef::Source(function),
                &instantiation,
            );
        }
        if let Some(ResolvedValue::External(function)) = self.lower.resolve_value(head, segments) {
            let had_context =
                expected.only_has_type().is_some() || self.suppressed(Suppress::OptionalCallee);
            let callable = DeclRef::External(function);
            let row = extern_function_row(self.db, function);
            let instantiation: Vec<Ty> = row
                .generic_params
                .iter()
                .map(|param| self.fresh_generic_arg(param))
                .collect();
            let user = callable_user_generic_params(self.db, callable);
            if !user.is_empty() {
                let user_params: Vec<_> = user.iter().map(|(param, _)| param.clone()).collect();
                let generic_params = user_params
                    .iter()
                    .map(|param| param.name().clone())
                    .collect();
                let specialization_example_is_safe =
                    user.iter().all(|(_, bounds)| bounds.is_empty());
                let shape_ty =
                    generic_function_value_ty(self.db, callable, &user_params, false, false);
                let has_phantom_param = user_params
                    .iter()
                    .any(|param| !ty_mentions_param(&shape_ty, param));
                let inference_evidence = user_params
                    .iter()
                    .filter_map(|param| instantiation.get(param.index() as usize).cloned())
                    .collect();
                self.report(PendingDiag::GenericFunctionValueNotSpecialized {
                    expr,
                    name: row.name.clone(),
                    reference: segments
                        .iter()
                        .map(baml_type::Name::as_str)
                        .collect::<Vec<_>>()
                        .join("."),
                    inference_evidence,
                    specialization_args: Some(
                        user_params
                            .iter()
                            .filter_map(|param| instantiation.get(param.index() as usize).cloned())
                            .collect(),
                    ),
                    unconditional: !had_context,
                    had_expected_type: had_context,
                    generic_params,
                    binding_name: initializer_binding_name(body, expr),
                    function_shape: (!has_phantom_param)
                        .then(|| {
                            self.viewpoint()
                                .source_text(&rendered_plain(&shape_ty))
                                .ok()
                        })
                        .flatten(),
                    annotation_ty: (specialization_example_is_safe && !has_phantom_param)
                        .then(|| instantiate_callable_signature(self.db, callable, &instantiation)),
                    specialization_example_is_safe,
                    specialization_syntax_available: true,
                });
            }
            if !user.is_empty() {
                // As for a source function value: the instantiation rides
                // with the value, and its bounds are judged here.
                self.write_call_type_args(expr, &instantiation, 0);
                self.register_callable_instantiation(callable, &instantiation, expr);
            }
            self.write_member_resolution(expr, MemberResolution::Free { func: callable });
            return instantiate_callable_signature(self.db, callable, &instantiation);
        }
        // An enum variant as a value (`Shape.Rectangle`) has the variant's
        // literal type, which the same path names as a type. A variant comes
        // before a method of the same name, as it does in a pattern and in a
        // path that goes on (`Shape.Rectangle.area()`).
        if let Some(ty) = self.enum_variant_value(head, segments, Some(expr)) {
            return ty;
        }
        // A type-qualified static as a VALUE (`let f = float.nan;`,
        // `Array.filled`): the same tier the call spellings use, with
        // the own suffix fresh (only a call site can spell turbofish).
        if segments.len() >= 2 {
            let (prefix, member) = segments.split_at(segments.len() - 1);
            if let Some(fn_ty) = self
                .interface_static_value(head, prefix, &member[0], OwnArgs::Fresh, expr, Some(expr))
                .or_else(|| {
                    self.class_static_value(
                        head,
                        prefix,
                        &member[0],
                        OwnArgs::Fresh,
                        expr,
                        Some(expr),
                    )
                })
            {
                return fn_ty;
            }
        }
        // `default.m` as a VALUE: the delegation target as a bound
        // method value (same scoped-receiver rule as the callee road).
        if let [root, member] = segments
            && root.as_str() == "default"
            && let Some(interface_member) = self.default_member(&member.clone())
        {
            return self.interface_member_value(interface_member, expr);
        }
        // Every reading of a type variable's members has declined above
        // (a static through its bound, `T.from_json`): the path names a
        // member the variable does not have — never the package item its
        // spelling would otherwise reach.
        if lexical_head
            && let [root, member, ..] = segments
            && let Some(param) = self
                .scoped_type_param(root)
                .or_else(|| self.lower.lexical_generic(root))
                .cloned()
        {
            self.report(PendingDiag::UnresolvedMember {
                expr,
                base: Ty::from_plain(&baml_type::Ty::TypeVar(param)),
                member: member.clone(),
            });
            return Ty::error();
        }
        // Members of a value that the leading segments name: an enum variant
        // (`Side.Left`), or a global variable, bare (`x`) in its own namespace
        // or qualified from a package head (`root.ns.x`, `dep.x`) anywhere
        // else. Every reading of the whole path runs first (functions, exported
        // values, variants, statics, `default.m`), so a global named like a
        // type never captures its statics: `float.nan` stays the static. A
        // global named like a package is an item of its namespace, and `head`
        // already reads `reflect.x` as that item there, as for any item (#4543).
        if let Some((base, base_ty)) = self.value_base(head, segments) {
            let Some(base_ty) = base_ty else {
                // Recorded without its members: a reference whose type is
                // cyclic is still an edge the initialization-order analysis
                // must see.
                self.write_resolved_path(expr, base, Ty::error(), Vec::new());
                return Ty::error();
            };
            let (ty, members) =
                self.walk_path_members(expr, base_ty.clone(), &segments[base.written_segments()..]);
            self.write_resolved_path(expr, base, base_ty, members);
            return ty;
        }
        // A name that RESOLVES to a definition kind this road doesn't
        // type (a global whose initializer is missing or untyped) is not
        // unresolved - it stays the silent sentinel it always was.
        if self.lower.resolve_value(head, segments).is_none() {
            // When a proper prefix resolves (`baml.media.Image.missing`
            // has the valid type `baml.media.Image`), the segment AFTER
            // the longest valid prefix is what failed - report it alone,
            // not the whole dotted path (TIR's first-invalid-segment
            // rule). A path with no valid prefix reports in full.
            let failed = (1..segments.len()).rev().find_map(|cut| {
                let prefix = &segments[..cut];
                (self.lower.resolve_type_definition(head, prefix).is_some()
                    || self
                        .lower
                        .resolve_exported_type_definition(head, prefix)
                        .is_some()
                    || self.lower.resolve_value(head, prefix).is_some())
                .then(|| segments[cut].clone())
            });
            // A served dependency answers from its interface alone
            // (`LowerCtx::resolve_value`), and that interface cannot tell a
            // declaration it does not carry from a misspelling — so a path
            // into a served package that names nothing reports exactly as
            // the source lane reports it, never under a lane-dependent code.
            // (A dedicated "declared but not exported" report needs the
            // interface to carry those names.)
            // The whole path names nothing: when it is a path this package
            // would spell `root.…`, say so.
            let suggestions = match &failed {
                Some(_) => Box::default(),
                None => self.lower.value_suggestions(segments),
            };
            let name = failed.unwrap_or_else(|| dotted(segments));
            if let Some(package) = self.lower.package_shadowed_by_item(head, segments) {
                self.report(PendingDiag::ItemShadowsPackage {
                    expr,
                    name: package,
                });
            }
            if let Some(shorthand_name) = self.property_shorthand_values.get(&expr).cloned() {
                let locals = self.local_binding_names_at(expr);
                let suggestions =
                    crate::diagnostics::similar_name_suggestions(&shorthand_name, locals.iter());
                self.report(PendingDiag::UnresolvedShorthand {
                    expr,
                    name: shorthand_name,
                    suggestions,
                });
            } else {
                self.report(PendingDiag::UnresolvedName {
                    expr,
                    name,
                    suggestions,
                });
            }
        }
        Ty::error()
    }

    /// The own-generic slots of a member spelled at `anchor`: written at a
    /// call site, or fresh for a value reference. A fresh slot nothing
    /// solves is E0002 at the anchor - this lane is reachable from a CALL
    /// too, since a consumed type-arg channel (`Bin<int>.pick()`, and
    /// equally the turbofish `Bin.pick<int>()`, which the channel cannot
    /// distinguish from it) hands the written args to the CLASS frame and
    /// leaves the member's own generics with no written source at all.
    fn own_instantiation_with_bounds(
        &mut self,
        own: OwnArgs,
        params: &[baml_type::ParamTy],
        callee: &baml_type::Name,
        anchor: ExprId,
        position: crate::lower::TypePosition,
    ) -> Vec<Ty> {
        match own {
            OwnArgs::Call(call) => {
                self.instantiation_args_at_offset(call, 0, params, Some(callee), position)
            }
            OwnArgs::CallSkip(call, skip) => {
                self.instantiation_args_at_offset(call, skip, params, Some(callee), position)
            }
            OwnArgs::Fresh => params
                .iter()
                .map(|param| self.fresh_required_arg(param, anchor))
                .collect(),
        }
    }

    /// TIER: an ITEM PROJECTION - the `(Self type, interface, item)` triple,
    /// with either half optionally left to inference. The spellings differ
    /// only in which halves are written:
    ///
    /// | spelling            | `qself`  | `qualifier` |
    /// |---------------------|----------|-------------|
    /// | `Interface.item`    | inferred | written     |
    /// | `(Base as I).item`  | written  | written     |
    ///
    /// `Self` is slot 0 of an interface method's generic frame
    /// (`lower::interface_frame`). A written `qself` PINS it; an inferred one
    /// leaves a fresh variable whose implements-bound rides along through
    /// `function_generic_bounds` and is discharged by the call's arguments.
    /// That one slot is the entire difference between the spellings - which
    /// is why they are one tier and not two.
    ///
    /// A turbofish binds the slots AFTER `Self`: the method's own generics
    /// and the interface's, never `Self` itself, which has its own written
    /// position in the qualified spelling and is inferred in the other.
    ///
    /// The receiver is never bound: `self` stays the written first argument,
    /// the UFCS shape `Type.method(recv, ..)` already uses.
    fn item_projection_value(
        &mut self,
        interface: InterfaceRef<'db>,
        written: Option<&WrittenQualifier>,
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        let qself = written.and_then(|written| written.qself.as_ref());
        // The interface's own declaration of `member` (required and default
        // alike), its frame, the interface's declared generic count, and the
        // interface's head, wherever the interface is declared. The frame is
        // `[Self] ++ interface generics ++ the method's own generics`
        // (`lower::interface_frame`) in both lanes: an exported row's own
        // generics keep their frame indices and its owner frame is the
        // interface's (`extern_owner_generics`).
        let (method, frame, pinned, iface_qtn): (
            FunctionRef<'db>,
            std::borrow::Cow<'db, [baml_type::ParamTy]>,
            usize,
            baml_type::DeclName,
        ) = match interface {
            DeclRef::Source(interface) => {
                let method = self.interface_method_loc(interface, member)?;
                (
                    DeclRef::Source(method),
                    std::borrow::Cow::Borrowed(
                        function_signature(self.db, method)
                            .generic_params
                            .as_slice(),
                    ),
                    baml_compiler2_hir::item_data::interface_data(self.db, interface)
                        .generic_params
                        .len(),
                    crate::interfaces::interface_loc_qtn(self.db, interface).unwrap_or_else(|| {
                        unreachable!("a resolved interface item has a source QTN")
                    }),
                )
            }
            DeclRef::External(interface) => {
                let method = extern_interface_method(self.db, interface.head(self.db), member)?;
                (
                    DeclRef::External(method),
                    callable_generic_frame(self.db, DeclRef::External(method)).params,
                    crate::extern_loc::extern_interface_row(self.db, interface)
                        .generic_params
                        .len(),
                    interface.head(self.db).clone(),
                )
            }
        };
        let Some((self_param, after_self)) = frame.split_first() else {
            unreachable!("an interface method's generic frame always opens with `Self`")
        };
        debug_assert_eq!(
            self_param.name().as_str(),
            "Self",
            "interface method frame must open with the `Self` slot"
        );

        // A written qualifier realizes the interface generics group and it
        // is PINNED from it: `Conv<int>` and `Conv<string>` are different
        // interfaces a type may implement both of, so leaving their slots to
        // inference would let two calls in one body unify against the same
        // hole. Associated types are not slots - signature references to
        // them are projections over `Self`, reduced once `Self` is known.
        // The frame appends the method's own generics after the two groups,
        // so it is always at least this long.
        debug_assert!(
            pinned <= after_self.len(),
            "interface method frame is shorter than the interface it was built from"
        );
        // The clamp is an explicitly-marked release-mode net for that
        // invariant, never a resolution strategy: `debug_assert` above fails
        // the tests if it is ever load-bearing.
        let (frame_params, own_params) = after_self.split_at(pinned.min(after_self.len()));

        let mut instantiation = Vec::with_capacity(frame.len());
        let self_slot = match qself {
            Some(written) => written.clone(),
            None => self.fresh_required_arg(self_param, anchor),
        };
        // Guards on the `Self` slot, deferred until inference resolves it
        // (the inferred spelling only pins `Self` through the arguments):
        // an ERASED `Self` — an interface-existential or a union — is
        // admitted only where the one-`Self` rule lets the call dispatch on
        // it (`callable_self_dispatch`): the one required `Self`-typed
        // parameter, wherever it is declared, from whose runtime type the VM
        // derives `Self`. The receiver is not special here — `self` is just
        // such a parameter. An UNRESOLVED `Self` is a hard error: rustc's
        // E0790, whose fix is the fully-qualified spelling.
        let dispatch = crate::callable::callable_self_dispatch(self.db, method);
        let iface_ref = InferInterface::new(
            iface_qtn.clone(),
            // The WRITTEN/alias-carried arguments: `Conv<int>` and `Conv<string>`
            // are different interfaces, so a message naming a bare `Conv` would
            // not say which one the reference meant. Empty for the inferred
            // spelling, which wrote none. Associated types stay empty — they
            // are determined rather than written, and naming them would
            // over-specify the message.
            written.map_or_else(Box::default, |written| {
                written.generics.iter().cloned().collect()
            }),
            Box::new([]),
        );
        self.report(PendingDiag::ItemProjectionSelfSlot {
            expr: anchor,
            var: self_slot.clone(),
            interface: iface_ref,
            member: member.clone(),
            dispatch,
            value_position: matches!(own, OwnArgs::Fresh),
        });
        instantiation.push(self_slot);
        for (index, param) in frame_params.iter().enumerate() {
            // Realized generics first (from a written qualifier or an interface
            // alias); an unrealized slot (the bare `Interface.item` spelling,
            // which has no subject to realize against) stays a fresh variable
            // the call's arguments solve.
            // The pinned group IS the declared generics — associated types
            // are not frame slots, so the index maps 1:1; a realization that
            // comes up short leaves the slot fresh.
            let realized_arg = written.and_then(|written| written.generics.get(index).cloned());
            instantiation.push(match realized_arg {
                Some(arg) => arg,
                None => self.fresh_required_arg(param, anchor),
            });
        }
        // The slot's interface at the frame's generics group (`Self` is slot 0).
        let view = InferInterface::new(iface_qtn.clone(), instantiation[1..].into(), Box::new([]))
            .existential();
        let own_args = self.own_instantiation_with_bounds(
            own,
            own_params,
            member,
            anchor,
            crate::lower::TypePosition::Existential,
        );
        instantiation.extend(own_args);
        if let Some((call, skip)) = own.call_with_skip() {
            instantiation = self.write_call_type_args_with_skip(call, &instantiation, 0, skip);
        } else {
            // A VALUE reference has no call site, but MIR still needs the
            // (eventually solved) frame to resolve the callable — record
            // it as a plan keyed by the reference expression itself, the
            // same channel a call's instantiation rides. Writeback
            // grounds it once inference finishes.
            let plan = self.result.call_plans.entry(anchor).or_default();
            plan.type_args.clone_from(&instantiation);
            plan.own_offset = 0;
        }
        let self_pins = written
            .filter(|written| !written.associated_types.is_empty())
            .map(|written| (&iface_qtn, written.associated_types.as_slice()));
        self.register_callable_instantiation_with_self_pins(
            method,
            &instantiation,
            anchor,
            self_pins,
        );
        if let Some(record_at) = record_at {
            // The slot is what is statically known - interface plus member -
            // recorded for default and required methods alike, and UNBOUND:
            // every spelling of this tier is type-rooted, so `self` (when the
            // method takes one) is the written first argument. Resolving the
            // slot to a concrete impl is downstream's job: the VM keys on the
            // receiver's runtime type and caches the target. A written `Self`
            // narrows WHICH interface slot, never who answers it.
            self.write_member_resolution(
                record_at,
                MemberResolution::Method {
                    callee: MethodCallee::Virtual {
                        interface,
                        view,
                        method: member.clone(),
                    },
                    receiver: Receiver::Unbound,
                },
            );
        }
        Some(instantiate_callable_signature(
            self.db,
            method,
            &instantiation,
        ))
    }

    /// The `(Base as I).item` spelling: both halves written. Validates them
    /// and hands the same tier its pinned `Self`.
    ///
    /// This is the only spelling that reaches two otherwise-unreachable
    /// members - one declared by several implemented interfaces (the bare
    /// `base.item` is E0121-ambiguous), and one whose `Self` appears in a
    /// parameter (the existential `base.upcast<I>().item` is object-safety
    /// rejected, and a written `Self` removes the need for a receiver).
    fn qualified_path_value(
        &mut self,
        expr: ExprId,
        member: &baml_type::Name,
        own: OwnArgs,
        record_at: Option<ExprId>,
    ) -> Ty {
        let Some(anchors) = self.type_refs.qualified_path_anchors.get(&expr).copied() else {
            // The parser builds this node only with both halves present, so a
            // missing anchor is a malformed body, already reported upstream.
            return Ty::error();
        };
        let member = member.clone();

        let lower = |this: &mut Self, type_ref, position| {
            let (ty, diagnostics) =
                this.lower_body_type_ref_at(type_ref, position, crate::lower::HolePolicy::Allowed);
            this.queue_body_lowering_diagnostics(diagnostics);
            this.check_body_type_ref_wf(type_ref, &ty);
            this.reject_expr_position_holes(&ty, expr)
        };
        let qself = lower(self, anchors.qself, crate::lower::TypePosition::Existential);
        // The qualifier is a CONSTRAINT HEAD, not an existential: its
        // associated types are determined by `Self` and need not be written,
        // exactly as in a bound (`T extends I`). The existential position's
        // pin-them-all demand would reject `(int as I)` for any interface
        // with an associated type.
        let interface = lower(
            self,
            anchors.interface,
            crate::lower::TypePosition::ConstraintHead,
        );
        if qself.has_error() || interface.has_error() {
            return Ty::error();
        }
        // The interface-view gate is a STRUCTURE demand, as it is for
        // `.upcast<I>()`: an alias naming an interface answers as the interface.
        let interface = self.expand_alias_ty(&interface);
        let Some(qualifier) = InferInterface::of_ty(&interface) else {
            self.report(PendingDiag::QualifierNotInterface {
                expr,
                target: interface,
            });
            return Ty::error();
        };
        let qself = self.structurally_resolve(&qself);
        // Determination runs the impl matcher and the canonical algebra,
        // neither of which admits an unresolved inference variable. Both
        // halves are WRITTEN types, ground at lowering — the only way a
        // variable survives to here is a written hole (`(Wrapper<_> as I).m`)
        // that `reject_expr_position_holes` already reported and replaced with
        // a fresh var. So this bail never introduces a silent `Ty::error()`:
        // the diagnostic invariant is upheld by construction, and the assert
        // pins that reading.
        if qself.has_infer() || interface.has_infer() {
            debug_assert!(
                self.journals.pending_diags.iter().any(
                    |diag| matches!(diag, PendingDiag::ExprPositionHole { expr: at } if *at == expr)
                ),
                "an inference variable in a written qualifier must come from a reported hole"
            );
            return Ty::error();
        }

        // Which half is at fault, from the SHARED determination road: the
        // qualifier must be an interface `qself` implements, and it must
        // declare `member` DIRECTLY (`requires` is a bound, not inheritance).
        // Written generic arguments are load-bearing here - `Bar<int>` and
        // `Bar<string>` are different interfaces and a type may implement
        // both - while associated types need not be written, being uniquely
        // determined once `Self` is known.
        let qself_plain = self.materialize_ty(&qself);
        let interface_plain = self.materialize_ty(&interface);
        let (determination, diagnostics) = crate::interfaces::determine_member_interface_with_facts(
            self.db,
            self.viewer(),
            &self.facts,
            &qself_plain,
            Some(interface_plain),
            &member,
            crate::interfaces::MemberNamespace::Value,
        );
        for error in diagnostics {
            self.report(PendingDiag::AnnotWf {
                type_ref: anchors.interface,
                error,
            });
        }
        let unresolved_member = |this: &mut Self| {
            if !this.suppressed(Suppress::MemberProbe) {
                this.report(PendingDiag::UnresolvedMember {
                    expr,
                    base: interface.clone(),
                    member: member.clone(),
                });
            }
            Ty::error()
        };
        let realized = match determination {
            crate::interfaces::Determination::Determined(realized) => realized,
            crate::interfaces::Determination::SubjectDoesNotImplementQualifier { .. } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::DoesNotImplement {
                        expr,
                        value: qself,
                        interface,
                        required_for: Vec::new(),
                    });
                }
                return Ty::error();
            }
            crate::interfaces::Determination::Undeclared { .. }
            | crate::interfaces::Determination::Ambiguous(_)
            | crate::interfaces::Determination::InvalidBase => return unresolved_member(self),
            // An already-poisoned input was reported where it was lowered.
            crate::interfaces::Determination::Poisoned => return Ty::error(),
        };

        // Determination proved the member exists in the VALUE namespace, so
        // a miss below it is a FIELD, which has no static spelling - reading
        // one needs a receiver to read it from.
        let Some(interface) = self.interface_ref_for(&qualifier.name) else {
            return unresolved_member(self);
        };
        self.item_projection_value(
            interface,
            Some(&WrittenQualifier {
                qself: Some(qself),
                generics: realized.generics.iter().map(Ty::from_plain).collect(),
                associated_types: Vec::new(),
            }),
            &member,
            own,
            expr,
            record_at,
        )
        .unwrap_or_else(|| unresolved_member(self))
    }

    /// The interface a qualified type name denotes, wherever it is declared.
    fn interface_ref_for(&self, qtn: &baml_type::DeclName) -> Option<InterfaceRef<'db>> {
        match self.facts.definition_of(qtn) {
            Some(baml_compiler2_hir::contributions::Definition::Interface(loc)) => {
                Some(DeclRef::Source(loc))
            }
            Some(_) => None,
            None => crate::extern_loc::mounted_interface_loc(self.db, qtn).map(DeclRef::External),
        }
    }

    /// The interface's method item named `member`. Required and default
    /// methods alike - they are one item kind.
    fn interface_method_loc(
        &self,
        interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
        member: &baml_type::Name,
    ) -> Option<baml_compiler2_hir::loc::FunctionLoc<'db>> {
        baml_compiler2_hir::item_data::interface_data(self.db, interface)
            .methods
            .iter()
            .copied()
            .find(|&method| {
                baml_compiler2_hir::item_data::function_data(self.db, method).name == *member
            })
    }

    /// The `Interface.item` spelling: the interface is written, `Self` is
    /// inferred from the call's arguments. Bounds register at the
    /// instantiation, whatever the spelling.
    fn interface_static_value(
        &mut self,
        head: PathHead,
        prefix: &[baml_type::Name],
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        let (interface, pinned, consumed) =
            self.interface_static_method(head, prefix, member, own, anchor)?;
        let own = match (own, consumed) {
            (OwnArgs::Call(call), skip) if skip > 0 => OwnArgs::CallSkip(call, skip),
            (own, _) => own,
        };
        self.item_projection_value(interface, pinned.as_ref(), member, own, anchor, record_at)
    }

    /// TIER: a class-qualified static (`Array.filled`, `float.nan`,
    /// alias and keyword qualifiers included). The class prefix takes
    /// the qualifier's pinned args when it carries them (an alias
    /// expansion), else fresh vars; the own suffix follows `own`.
    /// `record_at` keys the recorded resolution (the callee expression
    /// for calls; recording lives here because the tier is where the
    /// method is known - r-a's path inference records its resolutions
    /// the same way, deep in the resolving fn).
    fn class_static_value(
        &mut self,
        head: PathHead,
        prefix: &[baml_type::Name],
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        // The qualifier is resolved ONCE, to the class it denotes wherever
        // that class is declared; each tier below then reads that class.
        let Some((class, pinned, consumed)) = self.static_class_for(head, prefix, own, anchor)
        else {
            let written = self.lower_scoped_type_path(head, prefix);
            if written.contains_error() {
                return None;
            }
            let target = crate::impls::interned_ty(&crate::lower::reject_holes(&written));
            return self.impl_static_value(target, member, own, anchor, record_at);
        };
        let own = match (own, consumed) {
            (OwnArgs::Call(call), skip) if skip > 0 => OwnArgs::CallSkip(call, skip),
            (own, _) => own,
        };
        // When a single-segment compiler alias (`set`) is shadowed by a
        // top-level value binding (`const set: int[] = [1]`), static
        // constructors (`set.from(...)`, `set.new()`) still resolve to the
        // alias class, while instance methods (`set.length()`) fall through
        // to the global receiver instead of being hijacked as UFCS calls.
        let static_only = matches!(
            prefix,
            [single] if baml_type::compiler_aliases::by_spelling(single.as_str()).is_some()
        ) && self.lower.resolve_type(head, prefix).is_none()
            && self.lower.resolve_value(head, prefix).is_some();
        if static_only && self.class_method_takes_self(class, member) {
            return None;
        }
        let inherent = match class {
            DeclRef::Source(class) => self.source_class_static_value(
                class,
                pinned.clone(),
                member,
                own,
                anchor,
                record_at,
            ),
            DeclRef::External(class) => self.extern_class_static_value(
                class,
                pinned.clone(),
                member,
                own,
                anchor,
                record_at,
            ),
        };
        if inherent.is_some() {
            return inherent;
        }
        if static_only {
            return None;
        }
        // TIER: a type-qualified implements-block member on a class, wherever
        // it is declared - the bare spelling of the `(C as I).item` projection
        // with the interface INFERRED.
        self.class_impl_static_value(class, pinned, member, own, anchor, record_at)
    }

    /// Whether inherent method `member` on `class` takes a `self` receiver.
    fn class_method_takes_self(&self, class: ClassRef<'db>, member: &baml_type::Name) -> bool {
        match class {
            DeclRef::Source(class) => baml_compiler2_hir::item_data::class_data(self.db, class)
                .methods
                .iter()
                .copied()
                .find(|&method| {
                    baml_compiler2_hir::item_data::function_data(self.db, method).name == *member
                })
                .is_some_and(|method| {
                    function_signature(self.db, method)
                        .params
                        .first()
                        .is_some_and(|p| p.name.as_str() == "self")
                }),
            DeclRef::External(class) => extern_class_method(self.db, class.head(self.db), member)
                .is_some_and(|method| {
                    extern_function_row(self.db, method)
                        .params
                        .first()
                        .is_some_and(|p| p.name.as_deref() == Some("self"))
                }),
        }
    }

    /// The inherent tier of [`Self::class_static_value`] for a class served
    /// from its package's interface: the method's exported row.
    fn extern_class_static_value(
        &mut self,
        class: crate::extern_loc::ExternClassLoc<'db>,
        pinned: Option<Vec<Ty>>,
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        let method = extern_class_method(self.db, class.head(self.db), member)?;
        let callable = DeclRef::External(method);
        let row = extern_function_row(self.db, method);
        let frame = callable_generic_frame(self.db, callable).params;
        let position = if self.is_reflect_package_function_lookup(callable) {
            crate::lower::TypePosition::ExtractionContract
        } else {
            crate::lower::TypePosition::Existential
        };
        let (instantiation, own_offset) = match (own, pinned) {
            (OwnArgs::Call(call), Some(owner_args)) => {
                let own_args = self.instantiation_args_at_offset(
                    call,
                    0,
                    &row.generic_params,
                    Some(member),
                    position,
                );
                let own_offset = owner_args.len();
                let mut instantiation = owner_args;
                instantiation.extend(own_args);
                (instantiation, own_offset)
            }
            (OwnArgs::CallSkip(call, skip), Some(owner_args)) => {
                let own_args = self.instantiation_args_at_offset(
                    call,
                    skip,
                    &row.generic_params,
                    Some(member),
                    position,
                );
                let own_offset = owner_args.len();
                let mut instantiation = owner_args;
                instantiation.extend(own_args);
                (instantiation, own_offset)
            }
            (OwnArgs::Call(call), None) => {
                let instantiation =
                    self.instantiation_args_at(call, &frame, Some(member), position);
                (instantiation, 0)
            }
            (OwnArgs::CallSkip(call, skip), None) => {
                let instantiation =
                    self.instantiation_args_at_offset(call, skip, &frame, Some(member), position);
                (instantiation, 0)
            }
            (OwnArgs::Fresh, Some(mut owner_args)) => {
                owner_args.extend(
                    row.generic_params
                        .iter()
                        .map(|param| self.fresh_required_arg(param, anchor)),
                );
                let offset = owner_args.len() - row.generic_params.len();
                (owner_args, offset)
            }
            (OwnArgs::Fresh, None) => (
                frame
                    .iter()
                    .map(|param| self.fresh_required_arg(param, anchor))
                    .collect(),
                0,
            ),
        };
        let instantiation = if let Some((call, skip)) = own.call_with_skip() {
            let instantiation =
                self.write_call_type_args_with_skip(call, &instantiation, own_offset, skip);
            self.register_callable_instantiation(callable, &instantiation, anchor);
            instantiation
        } else {
            if !instantiation.is_empty() {
                // As for a source static method value: the whole frame
                // rides with the value.
                self.write_call_type_args(anchor, &instantiation, 0);
            }
            instantiation
        };
        if let Some(record_at) = record_at {
            self.write_member_resolution(
                record_at,
                MemberResolution::Method {
                    callee: MethodCallee::Inherent(callable),
                    receiver: Receiver::Unbound,
                },
            );
        }
        Some(instantiate_callable_signature(
            self.db,
            callable,
            &instantiation,
        ))
    }

    /// The impl tier of [`Self::class_static_value`]: `C.item` /
    /// `C<args>.item` where `item` lives in an implements block (in-class or
    /// free alike - the block spelling is metadata, not semantics). Mirrors
    /// [`Self::qualified_path_value`] with the qualifier inferred: the
    /// determination must be UNIQUE - two declaring interfaces need the
    /// `(C as I).item` spelling (E0121's rule) - and the resolved member
    /// types exactly as the qualified spelling would, so self-less statics
    /// dispatch type-keyed and UFCS methods keep `self` as the written
    /// first argument.
    ///
    /// The receiver must be GROUND before determination runs (the impl
    /// matcher admits no inference variables), so the class arguments come
    /// only from the spelling: an alias expansion's pinned args, the hoisted
    /// receiver args (`Bin<int>.build(2)` - BEP-039 moves `<int>` onto the
    /// call channel), or an empty frame. A generic class with no written
    /// arguments does not reach this tier - which interface declares the
    /// member could depend on the very arguments inference has not solved.
    fn class_impl_static_value(
        &mut self,
        class: ClassRef<'db>,
        pinned: Option<Vec<Ty>>,
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        let frame = self.class_ref_generic_frame(class);
        // The class arguments and whether the call's written type-arg channel
        // was consumed for them (the hoisted-receiver-args spelling).
        let (args, channel_consumed) = match pinned {
            Some(args) => (args, false),
            None if frame.is_empty() => (Vec::new(), false),
            None => {
                let OwnArgs::Call(call) = own else {
                    return None;
                };
                let written = self.type_refs.expr_type_args.get(&call)?.clone();
                // The whole prefix must be written and static: a partial or
                // runtime instantiation cannot ground the receiver here.
                if written.len() != frame.len() {
                    return None;
                }
                // Lowered WITHOUT call-plan slot recording: these args live
                // inside the `Self` template, and the interface-item road
                // reads recorded slots as the method's OWN suffix.
                let args: Vec<Ty> = written
                    .iter()
                    .map(|type_ref| {
                        let (lowered, diagnostics) = self.lower_body_type_ref_at(
                            *type_ref,
                            crate::lower::TypePosition::Existential,
                            crate::lower::HolePolicy::Allowed,
                        );
                        self.queue_body_lowering_diagnostics(diagnostics);
                        self.check_body_type_ref_wf(*type_ref, &lowered);
                        self.reject_expr_position_holes(&lowered, anchor)
                    })
                    .collect();
                (args, true)
            }
        };
        let qself = crate::lower::class_ty(self.lang(), self.class_ref_name(class), args);
        let own = if channel_consumed {
            OwnArgs::Fresh
        } else {
            own
        };
        self.impl_static_value(qself, member, own, anchor, record_at)
    }

    fn impl_static_value(
        &mut self,
        qself: Ty,
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        if qself.has_infer() || qself.has_error() {
            return None;
        }
        // In an expression `Side.Left` is a value, so a member after it is the
        // value's. A variant's type has no statics of its own.
        if matches!(qself.kind(), InferTy::EnumVariant(..)) {
            return None;
        }
        let (determination, _) = crate::interfaces::determine_member_interface_with_facts(
            self.db,
            self.viewer(),
            &self.facts,
            &rendered_plain(&qself),
            None,
            member,
            crate::interfaces::MemberNamespace::Value,
        );
        let realized = match determination {
            crate::interfaces::Determination::Determined(realized) => realized,
            crate::interfaces::Determination::Ambiguous(candidates) => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::AmbiguousMember {
                        expr: anchor,
                        base: qself,
                        member: member.clone(),
                        sources: candidates
                            .iter()
                            .map(|iface| {
                                InferInterface::new(
                                    iface.name.clone(),
                                    iface.generics.iter().map(Ty::from_plain).collect(),
                                    iface
                                        .associated_types
                                        .iter()
                                        .map(|(name, ty)| (name.clone(), Ty::from_plain(ty)))
                                        .collect(),
                                )
                            })
                            .collect(),
                        is_field: false,
                        includes_inherent: false,
                    });
                }
                return Some(Ty::error());
            }
            crate::interfaces::Determination::Undeclared { .. }
            | crate::interfaces::Determination::SubjectDoesNotImplementQualifier { .. }
            | crate::interfaces::Determination::InvalidBase
            | crate::interfaces::Determination::Poisoned => return None,
        };
        let interface = self.interface_ref_for(&realized.name)?;
        self.item_projection_value(
            interface,
            Some(&WrittenQualifier {
                qself: Some(qself),
                generics: realized.generics.iter().map(Ty::from_plain).collect(),
                associated_types: Vec::new(),
            }),
            member,
            own,
            anchor,
            record_at,
        )
    }

    fn source_class_static_value(
        &mut self,
        class: baml_compiler2_hir::loc::ClassLoc<'db>,
        pinned: Option<Vec<Ty>>,
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        let method = baml_compiler2_hir::item_data::class_data(self.db, class)
            .methods
            .iter()
            .copied()
            .find(|&method| {
                baml_compiler2_hir::item_data::function_data(self.db, method).name == *member
            })?;
        let signature = function_signature(self.db, method);
        let frame = crate::lower::class_generic_frame(self.db, class);
        let position = if self.is_reflect_package_function_lookup(DeclRef::Source(method)) {
            crate::lower::TypePosition::ExtractionContract
        } else {
            crate::lower::TypePosition::Existential
        };
        // An unbound/static class method supplies the whole declared frame at
        // the call site: owner params first, then function params (TIR's
        // `UnboundMethod` rule). An alias-qualified class already pins the
        // owner prefix, so only the method suffix remains writable.
        let (instantiation, own_offset) = match pinned {
            Some(owner_args) => {
                let own_params = &signature.generic_params[frame.len()..];
                let mut instantiation = owner_args;
                instantiation.extend(
                    self.own_instantiation_with_bounds(own, own_params, member, anchor, position),
                );
                (instantiation, frame.len())
            }
            None => (
                self.own_instantiation_with_bounds(
                    own,
                    &signature.generic_params,
                    member,
                    anchor,
                    position,
                ),
                0,
            ),
        };
        if let Some((call, skip)) = own.call_with_skip() {
            let instantiation =
                self.write_call_type_args_with_skip(call, &instantiation, own_offset, skip);
            self.register_callable_instantiation(DeclRef::Source(method), &instantiation, anchor);
            if let Some(record_at) = record_at {
                self.write_member_resolution(
                    record_at,
                    MemberResolution::Method {
                        callee: MethodCallee::Inherent(DeclRef::Source(method)),
                        receiver: Receiver::Unbound,
                    },
                );
            }
            return Some(instantiate_callable_signature(
                self.db,
                DeclRef::Source(method),
                &instantiation,
            ));
        }
        self.register_callable_instantiation(DeclRef::Source(method), &instantiation, anchor);
        if !instantiation.is_empty() {
            // A static method VALUE has no receiver and no call site: its
            // whole frame (owner prefix included) rides with the value.
            self.write_call_type_args(anchor, &instantiation, 0);
        }
        if let Some(record_at) = record_at {
            self.write_member_resolution(
                record_at,
                MemberResolution::Method {
                    callee: MethodCallee::Inherent(DeclRef::Source(method)),
                    receiver: Receiver::Unbound,
                },
            );
        }
        Some(instantiate_callable_signature(
            self.db,
            DeclRef::Source(method),
            &instantiation,
        ))
    }

    /// TIER: an enum variant value (`Shape.Rectangle`) - the singleton
    /// literal type, the same product the type position gives.
    /// `record_at` keys the recorded resolution (r-a's deep-recording
    /// discipline, as in `class_static_value`).
    fn enum_variant_value(
        &mut self,
        head: PathHead,
        segments: &[baml_type::Name],
        record_at: Option<ExprId>,
    ) -> Option<Ty> {
        let (enum_loc, variant) = self.enum_variant_at(head, segments)?;
        let ty = self.variant_ty(enum_loc, &variant);
        if let Some(record_at) = record_at {
            self.write_member_resolution(
                record_at,
                MemberResolution::Variant { enum_loc, variant },
            );
        }
        Some(ty)
    }

    /// The enum variant the whole of `segments` names.
    fn enum_variant_at(
        &mut self,
        head: PathHead,
        segments: &[baml_type::Name],
    ) -> Option<(crate::extern_loc::EnumRef<'db>, Name)> {
        if segments.len() < 2 {
            return None;
        }
        let baml_type::LoweringTy::EnumVariant(name, variant) =
            self.lower_scoped_type_path(head, segments)
        else {
            return None;
        };
        Some((crate::layout::enum_ref_of(self.db, &name)?, variant))
    }

    /// The type of one variant's value as a path writes it: fresh, so it
    /// widens to its enum where a fresh literal widens to its primitive.
    fn variant_ty(&self, enum_loc: crate::extern_loc::EnumRef<'db>, variant: &Name) -> Ty {
        Ty::intern(InferTy::FreshEnumVariant(
            crate::layout::enum_head(self.db, enum_loc),
            variant.clone(),
        ))
    }

    /// The `MemberAccess` spelling of a type-qualified callee uses the
    /// same interface, inherent, and impl lookup as a path spelling.
    fn type_qualified_member_callee(
        &mut self,
        call: ExprId,
        _base_expr: ExprId,
        head: PathHead,
        prefix: &[baml_type::Name],
        member: &baml_type::Name,
        record_at: ExprId,
    ) -> Option<Ty> {
        let own = OwnArgs::Call(call);
        self.interface_static_value(head, prefix, member, own, call, Some(record_at))
            .or_else(|| self.class_static_value(head, prefix, member, own, call, Some(record_at)))
            .or_else(|| {
                let mut full = prefix.to_vec();
                full.push(member.clone());
                self.enum_variant_value(head, &full, Some(record_at))
            })
    }

    /// The class owning a TYPE-QUALIFIED static path's members: a
    /// resolved class path (`Array.filled`, `baml.Array.generate`), or a
    /// primitive KEYWORD head (`float.nan()`, `int.max_value()`) mapped
    /// through the language's builtin-class correspondence - the same
    /// rule the S11 receiver-class table applies to VALUES, applied to
    /// the written primitive name (`float`'s statics live on
    /// `class baml.Float`).
    /// A `None` args component means the qualifier wrote no
    /// instantiation (a bare class path - the call site fills fresh
    /// vars); `Some` pins it (an alias expansion carries its target's
    /// args).
    fn static_class_for(
        &mut self,
        head: PathHead,
        prefix: &[baml_type::Name],
        own: OwnArgs,
        anchor: ExprId,
    ) -> Option<(ClassRef<'db>, Option<Vec<Ty>>, usize)> {
        use baml_compiler2_hir::contributions::Definition;

        use crate::{lower::ResolvedTypeDefinition, package_interface::ExportedType};

        if self.scoped_type_param_heads(head, prefix) {
            return None;
        }
        let resolved = self.lower.resolve_type(head, prefix);
        let alias_info = match resolved {
            Some(ResolvedTypeDefinition::Source(Definition::Class(class))) => {
                return Some((DeclRef::Source(class), None, 0));
            }
            Some(ResolvedTypeDefinition::Exported(ref exported))
                if matches!(exported.as_ref(), ExportedType::Class { .. }) =>
            {
                let ExportedType::Class { qtn, .. } = exported.as_ref() else {
                    unreachable!()
                };
                if let Some(class) = mounted_class_loc(self.db, qtn) {
                    return Some((DeclRef::External(class), None, 0));
                }
                None
            }
            Some(ref def) => self
                .resolved_type_alias_info(def)
                .filter(|info| !info.params.is_empty()),
            None => {
                // Generic class aliases like `set` -> `baml.Set<T>` resolve
                // unpinned so static calls (`set.new<int>()`, `set.from([...])`,
                // `set<int>.new()`) instantiate the class's generic parameter
                // at the call site.
                if let [single] = prefix
                    && let Some(alias) = baml_type::compiler_aliases::by_spelling(single.as_str())
                    && matches!(
                        alias.construction,
                        baml_type::compiler_aliases::Construction::Class
                    )
                    && alias.arity > 0
                    && let Some(name) = alias.definition.and_then(|d| d.decl_name(self.lang()))
                {
                    let probe = Ty::intern(baml_type::interned::InferTy::Class(name, [].into()));
                    if let Some((class_ref, _)) = self.class_ref_for_ty(&probe) {
                        return Some((class_ref, None, 0));
                    }
                }
                None
            }
        };
        if let Some(alias_info) = alias_info {
            let (_, target, consumed) = self.instantiate_qualifier_generic_alias(
                alias_info,
                prefix,
                own,
                anchor,
                |this, probed| {
                    this.class_ref_for_ty(probed)
                        .map(|(class_ref, _)| class_ref)
                },
            )?;
            let (class_ref, pinned) = self.class_ref_for_ty(&target)?;
            return Some((class_ref, Some(pinned), consumed));
        }
        let ty = self.static_qualifier_ty(head, prefix)?;
        let (class_ref, args) = self.class_ref_for_ty(&ty)?;
        Some((class_ref, Some(args), 0))
    }

    fn class_ref_for_ty(&self, ty: &Ty) -> Option<(ClassRef<'db>, Vec<Ty>)> {
        if let Some((class, args)) = crate::method_resolution::receiver_class(&self.facts, ty, 8) {
            return Some((DeclRef::Source(class), args));
        }
        let (qtn, args) = crate::method_resolution::external_class_for_type(&self.facts, ty, 8)?;
        let class = mounted_class_loc(self.db, &qtn)?;
        Some((DeclRef::External(class), args))
    }

    /// A class's generic frame, wherever it is declared.
    fn class_ref_generic_frame(&self, class: ClassRef<'db>) -> Vec<baml_type::ParamTy> {
        match class {
            DeclRef::Source(class) => crate::lower::class_generic_frame(self.db, class),
            DeclRef::External(class) => extern_class_row(self.db, class).generic_params.to_vec(),
        }
    }

    /// A class's head, wherever it is declared.
    fn class_ref_name(&self, class: ClassRef<'db>) -> baml_type::DeclName {
        match class {
            DeclRef::Source(class) => crate::lower::class_qualified_name(self.db, class),
            DeclRef::External(class) => class.head(self.db).clone(),
        }
    }

    /// Anything else a static qualifier can denote: a primitive or media
    /// KEYWORD (annotation-grammar tokens, not paths), or an ALIAS (chains
    /// included). It becomes the TYPE it names, and the S11 receiver-class
    /// correspondence maps type to class, the same table instance receivers
    /// use. rust-analyzer expands aliases at lowering so every consumer sees
    /// the target; our lazy-alias design expands at the demand point.
    fn static_qualifier_ty(&self, head: PathHead, prefix: &[baml_type::Name]) -> Option<Ty> {
        let builtin = match prefix {
            [single] => {
                baml_type::compiler_aliases::by_spelling(single.as_str()).and_then(|alias| {
                    match alias.construction {
                        // `image` names its 0-arity class, wherever the qualifier is.
                        baml_type::compiler_aliases::Construction::Class if alias.arity == 0 => {
                            let name = alias.definition?.decl_name(self.lang())?;
                            Some(crate::lower::class_ty(self.lang(), name, Vec::new()))
                        }
                        _ => alias.lower_class(&[]),
                    }
                })
            }
            _ => None,
        };
        let ty = builtin.unwrap_or_else(|| {
            crate::impls::interned_ty(&crate::lower::reject_holes(
                &self.lower_scoped_type_path(head, prefix),
            ))
        });
        if ty.has_error() {
            return None;
        }
        Some(ty)
    }

    /// Extracts `(generic_params, bounds, body)` if `def` is a source or
    /// exported type alias.
    fn resolved_type_alias_info(
        &self,
        def: &crate::lower::ResolvedTypeDefinition<'db>,
    ) -> Option<ResolvedTypeAliasInfo> {
        use baml_compiler2_hir::contributions::Definition;

        use crate::{lower::ResolvedTypeDefinition, package_interface::ExportedType};

        match def {
            ResolvedTypeDefinition::Source(Definition::TypeAlias(alias)) => {
                Some(ResolvedTypeAliasInfo {
                    params: crate::lower::type_alias_generic_frame(self.db, *alias),
                    bounds: crate::lower::type_alias_generic_bounds(self.db, *alias),
                    body: crate::lower::type_alias_value(self.db, *alias),
                })
            }
            ResolvedTypeDefinition::Exported(exported) => match exported.as_ref() {
                ExportedType::TypeAlias {
                    generic_params,
                    generic_param_bounds,
                    resolved,
                    ..
                } => {
                    let bounds = generic_params
                        .iter()
                        .cloned()
                        .zip(generic_param_bounds.iter().cloned())
                        .collect();
                    Some(ResolvedTypeAliasInfo {
                        params: generic_params.clone(),
                        bounds,
                        body: resolved.clone(),
                    })
                }
                _ => None,
            },
            ResolvedTypeDefinition::Source(_) => None,
        }
    }

    /// Probes a generic type alias qualifier (`Alias<T>.member`) before
    /// committing diagnostics, fresh type variables, or bounds: if `accept`
    /// recognizes the expanded probe target, commits the written/fresh args,
    /// registers the alias's declared bounds, and returns `(accepted,
    /// expanded_target, consumed_type_args)`.
    fn instantiate_qualifier_generic_alias<T>(
        &mut self,
        alias: ResolvedTypeAliasInfo,
        prefix: &[baml_type::Name],
        own: OwnArgs,
        anchor: ExprId,
        accept: impl FnOnce(&Self, &Ty) -> Option<T>,
    ) -> Option<(T, Ty, usize)> {
        let written = own
            .call_id()
            .and_then(|call| self.type_refs.expr_type_args.get(&call).cloned())
            .unwrap_or_default();
        let lowered_written: Vec<_> = written
            .iter()
            .take(alias.params.len())
            .map(|&type_ref| {
                self.lower_body_type_ref_at(
                    type_ref,
                    crate::lower::TypePosition::Existential,
                    crate::lower::HolePolicy::Allowed,
                )
            })
            .collect();
        let probe_bindings: FxHashMap<baml_type::ParamTy, Ty> = alias
            .params
            .iter()
            .enumerate()
            .map(|(idx, param)| {
                let arg = if let Some((lowered, _)) = lowered_written.get(idx) {
                    crate::impls::interned_ty(&crate::lower::reject_holes(lowered))
                } else if !written.is_empty() {
                    Ty::error()
                } else {
                    Ty::intern(InferTy::TypeVar(param.clone()))
                };
                (param.clone(), arg)
            })
            .collect();
        let interned_body = crate::impls::interned_ty(&alias.body);
        let probed = self.expand_alias_ty(&interned_body.substitute_bindings(&probe_bindings));
        let accepted = accept(self, &probed)?;

        let consumed = written.len().min(alias.params.len());
        if !written.is_empty() && written.len() < alias.params.len() {
            let callee = prefix
                .last()
                .cloned()
                .unwrap_or_else(|| baml_type::Name::new(""));
            self.report(PendingDiag::WrongTypeArgArity {
                expr: anchor,
                callee,
                expected: alias.params.len(),
                got: written.len(),
            });
        }
        let mut alias_args = Vec::with_capacity(alias.params.len());
        let mut lowered_iter = written.iter().copied().zip(lowered_written);
        for param in &alias.params {
            if let Some((type_ref, (lowered, diagnostics))) = lowered_iter.next() {
                self.queue_body_lowering_diagnostics(diagnostics);
                self.check_body_type_ref_wf(type_ref, &lowered);
                alias_args.push(self.reject_expr_position_holes(&lowered, anchor));
            } else if !written.is_empty() {
                alias_args.push(Ty::error());
            } else {
                alias_args.push(self.fresh_required_arg(param, anchor));
            }
        }
        self.register_param_bounds(&alias.bounds, &alias_args, anchor);
        let bindings: FxHashMap<baml_type::ParamTy, Ty> =
            alias.params.into_iter().zip(alias_args).collect();
        let target = self.expand_alias_ty(&interned_body.substitute_bindings(&bindings));
        Some((accepted, target, consumed))
    }

    fn interface_has_method(&self, interface: InterfaceRef<'db>, member: &baml_type::Name) -> bool {
        match interface {
            DeclRef::Source(interface) => self.interface_method_loc(interface, member).is_some(),
            DeclRef::External(interface) => {
                extern_interface_method(self.db, interface.head(self.db), member).is_some()
            }
        }
    }

    /// The interface (and any alias-carried generic arguments / associated-type
    /// pins, plus how many written turbofish arguments the alias consumed) that
    /// a TYPE-QUALIFIED interface path names (`IqDescribable.describe`,
    /// `IntSink.consume`, `MySink<int>.consume`), wherever the interface or
    /// alias is declared.
    fn interface_static_method(
        &mut self,
        head: PathHead,
        prefix: &[baml_type::Name],
        member: &baml_type::Name,
        own: OwnArgs,
        anchor: ExprId,
    ) -> Option<(InterfaceRef<'db>, Option<WrittenQualifier>, usize)> {
        use crate::{lower::ResolvedTypeDefinition, package_interface::ExportedType};

        if self.scoped_type_param_heads(head, prefix) {
            return None;
        }
        let resolved = self.lower.resolve_type(head, prefix)?;
        match resolved {
            ResolvedTypeDefinition::Source(Definition::Interface(interface)) => {
                let interface = DeclRef::Source(interface);
                self.interface_has_method(interface, member)
                    .then_some((interface, None, 0))
            }
            ResolvedTypeDefinition::Exported(ref exported)
                if matches!(exported.as_ref(), ExportedType::Interface { .. }) =>
            {
                let ExportedType::Interface { qtn, .. } = exported.as_ref() else {
                    unreachable!()
                };
                let interface =
                    DeclRef::External(crate::extern_loc::mounted_interface_loc(self.db, qtn)?);
                self.interface_has_method(interface, member)
                    .then_some((interface, None, 0))
            }
            other => {
                let alias_info = self.resolved_type_alias_info(&other)?;
                let (interface, target, consumed) = if alias_info.params.is_empty() {
                    let target = self.expand_alias_ty(&crate::impls::interned_ty(&alias_info.body));
                    let InferTy::Interface(qtn, ..) = target.kind() else {
                        return None;
                    };
                    let interface = self.interface_ref_for(qtn)?;
                    if !self.interface_has_method(interface, member) {
                        return None;
                    }
                    (interface, target, 0)
                } else {
                    self.instantiate_qualifier_generic_alias(
                        alias_info,
                        prefix,
                        own,
                        anchor,
                        |this, probed| {
                            let InferTy::Interface(qtn, ..) = probed.kind() else {
                                return None;
                            };
                            let interface = this.interface_ref_for(qtn)?;
                            this.interface_has_method(interface, member)
                                .then_some(interface)
                        },
                    )?
                };
                let InferTy::Interface(_, generics, associated_types) = target.kind() else {
                    return None;
                };
                let qualifier = WrittenQualifier {
                    qself: None,
                    generics: generics.to_vec(),
                    associated_types: associated_types.to_vec(),
                };
                Some((interface, Some(qualifier), consumed))
            }
        }
    }

    /// Lambda typing (rust-analyzer's `deduce_closure_signature` shape).
    /// Written signature slots win; unannotated slots fill from the expected
    /// function type flowing down, or become fresh inference variables that
    /// later uses can constrain. An omitted `throws` is inferred from the
    /// lambda's body.
    fn infer_lambda(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        def: &baml_compiler2_ast::LambdaDef,
        expected: &Expectation<'db>,
    ) -> Ty {
        let signature = self.type_refs.lambda_signatures.get(&expr).cloned();
        let expected_fn = expected
            .only_has_type()
            .cloned()
            .map(|ty| self.structurally_resolve(&ty))
            .and_then(|ty| self.callback_root_fn(&ty))
            // A union with one concrete callback arm expects that function
            // here just as much as an immediate callback does: the other arms
            // provide no lambda signature. Without this the lambda's params
            // remain unconstrained and its throws cannot flow through the
            // callback slot's synthetic effect.
            .and_then(|ty| match ty.kind() {
                InferTy::Function {
                    params,
                    ret,
                    throws,
                    ..
                } => Some((params.clone(), ret.clone(), throws.clone())),
                _ => None,
            });

        let expected_arity = expected_fn.as_ref().and_then(|(expected_params, _, _)| {
            (expected_params.len() != def.params.len()).then_some(expected_params.len())
        });
        if let Some(expected) = expected_arity {
            self.report(PendingDiag::ArgCountMismatch {
                expr,
                expected,
                got: def.params.len(),
            });
        }

        let param_tys: Vec<Ty> = def
            .params
            .iter()
            .enumerate()
            .map(|(index, param)| {
                let annotated = signature
                    .as_ref()
                    .and_then(|sig| sig.params.get(index).copied().flatten());
                match annotated {
                    Some(type_ref) => self.lower_body_annotation(type_ref),
                    None => match expected_fn
                        .as_ref()
                        .and_then(|(params, _, _)| params.get(index))
                    {
                        Some(expected) => expected.ty.clone(),
                        None if expected_fn.is_some() => Ty::error(),
                        None => self.untyped_lambda_parameter_ty(expr, index, param.name.clone()),
                    },
                }
            })
            .collect();

        let annotated_ret = signature
            .as_ref()
            .and_then(|sig| sig.return_type)
            .map(|type_ref| self.lower_body_annotation(type_ref));
        // Signature deduction from expectation (rustc's
        // `check_supplied_sig_against_expectation`, which eq-unifies the
        // supplied closure signature against the expected one and ignores
        // failures; rust-analyzer's closure-sig deduction is the same): a WRITTEN
        // annotation commits into the expected function type's corresponding
        // slot while that slot is still an unsolved inference variable. This
        // is what keeps a generic call's type argument "known unambiguously
        // at the call site" (TYPE_SYSTEM.md) when the lambda spells it out —
        // without the commit, the callee's own param (e.g. `Array.map`'s `U`)
        // waits for the finish fixpoint while the walk continues, and a later
        // member access on a receiver derived from it inspects a still
        // unsolved var and silently finalizes `Error`, miscompiling
        // downstream. A slot that already resolved structurally is left to
        // the ordinary argument check (and unify mismatches are ignored here
        // for the same reason: the arg check re-judges and reports them).
        // `throws` is deliberately excluded — the effect channel owns it.
        if let Some((exp_params, exp_ret, _)) = &expected_fn {
            for (index, ty) in param_tys.iter().enumerate() {
                let written = signature
                    .as_ref()
                    .and_then(|sig| sig.params.get(index).copied().flatten())
                    .is_some();
                if !written || ty.has_error() {
                    continue;
                }
                let Some(expected_param) = exp_params.get(index) else {
                    continue;
                };
                let expected = self.structurally_resolve(&expected_param.ty);
                if expected.has_infer() {
                    let _ = self.table.unify(ty, &expected);
                }
            }
            if let Some(ret) = &annotated_ret
                && !ret.has_error()
            {
                let expected = self.structurally_resolve(exp_ret);
                if expected.has_infer() {
                    let _ = self.table.unify(ret, &expected);
                }
            }
        }
        let ret_source = signature
            .as_ref()
            .and_then(|sig| sig.return_type)
            .map(TypeSource::Annotation);
        let ret_expectation =
            annotated_ret.or_else(|| expected_fn.as_ref().map(|(_, ret, _)| ret.clone()));

        let written_throws = signature
            .as_ref()
            .and_then(|sig| sig.throws)
            .map(|type_ref| self.lower_body_annotation(type_ref));
        // Capture openness before inference solves a written effect hole.
        let coverage_clause = written_throws.clone().filter(|ty| !ty.has_infer());

        // The scope the lambda opened, via the semantic index's SPAN-FREE
        // lambda join (keyed by the lambda expression itself). Registering
        // the deduced params there is what makes the body's parameter
        // references resolve.
        let lambda_scope = self
            .metadata_key(expr)
            .and_then(|key| self.index.lambda_scope(key));
        if let Some(scope) = lambda_scope {
            self.lambda_params.insert(scope, param_tys.clone());
        }

        // The body types in the owner's run and table, but under the
        // lambda's metadata scope (the semantic index keys its expressions
        // there), and its divergence is the lambda's, not the owner's.
        // The lambda's OWN effect channel: contributions inside the body
        // belong to the lambda, not the enclosing function - defining a
        // throwing lambda throws nothing; calling it does.
        // Only a closed contextual effect supplies value context. An open
        // effect is inferred from the body, not imposed on it.
        let contextual_throws = if written_throws.is_none() {
            expected_fn
                .as_ref()
                .map(|(_, _, throws)| self.structurally_resolve(throws))
                .filter(|throws| {
                    !throws.has_infer()
                        && !throws.has_error()
                        && !throws.has_typevar()
                        && !matches!(throws.kind(), InferTy::Unknown)
                })
        } else {
            None
        };
        let written_throws = written_throws.or(contextual_throws);
        self.throws_channels.push(ThrowsChannel {
            clause: written_throws
                .clone()
                .filter(|ty| !ty.has_infer())
                .map_or(ThrowsClause::Inferred, ThrowsClause::Closed),
            contributions: Vec::new(),
        });
        let ret_ty = match def.body {
            Some(lambda_body) => {
                self.enter_frame(FrameKind::Callable {
                    returns: ReturnFrame {
                        expected: ret_expectation.clone(),
                        source: ret_source,
                        candidates: Vec::new(),
                        scoped_bindings_floor: self.scoped_type_bindings.len(),
                    },
                    scope: lambda_scope,
                });
                let body_ty = match &ret_expectation {
                    Some(ret) if !ret.has_error() => {
                        self.check_expr_written(body, lambda_body, ret, ret_source)
                    }
                    Some(_) => self.infer_expr(body, lambda_body, &Expectation::Erroneous),
                    None => self.infer_expr(body, lambda_body, &Expectation::None),
                };
                let FrameKind::Callable { returns, .. } = &mut self.control_frame_mut().kind else {
                    unreachable!("the lambda's frame is the innermost until `leave_frame`")
                };
                let mut return_frame = std::mem::take(returns);
                return_frame.candidates.push(Returned {
                    ty: body_ty,
                    units: self.take_units(lambda_body),
                });
                let candidates: Vec<Ty> = return_frame
                    .candidates
                    .iter()
                    .map(|returned| returned.ty.clone())
                    .collect();
                let joined = self.join_return_candidates(&candidates);
                // With no expected return type, every value the lambda
                // returns joins the others.
                if ret_expectation.is_none() {
                    let parts = return_frame
                        .candidates
                        .into_iter()
                        .map(|returned| (returned.ty, returned.units))
                        .collect();
                    self.join_units(parts, &Expectation::None);
                }
                let inferred_ret = self.widen_fresh(&joined);
                let ret_ty = match ret_expectation {
                    Some(ret) if !ret.has_error() => {
                        if ret.has_infer() {
                            self.sub(&inferred_ret, &ret);
                        }
                        ret
                    }
                    _ => inferred_ret,
                };
                self.leave_frame();
                ret_ty
            }
            None => ret_expectation.unwrap_or_else(Ty::error),
        };
        let channel = self
            .throws_channels
            .pop()
            .expect("pushed above")
            .contributions;
        if let Some(declared) = &written_throws {
            for (at, contribution) in &channel {
                self.check_throws_contribution(*at, contribution, declared);
            }
        }
        let throws_ty = match written_throws {
            Some(declared) => {
                if let Some(coverage_clause) = coverage_clause {
                    self.throws_contracts.push(ThrowsContract {
                        declared: coverage_clause,
                        contributions: channel,
                        at: def.body.unwrap_or(expr),
                    });
                }
                declared
            }
            None => {
                // An INFERRED clause publishes every contribution as part
                // of the lambda's type, so one typed by a binding the
                // body's own blocks closed cannot stay.
                let channel = self.drop_escaping_effects(channel, None);
                if channel.is_empty() {
                    Ty::never()
                } else {
                    // The INFERRED surface keeps literal grain (spec rule;
                    // TIR diverged by widening thrown literals here) - a
                    // body-inferred `throw "neg"` surfaces as `throws
                    // "neg"`, and the grain flows into effect params.
                    let tys: Vec<Ty> = channel
                        .iter()
                        .map(|(_, ty)| self.table.resolve_completely(ty))
                        .collect();
                    self.union_of(&tys)
                }
            }
        };

        let params: Box<[baml_type::interned::InferFunctionParamTy]> = def
            .params
            .iter()
            .zip(&param_tys)
            .map(|(param, ty)| baml_type::interned::InferFunctionParamTy {
                name: Some(param.name.clone()),
                ty: ty.clone(),
                mode: if param.default.is_some() {
                    baml_type::FunctionParamMode::Optional
                } else {
                    baml_type::FunctionParamMode::Required
                },
            })
            .collect();
        let ty = Ty::intern(InferTy::Function {
            params,
            ret: ret_ty,
            throws: throws_ty,
        });
        if expected_arity.is_some() {
            Ty::error()
        } else {
            ty
        }
    }

    /// Registers one Implements obligation per declared bound of a
    /// callee's generic frame, with the call-site instantiation
    /// substituted through bound args (bounds may reference sibling
    /// params). Discharge stalls until the argument grounds -
    /// rust-analyzer's where-clause obligations.
    /// One Implements obligation per declared bound of the callable's
    /// generic frame at `instantiation` — the same registration for a source
    /// item and an exported row — and the effect policy for every own
    /// parameter that occurs only in `throws` positions
    /// ([`effect_only_params`]): unconstrained, such a slot is the empty
    /// effect `never`, exactly as an elaborated callback effect is.
    fn register_callable_instantiation(
        &mut self,
        callable: FunctionRef<'db>,
        instantiation: &[Ty],
        at: ExprId,
    ) {
        self.register_callable_instantiation_with_self_pins(callable, instantiation, at, None);
    }

    fn register_callable_instantiation_with_self_pins(
        &mut self,
        callable: FunctionRef<'db>,
        instantiation: &[Ty],
        at: ExprId,
        self_pins: Option<(&baml_type::DeclName, &[(baml_type::Name, Ty)])>,
    ) {
        for param in effect_only_params(self.db, callable) {
            if let Some(arg) = instantiation.get(param.index() as usize)
                && let InferTy::InferVar { var, .. } = arg.kind()
            {
                self.table.promote_to_effect(*var);
                if let Some(InferVarOrigin::TypeParameter { effect, .. }) =
                    self.journals.infer_var_origins.get_mut(var)
                {
                    *effect = true;
                }
            }
        }
        // The concreteness rule covers the callable's OWN declared params
        // (turbofish or inferred - the user's type arguments). The frame
        // PREFIX is the receiver's business: `Self` legitimately binds an
        // existential for virtual dispatch, and class/interface args were
        // judged at the receiver's own annotation.
        let frame = callable_generic_frame(self.db, callable);
        for (param, param_bounds) in frame.params.iter().zip(frame.bounds.iter()) {
            let Some(arg) = instantiation.get(param.index() as usize) else {
                continue;
            };
            for bound in param_bounds {
                // Declared bounds are plain; the obligation machinery's
                // vocabulary is interned — ingest once per bound.
                let bound = InferInterface::from_constraint(bound);
                let mut interface = substitute_interface_params(&bound, instantiation);
                if param.index() == 0
                    && let Some((iface_name, pins)) = self_pins
                    && !pins.is_empty()
                    && interface.name == *iface_name
                    && interface.associated_types.is_empty()
                {
                    interface = InferInterface::new(
                        interface.name.clone(),
                        interface.generics.clone(),
                        pins.iter().cloned().collect(),
                    );
                }
                self.register_obligation(obligations::Obligation::implements(
                    arg.clone(),
                    interface,
                    at,
                    call_bound_purpose(param, frame.own_start),
                ));
            }
        }
    }

    /// [`Self::register_callable_instantiation`] for a class instantiation: one
    /// Implements obligation per declared bound of the class's generic
    /// frame (`class Holder<T extends Named & Sized>` registers BOTH
    /// conjuncts for `Holder<X> { .. }`) - rustc's ADT well-formedness
    /// obligations at the constructor site.
    fn register_class_bounds(
        &mut self,
        class: baml_compiler2_hir::loc::ClassLoc<'db>,
        instantiation: &[Ty],
        at: ExprId,
    ) {
        let bounds = crate::lower::class_generic_bounds(self.db, class);
        self.register_param_bounds(&bounds, instantiation, at);
    }

    fn register_param_bounds(
        &mut self,
        bounds: &FxHashMap<baml_type::ParamTy, Vec<baml_type::Interface>>,
        instantiation: &[Ty],
        at: ExprId,
    ) {
        for (param, param_bounds) in bounds {
            let Some(arg) = instantiation.get(param.index() as usize) else {
                continue;
            };
            for bound in param_bounds {
                let bound = InferInterface::from_constraint(bound);
                let interface = substitute_interface_params(&bound, instantiation);
                self.register_obligation(obligations::Obligation::implements(
                    arg.clone(),
                    interface,
                    at,
                    obligations::GoalPurpose::Bound,
                ));
            }
        }
    }

    /// The instantiation vector for a generic item at a use site: explicit
    /// turbofish args (with `_` holes as fresh vars) where written, fresh
    /// variables everywhere else.
    /// [`Self::instantiation_args_at`] at the ordinary type position.
    fn instantiation_args(
        &mut self,
        site: ExprId,
        generic_params: &[baml_type::ParamTy],
        callee: Option<&baml_type::Name>,
    ) -> Vec<Ty> {
        self.instantiation_args_at(
            site,
            generic_params,
            callee,
            crate::lower::TypePosition::Existential,
        )
    }

    /// The call-site instantiation road, with the one context-sensitive type
    /// position supplied explicitly. Written slots align only with
    /// user-writable params; synthetic effect params always receive fresh
    /// effect variables.
    fn instantiation_args_at(
        &mut self,
        site: ExprId,
        generic_params: &[baml_type::ParamTy],
        callee: Option<&baml_type::Name>,
        position: crate::lower::TypePosition,
    ) -> Vec<Ty> {
        self.instantiation_args_at_offset(site, 0, generic_params, callee, position)
    }

    fn instantiation_args_at_offset(
        &mut self,
        site: ExprId,
        skip: usize,
        generic_params: &[baml_type::ParamTy],
        callee: Option<&baml_type::Name>,
        position: crate::lower::TypePosition,
    ) -> Vec<Ty> {
        let written: Vec<_> = self
            .type_refs
            .expr_type_args
            .get(&site)
            .map(|args| args.get(skip..).unwrap_or(&[]).to_vec())
            .unwrap_or_default();
        // Explicit turbofish counts against the WRITABLE params (synthetic
        // effect params are elaboration's, never spelled).
        let mut arity_reported = false;
        if let Some(callee) = callee
            && !written.is_empty()
        {
            let expected = generic_params
                .iter()
                .filter(|param| !baml_type::is_synthetic_effect_param(param.name()))
                .count();
            if written.len() != expected {
                self.report(PendingDiag::WrongTypeArgArity {
                    expr: site,
                    callee: callee.clone(),
                    expected,
                    got: written.len(),
                });
                arity_reported = true;
            }
        }
        let mut written = written.iter();
        let mut slots = Vec::new();
        let mut instantiation = Vec::with_capacity(generic_params.len());
        for param in generic_params {
            if baml_type::is_synthetic_effect_param(param.name()) {
                instantiation.push(self.fresh_generic_arg(param));
                continue;
            }
            let Some(type_ref) = written.next() else {
                // A slot the miscounted argument list left unwritten is the
                // arity report's: the sentinel, never a second "cannot infer".
                instantiation.push(if arity_reported {
                    Ty::error()
                } else {
                    self.fresh_required_arg(param, site)
                });
                continue;
            };
            let computed = self.computed_generic_argument_name(*type_ref, site);
            let (lowered, diagnostics) =
                self.lower_body_type_ref_at(*type_ref, position, crate::lower::HolePolicy::Allowed);
            if let Some(name) = computed {
                self.specialize_computed_generic_diagnostic(diagnostics, *type_ref, site, &name);
            } else {
                self.queue_body_lowering_diagnostics(diagnostics);
            }
            self.check_body_type_ref_wf(*type_ref, &lowered);
            let ty = self.reject_expr_position_holes(&lowered, site);
            slots.push(CallTypeArgPlan {
                ty: ty.clone(),
                emission_ty: ty.clone(),
            });
            instantiation.push(ty);
        }
        if !slots.is_empty() {
            self.result.call_plans.entry(site).or_default().slots = slots;
        }
        instantiation
    }

    fn is_reflect_package_function_lookup(&self, function: FunctionRef<'db>) -> bool {
        let Some(qtn) = callable_owner_type(self.db, function) else {
            return false;
        };
        self.lang().is(baml_base::LangPackage::Reflect, qtn.root())
            && qtn.namespace().is_empty()
            && qtn.name().as_str() == "Package"
            && matches!(
                callable_display_name(self.db, function).as_str(),
                "get_function" | "find_function"
            )
    }

    fn computed_generic_argument_name(
        &self,
        type_ref: BodyTypeRefId,
        site: ExprId,
    ) -> Option<baml_type::Name> {
        use baml_compiler2_hir::type_ref::TypeRefKind;
        let written = &self.type_refs.store[self.type_refs.raw_id(type_ref)];
        let TypeRefKind::Path {
            path,
            generic_args,
            associated_type_bindings,
            ..
        } = &written.kind
        else {
            return None;
        };
        if path.len() != 1 || !generic_args.is_empty() || !associated_type_bindings.is_empty() {
            return None;
        }
        let name = &path[0];
        let is_value = self.local_binding_names_at(site).contains(name)
            || self.lower.resolve_value(PathHead::Plain, path).is_some();
        let is_type = self
            .lower
            .resolve_type_definition(PathHead::Plain, path)
            .is_some()
            || self.scoped_type_param(name).is_some()
            || self
                .lower
                .generic_params()
                .iter()
                .any(|param| param.name() == name);
        (is_value && !is_type).then(|| name.clone())
    }

    /// Replace a generic unresolved-type finding for a value-shaped slot with
    /// M-1's targeted whole-slot diagnostic. Any other findings from the same
    /// lowering operation retain their original anchors.
    fn specialize_computed_generic_diagnostic(
        &mut self,
        diagnostics: Vec<crate::lower::LoweringDiag>,
        type_ref: BodyTypeRefId,
        site: ExprId,
        name: &baml_type::Name,
    ) {
        let mut replaced = false;
        for lowering in diagnostics {
            if lowering.type_ref == self.type_refs.raw_id(type_ref)
                && matches!(
                    &lowering.kind,
                    crate::lower::LoweringDiagKind::Unresolved { name: unresolved, .. }
                        if unresolved == name
                )
            {
                replaced = true;
            } else {
                self.report(PendingDiag::BodyAnnot {
                    type_ref: self.type_refs.diagnostic_id(lowering.type_ref),
                    kind: lowering.kind,
                });
            }
        }
        if replaced {
            self.report(PendingDiag::ComputedGenericArgumentRequiresLetType {
                expr: site,
                name: name.clone(),
            });
        }
    }

    /// A fresh variable for one generic param at a use site: synthetic
    /// effect params get EFFECT variables (unconstrained defaults to
    /// `never`, not Error - S12's defaulting rule).
    fn fresh_generic_arg(&mut self, param: &baml_type::ParamTy) -> Ty {
        if baml_type::is_synthetic_effect_param(param.name()) {
            self.table.new_var_ty_of(unify::VarPolicy::Effect)
        } else {
            self.table.new_var_ty()
        }
    }

    /// [`Self::fresh_generic_arg`] for a slot the program must determine:
    /// the variable is registered with its site, and one still unsolved at
    /// finalize reports E0002 there (`take_unresolved_infer_diagnostics`).
    /// A synthetic effect param is never required - unconstrained, it
    /// defaults to `never` before the judgement runs.
    fn fresh_required_arg(&mut self, param: &baml_type::ParamTy, site: ExprId) -> Ty {
        let ty = self.fresh_generic_arg(param);
        if baml_type::is_synthetic_effect_param(param.name()) {
            return ty;
        }
        let InferTy::InferVar { var, .. } = ty.kind() else {
            unreachable!("a fresh generic argument is an inference variable");
        };
        let var = *var;
        self.journals.infer_var_origins.insert(
            var,
            InferVarOrigin::TypeParameter {
                site,
                param: param.clone(),
                effect: false,
            },
        );
        ty
    }

    /// Shared completeness check for local and mounted class constructors.
    /// A valid spread has the exact class type and therefore supplies every
    /// slot; without one, each omitted slot must admit its `null` initializer.
    fn report_missing_required_object_fields(
        &mut self,
        object: ExprId,
        class_name: &baml_type::DeclName,
        field_types: &[(baml_type::Name, baml_type::Ty)],
        instantiation: &[Ty],
        fields: &[ObjectExprField],
        has_spread: bool,
    ) {
        if has_spread {
            return;
        }

        let mut missing = Vec::new();
        for (name, field_ty) in field_types {
            if fields.iter().any(|field| field.name == *name) {
                continue;
            }
            // Declaration types are plain; the engine ingests them here (the
            // total direction) to substitute and resolve.
            let field_ty = substitute_params(&crate::impls::interned_ty(field_ty), instantiation);
            let resolved = self.structurally_resolve(&field_ty);
            // An error sentinel means the declaration's rule is unknown, not
            // that the field is non-nullable. Its source diagnostic is the
            // actionable error; continue checking independently valid slots.
            // `null` must be a value of the type, by meaning: `unknown` and
            // an alias whose union holds `null` (`baml.json.json`) admit it.
            // Solved inference variables are resolved above; an
            // unconstrained type parameter admits nothing, because not every
            // instantiation admits `null`.
            let admits_null = baml_type::accepts_null::accepts_null(&resolved, &|name| {
                baml_type::normalize::TypeContext::alias_def(&self.facts, name)
            });
            if !resolved.has_error() && !admits_null {
                missing.push(name.clone());
            }
        }
        if !missing.is_empty() {
            self.report(PendingDiag::MissingRequiredObjectFields {
                object,
                class_name: class_name.clone(),
                field_names: missing,
            });
        }
    }

    /// Object-constructor typing: resolve the written head to the class it
    /// denotes, instantiate that class's generics (explicit args or fresh
    /// vars - `Box<_> { .. }` holes are vars too - or the arguments an alias
    /// pins), check each written field against its substituted type. A
    /// written head is legal wherever the type it denotes would be, so an
    /// alias of a class constructs that class.
    fn infer_object(
        &mut self,
        body: &ExprBody,
        object: ExprId,
        expected: &Expectation<'db>,
        type_name: &baml_base::Path,
        fields: &[ObjectExprField],
        spreads: &[baml_compiler2_ast::SpreadField],
    ) -> Ty {
        let (class, pinned) = match self.constructor_head(object, type_name) {
            Ok(head) => head,
            Err(miss) => {
                // A WRITTEN constructor head that denotes no class reports as
                // an unresolved type with near-match suggestions
                // (`ValidationIssu { .. }` suggests the class), unless the
                // head itself was already reported.
                let segments: Vec<baml_type::Name> = type_name
                    .segments()
                    .iter()
                    .map(|segment| baml_type::Name::new(segment.as_str()))
                    .collect();
                let name = || dotted(&segments);
                match miss {
                    ConstructorMiss::Unresolved if !segments.is_empty() => {
                        self.report(PendingDiag::UnresolvedCtor {
                            expr: object,
                            name: name(),
                            suggestions: self.lower.type_suggestions(&segments),
                        });
                    }
                    ConstructorMiss::TypeParameter => {
                        self.report(PendingDiag::ConstructedTypeParameter {
                            expr: object,
                            name: name(),
                        });
                    }
                    // `Unresolved` with no segments is parse recovery's
                    // shape, and the parse error is its report.
                    ConstructorMiss::Unresolved | ConstructorMiss::Reported => {}
                }
                for field in fields {
                    self.infer_expr(body, field.value, &Expectation::None);
                }
                for spread in spreads {
                    self.infer_expr(body, spread.expr, &Expectation::None);
                }
                return Ty::error();
            }
        };
        match class {
            DeclRef::Source(class) => self.infer_source_object(
                body, object, expected, type_name, class, pinned, fields, spreads,
            ),
            DeclRef::External(class) => {
                self.infer_exported_object(body, object, expected, class, pinned, fields, spreads)
            }
        }
    }

    /// The class a written constructor head denotes, wherever it is
    /// declared, with the instantiation an alias pins (`None` when the head
    /// names the class itself and the arguments are the object's own). A
    /// scoped type parameter or a lexical generic parameter shadows every
    /// item and denotes no class; an alias of anything but a class denotes
    /// none either.
    fn constructor_head(
        &mut self,
        object: ExprId,
        type_name: &baml_base::Path,
    ) -> Result<(ClassRef<'db>, Option<Vec<Ty>>), ConstructorMiss> {
        use baml_compiler2_hir::contributions::Definition;

        use crate::{lower::ResolvedTypeDefinition, package_interface::ExportedType};

        let head = self
            .lower
            .type_path_head(type_name.origin(), type_name.segments());
        if self.scoped_type_param_heads(head, type_name.segments()) {
            return Err(ConstructorMiss::TypeParameter);
        }
        let db = self.db;
        let resolved = self
            .lower
            .resolve_type(head, type_name.segments())
            .ok_or(ConstructorMiss::Unresolved)?;
        if let ResolvedTypeDefinition::Source(Definition::Class(class)) = resolved {
            return Ok((DeclRef::Source(class), None));
        }
        if let ResolvedTypeDefinition::Exported(ref exported) = resolved
            && let ExportedType::Class { qtn, .. } = exported.as_ref()
        {
            return mounted_class_loc(db, qtn)
                .map(|class| (DeclRef::External(class), None))
                .ok_or(ConstructorMiss::Unresolved);
        }
        let ResolvedTypeAliasInfo {
            params: alias_params,
            bounds: alias_bounds,
            body: alias_value,
        } = self
            .resolved_type_alias_info(&resolved)
            .ok_or(ConstructorMiss::Unresolved)?;
        let short = baml_type::Name::new(type_name.leaf().as_str());
        let alias_args = if alias_params.is_empty() {
            // A non-generic alias takes no arguments of its own: written ones
            // are an arity error, and the class's come from the alias's body.
            let written = self
                .type_refs
                .expr_type_args
                .get(&object)
                .map_or(0, |args| args.len());
            if written > 0 {
                self.report(PendingDiag::AliasTakesNoTypeArgs {
                    expr: object,
                    name: short.clone(),
                    got: written,
                });
            }
            Vec::new()
        } else {
            let args = self.instantiation_args(object, &alias_params, Some(&short));
            self.register_param_bounds(&alias_bounds, &args, object);
            args
        };
        let bindings: FxHashMap<baml_type::ParamTy, Ty> = alias_params
            .into_iter()
            .zip(alias_args.iter().cloned())
            .collect();
        let interned_body = crate::impls::interned_ty(&alias_value);
        let substituted = if bindings.is_empty() {
            interned_body
        } else {
            interned_body.substitute_bindings(&bindings)
        };
        let Some((head, pinned)) = self.class_denoted_by(&substituted) else {
            for arg in &alias_args {
                self.table.taint_vars_in(arg);
            }
            let denotes = ClosedTy::try_from(&substituted)
                .map(|closed| closed.to_plain())
                .unwrap_or(alias_value);
            self.report(PendingDiag::AliasNotConstructible {
                expr: object,
                name: short,
                denotes,
            });
            return Err(ConstructorMiss::Reported);
        };
        let pinned = Some(pinned);
        match crate::facts::definition_of(db, &head) {
            Some(Definition::Class(class)) => Ok((DeclRef::Source(class), pinned)),
            Some(_) => Err(ConstructorMiss::Unresolved),
            None => mounted_class_loc(db, &head)
                .map(|class| (DeclRef::External(class), pinned))
                .ok_or(ConstructorMiss::Unresolved),
        }
    }

    /// The class `ty` denotes once aliases are expanded: a class itself, or
    /// an alias chain ending in one. A cyclic alias chain never reaches a
    /// class and denotes none.
    fn class_denoted_by(&self, ty: &Ty) -> Option<(baml_type::DeclName, Vec<Ty>)> {
        let expanded = self.expand_alias_ty(ty);
        match expanded.kind() {
            InferTy::Class(head, args) => Some((head.clone(), args.to_vec())),
            _ => None,
        }
    }

    /// A source class under construction: at `pinned` arguments when the
    /// head was an alias (the object is then the class the alias denotes),
    /// else at the object's own written or inferred ones.
    #[expect(clippy::too_many_arguments)]
    fn infer_source_object(
        &mut self,
        body: &ExprBody,
        object: ExprId,
        expected: &Expectation<'db>,
        type_name: &baml_base::Path,
        class: baml_compiler2_hir::loc::ClassLoc<'db>,
        pinned: Option<Vec<Ty>>,
        fields: &[ObjectExprField],
        spreads: &[baml_compiler2_ast::SpreadField],
    ) -> Ty {
        let db = self.db;
        let class_name = crate::lower::class_qualified_name(db, class);
        if baml_type::type_kind::is_type_kind_class_decl(self.lang(), &class_name) {
            for field in fields {
                self.infer_expr(body, field.value, &Expectation::None);
            }
            for spread in spreads {
                self.infer_expr(body, spread.expr, &Expectation::None);
            }
            self.report(PendingDiag::CannotConstructReflectionKind {
                expr: object,
                class_name,
            });
            return Ty::error();
        }
        if let Some(companion) =
            baml_type::type_kind::builtin_companion_of_decl(self.lang(), &class_name)
        {
            for field in fields {
                self.infer_expr(body, field.value, &Expectation::None);
            }
            for spread in spreads {
                self.infer_expr(body, spread.expr, &Expectation::None);
            }
            self.report(PendingDiag::CannotConstructBuiltinCompanion {
                expr: object,
                class_name,
                companion,
            });
            return Ty::error();
        }
        let class_data = baml_compiler2_hir::item_data::class_data(db, class);
        if class_data.rust_type.is_some() {
            return self.refuse_opaque_construction(body, object, class_name, fields, spreads);
        }
        let field_types = crate::lower::class_field_types(db, class);
        let generic_count = class_data.generic_params.len();
        let generic_names: Vec<baml_type::ParamTy> = crate::lower::class_generic_frame(db, class);
        let through_alias = pinned.is_some();
        let mut instantiation = match pinned {
            Some(pinned) => pinned,
            None => self.instantiation_args(object, &generic_names, None),
        };
        instantiation.truncate(generic_count);
        while instantiation.len() < generic_count {
            instantiation.push(self.table.new_var_ty());
        }
        self.register_class_bounds(class, &instantiation, object);
        // The object's head: the written spelling, or through an alias the class
        // the alias denotes.
        let object_head = if through_alias {
            class_name.clone()
        } else {
            let short = type_name.leaf();
            self.lower.qualify_definition(
                baml_compiler2_hir::contributions::Definition::Class(class),
                short,
            )
        };
        let hints = self.constructor_arg_hints(expected, &object_head, &instantiation);
        for field in fields {
            let name = &field.name;
            let value = field.value;
            match field_types.iter().find(|(field, _)| field == name) {
                Some((_, field_ty)) => {
                    let field_ty = crate::impls::interned_ty(field_ty);
                    self.check_object_field(
                        body,
                        value,
                        &field_ty,
                        &instantiation,
                        hints.as_deref(),
                    );
                }
                None => {
                    // An INTERFACE field of an implemented interface is not
                    // a constructor key - interface fields are satisfied by
                    // class-owned fields (or explicit `field as class_field`
                    // links). Name the backing class field, and still type
                    // the value against it so a wrong value ALSO reports
                    // (both diagnostics carry signal).
                    if let Some(class_field) = self.constructor_interface_field_link(class, name) {
                        self.report(PendingDiag::InterfaceFieldInConstruction {
                            object,
                            name: name.clone(),
                            class_field: class_field.clone(),
                        });
                        match field_types.iter().find(|(field, _)| *field == class_field) {
                            Some((_, field_ty)) => {
                                let field_ty = crate::impls::interned_ty(field_ty);
                                self.check_object_field(
                                    body,
                                    value,
                                    &field_ty,
                                    &instantiation,
                                    hints.as_deref(),
                                );
                            }
                            None => {
                                self.infer_expr(body, value, &Expectation::None);
                            }
                        }
                        continue;
                    }
                    self.infer_expr(body, value, &Expectation::None);
                    let shorthand = field.syntax == PropertySyntax::Shorthand;
                    let class_name = crate::lower::qualify_def(
                        db,
                        baml_compiler2_hir::contributions::Definition::Class(class),
                        &baml_compiler2_hir::item_data::class_data(db, class).name,
                    );
                    self.report(PendingDiag::UnknownObjectField {
                        object,
                        value,
                        class_name,
                        declared: field_types.iter().map(|(field, _)| field.clone()).collect(),
                        name: name.clone(),
                        shorthand,
                    });
                }
            }
        }
        self.report_missing_required_object_fields(
            object,
            &class_name,
            &field_types,
            &instantiation,
            fields,
            !spreads.is_empty(),
        );
        let object_ty = crate::lower::class_ty(self.lang(), object_head, instantiation);
        // A spread source must BE the constructed class at the same
        // arguments (fields are invariant slots): checking against the
        // object's own type both enforces that and lets `Left {
        // ...source }` solve open instantiation slots from the source.
        for spread in spreads {
            self.check_expr(body, spread.expr, &object_ty);
        }
        object_ty
    }

    /// A class literal for a `rust class`. Only the class's own native
    /// functions create its state, so the literal is refused. The members are
    /// still walked, so their own errors report.
    fn refuse_opaque_construction(
        &mut self,
        body: &ExprBody,
        object: ExprId,
        class_name: baml_type::DeclName,
        fields: &[ObjectExprField],
        spreads: &[baml_compiler2_ast::SpreadField],
    ) -> Ty {
        for member in fields {
            self.infer_expr(body, member.value, &Expectation::None);
        }
        for spread in spreads {
            self.infer_expr(body, spread.expr, &Expectation::None);
        }
        self.report(PendingDiag::CannotConstructOpaqueClass {
            expr: object,
            class_name,
        });
        Ty::error()
    }

    /// A served class under construction: at `pinned` arguments when the
    /// head was an alias, else at the object's own written or inferred
    /// ones.
    #[expect(clippy::too_many_arguments)]
    fn infer_exported_object(
        &mut self,
        body: &ExprBody,
        object: ExprId,
        expected: &Expectation<'db>,
        class: crate::extern_loc::ExternClassLoc<'db>,
        pinned: Option<Vec<Ty>>,
        fields: &[ObjectExprField],
        spreads: &[baml_compiler2_ast::SpreadField],
    ) -> Ty {
        let db = self.db;
        let row = crate::extern_loc::extern_class_row(db, class);
        let class_name = class.head(db).clone();
        let generic_params = row.generic_params;
        let generic_param_bounds = row.generic_param_bounds;
        if baml_type::type_kind::is_type_kind_class_decl(self.lang(), &class_name) {
            for field in fields {
                self.infer_expr(body, field.value, &Expectation::None);
            }
            for spread in spreads {
                self.infer_expr(body, spread.expr, &Expectation::None);
            }
            self.report(PendingDiag::CannotConstructReflectionKind {
                expr: object,
                class_name,
            });
            return Ty::error();
        }
        if let Some(companion) =
            baml_type::type_kind::builtin_companion_of_decl(self.lang(), &class_name)
        {
            for field in fields {
                self.infer_expr(body, field.value, &Expectation::None);
            }
            for spread in spreads {
                self.infer_expr(body, spread.expr, &Expectation::None);
            }
            self.report(PendingDiag::CannotConstructBuiltinCompanion {
                expr: object,
                class_name,
                companion,
            });
            return Ty::error();
        }
        let exported_fields = match row.body {
            crate::extern_loc::ClassRowBody::RustType(_) => {
                return self.refuse_opaque_construction(body, object, class_name, fields, spreads);
            }
            crate::extern_loc::ClassRowBody::Fields(fields) => fields,
        };
        let mut instantiation = match pinned {
            Some(pinned) => pinned,
            None => self.instantiation_args(object, generic_params, None),
        };
        instantiation.truncate(generic_params.len());
        while instantiation.len() < generic_params.len() {
            instantiation.push(self.table.new_var_ty());
        }
        for (index, param) in generic_params.iter().enumerate() {
            let Some(arg) = instantiation.get(param.index() as usize) else {
                continue;
            };
            for bound in generic_param_bounds.get(index).into_iter().flatten() {
                let bound = InferInterface::from_constraint(bound);
                let interface = InferInterface::new(
                    bound.name.clone(),
                    bound
                        .generics
                        .iter()
                        .map(|ty| substitute_params(ty, &instantiation))
                        .collect::<Vec<_>>()
                        .into_boxed_slice(),
                    bound
                        .associated_types
                        .iter()
                        .map(|(name, ty)| (name.clone(), substitute_params(ty, &instantiation)))
                        .collect(),
                );
                self.register_obligation(obligations::Obligation::implements(
                    arg.clone(),
                    interface,
                    object,
                    obligations::GoalPurpose::Bound,
                ));
            }
        }
        let field_types: Vec<(baml_type::Name, Ty)> = exported_fields
            .iter()
            .map(|(name, ty, _)| (name.clone(), Ty::from_plain(ty)))
            .collect();
        let hints = self.constructor_arg_hints(expected, &class_name, &instantiation);
        for field in fields {
            let name = &field.name;
            let value = field.value;
            if let Some((_, field_ty)) = field_types.iter().find(|(field, _)| field == name) {
                self.check_object_field(body, value, field_ty, &instantiation, hints.as_deref());
            } else {
                self.infer_expr(body, value, &Expectation::None);
                let shorthand = field.syntax == PropertySyntax::Shorthand;
                self.report(PendingDiag::UnknownObjectField {
                    object,
                    value,
                    class_name: class_name.clone(),
                    declared: field_types.iter().map(|(field, _)| field.clone()).collect(),
                    name: name.clone(),
                    shorthand,
                });
            }
        }
        let plain_field_types: Vec<(baml_type::Name, baml_type::Ty)> = exported_fields
            .iter()
            .map(|(name, ty, _)| (name.clone(), ty.clone()))
            .collect();
        self.report_missing_required_object_fields(
            object,
            &class_name,
            &plain_field_types,
            &instantiation,
            fields,
            !spreads.is_empty(),
        );
        let object_ty = crate::lower::class_ty(self.lang(), class_name, instantiation);
        for spread in spreads {
            self.check_expr(body, spread.expr, &object_ty);
        }
        object_ty
    }

    /// Member access in value position. Inspection site: the receiver must
    /// resolve enough to look inside (rustc's `structurally_resolve`
    /// discipline). Class fields first; then methods on any receiver kind,
    /// as full signatures (self included) with the receiver pinning the
    /// class generics and fresh variables for the method's own - value
    /// position has no turbofish.
    fn field_access(&mut self, at: ExprId, base_ty: &Ty, member: &baml_type::Name) -> Ty {
        let (ty, resolution) = self.field_access_resolved(at, base_ty, member);
        if let Some(resolution) = resolution {
            self.write_member_resolution(at, resolution);
        }
        ty
    }

    fn report_bare_output_format_reference(&mut self, expr: ExprId, function: FunctionRef<'db>) {
        let Some(class) = callable_owner_type(self.db, function) else {
            return;
        };
        let is_output_format = callable_display_name(self.db, function).as_str() == "output_format"
            && self.lang().is(baml_base::LangPackage::Ai, class.root())
            && match class.name().as_str() {
                "Context" => class.namespace().is_empty(),
                "SpecCtx" => class
                    .namespace()
                    .iter()
                    .map(baml_type::Name::as_str)
                    .eq(["internal"]),
                _ => false,
            };
        if is_output_format {
            self.report(PendingDiag::BareOutputFormatReference { expr });
        }
    }

    /// Class-owned fields have the same precedence in value and callee position.
    fn class_field_access(
        &mut self,
        receiver: &Ty,
        member: &baml_type::Name,
    ) -> Option<(Ty, Option<MemberResolution<'db, Ty>>)> {
        let InferTy::Class(qtn, args) = receiver.kind() else {
            return None;
        };
        if let Some(baml_compiler2_hir::contributions::Definition::Class(class)) =
            self.facts.definition_of(qtn)
            && let Some((_, field_ty)) = crate::lower::class_field_types(self.db, class)
                .iter()
                .find(|(field, _)| field == member)
        {
            return Some((
                substitute_params(&crate::impls::interned_ty(field_ty), args),
                Some(MemberResolution::Field {
                    class: DeclRef::Source(class),
                    field: member.clone(),
                }),
            ));
        }
        if let Some(class) = mounted_class_loc(self.db, qtn)
            && let Some((_, field_ty, _)) = extern_class_row(self.db, class)
                .body
                .fields()
                .iter()
                .find(|(field, ..)| field == member)
        {
            return Some((
                substitute_params(&Ty::from_plain(field_ty), args),
                Some(MemberResolution::Field {
                    class: DeclRef::External(class),
                    field: member.clone(),
                }),
            ));
        }
        None
    }

    /// The resolution core behind [`InferenceContext::field_access`]:
    /// hands the resolution BACK instead of recording, so the union arm
    /// can drop its per-member recursion's resolutions (one expression,
    /// one recorded entry) and `member_callee` can key a call's entry on
    /// the CALLEE expression rather than the anchor.
    fn field_access_resolved(
        &mut self,
        at: ExprId,
        base_ty: &Ty,
        member: &baml_type::Name,
    ) -> (Ty, Option<MemberResolution<'db, Ty>>) {
        // `structurally_resolve` expands weak aliases, so `json`
        // answers as its union and an alias-of-class answers as the
        // class - every arm below sees the target.
        let resolved = self.structurally_resolve(base_ty);
        if let Ok(slot) = member.as_str().parse::<usize>() {
            if let InferTy::Tuple(elements) = resolved.kind() {
                if let Some(element) = elements.get(slot) {
                    return (element.clone(), None);
                }
                self.report(PendingDiag::TupleIndexOutOfRange {
                    expr: at,
                    index: i64::try_from(slot).unwrap_or(i64::MAX),
                    tuple: resolved,
                    variant: None,
                });
                return (Ty::error(), None);
            }
        }
        if let Some(field) = self.class_field_access(&resolved, member) {
            return field;
        }
        // A union behaves as the intersection existential over the
        // interfaces every arm provides (TIR's rule): `member` resolves
        // through the SINGLE shared interface that declares it -
        // inference sugar for `union.upcast<I>().member`, `Self` bound to the
        // union itself. An arm's own class fields/methods are never
        // reachable (they need not agree across arms); zero shared
        // declarers report "no common interface", two or more are
        // ambiguous.
        if let InferTy::Union(members) = resolved.kind() {
            let members = members.to_vec();
            return self.union_member_access(at, &resolved, &members, member);
        }
        if let Some(candidate) =
            crate::method_resolution::lookup_method(self.db, &self.facts, &resolved, member)
        {
            // An own method does not arbitrate an interface clash (E0121)
            // - see the callee road's twin check.
            if let Some((sources, is_field, includes_inherent)) =
                crate::method_resolution::concrete_member_ambiguity(
                    self.db,
                    self.viewer(),
                    &self.facts,
                    &resolved,
                    member,
                )
            {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::AmbiguousMember {
                        expr: at,
                        base: resolved.clone(),
                        member: member.clone(),
                        sources,
                        is_field,
                        includes_inherent,
                    });
                }
                return (Ty::error(), None);
            }
            let crate::method_resolution::MethodCandidate { method, class_args } = candidate;
            if self.reject_selfless_inherent_method(method, member, at) {
                return (Ty::error(), None);
            }
            if !self.suppressed(Suppress::MemberProbe) {
                self.report_bare_output_format_reference(at, method);
            }
            let class_count = class_args.len();
            let mut instantiation = class_args;
            // A VALUE reference: an own generic nothing solves is reported
            // as the unspecialized value (`GenericFunctionValueNotSpecialized`,
            // which names the fix), not as an uninferred slot.
            let own: Vec<Ty> = callable_signature(self.db, method)
                .generic_params
                .iter()
                .map(|param| self.fresh_generic_arg(param))
                .collect();
            let has_own = !own.is_empty();
            instantiation.extend(own);
            // r-a registers required obligations at EVERY value
            // instantiation, whatever the spelling - a method read as a
            // VALUE obligates its own generics' bounds exactly as a
            // call would (add_required_obligations_for_value_path).
            self.register_callable_instantiation(method, &instantiation, at);
            if has_own && !self.suppressed(Suppress::MemberProbe) {
                // The bound value carries its own instantiation: the
                // receiver supplies the owner prefix at run time.
                self.write_call_type_args(at, &instantiation, class_count);
            }
            return (
                bind_receiver(instantiate_callable_signature(
                    self.db,
                    method,
                    &instantiation,
                )),
                Some(MemberResolution::Method {
                    callee: MethodCallee::Inherent(method),
                    receiver: Receiver::Bound,
                }),
            );
        }
        match crate::method_resolution::lookup_interface_member(
            self.db,
            self.viewer(),
            &self.facts,
            &resolved,
            member,
        ) {
            crate::method_resolution::InterfaceMemberLookup::Found(interface_member) => {
                if self.reject_selfless_instance_member(&interface_member, member, at) {
                    return (Ty::error(), None);
                }
                let resolution =
                    self.declarer_resolution(&interface_member.declarer, member, Receiver::Bound);
                return (
                    self.interface_member_value(interface_member, at),
                    resolution,
                );
            }
            crate::method_resolution::InterfaceMemberLookup::Ambiguous { sources, is_field } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::AmbiguousMember {
                        expr: at,
                        base: resolved.clone(),
                        member: member.clone(),
                        sources,
                        is_field,
                        includes_inherent: false,
                    });
                }
                return (Ty::error(), None);
            }
            crate::method_resolution::InterfaceMemberLookup::FieldRequiresProjection {
                interface,
            } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::FieldRequiresProjection {
                        expr: at,
                        base: resolved.clone(),
                        member: member.clone(),
                        interface,
                    });
                }
                // Reported above: `Error` taints the expression so the
                // missing view is not restated as a type mismatch.
                return (Ty::error(), None);
            }
            crate::method_resolution::InterfaceMemberLookup::SelfRestricted {
                interface,
                position,
            } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::SelfRestrictedMember {
                        expr: at,
                        interface,
                        member: member.clone(),
                        position,
                    });
                }
                return (Ty::error(), None);
            }
            crate::method_resolution::InterfaceMemberLookup::NotFound => {}
        }
        // A definitely-missing member on a KNOWN base reports; an error
        // base is a cascade of an earlier failure (rustc's
        // tainted_by_errors discipline), and a PROBE leaves the report to
        // its committed frame. A var-carrying base is no cascade: it is
        // not inferred yet, and the `Error` returned here is permanent,
        // so it must report (rustc's E0282) rather than reach lowering.
        // `unknown` reports too: it is a first-class user type that must
        // be narrowed before member access, not an error sentinel.
        if !self.suppressed(Suppress::MemberProbe) && !resolved.has_error() {
            // The report owns the receiver's open classes.
            self.table.taint_vars_in(&resolved);
            self.report(if resolved.has_infer() {
                PendingDiag::ReceiverTypeMustBeKnown {
                    expr: at,
                    member: member.clone(),
                }
            } else {
                PendingDiag::UnresolvedMember {
                    expr: at,
                    base: resolved.clone(),
                    member: member.clone(),
                }
            });
        }
        (Ty::error(), None)
    }

    /// The one realized declaring-interface view a UNION receiver's
    /// field access dispatches through, when every member matches an
    /// impl of the SAME realized interface declaring `field` - proper
    /// dyn dispatch (rust's `dyn Trait` field-object shape; TIR's
    /// union-receiver rule). Any member without a unique matching view,
    /// or two members with different realized views, resolves nothing:
    /// absent, so MIR falls back, never a wrong view.
    /// Member access on a UNION receiver in value position: resolve
    /// through the single interface every arm shares, or report which of
    /// the three failure shapes applies (no common declarer, ambiguous
    /// declarers, `Self`-restricted method).
    fn union_member_access(
        &mut self,
        at: ExprId,
        union_ty: &Ty,
        members: &[Ty],
        member: &baml_type::Name,
    ) -> (Ty, Option<MemberResolution<'db, Ty>>) {
        match crate::method_resolution::lookup_union_member(
            self.db,
            self.viewer(),
            &self.facts,
            union_ty,
            members,
            member,
        ) {
            crate::method_resolution::UnionMemberLookup::Found(interface_member) => {
                if self.reject_selfless_instance_member(&interface_member, member, at) {
                    return (Ty::error(), None);
                }
                let resolution =
                    self.declarer_resolution(&interface_member.declarer, member, Receiver::Bound);
                (
                    self.interface_member_value(interface_member, at),
                    resolution,
                )
            }
            crate::method_resolution::UnionMemberLookup::AssociatedTypeConflict {
                is_method,
                types,
            } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::UnionAssociatedTypeConflict {
                        expr: at,
                        base: union_ty.clone(),
                        member: member.clone(),
                        is_method,
                        types,
                    });
                }
                (Ty::error(), None)
            }
            crate::method_resolution::UnionMemberLookup::Ambiguous { sources, is_field } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::AmbiguousMember {
                        expr: at,
                        base: union_ty.clone(),
                        member: member.clone(),
                        sources,
                        is_field,
                        includes_inherent: false,
                    });
                }
                (Ty::error(), None)
            }
            crate::method_resolution::UnionMemberLookup::SelfRestricted {
                interface,
                position,
            } => {
                if !self.suppressed(Suppress::MemberProbe) {
                    self.report(PendingDiag::SelfRestrictedMember {
                        expr: at,
                        interface,
                        member: member.clone(),
                        position,
                    });
                }
                (Ty::error(), None)
            }
            crate::method_resolution::UnionMemberLookup::NoCommonInterface => {
                // An unsolved arm contributes no interfaces, so the miss may
                // only mean "not inferred yet" - still a permanent `Error`.
                if !self.suppressed(Suppress::MemberProbe) && !union_ty.has_error() {
                    // The report owns the receiver's open classes.
                    self.table.taint_vars_in(union_ty);
                    self.report(if union_ty.has_infer() {
                        PendingDiag::ReceiverTypeMustBeKnown {
                            expr: at,
                            member: member.clone(),
                        }
                    } else {
                        PendingDiag::UnionNoCommonInterface {
                            expr: at,
                            base: union_ty.clone(),
                            member: member.clone(),
                        }
                    });
                }
                (Ty::error(), None)
            }
        }
    }

    /// The recorded resolution for an interface member's declarer, when
    /// one applies (the concrete-field backing link is not resolved yet -
    /// no entry rather than a wrong one).
    // A method for call-site symmetry with the other resolution writers.
    #[expect(clippy::unused_self)]
    fn declarer_resolution(
        &self,
        declarer: &crate::method_resolution::MemberDeclarer<'db>,
        member: &baml_type::Name,
        receiver: Receiver,
    ) -> Option<MemberResolution<'db, Ty>> {
        use crate::method_resolution::MemberDeclarer;
        match declarer {
            MemberDeclarer::VirtualField {
                interface,
                realized,
                field_index,
            } => Some(MemberResolution::InterfaceVirtualField {
                interface: *interface,
                view: realized.existential(),
                field_index: *field_index,
                field: member.clone(),
            }),
            MemberDeclarer::VirtualMethod {
                interface,
                realized,
                ..
            } => Some(MemberResolution::Method {
                callee: MethodCallee::Virtual {
                    interface: *interface,
                    view: realized.existential(),
                    method: member.clone(),
                },
                receiver,
            }),
            MemberDeclarer::ImplMethod {
                block,
                func,
                frame_type_args,
            } => Some(MemberResolution::Method {
                callee: MethodCallee::Concrete {
                    impl_block: *block,
                    func: *func,
                    frame_type_args: frame_type_args.clone(),
                },
                receiver,
            }),
            MemberDeclarer::ImplField { .. } => None,
        }
    }

    /// If `name` is a FIELD declared by an interface this class
    /// implements, the class field backing it (`field as class_field`
    /// link, else the same name). `None` when no implemented interface
    /// declares it. The class's impls are enumerated like every other
    /// receiver's, through the impl registry.
    fn constructor_interface_field_link(
        &self,
        class: baml_compiler2_hir::loc::ClassLoc<'db>,
        name: &baml_type::Name,
    ) -> Option<baml_type::Name> {
        let db = self.db;
        let pkg = baml_compiler2_hir::file_package::file_package(db, class.file(db));
        let pkg_items = baml_compiler2_hir::package::package_items(db, pkg.root);
        let self_ty = crate::lower::class_self_ty(db, class);
        for resolved in crate::impls::impls_for_type(db, pkg.root, &self_ty) {
            // Field links are source data (an interface with fields is
            // implemented in-body, so the block is in this compilation).
            let crate::impls::ResolvedImplFacts::Source {
                block: impl_loc, ..
            } = resolved.facts
            else {
                continue;
            };
            let block = baml_compiler2_hir::item_data::impl_block_data(db, impl_loc);
            let Some(interface) = crate::interfaces::resolve_ref_to_interface(
                db,
                &block.type_refs,
                block.interface_target,
                pkg_items,
                &pkg.namespace_path,
            ) else {
                continue;
            };
            let declares = baml_compiler2_hir::item_data::interface_data(db, interface)
                .fields
                .iter()
                .any(|field| field.name == *name);
            if !declares {
                continue;
            }
            let link = block
                .field_links
                .iter()
                .find(|link| link.interface_field == *name)
                .map(|link| link.class_field.clone())
                .unwrap_or_else(|| name.clone());
            return Some(link);
        }
        None
    }

    /// A realized interface rendered for a diagnostic's `upcast<I>()` hint: a
    /// local name inside a namespaced body spells its full `root...` path
    /// (the unqualified spelling may not resolve there), and generic args
    /// ride along so same-interface-different-args sources stay distinct
    /// (TIR's `qualified_interface_display`).
    /// Where the language packages are installed.
    fn lang(&self) -> baml_base::LangRoots {
        baml_compiler2_hir::package::lang_roots(self.db)
    }

    /// A declaration of an installed language package, or `None` when that
    /// package is not installed — in which case nothing it declares exists
    /// and the rule asking for it does not apply.
    fn lang_decl(
        &self,
        package: baml_base::LangPackage,
        namespace: &[&str],
        name: &str,
    ) -> Option<baml_type::DeclName> {
        let root = self.lang().get(package)?;
        Some(baml_type::DeclName::in_root(
            root,
            namespace
                .iter()
                .copied()
                .map(baml_type::Name::new)
                .collect(),
            baml_type::Name::new(name),
        ))
    }

    /// A function of an installed language package, by that package's
    /// IDENTITY — the road for every path the compiler itself writes
    /// (`baml.json.to`, `baml.regex.new`), which no name in the body's scope
    /// can capture. `None` when the package is not installed or declares no
    /// such function.
    fn lang_value(
        &self,
        package: baml_base::LangPackage,
        namespace: &[&str],
        name: &str,
    ) -> Option<ResolvedValue<'db>> {
        let root = self.lang().get(package)?;
        let segments: Vec<baml_type::Name> = std::iter::once(package.manifest_name())
            .chain(namespace.iter().copied())
            .chain(std::iter::once(name))
            .map(baml_type::Name::new)
            .collect();
        self.lower.resolve_value(PathHead::Lang(root), &segments)
    }

    /// The interface existential `package.namespace.name`, or the error
    /// sentinel when the package is not installed.
    fn lang_interface_ty(
        &self,
        package: baml_base::LangPackage,
        namespace: &[&str],
        name: &str,
    ) -> Ty {
        match self.lang_decl(package, namespace, name) {
            Some(decl) => Ty::intern(InferTy::Interface(decl, Box::new([]), Box::new([]))),
            None => Ty::error(),
        }
    }

    /// The viewpoint this body's diagnostics spell types from: its own file,
    /// so a type reads as the file's source writes it.
    fn viewpoint(&self) -> crate::render::Viewpoint<'db> {
        crate::render::Viewpoint::for_file(self.db, self.owner_file)
    }

    /// The package this body belongs to: what its member lookups can see and
    /// the viewpoint its diagnostics render from.
    fn viewer(&self) -> baml_base::SourceRoot {
        baml_compiler2_hir::file_package::file_package(self.db, self.owner_file).root
    }

    fn qualified_interface_display(&self, iface: &baml_type::interned::InferInterface) -> String {
        let qtn = &iface.name;
        let vp = self.viewpoint();
        // The hint is source the reader pastes, so the interface is spelled
        // as source in this file writes it; one the file cannot write (no
        // edge to its package) is shown as the viewpoint displays it.
        let base = match vp.source_path(qtn) {
            Ok(path) => path,
            Err(_) => qtn.spell(&vp),
        };
        if iface.generics.is_empty() {
            base
        } else {
            let args = iface
                .generics
                .iter()
                .map(|arg| rendered_plain(arg).spell(&self.viewpoint()))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{base}<{args}>")
        }
    }

    /// An interface member in VALUE position: no turbofish, so a default
    /// method's own generics instantiate fresh; methods bind their
    /// receiver. Shared by field access and the `default.` value road.
    /// Whether a resolved interface METHOD takes a `self` receiver. A
    /// `self`-less method is an associated function, not an instance member:
    /// it is reachable through the type-qualified spellings only (Rust's
    /// E0599 "associated function, not method" split), because the receiver
    /// spellings' lowering passes the receiver as `self` — which a
    /// `self`-less callee has no slot for.
    fn interface_member_takes_self(
        &self,
        member: &crate::method_resolution::InterfaceMember<'db>,
    ) -> bool {
        use crate::method_resolution::MemberDeclarer;
        match &member.declarer {
            MemberDeclarer::VirtualMethod { method, .. }
            | MemberDeclarer::ImplMethod { func: method, .. } => {
                callable_takes_self(self.db, *method)
            }
            // Fields have no receiver-vs-associated split.
            MemberDeclarer::VirtualField { .. } | MemberDeclarer::ImplField { .. } => true,
        }
    }

    /// Reject a `self`-less interface method reached through a VALUE receiver
    /// (`f.make(5)`, `f.upcast<I>().make()`, union receivers): returns `true` and
    /// reports when the member is such a method. See
    /// [`Self::interface_member_takes_self`] for why this cannot be allowed
    /// to slide (the receiver would be passed into the first real parameter).
    /// A class-INHERENT static (`function make(seed: int) -> Widget`) reached
    /// through a value receiver. Rejected for the same reason its interface
    /// twin is: the receiver contributes nothing the call needs, and reading
    /// it as one is what allowed it to be smuggled into the first real
    /// parameter. `Widget.make(..)` is the spelling.
    fn reject_selfless_inherent_method(
        &mut self,
        method: FunctionRef<'db>,
        member_name: &baml_type::Name,
        at: ExprId,
    ) -> bool {
        if callable_takes_self(self.db, method) {
            return false;
        }
        if !self.suppressed(Suppress::MemberProbe) {
            // An in-class `implements` method resolves as an ordinary class
            // candidate, so this road — not the member-lookup one — is where a
            // CONCRETE receiver's interface static lands. Name its interface
            // when it has one; `None` is reserved for genuinely inherent
            // statics, whose spelling is the owning type.
            let interface_name = match method {
                DeclRef::Source(method) => self.declaring_interface_of_method(method),
                // A served package's static: its row's declaring interface
                // is not on the row, so the message stays the general one.
                DeclRef::External(_) => None,
            };
            self.report(PendingDiag::SelflessInstanceMember {
                expr: at,
                interface_name,
                member: member_name.clone(),
            });
        }
        true
    }

    /// The interface a resolved member was declared by, for the diagnostic
    /// that names it. Both METHOD declarers can answer: a symbolic receiver
    /// carries the interface directly, and a concrete one carries the impl's
    /// method, whose interface target is recorded (an adopted default body
    /// is owned by the interface itself). The FIELD declarers cannot occur
    /// here — the only caller has already required `member.is_method`.
    fn member_declaring_interface(
        &self,
        declarer: &crate::method_resolution::MemberDeclarer<'db>,
    ) -> Option<baml_type::Name> {
        use crate::method_resolution::MemberDeclarer;

        match declarer {
            MemberDeclarer::VirtualMethod { interface, .. } => Some(match interface {
                DeclRef::Source(interface) => self.interface_short_name(*interface),
                DeclRef::External(interface) => interface.head(self.db).name().clone(),
            }),
            MemberDeclarer::ImplMethod { func, .. } => match func {
                DeclRef::Source(func) => self.declaring_interface_of_method(*func),
                // A served row's dispatch slot names its interface.
                DeclRef::External(func) => match func.slot(self.db) {
                    crate::callable::ExternalCallTarget::Interface { interface, .. } => {
                        Some(interface.name().clone())
                    }
                    crate::callable::ExternalCallTarget::Free { .. }
                    | crate::callable::ExternalCallTarget::Method { .. } => None,
                },
            },
            // FIELD declarers cannot reach here — the only caller has already
            // required `member.is_method`.
            MemberDeclarer::VirtualField { .. } | MemberDeclarer::ImplField { .. } => None,
        }
    }

    fn interface_short_name(
        &self,
        interface: baml_compiler2_hir::loc::InterfaceLoc<'db>,
    ) -> baml_type::Name {
        baml_compiler2_hir::item_data::interface_data(self.db, interface)
            .name
            .clone()
    }

    /// The interface a METHOD belongs to, from the method alone: an inherited
    /// default body is owned by the interface, and a method written inside an
    /// `implements` block records that block's interface target. `None` for a
    /// genuinely inherent method, which no interface declares.
    ///
    /// Keyed on the method rather than the resolution because BOTH `self`-less
    /// rejections need the answer and reach it differently — a member lookup
    /// hands back a declarer, while an in-class `implements` method resolves
    /// as an ordinary class candidate with no declarer at all.
    fn declaring_interface_of_method(
        &self,
        func: baml_compiler2_hir::loc::FunctionLoc<'db>,
    ) -> Option<baml_type::Name> {
        if let Some(baml_compiler2_hir::item_data::MethodOwner::Interface(interface)) =
            baml_compiler2_hir::item_data::method_owner(self.db, func)
        {
            return Some(self.interface_short_name(interface));
        }
        let target =
            baml_compiler2_hir::item_data::method_interface_target(self.db, func).as_ref()?;
        let target_ty = self.lower.lower_type_ref_at(
            &target.type_refs,
            target.target,
            crate::lower::TypePosition::ConstraintHead,
        );
        match &target_ty {
            baml_type::LoweringTy::Interface(name, ..) => Some(name.name().clone()),
            _ => None,
        }
    }

    /// A `self`-less member reached through a VALUE receiver. Rejected
    /// whatever the receiver's kind — concrete, existential, or union: the
    /// value contributes nothing the call needs, and reading it as a receiver
    /// is what let it be smuggled into the first real parameter. The
    /// type-qualified spellings are the only roads, so the receiver itself is
    /// not a parameter here.
    fn reject_selfless_instance_member(
        &mut self,
        member: &crate::method_resolution::InterfaceMember<'db>,
        member_name: &baml_type::Name,
        at: ExprId,
    ) -> bool {
        if !member.is_method || self.interface_member_takes_self(member) {
            return false;
        }
        if !self.suppressed(Suppress::MemberProbe) {
            let interface_name = self.member_declaring_interface(&member.declarer);
            self.report(PendingDiag::SelflessInstanceMember {
                expr: at,
                interface_name,
                member: member_name.clone(),
            });
        }
        true
    }

    fn interface_member_value(
        &mut self,
        interface_member: crate::method_resolution::InterfaceMember<'db>,
        at: ExprId,
    ) -> Ty {
        if let Some(crate::method_resolution::PendingOwnGenerics {
            callable,
            prefix,
            arms,
        }) = interface_member.pending_own
        {
            // A VALUE reference, reported as the unspecialized value (see
            // the inherent method value road), not as an uninferred slot;
            // its bounds are judged here, as a call's are at the call.
            let own: Vec<Ty> = callable_signature(self.db, callable)
                .generic_params
                .iter()
                .map(|param| self.fresh_generic_arg(param))
                .collect();
            let owner_count = prefix.len();
            let has_own = !own.is_empty();
            let mut instantiation = prefix;
            instantiation.extend(own);
            self.register_callable_instantiation(callable, &instantiation, at);
            if has_own && !self.suppressed(Suppress::MemberProbe) {
                // The bound value carries its own instantiation, as the
                // inherent method value road records it: the receiver (or
                // `default`'s adopted frame) supplies the owner prefix.
                self.write_call_type_args(at, &instantiation, owner_count);
            }
            return bind_receiver(crate::method_resolution::instantiate_member_signature(
                self.db,
                &self.facts,
                callable,
                &instantiation,
                arms.as_deref(),
            ));
        }
        // Same rule as the call road: a `self`-less method binds nothing.
        if interface_member.is_method && self.interface_member_takes_self(&interface_member) {
            return bind_receiver(interface_member.ty);
        }
        interface_member.ty
    }

    /// The expectation's SHAPE for aggregate-literal adoption: nominal
    /// aliases expanded through the oracle (fuel-bounded), so the
    /// recursive `baml.json.json` union answers structurally.
    fn expectation_shape(&mut self, expected: &Expectation<'db>) -> Option<Ty> {
        let ty = expected.only_has_type()?.clone();
        Some(self.structurally_resolve(&ty))
    }

    /// The type an alias head denotes, for the tiers that need a type's
    /// SHAPE - the recursive `baml.json.json` union answers structurally.
    fn expand_alias_ty(&self, ty: &Ty) -> Ty {
        crate::impls::expand_alias_head(ty, &self.facts)
    }

    /// Recursively expands `GenericTypeAlias` occurrences (bounded by `fuel`)
    /// so structural unification in `eq_piece` sees through transparent
    /// generic aliases without touching non-generic (potentially recursive)
    /// `TypeAlias` heads.
    fn expand_generic_aliases_deep(&self, ty: &Ty, fuel: u8) -> Ty {
        if fuel == 0 {
            return ty.clone();
        }
        if matches!(ty.kind(), InferTy::GenericTypeAlias(..)) {
            let expanded = self.expand_alias_ty(ty);
            if expanded == *ty {
                return expanded;
            }
            return self.expand_generic_aliases_deep(&expanded, fuel - 1);
        }
        ty.map_children(|child| self.expand_generic_aliases_deep(child, fuel))
    }

    /// The sole concrete function type at a callback root: `ty` itself, or
    /// the unique function member nested through unions and type aliases.
    ///
    /// A lambda literal can use that signature even when the other union arms
    /// are non-callable values (`string | Callback`, for example). Multiple
    /// function arms remain ambiguous and provide no context. The traversal is
    /// fuel-bounded because recursive aliases are valid types but cannot offer
    /// a finite unique callback shape.
    fn callback_root_fn(&mut self, ty: &Ty) -> Option<Ty> {
        fn collect(
            this: &mut InferenceContext<'_>,
            ty: &Ty,
            callback: &mut Option<Ty>,
            fuel: u8,
        ) -> bool {
            if fuel == 0 {
                return false;
            }
            let expanded = this.expand_alias_ty(ty);
            match expanded.kind() {
                InferTy::Function { .. } => {
                    if callback.is_some() {
                        return false;
                    }
                    *callback = Some(expanded);
                    true
                }
                InferTy::Union(members) => {
                    let members = members.to_vec();
                    members
                        .iter()
                        .all(|member| collect(this, member, callback, fuel.saturating_sub(1)))
                }
                InferTy::TypeAlias(..) | InferTy::GenericTypeAlias(..) => false,
                _ => true,
            }
        }

        let mut callback = None;
        collect(self, ty, &mut callback, 16)
            .then_some(callback)
            .flatten()
    }

    /// The element an ARRAY literal adopts from its expectation: the
    /// expected list itself, or the UNIQUE list member of an expected
    /// union - expected-type propagation into aggregates (r-a's
    /// coercion to the expectation). Arrays are INVARIANT (spec:
    /// Variance), so this adoption is what makes `[1, 2, 3]` a
    /// `json[]` against the recursive `json` union; an ambiguous
    /// multi-list union adopts nothing and the literal synthesizes.
    fn expected_list_element(&mut self, expected: &Expectation<'db>) -> Option<Ty> {
        let shape = self.expectation_shape(expected)?;
        self.unique_expected_arm(
            &shape,
            |arm| match arm.kind() {
                InferTy::List(element) => Some(element.clone()),
                _ => None,
            },
            PartialEq::eq,
        )
    }

    fn expected_tuple_elements(
        &mut self,
        expected: &Expectation<'db>,
        arity: usize,
    ) -> Option<Vec<Ty>> {
        let shape = self.expectation_shape(expected)?;
        self.unique_expected_arm(
            &shape,
            |arm| match arm.kind() {
                InferTy::Tuple(elements) if elements.len() == arity => Some(elements.to_vec()),
                _ => None,
            },
            PartialEq::eq,
        )
    }

    /// The MAP literal's counterpart of `expected_list_element`.
    fn expected_map_entry(&mut self, expected: &Expectation<'db>) -> Option<(Ty, Ty)> {
        let shape = self.expectation_shape(expected)?;
        self.unique_expected_arm(
            &shape,
            |arm| match arm.kind() {
                InferTy::Map { key, value, .. } => Some((key.clone(), value.clone())),
                _ => None,
            },
            PartialEq::eq,
        )
    }

    /// Types the operand of a `...operand` in a list or map literal and
    /// answers its type as written and its SHAPE: unsolved variables
    /// committed from their bounds, aliases expanded (a recursive alias
    /// exposes its root), unions normalized.
    ///
    /// The operand is typed exactly once, with no expectation. The literal's
    /// own expectation says nothing about the operand as a whole: the
    /// literal is a fresh container, so only the operand's element (or key
    /// and value) types meet it, in [`Self::check_spread_part`]. The throws
    /// and divergence of the operand flow as any subexpression's do.
    fn spread_operand_shape(&mut self, body: &ExprBody, operand: ExprId) -> (Ty, Ty) {
        let ty = self.infer_expr(body, operand, &Expectation::None);
        // The operand's value is consumed here. An implicit unit it carries
        // is a `null` operand, which the shape test rejects by itself.
        self.take_units(operand);
        let shape = self.structurally_resolve(&ty);
        (ty, shape)
    }

    /// The element type a `...operand` contributes to a list literal, or
    /// `None` after reporting that the operand is statically no list.
    ///
    /// Only a type whose shape IS a list qualifies. A nullable list, a union
    /// with any other member (the `baml.json.json` union included),
    /// `unknown`, a map, a class, an interface existential, a type variable
    /// (a bound is an interface, never a list) and a variable inference has
    /// no list evidence for are all rejected: nothing is spread dynamically
    /// and `null` is never read as an empty list. `never` has no values, so
    /// it contributes nothing and is accepted as any diverging element is.
    fn infer_list_spread(&mut self, body: &ExprBody, operand: ExprId) -> Option<Ty> {
        let (ty, shape) = self.spread_operand_shape(body, operand);
        match shape.kind() {
            InferTy::List(element) => Some(element.clone()),
            InferTy::Never => Some(Ty::never()),
            _ => {
                self.reject_spread_operand(operand, ty, &shape, SpreadContainer::List);
                None
            }
        }
    }

    /// The key and value types a `...operand` contributes to a map literal:
    /// the map counterpart of [`Self::infer_list_spread`], with the same
    /// rejections (a class instance is no map, and neither is a list).
    fn infer_map_spread(&mut self, body: &ExprBody, operand: ExprId) -> Option<(Ty, Ty)> {
        let (ty, shape) = self.spread_operand_shape(body, operand);
        match shape.kind() {
            InferTy::Map { key, value, .. } => Some((key.clone(), value.clone())),
            InferTy::Never => Some((Ty::never(), Ty::never())),
            _ => {
                self.reject_spread_operand(operand, ty, &shape, SpreadContainer::Map);
                None
            }
        }
    }

    /// Reports a spread operand that is statically no `container`. An
    /// operand whose own typing already failed stays quiet.
    fn reject_spread_operand(
        &mut self,
        operand: ExprId,
        ty: Ty,
        shape: &Ty,
        container: SpreadContainer,
    ) {
        if ty.has_error() || shape.has_error() {
            return;
        }
        self.report(PendingDiag::InvalidSpreadOperand {
            expr: operand,
            ty,
            container,
        });
    }

    /// Checks one type a spread operand contributes (`part`: a list's
    /// element type, a map's key or value type) against the slot the
    /// literal's expectation gives it: the subtype check a plain element of
    /// that type gets. The mismatch is recorded at the operand and reads as
    /// a spread's, not as a mismatch of the operand's own type.
    fn check_spread_part(
        &mut self,
        operand: ExprId,
        part: &Ty,
        expected: &Ty,
        container: SpreadContainer,
    ) -> bool {
        self.spread_sites.insert(operand, container);
        self.check_fits(operand, part, expected, None)
    }

    /// Whether `expected` gives `expr` a shape to build at: an aggregate
    /// literal needs a unique list/map arm, a lambda a callback arm. Any
    /// other expression takes the expectation as-is.
    fn expectation_shapes(
        &mut self,
        body: &ExprBody,
        expr: ExprId,
        expected: &Expectation<'db>,
    ) -> bool {
        match &body.exprs[expr] {
            Expr::Array { .. } => self.expected_list_element(expected).is_some(),
            Expr::Map { .. } => self.expected_map_entry(expected).is_some(),
            Expr::Tuple { elements } => self
                .expected_tuple_elements(expected, elements.len())
                .is_some(),
            Expr::Lambda(_) => expected
                .only_has_type()
                .cloned()
                .map(|ty| self.structurally_resolve(&ty))
                .and_then(|ty| self.callback_root_fn(&ty))
                .is_some(),
            _ => true,
        }
    }

    /// The arguments a generic constructor's EXPECTED type gives its class:
    /// the unique arm naming the same class, found like the aggregate
    /// literals' arms. Class arguments are invariant, so that arm is the
    /// only instantiation the object can take there.
    fn expected_class_args(
        &mut self,
        expected: &Expectation<'db>,
        head: &baml_type::DeclName,
    ) -> Option<Vec<Ty>> {
        let shape = self.expectation_shape(expected)?;
        self.unique_expected_arm(
            &shape,
            |arm| match arm.kind() {
                InferTy::Class(name, args) if name == head => Some(args.to_vec()),
                _ => None,
            },
            PartialEq::eq,
        )
    }

    /// The instantiation that INFORMS a generic constructor's field values:
    /// each still-open slot takes the argument the expected type gives the
    /// same class. `Box {value: [1]}` returned as `Box<(int | string)[]>`
    /// then builds `[1]` at `(int | string)[]`, instead of committing it
    /// to `int[]` before the return relates `?T`. `None` when every slot
    /// is already determined or the expectation names no unique arm.
    fn constructor_arg_hints(
        &mut self,
        expected: &Expectation<'db>,
        head: &baml_type::DeclName,
        instantiation: &[Ty],
    ) -> Option<Vec<Ty>> {
        let open: Vec<bool> = instantiation
            .iter()
            .map(|arg| self.table.resolve_completely(arg).has_infer())
            .collect();
        if !open.contains(&true) {
            return None;
        }
        let expected_args = self.expected_class_args(expected, head)?;
        (expected_args.len() == instantiation.len()).then(|| {
            instantiation
                .iter()
                .zip(expected_args)
                .zip(open)
                .map(|((arg, hint), open)| if open { hint } else { arg.clone() })
                .collect()
        })
    }

    /// Checks a constructor field value against its declared type at the
    /// object's `instantiation`. With `hints`, the value is first inferred
    /// against the declared type at the hinted arguments; this only
    /// INFORMS the value (its literals take their shape from it), while
    /// the check that constrains the open slots remains against the
    /// object's own instantiation.
    fn check_object_field(
        &mut self,
        body: &ExprBody,
        value: ExprId,
        field_ty: &Ty,
        instantiation: &[Ty],
        hints: Option<&[Ty]>,
    ) {
        let declared = substitute_params(field_ty, instantiation);
        match hints {
            Some(hints) => {
                let hint = substitute_params(field_ty, hints);
                let ty = self.infer_expr_with_hint(body, value, Some(&hint));
                self.check_inferred(value, ty, &declared, None);
            }
            None => {
                self.check_expr(body, value, &declared);
            }
        }
    }

    /// The single arm of `ty` that `pick` accepts, looking through nested
    /// unions and type aliases. An optional `json` expectation is
    /// `baml.json.json | null`, so resolving only the outer union would
    /// leave the recursive JSON alias hiding its list and map arms. Two
    /// distinct accepted arms are ambiguous and give no context.
    ///
    /// Each instantiated alias application expands at most once per recursion
    /// path (with a finite depth backstop for non-regular cycles like
    /// `Bad<T> = Bad<T[]>`), so both sibling union arms and nested applications
    /// of the same generic alias with different arguments (e.g.
    /// `Opt<Opt<string[]>>`) are visited while cycles terminate cleanly.
    fn unique_expected_arm<T>(
        &self,
        ty: &Ty,
        pick: impl Fn(&Ty) -> Option<T>,
        same: impl Fn(&T, &T) -> bool,
    ) -> Option<T> {
        const MAX_ALIAS_EXPAND_DEPTH: usize = 64;

        fn search<T>(
            this: &InferenceContext<'_>,
            ty: &Ty,
            pick: &impl Fn(&Ty) -> Option<T>,
            same: &impl Fn(&T, &T) -> bool,
            expanded: &mut Vec<Ty>,
            found: &mut Option<T>,
        ) -> bool {
            match ty.kind() {
                InferTy::TypeAlias(name) => {
                    if expanded.len() >= MAX_ALIAS_EXPAND_DEPTH || expanded.contains(ty) {
                        return true;
                    }
                    expanded.push(ty.clone());
                    let ok = match baml_type::normalize::TypeContext::alias_def(&this.facts, name) {
                        Some(expansion) => search(
                            this,
                            &Ty::from_plain(&expansion),
                            pick,
                            same,
                            expanded,
                            found,
                        ),
                        None => true,
                    };
                    expanded.pop();
                    ok
                }
                InferTy::GenericTypeAlias(name, args) => {
                    if expanded.len() >= MAX_ALIAS_EXPAND_DEPTH || expanded.contains(ty) {
                        return true;
                    }
                    expanded.push(ty.clone());
                    let ok = match baml_type::normalize::TypeContext::generic_alias_template(
                        &this.facts,
                        name,
                    ) {
                        Some((params, body)) => {
                            let bindings: FxHashMap<baml_type::ParamTy, Ty> =
                                params.into_iter().zip(args.iter().cloned()).collect();
                            let expansion = Ty::from_plain(&body).substitute_bindings(&bindings);
                            search(this, &expansion, pick, same, expanded, found)
                        }
                        None => true,
                    };
                    expanded.pop();
                    ok
                }
                InferTy::Union(members) => {
                    let members = members.to_vec();
                    members
                        .iter()
                        .all(|member| search(this, member, pick, same, expanded, found))
                }
                _ => match pick(ty) {
                    Some(arm) if found.as_ref().is_some_and(|prior| !same(prior, &arm)) => false,
                    Some(arm) => {
                        *found = Some(arm);
                        true
                    }
                    None => true,
                },
            }
        }

        let mut found = None;
        search(self, ty, &pick, &same, &mut Vec::new(), &mut found)
            .then_some(found)
            .flatten()
    }

    fn template_param_root(&self, name: &baml_type::Name) -> bool {
        self.template_param_ty(name).is_some()
    }

    /// The top-level `let` a path's leading segments name, read from `head`,
    /// with how many segments name it: a plain path's first segment, an item
    /// of the current namespace (`x`), or the SHORTEST `<namespace*>.<item>`
    /// after a package head (`root.ns.x`, `dep.ns.x`).
    fn global_base(
        &self,
        head: PathHead,
        segments: &[baml_type::Name],
    ) -> Option<(crate::extern_loc::GlobalRef<'db>, usize)> {
        // A plain head names an item of this namespace in one segment; a
        // package head is followed by `<namespace*>.<item>`.
        let lengths = match head {
            PathHead::Plain => 1..=1,
            PathHead::Package(_) | PathHead::Lang(_) => 2..=segments.len(),
        };
        lengths.into_iter().find_map(|len| {
            match self.lower.resolve_value(head, &segments[..len])? {
                ResolvedValue::Source(Definition::Let(binding)) => {
                    Some((DeclRef::Source(binding), len))
                }
                // A package served from its interface: the exported row
                // stands in for the declaration, as for its functions.
                ResolvedValue::ExternalLet(binding) => Some((DeclRef::External(binding), len)),
                ResolvedValue::Source(_) | ResolvedValue::External(_) => None,
            }
        })
    }

    /// The value declared outside any body that a path starts with: the enum
    /// variant that its shortest prefix names, or else a global. With the
    /// value's type, which is `None` (after diagnosing) for a global whose
    /// type depends on itself.
    fn value_base(
        &mut self,
        head: PathHead,
        segments: &[baml_type::Name],
    ) -> Option<(PathBase<'db>, Option<Ty>)> {
        let variant = (2..=segments.len()).find_map(|len| {
            let (enum_loc, variant) = self.enum_variant_at(head, &segments[..len])?;
            let ty = self.variant_ty(enum_loc, &variant);
            let base = PathBase::Variant {
                enum_loc,
                variant,
                segments: len,
            };
            Some((base, Some(ty)))
        });
        variant.or_else(|| {
            let (binding, segments) = self.global_base(head, segments)?;
            let ty = self.global_value_ty(binding);
            Some((PathBase::Global { binding, segments }, ty))
        })
    }

    /// The type a read of global `binding` has: its annotation when it has
    /// one — read without inferring the initializer, which is what lets an
    /// annotated global appear in its own initializer's call graph — else
    /// the initializer's type, widened like any binding site.
    ///
    /// `None` (after diagnosing) when an unannotated global's type depends
    /// on itself.
    fn global_value_ty(&mut self, binding: crate::extern_loc::GlobalRef<'db>) -> Option<Ty> {
        let binding = match binding {
            DeclRef::Source(binding) => binding,
            DeclRef::External(binding) => {
                return Some(Ty::from_plain(
                    &crate::extern_loc::extern_let_row(self.db, binding).ty,
                ));
            }
        };
        if let Some(declared) = crate::lower::let_declared_type(self.db, binding) {
            return Some(Ty::from_plain(declared));
        }
        if self.owner == BodyOwnerId::Let(binding) || let_owner_is_in_flight(self.db, binding) {
            // A source global's type can only depend on itself through
            // references its initializer (or a function it reaches) makes,
            // and each of those is an initialization edge: the cycle is
            // reported once, deterministically, as E0181 by
            // `crate::globals`. Reporting it here too would be order-
            // dependent and would advise an annotation that cannot help.
            return None;
        }
        // The initializer's own type is the EXPRESSION type, so a fresh
        // literal arrives unwidened - `let n = 5` would bind `5` and
        // `n.to_string()` would be E0007 on a type with no members. A
        // top-level let is a binding site like any other, so
        // `global_value_type` widens it (an annotation is how a global opts
        // out), and the package interface exports the same type.
        crate::globals::global_value_type(self.db, binding).map(|ty| Ty::from_plain(&ty))
    }

    /// Whether a path starts at a tagged-template body parameter: its first
    /// segment names one, and the path is read in scope at all — a path the
    /// compiler wrote into a language package (`PathHead::Lang`) is not.
    fn template_param_heads(&self, head: PathHead, segments: &[baml_type::Name]) -> bool {
        match head {
            PathHead::Lang(_) => false,
            PathHead::Package(_) | PathHead::Plain => segments
                .first()
                .is_some_and(|root| self.template_param_root(root)),
        }
    }

    fn qualified_path_root_is_top_level_let(&self, segments: &[baml_type::Name]) -> bool {
        segments.len() > 1
            && segments.first().is_some_and(|root| {
                matches!(
                    self.lower
                        .resolve_value(PathHead::Plain, std::slice::from_ref(root)),
                    Some(ResolvedValue::Source(Definition::Let(_)))
                )
            })
    }

    /// Whether a path expression names a local binding or parameter (which
    /// shadows any package-level name at a call site). Keyed under
    /// `current_scope`: a lambda body's expressions live in the semantic
    /// index under the LAMBDA's scope, not the owner's.
    fn path_resolves_locally(&self, expr: ExprId) -> bool {
        matches!(self.path_resolution(expr), Some(PathResolution::Local(_)))
    }

    /// HIR's recorded reading of a value path's first segment.
    fn path_resolution(&self, expr: ExprId) -> Option<PathResolution> {
        self.metadata_key(expr)
            .and_then(|key| self.index.path_resolution(key))
    }

    /// The head an ITEM reading of a value path is read from: HIR's
    /// recorded reading when no binding claims the path. A binding-headed
    /// path is read as an item in exactly one case — a top-level `let`
    /// spelled like a package path (`qualified_path_root_is_top_level_let`)
    /// — and then the head is the one its name has.
    fn item_head(&self, expr: ExprId, segments: &[baml_type::Name]) -> PathHead {
        match self.path_resolution(expr) {
            Some(PathResolution::Item(head)) => head,
            Some(PathResolution::Local(_)) | None => self.lower.path_head(segments),
        }
    }

    /// The `BindingId` a pattern introduces, searched within the current
    /// owner's scope subtree (`PatIds` are per-body arenas; the subtree
    /// restriction keeps other bodies' ids apart). The reverse of
    /// `LocalBinding.bind_pattern`, for bindings introduced by non-let
    /// constructs (catch clauses).
    fn binding_for_pattern(&self, pattern: baml_compiler2_ast::PatId) -> Option<BindingId> {
        let owner = self.owner_scope?;
        let descendants = self
            .index
            .scopes
            .get(owner.index() as usize)?
            .descendants
            .clone();
        let subtree = std::iter::once(owner).chain(
            (descendants.start.index()..descendants.end.index())
                .map(baml_compiler2_hir::scope::FileScopeId::new),
        );
        for scope_id in subtree {
            let bindings = self.index.scope_bindings.get(scope_id.index() as usize)?;
            for (index, binding) in bindings.bindings.iter().enumerate() {
                if binding.bind_pattern == pattern {
                    return Some(BindingId::local(scope_id, index));
                }
            }
        }
        None
    }

    /// Resolves a path expression to a local binding or a parameter through
    /// the semantic index. Owner parameters come from the lowered signature;
    /// lambda parameters from the signatures `infer_lambda` deduced.
    /// Non-local names go through `resolve_value_path`.
    fn infer_path(&mut self, expr: ExprId) -> Ty {
        let Some(key) = self.metadata_key(expr) else {
            return Ty::error();
        };
        match self.index.path_resolution(key) {
            Some(PathResolution::Local(binding_id)) => match binding_id.kind {
                BindingKind::Local(_) => {
                    // The flow overlay wins over the declared/widened
                    // binding type (narrowed within a match arm).
                    if let Some(narrowed) = self.flow.get(&binding_id) {
                        return narrowed.clone();
                    }
                    self.index
                        .local_binding(binding_id)
                        .and_then(|binding| self.result.type_of_pat.get(&binding.bind_pattern))
                        .cloned()
                        .unwrap_or_else(Ty::error)
                }
                BindingKind::Parameter(param_index) => {
                    if let Some(narrowed) = self.flow.get(&binding_id) {
                        return narrowed.clone();
                    }
                    let params = if Some(binding_id.scope) == self.owner_scope {
                        Some(&self.param_tys)
                    } else {
                        self.lambda_params.get(&binding_id.scope)
                    };
                    params
                        .and_then(|params| params.get(param_index))
                        .cloned()
                        .unwrap_or_else(|| {
                            debug_assert!(
                                false,
                                "a parameter the index resolved has a lowered type \
                                 ({binding_id:?}, index {param_index})"
                            );
                            Ty::error()
                        })
                }
            },
            // The index said the path resolves locally; anything else here
            // is an inconsistency between the index and this walk, which the
            // runtime lowering boundary refuses loudly in release builds.
            Some(PathResolution::Item(_)) | None => {
                debug_assert!(
                    false,
                    "infer_path is only reached for a locally resolving path"
                );
                Ty::error()
            }
        }
    }

    /// One body-position annotation, lowered and hole-instantiated - the
    /// single entry for every type written inside a body (let ascriptions,
    /// lambda signature slots, turbofish go through `instantiation_args`).
    fn lower_body_annotation(&mut self, type_ref: BodyTypeRefId) -> Ty {
        if let Some(cached) = self.annotation_cache.get_mut(&type_ref) {
            if self.silent_probe_depth == 0 && !cached.diags_emitted {
                cached.diags_emitted = true;
                self.journals
                    .pending_diags
                    .extend(std::mem::take(&mut cached.diags));
            }
            return cached.ty.clone();
        }
        let diags_start = self.journals.pending_diags.len();
        let (lowered, diagnostics) = self.lower_body_annotation_type_ref(type_ref);
        self.queue_body_lowering_diagnostics(diagnostics);
        // Written-type well-formedness (rustc's wfcheck at body
        // annotations): generic arguments must satisfy their heads'
        // declared bounds. Hole-carrying annotations defer to `finish`
        // so their holes solve first and then every head (generic aliases,
        // classes, interfaces) has its declared bounds checked.
        let mut instantiated = self.instantiate_holes(&lowered, HoleAnchor::TypeRef(type_ref));
        if lowered.contains_hole() {
            let scoped_bounds = self
                .scoped_type_bindings
                .iter()
                .filter(|binding| !binding.bounds.is_empty())
                .map(|binding| (binding.parameter.clone(), binding.bounds.clone()))
                .collect();
            let mut extra_alias_checks = Vec::new();
            instantiated = self.complete_preserved_hole_interface_aliases(
                &instantiated,
                type_ref,
                &mut extra_alias_checks,
            );
            self.deferred_annotation_wf.push(DeferredAnnotationWf {
                type_ref,
                ty: instantiated.clone(),
                extra_alias_checks,
                scoped_bounds,
            });
        } else {
            self.check_body_type_ref_wf(type_ref, &lowered);
        }
        let in_probe = self.silent_probe_depth > 0;
        let cached = CachedAnnotation {
            ty: instantiated.clone(),
            diags: if in_probe {
                self.journals.pending_diags.split_off(diags_start)
            } else {
                Vec::new()
            },
            diags_emitted: !in_probe,
        };
        self.annotation_cache.insert(type_ref, cached);
        instantiated
    }

    fn check_body_type_ref_wf(&mut self, type_ref: BodyTypeRefId, lowered: &baml_type::LoweringTy) {
        let owner_env = self.owner_wf_scope_env();
        // A bounded `let type` binding in scope carries its own bounds.
        let mut scoped_bounds = self
            .scoped_type_bindings
            .iter()
            .filter(|binding| !binding.bounds.is_empty())
            .peekable();
        let env = if scoped_bounds.peek().is_none() {
            std::borrow::Cow::Borrowed(owner_env)
        } else {
            let mut env = owner_env.clone();
            env.extend(
                scoped_bounds.map(|binding| (binding.parameter.clone(), binding.bounds.clone())),
            );
            std::borrow::Cow::Owned(env)
        };
        for error in crate::interfaces::type_generic_bound_errors(self.db, &env, lowered) {
            self.report(PendingDiag::AnnotWf { type_ref, error });
        }
    }

    fn owner_wf_scope_env(&self) -> &FxHashMap<baml_type::ParamTy, Vec<baml_type::Interface>> {
        self.wf_scope_env
            .get_or_init(|| match self.owner_function() {
                Some(function) => crate::lower::function_generic_bounds(self.db, function)
                    .into_iter()
                    .collect(),
                None => FxHashMap::default(),
            })
    }

    /// Existential completion for bounded generic interface aliases preserved
    /// through lowering because they carried `_` holes — both unpinned
    /// (`let x: A<_> = v`) and pinned (`let x: A<_, Item = string> = v`) where
    /// `type A<T extends Marker> = I<T>`. Every unfolded alias application is
    /// recorded in `extra_alias_checks` (sharing the exact same `InferVar`s) so
    /// `deferred_annotation_wf` enforces `A`'s declared bounds once holes
    /// solve, while the binding receives the completed existential interface
    /// (written pins validated, defaulted pins filled, missing required pins
    /// reported).
    fn complete_preserved_hole_interface_aliases(
        &mut self,
        ty: &Ty,
        type_ref: baml_compiler2_hir::body_type_refs::BodyTypeRefId,
        extra_alias_checks: &mut Vec<Ty>,
    ) -> Ty {
        let (alias_qtn, alias_args, written_pins) = match ty.kind() {
            InferTy::GenericTypeAlias(qtn, args) => (qtn.clone(), args.clone(), None),
            InferTy::Interface(qtn, args, pins)
                if crate::lower::is_type_alias_qtn(self.db, qtn) =>
            {
                (qtn.clone(), args.clone(), Some(pins.clone()))
            }
            InferTy::Interface(iface_qtn, iface_args, existing_pins) => {
                let iface_qtn = iface_qtn.clone();
                let iface_args: Vec<Ty> = iface_args
                    .iter()
                    .map(|a| {
                        self.complete_preserved_hole_interface_aliases(
                            a,
                            type_ref,
                            extra_alias_checks,
                        )
                    })
                    .collect();
                let pins: Vec<(Name, Ty)> = existing_pins
                    .iter()
                    .map(|(n, t)| {
                        (
                            n.clone(),
                            self.complete_preserved_hole_interface_aliases(
                                t,
                                type_ref,
                                extra_alias_checks,
                            ),
                        )
                    })
                    .collect();
                return self
                    .complete_interface_existential_pins(
                        iface_qtn.clone(),
                        iface_args.clone(),
                        pins.clone(),
                        false,
                        type_ref,
                    )
                    .unwrap_or_else(|| {
                        Ty::intern(InferTy::Interface(
                            iface_qtn,
                            iface_args.into(),
                            pins.into(),
                        ))
                    });
            }
            _ => {
                return ty.map_children(|child| {
                    self.complete_preserved_hole_interface_aliases(
                        child,
                        type_ref,
                        extra_alias_checks,
                    )
                });
            }
        };
        let completed_args: Vec<Ty> = alias_args
            .iter()
            .map(|a| {
                self.complete_preserved_hole_interface_aliases(a, type_ref, extra_alias_checks)
            })
            .collect();
        let has_written_pins = written_pins.is_some();
        let completed_written: Vec<(Name, Ty)> = written_pins
            .map(|pins| {
                pins.iter()
                    .map(|(n, t)| {
                        (
                            n.clone(),
                            self.complete_preserved_hole_interface_aliases(
                                t,
                                type_ref,
                                extra_alias_checks,
                            ),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default();
        let alias_ty = Ty::intern(InferTy::GenericTypeAlias(alias_qtn, completed_args.into()));
        if has_written_pins {
            extra_alias_checks.push(alias_ty.clone());
        }
        let expanded = self.expand_alias_ty(&alias_ty);
        if let InferTy::Interface(iface_qtn, iface_args, existing_pins) = expanded.kind() {
            let iface_qtn = iface_qtn.clone();
            let iface_args: Vec<Ty> = iface_args
                .iter()
                .map(|a| {
                    self.complete_preserved_hole_interface_aliases(a, type_ref, extra_alias_checks)
                })
                .collect();
            let mut pins: Vec<(Name, Ty)> = existing_pins
                .iter()
                .map(|(n, t)| {
                    (
                        n.clone(),
                        self.complete_preserved_hole_interface_aliases(
                            t,
                            type_ref,
                            extra_alias_checks,
                        ),
                    )
                })
                .collect();
            pins.extend(completed_written);
            if let Some(completed) = self.complete_interface_existential_pins(
                iface_qtn.clone(),
                iface_args.clone(),
                pins.clone(),
                has_written_pins,
                type_ref,
            ) {
                if !has_written_pins {
                    extra_alias_checks.push(alias_ty);
                }
                return completed;
            }
            if has_written_pins {
                pins.sort_by(|(a, _), (b, _)| a.cmp(b));
                return Ty::intern(InferTy::Interface(
                    iface_qtn,
                    iface_args.into(),
                    pins.into(),
                ));
            }
        } else if has_written_pins {
            return expanded;
        }
        alias_ty
    }

    fn complete_interface_existential_pins(
        &mut self,
        iface_qtn: baml_type::DeclName,
        iface_args: Vec<Ty>,
        raw_pins: Vec<(Name, Ty)>,
        validate_written_pins: bool,
        type_ref: baml_compiler2_hir::body_type_refs::BodyTypeRefId,
    ) -> Option<Ty> {
        let meta = crate::lower::interface_assoc_meta(self.db, &iface_qtn)?;
        if !validate_written_pins && meta.associated_types.is_empty() {
            return None;
        }
        let mut errors = Vec::new();
        let mut pins = if validate_written_pins {
            let declared: Vec<Name> = meta
                .associated_types
                .iter()
                .map(|(n, _)| n.clone())
                .collect();
            let validated =
                crate::lower::validate_interface_pins(&iface_qtn, &declared, raw_pins, &mut errors);
            if !validated.is_empty() {
                let plain_args: Vec<baml_type::Ty> = iface_args
                    .iter()
                    .map(|arg| {
                        ClosedTy::try_from(arg).map_or(baml_type::Ty::Error, |c| c.to_plain())
                    })
                    .collect();
                let plain_pins: Vec<(Name, baml_type::Ty)> = validated
                    .iter()
                    .filter_map(|(name, ty)| {
                        ClosedTy::try_from(ty)
                            .ok()
                            .map(|c| (name.clone(), c.to_plain()))
                    })
                    .collect();
                if !plain_pins.is_empty() {
                    let lowered = baml_type::Ty::Interface(
                        iface_qtn.clone(),
                        plain_args.into(),
                        plain_pins.into(),
                    );
                    errors.extend(crate::lower::bound_binding_violations(self.db, &lowered));
                }
            }
            validated
        } else {
            raw_pins
        };
        crate::lower::complete_existential_pins(
            &iface_qtn,
            &meta.associated_types,
            &mut pins,
            Ty::error,
            |default, so_far| {
                let self_ty = Ty::intern(InferTy::Interface(
                    iface_qtn.clone(),
                    iface_args.clone().into(),
                    so_far.to_vec().into(),
                ));
                let mut bindings: FxHashMap<baml_type::ParamTy, Ty> = meta
                    .generic_params
                    .iter()
                    .cloned()
                    .zip(iface_args.iter().cloned())
                    .collect();
                bindings.insert(meta.self_param.clone(), self_ty);
                Ty::from_plain(default).substitute_bindings(&bindings)
            },
            &mut errors,
        );
        for error in errors {
            self.report(PendingDiag::AnnotWf { type_ref, error });
        }
        Some(Ty::intern(InferTy::Interface(
            iface_qtn,
            iface_args.into(),
            pins.into(),
        )))
    }

    /// Re-checks generic-argument bounds for hole-carrying body annotations
    /// once the fulfillment fixpoint has solved their holes. Any hole that
    /// stayed unsolved maps back to `LoweringTy::Infer` (skipped by
    /// `type_generic_bound_errors`, already diagnosed as `CannotInferType`).
    fn check_deferred_annotation_wf(&mut self) {
        let deferred = std::mem::take(&mut self.deferred_annotation_wf);
        if deferred.is_empty() {
            return;
        }
        let owner_env = self.owner_wf_scope_env().clone();
        for DeferredAnnotationWf {
            type_ref,
            ty,
            extra_alias_checks,
            scoped_bounds,
        } in deferred
        {
            let env = if scoped_bounds.is_empty() {
                std::borrow::Cow::Borrowed(&owner_env)
            } else {
                let mut env = owner_env.clone();
                env.extend(scoped_bounds);
                std::borrow::Cow::Owned(env)
            };
            let mut reported = Vec::new();
            for (idx, check_ty) in std::iter::once(ty).chain(extra_alias_checks).enumerate() {
                let lowering_ty = ty_to_lowering_ty(&self.table.resolve_completely(&check_ty));
                for error in
                    crate::interfaces::type_generic_bound_errors(self.db, &env, &lowering_ty)
                {
                    if idx == 0 || !reported.contains(&error) {
                        reported.push(error.clone());
                        self.report(PendingDiag::AnnotWf { type_ref, error });
                    }
                }
            }
        }
    }

    /// The `process_user_written_ty` funnel (rust-analyzer's discipline):
    /// lowering is pure and emits var-less hole nodes for `_`; the inference
    /// side instantiates each hole as a fresh table variable, filled from
    /// context.
    fn instantiate_holes(&mut self, ty: &baml_type::LoweringTy, at: HoleAnchor) -> Ty {
        self.ingest_lowered(ty, IngestHoles::Anchored(at))
    }

    /// The lowering→inference ingestion: intern the closed structure, and
    /// let the policy decide what each `_` hole becomes. Both policies mint
    /// a fresh table variable — they differ in whether the hole is legal
    /// (annotation positions record it in `hole_vars` for unsolved-hole
    /// reporting) or immediately diagnosed (expression positions, an
    /// unconditional E0147).
    fn ingest_lowered(&mut self, ty: &baml_type::LoweringTy, policy: IngestHoles) -> Ty {
        if let baml_type::LoweringTy::Infer = ty {
            return match policy {
                IngestHoles::Anchored(at) => {
                    let var_ty = self.table.new_var_ty();
                    if let InferTy::InferVar { var, .. } = var_ty.kind() {
                        self.hole_vars.push((*var, at));
                    }
                    var_ty
                }
                IngestHoles::ExprPosition(expr) => {
                    self.report(PendingDiag::ExprPositionHole { expr });
                    // The report above owns the class, whatever it merges
                    // into: nothing it leaves undetermined reports again.
                    let var_ty = self.table.new_var_ty();
                    self.table.taint_vars_in(&var_ty);
                    var_ty
                }
            };
        }
        match baml_type::Ty::try_from(ty) {
            // No holes below: the interned ingestion is total.
            Ok(closed) => Ty::from_plain(&closed),
            Err(_) => self.ingest_lowered_slow(ty, policy),
        }
    }

    /// The hole-carrying slow path of [`Self::ingest_lowered`]: rebuild the
    /// recursive shapes interned with each child re-ingested. Leaves never
    /// reach here (a leaf is closed, so the fast path takes it).
    fn ingest_lowered_slow(&mut self, ty: &baml_type::LoweringTy, policy: IngestHoles) -> Ty {
        use baml_type::LoweringTy as LoweringTyShape;
        let kind = match ty {
            LoweringTyShape::List(inner) => InferTy::List(self.ingest_lowered(inner, policy)),
            LoweringTyShape::Map { key, value } => InferTy::Map {
                key: self.ingest_lowered(key, policy),
                value: self.ingest_lowered(value, policy),
            },
            LoweringTyShape::Union(members) => InferTy::Union(
                members
                    .iter()
                    .map(|member| self.ingest_lowered(member, policy))
                    .collect(),
            ),
            LoweringTyShape::Tuple(elements) => InferTy::Tuple(
                elements
                    .iter()
                    .map(|element| self.ingest_lowered(element, policy))
                    .collect(),
            ),
            LoweringTyShape::Class(name, args) => InferTy::Class(
                name.clone(),
                args.iter()
                    .map(|arg| self.ingest_lowered(arg, policy))
                    .collect(),
            ),
            LoweringTyShape::GenericTypeAlias(name, args) => InferTy::GenericTypeAlias(
                name.clone(),
                args.iter()
                    .map(|arg| self.ingest_lowered(arg, policy))
                    .collect(),
            ),
            LoweringTyShape::Interface(name, args, pins) => InferTy::Interface(
                name.clone(),
                args.iter()
                    .map(|arg| self.ingest_lowered(arg, policy))
                    .collect(),
                pins.iter()
                    .map(|(name, ty)| (name.clone(), self.ingest_lowered(ty, policy)))
                    .collect(),
            ),
            LoweringTyShape::Function {
                params,
                ret,
                throws,
            } => InferTy::Function {
                params: params
                    .iter()
                    .map(|param| baml_type::interned::InferFunctionParamTy {
                        name: param.name.clone(),
                        ty: self.ingest_lowered(&param.ty, policy),
                        mode: param.mode,
                    })
                    .collect(),
                ret: self.ingest_lowered(ret, policy),
                throws: self.ingest_lowered(throws, policy),
            },
            LoweringTyShape::Future(value, error) => InferTy::Future(
                self.ingest_lowered(value, policy),
                self.ingest_lowered(error, policy),
            ),
            LoweringTyShape::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => InferTy::AssociatedTypeProjection {
                base: self.ingest_lowered(base, policy),
                interface: baml_type::interned::InferInterface::new(
                    interface.name.clone(),
                    interface
                        .generics
                        .iter()
                        .map(|arg| self.ingest_lowered(arg, policy))
                        .collect(),
                    interface
                        .associated_types
                        .iter()
                        .map(|(name, ty)| (name.clone(), self.ingest_lowered(ty, policy)))
                        .collect(),
                ),
                member: member.clone(),
            },
            _ => unreachable!("closed leaves take the ingest fast path"),
        };
        Ty::intern(kind)
    }

    /// [`Self::instantiate_holes`] for EXPRESSION-position type arguments
    /// (turbofish, generic-apply values, upcast targets): a written `_`
    /// there is a hard E0147 outright - TIR's rule; expression positions
    /// have no annotation slot for inference to fill (`is Show<_>` /
    /// `.upcast<Show<_>>()` are ascriptions with no local source). The hole
    /// still instantiates as a fresh var so inference proceeds for
    /// RECOVERY, but the diagnostic is unconditional and immediate,
    /// never dependent on whether the var happens to solve.
    fn reject_expr_position_holes(&mut self, ty: &baml_type::LoweringTy, at: ExprId) -> Ty {
        self.ingest_lowered(ty, IngestHoles::ExprPosition(at))
    }

    /// `base catch (e) { arms }` / `catch_all` / `catch_all_panics`:
    /// narrowing on the ERROR channel, one road for every clause kind. The
    /// protected expression's effects collect into their own channel; the
    /// clause binding takes their union, and arms subtract what
    /// they provably handle (the pattern set-subtraction machinery). A clause
    /// whose kind [`requires_error_coverage`] reports what its arms left
    /// (E0062) and clears diagnosed input residuals; partial catches propagate
    /// residuals. Own arm errors enter the outer channel. The result joins the base value with the arm
    /// values.
    ///
    /// [`requires_error_coverage`]: baml_compiler2_ast::CatchClauseKind::requires_error_coverage
    fn infer_catch(
        &mut self,
        body: &ExprBody,
        catch_expr: ExprId,
        base: ExprId,
        clause: &baml_compiler2_ast::CatchClause,
        expected: &Expectation<'db>,
    ) -> Ty {
        // An exception can leave the base at any point (a defer there
        // included), so an arm knows nothing of what the base writes. Arms
        // exclude each other, and a throw from one goes past this clause.
        let mut entry_flow = self.flow.clone();
        for binding in self.assigned_bindings(body, base) {
            entry_flow.remove(&binding);
        }
        let branch_expectation = expected.adjust_for_branches(&mut self.table);
        // Each chained catch is a nested base expression. Its residual and
        // handler-arm throws enter this channel, so this handler can catch
        // both. Throws from this handler's own arms stay in the outer channel.
        // Caught values need not satisfy the enclosing callable's contract.
        self.throws_channels.push(ThrowsChannel::default());
        // Execution proceeds past the catch when the base completes or when
        // the arm that takes its throw does. Divergence cannot tell a base
        // that returns from one that throws, so the catch diverges only
        // when the base and every arm do.
        let entry_diverges = self.diverges();
        let base_ty = self.infer_branch(body, base, &branch_expectation);
        let base_diverges = self.diverges();
        let channel = self
            .throws_channels
            .pop()
            .expect("pushed above")
            .contributions;
        // An arm's binding would carry the fact's type past the block that
        // scoped it.
        let channel = self.drop_escaping_effects(channel, None);
        // What the arms leave is re-recorded at `base`. When `base` is a
        // call that carries an E0096 parameter marker, the marker stays only
        // if that call's callee is the sole source of `unknown` in the base:
        // an argument that also throws `unknown` (`f((tool.run)())`) makes
        // the merged fact unattributable.
        if let Some(marker) = self.unknown_throws_params.get(&base).cloned() {
            let mut sole = true;
            for (at, contribution) in &channel {
                if *at == base || self.unknown_throws_params.get(at) == Some(&marker) {
                    continue;
                }
                let finalized = self.finalize_incoming_effect(contribution);
                let resolved = self.table.resolve_completely(&finalized);
                if self.effect_may_be_unknown(&resolved) {
                    sole = false;
                    break;
                }
            }
            if !sole {
                self.unknown_throws_params.remove(&base);
            }
        }
        // Like a `match`, the code after the catch has the facts every path
        // that completes agrees on: the base's, and each arm's.
        let mut exit_flows = Vec::new();
        let base_flow = std::mem::replace(&mut self.flow, entry_flow);
        if base_diverges == Diverges::Maybe {
            exit_flows.push(base_flow);
        }
        // catch discharges a SET of throw FACTS, never a value of a
        // union type (match scrutinizes values; catch removes facts):
        // each contribution finalizes and top-level unions split into
        // their member facts, so per-arm matching and subtraction work
        // at fact grain - which is what "rethrow the rest" means.
        let mut facts: Vec<Ty> = Vec::new();
        for (_, contribution) in &channel {
            let finalized = self.finalize_incoming_effect(contribution);
            if matches!(finalized.kind(), InferTy::Never) {
                continue;
            }
            let resolved = self.table.resolve_completely(&finalized);
            let canonical = self.matrix_scrut(&resolved);
            match canonical.kind() {
                InferTy::Union(members) => {
                    for member in members {
                        if !facts.contains(member) {
                            facts.push(member.clone());
                        }
                    }
                }
                _ => {
                    if !facts.contains(&canonical) {
                        facts.push(canonical);
                    }
                }
            }
        }

        let had_facts = !facts.is_empty();
        let mut arm_tys = vec![base_ty];
        let mut all_arms_diverge = Diverges::Always;
        let clause_facts = facts.clone();
        // Whether an earlier arm in this clause traps every panic (via a
        // wildcard in `catch_all_panics` or a total arm matching
        // `baml.panics.Panic`). A nested catch's own handlers may raise fresh
        // panics even when they trap every panic from their base. Without
        // inferred panic effects, each boundary must cover `baml.panics.Panic`
        // itself.
        let mut traps_every_panic = false;
        let clause_binding_ty = if facts.is_empty() {
            Ty::never()
        } else {
            self.union_of(&facts)
        };
        self.result
            .type_of_pat
            .insert(clause.binding, clause_binding_ty);
        if let Some(context) = clause.stack_trace_binding {
            // The second binding (`catch (e, ctx)`) is the full error
            // CONTEXT - `baml.errors.Context` (the AST field's
            // "stack trace" name understates it; TIR resolves the
            // class). Lookup-gated, fail-safe to Error.
            let context_ty = match self
                .lang_decl(baml_base::LangPackage::Baml, &["errors"], "Context")
                .filter(|context| {
                    matches!(
                        self.facts.definition_of(context),
                        Some(baml_compiler2_hir::contributions::Definition::Class(_))
                    ) || mounted_class_loc(self.db, context).is_some()
                }) {
                Some(context) => crate::lower::class_ty(self.lang(), context, Vec::new()),
                None => Ty::error(),
            };
            self.result.type_of_pat.insert(context, context_ty);
        }
        for &arm_id in &clause.arms {
            let arm = &body.catch_arms[arm_id];
            // The arm's CLAIM: its pattern's own denotation, probed
            // against `unknown` (TIR's probe). The probe is silent -
            // bindings recorded here are overwritten by the walk against
            // the arm's scrutinee, and that walk is the one that reports.
            let pending_before = self.journals.pending_diags.len();
            self.silent_probe_depth += 1;
            let probe = self.lower_pattern(body, arm.pattern, &Ty::intern(InferTy::Unknown));
            self.silent_probe_depth -= 1;
            self.journals.pending_diags.truncate(pending_before);
            // A claim the probe could not decide - an interface pattern
            // whose instantiation only the facts can determine, a name that
            // resolves nowhere - is taken from the walk against everything
            // still reaching the arm instead: it adopts from the facts
            // where `unknown` offered none, and its report names the arm's
            // own world.
            let walked = probe.matched_ty.has_error().then(|| {
                let world = if facts.is_empty() {
                    Ty::never()
                } else {
                    self.union_of(&facts)
                };
                self.lower_pattern(body, arm.pattern, &world)
            });
            let decided = walked.as_ref().unwrap_or(&probe);
            let claim = decided.matched_ty.clone();
            // A refutable pattern (`Foo { x: 1 }`) handles only SOME
            // values of its claimed type, so it discharges nothing - the
            // B-1069 rule `match` applies to its residual.
            let claim_is_total = decided.consumes_matched;
            // A pattern that takes every value (`_`, a bare bind, `Panic |
            // _`) is decided from its syntax: a list pattern's claim on
            // `unknown` is `unknown` too, and takes only the lists.
            let takes_everything = pat::takes_every_value(body, arm.pattern);
            // Fact-by-fact matching: a claim MAY receive every fact it
            // shares values with, and a total claim takes those values from
            // it: all of a fact inside the claim, else the shared ones
            // (`Color.Red | Oops` takes `Color.Red` from `Color`).
            let mut may: Vec<Ty> = Vec::new();
            let mut left: Vec<Ty> = Vec::new();
            for fact in &facts {
                if self.provable_subtype(fact, &claim) {
                    may.push(fact.clone());
                    if !claim_is_total {
                        left.push(fact.clone());
                    }
                    continue;
                }
                let rest = self.narrow_minus(fact, &claim);
                if rest != *fact || self.provable_subtype(&claim, fact) {
                    may.push(fact.clone());
                }
                if !claim_is_total {
                    left.push(fact.clone());
                } else if !matches!(rest.kind(), InferTy::Never) {
                    left.push(rest);
                }
            }
            // The panic side-rule: a claim naming panic types (classes
            // implementing `baml.panics.Panic`, `baml.panics.Panic` itself,
            // sub-interfaces requiring it, or type parameters bounded by it)
            // is ALWAYS live - panics are catchable at runtime but never part
            // of a `throws` contract, so they fold in beside the facts without
            // consulting them.
            // A wildcard or bare bind in a clause whose wildcards trap panics
            // traps every panic (`baml.panics.Panic`), so it is live however
            // many errors earlier arms drained (until an earlier arm already
            // trapped every panic).
            let wildcard_traps_panics = takes_everything && clause.kind.wildcard_traps_panics();
            if wildcard_traps_panics {
                if traps_every_panic {
                    if may.is_empty() && had_facts {
                        self.report(PendingDiag::UnreachableArm {
                            expr: arm.body,
                            warning: true,
                        });
                    }
                } else {
                    if let Some(panic_iface) = self.panic_interface_ty() {
                        may.push(panic_iface);
                    }
                    traps_every_panic = true;
                }
            } else if let Some(panic) = self.panic_subset(&claim) {
                if claim_is_total
                    && self
                        .panic_interface_ty()
                        .is_some_and(|all_panics| self.provable_subtype(&all_panics, &panic))
                {
                    traps_every_panic = true;
                }
                may.push(panic);
            } else if had_facts && may.is_empty() && !claim.has_error() {
                // Earlier arms drained every fact this arm could
                // receive (and it claims no panic): unreachable. An
                // ERRORED claim (unresolved class pattern) judges
                // nothing - its own report stands alone.
                self.report(PendingDiag::UnreachableArm {
                    expr: arm.body,
                    warning: true,
                });
            }
            // The arm's scrutinee: its may-set; else the WRITTEN
            // claim (ruling 3's fallback - an arm no fact reaches
            // still types by what the user wrote; unreachability is
            // S17's warning). A wildcard/bare bind WROTE nothing -
            // its claim probed as `unknown` - so with no facts left
            // its world is `never`, not the top type.
            let outcome = match walked {
                Some(outcome) => outcome,
                None => {
                    let arm_scrut = if may.is_empty() {
                        if takes_everything {
                            Ty::never()
                        } else {
                            claim.clone()
                        }
                    } else {
                        self.union_of(&may)
                    };
                    self.lower_pattern(body, arm.pattern, &arm_scrut)
                }
            };
            // The clause binding NARROWS to the arm's matched type
            // inside the arm body - the match-arm discipline applied
            // to `e` (`Boom => e.m` sees `Boom`, not the whole set).
            let entry_flow = self.flow.clone();
            if let Some(binding) = self
                .binding_for_pattern(clause.binding)
                .and_then(|binding| self.narrowable(binding))
            {
                self.flow.insert(binding, outcome.matched_ty);
            }
            self.set_diverges(Diverges::Maybe);
            let arm_ty = self.infer_branch(body, arm.body, &branch_expectation);
            all_arms_diverge = all_arms_diverge.and(self.diverges());
            exit_flows.extend(self.end_branch(entry_flow));
            arm_tys.push(arm_ty);
            // What is left of the facts is the next arm's world and, at
            // the end, the rethrow.
            facts = left;
        }
        self.set_diverges(entry_diverges.or(base_diverges.and(all_arms_diverge)));
        if let Some(flow) = self.merge_reaching(exit_flows) {
            self.flow = flow;
        }
        if clause.kind.requires_error_coverage() {
            self.judge_catch_coverage(
                catch_expr,
                clause.kind,
                &clause_facts,
                &facts,
                traps_every_panic,
            );
            // The clause promised to handle everything that reached it:
            // nothing it received propagates, reported or not.
            facts.clear();
        }
        for fact in &facts {
            self.record_throw(base, fact);
        }
        let parts = std::iter::once(base)
            .chain(clause.arms.iter().map(|&arm| body.catch_arms[arm].body))
            .zip(&arm_tys)
            .map(|(value, ty)| (ty.clone(), self.take_units(value)))
            .collect();
        let units = self.join_units(parts, expected);
        if !units.is_empty() {
            self.unjudged_units.insert(catch_expr, units);
        }
        self.join(&arm_tys)
    }

    /// E0062 for a clause that must cover what reaches it: `unhandled` are
    /// the error facts its arms left, out of `received`; a clause that must
    /// also cover panics (`catch_all_panics`) requires an arm trapping
    /// `baml.panics.Panic` (explicitly or via `_`) because `baml.panics.Panic`
    /// is an open interface. Errors are spelled widened (a thrown `"oops"` is
    /// a missing `string`), as the `throws` contract reports them.
    fn judge_catch_coverage(
        &mut self,
        at: ExprId,
        kind: baml_compiler2_ast::CatchClauseKind,
        received: &[Ty],
        unhandled: &[Ty],
        traps_every_panic: bool,
    ) {
        if unhandled.iter().any(Ty::has_error) {
            return;
        }
        let mut widened = |facts: &[Ty]| -> Vec<baml_type::Ty> {
            facts
                .iter()
                .flat_map(|fact| {
                    crate::throw_facts::flatten_declared_ty_to_facts(&self.plain_finalized(fact))
                })
                .collect()
        };
        let caught = throws_clause_union(widened(received)).unwrap_or(baml_type::Ty::Never);
        let mut missing: Vec<String> = widened(unhandled)
            .iter()
            .map(|leaf| leaf.spell(&self.viewpoint()))
            .collect();
        if kind.requires_panic_coverage()
            && !traps_every_panic
            && let Some(panic_iface) = self.panic_interface_ty()
        {
            missing.push(self.plain_finalized(&panic_iface).spell(&self.viewpoint()));
        }
        if missing.is_empty() {
            return;
        }
        missing.sort();
        missing.dedup();
        self.report(PendingDiag::NonExhaustiveCatchAll {
            expr: at,
            keyword: kind.keyword(),
            caught,
            missing,
        });
    }

    /// The `baml.panics.Panic` open marker interface type, if `baml` is installed.
    fn panic_interface_ty(&self) -> Option<Ty> {
        let head = crate::layout::panic_interface_head(self.db)?;
        Some(Ty::intern(InferTy::Interface(
            head,
            Box::new([]),
            Box::new([]),
        )))
    }

    /// Whether an already-expanded non-union type is a panic type:
    /// - a class declaring in-body `implements baml.panics.Panic {}`;
    /// - `baml.panics.Panic` or an interface transitively requiring it;
    /// - a type parameter bounded by a panic interface.
    fn is_panic_leaf(&self, ty: &Ty) -> bool {
        match ty.kind() {
            InferTy::Class(qtn, _) => crate::layout::class_head_is_panic(self.db, qtn),
            InferTy::Interface(qtn, _, _) => crate::layout::interface_head_is_panic(self.db, qtn),
            InferTy::TypeVar(param) => self.facts.bounds().get(param).is_some_and(|bounds| {
                bounds
                    .iter()
                    .any(|bound| crate::layout::interface_head_is_panic(self.db, &bound.name))
            }),
            _ => false,
        }
    }

    /// The panic component of a catch claim (alias-aware, union members
    /// collected) - the types an arm may always trap.
    fn panic_subset(&mut self, claim: &Ty) -> Option<Ty> {
        let expanded = self.expand_alias_ty(claim);
        if self.is_panic_leaf(&expanded) {
            return Some(expanded);
        }
        match expanded.kind() {
            InferTy::Union(members) => {
                let members = members.to_vec();
                let panics: Vec<Ty> = members
                    .iter()
                    .filter_map(|member| self.panic_subset(member))
                    .collect();
                if panics.is_empty() {
                    None
                } else {
                    Some(self.union_of(&panics))
                }
            }
            _ => None,
        }
    }

    /// The non-panic component of a thrown type - what a `throw` actually
    /// contributes to the channel.
    ///
    /// The complement of [`Self::panic_subset`]: that one keeps the half a
    /// catch arm may always trap, this one keeps the half a `throws` clause
    /// must account for. `None` means the type was panics all the way down.
    fn non_panic_subset(&mut self, ty: &Ty) -> Option<Ty> {
        let expanded = self.expand_alias_ty(ty);
        if self.is_panic_leaf(&expanded) {
            return None;
        }
        match expanded.kind() {
            InferTy::Union(members) => {
                let members = members.to_vec();
                let rest: Vec<Ty> = members
                    .iter()
                    .filter_map(|member| self.non_panic_subset(member))
                    .collect();
                if rest.is_empty() {
                    None
                } else {
                    Some(self.union_of(&rest))
                }
            }
            _ => Some(expanded),
        }
    }

    /// A caught effect contribution, resolved for the error channel. A
    /// `catch` needs the facts of the effect now, so a still-open effect
    /// class commits from the evidence it has, as at every structure
    /// demand ([`InferenceContext::force_occurring_vars`]).
    ///
    /// That evidence can sit in the bounds of ANOTHER open class.
    /// `run(ident(thrower))` passes a value of type `?F` where
    /// `() -> T throws ?E` is expected: only an upper bound of `?F` names
    /// `?E`, and `?E` gets its own lower bound when `?F` commits and that
    /// bound is related again. The finish fixpoint walks this road at
    /// quiescence; the classes behind this effect walk it here.
    ///
    /// A class that is still open afterwards is read as `never` (the
    /// effect default for a class nothing flows into), and it drops out of
    /// a union so the facts beside it stay.
    fn finalize_incoming_effect(&mut self, ty: &Ty) -> Ty {
        let mut resolved = self.force_occurring_vars(ty);
        while resolved.has_infer() && self.force_classes_naming(&resolved) {
            resolved = self.force_occurring_vars(&resolved);
        }
        if !resolved.has_infer() {
            return resolved;
        }
        // BUG: a class can also be open here WITH evidence. An explicit type
        // parameter in throws position that takes two unrelated lower bounds
        // (`run2(a, b)`, `a` throwing `A` and `b` throwing `B`) has no join,
        // so it stays open, reads as `never` here, and is erased at finish
        // with no diagnostic. It needs a ruling: the union, or an error.
        let InferTy::Union(members) = resolved.kind() else {
            return Ty::never();
        };
        let known: Vec<Ty> = members
            .iter()
            .filter(|member| !member.has_infer())
            .cloned()
            .collect();
        if known.is_empty() {
            Ty::never()
        } else {
            self.union_of(&known)
        }
    }

    /// One round of the finish fixpoint for the classes that hold evidence
    /// about `ty`: commits every open class whose bounds name an inference
    /// var of `ty`, and no other class, then relates the bounds of solved
    /// classes against their solutions and re-drives the deferred residue.
    /// Those two steps are not restricted to `ty`: they deposit bounds
    /// that finish would deposit later, and commit nothing. Returns whether
    /// anything progressed.
    fn force_classes_naming(&mut self, ty: &Ty) -> bool {
        let mut named = Vec::new();
        collect_infer_vars(ty, &mut named);
        let mut progressed = false;
        for (var, bounds) in self.table.unsolved_bounded_vars() {
            if named.contains(&var) {
                continue;
            }
            let names_one = bounds.lowers.iter().chain(&bounds.uppers).any(|bound| {
                let mut in_bound = Vec::new();
                collect_infer_vars(&self.table.resolve_completely(&bound.ty), &mut in_bound);
                in_bound.iter().any(|var| named.contains(var))
            });
            if names_one && self.try_solve_bounded_var(var, &bounds) {
                progressed = true;
            }
        }
        // Not short-circuited: both steps must run in a round.
        let replayed = self.replay_solved_class_bounds();
        let drained = self.drain_deferred_subs();
        progressed || replayed || drained
    }

    /// A `?.` link whose base PROVABLY cannot be null is noise the user
    /// probably didn't intend (E0004's did-you-mean family). Error/var
    /// bases stay silent as cascades; chain-internal nullability (an
    /// earlier `?.` peeled it) counts as nullable, so only the outermost
    /// truly-non-null base fires - TIR's per-link rule.
    fn check_needless_chain(&mut self, body: &ExprBody, expr: ExprId, base: ExprId, base_ty: &Ty) {
        let resolved = self.table.resolve_completely(base_ty);
        if resolved.has_error() || resolved.has_infer() {
            return;
        }
        let resolved = self.structurally_resolve(&resolved);
        let nullable = match resolved.kind() {
            InferTy::Null | InferTy::Unknown => true,
            InferTy::Union(members) => members
                .iter()
                .any(|member| matches!(member.kind(), InferTy::Null)),
            _ => false,
        };
        // An optional link INSIDE a chain sees its base already peeled;
        // the sugar is what makes the chain work, so it is never noise.
        let base_is_chain = matches!(
            body.exprs[base],
            Expr::OptionalMemberAccess { .. } | Expr::OptionalCall { .. }
        );
        if !nullable && !base_is_chain {
            self.report(PendingDiag::UnnecessaryOptionalChain {
                expr,
                expr_text: body.display_expr(expr),
                base_text: body.display_expr(base),
            });
        }
    }

    /// A tag takes its values as they are, `null` among them. One that can
    /// only ever be `null` is an expression written for its effect, which
    /// the statement form (`${ f(); }`) runs without handing the tag
    /// anything: as a value it is refused, as it is in an untagged template.
    fn check_tag_values(&mut self, body: &ExprBody) {
        for &value in &body.tag_values {
            let Some(ty) = self.result.type_of_expr.get(&value).cloned() else {
                continue;
            };
            let resolved = self.table.resolve_completely(&ty);
            if resolved.has_error() || resolved.has_infer() {
                continue;
            }
            if self.cached_equivalent(&resolved, &Ty::null()) {
                self.report(PendingDiag::InterpolatedMaybeNull {
                    expr: value,
                    ty: resolved,
                });
            }
        }
    }

    /// BEP-049 §11: every `${expr}` in an UNTAGGED template must be
    /// non-nullable (implicit `.to_string()` on null has no sound
    /// rendering). Nested `${for}`/`${if}` segments walk recursively.
    fn check_template_interps_strict(&mut self, segments: &[baml_compiler2_ast::TemplateSegment]) {
        use baml_compiler2_ast::TemplateSegment;
        for segment in segments {
            match segment {
                TemplateSegment::Interp(expr) => {
                    let Some(ty) = self.result.type_of_expr.get(expr).cloned() else {
                        continue;
                    };
                    let resolved = self.table.resolve_completely(&ty);
                    if resolved.has_error() || resolved.has_infer() {
                        continue;
                    }
                    let nullable = match resolved.kind() {
                        InferTy::Null => true,
                        InferTy::Union(members) => members
                            .iter()
                            .any(|member| matches!(member.kind(), InferTy::Null)),
                        _ => false,
                    };
                    if nullable {
                        self.report(PendingDiag::InterpolatedMaybeNull {
                            expr: *expr,
                            ty: resolved,
                        });
                    } else if self.holds_role_marker(&resolved, ROLE_MARKER_FUEL) {
                        self.report(PendingDiag::InterpolatedRoleMarker {
                            expr: *expr,
                            ty: resolved,
                        });
                    }
                }
                TemplateSegment::For { body, .. } | TemplateSegment::CStyleFor { body, .. } => {
                    self.check_template_interps_strict(body);
                }
                TemplateSegment::If {
                    branches,
                    else_body,
                } => {
                    for branch in branches {
                        self.check_template_interps_strict(&branch.body);
                    }
                    if let Some(else_body) = else_body {
                        self.check_template_interps_strict(else_body);
                    }
                }
                // Text, and an interpolation with no value to refuse.
                TemplateSegment::Text(_) | TemplateSegment::Effect { .. } => {}
            }
        }
    }

    /// Whether stringifying `ty` would render an `ai.Role` as text: the
    /// type is `ai.Role` or holds it through a union, list, map value, or
    /// type alias. Fuel bounds recursive aliases such as `baml.json.json`.
    fn holds_role_marker(&self, ty: &Ty, fuel: u8) -> bool {
        if fuel == 0 {
            return false;
        }
        let expanded = self.expand_alias_ty(ty);
        match expanded.kind() {
            InferTy::Class(name, _) => {
                name.is_lang_root_type(self.lang(), baml_base::LangPackage::Ai, "Role")
            }
            InferTy::Union(members) => members
                .iter()
                .any(|member| self.holds_role_marker(member, fuel - 1)),
            InferTy::List(element) => self.holds_role_marker(element, fuel - 1),
            InferTy::Map { value, .. } => self.holds_role_marker(value, fuel - 1),
            _ => false,
        }
    }

    /// The widened throw facts `ty` stands for once its type aliases are
    /// expanded, through unions and nested aliases. A leaf that is not an
    /// alias is its own fact. An alias that does not resolve, or that
    /// recurs through itself, contributes nothing past the first visit.
    fn alias_member_facts(&self, ty: &baml_type::Ty) -> std::collections::BTreeSet<baml_type::Ty> {
        fn visit(
            facts: &Facts<'_>,
            ty: &baml_type::Ty,
            seen: &mut FxHashSet<baml_type::Ty>,
            out: &mut std::collections::BTreeSet<baml_type::Ty>,
        ) {
            for leaf in crate::throw_facts::flatten_declared_ty_to_facts(ty) {
                match &leaf {
                    baml_type::Ty::TypeAlias(name) => {
                        if seen.insert(leaf.clone())
                            && let Some(target) =
                                baml_type::normalize::TypeContext::alias_def(facts, name)
                        {
                            visit(facts, &target, seen, out);
                        }
                    }
                    baml_type::Ty::GenericTypeAlias(name, args) => {
                        if seen.insert(leaf.clone())
                            && let Some(target) =
                                baml_type::normalize::TypeContext::generic_alias_def(
                                    facts, name, args,
                                )
                        {
                            visit(facts, &target, seen, out);
                        }
                    }
                    _ => {
                        out.insert(leaf);
                    }
                }
            }
        }

        let mut out = std::collections::BTreeSet::new();
        visit(&self.facts, ty, &mut FxHashSet::default(), &mut out);
        out
    }

    /// E0097 judges only explicit, closed clauses, at their body roots.
    /// Contextual expectations constrain effects but do not claim coverage.
    fn judge_throws_contract_coverage(&mut self, contract: ThrowsContract) {
        let ThrowsContract {
            declared,
            contributions,
            at: root,
        } = contract;
        if declared.has_error() {
            return;
        }
        let is_open_contract = crate::lower::is_open_throws_contract(self.db, &declared);
        // Coverage compares WIDENED facts (TIR's fact grain: a thrown
        // `"boom"` covers a declared `string`) while the report keeps
        // the declared spelling.
        // An open union needs its preserved written surface: finalizing
        // `unknown | SomeError` canonicalizes it to semantic `unknown`
        // and erases `SomeError` before coverage can report it. Other
        // contracts still need finalization so projections and solved
        // variables compare against the effective facts correctly.
        let declared_for_coverage = if is_open_contract {
            rendered_plain(&declared)
        } else {
            self.plain_finalized(&declared)
        };
        // Finalizing a union expands its alias members (`SendError |
        // string` becomes `BaseError | LimitError | string`, and an alias
        // nested in a container is normalized too), so the aliases come
        // from the written surface and every fact equivalent to a member
        // they stand for leaves the per-fact judgment below.
        let written_aliases: Vec<baml_type::Ty> =
            crate::package_interface::flatten_ty_to_facts(&rendered_plain(&declared))
                .into_iter()
                .filter(|fact| {
                    matches!(
                        fact,
                        baml_type::Ty::TypeAlias(..) | baml_type::Ty::GenericTypeAlias(..)
                    )
                })
                .collect();
        let alias_members: std::collections::BTreeSet<baml_type::Ty> = written_aliases
            .iter()
            .flat_map(|alias| self.alias_member_facts(alias))
            .collect();
        let declared_facts: std::collections::BTreeSet<baml_type::Ty> = written_aliases
            .iter()
            .cloned()
            .chain(
                crate::package_interface::flatten_ty_to_facts(&declared_for_coverage)
                    .into_iter()
                    .filter(|fact| {
                        crate::throw_facts::flatten_declared_ty_to_facts(fact)
                            .iter()
                            .any(|leaf| {
                                !alias_members.contains(leaf)
                                    && !alias_members.iter().any(|member| {
                                        baml_type::normalize::equivalent(leaf, member, &self.facts)
                                    })
                            })
                    }),
            )
            .collect();
        let effective: std::collections::BTreeSet<baml_type::Ty> = contributions
            .iter()
            .flat_map(|(_, ty)| {
                crate::throw_facts::flatten_declared_ty_to_facts(&self.plain_finalized(ty))
            })
            .collect();
        // A contribution typed by a block-scoped binding was judged at
        // its throw, where the name was in scope; the clause outside
        // cannot name it, so what the clause may say about it is its
        // NEAREST RELAXATION: `Boom<T>` and `T[]` relax to `unknown`
        // (invariant arguments), `() -> T throws never` to
        // `() -> unknown throws never`. Coverage judges declared facts
        // against those relaxations too.
        let relaxed: std::collections::BTreeSet<baml_type::Ty> = effective
            .iter()
            .filter(|fact| mentions_scoped_param(fact))
            .flat_map(|fact| {
                crate::throw_facts::flatten_declared_ty_to_facts(&nearest_scoped_relaxation(
                    fact,
                    RelaxationVariance::Covariant,
                ))
            })
            .collect();
        if is_open_contract {
            // A declared `unknown` is precise exactly when something
            // thrown relaxes to nothing closer than `unknown` itself.
            let throws_unknown = effective
                .iter()
                .any(|ty| crate::lower::is_open_throws_contract(self.db, &Ty::from_plain(ty)))
                || relaxed
                    .iter()
                    .any(|ty| matches!(ty, baml_type::Ty::Unknown));
            if !throws_unknown {
                // Report what the clause SHOULD say: a scoped
                // contribution by its relaxation, everything else as is.
                let inferred = throws_clause_union(
                    effective
                        .iter()
                        .filter(|fact| !mentions_scoped_param(fact))
                        .chain(relaxed.iter())
                        .cloned(),
                );
                self.report(PendingDiag::ImpreciseUnknownThrows {
                    at: root,
                    inferred,
                    needs_declaration: !relaxed.is_empty(),
                });
                return;
            }
        }
        // A thrown value typed by an alias (a rethrown `e: SendError`)
        // covers the members the alias stands for.
        let effective_members: std::collections::BTreeSet<baml_type::Ty> = effective
            .iter()
            .flat_map(|fact| self.alias_member_facts(fact))
            .collect();
        // Exact membership misses an alias nested in a container
        // (`Element[]` for a thrown `int[]`), so a fact also counts as
        // thrown when a thrown fact is equivalent to it. Equivalence, not
        // mutual subtyping: an unresolved `throw []` is compatible with
        // every list type but covers none of them.
        let leaf_covered = |leaf: &baml_type::Ty| {
            effective.contains(leaf)
                || effective_members.contains(leaf)
                || relaxed.contains(leaf)
                || effective
                    .iter()
                    .any(|eff| baml_type::normalize::equivalent(eff, leaf, &self.facts))
                || matches!(leaf, baml_type::Ty::Interface(..))
                    && effective
                        .iter()
                        .any(|eff| baml_type::normalize::is_subtype(eff, leaf, &self.facts))
        };
        // A meaningful `unknown` (including aliases) is not extraneous,
        // but uncovered named members of its union still are.
        let mut extra_types: Vec<String> = declared_facts
            .iter()
            .filter(|decl| {
                let covered = if matches!(
                    decl,
                    baml_type::Ty::TypeAlias(..) | baml_type::Ty::GenericTypeAlias(..)
                ) {
                    // A clause names an alias to share one error set across
                    // functions, so the alias is judged as written: it is
                    // extraneous only when nothing it stands for is thrown.
                    self.alias_member_facts(decl).iter().any(&leaf_covered)
                } else {
                    crate::throw_facts::flatten_declared_ty_to_facts(decl)
                        .iter()
                        .all(&leaf_covered)
                };
                !covered
            })
            .filter(|ty| {
                !is_open_contract
                    || !crate::lower::is_open_throws_contract(self.db, &Ty::from_plain(ty))
            })
            .map(|ty| ty.spell(&self.viewpoint()))
            .collect();
        extra_types.sort();
        if !extra_types.is_empty() {
            self.report(PendingDiag::ExtraneousThrows {
                at: root,
                extra_types,
            });
        }
    }

    /// Ground contributions constrain written holes immediately. Open
    /// contributions must wait for writeback rather than acquiring an upper
    /// bound from the contract that could block callback effect inference.
    fn check_throws_contribution(&mut self, at: ExprId, contribution: &Ty, declared: &Ty) {
        // Written names can publish scoped effects without depositing them
        // into an open remainder minted outside the binding's scope.
        if self.escaping_scoped_param(contribution).is_some()
            && self.declared_name_publishes(contribution, declared)
        {
            return;
        }
        if !declared.has_error() && (contribution.has_infer() || !self.sub(contribution, declared))
        {
            self.report(PendingDiag::ThrowsViolation {
                at,
                declared: declared.clone(),
                extra: contribution.clone(),
            });
        }
    }

    /// What the help of an E0096 whose uncovered type is `unknown` is
    /// spelled from: `declared` split around `baml.errors.UnknownError`, and
    /// the parameter recorded for the call at `at`, if any.
    fn unknown_throws_help(
        &self,
        declared: &baml_type::Ty,
        at: ExprId,
    ) -> crate::diagnostics::UnknownThrowsHelp {
        let unknown_error =
            self.lang_decl(baml_base::LangPackage::Baml, &["errors"], "UnknownError");
        let is_unknown_error = |ty: &baml_type::Ty| {
            matches!(ty, baml_type::Ty::Class(name, args)
                if args.is_empty() && Some(name) == unknown_error.as_ref())
        };
        let members: Vec<baml_type::Ty> = match declared {
            baml_type::Ty::Never => Vec::new(),
            baml_type::Ty::Union(members) => members.to_vec(),
            other => vec![other.clone()],
        };
        crate::diagnostics::UnknownThrowsHelp {
            declares_unknown_error: members.iter().any(is_unknown_error),
            known: throws_clause_union(
                members
                    .into_iter()
                    .filter(|member| !is_unknown_error(member)),
            )
            .unwrap_or(baml_type::Ty::Never),
            param: self.unknown_throws_params.get(&at).cloned(),
        }
    }

    /// The function-typed parameter whose WRITTEN `throws unknown` is where
    /// the `unknown` thrown by calling `callee` enters: a parameter of the
    /// enclosing function called directly, or a parameter of the source
    /// function `callee` names. An omitted clause is an effect variable
    /// solved per call, never `unknown`, so only a written one matches; a
    /// parameter typed through an alias is skipped because an alias body
    /// must keep its clause. Asked while the walk is at the call, where the
    /// callee's scope is current.
    fn unknown_throws_param_of_callee(
        &self,
        callee: ExprId,
    ) -> Option<crate::diagnostics::UnknownThrowsParam> {
        fn writes_unknown_throws(ty: &baml_type::Ty) -> bool {
            match ty {
                baml_type::Ty::Function { throws, .. } => {
                    matches!(**throws, baml_type::Ty::Unknown)
                }
                baml_type::Ty::Union(members) => members.iter().any(writes_unknown_throws),
                _ => false,
            }
        }
        if let Some(PathResolution::Local(binding)) = self.path_resolution(callee)
            && let BindingKind::Parameter(index) = binding.kind
            && Some(binding.scope) == self.owner_scope
            && let Some(function) = self.owner_function()
            && let Some(param_ty) = self.param_tys.get(index)
            && let InferTy::Function { throws, .. } = param_ty.kind()
            && matches!(throws.kind(), InferTy::Unknown)
        {
            let data = baml_compiler2_hir::item_data::function_data(self.db, function);
            return Some(crate::diagnostics::UnknownThrowsParam {
                param: data.params.get(index)?.name.clone(),
                callee: None,
            });
        }
        // Anything else names its callee through a resolution: a free
        // function, or a method reached through a value (`tools.apply(f)`).
        // Its parameter is named only when the callee's own inference traced
        // every `unknown` it throws to that parameter: an unused parameter
        // that writes `throws unknown` is not where the effect enters.
        let DeclRef::Source(function) = self.result.callee_resolution(callee)?.callable(self.db)?
        else {
            return None;
        };
        let traced = infer_function_body(self.db, function)
            .unknown_throws_param
            .as_ref()?;
        let param = callable_signature(self.db, DeclRef::Source(function))
            .params
            .iter()
            .find(|param| {
                param.name.as_ref() == Some(traced) && writes_unknown_throws(&param.ty)
            })?;
        Some(crate::diagnostics::UnknownThrowsParam {
            param: param.name.clone()?,
            callee: Some(
                baml_compiler2_hir::item_data::function_data(self.db, function)
                    .name
                    .clone(),
            ),
        })
    }

    /// Whether an effect may be `unknown` at its root: through unions and
    /// type aliases (`type AnyError = unknown`), not inside containers. Out
    /// of fuel counts as yes, so a deep or recursive alias never yields an
    /// attribution.
    fn effect_may_be_unknown(&self, ty: &Ty) -> bool {
        fn walk(this: &InferenceContext<'_>, ty: &Ty, fuel: u8) -> bool {
            match ty.kind() {
                InferTy::Unknown => true,
                InferTy::Union(members) => members.iter().any(|member| walk(this, member, fuel)),
                InferTy::TypeAlias(..) | InferTy::GenericTypeAlias(..) => {
                    fuel == 0 || walk(this, &this.expand_alias_ty(ty), fuel - 1)
                }
                _ => false,
            }
        }
        walk(self, ty, 8)
    }

    /// The one own parameter every `unknown` among the owner's effect
    /// contributions comes from (see `InferenceResult::unknown_throws_param`).
    /// `contributions` and `resolved` are parallel: the raw entries and
    /// their finalized types.
    fn sole_unknown_throws_param(
        &self,
        contributions: &[(ExprId, Ty)],
        resolved: &[Ty],
    ) -> Option<Name> {
        let mut found: Option<Name> = None;
        for ((at, _), ty) in contributions.iter().zip(resolved) {
            if !self.effect_may_be_unknown(ty) {
                continue;
            }
            let param = self.own_unknown_param_callees.get(at)?;
            match &found {
                Some(name) if name != param => return None,
                _ => found = Some(param.clone()),
            }
        }
        found
    }

    /// One effect contribution: a thrown value or a callee's throws,
    /// accumulated into the current channel and, when the owner DECLARED
    /// its clause, checked against that contract - including when the
    /// clause mentions rigid type vars (the check defers through bounds
    /// rather than being skipped: B-1082's rule).
    fn record_throw(&mut self, at: ExprId, ty: &Ty) {
        if matches!(ty.kind(), InferTy::Never) || ty.has_error() {
            return;
        }
        // Panics are RAISED, not thrown: catchable at runtime, but never part
        // of a `throws` contract. Throwing any panic type (a class implementing
        // `baml.panics.Panic`, `baml.panics.Panic` or a sub-interface requiring
        // it, or a type parameter bounded by it) therefore contributes nothing
        // to the channel - it re-raises, exactly as `baml.sys.panic` does, and
        // a catch's wildcard arm tests for panics and lets them pass unless its
        // clause traps them. A throw whose type mixes panics with ordinary
        // errors contributes only the ordinary half. Untouched when no panic is
        // present, so every other throw records exactly the type it always did.
        let ty = if self.panic_subset(ty).is_some() {
            match self.non_panic_subset(ty) {
                Some(rest) => rest,
                None => return,
            }
        } else {
            ty.clone()
        };
        // Thrown literals KEEP their literal types (no widening): catch
        // arms match on literal error codes, and the canonical union at
        // the channel is the generation site. The RUNTIME boundary
        // widens (the provider's conversion): `reflect.signature` on a
        // `throw "negative"` lambda reconstructs `string`.
        let contribution = ty;
        // The owner's closed clause judges each contribution as it comes;
        // an OPEN clause (`throws T | _`) admits every contribution and the
        // remainder joins the surface at finalize instead. A lambda's clause
        // judges its channel when it closes.
        let owner_contract = match self.throws_channels.as_slice() {
            [owner] => owner.clause.closed().cloned(),
            _ => None,
        };
        if let Some(declared) = owner_contract {
            self.check_throws_contribution(at, &contribution, &declared);
        }
        self.throws_channels
            .last_mut()
            .expect("channel stack never empty")
            .contributions
            .push((at, contribution));
    }

    /// The endgame (S13 finalize): resolve bounded variables to fixpoint,
    /// drain the deferred residue, then FINALIZE every recorded type -
    /// substitute solutions, replace each surviving variable or hole with
    /// the Error sentinel LOCALLY (rust-analyzer's replace-with-error
    /// discipline, never poison-to-top; rulings 2/3 - the diagnostics land
    /// with S17), and re-canonicalize the unions that `union_of` left
    /// syntactic while variables were live. The invariant afterward: no
    /// `Infer` reaches the result.
    /// Records one member access's resolution (r-a's
    /// `write_method_resolution` family). A call's entry sits on the
    /// CALLEE expression; value reads sit on the accessing expression.
    fn write_member_resolution(&mut self, expr: ExprId, resolution: MemberResolution<'db, Ty>) {
        self.result.member_resolutions.insert(expr, resolution);
    }

    /// Records a call's solved instantiation vector (raw; ground after
    /// writeback) with the owner-prefix split. The plan's two halves have
    /// two writers keyed by the same call id - type args at the
    /// instantiation site, bindings in `check_call_args` - the r-a shape
    /// of separate tables written where each decision is made, co-located
    /// in one struct.
    fn write_call_type_args(
        &mut self,
        call: ExprId,
        type_args: &[Ty],
        own_offset: usize,
    ) -> Vec<Ty> {
        self.write_call_type_args_with_skip(call, type_args, own_offset, 0)
    }

    fn write_call_type_args_with_skip(
        &mut self,
        call: ExprId,
        type_args: &[Ty],
        own_offset: usize,
        skip: usize,
    ) -> Vec<Ty> {
        let explicit = self
            .type_refs
            .expr_type_args
            .get(&call)
            .is_some_and(|args| args.len() > skip);
        let type_args = type_args.to_vec();
        let plan = self.result.call_plans.entry(call).or_default();
        plan.type_args.clone_from(&type_args);
        plan.own_offset = own_offset;
        plan.explicit = explicit;
        type_args
    }

    /// Walks the MEMBER segments of a value-rooted path (everything after
    /// the base), returning the final type and one entry per member.
    /// Shared by the value road and the callee road; callers append their
    /// final segment when they resolve it differently (a callee's last
    /// member goes through `member_callee`) and then write the tables.
    fn walk_path_members(
        &mut self,
        expr: ExprId,
        base_ty: Ty,
        members: &[baml_type::Name],
    ) -> (Ty, Vec<ResolvedPathSegment<'db, Ty>>) {
        let mut steps = Vec::with_capacity(members.len());
        let mut ty = base_ty;
        for member in members {
            let (next, resolution) = self.field_access_resolved(expr, &ty, member);
            steps.push(ResolvedPathSegment {
                ty: next.clone(),
                resolution,
            });
            ty = next;
        }
        (ty, steps)
    }

    /// Records the path `expr` as `members` accessed on `base`. A bare local
    /// records nothing: name resolution already says all there is.
    fn write_resolved_path(
        &mut self,
        expr: ExprId,
        base: PathBase<'db>,
        base_ty: Ty,
        members: Vec<ResolvedPathSegment<'db, Ty>>,
    ) {
        match &base {
            PathBase::Local if members.is_empty() => return,
            PathBase::Local => {}
            PathBase::Global { segments, .. } => {
                debug_assert!(*segments >= 1, "a global is named by at least one segment");
            }
            PathBase::Variant { segments, .. } => {
                debug_assert!(
                    *segments >= 2,
                    "a variant is named by its enum and its own name"
                );
                debug_assert!(
                    !members.is_empty(),
                    "a path that ends at a variant resolves as a whole"
                );
            }
        }
        if let Some(last) = members.last().and_then(|step| step.resolution.clone()) {
            self.write_member_resolution(expr, last);
        }
        self.result.path_resolutions.insert(
            expr,
            ResolvedPath {
                base,
                base_ty,
                members,
            },
        );
    }

    fn untyped_empty_container_ty(
        &mut self,
        expr: ExprId,
        make_container: impl FnOnce(Ty) -> Ty,
    ) -> Ty {
        let slot = self.table.new_var_ty_of(unify::VarPolicy::ContainerSlot);
        let InferTy::InferVar { var, .. } = slot.kind() else {
            unreachable!("a fresh establishment variable must be an inference type");
        };
        let var = *var;
        let containing_type = make_container(slot);
        self.journals.infer_var_origins.insert(
            var,
            InferVarOrigin::TypeMustBeKnown {
                location: crate::diagnostics::DiagnosticLocation::Expr(expr),
                containing_type: containing_type.clone(),
            },
        );
        containing_type
    }

    fn untyped_lambda_parameter_ty(
        &mut self,
        lambda: ExprId,
        parameter_index: usize,
        name: baml_type::Name,
    ) -> Ty {
        let ty = self.table.new_var_ty_of(unify::VarPolicy::LambdaParam);
        let InferTy::InferVar { var, .. } = ty.kind() else {
            unreachable!("a fresh lambda parameter variable must be an inference type");
        };
        let var = *var;
        self.journals.infer_var_origins.insert(
            var,
            InferVarOrigin::LambdaParameter {
                lambda,
                parameter_index,
                name,
            },
        );
        ty
    }

    /// Reports every registered variable still unsolved at finalize, once
    /// per class. A class the `Error` sentinel related to is a cascade of
    /// that error's own report and is skipped (`InferenceTable::is_tainted`).
    ///
    /// Origins are judged by rank, a lambda parameter first and a type
    /// parameter last, so a class with several origins gets the report that
    /// names what the user can annotate. (A lambda checked against an
    /// expected parameter type takes that type's class and has no origin of
    /// its own: `apply((x) -> { x })` reports the call's `T`.)
    fn take_unresolved_infer_diagnostics(
        &mut self,
    ) -> Vec<(
        crate::diagnostics::DiagnosticLocation,
        crate::diagnostics::TirTypeError,
    )> {
        let origins: Vec<(baml_type::interned::InferVar, InferVarOrigin)> =
            std::mem::take(&mut self.journals.infer_var_origins)
                .into_iter()
                .collect();
        let mut diagnostics = Vec::new();
        for (var, origin) in &origins {
            let InferVarOrigin::LambdaParameter {
                lambda,
                parameter_index,
                name,
            } = origin
            else {
                continue;
            };
            let Some(root) = self.unsolved_undiagnosed_root(*var) else {
                continue;
            };
            self.diagnosed_infer_vars.insert(root);
            diagnostics.push((
                crate::diagnostics::DiagnosticLocation::LambdaParameter(*lambda, *parameter_index),
                crate::diagnostics::TirTypeError::CannotInferLambdaParamType {
                    param_name: name.clone(),
                },
            ));
        }
        for (var, origin) in &origins {
            let InferVarOrigin::TypeMustBeKnown {
                location,
                containing_type,
            } = origin
            else {
                continue;
            };
            let Some(root) = self.unsolved_undiagnosed_root(*var) else {
                continue;
            };
            let full_type = self.table.resolve_completely(containing_type);
            if full_type.has_error() {
                continue;
            }
            self.diagnosed_infer_vars.insert(root);
            diagnostics.push((
                location.clone(),
                crate::diagnostics::TirTypeError::TypeMustBeKnown {
                    full_type: self.plain_finalized(&full_type),
                },
            ));
        }
        // One site may instantiate a parameter more than once (the typing
        // drive and a re-check both read the signature), so the slot is
        // determined iff ANY instantiation of that parameter at the site
        // solved, and one report covers the `(site, parameter)` pair. The
        // key is the parameter's identity, never its spelling.
        let mut by_site: Vec<(
            ExprId,
            baml_type::ParamTy,
            Option<Vec<baml_type::interned::InferVar>>,
        )> = Vec::new();
        for (var, origin) in &origins {
            let InferVarOrigin::TypeParameter { site, param, .. } = origin else {
                continue;
            };
            let root = self.unsolved_undiagnosed_root(*var);
            match by_site
                .iter_mut()
                .find(|(seen_site, seen_param, _)| seen_site == site && seen_param == param)
            {
                Some((_, _, roots)) => match (roots.as_mut(), root) {
                    (Some(roots), Some(root)) => roots.push(root),
                    (_, None) => *roots = None,
                    (None, Some(_)) => {}
                },
                None => by_site.push((*site, param.clone(), root.map(|root| vec![root]))),
            }
        }
        for (site, param, roots) in by_site {
            let name = param.name().clone();
            let Some(roots) = roots else {
                continue;
            };
            let conflict = roots
                .first()
                .and_then(|root| self.conflicting_lower_bounds(*root));
            if roots
                .iter()
                .all(|root| self.diagnosed_infer_vars.contains(root))
            {
                continue;
            }
            self.diagnosed_infer_vars.extend(roots);
            let error = match conflict {
                Some((first, second)) => {
                    crate::diagnostics::TirTypeError::ConflictingTypeArguments {
                        name,
                        first: self.plain_finalized(&first),
                        second: self.plain_finalized(&second),
                    }
                }
                None => crate::diagnostics::TirTypeError::CannotInferTypeParameter { name },
            };
            diagnostics.push((crate::diagnostics::DiagnosticLocation::Expr(site), error));
        }
        diagnostics
    }

    /// Every type mismatch that will report owns the open classes of its two
    /// sides: a slot whose only evidence was the failed relation is that
    /// report's cascade, not a "cannot infer" of its own (`unbox(1)` for
    /// `unbox<T>(b: Box<T>)` is one mismatch). Judged on the same predicate
    /// the finalize filter applies - solving is complete here, so the
    /// finalized types are the ones the filter will see - and a mismatch the
    /// filter drops owns nothing.
    fn taint_classes_owned_by_mismatches(&mut self) {
        let direct: Vec<(Ty, Ty)> = self.result.type_mismatches.values().cloned().collect();
        let provisional: Vec<(Ty, Ty)> = self
            .journals
            .provisional_checks
            .iter()
            .map(|(_, expected, actual)| (expected.clone(), actual.clone()))
            .collect();
        for (expected, actual) in direct {
            let finalized_expected = self.finalize_ty(&expected).into_ty();
            let finalized_actual = self.finalize_ty(&actual).into_ty();
            if !self.direct_mismatch_holds(&finalized_expected, &finalized_actual) {
                continue;
            }
            self.table.taint_vars_in(&expected);
            self.table.taint_vars_in(&actual);
        }
        for (expected, actual) in provisional {
            let finalized_expected = self.finalize_ty(&expected).into_ty();
            let finalized_actual = self.finalize_ty(&actual).into_ty();
            if finalized_expected.has_error()
                || finalized_actual.has_error()
                || self.cached_subtype(&finalized_actual, &finalized_expected)
            {
                continue;
            }
            self.table.taint_vars_in(&expected);
            self.table.taint_vars_in(&actual);
        }
    }

    /// Whether a recorded mismatch, judged on its finalized sides, is a
    /// report of its own: neither side IS the error sentinel (that is a
    /// cascade of a reported failure - rustc's `tainted_by_errors`; an
    /// `Error` leaf inside a structural head is still a real head
    /// mismatch), and the relation fails in the finalized world (a check
    /// can fail mid-inference on variables later resolution satisfies).
    fn direct_mismatch_holds(&self, expected: &Ty, actual: &Ty) -> bool {
        !matches!(expected.kind(), InferTy::Error)
            && !matches!(actual.kind(), InferTy::Error)
            && !self.cached_subtype(actual, expected)
    }

    /// A generic function VALUE whose own arguments stay open is reported
    /// as the unspecialized value (`GenericFunctionValueNotSpecialized`,
    /// which names the fix): it reports exactly when its evidence still
    /// names an open class, so it owns those classes, and neither an origin
    /// nor the backstop reports them a second time.
    fn taint_classes_owned_by_value_reports(&mut self) {
        let evidence: Vec<Ty> = self
            .journals
            .pending_diags
            .iter()
            .filter_map(|pending| match pending {
                PendingDiag::GenericFunctionValueNotSpecialized {
                    inference_evidence, ..
                } => Some(inference_evidence.iter().cloned()),
                _ => None,
            })
            .flatten()
            .collect();
        for ty in evidence {
            self.table.taint_vars_in(&ty);
        }
    }

    /// The quiescence fallback for a value class whose evidence CONFLICTS -
    /// ground lower bounds with no common candidate (BAML builds no union
    /// join from evidence) - but whose demands admit every one of them: the
    /// minimum upper is the solution the expectation pins (`let r: int |
    /// string = pick(1, "s")`). A tier of the fulfillment loop that runs
    /// only at quiescence, so it decides nothing inference could still
    /// decide; the loop then re-runs every goal against the decision (an
    /// operator on the class, a bound on it), which is what checks it.
    /// Returns whether any class was decided. In variable order: the order
    /// classes are decided in must not depend on the bound ledger's hash
    /// order.
    fn solve_conflicting_classes_from_their_demand(&mut self) -> bool {
        let mut classes = self.table.unsolved_bounded_vars();
        classes.sort_by_key(|(var, _)| var.index());
        let mut progressed = false;
        for (var, bounds) in classes {
            if self.solve_conflicting_class_from_its_demand(var, &bounds) {
                progressed = true;
            }
        }
        progressed
    }

    /// The open classes the effect default must leave open: those holding
    /// a slot the program must determine (a value-position type parameter,
    /// `InferVarOrigin::TypeParameter` with `effect: false`). Invariance can
    /// tie such a slot to an effect class (`takebox(mkbox(), null)` unifies
    /// `mkbox`'s `E` with `takebox`'s `V` through `Box<() -> int throws _>`),
    /// and the class then takes the effect policy; it is still the value
    /// slot's class, and with no evidence it reports rather than defaults.
    fn effect_default_keep_open(&mut self) -> Vec<baml_type::interned::InferVar> {
        let value_slots: Vec<baml_type::interned::InferVar> = self
            .journals
            .infer_var_origins
            .iter()
            .filter_map(|(var, origin)| match origin {
                InferVarOrigin::TypeParameter { effect: false, .. } => Some(*var),
                InferVarOrigin::TypeParameter { effect: true, .. }
                | InferVarOrigin::TypeMustBeKnown { .. }
                | InferVarOrigin::LambdaParameter { .. } => None,
            })
            .collect();
        let mut roots = Vec::new();
        for var in value_slots {
            if let Some(root) = self.table.unsolved_root_var(var)
                && !roots.contains(&root)
            {
                roots.push(root);
            }
        }
        roots
    }

    /// One class of [`Self::solve_conflicting_classes_from_their_demand`];
    /// whether it was solved.
    fn solve_conflicting_class_from_its_demand(
        &mut self,
        var: baml_type::interned::InferVar,
        bounds: &unify::VarBounds,
    ) -> bool {
        if self.table.is_solved(var)
            || self.table.unsolved_policy(var) != Some(unify::VarPolicy::Value)
        {
            return false;
        }
        let ground = |this: &mut Self, bounds: &[unify::Bound]| -> Option<Vec<Ty>> {
            bounds
                .iter()
                .map(|bound| this.table.resolve_completely(&bound.ty))
                .map(|ty| (!ty.has_infer() && !ty.has_error()).then_some(ty))
                .collect()
        };
        let Some(lowers) = ground(self, &bounds.lowers) else {
            return false;
        };
        let Some(uppers) = ground(self, &bounds.uppers) else {
            return false;
        };
        let uppers: Vec<Ty> = uppers
            .into_iter()
            .filter(|upper| !matches!(upper.kind(), InferTy::Unknown))
            .collect();
        if lowers.len() < 2 || uppers.is_empty() || self.lowers_join(&lowers, &[]).is_some() {
            return false;
        }
        let Some(minimum) = uppers
            .iter()
            .find(|candidate| {
                uppers
                    .iter()
                    .all(|upper| self.cached_subtype(candidate, upper))
            })
            .cloned()
        else {
            return false;
        };
        if !lowers
            .iter()
            .all(|lower| self.cached_subtype(lower, &minimum))
        {
            return false;
        }
        self.table.solve(var, minimum);
        true
    }

    /// Two ground lower bounds of `root`'s class with no common candidate,
    /// when its evidence conflicts rather than being absent.
    fn conflicting_lower_bounds(
        &mut self,
        root: baml_type::interned::InferVar,
    ) -> Option<(Ty, Ty)> {
        let bounds = self.table.var_bounds(root);
        let mut lowers: Vec<Ty> = Vec::new();
        for bound in &bounds.lowers {
            let ty = self.table.resolve_completely(&bound.ty);
            if ty.has_infer() || ty.has_error() {
                continue;
            }
            let ty = self.widen_fresh(&ty);
            if !lowers.contains(&ty) {
                lowers.push(ty);
            }
        }
        if lowers.len() < 2 || self.lowers_join(&lowers, &[]).is_some() {
            return None;
        }
        Some((lowers[0].clone(), lowers[1].clone()))
    }

    /// rustc's writeback E0282, as the backstop behind the registered
    /// origins: a class no origin spoke for that is still open where the
    /// body's types are recorded owes "type annotations needed" at the
    /// first expression (or pattern) whose type carries it. Nothing may
    /// reach `erase_infer` undiagnosed - that erasure fills `Error`, which
    /// promises a report was made.
    /// A `_` hole that never solved reports E0147 at the hole (rustc's
    /// E0282), judged before every other "cannot infer" report so they see
    /// its classes as owned. One WRITTEN hole may instantiate several times
    /// (the typing drive and the pattern walk both lower the same
    /// ascription), so instantiations group by their source anchor: the hole
    /// is solved iff ANY of its instantiations solved (whichever one the
    /// checking demand flowed through carries the answer), and one report
    /// covers the anchor. Every class an instantiation leaves open is owned
    /// by its anchor's verdict - the report, or the instantiation that
    /// solved - so none of them reports again.
    fn take_unsolved_hole_diagnostics(
        &mut self,
    ) -> Vec<(
        crate::diagnostics::DiagnosticLocation,
        crate::diagnostics::TirTypeError,
    )> {
        let mut by_anchor: Vec<(HoleAnchor, bool)> = Vec::new();
        for (var, at) in std::mem::take(&mut self.hole_vars) {
            let resolved = self.table.resolve_completely(&Ty::infer_var(var));
            let open_roots = self.table.open_roots_in(&resolved);
            let solved = open_roots.is_empty();
            self.diagnosed_infer_vars.extend(open_roots);
            match by_anchor.iter_mut().find(|(seen, _)| *seen == at) {
                Some((_, any_solved)) => *any_solved |= solved,
                None => by_anchor.push((at, solved)),
            }
        }
        by_anchor
            .into_iter()
            .filter(|&(_, any_solved)| !any_solved)
            .map(|(at, _)| {
                let location = match at {
                    HoleAnchor::TypeRef(type_ref) => {
                        crate::diagnostics::DiagnosticLocation::BodyTypeRef(type_ref)
                    }
                };
                (location, crate::diagnostics::TirTypeError::CannotInferType)
            })
            .collect()
    }

    fn take_writeback_backstop_diagnostics(
        &mut self,
    ) -> Vec<(
        crate::diagnostics::DiagnosticLocation,
        crate::diagnostics::TirTypeError,
    )> {
        let sites: Vec<(crate::diagnostics::DiagnosticLocation, Ty)> = self
            .result
            .recorded_types()
            .into_iter()
            .filter(|(_, ty)| ty.has_infer())
            .filter_map(|(site, ty)| {
                // The owner's thrown type is assembled after this, from the
                // contributions the recorded expressions carry.
                debug_assert!(
                    site.location().is_some(),
                    "only a site with a location carries an open class here: {site:?}"
                );
                Some((site.location()?, ty.clone()))
            })
            .collect();
        let mut diagnostics = Vec::new();
        for (location, ty) in sites {
            let resolved = self.table.resolve_completely(&ty);
            let mut owed = false;
            for root in self.table.open_roots_in(&resolved) {
                if let Some(root) = self.unsolved_undiagnosed_root(root) {
                    self.diagnosed_infer_vars.insert(root);
                    owed = true;
                }
            }
            if owed {
                diagnostics.push((
                    location,
                    crate::diagnostics::TirTypeError::TypeMustBeKnown {
                        full_type: self.plain_finalized(&resolved),
                    },
                ));
            }
        }
        diagnostics
    }

    /// Whether `ty` names open classes and another report owns every one
    /// of them (they are tainted): what it leaves undetermined is that
    /// report's cascade.
    fn open_classes_owned(&mut self, ty: &Ty) -> bool {
        let roots = self.table.open_roots_in(ty);
        !roots.is_empty() && roots.iter().all(|&root| self.table.is_tainted(root))
    }

    /// The class `var` belongs to when it still owes a report: unsolved,
    /// not tainted by the `Error` sentinel, and not yet reported on.
    fn unsolved_undiagnosed_root(
        &mut self,
        var: baml_type::interned::InferVar,
    ) -> Option<baml_type::interned::InferVar> {
        let root = self.table.unsolved_root_var(var)?;
        if self.table.is_tainted(root) || self.diagnosed_infer_vars.contains(&root) {
            return None;
        }
        Some(root)
    }

    fn finish(mut self, body: Option<&ExprBody>) -> InferenceResult<'db> {
        // The fulfillment fixpoint: solve what FULL bounds determine,
        // attempt obligations, re-drive the deferred residue, repeat
        // while any side progresses (rustc re-runs stalled obligations
        // until quiescent - the deferred subs are our stalled goals).
        // Only at QUIESCENCE does the ground-subset tier commit classes
        // from partial bounds (rustc's fallback placement): it stays the
        // operator-deadlock breaker without deciding a var whose
        // deferred lowers mention a sibling that was still solvable.
        loop {
            let solved = self.resolve_bounded_vars(SolveTier::Ground);
            let replayed = self.replay_solved_class_bounds();
            let obligations = self.discharge_obligations_once();
            let subs = self.drain_deferred_subs();
            if solved || replayed || obligations || subs {
                continue;
            }
            if self.resolve_bounded_vars(SolveTier::GroundSubset) {
                continue;
            }
            // Preserve the historical string default only when an empty
            // map's key has no evidence from any use.
            let mut defaulted = false;
            if let Some(body) = body {
                for (expr, node) in body.exprs.iter() {
                    if !matches!(node, Expr::Map { members } if members.is_empty()) {
                        continue;
                    }
                    let Some(ty) = self.result.type_of_expr.get(&expr) else {
                        continue;
                    };
                    let ty = self.table.resolve_completely(ty);
                    let InferTy::Map { key, .. } = ty.kind() else {
                        continue;
                    };
                    let InferTy::InferVar { var, .. } = key.kind() else {
                        continue;
                    };
                    let bounds = self.table.var_bounds(*var);
                    if bounds.lowers.is_empty() && bounds.uppers.is_empty() {
                        defaulted |= self.table.unify(key, &Ty::string()).is_ok();
                    }
                }
            }
            if defaulted {
                continue;
            }
            // Quiescence fallbacks, each a tier the loop re-runs fulfillment
            // after (rustc runs fallback, then fulfillment again): a goal
            // stalled on a class one of them decides is attempted against
            // the decision, never dropped. First the expected-type decision
            // for a value class with conflicting evidence; then BAML's only
            // defaulting rule, an unconstrained EFFECT is `never` (a value
            // variable erases to Error instead - ruling 2).
            if self.solve_conflicting_classes_from_their_demand() {
                continue;
            }
            let keep_open = self.effect_default_keep_open();
            if self.table.default_unsolved_effects_to_never(&keep_open) {
                continue;
            }
            break;
        }
        self.report_contradictory_bounds();
        // Quiescence: a residue pair still open on BOTH sides can never
        // be decided by more solving. Skolemize the unsolved vars (rigid
        // placeholders - the leak-check discipline) and judge: a pair no
        // substitution could satisfy is a definite mismatch, reported at
        // the expr that deposited it (`let m = []; m = {}` - the heads
        // clash whatever the elements become). A pair a substitution
        // COULD satisfy passes the skolem judgment too (rigid vars are
        // opaque, so only head-level impossibility fails), keeping this
        // report-only. Projection pairs stay undecidable (their bases
        // never resolved) and drop, as do anchorless VarBounds flushes.
        for (actual, expected, anchor) in std::mem::take(&mut self.journals.deferred_subs) {
            let Some(anchor) = anchor else { continue };
            let actual = self.table.resolve_completely(&actual);
            let expected = self.table.resolve_completely(&expected);
            if actual.has_projection()
                || expected.has_projection()
                || actual.has_error()
                || expected.has_error()
            {
                continue;
            }
            let judged_actual = skolemize_infer(&actual);
            let judged_expected = skolemize_infer(&expected);
            if !self.cached_subtype(&judged_actual, &judged_expected) {
                self.result
                    .type_mismatches
                    .entry(anchor)
                    .or_insert((expected, actual));
            }
        }
        self.settle_stalled_obligations();
        self.check_deferred_annotation_wf();
        // An escape refused on a road with no anchor after its block had
        // closed (a pattern walk's deposit resolved late) has no block
        // tail left to report at; the body is the last enclosing scope.
        if let Some(root) = self.body_root {
            for (param, value) in std::mem::take(&mut self.journals.anchorless_escapes) {
                self.report_scoped_type_escape(
                    root,
                    &param,
                    &value,
                    ScopedTypeEscapeKind::Inferred,
                );
            }
        }
        debug_assert!(
            self.journals.anchorless_escapes.is_empty(),
            "every refused escape is reported: at its block's tail when the \
             binding closes, and at the body root for one refused after that"
        );
        self.taint_classes_owned_by_mismatches();
        self.taint_classes_owned_by_value_reports();
        let mut unresolved_infer_diagnostics = self.take_unsolved_hole_diagnostics();
        unresolved_infer_diagnostics.extend(self.take_unresolved_infer_diagnostics());
        unresolved_infer_diagnostics.extend(self.take_writeback_backstop_diagnostics());
        let owner_clause = self.throws_channels[0].clause.clone();
        let throws = match owner_clause {
            // A closed clause IS the surface (declared wins, rule 1),
            // VERBATIM - the written member order is render fidelity
            // (ruling 3's record-what-the-user-wrote), so no finalize
            // pass here; the sweep proved canonical reordering breaks
            // agreement on the written surface.
            ThrowsClause::Closed(declared) => declared,
            // Open or omitted: the inferred set, with an open clause's
            // named part joining the union (spec rule 3 - callers see
            // declared + inferred).
            ThrowsClause::Inferred | ThrowsClause::Open { .. } => {
                let declared = match owner_clause {
                    ThrowsClause::Open { named } => Some(named),
                    ThrowsClause::Inferred | ThrowsClause::Closed(_) => None,
                };
                let contributions = self.throws_channels[0].contributions.clone();
                // Every block has closed: a contribution still typed by a
                // scoped binding would be published as the owner's surface.
                let contributions = self.drop_escaping_effects(contributions, declared.as_ref());
                // A contribution typed by the sentinel stays in the set: the
                // body's throw set is not determined, and `never` would claim
                // it throws nothing.
                let mut resolved: Vec<Ty> = contributions
                    .iter()
                    .map(|(_, ty)| self.finalize_ty(ty).into_ty())
                    .collect();
                self.result.unknown_throws_param =
                    self.sole_unknown_throws_param(&contributions, &resolved);
                if let Some(named) = declared {
                    resolved.push(named);
                }
                if resolved.is_empty() {
                    Ty::never()
                } else {
                    self.union_of(&resolved)
                }
            }
        };
        // Interface default methods declare a throws contract for all overriding
        // implementors (e.g. `throws Self.Error` on a no-op visitor hook). Their
        // default body does not have to exercise every declared error type —
        // only illegal panic types are checked in `lower.rs`.
        let is_interface_default_method = self.owner_function().is_some_and(|function| {
            matches!(
                baml_compiler2_hir::item_data::method_owner(self.db, function),
                Some(baml_compiler2_hir::item_data::MethodOwner::Interface(_))
            )
        });
        if !is_interface_default_method
            && let ThrowsClause::Closed(declared) = self.throws_channels[0].clause.clone()
            && let Some(root) = self.body_root
        {
            self.throws_contracts.push(ThrowsContract {
                declared,
                contributions: std::mem::take(&mut self.throws_channels[0].contributions),
                at: root,
            });
        }
        for contract in std::mem::take(&mut self.throws_contracts) {
            self.judge_throws_contract_coverage(contract);
        }
        let mut result = std::mem::take(&mut self.result);
        result.throws = throws;
        for ty in result
            .type_of_expr
            .values_mut()
            .chain(result.type_of_pat.values_mut())
            .chain(result.present_types.values_mut())
        {
            *ty = self.finalize_ty(ty).into_ty();
        }
        // Truthiness decisions deferred past the fixpoint (B-1563): a
        // condition still carrying an inference variable at check time
        // decides here, on its FINAL type, so `if (identity(0))` records
        // the same coercion `if (0)` does.
        self.decide_deferred_conditions(&mut result);
        // Provisional checks re-judge now that their expectations solved:
        // a definite failure joins the mismatch table (first writer per
        // expr wins - a direct mismatch is the better message).
        for (expr, expected, actual) in std::mem::take(&mut self.journals.provisional_checks) {
            let expected = self.finalize_ty(&expected).into_ty();
            let actual = self.finalize_ty(&actual).into_ty();
            if expected.has_error() || actual.has_error() || self.cached_subtype(&actual, &expected)
            {
                continue;
            }
            result
                .type_mismatches
                .entry(expr)
                .or_insert((expected, actual));
        }
        for (expected, actual) in result.type_mismatches.values_mut() {
            *expected = self.finalize_ty(expected).into_ty();
            *actual = self.finalize_ty(actual).into_ty();
        }
        // S17: materialize the user-facing diagnostics - the finalized
        // mismatch table plus the pendings, in the shared vocabulary with
        // PLAIN payload types. Sorted by anchor for determinism (the
        // check layer re-sorts globally by span).
        {
            use crate::diagnostics::{
                DiagnosticLocation, DiagnosticSeverity, TirDiagnostic, TirTypeError,
            };
            let mut diags: Vec<TirDiagnostic<'db>> = Vec::new();
            for (location, error) in unresolved_infer_diagnostics {
                diags.push(TirDiagnostic {
                    error,
                    severity: DiagnosticSeverity::Error,
                    primary: location,
                    related: Vec::new(),
                    sources: TypeSources::default(),
                });
            }
            // Expressions with a nominal does-not-implement verdict, keyed
            // by the interface that failed: a mismatch there AGAINST THAT
            // INTERFACE is the same fault restated through subtyping (an
            // argument's provisional check re-judged once its expectation
            // solved), and the verdict is the precise report. Keyed by the
            // anchor alone it also swallows a mismatch against a DIFFERENT
            // interface at the same span - a second fault nothing else
            // reports, which the user would only meet after fixing the first.
            let not_implemented_at: rustc_hash::FxHashSet<(ExprId, baml_type::DeclName)> = self
                .journals
                .pending_diags
                .iter()
                .filter_map(|pending| match pending {
                    PendingDiag::DoesNotImplement {
                        expr, interface, ..
                    } => match interface.kind() {
                        InferTy::Interface(name, ..) => Some((*expr, name.clone())),
                        // Every push site builds this from an interface
                        // existential; nothing else can be the subject of a
                        // does-not-implement verdict.
                        _ => None,
                    },
                    _ => None,
                })
                .collect();
            for (&expr, (expected, actual)) in &result.type_mismatches {
                if !self.direct_mismatch_holds(expected, actual) {
                    continue;
                }
                let sources = self.mismatch_sources(body, &result, expr, expected, actual);
                if let InferTy::Interface(name, ..) = expected.kind()
                    && not_implemented_at.contains(&(expr, name.clone()))
                {
                    continue;
                }
                // A value where only the unit type is admitted reports at
                // the expression that produces it, with its remedy.
                if let Some(&(tail, context)) = self.unit_positions.get(&expr)
                    && self.cached_equivalent(expected, &Ty::null())
                {
                    diags.push(TirDiagnostic {
                        error: TirTypeError::UnitExpected {
                            context,
                            found: self.materialize_ty(actual),
                        },
                        severity: crate::diagnostics::DiagnosticSeverity::Error,
                        primary: DiagnosticLocation::Expr(tail),
                        related: Vec::new(),
                        sources,
                    });
                    continue;
                }
                // A spread operand's mismatch compares what the operand
                // contributes (its element, key or value type) with the
                // literal's slot, and says so.
                if let Some(&container) = self.spread_sites.get(&expr) {
                    diags.push(TirDiagnostic {
                        error: TirTypeError::SpreadTypeMismatch {
                            container,
                            expected: self.materialize_ty(expected),
                            got: self.materialize_ty(actual),
                        },
                        severity: crate::diagnostics::DiagnosticSeverity::Error,
                        primary: DiagnosticLocation::Expr(expr),
                        related: Vec::new(),
                        sources: TypeSources::default(),
                    });
                    continue;
                }
                // The for-desugar's iterability failure reads as its own
                // message (TIR's NotIterable), not a raw interface mismatch.
                let error = match expected.kind() {
                    InferTy::Interface(qtn, _, _)
                        if self.lang().is(baml_base::LangPackage::Baml, qtn.root())
                            && qtn.namespace().len() == 1
                            && qtn.namespace()[0].as_str() == "iter"
                            && qtn.name().as_str() == "Iterable" =>
                    {
                        TirTypeError::NotIterable {
                            ty: self.materialize_ty(actual),
                        }
                    }
                    // BEP-044 wf3 #G18: a value that ALMOST implements an
                    // expected interface through a blanket `implements`
                    // rule - the implementor shape matches but a generic
                    // bound fails - names the unsatisfied bound (rustc's
                    // obligation-cause refinement of a fulfillment error)
                    // rather than a bare mismatch.
                    InferTy::Interface(..) => {
                        match self.first_failing_blanket_bound(actual, expected) {
                            Some(bound) => TirTypeError::BlanketBoundNotSatisfied {
                                value_type: self.materialize_ty(actual),
                                bound,
                            },
                            None => TirTypeError::TypeMismatch {
                                expected: self.materialize_ty(expected),
                                got: self.materialize_ty(actual),
                            },
                        }
                    }
                    _ => TirTypeError::TypeMismatch {
                        expected: self.materialize_ty(expected),
                        got: self.materialize_ty(actual),
                    },
                };
                diags.push(TirDiagnostic {
                    error,
                    severity: DiagnosticSeverity::Error,
                    primary: DiagnosticLocation::Expr(expr),
                    related: Vec::new(),
                    sources,
                });
            }
            // One implicit unit can fail both its join and its expectation;
            // it reports once.
            let mut reported_units: Vec<DiagnosticLocation> = Vec::new();
            for pending in std::mem::take(&mut self.journals.pending_diags) {
                let mut unreachable_is_warning = false;
                let mut related = Vec::new();
                let (error, expr) = match pending {
                    PendingDiag::NonExhaustiveMatch {
                        expr,
                        scrutinee,
                        missing,
                    } => (
                        TirTypeError::NonExhaustiveMatch {
                            scrutinee_type: self.plain_finalized(&scrutinee),
                            missing_cases: missing,
                        },
                        expr,
                    ),
                    PendingDiag::NonExhaustiveCatchAll {
                        expr,
                        keyword,
                        caught,
                        missing,
                    } => (
                        TirTypeError::NonExhaustiveCatchAll {
                            keyword,
                            caught_type: caught,
                            missing_cases: missing,
                        },
                        expr,
                    ),
                    PendingDiag::UnreachableArm { expr, warning } => {
                        unreachable_is_warning = warning;
                        (TirTypeError::UnreachableArm, expr)
                    }
                    PendingDiag::MissingNamedArg { expr, name } => {
                        (TirTypeError::MissingRequiredArgument { name }, expr)
                    }
                    PendingDiag::PositionalDefaultedArg { expr, name } => (
                        TirTypeError::DefaultedParamPassedPositionally { name },
                        expr,
                    ),
                    PendingDiag::UnresolvedCtor {
                        expr,
                        name,
                        suggestions,
                    } => (TirTypeError::UnresolvedType { name, suggestions }, expr),
                    PendingDiag::ConstructedTypeParameter { expr, name } => {
                        (TirTypeError::ConstructedTypeParameter { name }, expr)
                    }
                    PendingDiag::AliasNotConstructible {
                        expr,
                        name,
                        denotes,
                    } => (TirTypeError::CannotConstructAlias { name, denotes }, expr),
                    PendingDiag::AliasTakesNoTypeArgs { expr, name, got } => (
                        TirTypeError::WrongNumberOfTypeArgs {
                            type_name: name,
                            expected: 0,
                            got,
                        },
                        expr,
                    ),
                    PendingDiag::FunctionFieldNeedsParens { expr } => {
                        (TirTypeError::FunctionFieldNeedsParens, expr)
                    }
                    PendingDiag::ExplicitCleanupCall { expr } => {
                        (TirTypeError::ExplicitCleanupCall, expr)
                    }
                    PendingDiag::TupleElementAssign { expr } => {
                        (TirTypeError::TupleElementNotAssignable, expr)
                    }
                    PendingDiag::TupleIndexOutOfRange {
                        expr,
                        index,
                        tuple,
                        variant,
                    } => (
                        TirTypeError::TupleIndexOutOfRange {
                            index,
                            tuple: self.plain_finalized(&tuple),
                            variant: variant.map(|variant| self.plain_finalized(&variant)),
                        },
                        expr,
                    ),
                    PendingDiag::PositionalAfterNamed { expr } => {
                        (TirTypeError::PositionalArgumentAfterNamed, expr)
                    }
                    PendingDiag::DuplicateNamedArg { expr, name } => {
                        (TirTypeError::DuplicateNamedArgument { name }, expr)
                    }
                    PendingDiag::UnresolvedName {
                        expr,
                        name,
                        suggestions,
                    } => (TirTypeError::UnresolvedName { name, suggestions }, expr),
                    PendingDiag::ItemShadowsPackage { expr, name } => {
                        (TirTypeError::ItemShadowsPackage { name }, expr)
                    }
                    PendingDiag::UnresolvedMember { expr, base, member } => (
                        TirTypeError::UnresolvedMember {
                            base_type: self.plain_finalized(&base),
                            member,
                        },
                        expr,
                    ),
                    PendingDiag::ReceiverTypeMustBeKnown { expr, member } => {
                        (TirTypeError::ReceiverTypeMustBeKnown { member }, expr)
                    }
                    PendingDiag::AnnotWf { type_ref, error } => {
                        diags.push(TirDiagnostic {
                            error,
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::BodyTypeRef(type_ref),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::TaggedTagInvalid {
                        at,
                        name,
                        func,
                        kind,
                    } => {
                        let (error, note) = match kind {
                            TaggedTagIssue::NotAFunction => {
                                (TirTypeError::TaggedTagNotAFunction { name }, None)
                            }
                            TaggedTagIssue::NotMarked => (
                                TirTypeError::TaggedTagNotMarked { name },
                                Some(
                                    "add a `//baml:tagged_string` marker comment above this function",
                                ),
                            ),
                            TaggedTagIssue::BadBodyParam => (
                                TirTypeError::TaggedTagBadBodyParam { name },
                                Some(
                                    "the first parameter must be `body: (...) -> baml.TaggedString`",
                                ),
                            ),
                        };
                        let related = match (func, note) {
                            (Some(func), Some(note)) => vec![crate::diagnostics::RelatedNote::new(
                                crate::diagnostics::RelatedLocation::Item(
                                    baml_compiler2_hir::contributions::Definition::Function(func),
                                ),
                                note,
                            )],
                            _ => Vec::new(),
                        };
                        diags.push(TirDiagnostic {
                            error,
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(at),
                            related,
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::ExprPositionHole { expr } => (TirTypeError::CannotInferType, expr),
                    PendingDiag::AmbiguousMember {
                        expr,
                        base,
                        member,
                        sources,
                        is_field,
                        includes_inherent,
                    } => {
                        let receiver = baml_type::Name::new(
                            self.plain_finalized(&base).spell(&self.viewpoint()),
                        );
                        let sources: Vec<String> = sources
                            .iter()
                            .map(|iface| self.qualified_interface_display(iface))
                            .collect();
                        let err = if is_field {
                            TirTypeError::AmbiguousInterfaceField {
                                class_name: receiver,
                                field_name: member,
                                sources: sources.iter().map(baml_type::Name::new).collect(),
                            }
                        } else {
                            TirTypeError::AmbiguousInterfaceMethod {
                                class_name: receiver,
                                method_name: member,
                                sources,
                                includes_inherent,
                            }
                        };
                        (err, expr)
                    }
                    PendingDiag::FieldRequiresProjection {
                        expr,
                        base,
                        member,
                        interface,
                    } => (
                        TirTypeError::InterfaceFieldRequiresProjection {
                            class_name: baml_type::Name::new(
                                self.plain_finalized(&base).spell(&self.viewpoint()),
                            ),
                            field_name: member,
                            interface_name: baml_type::Name::new(
                                self.qualified_interface_display(&interface),
                            ),
                        },
                        expr,
                    ),
                    PendingDiag::SelfRestrictedMember {
                        expr,
                        interface,
                        member,
                        position,
                    } => (
                        TirTypeError::InvalidSelfCallThroughInterface {
                            interface_name: baml_type::Name::new(
                                self.qualified_interface_display(&interface),
                            ),
                            method_name: member,
                            position,
                        },
                        expr,
                    ),
                    PendingDiag::UnionNoCommonInterface { expr, base, member } => (
                        TirTypeError::UnionMemberNoCommonInterface {
                            union: self.plain_finalized(&base),
                            member,
                        },
                        expr,
                    ),
                    PendingDiag::UnionAssociatedTypeConflict {
                        expr,
                        base,
                        member,
                        is_method,
                        types,
                    } => (
                        TirTypeError::UnionMemberAssociatedTypeConflict {
                            union: self.plain_finalized(&base),
                            member,
                            is_method,
                            types: types.iter().map(|ty| self.plain_finalized(ty)).collect(),
                        },
                        expr,
                    ),
                    PendingDiag::BoundedArgNotConcrete {
                        expr,
                        arg,
                        bound,
                        required_for,
                    } => {
                        related = self.required_for_notes(expr, &required_for);
                        (
                            TirTypeError::BoundedTypeArgNotConcrete {
                                arg: self.plain_finalized(&arg),
                                bound: Box::new([self.materialize_interface(&bound)]),
                            },
                            expr,
                        )
                    }
                    PendingDiag::InterfaceFieldInConstruction {
                        object,
                        name,
                        class_field,
                    } => (
                        TirTypeError::InterfaceFieldRequiresQualifiedConstruction {
                            field_name: name,
                            qualified_name: class_field,
                        },
                        object,
                    ),
                    PendingDiag::QualifierNotInterface { expr, target } => (
                        TirTypeError::InvalidInterfaceUpcastTarget {
                            target: self.plain_finalized(&target),
                        },
                        expr,
                    ),
                    PendingDiag::DoesNotImplement {
                        expr,
                        value,
                        interface,
                        required_for,
                    } => {
                        related = self.required_for_notes(expr, &required_for);
                        let interface = self.with_unsolved_pins_elided(&interface);
                        // A value that ALMOST implements the interface
                        // through a blanket `implements` rule - the
                        // implementor shape matches but a generic bound
                        // fails - names the unsatisfied bound (rustc's
                        // obligation-cause refinement of a fulfillment
                        // error) rather than the bare verdict (BEP-044
                        // wf3 #G18).
                        let value = self.finalize_ty(&value);
                        let interface = self.finalize_ty(&interface);
                        // The for-desugar's iterability goal reads as its
                        // own message, keyed on the interface as rustc's
                        // `on_unimplemented` is on the trait.
                        let iterable =
                            self.lang_decl(baml_base::LangPackage::Baml, &["iter"], "Iterable");
                        let error = if let InferTy::Interface(name, ..) = interface.kind()
                            && iterable.as_ref() == Some(name)
                        {
                            TirTypeError::NotIterable {
                                ty: value.to_plain(),
                            }
                        } else {
                            match self.first_failing_blanket_bound(value.as_ty(), interface.as_ty())
                            {
                                Some(bound) => TirTypeError::BlanketBoundNotSatisfied {
                                    value_type: value.to_plain(),
                                    bound,
                                },
                                None => TirTypeError::TypeDoesNotImplementInterface {
                                    value_type: value.to_plain(),
                                    interface: interface.to_plain(),
                                },
                            }
                        };
                        (error, expr)
                    }
                    PendingDiag::AmbiguousImplementation {
                        expr,
                        value,
                        interface,
                        required_for,
                    } => {
                        related = self.required_for_notes(expr, &required_for);
                        let interface = self.with_unsolved_pins_elided(&interface);
                        (
                            TirTypeError::AmbiguousImplementation {
                                value_type: self.plain_finalized(&value),
                                interface: self.plain_finalized(&interface),
                            },
                            expr,
                        )
                    }
                    PendingDiag::WrongTypeArgArity {
                        expr,
                        callee,
                        expected,
                        got,
                    } => (
                        TirTypeError::WrongTypeArgArity {
                            callee_name: callee,
                            expected,
                            got,
                        },
                        expr,
                    ),
                    PendingDiag::GenericFunctionValueNotSpecialized {
                        expr,
                        name,
                        reference,
                        inference_evidence,
                        specialization_args,
                        unconditional,
                        had_expected_type,
                        generic_params,
                        binding_name,
                        function_shape,
                        annotation_ty,
                        specialization_example_is_safe,
                        specialization_syntax_available,
                    } => {
                        let has_unresolved_user_arg = inference_evidence
                            .iter()
                            .any(|arg| self.finalize_ty(arg).has_error());
                        if !unconditional && !has_unresolved_user_arg {
                            continue;
                        }
                        let specialization_example =
                            if specialization_example_is_safe && specialization_syntax_available {
                                let mut args = Vec::with_capacity(generic_params.len());
                                if let Some(specialization_args) = specialization_args {
                                    for arg in &specialization_args {
                                        let finalized = self.finalize_ty(arg);
                                        args.push(
                                            rendered_plain(&diagnostic_example_ty(&finalized))
                                                .spell(&self.viewpoint()),
                                        );
                                    }
                                } else {
                                    args.resize(generic_params.len(), "int".to_string());
                                }
                                Some(args.join(", "))
                            } else {
                                None
                            };
                        // Insertable source: an example naming a package this
                        // package cannot spell is no example.
                        let annotation_example = annotation_ty.and_then(|ty| {
                            let finalized = self.finalize_ty(&ty);
                            self.viewpoint()
                                .source_text(&rendered_plain(&diagnostic_example_ty(&finalized)))
                                .ok()
                        });
                        (
                            TirTypeError::GenericFunctionValueNotSpecialized {
                                name,
                                reference,
                                had_expected_type,
                                generic_params,
                                binding_name,
                                function_shape,
                                annotation_example,
                                specialization_example,
                                specialization_syntax_available,
                            },
                            expr,
                        )
                    }
                    PendingDiag::ComputedGenericArgumentRequiresLetType { expr, name } => (
                        TirTypeError::ComputedGenericArgumentRequiresLetType { name },
                        expr,
                    ),
                    PendingDiag::LetTypePendingOperand { expr } => {
                        (TirTypeError::LetTypePendingOperand, expr)
                    }
                    PendingDiag::MountedPackageCallUnsupported { expr, path } => {
                        (TirTypeError::MountedPackageCallUnsupported { path }, expr)
                    }
                    PendingDiag::InvalidAssignmentTarget { expr, path } => {
                        (TirTypeError::InvalidAssignmentTarget { path }, expr)
                    }
                    PendingDiag::InvalidRegexPattern {
                        expr,
                        kind,
                        message,
                        offset,
                    } => (
                        TirTypeError::InvalidRegexPattern {
                            kind,
                            message,
                            offset,
                        },
                        expr,
                    ),
                    PendingDiag::ScopedTypeEscapesBlock {
                        at,
                        name,
                        value,
                        kind,
                    } => {
                        let value = self.plain_finalized(&value);
                        // The thrown type is final here, so this is where the
                        // remedy the label names can be computed rather than
                        // described.
                        let kind = match kind {
                            ScopedTypeEscapeKind::Thrown { .. } => ScopedTypeEscapeKind::Thrown {
                                relaxation: Some(nearest_scoped_relaxation(
                                    &value,
                                    RelaxationVariance::Covariant,
                                )),
                            },
                            other => other,
                        };
                        (
                            TirTypeError::ScopedTypeEscapesBlock { name, value, kind },
                            at,
                        )
                    }
                    PendingDiag::CannotConstructReflectionKind { expr, class_name } => (
                        TirTypeError::CannotConstructReflectionKind { class_name },
                        expr,
                    ),
                    PendingDiag::CannotConstructOpaqueClass { expr, class_name } => (
                        TirTypeError::CannotConstructOpaqueClass { class_name },
                        expr,
                    ),
                    PendingDiag::CannotConstructBuiltinCompanion {
                        expr,
                        class_name,
                        companion,
                    } => (
                        TirTypeError::CannotConstructBuiltinCompanion {
                            class_name,
                            companion,
                        },
                        expr,
                    ),
                    PendingDiag::NotCallable { expr, ty } => (
                        TirTypeError::NotCallable {
                            ty: self.plain_finalized(&ty),
                        },
                        expr,
                    ),
                    PendingDiag::InvalidSpreadOperand {
                        expr,
                        ty,
                        container,
                    } => {
                        let ty = self.plain_finalized(&ty);
                        // An operand whose type never resolved finalized as
                        // the error type, which is only ever filled in
                        // beside a diagnostic of its own (the unannotated
                        // lambda parameter, the unknown type).
                        if baml_type::contains_error(&ty) {
                            continue;
                        }
                        (TirTypeError::InvalidSpreadOperand { ty, container }, expr)
                    }
                    PendingDiag::ArgCountMismatch {
                        expr,
                        expected,
                        got,
                    } => (TirTypeError::ArgumentCountMismatch { expected, got }, expr),
                    PendingDiag::UnknownNamedArg { expr, name } => {
                        (TirTypeError::UnknownNamedArgument { name }, expr)
                    }
                    PendingDiag::TraceUnsupportedCall { expr } => {
                        (TirTypeError::TraceUnsupportedCall, expr)
                    }
                    PendingDiag::OperatorNotApplicable {
                        expr,
                        interface,
                        lhs,
                        rhs,
                    } => {
                        use baml_compiler2_ast::{BinaryOp, UnaryOp};
                        let lhs = self.plain_finalized(&lhs);
                        let rhs = rhs.map(|ty| self.plain_finalized(&ty));
                        let error = match (interface, rhs) {
                            ("Index", _) => TirTypeError::NotIndexable { ty: lhs },
                            ("Negate", _) => TirTypeError::InvalidUnaryOp {
                                op: UnaryOp::Neg,
                                operand: lhs,
                            },
                            (_, Some(rhs)) => {
                                let op = match interface {
                                    "Add" => BinaryOp::Add,
                                    "Subtract" => BinaryOp::Sub,
                                    "Multiply" => BinaryOp::Mul,
                                    "Divide" => BinaryOp::Div,
                                    "Remainder" => BinaryOp::Mod,
                                    "BitAnd" => BinaryOp::BitAnd,
                                    "BitOr" => BinaryOp::BitOr,
                                    "BitXor" => BinaryOp::BitXor,
                                    "ShiftLeft" => BinaryOp::Shl,
                                    "ShiftRight" => BinaryOp::Shr,
                                    _ => BinaryOp::Add,
                                };
                                TirTypeError::InvalidBinaryOp { op, lhs, rhs }
                            }
                            (_, None) => TirTypeError::InvalidUnaryOp {
                                op: UnaryOp::Neg,
                                operand: lhs,
                            },
                        };
                        diags.push(TirDiagnostic {
                            error,
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(expr),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::InterpolatedMaybeNull { expr, ty } => (
                        TirTypeError::InterpolatedValueMaybeNull {
                            ty: self.plain_finalized(&ty),
                        },
                        expr,
                    ),
                    PendingDiag::InterpolatedRoleMarker { expr, ty } => (
                        TirTypeError::RoleMarkerInUntaggedTemplate {
                            ty: self.plain_finalized(&ty),
                        },
                        expr,
                    ),
                    PendingDiag::BareOutputFormatReference { expr } => {
                        (TirTypeError::OutputFormatNotCalled, expr)
                    }
                    PendingDiag::ConditionAlwaysConst {
                        expr,
                        ty,
                        always_true,
                    } => {
                        let ty = self.plain_finalized(&ty);
                        if let (Some(body), baml_type::Ty::Function { params, .. }) = (body, &ty) {
                            diags.push(Self::uncalled_function_diagnostic(
                                body,
                                expr,
                                params.iter().all(baml_type::FunctionParamTy::is_optional),
                            ));
                            continue;
                        }
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ConditionAlwaysConstant {
                                ty: Some(ty),
                                always_true,
                            },
                            severity: DiagnosticSeverity::Warning,
                            primary: DiagnosticLocation::Expr(expr),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::UnnecessaryOptionalChain {
                        expr,
                        expr_text,
                        base_text,
                    } => (
                        TirTypeError::UnnecessaryOptionalChaining {
                            expr: expr_text,
                            base: base_text,
                        },
                        expr,
                    ),

                    PendingDiag::UnknownPatternField {
                        pat,
                        class_name,
                        field_name,
                        declared,
                    } => {
                        let suggestions = crate::diagnostics::similar_name_suggestions(
                            &field_name,
                            declared.iter(),
                        );
                        diags.push(TirDiagnostic {
                            error: TirTypeError::UnknownClassPatternField {
                                class_name,
                                field_name,
                                suggestions,
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::SelflessInstanceMember {
                        expr,
                        interface_name,
                        member,
                    } => (
                        TirTypeError::SelflessInstanceMember {
                            interface_name,
                            method_name: member,
                        },
                        expr,
                    ),
                    PendingDiag::ItemProjectionSelfSlot {
                        expr,
                        var,
                        interface,
                        member,
                        dispatch,
                        value_position,
                    } => {
                        let slot = self.finalize_ty(&var);
                        // `never` names no implementor (it satisfies any bound
                        // vacuously by subtyping, which is exactly why it must
                        // be caught here), and a LITERAL type is not an
                        // implementor either — impls attach to its base, so a
                        // `Self`-returning method would produce a base-typed
                        // value inhabiting the literal type.
                        if matches!(slot.kind(), InferTy::Never | InferTy::Literal(..)) {
                            diags.push(TirDiagnostic {
                                error: TirTypeError::SelflessMethodNeedsConcreteSelf {
                                    interface_name: baml_type::Name::new(
                                        self.qualified_interface_display(&interface),
                                    ),
                                    method_name: member,
                                    self_ty: self.materialize_ty(&slot),
                                },
                                severity: crate::diagnostics::DiagnosticSeverity::Error,
                                primary: DiagnosticLocation::Expr(expr),
                                related: Vec::new(),
                                sources: TypeSources::default(),
                            });
                            continue;
                        }
                        if !matches!(slot.kind(), InferTy::Interface(..) | InferTy::Union(..)) {
                            continue;
                        }
                        let interface_name =
                            baml_type::Name::new(self.qualified_interface_display(&interface));
                        match dispatch {
                            crate::callable::SelfDispatch::Breaks(position) => (
                                TirTypeError::InvalidSelfCallThroughInterface {
                                    interface_name,
                                    method_name: member,
                                    position,
                                },
                                expr,
                            ),
                            crate::callable::SelfDispatch::NoSelfParam => (
                                TirTypeError::SelflessMethodNeedsConcreteSelf {
                                    interface_name,
                                    method_name: member,
                                    self_ty: self.materialize_ty(&slot),
                                },
                                expr,
                            ),
                            // A CALL dispatches off the `Self`-typed
                            // argument's runtime type; a reified value has
                            // no resolution moment.
                            crate::callable::SelfDispatch::OnParam(_) if value_position => (
                                TirTypeError::ErasedSelfMethodValue {
                                    interface_name,
                                    method_name: member,
                                    self_ty: self.materialize_ty(&slot),
                                },
                                expr,
                            ),
                            crate::callable::SelfDispatch::OnParam(_) => continue,
                        }
                    }
                    PendingDiag::ScrutineeTypeMustBeKnown { expr, full_type } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::TypeMustBeKnown { full_type },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(expr),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::ListPatternNeverMatches { pat, scrutinee } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ListPatternNeverMatches {
                                scrutinee: self.plain_finalized(&scrutinee),
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::UninferredPatternTypeParam { pat, name } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::CannotInferTypeParameter { name },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::UninferredPatternAssociatedType { pat, name } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::CannotInferAssociatedType { name },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::ExtraneousThrows { at, extra_types } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ExtraneousThrowsDeclaration { extra_types },
                            severity: DiagnosticSeverity::Warning,
                            primary: DiagnosticLocation::Expr(at),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::ImpreciseUnknownThrows {
                        at,
                        inferred,
                        needs_declaration,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ImpreciseUnknownThrows {
                                inferred,
                                needs_declaration,
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(at),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::ReturnOutsideFunctionBody { at, context } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ReturnOutsideFunctionBody { context },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: at,
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::AssignmentToGlobal { target, name } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::AssignmentToGlobal { name },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(target),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::BoundedLetTypeRequiresElse { stmt, name } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::BoundedLetTypeRequiresElse { name },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Stmt(stmt),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::DeferEscape { at, keyword } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::DeferControlFlowEscape { keyword },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: at,
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::LoopControlOutsideLoop {
                        stmt,
                        keyword,
                        barrier,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::LoopControlOutsideLoop { keyword, barrier },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Stmt(stmt),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::LoopControlInLoopHeader {
                        stmt,
                        keyword,
                        slot,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::LoopControlInLoopHeader { keyword, slot },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Stmt(stmt),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::ImplicitUnit { site, demand } => {
                        if reported_units.contains(&site.at) {
                            continue;
                        }
                        // An error sentinel is a context already diagnosed.
                        let (context, admitted) = match demand {
                            UnitDemand::Expected(expected) => {
                                // A variable nothing solved is not one: it
                                // finalizes to the sentinel with no report of
                                // its own, and it did not solve to unit.
                                let unsolved = self.table.resolve_completely(&expected).has_infer();
                                let expected = self.finalize_ty(&expected);
                                let admitted = !unsolved
                                    && (matches!(expected.kind(), InferTy::Error)
                                        || self.cached_equivalent(&expected, &Ty::null()));
                                (expected, admitted)
                            }
                            UnitDemand::Joined(others) => {
                                let others = self.finalize_ty(&others);
                                let admitted = self.cached_subtype(&others, &Ty::null());
                                (others, admitted)
                            }
                        };
                        if admitted {
                            continue;
                        }
                        reported_units.push(site.at.clone());
                        // A context with a hole in it (`!error`) is
                        // compatible with anything, so nothing is known of
                        // what would fit it.
                        let whole = !context.has_error();
                        let (form, primary) = match site.form {
                            UnitSiteForm::BlockWithoutTail { last_value } => {
                                // A value of the wanted type right before
                                // the end of the block is the likelier slip
                                // than a missing one, and reports where its
                                // `;` is.
                                let discarded = last_value.filter(|(_, value)| {
                                    whole
                                        && result.type_of_expr.get(value).cloned().is_some_and(
                                            |ty| {
                                                let ty = self.finalize_ty(&ty);
                                                !ty.has_error()
                                                    && !matches!(ty.kind(), InferTy::Never)
                                                    && !self.cached_subtype(&ty, &Ty::null())
                                                    && self.cached_subtype(&ty, &context)
                                            },
                                        )
                                });
                                (
                                    ImplicitUnitForm::BlockWithoutTail {
                                        discards_value: discarded.is_some(),
                                    },
                                    discarded.map_or(site.at, |(stmt, _)| {
                                        DiagnosticLocation::Stmt(stmt)
                                    }),
                                )
                            }
                            UnitSiteForm::IfWithoutElse => {
                                (ImplicitUnitForm::IfWithoutElse, site.at)
                            }
                            UnitSiteForm::BareReturn => (ImplicitUnitForm::BareReturn, site.at),
                        };
                        let admits_unit = whole && self.cached_subtype(&Ty::null(), &context);
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ImplicitUnit {
                                form,
                                expected: context.to_plain(),
                                admits_unit,
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary,
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::UnresolvedShorthand {
                        expr,
                        name,
                        suggestions,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::UnresolvedPropertyShorthand { name, suggestions },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(expr),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::ComparisonAlwaysDisjoint { at, op, lhs, rhs } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ComparisonAlwaysDisjoint {
                                op,
                                lhs: self.plain_finalized(&lhs),
                                rhs: self.plain_finalized(&rhs),
                            },
                            severity: DiagnosticSeverity::Warning,
                            primary: DiagnosticLocation::Expr(at),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::OrderingDifferentTypes { at, op, lhs, rhs } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::OrderingDifferentTypes {
                                op,
                                lhs: self.plain_finalized(&lhs),
                                rhs: self.plain_finalized(&rhs),
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(at),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::OrderingRequiresCompare { at, op, ty } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::OrderingRequiresCompare {
                                op,
                                ty: self.plain_finalized(&ty),
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(at),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::UnknownObjectField {
                        object,
                        value,
                        class_name,
                        declared,
                        name,
                        shorthand,
                    } => {
                        let suggestions =
                            crate::diagnostics::similar_name_suggestions(&name, declared.iter());
                        let error = if shorthand {
                            TirTypeError::UnknownClassPropertyShorthand {
                                class_name,
                                name,
                                suggestions,
                            }
                        } else {
                            TirTypeError::UnknownClassField {
                                class_name,
                                field_name: name,
                                suggestions,
                            }
                        };
                        diags.push(TirDiagnostic {
                            error,
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::ObjectFieldName(object, value),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::MissingRequiredObjectFields {
                        object,
                        class_name,
                        field_names,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::MissingRequiredClassFields {
                                class_name,
                                field_names,
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(object),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }

                    PendingDiag::ThrowsViolation {
                        at,
                        declared,
                        extra,
                    } => {
                        let declared = self.finalize_ty(&declared);
                        let extra = self.finalize_ty(&extra);
                        // A check can fail MID-INFERENCE on open variables
                        // later resolution satisfies; cascades suppress.
                        if declared.has_error()
                            || extra.has_error()
                            || self.cached_subtype(&extra, &declared)
                        {
                            continue;
                        }
                        // A synthetic-effect-param extra traces to a
                        // CALLBACK parameter: the humanized wording names
                        // it (TIR's CallbackThrowsContractViolation).
                        if let InferTy::TypeVar(param) = extra.kind()
                            && baml_type::is_synthetic_effect_param(param.name())
                            && let Some(callback) = self.callback_param_for_effect(param)
                        {
                            diags.push(TirDiagnostic {
                                error: TirTypeError::CallbackThrowsContractViolation {
                                    callback_name: callback,
                                    declared: declared.to_plain(),
                                    concrete_throws: None,
                                },
                                severity: crate::diagnostics::DiagnosticSeverity::Error,
                                primary: DiagnosticLocation::Expr(at),
                                related: Vec::new(),
                                sources: TypeSources::default(),
                            });
                            continue;
                        }
                        let Some(extra_union) = throws_clause_union(
                            crate::throw_facts::flatten_declared_ty_to_facts(&extra.to_plain()),
                        ) else {
                            continue;
                        };
                        let declared_plain = declared.to_plain();
                        let unknown_help = match &extra_union {
                            baml_type::Ty::Unknown => true,
                            baml_type::Ty::Union(members) => members
                                .iter()
                                .any(|member| matches!(member, baml_type::Ty::Unknown)),
                            _ => false,
                        }
                        .then(|| self.unknown_throws_help(&declared_plain, at));
                        // The error-CHANNEL pin (B-1082): a surviving
                        // violation also records on the mismatch channel
                        // at the thrown value. This runs AFTER the
                        // mismatch render loop above, so E0096 stays the
                        // one user-facing diagnostic for it.
                        result
                            .type_mismatches
                            .entry(at)
                            .or_insert((declared.into_ty(), extra.clone().into_ty()));
                        diags.push(TirDiagnostic {
                            error: TirTypeError::ThrowsContractViolation {
                                declared: declared_plain,
                                extra: extra_union,
                                unknown_help,
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(at),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::PatternScrutMismatch {
                        pat,
                        expected,
                        found,
                    } => {
                        let expected = self.plain_finalized(&expected);
                        let got = self.plain_finalized(&found);
                        // A hole in the pattern's type, `[..let r: (_)[]]`,
                        // was filled with what the pattern has to take.
                        if expected == got {
                            continue;
                        }
                        diags.push(TirDiagnostic {
                            error: TirTypeError::TypeMismatch { expected, got },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::TupleTypeTestNeverMatches {
                        pat,
                        scrutinee,
                        tested,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::TupleTypeTestNeverMatches {
                                scrutinee: self.plain_finalized(&scrutinee),
                                tested: self.plain_finalized(&tested),
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::UnresolvedPatternName {
                        pat,
                        name,
                        suggestions,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::UnresolvedType { name, suggestions },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::RestNotBinding { pat } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::RestSubPatternNotBinding,
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::OrBindingConflict {
                        pat,
                        name,
                        first,
                        other,
                    } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::OrPatternBindingTypeMismatch {
                                name,
                                first_type: self.plain_finalized(&first),
                                other_type: self.plain_finalized(&other),
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::TagArgNotConstant { expr } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::TagArgNotConstant,
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Expr(expr),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::GenericDestructureNoArgs { pat, class_name } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::GenericClassDestructureRequiresTypeArgs {
                                class_name,
                            },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::BodyAnnot { type_ref, kind } => {
                        diags.push(TirDiagnostic {
                            error: crate::lower::lowering_diag_error(&kind),
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::BodyTypeRef(type_ref),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::RefutableLet { pat, context } => {
                        diags.push(TirDiagnostic {
                            error: TirTypeError::RefutablePatternInLet { context },
                            severity: crate::diagnostics::DiagnosticSeverity::Error,
                            primary: DiagnosticLocation::Pat(pat),
                            related: Vec::new(),
                            sources: TypeSources::default(),
                        });
                        continue;
                    }
                    PendingDiag::LetElseMustDiverge { expr, got } => (
                        TirTypeError::LetElseMustDiverge {
                            got: self.plain_finalized(&got),
                        },
                        expr,
                    ),
                };
                let severity =
                    if matches!(error, TirTypeError::UnreachableArm) && unreachable_is_warning {
                        DiagnosticSeverity::Warning
                    } else {
                        DiagnosticSeverity::Error
                    };
                let primary = if matches!(error, TirTypeError::TupleIndexOutOfRange { .. }) {
                    DiagnosticLocation::ExprMember(expr)
                } else {
                    DiagnosticLocation::Expr(expr)
                };
                diags.push(TirDiagnostic {
                    error,
                    severity,
                    primary,
                    related,
                    sources: TypeSources::default(),
                });
            }
            if let Some(body) = body {
                reachability::add_diagnostics(body, &result, &self.loop_verdicts, &mut diags);
            }
            // Ban explicit user calls and method-value references to
            // `baml.Cleanup.cleanup` across every dispatch form (direct,
            // optional, bound method value, class-static UFCS, interface-
            // qualified, qualified-as, generic bound, dynamic interface, and
            // intermediate path segments). Compiler-generated GC finalizer
            // dispatch does not go through expression member resolution.
            let mut explicit_cleanup_exprs: rustc_hash::FxHashSet<ExprId> =
                rustc_hash::FxHashSet::default();
            for (&expr, resolution) in &result.member_resolutions {
                if is_cleanup_method_resolution(self.db, resolution) {
                    explicit_cleanup_exprs.insert(expr);
                }
            }
            for (&expr, path) in &result.path_resolutions {
                if path
                    .resolutions()
                    .any(|res| is_cleanup_method_resolution(self.db, res))
                {
                    explicit_cleanup_exprs.insert(expr);
                }
            }
            for expr in explicit_cleanup_exprs {
                diags.push(TirDiagnostic {
                    error: TirTypeError::ExplicitCleanupCall,
                    severity: DiagnosticSeverity::Error,
                    primary: DiagnosticLocation::Expr(expr),
                    related: Vec::new(),
                    sources: TypeSources::default(),
                });
            }
            // The finish fixpoint may re-attempt a failing obligation
            // once per round - identical findings collapse to one.
            diags.sort_by_key(|d| match d.primary {
                DiagnosticLocation::Expr(id)
                | DiagnosticLocation::ExprMember(id)
                | DiagnosticLocation::ExprSegment(id, _)
                | DiagnosticLocation::LambdaParameter(id, _)
                | DiagnosticLocation::ObjectFieldName(_, id) => (0u8, u32::from(id.into_raw())),
                DiagnosticLocation::Stmt(id) => (1, u32::from(id.into_raw())),
                DiagnosticLocation::TypeAnnot(id) => (2, u32::from(id.into_raw())),
                DiagnosticLocation::Pat(id) => (4, u32::from(id.into_raw())),
                DiagnosticLocation::BodyTypeRef(id) => {
                    (5, u32::from(self.type_refs.raw_id(id).into_raw()))
                }
                DiagnosticLocation::Span(range) => (3, u32::from(range.start())),
            });
            diags.dedup();
            result.diagnostics = diags;
        }
        // The writeback pass covers every recorded table (rustc's
        // `resolve_type_vars_in_body`): the virtual-field VIEW and the
        // path ladders' per-segment types carry types.
        for resolution in result.member_resolutions.values_mut() {
            finalize_member_resolution(&mut self, resolution);
        }
        for path in result.path_resolutions.values_mut() {
            path.base_ty = self.finalize_ty(&path.base_ty).into_ty();
            for segment in &mut path.members {
                segment.ty = self.finalize_ty(&segment.ty).into_ty();
                if let Some(resolution) = &mut segment.resolution {
                    finalize_member_resolution(&mut self, resolution);
                }
            }
        }
        for plan in result.call_plans.values_mut() {
            for ty in &mut plan.type_args {
                *ty = self.finalize_ty(ty).into_ty();
            }
            for CallTypeArgPlan { ty, emission_ty } in &mut plan.slots {
                *ty = self.finalize_ty(ty).into_ty();
                *emission_ty = self.finalize_emission_ty(emission_ty).into_ty();
            }
        }
        for adjustments in result.expr_adjustments.values_mut() {
            for adjustment in adjustments.iter_mut() {
                adjustment.target = self.finalize_ty(&adjustment.target).into_ty();
            }
        }
        self.materialize_result(result)
    }

    /// `interface` (an existential) without the pins inference never solved.
    /// A note for each goal whose confirmed impl required a reported goal,
    /// the nearest first (rustc's "required for `X` to implement `I`"), all
    /// at the reported expression: they tie a bound replayed from an impl
    /// header back to the goal the program wrote. A self-satisfying impl
    /// repeats one requirement down its chain, which is noted once.
    fn required_for_notes(
        &mut self,
        at: ExprId,
        required_for: &[obligations::RequiredFor],
    ) -> Vec<crate::diagnostics::RelatedNote<'db>> {
        let vp = self.viewpoint();
        let mut notes: Vec<crate::diagnostics::RelatedNote<'db>> = Vec::new();
        for goal in required_for.iter().rev() {
            let interface = self.with_unsolved_pins_elided(&goal.interface.existential());
            let message = format!(
                "required for `{}` to implement `{}`",
                self.plain_finalized(&goal.subject).render_with(&vp),
                self.plain_finalized(&interface).render_with(&vp),
            );
            if notes.iter().all(|note| note.message != message) {
                notes.push(crate::diagnostics::RelatedNote::new(
                    crate::diagnostics::RelatedLocation::Expr(at),
                    message,
                ));
            }
        }
        notes
    }

    /// A failed goal leaves its pins open - only the impl that proved it
    /// would have bound them - so they say nothing about what the user has
    /// to fix, and the interface reads better named by the part that DID
    /// resolve. Not a spelling rule: an unsolved type printing as `!error`
    /// is a true report of an inference failure and is left alone
    /// everywhere else.
    fn with_unsolved_pins_elided(&mut self, interface: &Ty) -> Ty {
        let resolved = self.table.resolve_completely(interface);
        let InferTy::Interface(name, args, pins) = resolved.kind() else {
            return resolved;
        };
        let pins: Box<[_]> = pins
            .iter()
            .filter(|(_, pin)| !pin.has_infer() && !pin.has_error())
            .cloned()
            .collect();
        Ty::intern(InferTy::Interface(name.clone(), args.clone(), pins))
    }

    /// [`finalize_ty`](Self::finalize_ty) + the total plain exit: the
    /// one-step form for diagnostic payloads and other plain-vocabulary
    /// consumers inside `finish`.
    fn plain_finalized(&mut self, ty: &Ty) -> baml_type::Ty {
        self.finalize_ty(ty).to_plain()
    }

    /// One recorded type, finalized: solved variables substituted,
    /// survivors erased to the local Error sentinel, unions
    /// re-canonicalized (skipped for error-carrying types - the canonical
    /// algebra is Error-tolerant and would collapse them arbitrarily).
    /// The [`ClosedTy`] return IS the finalize guarantee: nothing leaves
    /// this function still carrying a variable.
    fn finalize_ty(&mut self, ty: &Ty) -> ClosedTy {
        let resolved = self.table.resolve_completely(ty);
        let erased = erase_infer(&resolved);
        if erased.has_error() {
            // Errors stay LOCAL, but the cleanup pass still runs: the
            // union constructor above is identity-safe on error
            // members, so one erased var no longer leaves the whole
            // tree's unions syntactic.
            return self.canonicalize_unions(&erased);
        }
        let reduced = self.reduce_projections(&erased, PROJECTION_FINALIZE_FUEL);
        self.canonicalize_unions(&reduced)
    }

    /// Finalize a written type for runtime emission. This performs the same
    /// substitution, inference cleanup, and mandatory projection reduction as
    /// semantic finalization, but deliberately leaves every union node in its
    /// written order instead of applying union set algebra.
    fn finalize_emission_ty(&mut self, ty: &Ty) -> ClosedTy {
        let resolved = self.table.resolve_completely(ty);
        let erased = erase_infer(&resolved);
        self.reduce_projections(&erased, PROJECTION_FINALIZE_FUEL)
    }

    /// A type with every union node's SPELLING normalized: members resolved,
    /// flattened, `never` dropped, duplicates removed.
    ///
    /// [`Self::union_of`] leaves a union syntactic while any member still
    /// carries a variable, because the canonical algebra needs var-free input.
    /// Resolution then solves those variables without revisiting the union
    /// node, so a join of two generic calls (`[f(), g()]`) goes on spelling
    /// two members that are by then the same type. Anything that relates or
    /// dispatches on that spelling gets the wrong answer: a union answers only
    /// through an interface every arm shares, and unification against a
    /// non-union has no arm to pick.
    ///
    /// Deliberately dedup only, not the canonical algebra: absorption and
    /// literal-into-base are SEMANTIC steps that erase literal freshness, and
    /// flow narrowing downstream reads that freshness. Removing a member equal
    /// to one already there changes no type.
    /// `Ty` is hash-consed, so a type that reaches the same child twice
    /// (`Pair<P, P>` holds ONE node under two handles) is a DAG whose tree
    /// unfolding is exponentially larger. `map_children` walks the tree, so
    /// the descent is memoized per call on the interned handle: the DAG is
    /// visited once per node instead of once per path. The memo is local to
    /// one call because the walk RESOLVES as it goes, and the table may solve
    /// a variable between calls.
    fn deduped_unions(&mut self, ty: &Ty) -> Ty {
        let mut memo = FxHashMap::default();
        self.deduped_unions_memo(ty, &mut memo)
    }

    fn deduped_unions_memo(&mut self, ty: &Ty, memo: &mut FxHashMap<Ty, Ty>) -> Ty {
        if let Some(cached) = memo.get(ty) {
            return cached.clone();
        }
        let resolved = self.table.resolve_completely(ty);
        let deduped = if resolved.has_union() {
            let rebuilt = Ty::intern(
                resolved
                    .kind()
                    .map_children(|child| self.deduped_unions_memo(child, memo)),
            );
            match rebuilt.kind() {
                InferTy::Union(members) => syntactic_union(members),
                _ => rebuilt,
            }
        } else {
            resolved
        };
        memo.insert(ty.clone(), deduped.clone());
        deduped
    }

    /// Post-substitution projection normalization (rustc's
    /// instantiate-then-normalize; rust-analyzer normalizes projections at
    /// the result boundary the same way): every projection the oracle can
    /// determine reduces, so results and renders show what the type IS -
    /// `(IntStore as Store).Item` finalizes as `int`. Targeted rather than
    /// full canonicalization, which would also expand nominal aliases;
    /// renders keep those by design.
    fn reduce_projections(&self, ty: &ClosedTy, fuel: u32) -> ClosedTy {
        if fuel == 0 || !ty.has_projection() {
            return ty.clone();
        }
        let rebuilt = ty.map_children(|child| self.reduce_projections(child, fuel));
        // Node-local normalization (rustc's lazy normalize): a ground
        // projection reduces through the oracle. The closed descent means
        // the plain image is total; destructuring it hands the oracle its
        // native vocabulary in one step.
        if let InferTy::AssociatedTypeProjection { .. } = rebuilt.kind()
            && let baml_type::Ty::AssociatedTypeProjection {
                base,
                interface,
                member,
                ..
            } = rebuilt.to_plain()
            && let baml_type::normalize::ProjectionStep::Reduced(step) =
                baml_type::normalize::TypeContext::project(
                    &self.facts,
                    &base,
                    &interface,
                    &member,
                    fuel,
                )
        {
            return self.reduce_projections(&ClosedTy::from_plain(&step), fuel - 1);
        }
        rebuilt
    }

    /// The element a `for (let x in coll)` loop yields for a non-list
    /// collection: the projection `(coll as baml.iter.Iterable).Item`,
    /// reduced through the oracle - r-a's for-loop shape (the element IS
    /// `<C as IntoIterator>::Item`, resolved by trait solving; here the
    /// I5 projection candidate order, so param-env bounds on a rigid `T`
    /// and `implements` blocks on classes both answer). A projection the
    /// oracle cannot determine stays the error sentinel: iteration over
    /// a type with no `Iterable` evidence has no element type.
    ///
    /// The loop calls `iter` and `next`, so it throws what they throw: the
    /// projection `(coll as baml.iter.Iterable).Error`, recorded at the
    /// collection as a call records its callee's throws.
    fn iteration_item(&mut self, collection: &Ty, at: ExprId) -> Ty {
        let Some(iterable_decl) =
            self.lang_decl(baml_base::LangPackage::Baml, &["iter"], "Iterable")
        else {
            return Ty::error();
        };
        let iterable =
            baml_type::interned::InferInterface::new(iterable_decl, Box::new([]), Box::new([]));
        // rustc's for-desugar is an `into_iter` CALL: the iterability
        // obligation registers against the collection (selection
        // forces its vars; an unsatisfiable subject records the
        // mismatch at the collection expression), and the element is
        // the Item projection - resolved through the same structure
        // demand receivers use, deferred while vars remain like any
        // other projection.
        self.register_obligation(obligations::Obligation::implements(
            collection.clone(),
            iterable.clone(),
            at,
            obligations::GoalPurpose::Coercion,
        ));
        let existential = iterable.existential();
        let error = Ty::intern(InferTy::AssociatedTypeProjection {
            base: collection.clone(),
            interface: iterable.clone(),
            member: baml_type::Name::new("Error"),
        });
        let projection = Ty::intern(InferTy::AssociatedTypeProjection {
            base: collection.clone(),
            interface: iterable.clone(),
            member: baml_type::Name::new("Item"),
        });
        let reduced = self.structurally_resolve(&projection);
        if reduced.has_projection() && !reduced.has_infer() {
            // Ground and irreducible. Two legitimate outcomes, split by
            // the SAME verdict the finalize filter applies to the
            // obligation's mismatch (one spelling, one verdict - B-1576):
            // a collection that fails `Iterable` reports E0006, so its
            // element is the DIAGNOSED error sentinel and consumers
            // suppress cascades (rustc's guaranteed-error discipline). A
            // collection that satisfies the bound keeps the projection AS
            // the element - rustc's rigid `<T as IntoIterator>::Item`,
            // which `lower_to_runtime` carries for per-receiver dispatch;
            // erasing it to an error rejected legal generic and union
            // collections without any diagnostic (the shipped abort).
            // Judge only a CLOSED collection (an open one defers to later
            // resolution, as before), and canonicalize only under that
            // gate: the semantic join is meaningless on open input, and
            // running it first was a latent ICE.
            let collection = self.table.resolve_completely(collection);
            if let Ok(collection) = ClosedTy::try_from(&collection) {
                let canonical = self.canonicalize_unions(&collection);
                if !self.cached_subtype(&canonical, &existential) {
                    return Ty::error();
                }
            }
        }
        // A projection has one base. A loop over a union of collections runs
        // one member's `iter` and `next`, so it throws what any of them
        // throws: each member's own `Error`.
        let members = self.iterated_members(collection);
        if members.len() > 1 {
            for member in members {
                let error = Ty::intern(InferTy::AssociatedTypeProjection {
                    base: member,
                    interface: iterable.clone(),
                    member: baml_type::Name::new("Error"),
                });
                let error = self.structurally_resolve(&error);
                self.record_throw(at, &error);
            }
        } else {
            let error = self.structurally_resolve(&error);
            self.record_throw(at, &error);
        }
        reduced
    }

    /// The collections a loop over `collection` may iterate: the members of
    /// a union, an alias of one expanded, else `collection` itself.
    fn iterated_members(&mut self, collection: &Ty) -> Vec<Ty> {
        let resolved = self.table.resolve_completely(collection);
        let expanded = self.expand_alias_ty(&resolved);
        match expanded.kind() {
            InferTy::Union(members) => members
                .iter()
                .flat_map(|member| self.iterated_members(member))
                .collect(),
            _ => vec![resolved],
        }
    }

    /// Rebuilds `ty` with every union node in canonical form, bottom-up.
    /// Idempotent on already-canonical types; repairs the syntactic unions
    /// `union_of` built while a member still carried a variable.
    ///
    /// Presentation order: `null` moves LAST - the optional convention
    /// (`T?` reads `T | null`, the spec's own notation). The shared
    /// canonical sort is an internal detail load-bearing for the TIR-era
    /// tier snapshots, so the convention applies at this crate's result
    /// boundary; it folds into the shared algebra at cutover (S16).
    fn canonicalize_unions(&self, ty: &ClosedTy) -> ClosedTy {
        match ty.kind() {
            InferTy::Union(..) => {
                let mut members: Vec<ClosedTy> = Vec::new();
                ty.for_each_child(|member| members.push(self.canonicalize_unions(member)));
                // Error-carrying unions clean up STRUCTURALLY only:
                // the canonical algebra's equivalence treats the Error
                // sentinel as bidirectionally compatible (checking's
                // cascade suppression), so a container member like
                // `!error[]` would MERGE into `int[]` and vanish.
                // rustc's discipline is the opposite for identity -
                // `InferTy::Error` equals only itself in canonical
                // forms; compat lives in the relate layer alone.
                // Until the shared algebra splits those roles (S16,
                // when TIR stops consuming it), flatten/dedup/collapse
                // here and skip absorption.
                if members.iter().any(|member| member.has_error()) {
                    let raw: Vec<Ty> = members
                        .iter()
                        .map(|member| member.as_ty().clone())
                        .collect();
                    return ClosedTy::try_from(syntactic_union(&raw)).unwrap_or_else(|_| {
                        unreachable!("a syntactic union of closed members is closed")
                    });
                }
                let joined = canonical_union_interned(&members, &self.facts);
                match joined.kind() {
                    InferTy::Union(members) => {
                        let (mut ordered, nulls): (Vec<Ty>, Vec<Ty>) = members
                            .iter()
                            .cloned()
                            .partition(|member| !matches!(member.kind(), InferTy::Null));
                        ordered.extend(nulls);
                        ClosedTy::try_from(Ty::intern(InferTy::Union(ordered.into())))
                            .unwrap_or_else(|_| {
                                unreachable!(
                                    "reordering a closed union's members preserves closedness"
                                )
                            })
                    }
                    _ => joined,
                }
            }
            _ => ty.map_children(|child| self.canonicalize_unions(child)),
        }
    }

    /// Derives solutions from accumulated bounds, iterating because one
    /// resolution can make another class's bounds ground. Returns whether
    /// anything solved.
    fn resolve_bounded_vars(&mut self, tier: SolveTier) -> bool {
        let mut any = false;
        loop {
            let mut progressed = false;
            for (var, bounds) in self.table.unsolved_bounded_vars() {
                if self.try_solve_bounded_var_tiered(var, &bounds, tier) {
                    progressed = true;
                }
            }
            if !progressed {
                break;
            }
            any = true;
        }
        any
    }

    /// The tier gate in front of [`InferenceContext::try_solve_bounded_var`]:
    /// the eager tier solves only FULLY-ground classes; a class with
    /// var-carrying bounds waits, because a sibling those bounds mention
    /// may still be solvable and committing now would decide from partial
    /// information (rustc runs type-variable fallback only once
    /// fulfillment is quiescent; stalled obligations re-run instead of
    /// forcing). The ground-subset tier is that fallback: it runs only
    /// when a whole finish round made no other progress, where it remains
    /// the operator-deadlock breaker.
    fn try_solve_bounded_var_tiered(
        &mut self,
        var: baml_type::interned::InferVar,
        bounds: &unify::VarBounds,
        tier: SolveTier,
    ) -> bool {
        if tier == SolveTier::Ground {
            let fully_ground = bounds
                .lowers
                .iter()
                .chain(bounds.uppers.iter())
                .all(|bound| !self.table.resolve_completely(&bound.ty).has_infer());
            if !fully_ground {
                return false;
            }
        }
        self.try_solve_bounded_var(var, bounds)
    }

    /// One bounded class's resolution step - the shared core of the
    /// finish fixpoint and [`InferenceContext::structurally_resolve`].
    /// Bounds must be ground to decide; the GROUND SUBSET decides (the
    /// obligation-deadlock rule): bounds still carrying variables move
    /// to the deferred residue for post-hoc verification instead of
    /// blocking the class forever - an operator obligation's output may
    /// bound the very variable its operand waits on. Returns whether
    /// the class was solved (or aliased).
    fn try_solve_bounded_var(
        &mut self,
        var: baml_type::interned::InferVar,
        bounds: &unify::VarBounds,
    ) -> bool {
        // A sibling's generalization step may have ALIASED this var into
        // a solved class since the caller collected its list; acting on
        // it again would union a second solution onto a Known root.
        if self.table.is_solved(var) {
            return false;
        }
        let (lower_bounds, deferred_lowers): (Vec<unify::Bound>, Vec<unify::Bound>) = bounds
            .lowers
            .iter()
            .map(|bound| unify::Bound {
                ty: self.table.resolve_completely(&bound.ty),
                anchor: bound.anchor,
            })
            .partition(|bound| !bound.ty.has_infer());
        let (upper_bounds, deferred_uppers): (Vec<unify::Bound>, Vec<unify::Bound>) = bounds
            .uppers
            .iter()
            .map(|bound| unify::Bound {
                ty: self.table.resolve_completely(&bound.ty),
                anchor: bound.anchor,
            })
            // A TOP-TYPE upper is no constraint (everything satisfies
            // it) and therefore no EVIDENCE: the minimum-upper meet must
            // not commit a class to `unknown` from a vacuous bound while
            // real evidence is still en route (`reduce`'s ?E2 carries
            // only the declared `throws unknown` check when the lambda's
            // `never` has not landed yet). Informative uppers keep the
            // meet (B-898's `?D <= Generate<int>` solves the class).
            .filter(|bound| !matches!(bound.ty.kind(), InferTy::Unknown))
            .partition(|bound| !bound.ty.has_infer());
        let lowers: Vec<Ty> = lower_bounds.iter().map(|bound| bound.ty.clone()).collect();
        let uppers: Vec<Ty> = upper_bounds.iter().map(|bound| bound.ty.clone()).collect();
        if lowers.is_empty() && uppers.is_empty() {
            // GENERALIZATION (rustc's combine/generalize shape):
            // a var whose only information is one var-carrying
            // lower (or several identical ones) and no uppers is
            // an ALIAS of that lower - solving it is
            // occurs-guarded union-find aliasing, not a
            // premature meet, and it is what lets impl SELECTION
            // see the concrete head behind a call argument
            // (B-898: `?D` alias `Generate<?F>`). DISTINCT
            // var-carrying lowers stay deferred - that is the
            // operator-deadlock rule, untouched. Runs in the
            // finish fixpoint and at STRUCTURE points: rustc unifies
            // the pair the moment the argument checks, so a structure
            // demand commits the alias the same way - a later
            // conflicting bound is a mismatch, not a join.
            if deferred_uppers.is_empty()
                && let Some((first, rest)) = deferred_lowers.split_first()
                && rest.iter().all(|lower| lower.ty == first.ty)
            {
                // No widening here: this tier is occurs-guarded
                // ALIASING, not a meet, and a deferred (var-carrying)
                // lower can never be a top-level fresh literal anyway.
                let alias = first.ty.clone();
                if self.table.unify(&Ty::infer_var(var), &alias).is_ok() {
                    return true;
                }
            }
            return false;
        }
        let var_ty = Ty::infer_var(var);
        for deferred in deferred_lowers {
            self.journals
                .deferred_subs
                .push((deferred.ty, var_ty.clone(), deferred.anchor));
        }
        for deferred in deferred_uppers {
            self.journals
                .deferred_subs
                .push((var_ty.clone(), deferred.ty, deferred.anchor));
        }
        let solution = if lowers.is_empty() {
            // No values flowed in: the MINIMUM upper is the meet
            // when one exists (BAML has no intersections, so
            // incomparable uppers have no representable meet -
            // unresolved, erased at finalize).
            let minimum = uppers.iter().find(|candidate| {
                uppers
                    .iter()
                    .all(|upper| self.cached_subtype(candidate, upper))
            });
            match minimum {
                Some(minimum) => minimum.clone(),
                None => return false,
            }
        } else {
            match self.lowers_join(&lowers, &uppers) {
                Some(maximum)
                    if uppers
                        .iter()
                        .all(|upper| self.cached_subtype(&maximum, upper)) =>
                {
                    maximum
                }
                _ => {
                    // No join under the uppers: genuinely incompatible
                    // demands. A monomorphic source with no initial type
                    // follows first-demand order: the first ground demand
                    // wins so later incompatible demands report through the
                    // provisional re-check at finalize. Other vars, such as
                    // call instantiations, stay unsolved, and quiescence
                    // reports the contradiction
                    // ([`InferenceContext::report_contradictory_bounds`]).
                    if self
                        .table
                        .unsolved_policy(var)
                        .is_some_and(unify::VarPolicy::first_demand_commits)
                    {
                        lowers
                            .first()
                            .map(|lower| self.widen_fresh(lower))
                            .unwrap_or_else(Ty::error)
                    } else {
                        return false;
                    }
                }
            }
        };
        // Every deposit was universe-checked when it was made, and every
        // open variable a deposit carried was lowered to this class's
        // universe then, so a block-scoped parameter reaches the solution
        // only through a bound whose own variable was decided after the
        // deposit (at its block's closing brace). That bound is the
        // escape, reported where it was deposited; the class takes the
        // `Error` fill so the failure does not cascade.
        if let Some(param) = self.table.escaping_scoped_param(var, &solution) {
            let offending = lower_bounds
                .iter()
                .chain(upper_bounds.iter())
                .find(|bound| self.table.escaping_scoped_param(var, &bound.ty).is_some())
                .cloned();
            match offending {
                Some(unify::Bound {
                    ty,
                    anchor: Some(at),
                }) => {
                    self.report_scoped_type_escape(at, &param, &ty, ScopedTypeEscapeKind::Inferred);
                }
                Some(unify::Bound { ty, anchor: None }) => {
                    self.journals.anchorless_escapes.push((param, ty));
                }
                None => self.journals.anchorless_escapes.push((param, solution)),
            }
            self.refuse_with_error_fill(var);
            return true;
        }
        self.table.solve(var, solution);
        true
    }

    /// Reports each value variable (a call instantiation or a hole) still
    /// unsolved at quiescence whose ground bounds contradict each other: its
    /// lower bounds have a join, and the join violates an upper bound, so
    /// no type satisfies both. Solving can never repair that (another lower
    /// only raises the join, another upper only adds a demand), and the
    /// variable is otherwise filled with `Error` at finalize, which every
    /// later check accepts: the program would pass with no report.
    ///
    /// The mismatch is the violated upper against the join, at the
    /// expression the upper was recorded with: the demand itself, or the
    /// value it reached as the bounds propagated. A bound carrying `Error`
    /// is the cascade of a failure already reported, and lowers with no
    /// common candidate (`pair(1, "hello")`) are an undecided join, not a
    /// contradiction; both are left alone.
    fn report_contradictory_bounds(&mut self) {
        for (var, bounds) in self.table.unsolved_bounded_vars() {
            if self.table.unsolved_policy(var) != Some(unify::VarPolicy::Value) {
                continue;
            }
            let ground = |table: &mut unify::InferenceTable, bounds: &[unify::Bound]| {
                bounds
                    .iter()
                    .map(|bound| unify::Bound {
                        ty: table.resolve_completely(&bound.ty),
                        anchor: bound.anchor,
                    })
                    .filter(|bound| !bound.ty.has_infer())
                    .collect::<Vec<_>>()
            };
            let lower_bounds = ground(&mut self.table, &bounds.lowers);
            let upper_bounds: Vec<unify::Bound> = ground(&mut self.table, &bounds.uppers)
                .into_iter()
                .filter(|bound| !matches!(bound.ty.kind(), InferTy::Unknown))
                .collect();
            if lower_bounds.is_empty()
                || upper_bounds.is_empty()
                || lower_bounds
                    .iter()
                    .chain(&upper_bounds)
                    .any(|bound| bound.ty.has_error())
            {
                continue;
            }
            let lowers: Vec<Ty> = lower_bounds.iter().map(|bound| bound.ty.clone()).collect();
            let uppers: Vec<Ty> = upper_bounds.iter().map(|bound| bound.ty.clone()).collect();
            let Some(join) = self.lowers_join(&lowers, &uppers) else {
                continue;
            };
            let Some(violated) = upper_bounds
                .iter()
                .find(|upper| !self.cached_subtype(&join, &upper.ty))
            else {
                continue;
            };
            let Some(anchor) = violated
                .anchor
                .or_else(|| lower_bounds.iter().find_map(|bound| bound.anchor))
                .or(self.body_root)
            else {
                continue;
            };
            self.diagnosed_infer_vars.insert(var);
            self.result
                .type_mismatches
                .entry(anchor)
                .or_insert((violated.ty.clone(), join));
        }
    }

    /// The JOIN of a class's ground lower bounds under its ground `uppers`,
    /// or `None` when the lowers have no common candidate (BAML forms no
    /// union join here). `lowers` must not be empty.
    fn lowers_join(&mut self, lowers: &[Ty], uppers: &[Ty]) -> Option<Ty> {
        debug_assert!(!lowers.is_empty(), "a join needs a lower bound");
        // The MAXIMUM lower is the join when one exists - the
        // mirror of the uppers' minimum-meet rule, TS's
        // best-common-supertype. Raw candidates first, so an
        // exact literal demand keeps the literal (`pair(three(),
        // 3)` is `3`); ruling 1's fresh widening is the RETRY
        // when raw candidates have no maximum (`pair(1, 2)`
        // widens to `int`), never a way to lose one. Still no
        // maximum means the lowers have no common candidate. The
        // caller checks the choice against every upper.
        let widened: Vec<Ty> = lowers.iter().map(|ty| self.widen_fresh(ty)).collect();
        let widening: Vec<bool> = lowers
            .iter()
            .zip(&widened)
            .map(|(lower, wide)| lower != wide)
            .collect();
        let maximum_of = |candidates: &[Ty]| -> Option<Ty> {
            let subsumes_all = |candidate: &&Ty| {
                candidates
                    .iter()
                    .all(|lower| self.cached_subtype(lower, candidate))
            };
            // Prefer a non-widening witness: the solution's
            // freshness decides binding-site widening later, and a
            // rigid `3` holding a fresh `3` must keep the demand
            // rigid.
            candidates
                .iter()
                .enumerate()
                .filter(|(index, _)| !widening[*index])
                .map(|(_, candidate)| candidate)
                .find(subsumes_all)
                .or_else(|| candidates.iter().find(subsumes_all))
                .cloned()
        };
        // An ALL-widening candidate set widens by DEFAULT
        // (ruling 1's generation-site rule: `push(1)` infers
        // `int[]`, and a fresh `100 | 999` join widens the same
        // way); a non-widening candidate anchors the raw literals
        // instead (`pair(three(), 3)` keeps `3`) - TS's split
        // exactly. A default never overrides an actual
        // constraint: the call's expectation reaches the var as
        // an upper bound (r-a's check_call_arguments unifies
        // expected_output with formal_output BEFORE the args
        // commit, expr.rs:1987; rustc applies literal fallback
        // only to otherwise-unconstrained vars), so when the
        // widened join violates an upper, the raw literals get
        // their turn instead of manufacturing a conflict
        // (`-> 42 { id(42) }` is `42`, not Error).
        if widening.iter().all(|&flag| flag) {
            maximum_of(&widened)
                .filter(|max| uppers.iter().all(|upper| self.cached_subtype(max, upper)))
                .or_else(|| maximum_of(lowers))
        } else {
            maximum_of(lowers).or_else(|| maximum_of(&widened))
        }
    }

    /// rustc's `structurally_resolve_type`: where the walk needs a
    /// type's STRUCTURE now (method receivers, field bases, index
    /// subjects), a still-unsolved head var is forced from the bounds
    /// it has accumulated SO FAR - the same ground decision the finish
    /// fixpoint applies, mirroring rustc's resolve-vars-then-demand-
    /// structure order. Committing early is rustc's semantics: the
    /// structure point fixes the type, and a later conflicting bound
    /// becomes a mismatch rather than a wider join - the occurs-guarded
    /// ALIAS tier included (rustc unifies `?T := Vec<?w>` the moment the
    /// argument checks; the structure demand commits the same way). A
    /// class with no evidence yet stays a var; the caller's lookup then
    /// misses as before (the "type annotations needed" family, S17's
    /// diagnostic).
    fn structurally_resolve(&mut self, ty: &Ty) -> Ty {
        let mut resolved =
            self.resolve_structure_operand(ty, &mut rustc_hash::FxHashSet::default());
        // A projection blocked behind inference vars cannot PROBE (a
        // projection is no impl subject) - the base must resolve before
        // the oracle can reduce. Force the occurring vars from their
        // accumulated bounds: the same demand-point commitment head
        // vars get (rustc would have unified them already). Commits draw
        // on EVIDENCE - lowers, aliasing, informative uppers; top-type
        // uppers are filtered in the solve itself, so a vacuous
        // declared-throws check cannot decide an effect class here.
        if resolved.has_infer() && resolved.has_projection() {
            resolved = self.force_occurring_vars(&resolved);
        }
        // A member access on a union resolves through the ONE interface every
        // arm shares, so the arm count IS the structure here — and a demand
        // cannot wait for the finish fixpoint the way a relation can
        // (`eq_piece` defers instead). Commit the occurring variables from
        // their bounds, the same demand-point commitment a projection base
        // gets, and relate the canonical spelling. Left syntactic, the lookup
        // fails on arms that would have proven identical, stays silent
        // because the type still carries variables, and finalizes `Error`
        // into a well-typed program.
        if resolved.has_union() {
            resolved = self.deduped_unions(&resolved);
            if resolved.has_infer() {
                resolved = self.force_occurring_vars(&resolved);
                resolved = self.deduped_unions(&resolved);
            }
        }
        // rustc's `structurally_resolve_type` NORMALIZES as well as
        // resolving: a ground reducible projection is not structure -
        // `(T as Source).Item` coming back from a call IS `string`
        // wherever a consumer demands shape. Var-carrying projections
        // stay (the oracle's plain conversion erases inference vars);
        // they relate lazily through the deferred residue instead.
        if resolved.has_projection()
            && let Ok(closed) = ClosedTy::try_from(&resolved)
        {
            // One spelling, one verdict: reduce over the canonical form.
            // Forcing can ground a syntactic union `union_of` deferred
            // while a member carried a variable, and the oracle reads the
            // spelling it is given - a member-identical union like
            // `list<int> | list<int>` must collapse before a projection
            // over it can reduce (B-1576).
            let canonical = self.canonicalize_unions(&closed);
            resolved = self
                .reduce_projections(&canonical, PROJECTION_FINALIZE_FUEL)
                .into_ty();
        }
        // Normalize the whole union/alias, not just an alias head: a member
        // can itself name a nullable union. The shared algebra expands
        // non-recursive aliases and flattens/deduplicates their unions;
        // recursive aliases expose their root while keeping back-edges named.
        // Recorded types retain their written names; only structure demands
        // use this spelling. Open/error types stay on the structural path.
        if matches!(
            resolved.kind(),
            InferTy::TypeAlias(..) | InferTy::GenericTypeAlias(..) | InferTy::Union(..)
        ) {
            if !resolved.has_error()
                && let Ok(closed) = ClosedTy::try_from(&resolved)
            {
                let normalized = self
                    .canonical_cache
                    .normalize(&closed, &self.facts)
                    .into_ty();
                // Keep a surviving source arm's metadata, including literal
                // freshness and callable parameter names nested in containers.
                // Consumers normalize its children when they demand structure.
                let restore_arm = |ty: &Ty| {
                    self.unique_expected_arm(
                        &resolved,
                        |arm| self.cached_equivalent(arm, ty).then(|| arm.clone()),
                        |a, b| match (a.kind(), b.kind()) {
                            _ if a.literal_base().is_some() && b.literal_base().is_some() => a == b,
                            (
                                InferTy::Function { params: a, .. },
                                InferTy::Function { params: b, .. },
                            ) => a.iter().map(|p| &p.name).eq(b.iter().map(|p| &p.name)),
                            _ => true,
                        },
                    )
                    .unwrap_or_else(|| ty.clone())
                };
                let normalized = match normalized.kind() {
                    InferTy::Union(members) => {
                        syntactic_union(&members.iter().map(restore_arm).collect::<Vec<_>>())
                    }
                    _ => restore_arm(&normalized),
                };
                return normalized;
            }
            return self.expand_alias_ty(&resolved);
        }
        resolved
    }

    /// Forces every inference var OCCURRING in `ty` from its
    /// accumulated bounds, to fixpoint (one solution can ground
    /// another's bounds) - the demand-point commitment shared by
    /// projection bases and match scrutinees, where deferral is
    /// impossible (rustc orders around this by running projection
    /// selection and match usefulness after inference; a one-pass walk
    /// commits at the demand instead).
    fn force_occurring_vars(&mut self, ty: &Ty) -> Ty {
        let mut resolved = self.table.resolve_completely(ty);
        loop {
            let mut vars = Vec::new();
            collect_infer_vars(&resolved, &mut vars);
            vars.sort_by_key(|var| var.index());
            vars.dedup();
            let mut progressed = false;
            for var in vars {
                let bounds = self.table.var_bounds(var);
                if self.try_solve_bounded_var(var, &bounds) {
                    progressed = true;
                }
            }
            // A var pinned by an associated type of a not-yet-selected impl
            // (`Plan.with`'s `Output`/`Error`) has no bounds of its own:
            // only discharging the obligation that names it solves it, and
            // that may in turn expose vars bounds can force. rustc's
            // `structurally_resolve_type` selects pending obligations
            // where possible for the same reason. Selection is licensed by
            // a known head and stalls otherwise, so it is as sound here as
            // in the finish fixpoint.
            if !progressed && !self.discharge_obligations_once() {
                break;
            }
            resolved = self.table.resolve_completely(&resolved);
            if !resolved.has_infer() {
                break;
            }
        }
        resolved
    }

    /// The name of the parameter whose function type carries `effect` in
    /// throws position - the callback a synthetic effect param belongs to.
    fn callback_param_for_effect(
        &mut self,
        effect: &baml_type::ParamTy,
    ) -> Option<baml_type::Name> {
        let function = self.owner_function()?;
        let data = baml_compiler2_hir::item_data::function_data(self.db, function);
        let param_tys = self.param_tys.clone();
        for (index, param_ty) in param_tys.iter().enumerate() {
            let resolved = self.table.resolve_completely(param_ty);
            let Some(callback) = self.callback_root_fn(&resolved) else {
                continue;
            };
            let InferTy::Function { throws, .. } = callback.kind() else {
                unreachable!("callback_root_fn returns a function type")
            };
            if matches!(throws.kind(), InferTy::TypeVar(p) if p == effect) {
                return data.params.get(index).map(|param| param.name.clone());
            }
        }
        None
    }

    /// Every local value name in the expression's lexical scope and its
    /// ancestors - the near-match candidate pool for shorthand suggestions.
    fn local_binding_names_at(&self, expr: ExprId) -> Vec<baml_type::Name> {
        let mut names = Vec::new();
        let Some(scope) = self
            .metadata_key(expr)
            .and_then(|key| self.index.expression_scope(key))
        else {
            return names;
        };
        for ancestor in self.index.ancestor_scopes(scope) {
            let bindings = &self.index.scope_bindings[ancestor.index() as usize];
            names.extend(bindings.bindings.iter().map(|b| b.name.clone()));
            names.extend(
                bindings
                    .params
                    .iter()
                    .map(|(name, _)| baml_type::Name::new(name.as_str())),
            );
        }
        names
    }

    /// The pattern-reachability oracle over this scope (TIR's
    /// `pattern_overlap_verdict`, its inputs rebuilt from the hir world):
    /// can `pat` and `member` share a value under some realization of the
    /// in-scope rigid params? `Yes`/`Unknown` = possible, `No` = provably
    /// dead. Trust a `No` only when both inputs pass
    /// `baml_type::unify::all_typevars_within` for this scope's frame.
    /// The failing bound of an ALMOST-matching blanket impl for an
    /// interface expectation - `None` when no impl's implementor shape
    /// matches the value, or every matching impl's bounds hold (the
    /// mismatch then has some other cause). Diagnostic refinement only;
    /// never consulted on a passing check.
    fn first_failing_blanket_bound(&self, actual: &Ty, expected: &Ty) -> Option<baml_type::Ty> {
        if actual.has_infer() || expected.has_infer() {
            return None;
        }
        let info = baml_compiler2_hir::file_package::file_package(self.db, self.owner_file);
        let pkg = info.root;
        let aliases = self.overlap_alias_map();
        crate::interfaces::first_failing_impl_bound(
            self.db,
            pkg,
            &rendered_plain(actual),
            &rendered_plain(expected),
            aliases,
            |a, b| baml_type::normalize::is_subtype(a, b, &self.facts),
        )
        .map(|(_param, bound, _actual_arg)| bound)
    }

    fn pattern_overlap_verdict(
        &self,
        pat: &baml_type::Ty,
        member: &baml_type::Ty,
    ) -> baml_type::unify::Overlap {
        use baml_type::normalize::TypeContext as _;
        let info = baml_compiler2_hir::file_package::file_package(self.db, self.owner_file);
        let aliases = crate::interfaces::normalized_alias_map(self.db, info.root);
        let enum_variants = |qtn: &baml_type::DeclName| self.facts.enum_variants(qtn);
        let implements = |ty: &baml_type::Ty, iface: &baml_type::Interface| {
            self.facts.implements_interface(ty, iface)
        };
        baml_type::pattern_overlap::pattern_overlap(
            pat,
            member,
            &baml_type::pattern_overlap::PatternOverlapEnv {
                vars: self.lower.generic_params(),
                bounds: self.facts.bounds(),
                aliases,
                lang: self.lang(),
                enum_variants: &enum_variants,
                implements: &implements,
            },
        )
    }

    /// The oracle's alias input: every alias visible to the body's package
    /// (own plus dependency closure), bodies pre-folded to `nf`'s canonical
    /// union form - see `baml_type::unify` for why raw bodies mis-decide
    /// alias-obscured unions at invariant positions.
    fn overlap_alias_map(&self) -> &std::collections::HashMap<baml_type::DeclName, baml_type::Ty> {
        self.overlap_aliases.get_or_init(|| {
            use baml_compiler2_hir::contributions::Definition;
            use baml_type::normalize::TypeContext as _;
            let mut aliases = std::collections::HashMap::new();
            let info = baml_compiler2_hir::file_package::file_package(self.db, self.owner_file);
            let pkg = info.root;
            let mut packages = vec![pkg];
            packages.extend(baml_compiler2_hir::package::package_dependency_closure(
                self.db, pkg,
            ));
            for pkg_id in packages {
                let items = baml_compiler2_hir::package::package_items(self.db, pkg_id);
                for ns in items.namespaces.values() {
                    for (name, def) in &ns.types {
                        let Definition::TypeAlias(loc) = def else {
                            continue;
                        };
                        let def_info = baml_compiler2_hir::file_package::file_package(
                            self.db,
                            loc.file(self.db),
                        );
                        let qtn = baml_type::DeclName::in_root(
                            def_info.root,
                            def_info.namespace_path,
                            name.clone(),
                        );
                        aliases
                            .entry(qtn)
                            .or_insert_with(|| crate::lower::type_alias_value(self.db, *loc));
                    }
                }
            }
            let enum_variants = |qtn: &baml_type::DeclName| self.facts.enum_variants(qtn);
            for body in aliases.values_mut() {
                *body = baml_type::unify::nf(body, &enum_variants);
            }
            aliases
        })
    }

    /// Re-drives bounds accumulated on classes DIRECT unification has since
    /// solved (`?U := Future<?T, ?E>` while `Future<null, never>` still sat
    /// in `?U`'s lower bounds - the map-lambda/`future.all` shape): binding
    /// a variable discharges its pending evidence by replaying each bound
    /// against the solution - rustc's fulfillment re-drive on inference
    /// progress - never by dropping it. Replay failures follow the
    /// anchorless-drop rule (the depositing site already checked itself).
    fn replay_solved_class_bounds(&mut self) -> bool {
        let solved = self.table.take_solved_class_bounds();
        let mut progressed = false;
        for (solution, bounds) in solved {
            for lower in bounds.lowers {
                let saved_anchor = std::mem::replace(&mut self.obligation_anchor, lower.anchor);
                let _ = self.sub(&lower.ty, &solution);
                self.obligation_anchor = saved_anchor;
                progressed = true;
            }
            for upper in bounds.uppers {
                let saved_anchor = std::mem::replace(&mut self.obligation_anchor, upper.anchor);
                let _ = self.sub(&solution, &upper.ty);
                self.obligation_anchor = saved_anchor;
                progressed = true;
            }
        }
        progressed
    }

    /// Re-drives the deferred `Sub` residue inside the finish fixpoint:
    /// a pair whose counterpart has since RESOLVED decomposes through
    /// `sub` again, landing bounds on the still-open side (`?E[] <= ?T`
    /// re-drives as `?E[] <= int[]` once `?T` solves, so `?E` picks up
    /// its upper). Pairs open on both sides wait for a later round;
    /// ground pairs retire; a pair `sub` re-defers unchanged is not
    /// progress. Whatever remains at quiescence is conservatively
    /// dropped (S17 diagnostics and I4 obligations take over).
    fn drain_deferred_subs(&mut self) -> bool {
        let deferred = std::mem::take(&mut self.journals.deferred_subs);
        let mut progressed = false;
        for (actual, expected, anchor) in deferred {
            // A pair deferred over a not-yet-canonical union becomes
            // decidable the moment its members ground out, so re-relate the
            // canonical spelling (see `canonical_if_ground`).
            let actual = self.deduped_unions(&actual);
            let expected = self.deduped_unions(&expected);
            if actual.has_infer() && expected.has_infer() {
                self.journals.deferred_subs.push((actual, expected, anchor));
                continue;
            }
            if !actual.has_infer() && !expected.has_infer() {
                // A failed post-hoc bound reports at the expr that
                // deposited it (check_expr's anchor rides the pair, and
                // a bound flushed from a class's ledger carries the
                // anchor it was deposited with): `let m = []; m = {}`
                // retires `map <: list` here, the only place both sides
                // are ground. A pair a pattern walk deposited has no
                // anchor and still drops. The quiescence tiering makes
                // a failure here reachable only for genuinely ill-typed
                // programs.
                if !self.cached_subtype(&actual, &expected)
                    && let Some(anchor) = anchor
                {
                    self.result
                        .type_mismatches
                        .entry(anchor)
                        .or_insert((expected, actual));
                }
                continue;
            }
            let saved_anchor = std::mem::replace(&mut self.obligation_anchor, anchor);
            let before = self.journals.deferred_subs.len();
            let _ = self.sub(&actual, &expected);
            self.obligation_anchor = saved_anchor;
            let re_deferred = self.journals.deferred_subs[before..]
                .iter()
                .any(|(a, e, _)| *a == actual && *e == expected);
            if !re_deferred {
                progressed = true;
            }
        }
        progressed
    }
}

/// Replaces every unsolved inference var with a RIGID placeholder (a
/// `TypeVar` named after the var, same var -> same placeholder) for the
/// quiescence judgment: rigid vars are opaque to the subtype oracle, so
/// the substituted pair fails only when NO solution could satisfy it.
fn skolemize_infer(ty: &Ty) -> Ty {
    if !ty.has_infer() {
        return ty.clone();
    }
    if let InferTy::InferVar { var } = ty.kind() {
        return Ty::intern(InferTy::TypeVar(baml_type::ParamTy::new(
            // Counted DOWN from the top of the declared space, below
            // `SCOPED_PARAM_BIT`: a skolem is neither a declared frame
            // position nor a block-scoped binding, and letting it carry
            // the scoped bit would make `ParamTy::is_scoped` - and so the
            // escape checks and the relaxation - answer for a placeholder
            // no block ever bound.
            (SCOPED_PARAM_BIT - 1) - var.index(),
            baml_type::Name::new(format!("?{}", var.index())),
        )));
    }
    Ty::intern(ty.kind().map_children(skolemize_infer))
}

/// Every unsolved inference var occurring in `ty`, for structural
/// resolution's projection-base forcing.
fn collect_infer_vars(ty: &Ty, out: &mut Vec<baml_type::interned::InferVar>) {
    if !ty.has_infer() {
        return;
    }
    if let InferTy::InferVar { var, .. } = ty.kind() {
        out.push(*var);
    }
    baml_type::interned::for_each_child(ty.kind(), |child| collect_infer_vars(child, out));
}

/// Whether `source` and `target` share a head CONSTRUCTOR - the gate
/// for recursing into a union target's single structured constituent
/// (only pairs plain unification could relate member-wise).
fn same_head_constructor(source: &Ty, target: &Ty) -> bool {
    match (source.kind(), target.kind()) {
        (InferTy::List(..), InferTy::List(..))
        | (InferTy::Map { .. }, InferTy::Map { .. })
        | (InferTy::Future(..), InferTy::Future(..)) => true,
        (InferTy::Class(a, a_args), InferTy::Class(b, b_args)) => {
            a == b && a_args.len() == b_args.len()
        }
        (InferTy::Tuple(a), InferTy::Tuple(b)) => a.len() == b.len(),
        (InferTy::Interface(a, a_args, _), InferTy::Interface(b, b_args, _)) => {
            a == b && a_args.len() == b_args.len()
        }
        (
            InferTy::Function {
                params: a_params, ..
            },
            InferTy::Function {
                params: b_params, ..
            },
        ) => a_params.len() == b_params.len(),
        _ => false,
    }
}

/// The parameter pairs `(expected, actual)` a function subtyping judgement
/// relates contravariantly, when the two lists fit the spec's shape: the
/// same number of required parameters, paired positionally, and every
/// optional parameter of the expected type present by name in the actual,
/// which may carry further optionals of its own (a function with more
/// optionals is a subtype). `None` when the lists do not fit.
fn function_param_pairs(
    actual: &[baml_type::interned::InferFunctionParamTy],
    expected: &[baml_type::interned::InferFunctionParamTy],
) -> Option<Vec<(Ty, Ty)>> {
    use baml_type::FunctionParamMode;
    let required = |params: &[baml_type::interned::InferFunctionParamTy]| {
        params
            .iter()
            .filter(|param| param.mode == FunctionParamMode::Required)
            .map(|param| param.ty.clone())
            .collect::<Vec<Ty>>()
    };
    let (actual_required, expected_required) = (required(actual), required(expected));
    if actual_required.len() != expected_required.len() {
        return None;
    }
    let mut pairs: Vec<(Ty, Ty)> = expected_required.into_iter().zip(actual_required).collect();
    for expected_param in expected
        .iter()
        .filter(|param| param.mode == FunctionParamMode::Optional)
    {
        // An optional parameter is matched by its name, so an unnamed one
        // matches nothing (the canonical relation's rule, `normalize`).
        expected_param.name.as_ref()?;
        let actual_param = actual.iter().find(|param| {
            param.mode == FunctionParamMode::Optional && param.name == expected_param.name
        })?;
        pairs.push((expected_param.ty.clone(), actual_param.ty.clone()));
    }
    Some(pairs)
}

/// The callable's OWN generic parameters that are effects: unbounded, and
/// occurring only as a member of a `throws` type, the signature's own or a
/// function-typed parameter's (`guard<E>(cb: ((Event) -> void throws E)?)`,
/// `raise<E>() -> int throws E`). Every elaborated callback effect is one by
/// construction; a written parameter in the same positions is the same
/// parameter spelled out. A body checked against `throws E` for every `E`
/// can construct no value of `E`, so unconstrained such a slot is `never` -
/// sound, and what the elided spelling already gives. A BOUNDED parameter is
/// not one: its body may dispatch on the type (`E.make()`), which `never`
/// cannot answer, so with no evidence it is reported as uninferable.
fn effect_only_params(
    db: &dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'_>,
) -> Vec<baml_type::ParamTy> {
    let frame = callable_generic_frame(db, callable);
    let signature = callable_signature(db, callable);
    let throws = crate::impls::interned_ty(callable_throws_of(db, callable));
    let params: Vec<Ty> = signature
        .params
        .iter()
        .map(|param| crate::impls::interned_ty(&param.ty))
        .collect();
    let ret = crate::impls::interned_ty(&signature.return_type);
    frame
        .params
        .iter()
        .zip(frame.bounds.iter())
        .skip(frame.own_start)
        .filter(|(param, bounds)| {
            if !bounds.is_empty() {
                return false;
            }
            let as_value = params
                .iter()
                .chain(std::iter::once(&ret))
                .any(|ty| mentions_param_as_value(ty, param))
                || throws_mentions_param_as_value(&throws, param);
            let mentioned = params
                .iter()
                .chain([&ret, &throws])
                .any(|ty| ty_mentions_param(ty, param));
            mentioned && !as_value
        })
        .map(|(param, _)| param.clone())
        .collect()
}

/// Whether `param` occurs in `ty` other than as a member of a function
/// type's `throws` - a VALUE occurrence.
fn mentions_param_as_value(ty: &Ty, param: &baml_type::ParamTy) -> bool {
    match ty.kind() {
        InferTy::TypeVar(p) => p == param,
        InferTy::Function {
            params,
            ret,
            throws,
            ..
        } => {
            params
                .iter()
                .any(|function_param| mentions_param_as_value(&function_param.ty, param))
                || mentions_param_as_value(ret, param)
                || throws_mentions_param_as_value(throws, param)
        }
        _ => {
            let mut found = false;
            baml_type::interned::for_each_child(ty.kind(), |child| {
                found = found || mentions_param_as_value(child, param);
            });
            found
        }
    }
}

/// [`mentions_param_as_value`] for a `throws` type: the parameter as a
/// whole member (`throws E`, `throws E | Boom`) is an effect occurrence;
/// anywhere deeper (`throws Box<E>`) it is a value.
fn throws_mentions_param_as_value(throws: &Ty, param: &baml_type::ParamTy) -> bool {
    match throws.kind() {
        InferTy::TypeVar(p) if p == param => false,
        InferTy::Union(members) => members
            .iter()
            .any(|member| throws_mentions_param_as_value(member, param)),
        _ => mentions_param_as_value(throws, param),
    }
}

/// Whether `param` occurs anywhere inside `ty` (the phantom-param test
/// for constructor inference slots, and for `impl_facts`' poisoned-header
/// gate).
pub(crate) fn ty_mentions_param(ty: &Ty, param: &baml_type::ParamTy) -> bool {
    fn walk(ty: &Ty, param: &baml_type::ParamTy, found: &mut bool) {
        if *found {
            return;
        }
        if matches!(ty.kind(), InferTy::TypeVar(p) if p == param) {
            *found = true;
            return;
        }
        baml_type::interned::for_each_child(ty.kind(), |child| {
            walk(child, param, found);
        });
    }
    let mut found = false;
    walk(ty, param, &mut found);
    found
}

/// The user-written portion of a function's flattened generic frame. Owner
/// parameters precede it and compiler-created callback-effect parameters
/// follow it, so neither group should make a function value require explicit
/// specialization.
fn function_user_generic_params<'a, 'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: baml_compiler2_hir::loc::FunctionLoc<'db>,
    signature: &'a crate::lower::FunctionSignature,
) -> &'a [baml_type::ParamTy] {
    let data = baml_compiler2_hir::item_data::elaborated_function_data(db, function);
    let end = signature
        .generic_params
        .len()
        .checked_sub(data.synthetic_effect_params.len())
        .expect("synthetic effect parameters are a suffix of the generic frame");
    let start = end
        .checked_sub(data.user_generic_params.len())
        .expect("user parameters precede synthetic effects in the generic frame");
    &signature.generic_params[start..end]
}

fn signature_mentions_param(
    signature: &crate::callable::FunctionSignatureTy,
    throws: &baml_type::Ty,
    param: &baml_type::ParamTy,
) -> bool {
    signature.params.iter().any(|function_param| {
        ty_mentions_param(&crate::impls::interned_ty(&function_param.ty), param)
    }) || ty_mentions_param(&crate::impls::interned_ty(&signature.return_type), param)
        || ty_mentions_param(&crate::impls::interned_ty(throws), param)
}

fn external_target_path(
    vp: &crate::render::Viewpoint<'_>,
    target: &crate::callable::ExternalCallTarget,
) -> baml_type::Name {
    let path = match target {
        crate::callable::ExternalCallTarget::Free { function } => function.spell(vp),
        crate::callable::ExternalCallTarget::Method { class, name } => {
            format!("{}.{}", class.spell(vp), name)
        }
        crate::callable::ExternalCallTarget::Interface { interface, method } => {
            format!("{}.{}", interface.spell(vp), method)
        }
    };
    baml_type::Name::new(path)
}

/// The one type a `throws` clause must name to cover `facts`, in the order
/// given, or `None` when nothing is thrown.
///
/// A message quotes this SINGLE type rather than joining the members'
/// renderings, because a joined union does not read back as the type it was
/// built from: a bare function type in a non-first member has its arrow
/// swallowed by the member before it, so `string | () -> unknown throws never`
/// parses as `string | unknown`. Rendering one union lets the renderer
/// parenthesize what needs it - which matters most where the message asks the
/// author to WRITE what it prints.
fn throws_clause_union(facts: impl IntoIterator<Item = baml_type::Ty>) -> Option<baml_type::Ty> {
    let mut members: Vec<baml_type::Ty> = Vec::new();
    for fact in facts {
        if !members.contains(&fact) {
            members.push(fact);
        }
    }
    match members.len() {
        0 => None,
        1 => members.pop(),
        _ => Some(baml_type::Ty::Union(members.into())),
    }
}

/// Whether a finalized (plain) type names a block-scoped parameter.
fn mentions_scoped_param(ty: &baml_type::Ty) -> bool {
    baml_type::contains_ty_where(
        ty,
        &|candidate| matches!(candidate, baml_type::Ty::TypeVar(param) if param.index() & SCOPED_PARAM_BIT != 0),
    )
}

/// The direction a position relates to the value it describes, for
/// [`nearest_scoped_relaxation`]: a `throws` clause (like a return) is a
/// supertype of what is thrown; a function type's parameters flip it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RelaxationVariance {
    Covariant,
    Contravariant,
}

impl RelaxationVariance {
    fn flip(self) -> RelaxationVariance {
        match self {
            RelaxationVariance::Covariant => RelaxationVariance::Contravariant,
            RelaxationVariance::Contravariant => RelaxationVariance::Covariant,
        }
    }

    /// The type a bare block-scoped parameter relaxes to in this direction.
    fn bound(self) -> baml_type::Ty {
        match self {
            RelaxationVariance::Covariant => baml_type::Ty::unknown(),
            RelaxationVariance::Contravariant => baml_type::Ty::never(),
        }
    }
}

/// The nearest type free of block-scoped parameters that still relates to
/// `ty` in `variance`'s direction - a supertype when covariant, a subtype
/// when contravariant - following the subtyping rules: a bare parameter
/// becomes the direction's bound (`unknown`, or `never` under a function
/// parameter); a union relaxes its members and simplifies (`T | int` →
/// `unknown`; under a parameter, `(T | int) -> void` → `(int) -> void`); a
/// function flips the direction for its parameters and keeps it for the
/// return and throws (`() -> T throws T` → `() -> unknown throws unknown`);
/// mention inside collapses it whole (`T[]` → `unknown`).
///
/// This is what a clause outside the block may say about a value typed by
/// the binding; it is never applied for the author - they write it.
fn nearest_scoped_relaxation(ty: &baml_type::Ty, variance: RelaxationVariance) -> baml_type::Ty {
    use baml_type::Ty as Plain;
    if !mentions_scoped_param(ty) {
        return ty.clone();
    }
    match ty {
        Plain::TypeVar(..) => variance.bound(),
        Plain::Union(members) => {
            let mut flat: Vec<Plain> = Vec::with_capacity(members.len());
            let mut push = |member: Plain| {
                if !flat.contains(&member) {
                    flat.push(member);
                }
            };
            for member in members {
                let relaxed = nearest_scoped_relaxation(member, variance);
                match relaxed {
                    // The top type absorbs the union; the bottom type
                    // vanishes from it.
                    Plain::Unknown => return relaxed,
                    Plain::Never => {}
                    Plain::Union(inner) => inner.iter().cloned().for_each(&mut push),
                    _ => push(relaxed),
                }
            }
            match flat.len() {
                0 => Plain::never(),
                1 => flat.pop().unwrap_or_else(|| unreachable!("length checked")),
                _ => Plain::Union(flat.into()),
            }
        }
        Plain::Function {
            params,
            ret,
            throws,
        } => Plain::Function {
            params: params
                .iter()
                .map(|param| baml_type::FunctionParamTy {
                    name: param.name.clone(),
                    ty: nearest_scoped_relaxation(&param.ty, variance.flip()),
                    mode: param.mode,
                })
                .collect(),
            ret: Box::new(nearest_scoped_relaxation(ret, variance)),
            throws: Box::new(nearest_scoped_relaxation(throws, variance)),
        },
        Plain::Tuple(..)
        | Plain::Class(..)
        | Plain::GenericTypeAlias(..)
        | Plain::Interface(..)
        | Plain::List(..)
        | Plain::Map { .. }
        | Plain::Future(..)
        | Plain::AssociatedTypeProjection { .. } => variance.bound(),
        // Leaves cannot mention a parameter; the guard above returns them.
        Plain::Int
        | Plain::Bigint
        | Plain::Float
        | Plain::String
        | Plain::Bool
        | Plain::Null
        | Plain::Uint8Array
        | Plain::Literal(..)
        | Plain::Enum(..)
        | Plain::EnumVariant(..)
        | Plain::Type
        | Plain::Resource
        | Plain::PromptAst
        | Plain::TypeAlias(..)
        | Plain::Unknown
        | Plain::Never
        | Plain::Error => ty.clone(),
    }
}

/// Every block-scoped parameter (`let type T = …`, marked by
/// [`SCOPED_PARAM_BIT`]) that `ty` mentions, in walk order.
fn scoped_params_in(ty: &Ty, visit: &mut impl FnMut(&baml_type::ParamTy)) {
    if !ty.has_typevar() {
        return;
    }
    if let InferTy::TypeVar(param) = ty.kind()
        && param.is_scoped()
    {
        visit(param);
    }
    baml_type::interned::for_each_child(ty.kind(), |child| scoped_params_in(child, visit));
}

/// [`substitute_params`] over every type an interface constraint carries.
fn substitute_interface_params(interface: &InferInterface, args: &[Ty]) -> InferInterface {
    InferInterface::new(
        interface.name.clone(),
        interface
            .generics
            .iter()
            .map(|ty| substitute_params(ty, args))
            .collect(),
        interface
            .associated_types
            .iter()
            .map(|(name, ty)| (name.clone(), substitute_params(ty, args)))
            .collect(),
    )
}

/// An instance-accessed METHOD as a value is receiver-BOUND: the access
/// consumes the `self` slot (`greeter.handle` is `(req) -> Response` -
/// the runtime hands out a bound closure). Static/UFCS spellings
/// (`Type.method`) keep the full signature; there the receiver arrives
/// as the written first argument. Non-methods pass through untouched.
fn bind_receiver(fn_ty: Ty) -> Ty {
    let InferTy::Function {
        params,
        ret,
        throws,
    } = fn_ty.kind()
    else {
        return fn_ty;
    };
    let binds = params.first().is_some_and(|param| {
        param
            .name
            .as_ref()
            .is_some_and(|name| name.as_str() == "self")
    });
    if !binds {
        return fn_ty;
    }
    Ty::intern(InferTy::Function {
        params: params[1..].to_vec().into_boxed_slice(),
        ret: ret.clone(),
        throws: throws.clone(),
    })
}

impl<'db> InferenceContext<'db> {
    /// Inference finalize's exit through the
    /// [`baml_type::interned::ClosedTy`] boundary, TOTAL: a finalized
    /// (closed) value materializes directly; a value that arrives still
    /// open is finalized on the spot, so the conversion IS the finalize
    /// boundary and no field enumeration elsewhere has to be exhaustive
    /// for soundness. `finish`'s writeback pass remains the semantic
    /// enumeration - a value it missed arriving open here is drift,
    /// asserted in debug. Boundaries that can legitimately meet an OPEN
    /// type mid-inference must not use this (finalizing there would erase
    /// a variable that could still solve): they construct `ClosedTy`
    /// themselves and pick a disposition on `Err` (defer, suppress, or
    /// rename-for-rendering).
    fn materialize_ty(&mut self, ty: &Ty) -> baml_type::Ty {
        match ClosedTy::try_from(ty) {
            Ok(closed) => closed.to_plain(),
            Err(_) => {
                debug_assert!(
                    false,
                    "a type reached the plain boundary without passing finalize"
                );
                self.plain_finalized(ty)
            }
        }
    }

    /// [`materialize_ty`](Self::materialize_ty)'s satellite twin, for
    /// interface constraints - total field-by-field through the same edge.
    fn materialize_interface(&mut self, iface: &InferInterface) -> baml_type::Interface {
        baml_type::Interface::new(
            iface.name.clone(),
            iface
                .generics
                .iter()
                .map(|ty| self.materialize_ty(ty))
                .collect(),
            iface
                .associated_types
                .iter()
                .map(|(name, ty)| (name.clone(), self.materialize_ty(ty)))
                .collect(),
        )
    }

    /// Materialize the finalized working result into the public plain
    /// artifact - the LAST step of `finish`. Every type converts through the
    /// total boundary edge ([`materialize_ty`](Self::materialize_ty)), so no
    /// interned handle escapes inference.
    fn materialize_result(&mut self, working: WorkingResult<'db>) -> InferenceResult<'db> {
        match working
            .try_map_types(|ty| Ok::<_, std::convert::Infallible>(self.materialize_ty(&ty)))
        {
            Ok(plain) => plain,
            Err(never) => match never {},
        }
    }
}

/// The callable's value type at its own symbolic frame (each slot its
/// rigid parameter), optionally with the user-facing params set to `int` as
/// a concrete example — the shape the "not specialized" diagnostic shows.
fn generic_function_value_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'db>,
    user_params: &[baml_type::ParamTy],
    receiver_is_bound: bool,
    concrete_example: bool,
) -> Ty {
    let mut instantiation: Vec<Ty> = callable_generic_frame(db, callable)
        .params
        .iter()
        .map(|param| Ty::intern(InferTy::TypeVar(param.clone())))
        .collect();
    if concrete_example {
        for param in user_params {
            if let Some(slot) = instantiation.get_mut(param.index() as usize) {
                *slot = Ty::int();
            }
        }
    }
    let ty = instantiate_callable_signature(db, callable, &instantiation);
    if receiver_is_bound {
        bind_receiver(ty)
    } else {
        ty
    }
}

fn generic_function_value_shape<'db>(
    vp: &crate::render::Viewpoint<'_>,
    db: &'db dyn baml_compiler2_hir::Db,
    callable: FunctionRef<'db>,
    user_params: &[baml_type::ParamTy],
    receiver_is_bound: bool,
    concrete_example: bool,
) -> Option<String> {
    let ty = generic_function_value_ty(
        db,
        callable,
        user_params,
        receiver_is_bound,
        concrete_example,
    );
    vp.source_text(&rendered_plain(&ty)).ok()
}

/// Whether an implicit unit's expected type may still solve to the unit
/// type. Only a variable or what can reduce through one can: any other
/// constructor has already ruled it out, whatever variables it holds.
fn may_become_unit(ty: &Ty) -> bool {
    if !ty.has_infer() {
        return false;
    }
    match ty.kind() {
        InferTy::InferVar { .. }
        | InferTy::Union(..)
        | InferTy::AssociatedTypeProjection { .. } => true,
        InferTy::Int
        | InferTy::Bigint
        | InferTy::Float
        | InferTy::String
        | InferTy::Bool
        | InferTy::Null
        | InferTy::Uint8Array
        | InferTy::Literal(..)
        | InferTy::Class(..)
        | InferTy::Interface(..)
        | InferTy::Enum(..)
        | InferTy::EnumVariant(..)
        | InferTy::FreshEnumVariant(..)
        | InferTy::List(..)
        | InferTy::Tuple(..)
        | InferTy::Map { .. }
        | InferTy::Function { .. }
        | InferTy::Future(..)
        | InferTy::Type
        | InferTy::Resource
        | InferTy::PromptAst
        | InferTy::TypeAlias(..)
        | InferTy::GenericTypeAlias(..)
        | InferTy::TypeVar(..)
        | InferTy::Unknown
        | InferTy::Never
        | InferTy::Error => false,
    }
}

/// The expression that produces `expr`'s value: a block's final expression,
/// through nested blocks. A diagnostic about that value points here rather
/// than at the whole block.
fn value_tail(body: &ExprBody, mut expr: ExprId) -> ExprId {
    while let Expr::Block {
        tail_expr: Some(tail),
        ..
    } = &body.exprs[expr]
    {
        expr = *tail;
    }
    expr
}

fn initializer_binding_name(body: &ExprBody, initializer: ExprId) -> Option<baml_type::Name> {
    body.stmts.iter().find_map(|(_, stmt)| {
        let Stmt::Let {
            pattern,
            initializer: Some(candidate),
            ..
        } = stmt
        else {
            return None;
        };
        if *candidate != initializer {
            return None;
        }
        match &body.patterns[*pattern] {
            Pattern::Bind { name, .. } => Some(name.clone()),
            _ => None,
        }
    })
}

/// Turn a finalized, partially inferred type into a concrete diagnostic
/// example without discarding the slots inference did solve. `int` is only a
/// placeholder for still-unknown, unbounded slots; bounded generics never use
/// this example path.
fn diagnostic_example_ty(ty: &Ty) -> Ty {
    match ty.kind() {
        InferTy::Error | InferTy::InferVar { .. } => Ty::int(),
        kind => Ty::intern(kind.map_children(diagnostic_example_ty)),
    }
}

/// Whether `resolution` targets `baml.Cleanup.cleanup` (either virtually
/// through `baml.Cleanup` or concretely through an `implements baml.Cleanup`
/// block, in-package or imported via `.bmeta`). Inherent `cleanup` methods and
/// unrelated interfaces named `cleanup` return `false`.
fn is_cleanup_method_resolution<'db, T>(
    db: &'db dyn baml_compiler2_hir::Db,
    resolution: &MemberResolution<'db, T>,
) -> bool {
    match resolution {
        MemberResolution::Method {
            callee: MethodCallee::Virtual {
                interface, method, ..
            },
            ..
        } => {
            method.as_str() == baml_base::CLEANUP_METHOD
                && crate::layout::interface_is_cleanup(db, *interface)
        }
        MemberResolution::Method {
            callee: MethodCallee::Concrete {
                impl_block, func, ..
            },
            ..
        } => {
            crate::callable::callable_display_name(db, *func).as_str() == baml_base::CLEANUP_METHOD
                && crate::layout::impl_is_cleanup(db, *impl_block)
        }
        _ => false,
    }
}

/// Finalize every type a recorded member resolution carries. Both writeback
/// sites (the expression table and each path-ladder segment) go through this,
/// so a resolution variant that gains a type-carrying field is finalized in
/// one place rather than two that can drift.
fn finalize_member_resolution(
    ctx: &mut InferenceContext<'_>,
    resolution: &mut MemberResolution<'_, Ty>,
) {
    match resolution {
        MemberResolution::InterfaceVirtualField { view, .. }
        | MemberResolution::Method {
            callee: MethodCallee::Virtual { view, .. },
            ..
        } => {
            *view = ctx.finalize_ty(view).into_ty();
        }
        MemberResolution::Method {
            callee: MethodCallee::Concrete {
                frame_type_args, ..
            },
            ..
        } => {
            for ty in frame_type_args.iter_mut() {
                *ty = ctx.finalize_ty(ty).into_ty();
            }
        }
        MemberResolution::Method {
            callee: MethodCallee::Inherent(_),
            ..
        }
        | MemberResolution::Field { .. }
        | MemberResolution::Variant { .. }
        | MemberResolution::Free { .. } => {}
    }
}

/// Replaces every `Infer` node (unsolved variable or hole) with the Error
/// sentinel, in place - the finalize half of rulings 2/3.
///
/// Precondition: every class this replaces has been reported. `finish`
/// judges the registered origins (a written `_`, a container slot, a lambda
/// parameter, a type parameter's instantiation slot) and then the writeback
/// backstop over every recorded type, so a class still open here is either
/// diagnosed or tainted by an error that was. The `Error` written here
/// therefore keeps its meaning - "a hard error was reported, do not
/// cascade" - and a diagnostics-free program never carries one past this
/// point (the runtime lowering boundary refuses it loudly).
fn erase_infer(ty: &Ty) -> ClosedTy {
    fn erase(ty: &Ty) -> Ty {
        if !ty.has_infer() {
            return ty.clone();
        }
        if matches!(ty.kind(), InferTy::InferVar { .. }) {
            return Ty::error();
        }
        Ty::intern(ty.kind().map_children(erase))
    }
    // The function's own postcondition, checked in O(1): every variable
    // was just replaced.
    ClosedTy::try_from(erase(ty))
        .unwrap_or_else(|_| unreachable!("erase_infer replaced every inference node"))
}

/// The rename edge for `&self` helpers, which cannot reach the table to
/// finalize: a closed value materializes, and a live variable falls back to
/// [`infer_to_diagnostic_unknown`].
///
/// NOT the way to put an undetermined type in a MESSAGE - use
/// [`InferenceContext::plain_finalized`], whose erasure spells one. `unknown`
/// is a real BAML type (the top type, which a user can write and which every
/// value inhabits), so a message naming it claims inference SUCCEEDED and
/// landed there. The remaining callers are either provably closed at the call
/// (the caller tests `has_infer` first, or substitutes concrete types before
/// rendering, as the specialization examples do) or need the written surface
/// preserved rather than finalized (the open-throws coverage input).
fn rendered_plain(ty: &Ty) -> baml_type::Ty {
    ClosedTy::try_from(ty)
        .unwrap_or_else(|_| {
            ClosedTy::try_from(infer_to_diagnostic_unknown(ty)).unwrap_or_else(|_| {
                unreachable!("infer_to_diagnostic_unknown closes every variable")
            })
        })
        .to_plain()
}

/// Replaces every unresolved inference node with the user-denotable top type
/// while preserving the surrounding shape. For the paths in
/// [`rendered_plain`]'s doc that need a SPELLABLE type out of an open one -
/// not for reporting that inference failed, which this would state as the
/// successful answer `unknown`.
fn infer_to_diagnostic_unknown(ty: &Ty) -> Ty {
    if !ty.has_infer() {
        return ty.clone();
    }
    if matches!(ty.kind(), InferTy::InferVar { .. }) {
        return Ty::intern(InferTy::Unknown);
    }
    Ty::intern(ty.kind().map_children(infer_to_diagnostic_unknown))
}

/// A fresh literal widens to its base at binding sites (the spec's
/// TypeScript-style widening); everything else passes through. Top-level
/// only - container-element widening arrives with the join machinery.
fn widen_fresh_literal(ty: &Ty) -> Ty {
    if ty.is_fresh_literal() {
        ty.widen_literal()
    } else {
        ty.clone()
    }
}

/// The purpose of a call-site bound on frame param `param`, whose own
/// params start at `own_start`. The callee's OWN params are the user's type
/// arguments and must be concrete. The frame PREFIX is the receiver's:
/// `Self` binds whatever the call dispatches on (an existential or a union
/// dispatches by its run-time member), and class/interface args were judged
/// at the receiver's own annotation, so it is a coercion of the receiver.
fn call_bound_purpose(param: &baml_type::ParamTy, own_start: usize) -> obligations::GoalPurpose {
    if (param.index() as usize) >= own_start {
        obligations::GoalPurpose::Bound
    } else {
        obligations::GoalPurpose::Coercion
    }
}

/// A path as it is written.
fn dotted(segments: &[Name]) -> Name {
    let segments: Vec<&str> = segments.iter().map(Name::as_str).collect();
    Name::new(segments.join("."))
}

/// An operand's union alternatives for operator dispatch, literals widened
/// to their bases regardless of freshness (dispatch is by base type; every
/// alternative must support the operator).
pub fn operand_members(lang: baml_base::LangRoots, ty: &Ty) -> Vec<Ty> {
    fn widen(lang: baml_base::LangRoots, ty: &Ty) -> Ty {
        match ty.kind() {
            InferTy::Literal(..) => ty.widen_literal(),
            // A builtin primitive-companion class receiver (`self` inside
            // `class Float`) IS its primitive for dispatch - the single
            // collapse rule (`baml_type::DeclName::builtin_primitive`).
            InferTy::Class(qtn, args) if args.is_empty() => {
                use baml_type::PrimitiveType;
                match qtn.builtin_primitive(lang) {
                    Some(PrimitiveType::Int) => Ty::intern(InferTy::Int),
                    Some(PrimitiveType::Bigint) => Ty::intern(InferTy::Bigint),
                    Some(PrimitiveType::Float) => Ty::intern(InferTy::Float),
                    Some(PrimitiveType::String) => Ty::intern(InferTy::String),
                    Some(PrimitiveType::Bool) => Ty::intern(InferTy::Bool),
                    _ => ty.clone(),
                }
            }
            _ => ty.clone(),
        }
    }
    match ty.kind() {
        InferTy::Union(members) => members.iter().map(|member| widen(lang, member)).collect(),
        _ => vec![widen(lang, ty)],
    }
}

/// Converts a (possibly still open) interned type back into a `LoweringTy`
/// for deferred annotation well-formedness checks: closed subtrees take the
/// total `ClosedTy` path, and any still-unsolved `InferVar` becomes
/// `LoweringTy::Infer` so bound checking skips unsolved holes without
/// cascading.
fn ty_to_lowering_ty(ty: &Ty) -> baml_type::LoweringTy {
    if let Ok(closed) = ClosedTy::try_from(ty) {
        return closed.to_plain().as_lowering_ty().clone();
    }
    let convert_all = |tys: &[Ty]| -> Box<[baml_type::LoweringTy]> {
        tys.iter().map(ty_to_lowering_ty).collect()
    };
    let convert_pins = |pins: &[(Name, Ty)]| -> Box<[(Name, baml_type::LoweringTy)]> {
        pins.iter()
            .map(|(n, ty)| (n.clone(), ty_to_lowering_ty(ty)))
            .collect()
    };
    match ty.kind() {
        InferTy::InferVar { .. } => baml_type::LoweringTy::Infer,
        InferTy::List(inner) => baml_type::LoweringTy::List(Box::new(ty_to_lowering_ty(inner))),
        InferTy::Map { key, value } => baml_type::LoweringTy::Map {
            key: Box::new(ty_to_lowering_ty(key)),
            value: Box::new(ty_to_lowering_ty(value)),
        },
        InferTy::Union(members) => baml_type::LoweringTy::Union(convert_all(members)),
        InferTy::Tuple(elements) => baml_type::LoweringTy::Tuple(convert_all(elements)),
        InferTy::Class(name, args) => baml_type::LoweringTy::Class(name.clone(), convert_all(args)),
        InferTy::GenericTypeAlias(name, args) => {
            baml_type::LoweringTy::GenericTypeAlias(name.clone(), convert_all(args))
        }
        InferTy::Interface(name, args, pins) => {
            baml_type::LoweringTy::Interface(name.clone(), convert_all(args), convert_pins(pins))
        }
        InferTy::Function {
            params,
            ret,
            throws,
        } => baml_type::LoweringTy::Function {
            params: params
                .iter()
                .map(|param| baml_type::LoweringFunctionParamTy {
                    name: param.name.clone(),
                    ty: ty_to_lowering_ty(&param.ty),
                    mode: param.mode,
                })
                .collect(),
            ret: Box::new(ty_to_lowering_ty(ret)),
            throws: Box::new(ty_to_lowering_ty(throws)),
        },
        InferTy::Future(value, error) => baml_type::LoweringTy::Future(
            Box::new(ty_to_lowering_ty(value)),
            Box::new(ty_to_lowering_ty(error)),
        ),
        InferTy::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => baml_type::LoweringTy::AssociatedTypeProjection {
            base: Box::new(ty_to_lowering_ty(base)),
            interface: Box::new(baml_type::LoweringInterface::new(
                interface.name.clone(),
                convert_all(&interface.generics),
                convert_pins(&interface.associated_types),
            )),
            member: member.clone(),
        },
        _ => unreachable!("closed leaves take the ClosedTy fast path"),
    }
}

#[cfg(test)]
mod syntactic_union_tests {
    use super::*;

    fn union(members: &[Ty]) -> Ty {
        Ty::union(members.iter().cloned())
    }

    #[test]
    fn singleton_collapses_to_member() {
        assert_eq!(syntactic_union(&[Ty::int()]), Ty::int());
    }

    #[test]
    fn empty_collapses_to_never() {
        assert_eq!(syntactic_union(&[]), Ty::never());
    }

    #[test]
    fn never_members_drop() {
        assert_eq!(syntactic_union(&[Ty::never(), Ty::int()]), Ty::int());
    }

    #[test]
    fn nested_unions_flatten_and_dedup() {
        let nested = union(&[Ty::int(), Ty::string()]);
        let flat = syntactic_union(&[nested, Ty::int()]);
        assert_eq!(flat, union(&[Ty::int(), Ty::string()]));
    }
}

#[cfg(test)]
mod generic_alias_regression_tests {
    use super::*;

    fn infer_function_errors(source: &str, fn_name: &str) -> Vec<crate::diagnostics::TirTypeError> {
        let (db, root) = crate::test_heads::make_test_db(source);
        let func = crate::lower::test_find_function(&db, root, fn_name);
        infer_body(&db, BodyOwnerId::Function(func))
            .diagnostics
            .iter()
            .map(|d| d.error.clone())
            .collect()
    }

    #[test]
    fn nested_same_generic_alias_in_contextual_typing_does_not_hide_arm() {
        let source = "\
type Opt<T> = T | null
function f<U>(xs: Opt<Opt<string[]>> | U[], x: U) -> U { x }
function caller() -> int { f([\"x\"], 1) }
";
        let errors = infer_function_errors(source, "caller");
        assert!(errors.is_empty(), "expected no errors, got {errors:?}");
    }

    #[test]
    fn pinned_hole_generic_alias_retains_alias_bounds() {
        let preamble = "\
interface Marker {}
interface I<T> { type Item }
type A<T extends Marker> = I<T>
";
        let has_marker_mismatch = |errors: &[crate::diagnostics::TirTypeError]| {
            errors.iter().any(|e| {
                matches!(
                    e,
                    crate::diagnostics::TirTypeError::TypeMismatch {
                        expected: baml_type::Ty::Interface(iface, ..),
                        got: baml_type::Ty::Int,
                    } if iface.name().as_str() == "Marker"
                )
            })
        };

        let top_bad = format!(
            "{preamble}function check_fn(v: I<int, Item = string>) -> int {{ let x: A<_, Item = string> = v\n 1 }}"
        );
        let errors = infer_function_errors(&top_bad, "check_fn");
        assert!(has_marker_mismatch(&errors), "top-level: got {errors:?}");

        let nested_bad = format!(
            "{preamble}class Box<T> {{ value T }}\nfunction check_fn(v: Box<I<int, Item = string>>) -> int {{ let x: Box<A<_, Item = string>> = v\n 1 }}"
        );
        let nested_errors = infer_function_errors(&nested_bad, "check_fn");
        assert!(
            has_marker_mismatch(&nested_errors),
            "nested: got {nested_errors:?}"
        );

        let ok = format!(
            "{preamble}class Good {{}}\nimplement Marker for Good {{}}\nfunction check_fn(v: I<Good, Item = string>) -> int {{ let x: A<_, Item = string> = v\n 1 }}"
        );
        let ok_errors = infer_function_errors(&ok, "check_fn");
        assert!(ok_errors.is_empty(), "valid case: got {ok_errors:?}");
    }

    #[test]
    fn catch_arm_hole_alias_keeps_missing_associated_type_binding_diagnostic() {
        let source = "\
interface Marker {}
interface I<T> { type Item }
type A<T extends Marker> = I<T>
function fail() -> int throws string { throw \"boom\" }
function check_fn() -> int {
    fail() catch (e) {
        _: A<_> => 1
        _ => 2
    }
}
";
        let errors = infer_function_errors(source, "check_fn");
        assert!(
            errors.iter().any(|e| matches!(
                e,
                crate::diagnostics::TirTypeError::MissingAssociatedTypeBindings { .. }
            )),
            "expected `MissingAssociatedTypeBindings` on catch arm `_: A<_>`, got {errors:?}"
        );
    }

    #[test]
    fn nested_identity_generic_alias_admits_implicit_unit_hole() {
        let source = "\
type Id<T> = T
function check_fn() -> int {
    let x: Id<Id<_>> = { let y = 1; };
    1
}
";
        let (db, root) = crate::test_heads::make_test_db(source);
        let func = crate::lower::test_find_function(&db, root, "check_fn");
        let inferred = infer_body(&db, BodyOwnerId::Function(func));
        let errors: Vec<_> = inferred
            .diagnostics
            .iter()
            .map(|d| d.error.clone())
            .collect();
        assert!(errors.is_empty(), "expected no errors, got {errors:?}");
        for ty in inferred.type_of_pat.values() {
            assert!(
                !baml_type::contains_error(ty),
                "expected no error in pat type, got {ty:?}"
            );
        }
    }

    #[test]
    fn generic_alias_to_primitive_resolves_companion_static_method() {
        use salsa::Setter as _;

        #[salsa::db]
        #[derive(Clone)]
        struct MultiRootDb {
            storage: salsa::Storage<Self>,
            roots: Option<baml_base::SourceRootTable>,
            lang: Option<baml_compiler2_hir::inputs::LangRootsInput>,
        }
        #[salsa::db]
        impl salsa::Database for MultiRootDb {}
        #[salsa::db]
        impl baml_compiler2_hir::Db for MultiRootDb {
            fn source_roots(&self) -> baml_base::SourceRootTable {
                self.roots.expect("roots set")
            }
            fn lang_roots_input(&self) -> Option<baml_compiler2_hir::inputs::LangRootsInput> {
                self.lang
            }
        }

        let mut db = MultiRootDb {
            storage: salsa::Storage::default(),
            roots: None,
            lang: None,
        };
        let baml_root = baml_base::SourceRoot::new(
            &db,
            baml_base::SourceRootKind::Stdlib,
            Some(Name::new("baml")),
            Vec::new(),
            None,
            Vec::new(),
        );
        let baml_file = baml_base::SourceFile::new(
            &db,
            "class Float { function nan() -> float { 0.0 } }\n".to_string(),
            baml_base::SourcePath::new("float.baml").unwrap(),
            baml_base::FileId::new(0),
            baml_root,
        );
        baml_root.set_files(&mut db).to(vec![baml_file]);

        let user_root = baml_base::SourceRoot::new(
            &db,
            baml_base::SourceRootKind::Workspace,
            None,
            Vec::new(),
            None,
            vec![baml_base::Dependency {
                name: Name::new("baml"),
                root: baml_root,
            }],
        );
        let user_file = baml_base::SourceFile::new(
            &db,
            "\
type Id<T> = T
function direct_fn() -> float { float.nan() }
function check_fn() -> float { Id<float>.nan() }
"
            .to_string(),
            baml_base::SourcePath::new("main.baml").unwrap(),
            baml_base::FileId::new(1),
            user_root,
        );
        user_root.set_files(&mut db).to(vec![user_file]);
        db.roots = Some(baml_base::SourceRootTable::new(
            &db,
            vec![baml_root, user_root],
        ));
        let lang_roots =
            baml_base::LangRoots::default().with(baml_base::LangPackage::Baml, baml_root);
        db.lang = Some(baml_compiler2_hir::inputs::LangRootsInput::new(
            &db, lang_roots,
        ));

        let direct = crate::lower::test_find_function(&db, user_root, "direct_fn");
        let direct_errors: Vec<_> = infer_body(&db, BodyOwnerId::Function(direct))
            .diagnostics
            .iter()
            .map(|d| d.error.clone())
            .collect();
        assert!(
            direct_errors.is_empty(),
            "direct `float.nan()` failed: {direct_errors:?}"
        );

        let func = crate::lower::test_find_function(&db, user_root, "check_fn");
        let errors: Vec<_> = infer_body(&db, BodyOwnerId::Function(func))
            .diagnostics
            .iter()
            .map(|d| d.error.clone())
            .collect();
        assert!(errors.is_empty(), "expected no errors, got {errors:?}");
    }

    #[test]
    fn explicit_call_type_args_check_generic_alias_bounds() {
        let source = "\
interface Comparable {}
class NotComparable {}
class Good {}
implement Comparable for Good {}
type ComparableList<T extends Comparable> = T[]
class TypeHolder {
    function of<T>() -> int { 1 }
}
function take_type<T>() -> int { 1 }
function bad_free() -> int { take_type<ComparableList<NotComparable>>() }
function bad_static() -> int { TypeHolder.of<ComparableList<NotComparable>>() }
function ok_free() -> int { take_type<ComparableList<Good>>() }
";
        let has_comparable_mismatch = |errors: &[crate::diagnostics::TirTypeError]| {
            errors.iter().any(|e| {
                matches!(
                    e,
                    crate::diagnostics::TirTypeError::TypeMismatch {
                        expected: baml_type::Ty::Interface(iface, ..),
                        got: baml_type::Ty::Class(cls, ..),
                    } if iface.name().as_str() == "Comparable"
                        && cls.name().as_str() == "NotComparable"
                )
            })
        };

        let free_errors = infer_function_errors(source, "bad_free");
        assert!(
            has_comparable_mismatch(&free_errors),
            "bad_free: expected Comparable bound violation, got {free_errors:?}"
        );
        let static_errors = infer_function_errors(source, "bad_static");
        assert!(
            has_comparable_mismatch(&static_errors),
            "bad_static: expected Comparable bound violation, got {static_errors:?}"
        );
        let ok_errors = infer_function_errors(source, "ok_free");
        assert!(
            ok_errors.is_empty(),
            "ok_free: expected no errors, got {ok_errors:?}"
        );
    }

    #[test]
    fn hole_carrying_interface_and_alias_preserve_default_associated_type_holes() {
        let preamble = "\
interface I<T> { type Item = T }
type A<T> = I<T>
";
        let ok_src = format!(
            "{preamble}\
function ok_fn(v: I<int, Item = int>) -> int {{
    let x: A<_> = v
    let y: I<_> = v
    1
}}
"
        );
        let (db, root) = crate::test_heads::make_test_db(&ok_src);
        let func = crate::lower::test_find_function(&db, root, "ok_fn");
        let inferred = infer_body(&db, BodyOwnerId::Function(func));
        assert!(
            inferred.diagnostics.is_empty(),
            "ok_fn: expected no errors, got {:?}",
            inferred.diagnostics
        );
        for ty in inferred.type_of_pat.values() {
            assert!(
                !baml_type::contains_error(ty),
                "ok_fn: binding type should not contain Error: {ty:?}"
            );
        }

        let bad_alias = format!(
            "{preamble}\
function check_fn(v: I<int, Item = string>) -> int {{
    let x: A<_> = v
    1
}}
"
        );
        let alias_errors = infer_function_errors(&bad_alias, "check_fn");
        assert!(
            alias_errors
                .iter()
                .any(|e| matches!(e, crate::diagnostics::TirTypeError::TypeMismatch { .. })),
            "bad_alias: expected TypeMismatch when Item disagrees with T, got {alias_errors:?}"
        );

        let bad_direct = format!(
            "{preamble}\
function check_fn(v: I<int, Item = string>) -> int {{
    let y: I<_> = v
    1
}}
"
        );
        let direct_errors = infer_function_errors(&bad_direct, "check_fn");
        assert!(
            direct_errors
                .iter()
                .any(|e| matches!(e, crate::diagnostics::TirTypeError::TypeMismatch { .. })),
            "bad_direct: expected TypeMismatch when Item disagrees with T, got {direct_errors:?}"
        );
    }
}
