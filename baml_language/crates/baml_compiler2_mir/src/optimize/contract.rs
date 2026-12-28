//! The MIR contract: what a consumer may rely on beyond the structural
//! invariants `verify_mir` asserts, checked rule by rule.
//!
//! Each rule reports the sites that break it ([`count_violations`]) instead
//! of panicking, so the rules can be added before MIR obeys them and their
//! counts read as the work left. A rule becomes an assertion by answering
//! `true` from [`Rule::is_asserted`]: [`super::verify`] then panics on its
//! first site, wherever the verifier runs. One rule is an exception that the
//! optimizer's verifier runs never reach; [`Rule::is_asserted`] names it.
//!
//! Counting mode runs only when asked for; while no rule is asserted the
//! verifier never looks at these rules.

use baml_compiler2_hir::loc::{DeclRef, LetLoc};
use baml_compiler2_hir_ty::render::Viewpoint;
use baml_type::{DeclName, Literal, Ty, normalize::TypeContext};

use crate::{
    BcuLookup, BlockId, Constant, DeclRuntimeTy, InlineCallee, Local, MirFunction, MirFunctionBody,
    MirFunctionKind, Operand, OperandKind, Place, ResolvedFunc, RuntimeTy, Rvalue, StatementKind,
    Terminator, TyTemplate, TyTemplateInterface,
};

/// One rule of the contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Rule {
    /// A dispatched call or method value names its implementation by a
    /// dispatch operand of an open type.
    DispatchOperand,
    /// `<omitted>` is only ever a call argument, in a slot its layout names.
    OmittedOutsideCallArgument,
    /// Nothing compares against `<omitted>`.
    OmittedCompare,
    /// A function written in Rust has no defaulted parameter.
    RustFunctionDefault,
    /// Only a defaulted parameter may hold "omitted", and only `is_omitted`
    /// and `take` read it.
    MaybeOmitted,
    /// A call passes one value per slot of its layout: a direct call its
    /// callee's, a call through a value or an interface the site's, and an
    /// interface call's is the interface method's.
    CallLayout,
    /// A call that cannot return writes a `never` local and continues
    /// nowhere.
    NeverCall,
    /// Nothing reads a local declared `never`.
    NeverRead,
    /// A copy, move or constant has its destination's type; a value that
    /// changes type moves through `narrow` (to a narrower type) or `widen`
    /// (to a wider one), and `narrow_bind` binds a narrower type. A cell a
    /// closure captures holds the type the lambda declares for it.
    RetypingCopy,
    /// On every path to a `narrow`, the tests the value it reads has passed
    /// show that it is of the type narrowed to, and a `narrow_bind` tests for
    /// the type it binds (`super::narrowing`).
    UntestedNarrow,
    /// A compiler temporary is declared `unknown` only when the program
    /// gives its value that type, or when it is a `defer` pad's error
    /// local, which only `rethrow` reads.
    UnknownTemporary,
    /// A typed operator is an instruction of the table
    /// ([`crate::BinOp::typed_name`]), its operands are of its kind, and its
    /// destination is declared its result type; likewise for `bool_not`,
    /// the negations, `truthy`'s `bool` result and the two conversions.
    OperandKind,
    /// Nothing compares against `null` with `==` or `!=`.
    NullCompare,
    /// No intrinsic statement has an `<omitted>` operand.
    IntrinsicOmitted,
    /// No inlined block holds what acts on the running frame.
    InlinedIntrinsic,
    /// An intrinsic statement's operands are its op's signature.
    IntrinsicSignature,
    /// The result of `Iterator.next` is declared `unknown` only when the
    /// program gives the element that type.
    NextUnknown,
    /// A global's initializer returns the global's value type.
    InitializerType,
    /// Only a package's `$init` stores a global.
    StoreGlobal,
    /// A package's `$init` reads no global.
    InitReadsGlobal,
    /// A direct call passes its callee's whole frame as leading type
    /// arguments.
    TypeArguments,
    /// No local's declared type holds a projection whose base has no type
    /// variable: such a projection names one type, which is declared
    /// instead.
    GroundProjection,
    /// No local's declared type is a union with an `unknown` member: such a
    /// union is `unknown`.
    UnknownMember,
    /// Every `IntrinsicOp::KeepAlive` operand reads a definitely-initialized
    /// local on every path from entry.
    CleanupKeepAlive,
}

impl Rule {
    /// Every rule, in the order a report lists them.
    pub const ALL: [Rule; 24] = [
        Rule::DispatchOperand,
        Rule::OmittedOutsideCallArgument,
        Rule::OmittedCompare,
        Rule::RustFunctionDefault,
        Rule::MaybeOmitted,
        Rule::CallLayout,
        Rule::NeverCall,
        Rule::NeverRead,
        Rule::RetypingCopy,
        Rule::UntestedNarrow,
        Rule::UnknownTemporary,
        Rule::OperandKind,
        Rule::NullCompare,
        Rule::IntrinsicOmitted,
        Rule::InlinedIntrinsic,
        Rule::IntrinsicSignature,
        Rule::NextUnknown,
        Rule::InitializerType,
        Rule::StoreGlobal,
        Rule::InitReadsGlobal,
        Rule::TypeArguments,
        Rule::GroundProjection,
        Rule::UnknownMember,
        Rule::CleanupKeepAlive,
    ];

    /// Whether the verifier asserts this rule. A rule is asserted once MIR
    /// obeys it everywhere: move it to the `true` arm.
    ///
    /// `rust-function-default` looks only at builtin function declarations,
    /// which the optimizer never sees: lowering verifies each one where it
    /// makes it, and the checker rejects such a
    /// default before that.
    ///
    /// `retyping-copy` and `ground-projection` are counted, not asserted:
    /// the test corpus still has sites of both (`baml-cli mir --verify`
    /// lists them). They are a `narrow` between a class in source and the
    /// class made from it at run time, a `narrow` in a `match` arm over a
    /// type parameter, a `narrow` of a class to the type of its bound
    /// method, a copy between a literal type and its base, a `null` written
    /// to a place the arm's type does not admit, and a projection on a
    /// concrete base that a field type keeps.
    pub const fn is_asserted(self) -> bool {
        match self {
            Rule::RetypingCopy | Rule::GroundProjection => false,
            Rule::InitializerType | Rule::StoreGlobal | Rule::InitReadsGlobal => true,
            Rule::DispatchOperand
            | Rule::TypeArguments
            | Rule::NextUnknown
            | Rule::NeverCall
            | Rule::NeverRead
            | Rule::IntrinsicOmitted
            | Rule::InlinedIntrinsic
            | Rule::IntrinsicSignature
            | Rule::OmittedOutsideCallArgument
            | Rule::OmittedCompare
            | Rule::RustFunctionDefault
            | Rule::MaybeOmitted
            | Rule::CallLayout
            | Rule::UnknownTemporary
            | Rule::UnknownMember
            | Rule::OperandKind
            | Rule::NullCompare
            | Rule::UntestedNarrow
            | Rule::CleanupKeepAlive => true,
        }
    }

    /// The short name a report lists the rule by.
    pub const fn name(self) -> &'static str {
        match self {
            Rule::DispatchOperand => "dispatch-operand",
            Rule::OmittedOutsideCallArgument => "omitted-outside-call",
            Rule::OmittedCompare => "omitted-compare",
            Rule::RustFunctionDefault => "rust-function-default",
            Rule::MaybeOmitted => "maybe-omitted",
            Rule::CallLayout => "call-layout",
            Rule::NeverCall => "never-call",
            Rule::NeverRead => "never-read",
            Rule::RetypingCopy => "retyping-copy",
            Rule::UntestedNarrow => "untested-narrow",
            Rule::UnknownTemporary => "unknown-temporary",
            Rule::OperandKind => "operand-kind",
            Rule::NullCompare => "null-compare",
            Rule::IntrinsicOmitted => "intrinsic-omitted",
            Rule::InlinedIntrinsic => "inlined-intrinsic",
            Rule::IntrinsicSignature => "intrinsic-signature",
            Rule::NextUnknown => "next-unknown",
            Rule::InitializerType => "initializer-type",
            Rule::StoreGlobal => "store-global",
            Rule::InitReadsGlobal => "init-reads-global",
            Rule::TypeArguments => "type-arguments",
            Rule::GroundProjection => "ground-projection",
            Rule::UnknownMember => "unknown-member",
            Rule::CleanupKeepAlive => "cleanup-keep-alive",
        }
    }

    /// What a site of this rule is, in one line.
    pub const fn statement(self) -> &'static str {
        match self {
            Rule::DispatchOperand => {
                "a dispatched call, method value or type-keyed reference that the dispatch \
                 decision names a function for or splits over a union"
            }
            Rule::OmittedOutsideCallArgument => {
                "an `<omitted>` operand that is not a call argument in a slot its layout names"
            }
            Rule::OmittedCompare => "a `==` or `!=` against `<omitted>`",
            Rule::RustFunctionDefault => "a function written in Rust with a defaulted parameter",
            Rule::MaybeOmitted => {
                "a `maybe omitted` local that is not a defaulted parameter, is captured, or is \
                 used other than by `is_omitted` or `take`, or a defaulted parameter without it"
            }
            Rule::CallLayout => {
                "a call whose value arguments are not one per slot of its layout, a direct call \
                 to something that is not a plain function constant (or, in a package's `$init`, \
                 a global's initializer with no arguments, type arguments or trace), or an \
                 interface call whose layout is not its interface method's"
            }
            Rule::NeverCall => {
                "a call to a function returning `never` that writes a local of another type or \
                 continues to a block that is not `unreachable`"
            }
            Rule::NeverRead => "a read of a local declared `never`",
            Rule::RetypingCopy => {
                "a copy, move or constant whose type is not its destination's, or a `narrow`, \
                 `widen` or `narrow_bind` that does not narrow or widen"
            }
            Rule::UntestedNarrow => {
                "a `narrow` of a value that the tests before it do not show to be of that type"
            }
            Rule::UnknownTemporary => {
                "a compiler temporary declared `unknown` that the program does not give that type"
            }
            Rule::OperandKind => {
                "a typed operator, conversion or `concat` that is no instruction, has an operand \
                 not of its kind, or writes a place not declared its result type"
            }
            Rule::NullCompare => "a `==` or `!=` against `null`",
            Rule::IntrinsicOmitted => "an intrinsic statement with an `<omitted>` operand",
            Rule::InlinedIntrinsic => {
                "an inlined block holding an intrinsic statement, `TraceHookSettings` or \
                 `CurrentPackage`"
            }
            Rule::IntrinsicSignature => {
                "an intrinsic statement whose operand count or operand types are not its op's \
                 signature"
            }
            Rule::NextUnknown => {
                "an `Iterator.next` result declared `unknown` that the program does not give that \
                 type"
            }
            Rule::InitializerType => {
                "a global initializer whose return place is not the global's value type"
            }
            Rule::StoreGlobal => "a `store_global` outside a package's `$init`",
            Rule::InitReadsGlobal => "a read of a global in a package's `$init`",
            Rule::TypeArguments => {
                "a direct call (not to an I/O function) whose leading type arguments are not its \
                 callee's frame"
            }
            Rule::GroundProjection => {
                "a local declared with a projection whose base has no type variable"
            }
            Rule::UnknownMember => "a local declared with a union that has an `unknown` member",
            Rule::CleanupKeepAlive => {
                "a `keep_alive` intrinsic reading a local not definitely assigned on every path"
            }
        }
    }
}

/// Where in a function a rule is broken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Site {
    /// The function as a whole.
    Function,
    /// A local's declaration.
    Local(Local),
    /// The `index`-th statement of `block`.
    Statement { block: BlockId, index: usize },
    /// The terminator of a block.
    Terminator(BlockId),
}

impl std::fmt::Display for Site {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Site::Function => f.write_str("function"),
            Site::Local(local) => write!(f, "{local}"),
            Site::Statement { block, index } => write!(f, "{block}[{index}]"),
            Site::Terminator(block) => write!(f, "{block} terminator"),
        }
    }
}

/// One site that breaks a rule, or that a rule cannot judge.
#[derive(Debug, Clone)]
pub struct Violation {
    pub rule: Rule,
    pub site: Site,
    /// What is at the site, for a reader.
    pub detail: String,
}

/// What counting the rules over one function found.
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// The function's display name.
    pub function: String,
    /// Every site that breaks a rule.
    pub violations: Vec<Violation>,
    /// Sites a rule applies to but cannot judge from MIR alone (an operand
    /// whose type no declaration states), so the rule's count is a floor.
    pub unjudged: Vec<Violation>,
}

/// What the verifier checks: a function paired with its [`InlineCallee`]
/// identity (a global's initializer and a package's `$init` are functions too).
#[derive(Debug, Clone, Copy)]
pub enum Subject<'a> {
    Function {
        callee: &'a InlineCallee,
        function: &'a MirFunction,
    },
}

impl<'a> Subject<'a> {
    /// The body, with its parameter count, when there is one.
    pub(super) fn body(self) -> Option<(&'a MirFunctionBody, usize)> {
        let Subject::Function { function, .. } = self;
        match &function.kind {
            MirFunctionKind::Bytecode(body) => Some((body, function.arity)),
            MirFunctionKind::Builtin { .. } => None,
        }
    }

    pub(super) fn display_name<'db>(self, lookup: &(impl BcuLookup<'db> + ?Sized)) -> String {
        let Subject::Function { callee, .. } = self;
        lookup.inline_callee_display_name(callee)
    }
}

/// Run every rule over `subject` and report the sites that break each, and
/// those a rule cannot judge. Never panics on a broken rule. Lambdas are
/// separate functions: count each.
pub fn count_violations<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    subject: Subject<'_>,
) -> Report {
    let mut checker = Checker::new(lookup, &|_| true);
    checker.subject(subject);
    Report {
        function: subject.display_name(lookup),
        violations: checker.violations,
        unjudged: checker.unjudged,
    }
}

/// Panic on the first site of an [asserted](Rule::is_asserted) rule.
pub(super) fn assert_rules<'db>(lookup: &(impl BcuLookup<'db> + ?Sized), subject: Subject<'_>) {
    if !Rule::ALL.iter().any(|rule| rule.is_asserted()) {
        return;
    }
    let mut checker = Checker::new(lookup, &|rule| rule.is_asserted());
    checker.subject(subject);
    if let Some(violation) = checker.violations.first() {
        // Without the panic hook: [`super::verify_compiled`] reports it.
        std::panic::resume_unwind(Box::new(format!(
            "{} at {} of MIR function {}: {}",
            violation.rule.statement(),
            violation.site,
            subject.display_name(lookup),
            violation.detail,
        )));
    }
}

/// Whether `local` is declared `unknown` and the program does not give its
/// value that type. A named local, which includes a parameter and a return
/// place, is declared the type the program gives it; a temporary is only
/// when it records so ([`LocalDecl::checked_unknown`]).
fn is_made_up_unknown(local: &crate::LocalDecl) -> bool {
    local.name.is_none() && matches!(local.ty, RuntimeTy::Unknown) && !local.checked_unknown
}

/// The error locals of `body`'s landing pads that nothing reads but
/// `rethrow`. A `defer` pad's error local is one: it receives whatever
/// reaches the pad, and the checker records no throws type for the region
/// a `defer` protects, so it is declared `unknown`.
fn rethrown_only_landing_errors(body: &MirFunctionBody) -> Vec<Local> {
    let uses = super::count_local_uses(body);
    // `count_local_uses` also counts each landing that writes an error
    // local as a use of it.
    let mut rethrows = vec![0usize; body.locals.len()];
    for (_, local) in body.unwind_error_locals() {
        rethrows[local.0] += 1;
    }
    for block in &body.blocks {
        if let Some(Terminator::Rethrow {
            value: Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local)),
            ..
        }) = &block.terminator
        {
            rethrows[local.0] += 1;
        }
    }
    body.handlers()
        .map(|(_, landing)| landing.error_local)
        .filter(|local| uses[local.0] == rethrows[local.0])
        .collect()
}

/// Whether `ty` holds a projection whose base has no type variable.
fn has_ground_projection(ty: &RuntimeTy) -> bool {
    baml_type::contains_ty_where(&Ty::from(ty), &|node| match node {
        Ty::AssociatedTypeProjection { base, .. } => {
            !baml_type::contains_ty_where(base, &|node| matches!(node, Ty::TypeVar(_)))
        }
        _ => false,
    })
}

/// Whether `ty` holds a union one of whose members is `unknown`.
fn has_unknown_member(ty: &RuntimeTy) -> bool {
    baml_type::contains_ty_where(
        &Ty::from(ty),
        &|node| matches!(node, Ty::Union(members) if members.iter().any(|member| matches!(member, Ty::Unknown))),
    )
}

/// The [`OperandKind`] of `ty`, if it has one.
pub fn operand_kind<H: baml_type::Head>(ty: &baml_type::RuntimeTy<H>) -> Option<OperandKind> {
    use baml_type::RuntimeTy as RT;
    match ty {
        RT::Int => Some(OperandKind::Int),
        RT::Bigint => Some(OperandKind::Bigint),
        RT::Float => Some(OperandKind::Float),
        RT::String => Some(OperandKind::String),
        RT::Bool => Some(OperandKind::Bool),
        RT::Literal(literal, _) => Some(match literal {
            Literal::Int(_) => OperandKind::Int,
            Literal::Bigint(_) => OperandKind::Bigint,
            Literal::Float(_) => OperandKind::Float,
            Literal::String(_) => OperandKind::String,
            Literal::Bool(_) => OperandKind::Bool,
        }),
        RT::Union(members) => {
            let mut kinds = members.iter().map(operand_kind);
            let first = kinds.next()??;
            kinds.all(|kind| kind == Some(first)).then_some(first)
        }
        _ => None,
    }
}

/// Whether the constant `constant` has the type `ty` as it is, with no
/// `widen`: a primitive constant in a destination of its own operand kind,
/// `null` in one declared `null`, an enum variant in one declared its enum,
/// and a global's value in one of its type. A destination declared one
/// value (a literal type, a variant of an enum) takes that value only.
/// `None` for a constant whose type MIR does not state.
pub(crate) fn constant_fits<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    facts: &baml_compiler2_hir_ty::facts::Facts<'_>,
    constant: &Constant,
    ty: &DeclRuntimeTy,
) -> Option<bool> {
    match ty {
        DeclRuntimeTy::Literal(value, _) => return Some(constant_is(constant, value)),
        DeclRuntimeTy::EnumVariant(..) => {
            return Some(constant_ty(lookup, constant).as_ref() == Some(ty));
        }
        _ => {}
    }
    let kind = match constant {
        Constant::Int(_) => OperandKind::Int,
        Constant::Bigint(_) => OperandKind::Bigint,
        Constant::Float(_) => OperandKind::Float,
        Constant::String(_) => OperandKind::String,
        Constant::Bool(_) => OperandKind::Bool,
        Constant::Null => return Some(matches!(ty, DeclRuntimeTy::Null)),
        Constant::EnumVariant { enum_ref, .. } => {
            let head = lookup.resolve_type_def(*enum_ref)?;
            return Some(enum_of(ty) == Some(&head));
        }
        _ => {
            let own = crate::dispatch::operand_ty(
                lookup,
                crate::Declared::NONE,
                &Operand::Constant(constant.clone()),
            )?;
            return Some(facts.equivalent(own.as_ty(), ty.as_ty()));
        }
    };
    Some(operand_kind(ty) == Some(kind))
}

/// Whether `constant` is the one value of the literal type `literal`. A
/// float literal type is spelled as written, so it is read the way lowering
/// reads a float literal.
fn constant_is(constant: &Constant, literal: &Literal) -> bool {
    match (literal, constant) {
        (Literal::Int(value), Constant::Int(own)) => value == own,
        (Literal::Int(_), _) => false,
        (Literal::Bigint(value), Constant::Bigint(own)) => value == own,
        (Literal::Bigint(_), _) => false,
        (Literal::Float(value), Constant::Float(own)) => value
            .parse::<f64>()
            .is_ok_and(|value| value.to_bits() == own.to_bits()),
        (Literal::Float(_), _) => false,
        (Literal::String(value), Constant::String(own)) => value == own,
        (Literal::String(_), _) => false,
        (Literal::Bool(value), Constant::Bool(own)) => value == own,
        (Literal::Bool(_), _) => false,
    }
}

/// The type of the value a constant is: the literal type of an int,
/// bigint, string or bool, the variant's type of an enum variant, else the
/// constant's own type (`float`, `null`, a global's declared type).
pub(super) fn constant_ty<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    constant: &Constant,
) -> Option<DeclRuntimeTy> {
    let literal = match constant {
        Constant::Int(value) => Literal::Int(*value),
        Constant::Bigint(value) => Literal::Bigint(value.clone()),
        Constant::String(value) => Literal::String(value.clone()),
        Constant::Bool(value) => Literal::Bool(*value),
        Constant::EnumVariant { enum_ref, index } => {
            use baml_compiler2_hir_ty::layout;
            let resolved_enum = lookup.resolve_enum(*enum_ref)?;
            let variant = layout::enum_variants(lookup.db(), resolved_enum)
                .into_iter()
                .nth(usize::try_from(*index).ok()?)?;
            return Some(DeclRuntimeTy::EnumVariant(
                lookup.resolve_type_def(*enum_ref)?,
                variant,
            ));
        }
        _ => {
            return crate::dispatch::operand_ty(
                lookup,
                crate::Declared::NONE,
                &Operand::Constant(constant.clone()),
            );
        }
    };
    Some(DeclRuntimeTy::Literal(
        literal,
        baml_type::Freshness::Regular,
    ))
}

/// The constant that is the one value of the literal type `literal`.
pub(crate) fn literal_constant(literal: &Literal) -> Constant {
    match literal {
        Literal::Int(value) => Constant::Int(*value),
        Literal::Bigint(value) => Constant::Bigint(value.clone()),
        // Kept as it is spelled.
        Literal::Float(spelled) => Constant::Float(spelled.parse().unwrap_or(0.0)),
        Literal::String(value) => Constant::String(value.clone()),
        Literal::Bool(value) => Constant::Bool(*value),
    }
}

/// The rvalue that moves `operand`, a value of type `from` (a constant: its
/// own), into a place declared `to`: a plain use when they are one type
/// ([`TypeContext::equivalent`]; a constant of `to`'s own kind, [`constant_fits`]), a
/// `widen` when `from` is a subtype of `to` (a constant always is), else a
/// `narrow` (a test, the checker's flow typing, or `unknown`, which the
/// checker lets flow into any type, has shown the value is of `to`).
pub(crate) fn type_change<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    facts: &baml_compiler2_hir_ty::facts::Facts<'_>,
    operand: Operand,
    from: &DeclRuntimeTy,
    to: &DeclRuntimeTy,
) -> Rvalue {
    use baml_type::normalize::TypeContext;
    if let Operand::Constant(constant) = &operand {
        return match constant_fits(lookup, facts, constant, to) {
            Some(false) => Rvalue::Widen(operand),
            _ => Rvalue::Use(operand),
        };
    }
    if facts.equivalent(from.as_ty(), to.as_ty()) {
        Rvalue::Use(operand)
    } else if !matches!(from, DeclRuntimeTy::Unknown)
        && facts.is_subtype(&Ty::from(from), &Ty::from(to))
    {
        Rvalue::Widen(operand)
    } else {
        Rvalue::Narrow(operand)
    }
}

/// Whether a value may be of both `a` and `b` where neither is the other's
/// subtype: two interfaces, which one class may implement, or a type
/// variable, which stands for any type.
pub(crate) fn may_share_a_value(a: &DeclRuntimeTy, b: &DeclRuntimeTy) -> bool {
    matches!(
        (a, b),
        (DeclRuntimeTy::Interface(..), DeclRuntimeTy::Interface(..))
            | (DeclRuntimeTy::TypeVar(..), _)
            | (_, DeclRuntimeTy::TypeVar(..))
    )
}

/// The members of the union `from` that are values of `to`, as one type,
/// when `to` is neither `from`'s subtype nor its supertype and some but not
/// all members are: what a value of `from` is once a test has shown it is
/// of `to`. A move from `from` to `to` is then a `narrow` to it, then a
/// `widen` (`"a" | 1` tested as `string` is `"a"`, then a `string`).
/// `None` when another member may hold a value of `to` too
/// ([`may_share_a_value`]): those members are then not every value the test
/// lets through.
pub(crate) fn meet(
    facts: &baml_compiler2_hir_ty::facts::Facts<'_>,
    from: &DeclRuntimeTy,
    to: &DeclRuntimeTy,
) -> Option<DeclRuntimeTy> {
    use baml_type::normalize::TypeContext;
    let (from_ty, to_ty) = (Ty::from(from), Ty::from(to));
    if facts.is_subtype(&from_ty, &to_ty) || facts.is_subtype(&to_ty, &from_ty) {
        return None;
    }
    let DeclRuntimeTy::Union(members) = from else {
        return None;
    };
    let (covered, rest): (Vec<&DeclRuntimeTy>, Vec<&DeclRuntimeTy>) = members
        .iter()
        .partition(|member| facts.is_subtype(&Ty::from(*member), &to_ty));
    if covered.is_empty() || rest.iter().any(|member| may_share_a_value(member, to)) {
        return None;
    }
    (!rest.is_empty()).then(|| crate::ir::union_of(facts, covered.into_iter().cloned()))
}

/// [`type_change`] of `operand` into `destination`, each at its declared
/// type in `body`: a plain use where MIR states no type for either.
pub(crate) fn move_into<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    facts: &baml_compiler2_hir_ty::facts::Facts<'_>,
    body: &MirFunctionBody,
    destination: &Place,
    operand: Operand,
) -> Rvalue {
    let declared = body.declared();
    let to = crate::dispatch::place_ty(lookup, declared, destination);
    let from = crate::dispatch::operand_ty(lookup, declared, &operand);
    match (to, from) {
        (Some(to), Some(from)) => type_change(lookup, facts, operand, &from, &to),
        _ => Rvalue::Use(operand),
    }
}

/// The subtype oracle for the body of `callee`: the checker's, with the
/// bounds of the type parameters of the function it is (or is lowered
/// inside).
pub(crate) fn facts_for<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    callee: &InlineCallee,
) -> baml_compiler2_hir_ty::facts::Facts<'db> {
    let db = lookup.db();
    match super::enclosing_function(lookup, callee) {
        Some(function) => baml_compiler2_hir_ty::facts::Facts::with_bounds(
            db,
            lookup.root(),
            baml_compiler2_hir_ty::lower::function_generic_bounds(db, function),
        ),
        None => baml_compiler2_hir_ty::facts::Facts::new(db, lookup.root()),
    }
}

/// The enum a value of `ty` is a member of: an enum, a variant of one, or
/// a union of variants of one. A variant's type counts as its enum, as a
/// literal's counts as its primitive ([`operand_kind`]).
pub(crate) fn enum_of(ty: &DeclRuntimeTy) -> Option<&DeclName> {
    match ty {
        DeclRuntimeTy::Enum(name) | DeclRuntimeTy::EnumVariant(name, _) => Some(name),
        DeclRuntimeTy::Union(members) => {
            let mut enums = members.iter().map(enum_of);
            let first = enums.next()??;
            enums.all(|name| name == Some(first)).then_some(first)
        }
        _ => None,
    }
}

struct Checker<'a, 'db, L: BcuLookup<'db> + ?Sized> {
    lookup: &'a L,
    /// The subtype oracle, with the bounds of the subject's type
    /// parameters.
    facts: baml_compiler2_hir_ty::facts::Facts<'db>,
    viewpoint: Viewpoint<'db>,
    /// The type parameters the subject's frame has a slot for.
    params: Vec<baml_type::ParamTy>,
    /// See [`MirFunction::scoped_type_params`].
    scoped_params: Vec<u32>,
    select: &'a dyn Fn(Rule) -> bool,
    /// Whether the body is a package's `$init`.
    in_init: bool,
    violations: Vec<Violation>,
    unjudged: Vec<Violation>,
}

impl<'a, 'db, L: BcuLookup<'db> + ?Sized> Checker<'a, 'db, L> {
    fn new(lookup: &'a L, select: &'a dyn Fn(Rule) -> bool) -> Self {
        let db = lookup.db();
        Self {
            lookup,
            facts: baml_compiler2_hir_ty::facts::Facts::new(db, lookup.root()),
            viewpoint: Viewpoint::canonical(db),
            params: Vec::new(),
            scoped_params: Vec::new(),
            select,
            in_init: false,
            violations: Vec::new(),
            unjudged: Vec::new(),
        }
    }

    fn db(&self) -> &'db dyn crate::Db {
        self.lookup.db()
    }

    fn wants(&self, rule: Rule) -> bool {
        (self.select)(rule)
    }

    fn report(&mut self, rule: Rule, site: Site, detail: String) {
        self.violations.push(Violation { rule, site, detail });
    }

    fn cannot_judge(&mut self, rule: Rule, site: Site, detail: String) {
        self.unjudged.push(Violation { rule, site, detail });
    }

    fn render(&self, ty: &DeclRuntimeTy) -> String {
        ty.map_heads(&mut |decl| self.viewpoint.wire_head(decl))
            .to_string()
    }

    fn render_bcu(&self, ty: &RuntimeTy) -> String {
        let decl = self.lookup.resolve_runtime_ty(ty);
        self.render(&decl)
    }

    fn render_template(&self, ty: &TyTemplate) -> String {
        let decl = self.lookup.resolve_template(ty);
        decl.map_heads(&mut |decl| self.viewpoint.wire_head(decl))
            .to_string()
    }

    fn subject(&mut self, subject: Subject<'_>) {
        let Subject::Function { callee, function } = subject;
        self.params = crate::dispatch::frame_params(
            self.db(),
            super::enclosing_function(self.lookup, callee),
        );
        self.scoped_params.clone_from(&function.scoped_type_params);
        self.facts = facts_for(self.lookup, callee);
        self.function_declaration(callee, function);
        self.omittable_parameters(function);
        let root_resolved = match callee {
            InlineCallee::Func(id) => self.lookup.resolve_func(*id),
            InlineCallee::Synthetic { .. } => None,
        };
        self.in_init = matches!(root_resolved, Some(ResolvedFunc::PackageInit(_)));
        if let (Some(ResolvedFunc::GlobalInit(DeclRef::Source(binding))), Some((body, _))) =
            (root_resolved, subject.body())
        {
            self.initializer_type(body, binding);
        }
        if let Some((body, arity)) = subject.body() {
            self.body(body, arity);
            self.closure_captures(body, &function.lambdas);
        }
    }

    /// `retyping-copy` at each `make_closure`: the cell each capture hands
    /// the lambda holds a value of the type the lambda's body declares for
    /// that capture.
    fn closure_captures(&mut self, body: &MirFunctionBody, lambdas: &[MirFunction]) {
        if !self.wants(Rule::RetypingCopy) {
            return;
        }
        for (block, index, statement) in body.blocks.iter().flat_map(|block| {
            block
                .statements
                .iter()
                .enumerate()
                .map(move |(index, statement)| (block.id, index, statement))
        }) {
            let StatementKind::Assign {
                value:
                    Rvalue::MakeClosure {
                        lambda_idx,
                        captures,
                        ..
                    },
                ..
            } = &statement.kind
            else {
                continue;
            };
            let declared = match lambdas.get(*lambda_idx).map(|lambda| &lambda.kind) {
                Some(MirFunctionKind::Bytecode(lambda)) => lambda.captures.as_slice(),
                _ => &[],
            };
            let site = Site::Statement { block, index };
            for (capture, operand) in captures.iter().enumerate() {
                let held = match operand {
                    Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local)) => {
                        Some(self.lookup.resolve_runtime_ty(&body.local(*local).ty))
                    }
                    Operand::Copy(Place::Capture(outer)) | Operand::Move(Place::Capture(outer)) => {
                        body.captures
                            .get(*outer)
                            .and_then(Option::as_ref)
                            .map(|ty| self.lookup.resolve_runtime_ty(ty))
                    }
                    _ => None,
                };
                let decl = declared
                    .get(capture)
                    .and_then(Option::as_ref)
                    .map(|ty| self.lookup.resolve_runtime_ty(ty));
                match (held, decl) {
                    (Some(held), Some(declared))
                        if self.facts.equivalent(held.as_ty(), declared.as_ty()) => {}
                    (Some(held), Some(declared)) => self.report(
                        Rule::RetypingCopy,
                        site,
                        format!(
                            "capture {capture} hands lambda {lambda_idx} a cell of `{}` where \
                             its body declares `{}`",
                            self.render(&held),
                            self.render(&declared)
                        ),
                    ),
                    (held, decl) => self.cannot_judge(
                        Rule::RetypingCopy,
                        site,
                        format!(
                            "capture {capture} of lambda {lambda_idx}: {} = cell {}: {}",
                            self.declared_text(decl.as_ref()),
                            operand_text(operand),
                            self.declared_text(held.as_ref()),
                        ),
                    ),
                }
            }
        }
    }

    /// What a declaration breaks, apart from its body.
    fn function_declaration(&mut self, callee: &InlineCallee, function: &MirFunction) {
        use baml_compiler2_ast::BuiltinKind;
        let MirFunctionKind::Builtin {
            kind: BuiltinKind::Vm | BuiltinKind::Io,
            ..
        } = &function.kind
        else {
            return;
        };
        let InlineCallee::Func(func_id) = callee else {
            return;
        };
        let Some(DeclRef::Source(declaration)) = self.lookup.resolve_function_ref(*func_id) else {
            return;
        };
        if !self.wants(Rule::RustFunctionDefault) {
            return;
        }
        let defaults =
            baml_compiler2_hir::signature::function_parameter_defaults(self.db(), declaration);
        let signature = baml_compiler2_hir::signature::function_signature(self.db(), declaration);
        for (param, default) in signature.params.iter().zip(&defaults.params) {
            if default.is_some() {
                self.report(
                    Rule::RustFunctionDefault,
                    Site::Function,
                    format!("parameter `{}` has a default", param.name),
                );
            }
        }
    }

    /// A parameter is `maybe omitted` exactly when its slot in the
    /// function's layout is a defaulted one.
    fn omittable_parameters(&mut self, function: &MirFunction) {
        let MirFunctionKind::Bytecode(body) = &function.kind else {
            return;
        };
        if !self.wants(Rule::MaybeOmitted) {
            return;
        }
        for (index, slot) in function.layout.0.iter().enumerate() {
            let Some(local) = body.locals.get(index + 1) else {
                continue;
            };
            if local.maybe_omitted != slot.is_some() {
                self.report(
                    Rule::MaybeOmitted,
                    Site::Local(Local(index + 1)),
                    format!(
                        "parameter {} is {}`maybe omitted` and its slot is {}",
                        index + 1,
                        if local.maybe_omitted { "" } else { "not " },
                        if slot.is_some() {
                            "defaulted"
                        } else {
                            "required"
                        },
                    ),
                );
            }
        }
    }

    fn initializer_type(&mut self, body: &MirFunctionBody, binding: LetLoc<'db>) {
        if !self.wants(Rule::InitializerType) {
            return;
        }
        let Some(returned) = body.locals.first().map(|local| &local.ty) else {
            return;
        };
        let returned_decl = self.lookup.resolve_runtime_ty(returned);
        let value_type = crate::global_runtime_type(self.db(), binding);
        match value_type {
            Some(value_type)
                if !self
                    .facts
                    .equivalent(value_type.as_ty(), returned_decl.as_ty()) =>
            {
                self.report(
                    Rule::InitializerType,
                    Site::Local(Local(0)),
                    format!(
                        "the return place is declared `{}`, the global `{}`",
                        self.render(&returned_decl),
                        self.render(&value_type),
                    ),
                );
            }
            Some(_) => {}
            None => self.cannot_judge(
                Rule::InitializerType,
                Site::Local(Local(0)),
                "the checker recorded no type for the global".to_string(),
            ),
        }
    }

    fn body(&mut self, body: &MirFunctionBody, arity: usize) {
        if self.wants(Rule::MaybeOmitted) {
            for (index, local) in body.locals.iter().enumerate() {
                if local.maybe_omitted && (index == 0 || index > arity || local.is_captured) {
                    self.report(
                        Rule::MaybeOmitted,
                        Site::Local(Local(index)),
                        if local.is_captured {
                            "declared `maybe omitted` and captured".to_string()
                        } else {
                            "declared `maybe omitted` and not a parameter".to_string()
                        },
                    );
                }
            }
        }
        if self.wants(Rule::UnknownTemporary) {
            let rethrown_only = rethrown_only_landing_errors(body);
            for (index, local) in body.locals.iter().enumerate().skip(arity + 1) {
                if is_made_up_unknown(local) && !rethrown_only.contains(&Local(index)) {
                    self.report(
                        Rule::UnknownTemporary,
                        Site::Local(Local(index)),
                        "declared `unknown`".to_string(),
                    );
                }
            }
        }
        if self.wants(Rule::GroundProjection) {
            for (index, local) in body.locals.iter().enumerate() {
                if has_ground_projection(&local.ty) {
                    self.report(
                        Rule::GroundProjection,
                        Site::Local(Local(index)),
                        format!("declared `{}`", self.render_bcu(&local.ty)),
                    );
                }
            }
        }
        if self.wants(Rule::UnknownMember) {
            for (index, local) in body.locals.iter().enumerate() {
                if has_unknown_member(&local.ty) {
                    self.report(
                        Rule::UnknownMember,
                        Site::Local(Local(index)),
                        format!("declared `{}`", self.render_bcu(&local.ty)),
                    );
                }
            }
        }
        if self.wants(Rule::CleanupKeepAlive) {
            self.check_cleanup_keep_alives(body, arity);
        }
        if self.wants(Rule::UntestedNarrow) {
            let unproven = super::narrowing::unproven(
                self.lookup,
                &self.facts,
                &self.params,
                &self.scoped_params,
                body,
            );
            for narrow in unproven {
                let rest: Vec<String> = narrow
                    .rest
                    .iter()
                    .map(|ty| format!("`{}`", self.render(ty)))
                    .collect();
                let detail = format!(
                    "{}: `{}` = narrow {}, which can still be {}",
                    narrow.destination,
                    self.render(&narrow.to),
                    operand_text(&narrow.source),
                    rest.join(", "),
                );
                self.report(Rule::UntestedNarrow, narrow.site, detail);
            }
        }
        for block in &body.blocks {
            for (index, statement) in block.statements.iter().enumerate() {
                let site = Site::Statement {
                    block: block.id,
                    index,
                };
                let inlined = block.inline.is_some();
                self.statement(body, site, inlined, &statement.kind);
            }
            if let Some(terminator) = &block.terminator {
                self.terminator(body, Site::Terminator(block.id), terminator);
            }
        }
    }

    fn check_cleanup_keep_alives(&mut self, body: &MirFunctionBody, arity: usize) {
        let has_keep_alive = body.blocks.iter().any(|block| {
            block.statements.iter().any(|stmt| {
                matches!(
                    stmt.kind,
                    StatementKind::Intrinsic {
                        op: crate::IntrinsicOp::KeepAlive,
                        ..
                    }
                )
            })
        });
        if !has_keep_alive {
            return;
        }

        let n_blocks = body.blocks.len();
        let n_locals = body.locals.len();
        let mut entry_assigned = vec![false; n_locals];
        for slot in entry_assigned.iter_mut().skip(1).take(arity) {
            *slot = true;
        }

        let mut in_state: Vec<Option<Vec<bool>>> = vec![None; n_blocks];
        let mut worklist = std::collections::VecDeque::new();
        in_state[body.entry.0] = Some(entry_assigned);
        worklist.push_back(body.entry);

        let transfer = |block: &crate::BasicBlock, assigned: &mut [bool]| {
            if let Some(landing) = block.landing {
                assigned[landing.error_local.0] = true;
                assigned[landing.context_local.0] = true;
            }
            for stmt in &block.statements {
                if let StatementKind::Assign { destination, .. } = &stmt.kind
                    && let Some(local) = destination.base_local()
                {
                    assigned[local.0] = true;
                }
            }
            if let Some(term) = &block.terminator {
                match term {
                    Terminator::Call { destination, .. }
                    | Terminator::CallValue { destination, .. }
                    | Terminator::VirtualCall { destination, .. }
                    | Terminator::HeapCall { destination, .. }
                    | Terminator::Await { destination, .. }
                    | Terminator::Spawn {
                        future: destination,
                        ..
                    } => {
                        if let Some(local) = destination.base_local() {
                            assigned[local.0] = true;
                        }
                    }
                    Terminator::NarrowBind { destination, .. } => {
                        assigned[destination.0] = true;
                    }
                    _ => {}
                }
            }
        };

        while let Some(block_id) = worklist.pop_front() {
            let Some(mut state) = in_state[block_id.0].clone() else {
                continue;
            };
            let block = &body.blocks[block_id.0];
            if let Some(handler) = block.unwind {
                let mut unwind_state = state.clone();
                if let Some(landing) = block.landing {
                    unwind_state[landing.error_local.0] = true;
                    unwind_state[landing.context_local.0] = true;
                }
                let updated = match &mut in_state[handler.0] {
                    None => {
                        in_state[handler.0] = Some(unwind_state);
                        true
                    }
                    Some(existing) => {
                        let mut changed = false;
                        for (a, b) in existing.iter_mut().zip(&unwind_state) {
                            let next = *a && *b;
                            if next != *a {
                                *a = next;
                                changed = true;
                            }
                        }
                        changed
                    }
                };
                if updated {
                    worklist.push_back(handler);
                }
            }
            transfer(block, &mut state);
            if let Some(term) = &block.terminator {
                for succ in term.successors() {
                    let updated = match &mut in_state[succ.0] {
                        None => {
                            in_state[succ.0] = Some(state.clone());
                            true
                        }
                        Some(existing) => {
                            let mut changed = false;
                            for (a, b) in existing.iter_mut().zip(&state) {
                                let next = *a && *b;
                                if next != *a {
                                    *a = next;
                                    changed = true;
                                }
                            }
                            changed
                        }
                    };
                    if updated {
                        worklist.push_back(succ);
                    }
                }
            }
        }

        for (idx, block) in body.blocks.iter().enumerate() {
            let Some(mut assigned) = in_state[idx].clone() else {
                continue;
            };
            if let Some(landing) = block.landing {
                assigned[landing.error_local.0] = true;
                assigned[landing.context_local.0] = true;
            }
            for (stmt_idx, stmt) in block.statements.iter().enumerate() {
                match &stmt.kind {
                    StatementKind::Intrinsic {
                        op: crate::IntrinsicOp::KeepAlive,
                        args,
                    } => {
                        for arg in args {
                            if let Operand::Copy(place) | Operand::Move(place) = arg
                                && let Some(local) = place.base_local()
                                && !assigned[local.0]
                            {
                                self.report(
                                    Rule::CleanupKeepAlive,
                                    Site::Statement {
                                        block: BlockId(idx),
                                        index: stmt_idx,
                                    },
                                    format!(
                                        "`keep_alive` reads {local} before it is definitely assigned"
                                    ),
                                );
                            }
                        }
                    }
                    StatementKind::Assign { destination, .. } => {
                        if let Some(local) = destination.base_local() {
                            assigned[local.0] = true;
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    fn statement(
        &mut self,
        body: &MirFunctionBody,
        site: Site,
        inlined: bool,
        statement: &StatementKind,
    ) {
        // An `<omitted>` operand of an intrinsic or of a compare is the more
        // specific rule's site: `intrinsic-omitted` or `omitted-compare`.
        let specific = match statement {
            StatementKind::Intrinsic { .. } => true,
            StatementKind::Assign {
                value: Rvalue::BinaryOp { op, .. },
                ..
            } => matches!(op, crate::BinOp::Eq | crate::BinOp::Ne),
            _ => false,
        };
        for_each_statement_operand(statement, &mut |operand| {
            self.read(body, site, operand, specific);
        });
        self.omittable_uses(body, site, statement);
        match statement {
            StatementKind::Assign { destination, value } => {
                // The values that read a place, not an operand.
                match value {
                    Rvalue::Discriminant(place)
                    | Rvalue::TypeTag(place)
                    | Rvalue::Len(place)
                    | Rvalue::IsOmitted(place)
                    | Rvalue::Take(place) => self.never_read(body, site, place),
                    _ => {}
                }
                self.assign(body, site, inlined, destination, value);
            }
            StatementKind::Intrinsic { op, args } => {
                if self.wants(Rule::IntrinsicOmitted) && args.iter().any(is_omitted) {
                    self.report(
                        Rule::IntrinsicOmitted,
                        site,
                        format!("intrinsic {op:?} has an `<omitted>` operand"),
                    );
                }
                if inlined
                    && self.wants(Rule::InlinedIntrinsic)
                    && !matches!(op, crate::IntrinsicOp::KeepAlive)
                {
                    self.report(
                        Rule::InlinedIntrinsic,
                        site,
                        format!("intrinsic {op:?} in an inlined block"),
                    );
                }
                if self.wants(Rule::IntrinsicSignature) {
                    self.intrinsic_signature(body, site, *op, args);
                }
            }
            StatementKind::StoreGlobal { global, .. } => {
                if !self.in_init && self.wants(Rule::StoreGlobal) {
                    let name = self
                        .lookup
                        .resolve_global(*global)
                        .map(|g| crate::global_display_name(self.db(), g))
                        .unwrap_or_else(|| format!("<unresolved_global_{}>", global.raw()));
                    self.report(Rule::StoreGlobal, site, format!("stores {name}"));
                }
            }
            StatementKind::VirtualFieldStore { .. }
            | StatementKind::Drop(_)
            | StatementKind::FreshCell { .. }
            | StatementKind::Nop => {}
        }
    }

    /// A `maybe omitted` local is read only whole, by `is_omitted` and
    /// `take`, and nothing writes it. Operands are [`Self::read`]'s.
    fn omittable_uses(&mut self, body: &MirFunctionBody, site: Site, statement: &StatementKind) {
        if !self.wants(Rule::MaybeOmitted) {
            return;
        }
        let flagged = |place: &Place| {
            place_locals(place)
                .into_iter()
                .any(|local| body.local(local).maybe_omitted)
        };
        let mut uses = Vec::new();
        match statement {
            StatementKind::Assign { destination, value } => {
                if flagged(destination) {
                    uses.push(format!("{destination} is written"));
                }
                match value {
                    Rvalue::IsOmitted(place) | Rvalue::Take(place) => match place {
                        Place::Local(local) if body.local(*local).maybe_omitted => {}
                        _ => uses.push(format!("is_omitted or take of {place}")),
                    },
                    Rvalue::Discriminant(place) | Rvalue::TypeTag(place) | Rvalue::Len(place)
                        if flagged(place) =>
                    {
                        uses.push(format!("{place} is read"));
                    }
                    _ => {}
                }
            }
            StatementKind::Drop(place) if flagged(place) => {
                uses.push(format!("{place} is dropped"));
            }
            StatementKind::FreshCell { local, .. } if body.local(*local).maybe_omitted => {
                uses.push(format!("{local} is celled"));
            }
            _ => {}
        }
        for detail in uses {
            self.report(Rule::MaybeOmitted, site, detail);
        }
    }

    fn assign(
        &mut self,
        body: &MirFunctionBody,
        site: Site,
        inlined: bool,
        destination: &Place,
        value: &Rvalue,
    ) {
        match value {
            Rvalue::Use(_) | Rvalue::Narrow(_) | Rvalue::Widen(_) => {
                if self.wants(Rule::RetypingCopy) {
                    self.type_change(body, site, destination, value);
                }
            }
            Rvalue::BinaryOp {
                op,
                kind,
                left,
                right,
            } => {
                let compare = matches!(op, crate::BinOp::Eq | crate::BinOp::Ne);
                let is_null =
                    |operand: &Operand| matches!(operand, Operand::Constant(Constant::Null));
                if compare && (is_null(left) || is_null(right)) {
                    if self.wants(Rule::NullCompare) {
                        self.report(Rule::NullCompare, site, format!("`{op}` against `null`"));
                    }
                } else if compare && (is_omitted(left) || is_omitted(right)) {
                    if self.wants(Rule::OmittedCompare) {
                        self.report(
                            Rule::OmittedCompare,
                            site,
                            format!("`{op}` against `<omitted>`"),
                        );
                    }
                } else if self.wants(Rule::OperandKind) {
                    let Some(name) = op.typed_name(*kind) else {
                        self.report(
                            Rule::OperandKind,
                            site,
                            format!("`{op}` has no instruction on `{kind}`"),
                        );
                        return;
                    };
                    self.typed_operands(body, site, name, *kind, [left, right]);
                    let result = self.lookup.resolve_runtime_ty(&op.result_ty(*kind));
                    self.typed_result(body, site, name, destination, &result);
                }
            }
            Rvalue::UnaryOp { op, operand } => {
                if !self.wants(Rule::OperandKind) {
                    return;
                }
                let name = op.to_string();
                let kind = match op {
                    crate::UnaryOp::Not => Some(OperandKind::Bool),
                    crate::UnaryOp::Neg(
                        kind @ (OperandKind::Int | OperandKind::Float | OperandKind::Bigint),
                    ) => Some(*kind),
                    crate::UnaryOp::Neg(kind) => {
                        self.report(
                            Rule::OperandKind,
                            site,
                            format!("`-` has no instruction on `{kind}`"),
                        );
                        return;
                    }
                    crate::UnaryOp::Truthy => None,
                    crate::UnaryOp::FloatAbs
                    | crate::UnaryOp::FloatSqrt
                    | crate::UnaryOp::FloatFloor
                    | crate::UnaryOp::FloatCeil
                    | crate::UnaryOp::FloatTrunc
                    | crate::UnaryOp::FloatTruncToInt => Some(OperandKind::Float),
                    crate::UnaryOp::IntClz | crate::UnaryOp::IntCtz | crate::UnaryOp::IntPopcnt => {
                        Some(OperandKind::Int)
                    }
                };
                if let Some(kind) = kind {
                    self.typed_operands(body, site, &name, kind, [operand]);
                }
                let result = match op {
                    crate::UnaryOp::Neg(kind) => self.lookup.resolve_runtime_ty(&kind.ty()),
                    crate::UnaryOp::Not | crate::UnaryOp::Truthy => DeclRuntimeTy::Bool,
                    crate::UnaryOp::FloatAbs
                    | crate::UnaryOp::FloatSqrt
                    | crate::UnaryOp::FloatFloor
                    | crate::UnaryOp::FloatCeil
                    | crate::UnaryOp::FloatTrunc => DeclRuntimeTy::Float,
                    crate::UnaryOp::FloatTruncToInt
                    | crate::UnaryOp::IntClz
                    | crate::UnaryOp::IntCtz
                    | crate::UnaryOp::IntPopcnt => DeclRuntimeTy::Int,
                };
                self.typed_result(body, site, &name, destination, &result);
            }
            Rvalue::ConcatStrings(operands) => {
                if self.wants(Rule::OperandKind) {
                    self.typed_operands(body, site, "concat", OperandKind::String, operands);
                    self.typed_result(body, site, "concat", destination, &DeclRuntimeTy::String);
                }
            }
            Rvalue::Convert { from, to, operand } => {
                if !self.wants(Rule::OperandKind) {
                    return;
                }
                let name = format!("{from}_to_{to}");
                if !from.converts_to(*to) {
                    self.report(
                        Rule::OperandKind,
                        site,
                        format!("`{name}` is no conversion"),
                    );
                    return;
                }
                self.typed_operands(body, site, &name, *from, [operand]);
                let result = self.lookup.resolve_runtime_ty(&to.ty());
                self.typed_result(body, site, &name, destination, &result);
            }
            Rvalue::MakeVirtualBoundMethod {
                receiver,
                iface,
                method,
                ..
            } => self.dispatch_operand(
                body,
                site,
                "make_virtual_bound_method",
                iface,
                method,
                receiver,
            ),
            Rvalue::MakeVirtualFunction {
                self_ty,
                iface,
                method,
                ..
            } => {
                if self.wants(Rule::DispatchOperand) {
                    let decision = crate::dispatch::decide_type_keyed(
                        self.lookup,
                        &self.params,
                        self_ty,
                        iface,
                        method,
                    );
                    self.judge_dispatch(
                        site,
                        &decision,
                        &format!(
                            "make_virtual_function {method}: `Self` is `{}`",
                            self.render_template(self_ty),
                        ),
                    );
                }
            }
            Rvalue::TraceHookSettings { .. } | Rvalue::CurrentPackage
                if inlined && self.wants(Rule::InlinedIntrinsic) =>
            {
                let what = match value {
                    Rvalue::CurrentPackage => "CurrentPackage",
                    _ => "TraceHookSettings",
                };
                self.report(
                    Rule::InlinedIntrinsic,
                    site,
                    format!("{what} in an inlined block"),
                );
            }
            _ => {}
        }
    }

    fn is_subtype(&self, sub: &DeclRuntimeTy, sup: &DeclRuntimeTy) -> bool {
        use baml_type::normalize::TypeContext;
        self.facts.is_subtype(&Ty::from(sub), &Ty::from(sup))
    }

    /// Each operand of the typed instruction `name` is of `kind`.
    fn typed_operands<'o>(
        &mut self,
        body: &MirFunctionBody,
        site: Site,
        name: &str,
        kind: OperandKind,
        operands: impl IntoIterator<Item = &'o Operand>,
    ) {
        for operand in operands {
            match crate::dispatch::operand_ty(self.lookup, body.declared(), operand) {
                Some(ty) if operand_kind(&ty) == Some(kind) => {}
                Some(ty) => {
                    let detail = format!("`{name}` on `{}`", self.render(&ty));
                    self.report(Rule::OperandKind, site, detail);
                }
                None => self.cannot_judge(
                    Rule::OperandKind,
                    site,
                    format!("an operand of `{name}` has no declared type"),
                ),
            }
        }
    }

    /// The destination of the typed instruction `name` is declared its
    /// result type, `result`.
    fn typed_result(
        &mut self,
        body: &MirFunctionBody,
        site: Site,
        name: &str,
        destination: &Place,
        result: &DeclRuntimeTy,
    ) {
        match crate::dispatch::place_ty(self.lookup, body.declared(), destination) {
            Some(ty) if self.facts.equivalent(ty.as_ty(), result.as_ty()) => {}
            Some(ty) => {
                let detail = format!("`{name}` writes `{}`", self.render(&ty));
                self.report(Rule::OperandKind, site, detail);
            }
            None => self.cannot_judge(
                Rule::OperandKind,
                site,
                format!("the destination of `{name}` has no declared type"),
            ),
        }
    }

    /// A declared type for a reader, or that there is none.
    fn declared_text(&self, ty: Option<&DeclRuntimeTy>) -> String {
        ty.map_or_else(
            || "<no declared type>".to_string(),
            |ty| format!("`{}`", self.render(ty)),
        )
    }

    /// A copy, move or constant keeps its type; `narrow` moves to a
    /// narrower type and `widen` to a wider one.
    fn type_change(
        &mut self,
        body: &MirFunctionBody,
        site: Site,
        destination: &Place,
        value: &Rvalue,
    ) {
        let (operand, change) = match value {
            Rvalue::Use(operand) => (operand, None),
            Rvalue::Narrow(operand) => (operand, Some("narrow")),
            Rvalue::Widen(operand) => (operand, Some("widen")),
            _ => return,
        };
        let declared = body.declared();
        let to = crate::dispatch::place_ty(self.lookup, declared, destination);
        // What the site moves, with the types it does declare.
        let undeclared = |this: &Self, to: Option<&DeclRuntimeTy>| {
            let from = match operand {
                Operand::Constant(_) => String::new(),
                Operand::Copy(_) | Operand::Move(_) => {
                    let from = crate::dispatch::operand_ty(this.lookup, declared, operand);
                    format!(": {}", this.declared_text(from.as_ref()))
                }
            };
            format!(
                "{destination}: {} = {}{}{from}",
                this.declared_text(to),
                change.map_or(String::new(), |change| format!("{change} ")),
                operand_text(operand),
            )
        };
        let Some(to) = to else {
            let detail = undeclared(self, None);
            self.cannot_judge(Rule::RetypingCopy, site, detail);
            return;
        };
        if let Operand::Constant(constant) = operand {
            // A constant fits a destination of its own kind as it is, and
            // is widened into a union with a member of its own kind, or into
            // a supertype of its own type ([`constant_ty`]).
            let fits = |ty: &DeclRuntimeTy| constant_fits(self.lookup, &self.facts, constant, ty);
            let broken = match (change, fits(&to)) {
                (_, None) => {
                    let detail = undeclared(self, Some(&to));
                    self.cannot_judge(Rule::RetypingCopy, site, detail);
                    return;
                }
                (None, Some(fits)) => !fits,
                (Some("widen"), Some(false)) => {
                    let member_fits = match &to {
                        DeclRuntimeTy::Union(members) => {
                            members.iter().any(|m| fits(m) == Some(true))
                        }
                        _ => false,
                    };
                    !member_fits
                        && !constant_ty(self.lookup, constant)
                            .is_some_and(|own| self.is_subtype(&own, &to))
                }
                (Some(_), Some(_)) => true,
            };
            if broken {
                let detail = format!(
                    "{destination}: `{}` = {}{}",
                    self.render(&to),
                    change.map_or(String::new(), |change| format!("{change} ")),
                    operand_text(operand),
                );
                self.report(Rule::RetypingCopy, site, detail);
            }
            return;
        }
        let (same, from) = match operand {
            Operand::Constant(_) => unreachable!("judged above"),
            Operand::Copy(_) | Operand::Move(_) => {
                let from = crate::dispatch::operand_ty(self.lookup, declared, operand);
                (
                    from.as_ref()
                        .map(|from| self.facts.equivalent(from.as_ty(), to.as_ty())),
                    from,
                )
            }
        };
        let (Some(same), Some(from)) = (same, from) else {
            let detail = undeclared(self, Some(&to));
            self.cannot_judge(Rule::RetypingCopy, site, detail);
            return;
        };
        let detail = |this: &Self| {
            format!(
                "{destination}: `{}` = {}{}: `{}`",
                this.render(&to),
                change.map_or(String::new(), |change| format!("{change} ")),
                operand_text(operand),
                this.render(&from),
            )
        };
        let broken = match change {
            None => !same,
            Some(_) if same => true,
            // A narrowing to a subtype, or to a type a member of the
            // source may share a value with.
            Some("narrow") => {
                let shares = |from: &DeclRuntimeTy| match from {
                    DeclRuntimeTy::Union(members) => {
                        members.iter().any(|member| may_share_a_value(member, &to))
                    }
                    member => may_share_a_value(member, &to),
                };
                // A pattern reads a tuple at what it knows of its slots,
                // which is less than a tuple inlined there declares.
                let is_tuple = |ty: &DeclRuntimeTy| match ty {
                    DeclRuntimeTy::Union(members) => members
                        .iter()
                        .any(|ty| matches!(ty, DeclRuntimeTy::Tuple(_))),
                    ty => matches!(ty, DeclRuntimeTy::Tuple(_)),
                };
                !(self.is_subtype(&to, &from)
                    || shares(&from)
                    || is_tuple(&from) && matches!(to, DeclRuntimeTy::Tuple(_)))
            }
            Some(_) => !self.is_subtype(&from, &to),
        };
        if broken {
            let detail = detail(self);
            self.report(Rule::RetypingCopy, site, detail);
        }
    }

    fn terminator(&mut self, body: &MirFunctionBody, site: Site, terminator: &Terminator) {
        let call_args = match terminator {
            Terminator::Call { args, .. }
            | Terminator::CallValue { args, .. }
            | Terminator::VirtualCall { args, .. } => args.as_slice(),
            _ => &[],
        };
        for argument in call_args {
            self.read(body, site, argument, true);
        }
        for_each_terminator_operand(terminator, &mut |operand| {
            self.read(body, site, operand, false);
        });
        self.call_layout(body, site, terminator);
        match terminator {
            Terminator::NarrowBind {
                source,
                destination,
                ..
            } if self.wants(Rule::RetypingCopy) => {
                let to = self.lookup.resolve_runtime_ty(&body.local(*destination).ty);
                match crate::dispatch::operand_ty(self.lookup, body.declared(), source) {
                    Some(from) => {
                        if !self.facts.equivalent(from.as_ty(), to.as_ty())
                            && !self.is_subtype(&to, &from)
                        {
                            self.report(
                                Rule::RetypingCopy,
                                site,
                                format!(
                                    "{destination}: `{}` = narrow_bind {}: `{}`",
                                    self.render(&to),
                                    operand_text(source),
                                    self.render(&from)
                                ),
                            );
                        }
                    }
                    None => self.cannot_judge(
                        Rule::RetypingCopy,
                        site,
                        format!("{} has no declared type", operand_text(source)),
                    ),
                }
            }
            Terminator::CallValue {
                callee,
                destination,
                target,
                ..
            } => self.never_call(body, site, callee, destination, *target),
            Terminator::Call {
                callee,
                ntypeargs,
                destination,
                target,
                ..
            } => {
                // An I/O function takes its type arguments after its value
                // arguments: not judged.
                let io = matches!(
                    callee,
                    Operand::Constant(Constant::Function(func_id))
                        if self
                            .lookup
                            .resolve_function_ref(*func_id)
                            .is_some_and(|function| crate::is_io_function(self.db(), function))
                );
                if !io {
                    self.type_arguments(site, callee, *ntypeargs);
                }
                self.never_call(body, site, callee, destination, *target);
            }
            Terminator::VirtualCall {
                iface,
                method,
                args,
                ntypeargs,
                self_arg,
                destination,
                target,
                ..
            } => {
                if self.wants(Rule::NeverCall) && self.method_returns_never(iface, method) {
                    let callee = format!("{}.{method}", self.render_template(&iface.to_template()));
                    self.never_destination(body, site, &callee, destination, *target);
                }
                match args.get(ntypeargs + self_arg) {
                    Some(operand) => {
                        self.dispatch_operand(body, site, "virtual_call", iface, method, operand);
                    }
                    None => {
                        if self.wants(Rule::DispatchOperand) {
                            self.cannot_judge(
                                Rule::DispatchOperand,
                                site,
                                format!("virtual_call {method} has no dispatch operand"),
                            );
                        }
                    }
                }
                if self.wants(Rule::NextUnknown)
                    && method.as_str() == "next"
                    && let Some(iface_decl) = self.lookup.resolve_type_def(iface.name)
                    && Some(iface_decl.root())
                        == baml_compiler2_hir::package::lang_roots(self.db())
                            .get(baml_base::LangPackage::Baml)
                    && matches!(iface_decl.namespace().as_slice(), [namespace] if namespace == "iter")
                    && iface_decl.name().as_str() == "Iterator"
                    && let Place::Local(destination) = destination
                    && is_made_up_unknown(&body.locals[destination.0])
                {
                    self.report(
                        Rule::NextUnknown,
                        site,
                        format!("{destination} is declared `unknown`"),
                    );
                }
            }
            _ => {}
        }
    }

    /// A call's value arguments against the slots of its layout: one value
    /// per slot ([`Rule::CallLayout`]), `<omitted>` only in a defaulted slot
    /// ([`Rule::OmittedOutsideCallArgument`]), and no result written into a
    /// `maybe omitted` local ([`Rule::MaybeOmitted`]).
    fn call_layout(&mut self, body: &MirFunctionBody, site: Site, terminator: &Terminator) {
        let (args, ntypeargs, has_trace, destination) = match terminator {
            Terminator::Call {
                args,
                ntypeargs,
                has_trace,
                destination,
                ..
            }
            | Terminator::VirtualCall {
                args,
                ntypeargs,
                has_trace,
                destination,
                ..
            } => (args, *ntypeargs, *has_trace, destination),
            Terminator::CallValue {
                args,
                has_trace,
                destination,
                ..
            } => (args, 0, *has_trace, destination),
            _ => return,
        };
        if self.wants(Rule::MaybeOmitted)
            && destination
                .base_local()
                .is_some_and(|local| body.local(local).maybe_omitted)
        {
            self.report(
                Rule::MaybeOmitted,
                site,
                format!("{destination} is written by a call"),
            );
        }
        // The slots this call's value arguments are in, and how many operands
        // after them are not value arguments (an I/O function's trailing type
        // arguments).
        let (layout, trailing) = match terminator {
            Terminator::Call { callee, .. } => match callee {
                // A function with its type arguments baked in is called as a
                // value, or directly with them as operands.
                Operand::Constant(Constant::Function(func_id)) => {
                    let function = match self.lookup.resolve_func(*func_id) {
                        Some(crate::ResolvedFunc::Function(function)) => function,
                        Some(_) => {
                            if self.wants(Rule::CallLayout) {
                                self.report(
                                    Rule::CallLayout,
                                    site,
                                    format!(
                                        "direct call through Constant::Function targets \
                                         non-function `{}`",
                                        self.lookup.func_display_name(*func_id)
                                    ),
                                );
                            }
                            return;
                        }
                        None => {
                            if self.wants(Rule::CallLayout) {
                                self.cannot_judge(
                                    Rule::CallLayout,
                                    site,
                                    format!("unresolved callee FuncId({})", func_id.raw()),
                                );
                            }
                            return;
                        }
                    };
                    (
                        crate::function_layout(self.db(), function),
                        match function {
                            DeclRef::Source(function) => {
                                crate::lower::io_type_slots(self.db(), function)
                            }
                            DeclRef::External(_) => 0,
                        },
                    )
                }
                // Only a package's `$init` calls an initializer, which takes
                // nothing: no value, type argument or trace operand.
                Operand::Constant(Constant::GlobalInitializer(_)) => {
                    if self.wants(Rule::CallLayout)
                        && (!self.in_init || !args.is_empty() || ntypeargs != 0 || has_trace)
                    {
                        self.report(
                            Rule::CallLayout,
                            site,
                            format!(
                                "a call of an initializer {}with {} operands ({ntypeargs} type \
                                 arguments, trace {has_trace})",
                                if self.in_init {
                                    ""
                                } else {
                                    "outside a `$init` "
                                },
                                args.len()
                            ),
                        );
                    }
                    return;
                }
                other => {
                    if self.wants(Rule::CallLayout) {
                        self.report(
                            Rule::CallLayout,
                            site,
                            format!("a direct call of {}", operand_text(other)),
                        );
                    }
                    return;
                }
            },
            Terminator::CallValue { layout, .. } => (layout.clone(), 0),
            Terminator::VirtualCall {
                layout,
                iface,
                method,
                ..
            } => {
                if self.wants(Rule::CallLayout) {
                    match crate::signature::interface_method(self.lookup, iface, method) {
                        Some(function)
                            if crate::function_layout(self.db(), function) != *layout =>
                        {
                            self.report(
                                Rule::CallLayout,
                                site,
                                format!(
                                    "virtual_call {method} is laid out as {layout:?}, the \
                                     interface method as {:?}",
                                    crate::function_layout(self.db(), function)
                                ),
                            );
                        }
                        Some(_) => {}
                        None => self.cannot_judge(
                            Rule::CallLayout,
                            site,
                            format!("virtual_call {method}: no interface method found"),
                        ),
                    }
                }
                (layout.clone(), 0)
            }
            _ => return,
        };
        // The type arguments and the trace attachment are operands too: a
        // call with fewer operands than those is missing some of them.
        let Some(values) = args.len().checked_sub(ntypeargs + usize::from(has_trace)) else {
            if self.wants(Rule::CallLayout) {
                self.report(
                    Rule::CallLayout,
                    site,
                    format!(
                        "{} operands for {ntypeargs} type arguments (trace {has_trace})",
                        args.len()
                    ),
                );
            }
            return;
        };
        if self.wants(Rule::CallLayout) && values != layout.len() + trailing {
            self.report(
                Rule::CallLayout,
                site,
                format!(
                    "{values} value arguments for {} slots{}",
                    layout.len(),
                    if trailing > 0 {
                        format!(" and {trailing} trailing type arguments")
                    } else {
                        String::new()
                    }
                ),
            );
        }
        if self.wants(Rule::OmittedOutsideCallArgument) {
            for (index, argument) in args.iter().enumerate() {
                let slot = index
                    .checked_sub(ntypeargs)
                    .and_then(|value| layout.0.get(value));
                if is_omitted(argument) && !matches!(slot, Some(Some(_))) {
                    self.report(
                        Rule::OmittedOutsideCallArgument,
                        site,
                        format!("`<omitted>` operand {index} of a call is in no defaulted slot"),
                    );
                }
            }
        }
    }

    /// An operand read at `site`; `call_argument` when it is a call's, or an
    /// operand a more specific rule judges `<omitted>` in.
    fn read(&mut self, body: &MirFunctionBody, site: Site, operand: &Operand, call_argument: bool) {
        match operand {
            Operand::Constant(Constant::OmittedArg) => {
                if !call_argument && self.wants(Rule::OmittedOutsideCallArgument) {
                    self.report(
                        Rule::OmittedOutsideCallArgument,
                        site,
                        "`<omitted>` operand".to_string(),
                    );
                }
            }
            Operand::Copy(place) | Operand::Move(place) => {
                if self.wants(Rule::MaybeOmitted)
                    && place_locals(place)
                        .into_iter()
                        .any(|local| body.local(local).maybe_omitted)
                {
                    self.report(
                        Rule::MaybeOmitted,
                        site,
                        format!("{place} is read other than by `is_omitted` or `take`"),
                    );
                }
                self.never_read(body, site, place);
            }
            Operand::Constant(Constant::GlobalItem(global)) => {
                if self.in_init && self.wants(Rule::InitReadsGlobal) {
                    let name = self
                        .lookup
                        .resolve_global(*global)
                        .map(|g| crate::global_display_name(self.db(), g))
                        .unwrap_or_else(|| format!("<unresolved_global_{}>", global.raw()));
                    self.report(Rule::InitReadsGlobal, site, format!("reads {name}"));
                }
            }
            Operand::Constant(_) => {}
        }
    }

    /// A read of `place`, which reads its base and each local it indexes by:
    /// none is declared `never` ([`Rule::NeverRead`]).
    fn never_read(&mut self, body: &MirFunctionBody, site: Site, place: &Place) {
        if !self.wants(Rule::NeverRead) {
            return;
        }
        for local in place_locals(place) {
            if matches!(body.local(local).ty, RuntimeTy::Never) {
                self.report(
                    Rule::NeverRead,
                    site,
                    format!("{place} reads {local}, declared `never`"),
                );
            }
        }
    }

    fn dispatch_operand(
        &mut self,
        body: &MirFunctionBody,
        site: Site,
        what: &str,
        iface: &TyTemplateInterface,
        method: &str,
        operand: &Operand,
    ) {
        if !self.wants(Rule::DispatchOperand) {
            return;
        }
        match crate::dispatch::decide_dispatch(
            self.lookup,
            &self.params,
            body,
            operand,
            iface,
            method,
        ) {
            Some((ty, decision)) => self.judge_dispatch(
                site,
                &decision,
                &format!(
                    "{what} {method}: dispatch operand {} is declared `{}`",
                    operand_text(operand),
                    self.render(&ty),
                ),
            ),
            None => self.cannot_judge(
                Rule::DispatchOperand,
                site,
                format!(
                    "{what} {method}: dispatch operand {} has no declared type",
                    operand_text(operand)
                ),
            ),
        }
    }

    /// A site when the dispatch decision does not leave it dispatched.
    fn judge_dispatch(
        &mut self,
        site: Site,
        decision: &crate::dispatch::Decision<'_>,
        dispatch: &str,
    ) {
        use crate::dispatch::Decision;
        let becomes = match decision {
            Decision::Stays => return,
            Decision::Direct(resolved) => format!(
                "which names {}",
                crate::function_display_name(self.db(), resolved.func)
            ),
            Decision::Split(arms) => format!("a union split into {} arms", arms.len()),
        };
        self.report(
            Rule::DispatchOperand,
            site,
            format!("{dispatch}, {becomes}"),
        );
    }

    /// An intrinsic's operands against [`crate::IntrinsicOp::signature`]. An
    /// `<omitted>` operand is [`Rule::IntrinsicOmitted`]'s.
    fn intrinsic_signature(
        &mut self,
        body: &MirFunctionBody,
        site: Site,
        op: crate::IntrinsicOp,
        args: &[Operand],
    ) {
        let params = op.signature();
        if args.len() != params.len() {
            self.report(
                Rule::IntrinsicSignature,
                site,
                format!(
                    "intrinsic {op:?} takes {} operands, has {}",
                    params.len(),
                    args.len()
                ),
            );
            return;
        }
        for (param, operand) in params.iter().zip(args) {
            // Every value is an `unknown`, typed or not.
            if is_omitted(operand) || matches!(param.ty, RuntimeTy::Unknown) {
                continue;
            }
            let param_decl = self.lookup.resolve_runtime_ty(&param.ty);
            match crate::dispatch::operand_ty(self.lookup, body.declared(), operand) {
                Some(ty) if self.facts.is_subtype(ty.as_ty(), param_decl.as_ty()) => {}
                Some(ty) => self.report(
                    Rule::IntrinsicSignature,
                    site,
                    format!(
                        "intrinsic {op:?} takes `{}: {}`, {} is `{}`",
                        param.name,
                        self.render(&param_decl),
                        operand_text(operand),
                        self.render(&ty)
                    ),
                ),
                None => self.cannot_judge(
                    Rule::IntrinsicSignature,
                    site,
                    format!(
                        "intrinsic {op:?}: operand `{}` has no declared type",
                        param.name
                    ),
                ),
            }
        }
    }

    /// A direct call's leading type arguments against its callee's frame.
    /// Judged only for a `call` whose callee is a function constant. Not
    /// judged: a call to an I/O function, which passes its type arguments
    /// last; a call through a local (its callee is a value, whose frame
    /// travels with it); the frame a `make_bound_method` writes out; and a
    /// function constant used as a value (`const fn`, `make_generic_function`).
    fn type_arguments(&mut self, site: Site, callee: &Operand, leading: usize) {
        if !self.wants(Rule::TypeArguments) {
            return;
        }
        let (func_id, baked) = match callee {
            Operand::Constant(Constant::Function(func_id)) => (*func_id, 0),
            Operand::Constant(Constant::GenericFunction { func, type_args }) => {
                (*func, type_args.len())
            }
            // An initializer has no frame.
            Operand::Constant(Constant::GlobalInitializer(_)) => {
                if leading != 0 {
                    self.report(
                        Rule::TypeArguments,
                        site,
                        format!("an initializer has no frame, the call passes {leading} leading"),
                    );
                }
                return;
            }
            _ => return,
        };
        let Some(function) = self.lookup.resolve_function_ref(func_id) else {
            return;
        };
        let frame = baml_compiler2_hir_ty::callable::callable_generic_frame(self.db(), function)
            .params
            .len();
        let passed = leading + baked;
        if passed != frame {
            self.report(
                Rule::TypeArguments,
                site,
                format!(
                    "{} has a frame of {frame}, the call passes {passed} leading",
                    self.callee_name(callee)
                ),
            );
        }
    }

    fn never_call(
        &mut self,
        body: &MirFunctionBody,
        site: Site,
        callee: &Operand,
        destination: &Place,
        target: BlockId,
    ) {
        if !self.wants(Rule::NeverCall) {
            return;
        }
        let returns_never = match callee {
            Operand::Constant(
                Constant::Function(func_id) | Constant::GenericFunction { func: func_id, .. },
            ) => self
                .lookup
                .resolve_function_ref(*func_id)
                .is_some_and(|function| crate::dispatch::returns_never(self.db(), function)),
            _ => matches!(
                crate::dispatch::operand_ty(self.lookup, body.declared(), callee),
                Some(DeclRuntimeTy::Function { ret, .. }) if matches!(*ret, DeclRuntimeTy::Never)
            ),
        };
        if returns_never {
            self.never_destination(body, site, &self.callee_name(callee), destination, target);
        }
    }

    /// Whether the method `method` of the interface `iface` is declared to
    /// return `never`.
    fn method_returns_never(&self, iface: &crate::TyTemplateInterface, method: &str) -> bool {
        crate::signature::interface_method(self.lookup, iface, method)
            .is_some_and(|function| crate::dispatch::returns_never(self.db(), function))
    }

    /// A call to `callee`, which returns `never`, writes a local declared
    /// `never` and continues to an `unreachable` block.
    fn never_destination(
        &mut self,
        body: &MirFunctionBody,
        site: Site,
        callee: &str,
        destination: &Place,
        target: BlockId,
    ) {
        let writes_never = matches!(
            destination,
            Place::Local(local) if matches!(body.local(*local).ty, RuntimeTy::Never)
        );
        let continues = !matches!(body.block(target).terminator, Some(Terminator::Unreachable));
        if !writes_never || continues {
            let destination_ty = match destination {
                Place::Local(local) => self.render_bcu(&body.local(*local).ty),
                _ => "a place".to_string(),
            };
            self.report(
                Rule::NeverCall,
                site,
                format!(
                    "{callee} returns `never`; writes {destination}: `{destination_ty}`{}",
                    if continues {
                        format!(", continues to {target}")
                    } else {
                        String::new()
                    }
                ),
            );
        }
    }

    fn callee_name(&self, callee: &Operand) -> String {
        match callee {
            Operand::Constant(
                Constant::Function(func_id) | Constant::GenericFunction { func: func_id, .. },
            ) => self.lookup.func_display_name(*func_id),
            other => operand_text(other),
        }
    }
}

fn is_omitted(operand: &Operand) -> bool {
    matches!(operand, Operand::Constant(Constant::OmittedArg))
}

/// An operand as a reader names it: its place, or the kind of constant.
fn operand_text(operand: &Operand) -> String {
    match operand {
        Operand::Copy(place) | Operand::Move(place) => place.to_string(),
        Operand::Constant(constant) => match constant {
            Constant::Int(value) => format!("const {value}"),
            Constant::Bigint(value) => format!("const {value}n"),
            Constant::Float(value) => format!("const {value}"),
            Constant::String(value) => format!("const {value:?}"),
            Constant::Bool(value) => format!("const {value}"),
            Constant::Null => "const null".to_string(),
            Constant::OmittedArg => "<omitted>".to_string(),
            Constant::Function(_) | Constant::GenericFunction { .. } => "a function".to_string(),
            Constant::GlobalItem(_) => "a global".to_string(),
            Constant::GlobalInitializer(_) => "an initializer".to_string(),
            Constant::EnumVariant { .. } => "an enum variant".to_string(),
        },
    }
}

/// Every local a use of `place` reads: the one it is rooted at, and each one
/// it indexes by.
fn place_locals(place: &Place) -> Vec<Local> {
    let mut locals = Vec::new();
    let mut at = place;
    loop {
        match at {
            Place::Local(local) => locals.push(*local),
            Place::Deref(cell) => locals.extend(cell.local()),
            Place::Capture(_) => {}
            Place::Field { base, .. } => {
                at = base;
                continue;
            }
            Place::Index { base, index, .. } => {
                locals.push(*index);
                at = base;
                continue;
            }
        }
        return locals;
    }
}

/// Every operand a statement reads.
fn for_each_statement_operand<'o>(statement: &'o StatementKind, f: &mut impl FnMut(&'o Operand)) {
    match statement {
        StatementKind::Assign { value, .. } => match value {
            Rvalue::Use(operand)
            | Rvalue::Narrow(operand)
            | Rvalue::Widen(operand)
            | Rvalue::UnaryOp { operand, .. }
            | Rvalue::Convert { operand, .. }
            | Rvalue::IsType { operand, .. }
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
            }
            | Rvalue::MakeGenericFunctionFromValue { value: operand, .. } => f(operand),
            Rvalue::BinaryOp { left, right, .. } => {
                f(left);
                f(right);
            }
            Rvalue::ConcatStrings(operands)
            | Rvalue::Array(_, operands)
            | Rvalue::Aggregate {
                fields: operands, ..
            }
            | Rvalue::MakeClosure {
                captures: operands, ..
            }
            | Rvalue::MakeVirtualFunction {
                type_args: operands,
                ..
            } => operands.iter().for_each(f),
            Rvalue::Map(_, _, entries) => {
                for (key, value) in entries {
                    f(key);
                    f(value);
                }
            }
            Rvalue::Heap { args, .. } => {
                args.iter().for_each(f);
            }
            Rvalue::TraceHookSettings { .. }
            | Rvalue::Uint8Array(_)
            | Rvalue::Discriminant(_)
            | Rvalue::TypeTag(_)
            | Rvalue::Len(_)
            | Rvalue::IsOmitted(_)
            | Rvalue::Take(_)
            | Rvalue::MakeGenericFunction { .. }
            | Rvalue::LoadType { .. }
            | Rvalue::CurrentPackage => {}
        },
        StatementKind::Intrinsic { args, .. } => args.iter().for_each(f),
        StatementKind::VirtualFieldStore {
            receiver, value, ..
        } => {
            f(receiver);
            f(value);
        }
        StatementKind::StoreGlobal { value, .. } => f(value),
        StatementKind::Drop(_) | StatementKind::FreshCell { .. } | StatementKind::Nop => {}
    }
}

/// Every operand a terminator reads, apart from a call's arguments.
fn for_each_terminator_operand<'o>(terminator: &'o Terminator, f: &mut impl FnMut(&'o Operand)) {
    match terminator {
        Terminator::Call { callee, .. } | Terminator::CallValue { callee, .. } => f(callee),
        Terminator::Branch {
            condition: operand, ..
        }
        | Terminator::NarrowBind {
            source: operand, ..
        }
        | Terminator::Switch {
            discriminant: operand,
            ..
        }
        | Terminator::Spawn { plan: operand, .. }
        | Terminator::Throw { value: operand } => f(operand),
        Terminator::Rethrow { value, context } => {
            f(value);
            f(context);
        }
        Terminator::HeapCall {
            type_args, args, ..
        } => {
            type_args.iter().for_each(&mut *f);
            args.iter().for_each(f);
        }
        Terminator::VirtualCall { .. }
        | Terminator::Goto { .. }
        | Terminator::Return
        | Terminator::Unreachable
        | Terminator::Await { .. } => {}
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use baml_base::{FileId, SourceFile, SourceRoot, SourceRootKind, SourceRootTable};
    use baml_compiler2_hir::{item_data::file_lets, loc::DeclRef};
    use salsa::Setter;

    use super::*;
    use crate::{BasicBlock, LocalDecl, Statement};

    /// A database for the bodies these tests build. Its root table is empty
    /// until `db_with` fills it; the default one serves bodies that name no
    /// package. Shared with `intrinsic_tests`.
    #[salsa::db]
    #[derive(Clone)]
    pub(crate) struct TestDb {
        storage: salsa::Storage<Self>,
        roots: Option<SourceRootTable>,
    }

    impl Default for TestDb {
        fn default() -> Self {
            let mut db = Self {
                storage: salsa::Storage::default(),
                roots: None,
            };
            db.roots = Some(SourceRootTable::new(&db, Vec::new()));
            db
        }
    }

    #[salsa::db]
    impl salsa::Database for TestDb {}

    #[salsa::db]
    impl baml_compiler2_hir::Db for TestDb {
        fn source_roots(&self) -> SourceRootTable {
            self.roots.expect("table present from construction")
        }
    }

    #[salsa::db]
    impl crate::Db for TestDb {}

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

    fn block(id: usize, statements: Vec<Statement>, terminator: Terminator) -> BasicBlock {
        let mut block = BasicBlock::new(BlockId(id));
        block.statements = statements;
        block.terminator = Some(terminator);
        block
    }

    /// `() -> never`, the type of the callee local `_1`.
    fn never_function() -> RuntimeTy {
        RuntimeTy::Function {
            params: Box::new([]),
            ret: Box::new(RuntimeTy::Never),
            throws: Box::new(RuntimeTy::Never),
        }
    }

    /// `_1 = make_closure lambda[0]()` and `_destination = call copy _1() ->
    /// [bb1]`, then `bb1` ends in `then`.
    fn calls_never(destination: usize, then: Terminator) -> Vec<BasicBlock> {
        vec![
            block(
                0,
                vec![Statement {
                    kind: StatementKind::Assign {
                        destination: Place::Local(Local(1)),
                        value: Rvalue::MakeClosure {
                            lambda_idx: 0,
                            captures: Vec::new(),
                            type_arg_templates: Vec::new(),
                        },
                    },
                    span: None,
                }],
                Terminator::CallValue {
                    has_trace: false,
                    layout: baml_type::CallLayout::default(),
                    callee: Operand::copy_local(Local(1)),
                    args: Vec::new(),
                    destination: Place::Local(Local(destination)),
                    target: BlockId(1),
                    unwind: None,
                },
            ),
            block(1, Vec::new(), then),
        ]
    }

    /// Minimal [`BcuLookup`] for unit tests that construct synthetic MIR bodies.
    pub(crate) struct TestLookup<'db> {
        pub(super) db: &'db TestDb,
        pub(super) root: SourceRoot,
        pub(super) funcs: Vec<ResolvedFunc<'db>>,
        pub(super) globals: Vec<baml_compiler2_hir_ty::extern_loc::GlobalRef<'db>>,
        pub(super) types: Vec<DeclName>,
    }

    impl<'db> TestLookup<'db> {
        pub(crate) fn new(db: &'db TestDb, root: SourceRoot) -> Self {
            Self {
                db,
                root,
                funcs: vec![ResolvedFunc::PackageInit(root)],
                globals: Vec::new(),
                types: Vec::new(),
            }
        }

        #[expect(clippy::unused_self)]
        pub(super) fn init_callee(&self) -> InlineCallee {
            InlineCallee::Func(crate::FuncId::new(0))
        }

        pub(super) fn push_func(&mut self, func: ResolvedFunc<'db>) -> crate::FuncId {
            let id = crate::FuncId::new(u32::try_from(self.funcs.len()).unwrap());
            self.funcs.push(func);
            id
        }

        pub(super) fn push_global(
            &mut self,
            global: baml_compiler2_hir_ty::extern_loc::GlobalRef<'db>,
        ) -> crate::GlobalId {
            let id = crate::GlobalId::new(u32::try_from(self.globals.len()).unwrap());
            self.globals.push(global);
            id
        }

        pub(super) fn push_type(&mut self, decl: DeclName) -> crate::TypeDefId {
            let id = crate::TypeDefId::new(u32::try_from(self.types.len()).unwrap());
            self.types.push(decl);
            id
        }
    }

    impl<'db> BcuLookup<'db> for TestLookup<'db> {
        fn db(&self) -> &'db dyn crate::Db {
            self.db
        }

        fn root(&self) -> SourceRoot {
            self.root
        }

        fn resolve_type_def(&self, id: crate::TypeDefId) -> Option<DeclName> {
            self.types.get(id.as_usize()).cloned()
        }

        fn find_type_def(&self, decl: &DeclName) -> Option<crate::TypeDefId> {
            self.types
                .iter()
                .position(|d| d == decl)
                .map(|idx| crate::TypeDefId::new(u32::try_from(idx).unwrap()))
        }

        fn resolve_global_name(&self, id: crate::GlobalId) -> Option<DeclName> {
            match self.globals.get(id.as_usize())? {
                DeclRef::Source(binding) => {
                    let pkg = baml_compiler2_hir::file_package::file_package(
                        self.db,
                        binding.file(self.db),
                    );
                    let data = baml_compiler2_hir::item_data::let_data(self.db, *binding);
                    Some(DeclName::in_root(
                        pkg.root,
                        pkg.namespace_path,
                        data.name.clone(),
                    ))
                }
                DeclRef::External(ext) => Some(ext.head(self.db).clone()),
            }
        }

        fn resolve_global(
            &self,
            id: crate::GlobalId,
        ) -> Option<baml_compiler2_hir_ty::extern_loc::GlobalRef<'db>> {
            self.globals.get(id.as_usize()).copied()
        }

        fn resolve_func(&self, id: crate::FuncId) -> Option<ResolvedFunc<'db>> {
            self.funcs.get(id.as_usize()).copied()
        }

        fn resolve_file(&self, _file: crate::BcuFileId) -> Option<SourceFile> {
            None
        }

        fn resolve_span(&self, _span: crate::BcuSpan) -> Option<baml_base::Span> {
            None
        }
    }

    pub(crate) fn test_root(db: &TestDb) -> SourceRoot {
        SourceRoot::new(
            db,
            SourceRootKind::Workspace,
            None,
            Vec::new(),
            None,
            Vec::new(),
        )
    }

    /// `body` as a function the verifier checks.
    pub(crate) fn as_function(body: &MirFunctionBody) -> MirFunction {
        MirFunction {
            arity: 0,
            span: None,
            kind: MirFunctionKind::Bytecode(body.clone()),
            lambdas: Vec::new(),
            synthetic: None,
            scoped_type_params: Vec::new(),
            layout: baml_type::CallLayout::default(),
            signature: None,
            origin: crate::FunctionOrigin::default(),
            body_meta: None,
            trace_passthrough: false,
            has_trace_hook: false,
            inline_scopes: Vec::new(),
        }
    }

    /// The sites of `rule` in `body`, and whether the verifier rejects it
    /// for breaking `rule`.
    fn judge(body: &MirFunctionBody, rule: Rule) -> (usize, bool) {
        judge_function(&as_function(body), rule)
    }

    /// [`judge`] for a whole function.
    pub(crate) fn judge_function(function: &MirFunction, rule: Rule) -> (usize, bool) {
        let db = TestDb::default();
        let root = test_root(&db);
        let lookup = TestLookup::new(&db, root);
        let callee = lookup.init_callee();
        let subject = Subject::Function {
            callee: &callee,
            function,
        };
        let sites = count_violations(&lookup, subject)
            .violations
            .iter()
            .filter(|violation| violation.rule == rule)
            .count();
        let rejected = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::verify(&lookup, subject);
        })) {
            Ok(()) => false,
            Err(panic) => {
                let message = panic.downcast_ref::<String>().map_or("", String::as_str);
                if !message.starts_with(rule.statement()) {
                    // Rejected for another rule, or not a rejection at all.
                    std::panic::resume_unwind(panic);
                }
                true
            }
        };
        (sites, rejected)
    }

    #[test]
    fn a_never_call_that_writes_another_type_and_returns_is_rejected() {
        // `_0: int = call copy _1()` where `_1: () -> never`, continuing to
        // `return`: the shape lowering gave `exit()` as the value of an
        // `int` function.
        let wrong = MirFunctionBody {
            blocks: calls_never(0, Terminator::Return),
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![local(RuntimeTy::Int), local(never_function())],
        };
        assert_eq!(judge(&wrong, Rule::NeverCall), (1, true));

        let right = MirFunctionBody {
            blocks: calls_never(2, Terminator::Unreachable),
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![
                local(RuntimeTy::Int),
                local(never_function()),
                local(RuntimeTy::Never),
            ],
        };
        assert_eq!(judge(&right, Rule::NeverCall), (0, false));
        let db = TestDb::default();
        let root = test_root(&db);
        let lookup = TestLookup::new(&db, root);
        let callee = lookup.init_callee();
        let function = as_function(&right);
        let subject = Subject::Function {
            callee: &callee,
            function: &function,
        };
        assert!(
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                crate::verify(&lookup, subject);
            }))
            .is_ok()
        );
    }

    #[test]
    fn a_read_of_a_never_local_is_rejected() {
        // The call is right, but its `never` result is then copied out.
        let mut blocks = calls_never(2, Terminator::Unreachable);
        blocks[1] = block(
            1,
            vec![Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::Use(Operand::copy_local(Local(2))),
                },
                span: None,
            }],
            Terminator::Unreachable,
        );
        let body = MirFunctionBody {
            blocks,
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![
                local(RuntimeTy::Int),
                local(never_function()),
                local(RuntimeTy::Never),
            ],
        };
        assert_eq!(judge(&body, Rule::NeverRead), (1, true));
    }

    /// `_1 = make_closure lambda[0]()` and `_0 = call_value copy _1(args)` in
    /// slots `layout`, then `return`.
    fn calls_value(layout: baml_type::CallLayout, args: Vec<Operand>) -> MirFunctionBody {
        MirFunctionBody {
            blocks: vec![
                block(
                    0,
                    vec![Statement {
                        kind: StatementKind::Assign {
                            destination: Place::Local(Local(1)),
                            value: Rvalue::MakeClosure {
                                lambda_idx: 0,
                                captures: Vec::new(),
                                type_arg_templates: Vec::new(),
                            },
                        },
                        span: None,
                    }],
                    Terminator::CallValue {
                        has_trace: false,
                        layout,
                        callee: Operand::copy_local(Local(1)),
                        args,
                        destination: Place::Local(Local(0)),
                        target: BlockId(1),
                        unwind: None,
                    },
                ),
                block(1, Vec::new(), Terminator::Return),
            ],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![
                local(RuntimeTy::Int),
                local(RuntimeTy::Function {
                    params: Box::new([]),
                    ret: Box::new(RuntimeTy::Int),
                    throws: Box::new(RuntimeTy::Never),
                }),
            ],
        }
    }

    fn named(name: &str) -> baml_type::CallLayout {
        baml_type::CallLayout(vec![Some(baml_type::Name::new(name))])
    }

    const OMITTED: Operand = Operand::Constant(Constant::OmittedArg);

    #[test]
    fn an_omitted_argument_outside_a_defaulted_slot_is_rejected() {
        let required = calls_value(baml_type::CallLayout::positional(1), vec![OMITTED]);
        assert_eq!(
            judge(&required, Rule::OmittedOutsideCallArgument),
            (1, true)
        );
        let defaulted = calls_value(named("b"), vec![OMITTED]);
        assert_eq!(
            judge(&defaulted, Rule::OmittedOutsideCallArgument),
            (0, false)
        );
        let mut stored = calls_value(named("b"), vec![OMITTED]);
        stored.blocks[1].statements.push(Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(0)),
                value: Rvalue::Use(OMITTED),
            },
            span: None,
        });
        assert_eq!(judge(&stored, Rule::OmittedOutsideCallArgument), (1, true));
    }

    #[test]
    fn a_compare_against_omitted_is_rejected() {
        let mut body = calls_value(named("b"), vec![OMITTED]);
        body.locals.push(local(RuntimeTy::Bool));
        body.blocks[1].statements.push(Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(2)),
                value: Rvalue::BinaryOp {
                    op: crate::BinOp::Eq,
                    kind: OperandKind::Int,
                    left: Operand::copy_local(Local(0)),
                    right: OMITTED,
                },
            },
            span: None,
        });
        assert_eq!(judge(&body, Rule::OmittedCompare), (1, true));
    }

    /// `calls_value`'s body with `_2: bool`, and `_destination = value` in
    /// `bb1`.
    fn with_operator(value: Rvalue, destination: usize) -> MirFunctionBody {
        let mut body = calls_value(named("b"), vec![Operand::Constant(Constant::Int(1))]);
        body.locals.push(local(RuntimeTy::Bool));
        body.blocks[1].statements.push(Statement {
            kind: StatementKind::Assign {
                destination: Place::Local(Local(destination)),
                value,
            },
            span: None,
        });
        body
    }

    #[test]
    fn a_typed_operator_off_its_kind_is_rejected() {
        let int_add = |left, destination| {
            with_operator(
                Rvalue::BinaryOp {
                    op: crate::BinOp::Add,
                    kind: OperandKind::Int,
                    left,
                    right: Operand::Constant(Constant::Int(1)),
                },
                destination,
            )
        };
        // `_0: int = int_add copy _0, const 1_i64` is the instruction.
        assert_eq!(
            judge(
                &int_add(Operand::copy_local(Local(0)), 0),
                Rule::OperandKind
            ),
            (0, false)
        );
        // An operand of another kind: a `float`.
        assert_eq!(
            judge(
                &int_add(Operand::Constant(Constant::Float(1.5)), 0),
                Rule::OperandKind
            ),
            (1, true)
        );
        // A destination not declared the result: `_2` is a `bool`.
        assert_eq!(
            judge(
                &int_add(Operand::copy_local(Local(0)), 2),
                Rule::OperandKind
            ),
            (1, true)
        );
        // A pair the table has no instruction for: `bool_add`.
        let bool_add = with_operator(
            Rvalue::BinaryOp {
                op: crate::BinOp::Add,
                kind: OperandKind::Bool,
                left: Operand::Constant(Constant::Bool(true)),
                right: Operand::Constant(Constant::Bool(true)),
            },
            2,
        );
        assert_eq!(judge(&bool_add, Rule::OperandKind), (1, true));
        // A conversion the table has no instruction for: `float_to_int`.
        let float_to_int = with_operator(
            Rvalue::Convert {
                from: OperandKind::Float,
                to: OperandKind::Int,
                operand: Operand::Constant(Constant::Float(1.5)),
            },
            0,
        );
        assert_eq!(judge(&float_to_int, Rule::OperandKind), (1, true));
        // `bool_not` on an `int`.
        let not_int = with_operator(
            Rvalue::UnaryOp {
                op: crate::UnaryOp::Not,
                operand: Operand::copy_local(Local(0)),
            },
            2,
        );
        assert_eq!(judge(&not_int, Rule::OperandKind), (1, true));
        // `concat` joins strings into a `string`: into `_3: string` it is
        // the instruction, into `_2: bool` it is not.
        let concat = |destination| {
            let mut body = with_operator(
                Rvalue::ConcatStrings(vec![
                    Operand::Constant(Constant::String("a".into())),
                    Operand::Constant(Constant::String("b".into())),
                    Operand::Constant(Constant::String("c".into())),
                ]),
                destination,
            );
            body.locals.push(local(RuntimeTy::String));
            body
        };
        assert_eq!(judge(&concat(3), Rule::OperandKind), (0, false));
        assert_eq!(judge(&concat(2), Rule::OperandKind), (1, true));
    }

    #[test]
    fn a_call_off_its_layout_is_rejected() {
        let int = Operand::Constant(Constant::Int(1));
        let short = calls_value(named("b"), Vec::new());
        assert_eq!(judge(&short, Rule::CallLayout), (1, true));
        let long = calls_value(named("b"), vec![int.clone(), int.clone()]);
        assert_eq!(judge(&long, Rule::CallLayout), (1, true));
        let right = calls_value(named("b"), vec![int]);
        assert_eq!(judge(&right, Rule::CallLayout), (0, false));
    }

    #[test]
    fn a_maybe_omitted_local_that_is_no_parameter_is_rejected() {
        // An initializer has no parameters: a flagged local in it breaks the
        // rule, and so does each write and each read of it as a value.
        let mut body = calls_value(named("b"), vec![OMITTED]);
        body.locals.push(LocalDecl {
            maybe_omitted: true,
            ..local(RuntimeTy::Int)
        });
        assert_eq!(judge(&body, Rule::MaybeOmitted), (1, true));
        body.blocks[1].statements.extend([
            Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(Local(2)),
                    value: Rvalue::Use(Operand::Constant(Constant::Int(1))),
                },
                span: None,
            },
            Statement {
                kind: StatementKind::Assign {
                    destination: Place::Local(Local(0)),
                    value: Rvalue::Use(Operand::copy_local(Local(2))),
                },
                span: None,
            },
        ]);
        assert_eq!(judge(&body, Rule::MaybeOmitted), (3, true));
    }

    /// A database holding one workspace file with `source`, and that file.
    fn db_with(source: &str) -> (TestDb, SourceFile) {
        let mut db = TestDb {
            storage: salsa::Storage::default(),
            roots: None,
        };
        let workspace = SourceRoot::new(
            &db,
            SourceRootKind::Workspace,
            None,
            Vec::new(),
            None,
            Vec::new(),
        );
        db.roots = Some(SourceRootTable::new(&db, vec![workspace]));
        let file = SourceFile::new(
            &db,
            source.to_string(),
            baml_base::SourcePath::new("test.baml").unwrap(),
            FileId::new(0),
            workspace,
        );
        workspace.set_files(&mut db).to(vec![file]);
        (db, file)
    }

    fn function(locals: Vec<LocalDecl>, statements: Vec<StatementKind>) -> MirFunction {
        let mut block = BasicBlock::new(BlockId(0));
        block.statements = statements
            .into_iter()
            .map(|kind| Statement { kind, span: None })
            .collect();
        block.terminator = Some(Terminator::Return);
        MirFunction {
            arity: 0,
            span: None,
            kind: MirFunctionKind::Bytecode(MirFunctionBody {
                blocks: vec![block],
                entry: BlockId(0),
                captures: Vec::new(),
                locals,
            }),
            lambdas: Vec::new(),
            synthetic: None,
            scoped_type_params: Vec::new(),
            layout: baml_type::CallLayout::default(),
            signature: None,
            origin: crate::FunctionOrigin::default(),
            body_meta: None,
            trace_passthrough: false,
            has_trace_hook: false,
            inline_scopes: Vec::new(),
        }
    }

    fn assign(local: usize, operand: Operand) -> StatementKind {
        StatementKind::Assign {
            destination: Place::Local(Local(local)),
            value: Rvalue::Use(operand),
        }
    }

    /// The panic message the verifier stops with on `function`.
    fn rejection(lookup: &TestLookup<'_>, callee: &InlineCallee, function: &MirFunction) -> String {
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            crate::verify(lookup, crate::Subject::Function { callee, function });
        }))
        .expect_err("the verifier rejects the body");
        panic.downcast_ref::<String>().cloned().unwrap_or_default()
    }

    #[test]
    fn an_initializer_returning_another_type_than_its_global_is_rejected() {
        let (db, file) = db_with("const G = 1;\n");
        let binding = file_lets(&db, file)[0];
        let mut lookup = TestLookup::new(&db, file.source_root(&db));
        let init_id = lookup.push_func(ResolvedFunc::GlobalInit(DeclRef::Source(binding)));
        // `_0` is declared `string`; the global's value type is `int`.
        let initializer = function(
            vec![local(RuntimeTy::String)],
            vec![assign(0, Operand::Constant(Constant::String("x".into())))],
        );
        let message = rejection(&lookup, &InlineCallee::Func(init_id), &initializer);
        assert!(
            message
                .contains("a global initializer whose return place is not the global's value type"),
            "{message}"
        );
    }

    #[test]
    fn an_initializer_called_outside_init_is_rejected() {
        let (db, file) = db_with("const G = 1;\n");
        let binding = file_lets(&db, file)[0];
        let mut lookup = TestLookup::new(&db, file.source_root(&db));
        let init_id = lookup.push_func(ResolvedFunc::GlobalInit(DeclRef::Source(binding)));
        let mut caller = function(vec![local(RuntimeTy::Int)], Vec::new());
        let MirFunctionKind::Bytecode(body) = &mut caller.kind else {
            unreachable!("built with a body")
        };
        body.blocks[0].terminator = Some(Terminator::Call {
            has_trace: false,
            callee: Operand::Constant(Constant::GlobalInitializer(init_id)),
            args: Vec::new(),
            ntypeargs: 0,
            destination: Place::Local(Local(0)),
            target: BlockId(1),
            unwind: None,
        });
        body.blocks.push(block(1, Vec::new(), Terminator::Return));
        let message = rejection(&lookup, &InlineCallee::Func(init_id), &caller);
        assert!(
            message.contains("a call of an initializer outside a `$init`"),
            "{message}"
        );
    }

    #[test]
    fn a_global_store_outside_init_is_rejected() {
        let (db, file) = db_with("const G = 1;\n");
        let binding = file_lets(&db, file)[0];
        let mut lookup = TestLookup::new(&db, file.source_root(&db));
        let init_id = lookup.push_func(ResolvedFunc::GlobalInit(DeclRef::Source(binding)));
        let global_id = lookup.push_global(DeclRef::Source(binding));
        let initializer = function(
            vec![local(RuntimeTy::Int)],
            vec![
                assign(0, Operand::Constant(Constant::Int(1))),
                StatementKind::StoreGlobal {
                    global: global_id,
                    value: Operand::Copy(Place::Local(Local(0))),
                },
            ],
        );
        let message = rejection(&lookup, &InlineCallee::Func(init_id), &initializer);
        assert!(
            message.contains("a `store_global` outside a package's `$init`"),
            "{message}"
        );
    }

    #[test]
    fn a_global_read_in_init_is_rejected() {
        let (db, file) = db_with("const G = 1;\n");
        let binding = file_lets(&db, file)[0];
        let mut lookup = TestLookup::new(&db, file.source_root(&db));
        let global_id = lookup.push_global(DeclRef::Source(binding));
        let init = function(
            vec![local(RuntimeTy::Null), local(RuntimeTy::Int)],
            vec![
                assign(1, Operand::Constant(Constant::GlobalItem(global_id))),
                StatementKind::StoreGlobal {
                    global: global_id,
                    value: Operand::Move(Place::Local(Local(1))),
                },
                assign(0, Operand::Constant(Constant::Null)),
            ],
        );
        let message = rejection(&lookup, &lookup.init_callee(), &init);
        assert!(
            message.contains("a read of a global in a package's `$init`"),
            "{message}"
        );
    }

    #[test]
    fn a_made_up_unknown_temporary_is_rejected() {
        // `bb0` throws into the pad `bb1 [landing _1, _2]`, which rethrows:
        // the shape of a `defer` pad. `_3` is a temporary declared `unknown`.
        let rethrow = Terminator::Rethrow {
            value: Operand::copy_local(Local(1)),
            context: Operand::copy_local(Local(2)),
        };
        let blocks = |reads_error: bool| {
            let mut pad = block(1, Vec::new(), rethrow.clone());
            if reads_error {
                pad.statements.push(Statement {
                    kind: StatementKind::Assign {
                        destination: Place::Local(Local(0)),
                        value: Rvalue::Use(Operand::copy_local(Local(1))),
                    },
                    span: None,
                });
            }
            pad.landing = Some(crate::Landing {
                error_local: Local(1),
                context_local: Local(2),
            });
            let mut entry = block(
                0,
                Vec::new(),
                Terminator::Throw {
                    value: Operand::Constant(Constant::Null),
                },
            );
            entry.unwind = Some(BlockId(1));
            vec![entry, pad]
        };
        let body = |checked: bool, reads_error: bool| MirFunctionBody {
            blocks: blocks(reads_error),
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![
                local(RuntimeTy::Unknown),
                local(RuntimeTy::Unknown),
                local(RuntimeTy::Null),
                LocalDecl {
                    checked_unknown: checked,
                    ..local(RuntimeTy::Unknown)
                },
            ],
        };
        // A pad's error local that only `rethrow` reads is the one exception.
        assert_eq!(
            judge(&body(false, false), Rule::UnknownTemporary),
            (1, true)
        );
        assert_eq!(
            judge(&body(true, false), Rule::UnknownTemporary),
            (0, false)
        );
        assert_eq!(judge(&body(true, true), Rule::UnknownTemporary), (1, true));
    }

    #[test]
    fn a_union_with_an_unknown_member_is_rejected() {
        let body = |ty: RuntimeTy| MirFunctionBody {
            blocks: vec![block(0, Vec::new(), Terminator::Unreachable)],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![local(ty)],
        };
        let unknown_or_null = RuntimeTy::Union(Box::new([RuntimeTy::Unknown, RuntimeTy::Null]));
        assert_eq!(
            judge(&body(unknown_or_null.clone()), Rule::UnknownMember),
            (1, true)
        );
        // Inside another type too.
        assert_eq!(
            judge(
                &body(RuntimeTy::List(Box::new(unknown_or_null))),
                Rule::UnknownMember
            ),
            (1, true)
        );
        let int_or_null = RuntimeTy::Union(Box::new([RuntimeTy::Int, RuntimeTy::Null]));
        assert_eq!(judge(&body(int_or_null), Rule::UnknownMember), (0, false));
        assert_eq!(
            judge(&body(RuntimeTy::Unknown), Rule::UnknownMember),
            (0, false)
        );
    }

    /// `_1: from`, `_2: to`, and `_2 = value` where `value` reads `_1`,
    /// which holds a value of its type first.
    fn moves(from: RuntimeTy, to: RuntimeTy, value: Rvalue) -> MirFunctionBody {
        let initial = match from {
            RuntimeTy::Int => Rvalue::Use(Operand::Constant(Constant::Int(1))),
            RuntimeTy::Null => Rvalue::Use(Operand::Constant(Constant::Null)),
            _ => Rvalue::Widen(Operand::Constant(Constant::Int(1))),
        };
        MirFunctionBody {
            blocks: vec![block(
                0,
                vec![
                    Statement {
                        kind: StatementKind::Assign {
                            destination: Place::Local(Local(1)),
                            value: initial,
                        },
                        span: None,
                    },
                    Statement {
                        kind: StatementKind::Assign {
                            destination: Place::Local(Local(2)),
                            value,
                        },
                        span: None,
                    },
                ],
                Terminator::Unreachable,
            )],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![local(RuntimeTy::Null), local(from), local(to)],
        }
    }

    #[test]
    fn a_closure_capturing_a_cell_of_another_type_is_rejected() {
        let db = TestDb::default();
        let root = test_root(&db);
        let lookup = TestLookup::new(&db, root);
        let callee = lookup.init_callee();
        // `_1 = make_closure lambda[0](copy capture[0])` in a body whose
        // capture 0 holds an `int`, the lambda's body declaring its capture
        // `declared`.
        let judge_capture = |declared: RuntimeTy| {
            let body = MirFunctionBody {
                blocks: vec![block(
                    0,
                    vec![Statement {
                        kind: StatementKind::Assign {
                            destination: Place::Local(Local(1)),
                            value: Rvalue::MakeClosure {
                                lambda_idx: 0,
                                captures: vec![Operand::Copy(Place::Capture(0))],
                                type_arg_templates: Vec::new(),
                            },
                        },
                        span: None,
                    }],
                    Terminator::Unreachable,
                )],
                entry: BlockId(0),
                captures: vec![Some(RuntimeTy::Int)],
                locals: vec![local(RuntimeTy::Null), local(never_function())],
            };
            let mut function = as_function(&body);
            let mut lambda = as_function(&body);
            let MirFunctionKind::Bytecode(lambda_body) = &mut lambda.kind else {
                unreachable!("built with a body")
            };
            lambda_body.captures = vec![Some(declared)];
            function.lambdas = vec![lambda];
            let subject = Subject::Function {
                callee: &callee,
                function: &function,
            };
            let sites = count_violations(&lookup, subject)
                .violations
                .iter()
                .filter(|violation| violation.rule == Rule::RetypingCopy)
                .count();
            let rejected = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                crate::verify(&lookup, subject);
            }))
            .err()
            .is_some_and(|panic| {
                let message = panic.downcast_ref::<String>().map_or("", String::as_str);
                message.starts_with(Rule::RetypingCopy.statement())
            });
            (sites, rejected)
        };
        assert_eq!(judge_capture(RuntimeTy::Int), (0, false));
        assert_eq!(
            judge_capture(RuntimeTy::String),
            (1, Rule::RetypingCopy.is_asserted())
        );
    }

    #[test]
    fn a_write_into_a_capture_is_judged_at_the_captured_type() {
        let int_or_null = RuntimeTy::Union(Box::new([RuntimeTy::Int, RuntimeTy::Null]));
        // `*capture[0] = <value> _1` with `_1: int` and the captured binding
        // declared `int | null`.
        let into_capture = |value: Rvalue| {
            let mut body = moves(RuntimeTy::Int, RuntimeTy::Int, value);
            let StatementKind::Assign { destination, .. } = &mut body.blocks[0].statements[1].kind
            else {
                unreachable!("the second statement is the move")
            };
            *destination = Place::Deref(crate::CellId::Capture(0));
            body.captures = vec![Some(int_or_null.clone())];
            body
        };
        let read = || Operand::Copy(Place::Local(Local(1)));
        assert_eq!(
            judge(&into_capture(Rvalue::Use(read())), Rule::RetypingCopy),
            (1, Rule::RetypingCopy.is_asserted())
        );
        assert_eq!(
            judge(&into_capture(Rvalue::Widen(read())), Rule::RetypingCopy),
            (0, false)
        );
    }

    #[test]
    fn a_copy_that_changes_type_is_rejected() {
        let int_or_null = RuntimeTy::Union(Box::new([RuntimeTy::Int, RuntimeTy::Null]));
        let read = || Operand::Copy(Place::Local(Local(1)));
        // A copy keeps its type; a change of type says which way it goes.
        assert_eq!(
            judge(
                &moves(RuntimeTy::Int, int_or_null.clone(), Rvalue::Use(read())),
                Rule::RetypingCopy
            ),
            (1, Rule::RetypingCopy.is_asserted())
        );
        assert_eq!(
            judge(
                &moves(RuntimeTy::Int, int_or_null.clone(), Rvalue::Widen(read())),
                Rule::RetypingCopy
            ),
            (0, false)
        );
        assert_eq!(
            judge(
                &moves(int_or_null.clone(), RuntimeTy::Int, Rvalue::Narrow(read())),
                Rule::RetypingCopy
            ),
            (0, false)
        );
        // The wrong way round, or between one type.
        assert_eq!(
            judge(
                &moves(RuntimeTy::Int, int_or_null.clone(), Rvalue::Narrow(read())),
                Rule::RetypingCopy
            ),
            (1, Rule::RetypingCopy.is_asserted())
        );
        assert_eq!(
            judge(
                &moves(int_or_null, RuntimeTy::Int, Rvalue::Widen(read())),
                Rule::RetypingCopy
            ),
            (1, Rule::RetypingCopy.is_asserted())
        );
        assert_eq!(
            judge(
                &moves(RuntimeTy::Int, RuntimeTy::Int, Rvalue::Widen(read())),
                Rule::RetypingCopy
            ),
            (1, Rule::RetypingCopy.is_asserted())
        );
        // Neither type the other's subtype: no single change states it.
        assert_eq!(
            judge(
                &moves(RuntimeTy::Int, RuntimeTy::String, Rvalue::Narrow(read())),
                Rule::UntestedNarrow
            ),
            (1, true)
        );
    }

    #[test]
    fn a_constant_of_another_kind_is_widened() {
        let int_or_null = RuntimeTy::Union(Box::new([RuntimeTy::Int, RuntimeTy::Null]));
        let constant = || Operand::Constant(Constant::Int(3));
        // `null` is in `_1` first; `_2` gets the constant.
        let literal = RuntimeTy::Literal(Literal::Int(3), baml_type::Freshness::Regular);
        assert_eq!(
            judge(
                &moves(RuntimeTy::Null, literal, Rvalue::Use(constant())),
                Rule::RetypingCopy
            ),
            (0, false)
        );
        assert_eq!(
            judge(
                &moves(
                    RuntimeTy::Null,
                    int_or_null.clone(),
                    Rvalue::Use(constant())
                ),
                Rule::RetypingCopy
            ),
            (1, Rule::RetypingCopy.is_asserted())
        );
        assert_eq!(
            judge(
                &moves(RuntimeTy::Null, int_or_null, Rvalue::Widen(constant())),
                Rule::RetypingCopy
            ),
            (0, false)
        );
        assert_eq!(
            judge(
                &moves(RuntimeTy::Null, RuntimeTy::Int, Rvalue::Widen(constant())),
                Rule::RetypingCopy
            ),
            (1, Rule::RetypingCopy.is_asserted())
        );
    }

    #[test]
    fn a_constant_is_the_one_value_of_its_literal_type() {
        let literal = |value: Literal| RuntimeTy::Literal(value, baml_type::Freshness::Regular);
        let uses = |to: RuntimeTy, constant: Constant| {
            judge(
                &moves(
                    RuntimeTy::Null,
                    to,
                    Rvalue::Use(Operand::Constant(constant)),
                ),
                Rule::RetypingCopy,
            )
        };
        let broken = (1, Rule::RetypingCopy.is_asserted());
        for (ty, own, other) in [
            (literal(Literal::Int(3)), Constant::Int(3), Constant::Int(4)),
            (
                literal(Literal::Bigint(3.into())),
                Constant::Bigint(3.into()),
                Constant::Bigint(4.into()),
            ),
            (
                literal(Literal::Float("2.50".to_owned())),
                Constant::Float(2.5),
                Constant::Float(2.0),
            ),
            (
                literal(Literal::String("a".to_owned())),
                Constant::String("a".to_owned()),
                Constant::String("b".to_owned()),
            ),
            (
                literal(Literal::Bool(true)),
                Constant::Bool(true),
                Constant::Bool(false),
            ),
        ] {
            assert_eq!(uses(ty.clone(), own), (0, false), "{ty:?}");
            assert_eq!(uses(ty.clone(), other), broken, "{ty:?}");
        }
    }
}

#[cfg(test)]
mod intrinsic_tests {
    use baml_base::{FileId, Name, SourceFile};

    use super::{
        tests::{TestDb, TestLookup, as_function, test_root},
        *,
    };
    use crate::{BasicBlock, InlineScope, IntrinsicOp, LocalDecl, LogLevel, Statement};

    /// A body whose one block holds `statement` and returns.
    fn body_with(statement: StatementKind) -> MirFunctionBody {
        let mut block = BasicBlock::new(BlockId(0));
        block.statements = vec![Statement {
            kind: statement,
            span: None,
        }];
        block.terminator = Some(Terminator::Return);
        MirFunctionBody {
            blocks: vec![block],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![LocalDecl {
                name: None,
                ty: RuntimeTy::Null,
                span: None,
                scope_span: None,
                is_captured: false,
                maybe_omitted: false,
                checked_unknown: false,
            }],
        }
    }

    fn log(args: Vec<Operand>) -> StatementKind {
        StatementKind::Intrinsic {
            op: IntrinsicOp::Log(LogLevel::Info),
            args,
        }
    }

    fn text(value: &str) -> Operand {
        Operand::Constant(Constant::String(value.into()))
    }

    /// The sites `rule` finds in `body`, and whether the verifier rejects it.
    fn judge(lookup: &TestLookup<'_>, function: &MirFunction, rule: Rule) -> (usize, bool) {
        let callee = lookup.init_callee();
        let subject = Subject::Function {
            callee: &callee,
            function,
        };
        let sites = count_violations(lookup, subject)
            .violations
            .iter()
            .filter(|violation| violation.rule == rule)
            .count();
        let rejected = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            assert_rules(lookup, subject);
        }))
        .is_err_and(|panic| {
            panic
                .downcast_ref::<String>()
                .is_some_and(|message| message.starts_with(rule.statement()))
        });
        (sites, rejected)
    }

    #[test]
    fn an_omitted_intrinsic_operand_is_rejected() {
        let db = TestDb::default();
        let lookup = TestLookup::new(&db, test_root(&db));
        let omitted = as_function(&body_with(log(vec![
            text("x"),
            Operand::Constant(Constant::OmittedArg),
        ])));
        assert_eq!(judge(&lookup, &omitted, Rule::IntrinsicOmitted), (1, true));
        let null = as_function(&body_with(log(vec![
            text("x"),
            Operand::Constant(Constant::Null),
        ])));
        assert_eq!(judge(&lookup, &null, Rule::IntrinsicOmitted), (0, false));
    }

    #[test]
    fn an_intrinsic_off_its_signature_is_rejected() {
        let db = TestDb::default();
        let lookup = TestLookup::new(&db, test_root(&db));
        let short = as_function(&body_with(log(vec![text("x")])));
        assert_eq!(judge(&lookup, &short, Rule::IntrinsicSignature), (1, true));
        let int_name = as_function(&body_with(log(vec![
            text("x"),
            Operand::Constant(Constant::Int(1)),
        ])));
        assert_eq!(
            judge(&lookup, &int_name, Rule::IntrinsicSignature),
            (1, true)
        );
        let named = as_function(&body_with(log(vec![text("x"), text("event")])));
        assert_eq!(judge(&lookup, &named, Rule::IntrinsicSignature), (0, false));
    }

    #[test]
    fn an_intrinsic_in_an_inlined_block_is_rejected() {
        let db = TestDb::default();
        let root = test_root(&db);
        let file = SourceFile::new(
            &db,
            String::new(),
            baml_base::SourcePath::new("f.baml").unwrap(),
            FileId::new(0),
            root,
        );
        let mut lookup = TestLookup::new(&db, root);
        let callee_id = lookup.push_func(ResolvedFunc::Function(DeclRef::Source(
            baml_compiler2_hir::loc::FunctionLoc::new(
                &db,
                file,
                baml_compiler2_hir::ids::LocalItemId::new(0, 0),
            ),
        )));
        let mut func = as_function(&body_with(log(vec![
            text("x"),
            Operand::Constant(Constant::Null),
        ])));
        assert_eq!(judge(&lookup, &func, Rule::InlinedIntrinsic), (0, false));
        let scope_id = func.push_inline_scope(InlineScope {
            callee: InlineCallee::Func(callee_id),
            call_span: None,
            parent: None,
        });
        if let MirFunctionKind::Bytecode(body) = &mut func.kind {
            body.blocks[0].inline = Some(scope_id);
        }
        assert_eq!(judge(&lookup, &func, Rule::InlinedIntrinsic), (1, true));
    }

    #[test]
    fn a_projection_on_a_concrete_base_is_rejected() {
        let db = TestDb::default();
        let root = test_root(&db);
        let mut lookup = TestLookup::new(&db, root);
        let iterable_decl = DeclName::in_root(root, vec![Name::new("iter")], Name::new("Iterable"));
        let iterable = lookup.push_type(iterable_decl);
        let item_of = |base: RuntimeTy| RuntimeTy::AssociatedTypeProjection {
            base: Box::new(base),
            interface: Box::new(baml_type::RuntimeInterface::new(
                iterable,
                Box::new([]),
                Box::new([]),
            )),
            member: Name::new("Item"),
        };
        let mut body = body_with(log(vec![text("x"), Operand::Constant(Constant::Null)]));
        body.locals.push(LocalDecl {
            name: Some(Name::new("x")),
            ..body.locals[0].clone()
        });
        // `(string as Iterable).Item | null` names `string | null`.
        body.locals[1].ty = RuntimeTy::union([item_of(RuntimeTy::String), RuntimeTy::Null]);
        assert_eq!(
            judge(&lookup, &as_function(&body), Rule::GroundProjection),
            (1, Rule::GroundProjection.is_asserted())
        );
        // `(T as Iterable).Item` names no one type.
        body.locals[1].ty = item_of(RuntimeTy::TypeVar(baml_type::ParamTy::new(
            0,
            Name::new("T"),
        )));
        assert_eq!(
            judge(&lookup, &as_function(&body), Rule::GroundProjection),
            (0, false)
        );
    }

    #[test]
    fn keep_alive_of_conditionally_uninitialized_local_is_rejected() {
        let db = TestDb::default();
        let root = test_root(&db);
        let lookup = TestLookup::new(&db, root);
        let cond = Local(1);
        let temp = Local(2);
        let s = |kind| crate::Statement { kind, span: None };
        let decl = |ty| LocalDecl {
            name: None,
            ty,
            span: None,
            scope_span: None,
            is_captured: false,
            maybe_omitted: false,
            checked_unknown: false,
        };
        let make_block = |id, statements, terminator| BasicBlock {
            id: BlockId(id),
            statements,
            terminator: Some(terminator),
            span: None,
            terminator_span: None,
            unwind: None,
            handling: None,
            landing: None,
            shielded: false,
            inline: None,
        };
        let make_body = |init_else: bool| MirFunctionBody {
            blocks: vec![
                make_block(
                    0,
                    Vec::new(),
                    Terminator::Branch {
                        condition: Operand::Copy(Place::Local(cond)),
                        then_block: BlockId(1),
                        else_block: BlockId(2),
                    },
                ),
                make_block(
                    1,
                    vec![s(StatementKind::Assign {
                        destination: Place::Local(temp),
                        value: Rvalue::Use(Operand::Constant(Constant::Int(1))),
                    })],
                    Terminator::Goto { target: BlockId(3) },
                ),
                make_block(
                    2,
                    if init_else {
                        vec![s(StatementKind::Assign {
                            destination: Place::Local(temp),
                            value: Rvalue::Use(Operand::Constant(Constant::Int(2))),
                        })]
                    } else {
                        Vec::new()
                    },
                    Terminator::Goto { target: BlockId(3) },
                ),
                make_block(
                    3,
                    vec![
                        s(StatementKind::Intrinsic {
                            op: crate::IntrinsicOp::KeepAlive,
                            args: vec![Operand::Copy(Place::Local(temp))],
                        }),
                        s(StatementKind::Assign {
                            destination: Place::Local(Local(0)),
                            value: Rvalue::Use(Operand::Constant(Constant::Null)),
                        }),
                    ],
                    Terminator::Return,
                ),
            ],
            entry: BlockId(0),
            captures: Vec::new(),
            locals: vec![
                decl(RuntimeTy::Null),
                decl(RuntimeTy::Bool),
                decl(RuntimeTy::Int),
            ],
        };

        let mut bad_fn = as_function(&make_body(false));
        bad_fn.arity = 1;
        assert_eq!(judge(&lookup, &bad_fn, Rule::CleanupKeepAlive), (1, true));

        let mut good_fn = as_function(&make_body(true));
        good_fn.arity = 1;
        assert_eq!(judge(&lookup, &good_fn, Rule::CleanupKeepAlive), (0, false));
    }
}
