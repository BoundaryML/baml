//! Canonical type normalization, equivalence, and subtyping for [`Ty`].
//!
//! This is the **current-context** type algebra: it answers "do these two types
//! denote the same set of values *as the program is written*?" and "is every
//! value of `sub` also a value of `sup`?". Type variables and interface
//! existentials are compared **by identity** (`T` is the same type as `T`, `dyn I`
//! is the same type as `dyn I`, but `dyn I` is *not* the same type as a concrete
//! implementor `C`). This is distinct from the coherence overlap checker's
//! "possible-worlds" view (could these *ever* overlap under some instantiation?),
//! which is intentionally more permissive.
//!
//! # Representation
//!
//! Everything operates on [`Ty`] — the widest representation. The runtime
//! subenum layers ([`crate::RuntimeTy`], [`crate::RealizedTy`],
//! [`crate::ConcreteTy`]) are subsets of `Ty`, so a runtime caller widens up via
//! the infallible `Ty::from(..)` and calls the same checker. The compiler-only
//! variant `Error` is handled here
//! because inference asks subtype questions while those variants are live; a
//! runtime caller simply never produces them.
//!
//! # Context
//!
//! The nominal facts the algebra needs — what a type alias expands to, whether a
//! concrete type implements an interface, an interface's required interfaces, a
//! type variable's bound, and an enum's full variant set — are supplied by a
//! [`TypeContext`] the caller implements over its own registries. Following the
//! golden rule (a value never violates its static type), **every lookup fails
//! safe**: when the context cannot answer, the algebra declines to collapse,
//! absorb, or equate, so a missing fact can only yield "not *necessarily*
//! equivalent / subtype", never a false claim of equivalence or membership.

use std::{cell::RefCell, collections::HashSet};

use rustc_hash::FxHashMap;

#[cfg(feature = "salsa")]
use crate::DeclName;
use crate::{
    ClosureKind, DefaultCompilerHead, FunctionParamMode, FunctionParamTy, Head, Interface,
    LendsClauseTy, Literal, Name, ParamOwnership, ParamTy, Ty, TypeName,
};

/// The declarations the algebra special-cases by identity. Each is a
/// language-fixed item of `reflect` or `baml`; a context resolves it to
/// whatever head it represents that declaration by
/// ([`TypeContext::well_known`]), so the algebra never spells one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WellKnownHead {
    /// `reflect.AnyFunction`, whose associated-type pins are covariant unlike
    /// every other interface's.
    AnyFunction,
    /// `reflect.SharedFunction`, shared callable subset of `AnyFunction`.
    SharedFunction,
    /// `reflect.MutFunction`, mutable callable subset of `AnyFunction`.
    MutFunction,
    /// `reflect.OnceFunction`, one-shot callable subset of `AnyFunction`.
    OnceFunction,
    AnyClass,
    /// `baml.sync.Mutex`.
    Mutex,
    /// `baml.sync.Channel`.
    Channel,
    /// `baml.Clone`.
    Clone,
    /// `reflect.BindingLifetime`.
    BindingLifetime,
    /// `reflect.BindingLevel`.
    BindingLevel,
}

impl WellKnownHead {
    pub const ALL: [Self; 10] = [
        Self::AnyFunction,
        Self::SharedFunction,
        Self::MutFunction,
        Self::OnceFunction,
        Self::AnyClass,
        Self::Mutex,
        Self::Channel,
        Self::Clone,
        Self::BindingLifetime,
        Self::BindingLevel,
    ];

    pub const fn item(self) -> baml_base::LangItem {
        const SHARED_FN_PATH: &[Name] = &[Name::new_static(baml_words::SHARED_FUNCTION)];
        const MUT_FN_PATH: &[Name] = &[Name::new_static(baml_words::MUT_FUNCTION)];
        const ONCE_FN_PATH: &[Name] = &[Name::new_static(baml_words::ONCE_FUNCTION)];
        const MUTEX_PATH: &[Name] = &[
            Name::new_static("sync"),
            Name::new_static(baml_words::MUTEX),
        ];
        const CLONE_PATH: &[Name] = &[Name::new_static(baml_words::CLONE_INTERFACE)];
        const BINDING_LIFETIME_PATH: &[Name] =
            &[Name::new_static(baml_words::BINDING_LIFETIME_CLASS)];
        match self {
            Self::AnyFunction => baml_base::lang_item!(Reflect: AnyFunction),
            Self::SharedFunction => {
                baml_base::LangItem::new(baml_base::LangPackage::Reflect, SHARED_FN_PATH)
            }
            Self::MutFunction => {
                baml_base::LangItem::new(baml_base::LangPackage::Reflect, MUT_FN_PATH)
            }
            Self::OnceFunction => {
                baml_base::LangItem::new(baml_base::LangPackage::Reflect, ONCE_FN_PATH)
            }
            Self::AnyClass => baml_base::lang_item!(Reflect: AnyClass),
            Self::Mutex => baml_base::LangItem::new(baml_base::LangPackage::Baml, MUTEX_PATH),
            Self::Channel => baml_base::lang_item!(Baml: sync.Channel),
            Self::Clone => baml_base::LangItem::new(baml_base::LangPackage::Baml, CLONE_PATH),
            Self::BindingLifetime => {
                baml_base::LangItem::new(baml_base::LangPackage::Reflect, BINDING_LIFETIME_PATH)
            }
            Self::BindingLevel => baml_base::lang_item!(Reflect: BindingLevel),
        }
    }
}

/// A head that recovers a well-known declaration from its language-fixed
/// spelling alone, with no context to ask: the wire's name-based head. The
/// compiler's root-based head is deliberately NOT one — which root is
/// `reflect` is a fact the database holds — and neither is the runtime's.
pub trait SpelledHead: Head {
    fn well_known(head: WellKnownHead) -> Self;
}

impl SpelledHead for TypeName {
    fn well_known(head: WellKnownHead) -> Self {
        TypeName::of_lang_item(head.item())
    }
}

#[cfg(feature = "salsa")]
pub fn well_known_decl(lang: baml_base::LangRoots, head: WellKnownHead) -> Option<DeclName> {
    DeclName::of_lang_item(lang, head.item())
}

/// Which builtin function-capability interface (`reflect.AnyFunction`,
/// `reflect.SharedFunction`, `reflect.MutFunction`, `reflect.OnceFunction`) a
/// declaration names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FunctionInterfaceKind {
    Any,
    Exact(ClosureKind),
}

const FUNCTION_INTERFACE_KINDS: [(WellKnownHead, FunctionInterfaceKind); 4] = [
    (WellKnownHead::AnyFunction, FunctionInterfaceKind::Any),
    (
        WellKnownHead::SharedFunction,
        FunctionInterfaceKind::Exact(ClosureKind::Shared),
    ),
    (
        WellKnownHead::MutFunction,
        FunctionInterfaceKind::Exact(ClosureKind::Mut),
    ),
    (
        WellKnownHead::OnceFunction,
        FunctionInterfaceKind::Exact(ClosureKind::Once),
    ),
];

#[cfg(feature = "salsa")]
pub fn function_interface_kind_decl(
    lang: baml_base::LangRoots,
    decl: &DeclName,
) -> Option<FunctionInterfaceKind> {
    FUNCTION_INTERFACE_KINDS
        .into_iter()
        .find_map(|(wk, kind)| (well_known_decl(lang, wk).as_ref() == Some(decl)).then_some(kind))
}

fn function_interface_kind<H: Head, C: TypeContext<H>>(
    head: &H,
    ctx: &C,
) -> Option<FunctionInterfaceKind> {
    FUNCTION_INTERFACE_KINDS.into_iter().find_map(|(wk, kind)| {
        ctx.well_known(wk)
            .is_some_and(|h| *head == h)
            .then_some(kind)
    })
}

fn is_any_class<H: Head, C: TypeContext<H>>(head: &H, ctx: &C) -> bool {
    ctx.well_known(WellKnownHead::AnyClass)
        .is_some_and(|any_class| *head == any_class)
}

/// Starting fuel for projection reduction: the maximum length of a reduction
/// chain (`(A as I).X` → `(B as J).Y` → …) before a projection is left opaque (the
/// canonical algebra) or its realization fails (the runtime). Generous for any
/// real program. A binding that leads back to itself is rejected at its
/// declaration and reads as the error type, so this is the backstop for a chain
/// that only a particular use makes long. Shared by the `from_ty` walk here and
/// the runtime `TyTemplate::substitute` reduction.
pub(crate) const PROJECTION_REDUCTION_FUEL: u32 = 256;

pub enum ProjectionStep<H: Head = DefaultCompilerHead> {
    Reduced(Ty<H>),
    Opaque,
}

/// How two heads, or two packages, stand in the order a written normal form
/// uses.
///
/// `A` is what an order has to show for an answer nothing fixes. An order
/// that never gives one, as a runtime's is, sets it to
/// [`Infallible`](std::convert::Infallible), and then every answer is
/// [`Relation::Known`] by its type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation<A> {
    /// The rules for type tags order the two this way in every program that
    /// holds both: the language's packages first, one package's heads by
    /// name, and a dependency before its dependent.
    ///
    /// The linker does not assign tags by all of these rules yet. It places
    /// a program's root before its dependencies, and one package's types by
    /// kind and then declaration. Until it does, a union written in this
    /// order is not known to be in the order a runtime gives it.
    Known(std::cmp::Ordering),
    /// Nothing fixes the order of the two. The answer is a deterministic
    /// choice and no more: the same question has the same answer, and no
    /// runtime is bound by it.
    Arbitrary(std::cmp::Ordering, A),
}

impl<A> Relation<A> {
    pub fn ordering(&self) -> std::cmp::Ordering {
        match self {
            Relation::Known(ordering) | Relation::Arbitrary(ordering, _) => *ordering,
        }
    }
}

/// The order a context writes heads in, where [`Head`]'s own `Ord` is not
/// that order.
///
/// A head's `Ord` is whatever its representation compares cheaply, such as an
/// id a session assigned, and the algebra uses it only to keep its own
/// working forms sorted. A context that writes types to something that
/// outlives the session supplies this instead, and every union
/// [`TypeContext::normalize`] returns is in it.
///
/// `relation` is a total order: `Equal` exactly when the two heads are equal,
/// antisymmetric and transitive, [`Relation::Arbitrary`] answers included.
///
/// A head that is a qualified name does not implement this itself. Its
/// context says how two packages stand ([`PackageOrder`]) and [`ByPackage`]
/// is the head order that follows.
pub trait HeadOrder<H: Head> {
    type Arbitrary;

    fn relation(&self, a: &H, b: &H) -> Relation<Self::Arbitrary>;
}

pub trait WrittenOrder<H: Head> {
    fn ordering(&self, a: &H, b: &H) -> std::cmp::Ordering;
}

impl<H: Head, O: HeadOrder<H> + ?Sized> WrittenOrder<H> for O {
    fn ordering(&self, a: &H, b: &H) -> std::cmp::Ordering {
        self.relation(a, b).ordering()
    }
}

/// How a context orders two packages, for heads that are qualified names.
///
/// This is the whole of what such a context decides. Two heads of one
/// package are in the order of their own names in every program, and
/// [`ByPackage`] says so once.
///
/// `relation` is a total order over packages: `Known(Equal)` exactly when
/// the two are the same package.
pub trait PackageOrder<P> {
    type Arbitrary;

    fn relation(&self, a: &P, b: &P) -> Relation<Self::Arbitrary>;
}

impl<P, O: PackageOrder<P> + ?Sized> PackageOrder<P> for &O {
    type Arbitrary = O::Arbitrary;

    fn relation(&self, a: &P, b: &P) -> Relation<Self::Arbitrary> {
        (**self).relation(a, b)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ByPackage<O>(pub O);

impl<P, O> HeadOrder<crate::QualifiedTypeName<P>> for ByPackage<O>
where
    crate::QualifiedTypeName<P>: Head,
    O: PackageOrder<P>,
{
    type Arbitrary = O::Arbitrary;

    fn relation(
        &self,
        a: &crate::QualifiedTypeName<P>,
        b: &crate::QualifiedTypeName<P>,
    ) -> Relation<Self::Arbitrary> {
        match self.0.relation(a.key(), b.key()) {
            Relation::Known(std::cmp::Ordering::Equal) => Relation::Known(
                a.namespace()
                    .cmp(b.namespace())
                    .then_with(|| a.name().cmp(b.name())),
            ),
            relation @ (Relation::Known(_) | Relation::Arbitrary(..)) => relation,
        }
    }
}

/// Semantic lookups the type algebra needs, supplied by the caller over its own
/// registries.
///
/// Every method **fails safe**: a `None`/`false` answer (whether "definitely
/// not" or merely "cannot determine") makes the algebra conservative — it will
/// not collapse, absorb, or equate what it cannot confirm. A missing fact
/// therefore degrades only to "not necessarily equivalent / subtype".
pub trait TypeContext<H: Head = DefaultCompilerHead> {
    /// The head this context represents the well-known declaration `head` with.
    ///
    /// The algebra never inspects a head's spelling — heads are opaque values it
    /// threads through — so recognizing a *particular* declaration is done by
    /// obtaining its head here and comparing with `==`. That indirection is what
    /// lets the question be answered by every representation: the wire's
    /// name-based context spells the name, the compiler's context knows which
    /// root is `reflect`, and a runtime context resolves the declaration on its
    /// heap and hands back a handle — state only the context has, and the
    /// reason this cannot live on [`Head`].
    ///
    /// `None` means the declaration could not be resolved *at all* (the
    /// package is not installed, say), and fails safe in the usual way: the
    /// special case does not fire, which is conservative.
    fn well_known(&self, head: WellKnownHead) -> Option<H>;

    /// The type a type alias expands to, or `None` if the alias is unknown.
    ///
    /// Recursion is discovered structurally (an alias that re-references itself
    /// during expansion becomes a μ-binder), so this need only return the direct
    /// right-hand side. An unknown alias is treated as an opaque leaf (equal only
    /// to the same unknown alias), never equated to any expansion.
    ///
    /// **Completeness is a precondition.** Well-formed BAML never contains an
    /// unresolved alias — a bad name is a compile error (`Ty::Error`) and only
    /// recursive aliases survive lowering as `Ty::TypeAlias`, so the map must
    /// cover the package's own aliases plus every exported dependency alias.
    /// This holds for dynamically compiled/grafted packages too: each is a
    /// complete, valid package before it is loaded. A `None` therefore is not an
    /// expected "partial context" — it means the supplied map was incomplete,
    /// and the algebra degrades conservatively (opaque, never equated; "not
    /// necessarily equivalent") rather than panicking or over-equating.
    fn alias_def(&self, name: &H) -> Option<Ty<H>>;

    fn implements_interface(&self, concrete: &Ty<H>, interface: &Interface<H>) -> bool;

    fn interface_has_unconditional_default(&self, _interface: &Interface<H>) -> bool {
        false
    }

    fn type_var_bound(&self, param: &ParamTy) -> Vec<Interface<H>>;

    /// Whether interface `sub` *properly* (transitively, not reflexively)
    /// requires interface `sup`, accounting for generic arguments.
    ///
    /// Powers `A <: B` subtyping and the `A | B == B` absorption for
    /// existentials. `false` ⇒ no requirement is claimed. Implementations need
    /// not report same-name reflexivity — the normalizer handles structural
    /// equality before consulting this, so a same-name query only arises for
    /// distinct instantiations, which are not requirements.
    fn interface_requires(&self, sub: &Interface<H>, sup: &Interface<H>) -> bool;

    fn enum_variants(&self, name: &H) -> Option<Vec<Name>>;

    /// The declared interface bounds of associated type `assoc` on `interface` —
    /// the `extends` clause on `type assoc extends …`, specialized through
    /// `interface`'s generic arguments. Empty if the member is unbounded or
    /// unknown (fail-safe → opaque, never over-claims).
    ///
    /// The returned `Vec` is the *conjunction* (intersection) of the bound: an
    /// associated-type `extends` clause is always an intersection of interfaces —
    /// never a union, and never a non-interface type such as `int` or `string`.
    /// Because a value satisfies *every* bound, the projection is a subtype of the
    /// supertypes of *any* one of them (the `.any()` at the rule site), matching
    /// [`type_var_bound`](Self::type_var_bound)'s conjunction contract.
    ///
    /// Powers `(_ as I<…>).assoc <: B` for a *still-symbolic* projection: it is a
    /// subtype of its bound's supertypes — the projection analogue of
    /// [`type_var_bound`](Self::type_var_bound). An upstream pre-pass is expected to
    /// resolve realized-base projections to a concrete type before they reach the
    /// rule; this covers the remaining still-symbolic case.
    ///
    /// The bound is a function of `(interface, assoc)` only; a `Self`-referential
    /// bound (one mentioning the implementor) is not expressible here — resolving
    /// `Self` over each returned [`Interface`] would be a later step.
    ///
    /// **Required (no default).** A silently-empty default would let a context that
    /// *should* resolve associated-type bounds forget to — leaving projections
    /// opaque with no error, a silent soundness hole. Every context must decide
    /// explicitly; one that genuinely cannot encounter symbolic projections (e.g. a
    /// runtime context over already-realized values) returns an explicit
    /// `Vec::new()`, which the doc-comment there justifies.
    fn associated_type_bound(&self, interface: &Interface<H>, assoc: Name) -> Vec<Interface<H>>;

    /// Reduce an associated-type projection `(base as interface).member` to the type
    /// it denotes, when determinable — the pure type-level operator that makes
    /// `(int as Foo).Assoc` *be* `string` (the impl's binding), analogous to how
    /// `1 + 1` *is* `2`. [`ProjectionStep::Opaque`] when the base is still symbolic
    /// or no impl determines it, leaving the projection a leaf.
    ///
    /// **Required (no default).** A silently-`Opaque` default would let a context
    /// that *should* reduce projections forget to — leaving `(int as Foo).Assoc` a
    /// dead symbolic type with no error, a silent soundness hole (same class as
    /// [`associated_type_bound`](Self::associated_type_bound)). A context over
    /// already-realized values (the runtime) returns `Opaque` explicitly.
    ///
    /// `fuel` is the remaining projection-reduction budget. A context that itself
    /// drives the reduction recursion — the runtime, whose `project` realizes the
    /// impl binding through `TyTemplate::substitute` and can re-enter `project` —
    /// threads it on so a cyclic associated-type binding terminates. A single-step
    /// reducer whose recursion is instead bounded by its caller (the canonical
    /// `from_ty` walk, which decrements its own fuel) ignores it.
    fn project(
        &self,
        base: &Ty<H>,
        interface: &Interface<H>,
        member: &Name,
        fuel: u32,
    ) -> ProjectionStep<H>;

    fn head_order(&self) -> Option<&dyn WrittenOrder<H>> {
        None
    }

    /// Normalize `ty` to its canonical form and render it back as a [`Ty`].
    ///
    /// Two types are [`Self::equivalent`] iff their canonical forms are structurally
    /// equal. The canonical form applies the full set-theoretic algebra (union
    /// flatten/sort/dedup, `never` removal, `unknown` absorption, literal-into-base
    /// and enum-completeness collapse, interface absorption, alias expansion, and
    /// μ-canonicalization of recursive aliases) so that distinct spellings of the
    /// same type converge.
    ///
    /// # Recursion renders via alias names
    ///
    /// Surface syntax has no μ-binder, so recursion is spelled with alias names:
    /// a recursive alias at the *root* is unfolded once (exposing its head
    /// constructor — impl-subject classification, dispatch-target resolution,
    /// and pattern-matrix specialization rely on it), while *nested* recursion
    /// stays folded as an alias name (`json[]` renders as `baml.json.json[]`,
    /// not the unfolding). The output is idempotent
    /// (`normalize(normalize(t)) == normalize(t)`) and always
    /// [`Self::equivalent`] to the input, but it is canonical only **up to the
    /// naming of recursion back-references**: names are recorded per run, so two
    /// equivalent spellings may render with different alias names
    /// (`normalize(A) = int | A[]` vs `normalize(B) = int | B[]` for
    /// α-equivalent `A`/`B`). Canonical *identity* is the
    /// [`Self::equivalent`] judgment, never syntactic equality of rendered
    /// output.
    fn normalize(&self, ty: &Ty<H>) -> Ty<H>
    where
        Self: Sized,
    {
        NormalTy::canonical_render(ty, self)
    }

    /// Whether `a` and `b` denote the same type under the current context —
    /// mutual subtyping, decided as structural equality of canonical forms
    /// (which coincide: canonical forms are unique representatives of the
    /// equirecursive equivalence class).
    ///
    /// This is invariant equality, not assignability: use it where two spellings
    /// must denote *the same* type (e.g. exact-type operator operands, interface
    /// field implementations), not merely compatible ones.
    ///
    /// Recursive aliases are **equirecursive** (TYPE_SYSTEM.md §Type Aliases and
    /// Recursive Types): equality holds across alias renaming
    /// (`type A = int | A[]` ≡ `type B = int | B[]`), finite unfolding depth,
    /// and mutually recursive definitions. The residual divergences from mutual
    /// subtyping are deliberate: the error-recovery sentinel (`Error` is
    /// bidirectionally *compatible* with everything but equivalent only to
    /// itself), and fact sets with a mutual `requires` cycle (mutual
    /// subtypes as existentials, nominally distinct — rejected in well-formed
    /// programs by the interface `requires`-cycle check).
    fn equivalent(&self, a: &Ty<H>, b: &Ty<H>) -> bool
    where
        Self: Sized,
    {
        if a == b {
            return true;
        }
        // Cheap definite-mismatch filter. MIR impl dispatch probes every
        // candidate impl's pattern against the receiver through `equivalent`
        // (`match_pattern`), so the overwhelmingly common case is a
        // miss between two nominal types with different names — decidable from
        // the outermost constructor alone, without the two allocation-heavy
        // canonicalization walks below.
        if heads_definitely_differ(a, b) {
            return false;
        }
        NormalTy::canonical(a, self) == NormalTy::canonical(b, self)
    }

    /// Feeds the canonical form of `ty` to `state`: two types that are
    /// [`Self::equivalent`] hash alike.
    ///
    /// Hashing what [`Self::normalize`] returns does not have that property,
    /// because it spells a recursive type by the alias names it met.
    ///
    /// Whether two targets agree on the result is up to `state`: lengths and
    /// enum discriminants reach it as `usize` and `isize`.
    fn hash_canonical<S: std::hash::Hasher>(&self, ty: &Ty<H>, state: &mut S)
    where
        Self: Sized,
    {
        std::hash::Hash::hash(&NormalTy::canonical(ty, self), state);
    }

    fn is_subtype(&self, sub: &Ty<H>, sup: &Ty<H>) -> bool
    where
        Self: Sized,
    {
        if fast_is_subtype_direct(sub, sup) {
            return true;
        }
        // Definite-mismatch filter. Unlike `equivalent`, differing heads do NOT
        // generally refute subtyping (a literal is a subtype of its base, a
        // member of its union, a class of an interface it implements) — but
        // `heads_definitely_differ` claims none of those pairs: a literal and
        // its base share a category, and unions and interfaces have none. Of
        // the same-variant nominal pairs it does claim, only
        // interface-to-interface can still be a subtype under different names
        // (`A <: B` iff `A` requires `B`), so it is excluded. For the rest the
        // canonical walk below is a foregone `false`: class heads are preserved
        // by canonicalization and the class subtype rule requires equal names
        // (generic args are invariant), enums and enum variants are nominal
        // with no cross-name rule at all, and no rule relates two categories.
        if !matches!((sub, sup), (Ty::Interface(..), Ty::Interface(..)))
            && heads_definitely_differ(sub, sup)
        {
            return false;
        }
        let sub = NormalTy::canonical(sub, self);
        let sup = NormalTy::canonical(sup, self);
        sub.is_subtype_of(&sup, self, &mut HashSet::new())
    }

    /// Whether no value of type `a` can ever be `==`-equal to a value of type `b` —
    /// so a broad `==` between operands of these types is always `false`.
    ///
    /// Sound and conservative: `true` only when *certain*, so it is a safe basis for
    /// folding `==`/`!=` to a constant and for an "always false" diagnostic. It also
    /// stays correct under additive dynamic-package mutation — it never relies on the
    /// *absence* of an `Equals` (a custom one could be added later), only on facts
    /// that hold regardless of any `Equals` implementation.
    ///
    /// What it proves disjoint:
    /// - **Different concrete categories** — `int`/`bigint`, `int`/`string`,
    ///   `list<_>`/`map<_,_>`, a class vs a list, etc.
    /// - **Distinct instantiations of an invariant generic** — `Box<int>` vs
    ///   `Box<string>`, `list<int>` vs `list<string>`, `map<string,int>` vs
    ///   `map<string,bool>`. Generic constructors (classes, lists, maps, futures)
    ///   are invariant and their type arguments are real instance data, so two
    ///   instantiations sharing no equal-everywhere argument list are disjoint.
    /// - **Distinct primitive literals** — `1` vs `2`, `1` vs `1n` (their built-in
    ///   reflexive equality is unoverridable). Two floats are excluded (`NaN` /
    ///   decimal-representation aliasing).
    ///
    /// (`unknown` is the determined top type, so `Box<unknown>` *is* disjoint from
    /// `Box<int>` — distinct invariant instantiations — even though a bare `unknown`
    /// operand overlaps everything.)
    ///
    /// What it conservatively leaves overlapping (returns `false`):
    /// - **Same enum** (`E.A` vs `E.B`, `E.A` vs `E`): a value's `eq` dispatches on
    ///   the enum, and a custom `Equals` on `E` could equate distinct variants.
    /// - **An instantiation with a not-yet-resolved argument** (`Box<T>` for a
    ///   generic `T`, or an error sentinel): it could still resolve to match.
    /// - Functions (not invariant — contravariant/covariant), interfaces, bare
    ///   type variables, and a bare `unknown`.
    fn definitely_disjoint(&self, a: &Ty<H>, b: &Ty<H>) -> bool
    where
        Self: Sized,
    {
        NormalTy::canonical(a, self).is_disjoint_from(&NormalTy::canonical(b, self), self)
    }

    /// Whether a broad `==` between operands of types `a` and `b` is always `true`.
    ///
    /// Holds only when both operands are pinned to the *same* single value whose
    /// equality is the built-in, reflexive one that can never be replaced: the
    /// operands are equivalent and that type is a non-float primitive literal
    /// (`int`/`bigint`/`string`/`bool`) or `null`.
    ///
    /// Deliberately excluded:
    /// - **Enum-variant and class singletons.** A user type's `Equals` can be added
    ///   later by additively mutating its (dynamic) package, so the absence of an
    ///   `Equals` today is not a stable basis for baking in a constant — the
    ///   built-in reflexive equality is guaranteed only for types whose `Equals` the
    ///   orphan rule forbids overriding (primitives, `null`).
    fn definitely_equal(&self, a: &Ty<H>, b: &Ty<H>) -> bool
    where
        Self: Sized,
    {
        let a = NormalTy::canonical(a, self);
        a.is_unoverridable_singleton() && a == NormalTy::canonical(b, self)
    }

    fn constant_equality(&self, a: &Ty<H>, b: &Ty<H>) -> Option<bool>
    where
        Self: Sized,
    {
        let a = NormalTy::canonical(a, self);
        let b = NormalTy::canonical(b, self);
        if a.is_disjoint_from(&b, self) {
            Some(false)
        } else if a.is_unoverridable_singleton() && a == b {
            Some(true)
        } else {
            None
        }
    }
}

/// The [`TypeContext`] with **every nominal fact opaque** — the algebra's pure
/// structural/set-theoretic core: union flatten/sort/dedup, `never` removal,
/// literal-into-base collapse, invariant container recursion, function-type
/// variance. No alias expands, no interface membership or `requires` holds, no
/// enum completes, no type variable carries a bound, and no projection reduces —
/// each is a leaf equal only to itself.
///
/// Every answer is fail-closed: `NoFacts` can only under-approximate a
/// fact-aware context, never over-claim. But an under-approximation is still an
/// incorrect *miss* (`type A = int | A[]` ≢ `type B = int | B[]` here, though
/// they denote the same type), which is why this context is **deprecated from
/// birth**: each use site marks a boundary that has not yet been given a real
/// fact source, kept visible so it gets one rather than quietly becoming a
/// convention. Supply the richest context the site can reach; reach for
/// `NoFacts` only when none exists yet.
#[deprecated = "every NoFacts site is a boundary awaiting a real fact context — supply one (compiler: GlobalTypeContext; runtime: the VM / an engine-side context) instead of comparing fact-free"]
pub struct NoFacts;

#[expect(
    deprecated,
    reason = "naming `NoFacts` to define its own trait impl fires the lint; this is \
              the type's definition, not a consumer site to migrate off it"
)]
impl<H: SpelledHead> TypeContext<H> for NoFacts {
    /// Answered from the spelling alone: naming a declaration is not a *fact*
    /// about it, so this is answerable even here. Returning `None` would
    /// silently disable the `AnyFunction` covariance rule, which fires under
    /// this context on the name alone.
    fn well_known(&self, head: WellKnownHead) -> Option<H> {
        Some(H::well_known(head))
    }

    fn alias_def(&self, _name: &H) -> Option<Ty<H>> {
        None
    }

    fn implements_interface(&self, _concrete: &Ty<H>, _interface: &Interface<H>) -> bool {
        false
    }

    fn type_var_bound(&self, _param: &ParamTy) -> Vec<Interface<H>> {
        Vec::new()
    }

    fn interface_requires(&self, _sub: &Interface<H>, _sup: &Interface<H>) -> bool {
        false
    }

    fn enum_variants(&self, _name: &H) -> Option<Vec<Name>> {
        None
    }

    fn associated_type_bound(&self, _interface: &Interface<H>, _assoc: Name) -> Vec<Interface<H>> {
        Vec::new()
    }

    fn project(
        &self,
        _base: &Ty<H>,
        _interface: &Interface<H>,
        _member: &Name,
        _fuel: u32,
    ) -> ProjectionStep<H> {
        ProjectionStep::Opaque
    }
}

/// `C` with every alias left as its name.
///
/// A type normalized under it keeps the aliases it names, in the order `C`
/// writes heads in. That is how a type whose recursion has no exact
/// spelling is written: see `mu::canonicalize_mu_with_render`.
struct Unaliased<'a, C>(&'a C);

impl<H: Head, C: TypeContext<H>> TypeContext<H> for Unaliased<'_, C> {
    fn well_known(&self, head: WellKnownHead) -> Option<H> {
        self.0.well_known(head)
    }
    fn alias_def(&self, _name: &H) -> Option<Ty<H>> {
        None
    }
    fn implements_interface(&self, concrete: &Ty<H>, interface: &Interface<H>) -> bool {
        self.0.implements_interface(concrete, interface)
    }
    fn interface_has_unconditional_default(&self, interface: &Interface<H>) -> bool {
        self.0.interface_has_unconditional_default(interface)
    }
    fn type_var_bound(&self, param: &ParamTy) -> Vec<Interface<H>> {
        self.0.type_var_bound(param)
    }
    fn interface_requires(&self, sub: &Interface<H>, sup: &Interface<H>) -> bool {
        self.0.interface_requires(sub, sup)
    }
    fn enum_variants(&self, name: &H) -> Option<Vec<Name>> {
        self.0.enum_variants(name)
    }
    fn associated_type_bound(&self, interface: &Interface<H>, assoc: Name) -> Vec<Interface<H>> {
        self.0.associated_type_bound(interface, assoc)
    }
    fn project(
        &self,
        base: &Ty<H>,
        interface: &Interface<H>,
        member: &Name,
        fuel: u32,
    ) -> ProjectionStep<H> {
        self.0.project(base, interface, member, fuel)
    }
    fn head_order(&self) -> Option<&dyn WrittenOrder<H>> {
        self.0.head_order()
    }
}

pub fn normalize<H: Head, C: TypeContext<H>>(ty: &Ty<H>, ctx: &C) -> Ty<H> {
    ctx.normalize(ty)
}

/// `members` in the order `ctx` writes the members of a union in, each left
/// as it is.
///
/// For a set of types that has no order of its own and is written as a
/// union without being normalized, such as a function's throw set: it must
/// not follow the order the set happens to iterate in, and normalizing it
/// would also merge members the set keeps apart.
pub fn in_written_order<H: Head, C: TypeContext<H>>(
    members: impl IntoIterator<Item = Ty<H>>,
    ctx: &C,
) -> Vec<Ty<H>> {
    let mut keyed: Vec<(NormalTy<H>, Ty<H>)> = members
        .into_iter()
        .map(|member| {
            let (normal, _) = NormalTy::canonical_bottom_up(&member, ctx, &mut HashSet::new());
            (normal, member)
        })
        .collect();
    let Some(order) = ctx.head_order() else {
        keyed.sort();
        return keyed.into_iter().map(|(_, member)| member).collect();
    };
    // Two members can have one normal form, as an alias and its target do.
    // Those are told apart as they are spelled, each head read as its place
    // among the heads of all the members in `order`.
    let mut heads: Vec<H> = Vec::new();
    for (_, member) in &keyed {
        member.visit_heads(&mut |head| heads.push(head.clone()));
    }
    heads.sort_by(|a, b| order.ordering(a, b));
    heads.dedup();
    let place = |head: &H| {
        heads
            .binary_search_by(|probe| order.ordering(probe, head))
            .unwrap_or_else(|_| unreachable!("every head of a member was gathered"))
    };
    let mut keyed: Vec<(NormalTy<H>, Ty<usize>, Ty<H>)> = keyed
        .into_iter()
        .map(|(normal, member)| (normal, member.map_heads(&mut |head| place(head)), member))
        .collect();
    keyed.sort_by(|(a, a_spelled, _), (b, b_spelled, _)| {
        a.cmp_written(b, order)
            .then_with(|| a_spelled.cmp(b_spelled))
    });
    keyed.into_iter().map(|(_, _, member)| member).collect()
}

pub fn equivalent<H: Head, C: TypeContext<H>>(a: &Ty<H>, b: &Ty<H>, ctx: &C) -> bool {
    ctx.equivalent(a, b)
}

pub fn is_subtype<H: Head, C: TypeContext<H>>(sub: &Ty<H>, sup: &Ty<H>, ctx: &C) -> bool {
    ctx.is_subtype(sub, sup)
}

/// True when `ty` can normalize to `Unknown` (and thus must NOT take the
/// fast `sub <: Error => true` shortcut, because canonical subtyping rejects
/// `Unknown <: Error` before accepting `Error` targets).
fn can_normalize_to_unknown<H: Head>(ty: &Ty<H>) -> bool {
    matches!(
        ty,
        Ty::Unknown
            | Ty::Union(_)
            | Ty::TypeAlias(_)
            | Ty::AssociatedTypeProjection { .. }
            | Ty::TypeVar(_)
    )
}

fn fast_is_subtype_direct<H: Head>(sub: &Ty<H>, sup: &Ty<H>) -> bool {
    if sub == sup {
        return true;
    }
    if matches!(sub, Ty::Never) || matches!(sup, Ty::Unknown) {
        return true;
    }
    if matches!(sub, Ty::Unknown) {
        return matches!(
            sup,
            Ty::Union(members) if members.iter().any(|m| fast_is_subtype_direct(sub, m))
        );
    }
    if matches!(sub, Ty::Error) {
        return true;
    }
    if matches!(sup, Ty::Error) {
        return !can_normalize_to_unknown(sub);
    }
    match (sub, sup) {
        (Ty::Literal(Literal::Int(_), _), Ty::Int)
        | (Ty::Literal(Literal::Bigint(_), _), Ty::Bigint)
        | (Ty::Literal(Literal::Float(_), _), Ty::Float)
        | (Ty::Literal(Literal::String(_), _), Ty::String)
        | (Ty::Literal(Literal::Bool(_), _), Ty::Bool) => return true,
        (Ty::EnumVariant(e1, _), Ty::Enum(e2)) if e1 == e2 => return true,
        _ => {}
    }
    if let Ty::Union(members) = sup {
        return members.iter().any(|m| fast_is_subtype_direct(sub, m));
    }
    false
}

/// True only when `a` and `b` provably canonicalize to different forms, judged
/// from their outermost constructor alone — a cheap reject for [`TypeContext::
/// equivalent`] that skips the two canonicalization walks on the common
/// nominal-mismatch case (e.g. probing an `impl for Foo` pattern against a
/// receiver of an unrelated class).
///
/// Soundness rests on `NormalTy::from_ty` being *head-stable* for the variants
/// decided here: a `Class`/`Interface`/`Enum`/`EnumVariant` maps to the same
/// constructor carrying the *verbatim* qualified name (only its type arguments
/// are rewritten), and equality is nominal, so two of the same kind with
/// different names can never share a canonical form.
///
/// Across kinds it decides only pairs whose heads both have a [`Category`]
/// (see [`Category::of_head`]), never with a "different discriminant ⇒ differ"
/// catch-all. That catch-all would be unsound: `TypeAlias` / `Union` /
/// `AssociatedTypeProjection` heads can be rewritten into any other shape, so
/// they have no category and stay undecided (`false`). Canonicalization keeps
/// every head that has a category, so two different categories never share a
/// canonical form — and no subtyping rule relates them either: no concrete type
/// is a subtype of another (TYPE_SYSTEM.md §Concrete Types), and a literal and
/// its base, or a variant and its enum, share a category. This is the common
/// miss of a runtime `match` on a `json` value: a string or a list tested
/// against `map<string, json>` would otherwise expand the recursive alias on
/// every test. Context-independent: canonicalization preserves these heads
/// regardless of the `TypeContext`.
fn heads_definitely_differ<H: Head>(a: &Ty<H>, b: &Ty<H>) -> bool {
    match (a, b) {
        (Ty::Class(q1, ..), Ty::Class(q2, ..))
        | (Ty::Interface(q1, ..), Ty::Interface(q2, ..))
        | (Ty::Enum(q1, ..), Ty::Enum(q2, ..)) => q1 != q2,
        (Ty::EnumVariant(q1, v1, ..), Ty::EnumVariant(q2, v2, ..)) => q1 != q2 || v1 != v2,
        _ => categories_differ(Category::of_head(a), Category::of_head(b)),
    }
}

fn categories_differ(a: Option<Category>, b: Option<Category>) -> bool {
    matches!((a, b), (Some(a), Some(b)) if a != b)
}

pub fn definitely_disjoint<H: Head, C: TypeContext<H>>(a: &Ty<H>, b: &Ty<H>, ctx: &C) -> bool {
    ctx.definitely_disjoint(a, b)
}

pub fn definitely_equal<H: Head, C: TypeContext<H>>(a: &Ty<H>, b: &Ty<H>, ctx: &C) -> bool {
    ctx.definitely_equal(a, b)
}

impl<H: Head> NormalTy<H> {
    /// Normalize and canonicalize a [`Ty`] in one step (the shared entry point):
    /// build the named intermediate, strictly resolve its binders to the
    /// canonical de Bruijn phase, run the bottom-up set-theoretic algebra, and —
    /// only when recursion is present — the μ-canonicalization automaton
    /// ([`mu`]), which makes the result a unique representative of the
    /// equirecursive equivalence class.
    fn canonical<C: TypeContext<H>>(ty: &Ty<H>, ctx: &C) -> NormalTy<H> {
        Self::canonical_with(ty, ctx, &mut HashSet::new())
    }

    /// [`Self::canonical`] with the caller's co-inductive assumption set
    /// threaded through the union algebra (`absorb_subtypes`' subtype
    /// probes). The expanding arms of `is_subtype_of` MUST use this: a
    /// bound canonicalized under a FRESH set re-enters the very subtype
    /// question that triggered it, and a self-referential bound
    /// (`T extends Foo<T | int>`) then recurses unboundedly - a stack
    /// overflow, B-1091. Threading extends the declared co-inductive
    /// semantics to the re-entry instead of restarting it.
    fn canonical_with<C: TypeContext<H>>(
        ty: &Ty<H>,
        ctx: &C,
        assumptions: &mut HashSet<(NormalTy<H>, NormalTy<H>)>,
    ) -> NormalTy<H> {
        let (t, saw_mu) = Self::canonical_bottom_up(ty, ctx, assumptions);
        if saw_mu && t.contains_mu() {
            mu::canonicalize_mu(t, ctx)
        } else {
            t
        }
    }

    /// [`Self::canonical`] rendered back as a [`Ty`] - the body of
    /// [`TypeContext::normalize`]. On the mu path the automaton renders the
    /// root directly (root-unfold-once: a recursive alias exposes its head
    /// constructor; nested recursion stays folded as alias names), so
    /// `normalize` never calls [`Self::into_ty`] on a mu root.
    fn canonical_render<C: TypeContext<H>>(ty: &Ty<H>, ctx: &C) -> Ty<H> {
        let (t, saw_mu) = Self::canonical_bottom_up(ty, ctx, &mut HashSet::new());
        if saw_mu && t.contains_mu() {
            mu::canonicalize_mu_with_render(t, ctx).1
        } else {
            t.in_written_order(ctx).into_ty()
        }
    }

    fn render_unaliased<C: TypeContext<H>>(ty: &Ty<H>, ctx: &C) -> Ty<H> {
        let (t, saw_mu) = Self::canonical_bottom_up(ty, &Unaliased(ctx), &mut HashSet::new());
        debug_assert!(!saw_mu, "a type with no alias expanded has no binder");
        t.in_written_order(ctx).into_ty()
    }

    fn canonical_bottom_up<C: TypeContext<H>>(
        ty: &Ty<H>,
        ctx: &C,
        assumptions: &mut HashSet<(NormalTy<H>, NormalTy<H>)>,
    ) -> (NormalTy<H>, bool) {
        let named = NormalTy::from_ty(ty, ctx, &mut HashSet::new(), PROJECTION_REDUCTION_FUEL);
        let mut saw_mu = false;
        let resolved = named.resolve_binders(&mut Vec::new(), &mut saw_mu);
        (resolved.canonicalize(ctx, saw_mu, assumptions), saw_mu)
    }

    /// Whether a μ-binder survives in this term — the automaton trigger. Checked
    /// only when [`Self::resolve_binders`] saw one (bottom-up absorption can
    /// still eliminate a closed μ member, e.g. under `unknown`), so the
    /// recursion-free hot path never runs this walk.
    fn contains_mu(&self) -> bool {
        match self {
            NormalTy::Mu { .. } => true,
            NormalTy::RecVar(_) => false,
            NormalTy::List(inner) => inner.contains_mu(),
            NormalTy::Map { key, value } | NormalTy::Future(key, value) => {
                key.contains_mu() || value.contains_mu()
            }
            NormalTy::Union(members) | NormalTy::Tuple(members) => {
                members.iter().any(NormalTy::contains_mu)
            }
            NormalTy::Class(_, args) => args.iter().any(NormalTy::contains_mu),
            NormalTy::Interface(_, args, bindings) => {
                args.iter().any(NormalTy::contains_mu)
                    || bindings.iter().any(|(_, t)| t.contains_mu())
            }
            NormalTy::Function {
                params,
                ret,
                throws,
                ..
            } => {
                params.iter().any(|p| p.ty.contains_mu())
                    || ret.contains_mu()
                    || throws.contains_mu()
            }
            NormalTy::AssociatedTypeProjection {
                base, interface, ..
            } => base.contains_mu() || interface.contains_mu(),
            NormalTy::Int
            | NormalTy::Bigint
            | NormalTy::Float
            | NormalTy::String
            | NormalTy::Bool
            | NormalTy::Null
            | NormalTy::Uint8Array
            | NormalTy::Type
            | NormalTy::Resource
            | NormalTy::PromptAst
            | NormalTy::Literal(_)
            | NormalTy::Enum(_)
            | NormalTy::EnumVariant(_, _)
            | NormalTy::TypeVar(_)
            | NormalTy::OpaqueAlias(_)
            | NormalTy::Never
            | NormalTy::Unknown
            | NormalTy::Error => false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Category {
    Int,
    Bigint,
    Float,
    String,
    Bool,
    Null,
    Uint8Array,
    Type,
    Resource,
    PromptAst,
    Class,
    List,
    Map,
    Tuple,
    Enum,
    Function,
    Future,
}

impl<H: Head> NormalTy<H> {
    fn head_category(&self) -> Option<Category> {
        Some(match self {
            NormalTy::Int | NormalTy::Literal(Literal::Int(_)) => Category::Int,
            NormalTy::Bigint | NormalTy::Literal(Literal::Bigint(_)) => Category::Bigint,
            NormalTy::Float | NormalTy::Literal(Literal::Float(_)) => Category::Float,
            NormalTy::String | NormalTy::Literal(Literal::String(_)) => Category::String,
            NormalTy::Bool | NormalTy::Literal(Literal::Bool(_)) => Category::Bool,
            NormalTy::Null => Category::Null,
            NormalTy::Uint8Array => Category::Uint8Array,
            NormalTy::Type => Category::Type,
            NormalTy::Resource => Category::Resource,
            NormalTy::PromptAst => Category::PromptAst,
            NormalTy::Class(..) => Category::Class,
            NormalTy::List(_) => Category::List,
            NormalTy::Map { .. } => Category::Map,
            NormalTy::Tuple(_) => Category::Tuple,
            NormalTy::Enum(_) | NormalTy::EnumVariant(..) => Category::Enum,
            NormalTy::Function { .. } => Category::Function,
            NormalTy::Future(..) => Category::Future,
            // A μ is transparent to its head: the head of `μX.T` is the head of
            // its unfolding, and the walk into the body terminates (no unfold
            // happens here). A non-constructor body head (e.g. a still-unguarded
            // union, pending the ε-closure step) answers `None` through the arms
            // below — conservative.
            NormalTy::Mu { body, .. } => return body.head_category(),
            NormalTy::Interface(..)
            | NormalTy::Union(_)
            | NormalTy::AssociatedTypeProjection { .. }
            | NormalTy::RecVar(_)
            | NormalTy::TypeVar(_)
            | NormalTy::OpaqueAlias(_)
            | NormalTy::Never
            | NormalTy::Unknown
            | NormalTy::Error => return None,
        })
    }

    /// Whether this type is *determined* — every position is a fixed type rather
    /// than a placeholder that could still resolve to something else. Only ground
    /// arguments make two generic instantiations *provably* distinct.
    ///
    /// The non-ground cases are the error-recovery sentinel (`Error`) and the
    /// not-yet-resolved variables (a generic `TypeVar`, an unresolved
    /// `AssociatedTypeProjection`, an `OpaqueAlias`) — each could later stand for
    /// the same type as the other side. The `unknown` top type (`Unknown`)
    /// is *not* one of these: it is user-written and fully determined, so
    /// `Box<unknown>` is a distinct invariant instantiation from `Box<int>`.
    fn is_ground(&self) -> bool {
        match self {
            NormalTy::Error
            | NormalTy::TypeVar(_)
            | NormalTy::AssociatedTypeProjection { .. }
            | NormalTy::OpaqueAlias(_) => false,
            NormalTy::Int
            | NormalTy::Bigint
            | NormalTy::Float
            | NormalTy::String
            | NormalTy::Bool
            | NormalTy::Null
            | NormalTy::Uint8Array
            | NormalTy::Type
            | NormalTy::Resource
            | NormalTy::PromptAst
            | NormalTy::Literal(_)
            | NormalTy::Enum(_)
            | NormalTy::EnumVariant(..)
            | NormalTy::Unknown
            | NormalTy::Never
            // A μ-bound recursion variable refers to its enclosing (ground) μ-type.
            | NormalTy::RecVar(_) => true,
            NormalTy::List(inner) | NormalTy::Mu { body: inner, .. } => inner.is_ground(),
            NormalTy::Map { key, value } | NormalTy::Future(key, value) => {
                key.is_ground() && value.is_ground()
            }
            NormalTy::Union(members) | NormalTy::Tuple(members) => {
                members.iter().all(NormalTy::is_ground)
            }
            NormalTy::Class(_, args) | NormalTy::Interface(_, args, _) => {
                args.iter().all(NormalTy::is_ground)
            }
            NormalTy::Function {
                params,
                ret,
                throws,
                ..
            } => {
                params.iter().all(|p| p.ty.is_ground()) && ret.is_ground() && throws.is_ground()
            }
        }
    }

    /// Whether `self` and `other`, used as invariant generic arguments, make
    /// their instantiations disjoint: both are fully ground and not the same
    /// realized type. A hole leaves it unprovable (it could realize to match).
    ///
    /// Structural `!=` proves distinctness only on **canonical** forms, and the
    /// μ-unfolding arms of [`Self::is_disjoint_from`] hand this method
    /// *unfolded* (non-canonical) spellings — `μX.(int | X[])` next to
    /// `int | (μX.(int | X[]))[]` are one type — so a μ anywhere in either
    /// argument leaves disjointness unprovable here. (Same-category μ pairs
    /// still resolve through the nominal-head and category arms, which
    /// unfolding preserves.)
    fn arg_forces_disjoint(&self, other: &NormalTy<H>) -> bool {
        self.is_ground()
            && other.is_ground()
            && self != other
            && !self.contains_mu()
            && !other.contains_mu()
    }

    fn is_disjoint_from<C: TypeContext<H>>(&self, other: &NormalTy<H>, ctx: &C) -> bool {
        match (self, other) {
            (NormalTy::Mu { .. }, _) | (_, NormalTy::Mu { .. })
                if self.has_unguarded_mu() || other.has_unguarded_mu() =>
            {
                false
            }
            (NormalTy::Mu { .. }, _) => self.unfold().is_disjoint_from(other, ctx),
            (_, NormalTy::Mu { .. }) => self.is_disjoint_from(&other.unfold(), ctx),

            (NormalTy::Union(members), rhs) => members.iter().all(|m| m.is_disjoint_from(rhs, ctx)),
            (lhs, NormalTy::Union(members)) => members.iter().all(|m| lhs.is_disjoint_from(m, ctx)),

            (NormalTy::Interface(a, ..), NormalTy::Interface(b, ..)) => matches!(
                (
                    function_interface_kind(a, ctx),
                    function_interface_kind(b, ctx)
                ),
                (
                    Some(FunctionInterfaceKind::Exact(ka)),
                    Some(FunctionInterfaceKind::Exact(kb))
                ) if ka != kb
            ),

            (NormalTy::Class(c, xa), NormalTy::Class(d, xb)) => {
                c != d
                    || xa.len() != xb.len()
                    || xa.iter().zip(xb).any(|(x, y)| x.arg_forces_disjoint(y))
            }
            (NormalTy::List(a), NormalTy::List(b)) => a.arg_forces_disjoint(b),
            (NormalTy::Map { key: k1, value: v1 }, NormalTy::Map { key: k2, value: v2 }) => {
                k1.arg_forces_disjoint(k2) || v1.arg_forces_disjoint(v2)
            }
            (NormalTy::Future(v1, e1), NormalTy::Future(v2, e2)) => {
                v1.arg_forces_disjoint(v2) || e1.arg_forces_disjoint(e2)
            }

            (NormalTy::Tuple(xa), NormalTy::Tuple(xb)) => {
                xa.len() != xb.len() || xa.iter().zip(xb).any(|(x, y)| x.is_disjoint_from(y, ctx))
            }

            (NormalTy::Function { .. }, NormalTy::Function { .. }) => false,

            // A value's `eq` dispatches on its enum, so only *different* enums are
            // disjoint — a custom (or later-added) `Equals` on one enum could
            // equate distinct variants of it.
            (NormalTy::Enum(e), NormalTy::Enum(f))
            | (NormalTy::EnumVariant(e, _), NormalTy::EnumVariant(f, _))
            | (NormalTy::EnumVariant(e, _), NormalTy::Enum(f))
            | (NormalTy::Enum(f), NormalTy::EnumVariant(e, _)) => e != f,

            // Primitive literals: distinct values can never be equal under their
            // unoverridable built-in equality (two floats excluded: `NaN` and decimal
            // aliasing such as `1.0`/`1.00`).
            (NormalTy::Literal(x), NormalTy::Literal(y)) => {
                !matches!((x, y), (Literal::Float(_), Literal::Float(_))) && x != y
            }
            (NormalTy::Literal(lit), rhs) | (rhs, NormalTy::Literal(lit)) => {
                match rhs.head_category() {
                    Some(cat) => cat != Category::of_literal(lit),
                    None => false,
                }
            }

            _ => match (self.head_category(), other.head_category()) {
                (Some(x), Some(y)) => x != y,
                _ => false,
            },
        }
    }

    /// Whether this type pins its operand to a single value whose equality is the
    /// built-in reflexive one that the orphan rule forbids overriding — so two
    /// operands of this (same) type are unconditionally equal. Primitives' and
    /// `null`'s `Equals` can never be replaced; floats are excluded for
    /// `NaN`-safety.
    fn is_unoverridable_singleton(&self) -> bool {
        matches!(
            self,
            NormalTy::Null
                | NormalTy::Literal(
                    Literal::Int(_) | Literal::Bigint(_) | Literal::String(_) | Literal::Bool(_)
                )
        )
    }
}

macro_rules! family_head_category {
    ($ty:expr, $($member:ident)::+ $(, $none:pat)*) => {
        Some(match $ty {
            $($member)::+::Int => Category::Int,
            $($member)::+::Bigint => Category::Bigint,
            $($member)::+::Float => Category::Float,
            $($member)::+::String => Category::String,
            $($member)::+::Bool => Category::Bool,
            $($member)::+::Literal(lit, _) => Category::of_literal(lit),
            $($member)::+::Null => Category::Null,
            $($member)::+::Uint8Array => Category::Uint8Array,
            $($member)::+::Type => Category::Type,
            $($member)::+::Resource => Category::Resource,
            $($member)::+::PromptAst => Category::PromptAst,
            $($member)::+::Class(..) => Category::Class,
            $($member)::+::List(_) => Category::List,
            $($member)::+::Map { .. } => Category::Map,
            $($member)::+::Enum(_) | $($member)::+::EnumVariant(..) => Category::Enum,
            $($member)::+::Function { .. } => Category::Function,
            $($member)::+::Future(..) => Category::Future,
            $($member)::+::Interface(..)
            | $($member)::+::Tuple(_)
            | $($member)::+::Union(_)
            | $($member)::+::TypeAlias(_)
            | $($member)::+::TypeVar(_)
            | $($member)::+::AssociatedTypeProjection { .. }
            | $($member)::+::Unknown
            | $($member)::+::Never
            | $($member)::+::Error
            $(| $none)* => return None,
        })
    };
}

impl Category {
    fn of_literal(lit: &Literal) -> Category {
        match lit {
            Literal::Int(_) => Category::Int,
            Literal::Bigint(_) => Category::Bigint,
            Literal::Float(_) => Category::Float,
            Literal::String(_) => Category::String,
            Literal::Bool(_) => Category::Bool,
        }
    }

    /// The category of a head that canonicalization keeps, read before
    /// canonicalizing: the [`Ty`] twin of [`NormalTy::head_category`]. `None`
    /// for a head canonicalization can rewrite into another kind (an alias, a
    /// union, a projection), one a context-driven rule relates across kinds
    /// (an interface, a type variable), and the sentinels (`unknown`, `never`,
    /// the error type).
    fn of_head<H: Head>(ty: &Ty<H>) -> Option<Category> {
        family_head_category!(ty, Ty)
    }

    fn of_interned_head(ty: &interned::InferTy) -> Option<Category> {
        match ty {
            interned::InferTy::FreshEnumVariant(..) => Some(Category::Enum),
            _ => family_head_category!(
                ty,
                interned::InferTy,
                interned::InferTy::InferVar { .. } | interned::InferTy::FreshEnumVariant(..)
            ),
        }
    }
}

/// Phase parameter of [`NormalTy`]: selects the μ-binder representation, so a
/// cross-phase term is *unrepresentable* — a named binder cannot occur inside a
/// canonical form, nor a de Bruijn index inside the `from_ty` intermediate, and
/// the only way from one phase to the other is the strict, total conversion
/// [`NormalTy::resolve_binders`].
trait MuPhase<H: Head> {
    type Binder: Clone + std::fmt::Debug + PartialEq + Eq + PartialOrd + Ord + std::hash::Hash;
    type Var: Clone + std::fmt::Debug + PartialEq + Eq + PartialOrd + Ord + std::hash::Hash;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Named {}

impl<H: Head> MuPhase<H> for Named {
    type Binder = H;
    type Var = H;
}

/// The canonical phase: back-references are de Bruijn indices — so the derived
/// equality on canonical forms *is* α-equivalence (`type A = int | A[]` and
/// `type B = int | B[]` share one canonical form) — and binders carry only the
/// equality-transparent [`MuDisplay`] payload for rendering.
///
/// INVARIANT (closed-term): a canonical form at a public boundary is closed —
/// every `RecVar(i)` has more than `i` enclosing `Mu`s. Unfolding
/// ([`NormalTy::unfold`]) therefore substitutes a *closed* term for the
/// outermost binder, which needs no index shifting and keeps derived-`==`
/// assumption probes exact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
enum Canonical {}

impl<H: Head> MuPhase<H> for Canonical {
    type Binder = MuDisplay<H>;
    type Var = u32;
}

/// Normalized structural type: aliases resolved, attributes and literal
/// freshness erased, recursion made explicit with μ-binders (representation per
/// phase `P` — see [`MuPhase`]). The default phase is [`Canonical`]: bare
/// `NormalTy` throughout the algebra means the canonical form, and only the
/// short-lived `from_ty` intermediate spells its phase (`NormalTy<H, Named>`).
///
/// Ordering (`PartialOrd`/`Ord`) is the canonical sort key for union members; it
/// has no semantic meaning beyond producing a deterministic canonical form.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum NormalTy<H: Head = DefaultCompilerHead, P: MuPhase<H> = Canonical> {
    Int,
    Bigint,
    Float,
    String,
    Bool,
    Null,
    Uint8Array,
    Type,
    Resource,
    PromptAst,
    Literal(Literal),
    Class(H, Vec<NormalTy<H, P>>),
    Interface(H, Vec<NormalTy<H, P>>, Vec<(Name, NormalTy<H, P>)>),
    Enum(H),
    EnumVariant(H, Name),
    List(Box<NormalTy<H, P>>),
    Map {
        key: Box<NormalTy<H, P>>,
        value: Box<NormalTy<H, P>>,
    },
    Union(Vec<NormalTy<H, P>>),
    Tuple(Vec<NormalTy<H, P>>),
    Function {
        kind: ClosureKind,
        params: Vec<NormalParam<H, P>>,
        ret: Box<NormalTy<H, P>>,
        lends: Option<LendsClauseTy>,
        throws: Box<NormalTy<H, P>>,
    },
    Future(Box<NormalTy<H, P>>, Box<NormalTy<H, P>>),
    AssociatedTypeProjection {
        base: Box<NormalTy<H, P>>,
        interface: Box<NormalTy<H, P>>,
        member: Name,
    },
    Mu {
        binder: P::Binder,
        body: Box<NormalTy<H, P>>,
    },
    RecVar(P::Var),
    TypeVar(ParamTy),
    OpaqueAlias(H),
    Never,
    Unknown,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
struct NormalParam<H: Head, P: MuPhase<H> = Canonical> {
    name: Option<Name>,
    ty: NormalTy<H, P>,
    mode: FunctionParamMode,
    ownership: ParamOwnership,
}

/// Display payload of a canonical μ-binder ([`NormalTy::Mu`] at [`Canonical`]).
///
/// `rendered` is the whole μ-subterm as a [`Ty`] — surface syntax has no binder,
/// so recursion is spelled via alias names — and is what [`NormalTy::into_ty`]
/// emits for the binder (it never descends into the body). Two producers:
///
/// - [`NormalTy::resolve_binders`] fills the **legacy** rendering (the body with
///   back-references spelled as alias names — the historical `normalize` output),
///   which pre-μ-canonicalization fact-oracle calls observe during bottom-up
///   absorption of closed μ members.
/// - The μ-canonicalization automaton ([`super::normalize::mu`]) replaces it with
///   the **named-cut** rendering (recursion folded to alias names at every named
///   cycle state), the canonical output form.
///
/// `name` is the alias whose expansion introduced the binder — `None` only for
/// automaton read-back binders that land on a cycle state no alias denotes (e.g.
/// the list state of `A[]` for `type A = int | A[]`); such a binder is exactly
/// why `rendered` must be precomputed (no single alias name can spell it).
///
/// **Equality-transparent by design**: all values compare equal, order equal, and
/// hash identically, so the derived `PartialEq`/`Ord`/`Hash` on [`NormalTy`] see
/// only the de Bruijn structure — canonical equality *is* α-equivalence, and the
/// rendering (which necessarily picks concrete alias names) can never split it.
/// This is the same discipline as spans ignored by AST equality: a description of
/// the value, not part of it.
#[derive(Debug, Clone)]
struct MuDisplay<H: Head> {
    name: Option<H>,
    rendered: Box<Ty<H>>,
}

impl<H: Head> PartialEq for MuDisplay<H> {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl<H: Head> Eq for MuDisplay<H> {}

impl<H: Head> PartialOrd for MuDisplay<H> {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl<H: Head> Ord for MuDisplay<H> {
    fn cmp(&self, _other: &Self) -> std::cmp::Ordering {
        std::cmp::Ordering::Equal
    }
}

impl<H: Head> std::hash::Hash for MuDisplay<H> {
    fn hash<S: std::hash::Hasher>(&self, _state: &mut S) {}
}

impl<H: Head> NormalTy<H, Named> {
    fn enum_variant<C: TypeContext<H>>(name: &H, variant: &Name, ctx: &C) -> Self {
        match ctx.enum_variants(name).as_deref() {
            Some([only]) if only == variant => NormalTy::Enum(name.clone()),
            _ => NormalTy::EnumVariant(name.clone(), variant.clone()),
        }
    }

    fn from_ty<C: TypeContext<H>>(
        ty: &Ty<H>,
        ctx: &C,
        expanding: &mut HashSet<H>,
        fuel: u32,
    ) -> NormalTy<H, Named> {
        match ty {
            Ty::Int => NormalTy::Int,
            Ty::Bigint => NormalTy::Bigint,
            Ty::Float => NormalTy::Float,
            Ty::String => NormalTy::String,
            Ty::Bool => NormalTy::Bool,
            Ty::Null => NormalTy::Null,
            Ty::Uint8Array => NormalTy::Uint8Array,
            Ty::Type => NormalTy::Type,
            Ty::Resource => NormalTy::Resource,
            Ty::PromptAst => NormalTy::PromptAst,
            Ty::Unknown => NormalTy::Unknown,
            Ty::Never => NormalTy::Never,
            // No `Infer` arm: the finalized `Ty` this oracle ingests cannot
            // represent a `_` hole (holes live in `LoweringTy` only), so the
            // old "hole reached normalization" unreachable! is now enforced by
            // the type system. Normalizing a hole would be unsound — a
            // "matches-anything" sentinel falsely equates `Box<int>` with
            // `Box<string>` through `Box<_>` — so the axis split is what makes
            // that unsoundness unrepresentable rather than merely checked.
            Ty::Error => NormalTy::Error,
            Ty::Literal(lit, _freshness) => NormalTy::Literal(lit.clone()),
            Ty::Class(qn, args) => {
                NormalTy::Class(qn.clone(), Self::from_tys(args, ctx, expanding, fuel))
            }
            Ty::Interface(qn, args, bindings) => {
                let mut bindings: Vec<_> = bindings
                    .iter()
                    .map(|(name, ty)| (name.clone(), Self::from_ty(ty, ctx, expanding, fuel)))
                    .collect();
                bindings.sort_by(|(a, _), (b, _)| a.cmp(b));
                NormalTy::Interface(
                    qn.clone(),
                    Self::from_tys(args, ctx, expanding, fuel),
                    bindings,
                )
            }
            Ty::Enum(qn) => NormalTy::Enum(qn.clone()),
            Ty::EnumVariant(qn, v) => Self::enum_variant(qn, v, ctx),
            Ty::List(inner) => NormalTy::List(Box::new(Self::from_ty(inner, ctx, expanding, fuel))),
            Ty::Map { key, value, .. } => NormalTy::Map {
                key: Box::new(Self::from_ty(key, ctx, expanding, fuel)),
                value: Box::new(Self::from_ty(value, ctx, expanding, fuel)),
            },
            Ty::Union(members) => NormalTy::Union(Self::from_tys(members, ctx, expanding, fuel)),
            Ty::Tuple(elements) => NormalTy::Tuple(Self::from_tys(elements, ctx, expanding, fuel)),
            Ty::Function {
                kind,
                params,
                ret,
                lends,
                throws,
            } => NormalTy::Function {
                kind: *kind,
                params: params
                    .iter()
                    .map(|p| NormalParam {
                        name: p.name.clone(),
                        ty: Self::from_ty(&p.ty, ctx, expanding, fuel),
                        mode: p.mode,
                        ownership: p.ownership,
                    })
                    .collect(),
                ret: Box::new(Self::from_ty(ret, ctx, expanding, fuel)),
                lends: lends.clone(),
                throws: Box::new(Self::from_ty(throws, ctx, expanding, fuel)),
            },
            Ty::Future(value, error) => NormalTy::Future(
                Box::new(Self::from_ty(value, ctx, expanding, fuel)),
                Box::new(Self::from_ty(error, ctx, expanding, fuel)),
            ),
            Ty::TypeVar(name) => NormalTy::TypeVar(name.clone()),
            Ty::AssociatedTypeProjection {
                base,
                interface,
                member,
                ..
            } => {
                if fuel > 0
                    && let ProjectionStep::Reduced(reduced) =
                        ctx.project(base, interface, member, fuel)
                {
                    return Self::from_ty(&reduced, ctx, expanding, fuel - 1);
                }
                NormalTy::AssociatedTypeProjection {
                    base: Box::new(Self::from_ty(base, ctx, expanding, fuel)),
                    interface: Box::new(Self::from_ty(&interface.to_ty(), ctx, expanding, fuel)),
                    member: member.clone(),
                }
            }
            Ty::TypeAlias(qn) => {
                if expanding.contains(qn) {
                    return NormalTy::RecVar(qn.clone());
                }
                let Some(def) = ctx.alias_def(qn) else {
                    return NormalTy::OpaqueAlias(qn.clone());
                };
                expanding.insert(qn.clone());
                let body = Self::from_ty(&def, ctx, expanding, fuel);
                expanding.remove(qn);
                if body.mentions_rec_var(qn) {
                    NormalTy::Mu {
                        binder: qn.clone(),
                        body: Box::new(body),
                    }
                } else {
                    body
                }
            }
        }
    }

    fn from_tys<C: TypeContext<H>>(
        tys: &[Ty<H>],
        ctx: &C,
        expanding: &mut HashSet<H>,
        fuel: u32,
    ) -> Vec<NormalTy<H, Named>> {
        tys.iter()
            .map(|t| Self::from_ty(t, ctx, expanding, fuel))
            .collect()
    }

    fn mentions_rec_var(&self, var: &H) -> bool {
        match self {
            NormalTy::RecVar(v) => v == var,
            NormalTy::Mu { binder: v, body } => v != var && body.mentions_rec_var(var),
            NormalTy::Class(_, args) => args.iter().any(|a| a.mentions_rec_var(var)),
            NormalTy::Interface(_, args, bindings) => {
                args.iter().any(|a| a.mentions_rec_var(var))
                    || bindings.iter().any(|(_, t)| t.mentions_rec_var(var))
            }
            NormalTy::List(inner) => inner.mentions_rec_var(var),
            NormalTy::Map { key, value } => {
                key.mentions_rec_var(var) || value.mentions_rec_var(var)
            }
            NormalTy::Union(members) | NormalTy::Tuple(members) => {
                members.iter().any(|m| m.mentions_rec_var(var))
            }
            NormalTy::Function {
                params,
                ret,
                throws,
                ..
            } => {
                params.iter().any(|p| p.ty.mentions_rec_var(var))
                    || ret.mentions_rec_var(var)
                    || throws.mentions_rec_var(var)
            }
            NormalTy::Future(value, error) => {
                value.mentions_rec_var(var) || error.mentions_rec_var(var)
            }
            NormalTy::AssociatedTypeProjection {
                base, interface, ..
            } => base.mentions_rec_var(var) || interface.mentions_rec_var(var),
            NormalTy::Int
            | NormalTy::Bigint
            | NormalTy::Float
            | NormalTy::String
            | NormalTy::Bool
            | NormalTy::Null
            | NormalTy::Uint8Array
            | NormalTy::Type
            | NormalTy::Resource
            | NormalTy::PromptAst
            | NormalTy::Literal(_)
            | NormalTy::Enum(_)
            | NormalTy::EnumVariant(_, _)
            | NormalTy::TypeVar(_)
            | NormalTy::OpaqueAlias(_)
            | NormalTy::Never
            | NormalTy::Unknown
            | NormalTy::Error => false,
        }
    }

    /// Render a named-phase term as a [`Ty`], with every binder dropped and every
    /// back-reference spelled as its alias name — the historical `normalize`
    /// output shape. This fills the *interim* [`MuDisplay::rendered`] payload in
    /// [`Self::resolve_binders`]: it is what fact-oracle calls
    /// (`implements_interface`, `interface_requires`) observe when bottom-up
    /// absorption compares a closed μ member, keeping their view identical to the
    /// pre-μ-canonicalization behavior. The automaton replaces it with the
    /// canonical named-cut rendering.
    fn legacy_render(&self) -> Ty<H> {
        match self {
            NormalTy::Int => Ty::Int,
            NormalTy::Bigint => Ty::Bigint,
            NormalTy::Float => Ty::Float,
            NormalTy::String => Ty::String,
            NormalTy::Bool => Ty::Bool,
            NormalTy::Null => Ty::Null,
            NormalTy::Uint8Array => Ty::Uint8Array,
            NormalTy::Type => Ty::Type,
            NormalTy::Resource => Ty::Resource,
            NormalTy::PromptAst => Ty::PromptAst,
            NormalTy::Unknown => Ty::Unknown,
            NormalTy::Never => Ty::Never,
            NormalTy::Error => Ty::Error,
            NormalTy::Literal(lit) => Ty::Literal(lit.clone(), crate::Freshness::Regular),
            NormalTy::Class(qn, args) => Ty::Class(
                qn.clone(),
                args.iter().map(NormalTy::legacy_render).collect(),
            ),
            NormalTy::Interface(qn, args, bindings) => Ty::Interface(
                qn.clone(),
                args.iter().map(NormalTy::legacy_render).collect(),
                bindings
                    .iter()
                    .map(|(name, ty)| (name.clone(), ty.legacy_render()))
                    .collect(),
            ),
            NormalTy::Enum(qn) => Ty::Enum(qn.clone()),
            NormalTy::EnumVariant(qn, v) => Ty::EnumVariant(qn.clone(), v.clone()),
            NormalTy::List(inner) => Ty::List(Box::new(inner.legacy_render())),
            NormalTy::Map { key, value } => Ty::Map {
                key: Box::new(key.legacy_render()),
                value: Box::new(value.legacy_render()),
            },
            NormalTy::Union(members) => {
                Ty::Union(members.iter().map(NormalTy::legacy_render).collect())
            }
            NormalTy::Tuple(elements) => {
                Ty::Tuple(elements.iter().map(NormalTy::legacy_render).collect())
            }
            NormalTy::Function {
                kind,
                params,
                ret,
                lends,
                throws,
            } => Ty::Function {
                kind: *kind,
                params: params
                    .iter()
                    .map(|p| FunctionParamTy {
                        name: p.name.clone(),
                        ty: p.ty.legacy_render(),
                        mode: p.mode,
                        ownership: p.ownership,
                    })
                    .collect(),
                ret: Box::new(ret.legacy_render()),
                lends: lends.clone(),
                throws: Box::new(throws.legacy_render()),
            },
            NormalTy::Future(value, error) => Ty::Future(
                Box::new(value.legacy_render()),
                Box::new(error.legacy_render()),
            ),
            NormalTy::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => Ty::AssociatedTypeProjection {
                base: Box::new(base.legacy_render()),
                interface: Box::new(match &**interface {
                    NormalTy::Interface(name, generics, bindings) => Interface {
                        name: name.clone(),
                        generics: generics.iter().map(NormalTy::legacy_render).collect(),
                        associated_types: bindings
                            .iter()
                            .map(|(name, ty)| (name.clone(), ty.legacy_render()))
                            .collect(),
                    },
                    _ => unreachable!("projection qualifier is an interface"),
                }),
                member: member.clone(),
            },
            NormalTy::TypeVar(name) => Ty::TypeVar(name.clone()),
            NormalTy::Mu { body, .. } => body.legacy_render(),
            NormalTy::RecVar(qn) | NormalTy::OpaqueAlias(qn) => Ty::TypeAlias(qn.clone()),
        }
    }

    /// Strictly convert the `from_ty` intermediate to the canonical de Bruijn
    /// phase (the only path between the phases): each back-reference becomes the
    /// distance to its binder, each binder keeps its alias name as the
    /// equality-transparent display payload, and `saw_mu` reports whether any
    /// binder was emitted (the recursive-type slow-path flag).
    ///
    /// This runs on the *completed* named term, where binder-hood is already
    /// decided — computing indices during `from_ty` itself would be off by one
    /// whenever an intervening alias expansion turns out not to bind (mutual
    /// recursion), because `from_ty` only wraps a binder after seeing the whole
    /// body.
    fn resolve_binders(self, stack: &mut Vec<H>, saw_mu: &mut bool) -> NormalTy<H> {
        match self {
            NormalTy::Mu { binder, body } => {
                // `from_ty` wraps a binder only when the body mentions it, and
                // nothing between `from_ty` and this conversion can remove a
                // back-reference — so a vacuous binder is a bug, not a case.
                debug_assert!(
                    body.mentions_rec_var(&binder),
                    "from_ty emitted a vacuous μ-binder"
                );
                *saw_mu = true;
                let display = MuDisplay {
                    name: Some(binder.clone()),
                    rendered: Box::new(body.legacy_render()),
                };
                stack.push(binder);
                let body = body.resolve_binders(stack, saw_mu);
                stack.pop();
                NormalTy::Mu {
                    binder: display,
                    body: Box::new(body),
                }
            }
            NormalTy::RecVar(qn) => {
                let index = stack
                    .iter()
                    .rev()
                    .position(|v| *v == qn)
                    .unwrap_or_else(|| {
                        unreachable!(
                            "from_ty emits a RecVar only while its alias is on the \
                             expanding path, so its binder is on the stack"
                        )
                    });
                NormalTy::RecVar(index as u32)
            }
            NormalTy::Class(qn, args) => NormalTy::Class(
                qn,
                args.into_iter()
                    .map(|a| a.resolve_binders(stack, saw_mu))
                    .collect(),
            ),
            NormalTy::Interface(qn, args, bindings) => NormalTy::Interface(
                qn,
                args.into_iter()
                    .map(|a| a.resolve_binders(stack, saw_mu))
                    .collect(),
                bindings
                    .into_iter()
                    .map(|(n, t)| (n, t.resolve_binders(stack, saw_mu)))
                    .collect(),
            ),
            NormalTy::List(inner) => NormalTy::List(Box::new(inner.resolve_binders(stack, saw_mu))),
            NormalTy::Map { key, value } => NormalTy::Map {
                key: Box::new(key.resolve_binders(stack, saw_mu)),
                value: Box::new(value.resolve_binders(stack, saw_mu)),
            },
            NormalTy::Union(members) => NormalTy::Union(
                members
                    .into_iter()
                    .map(|m| m.resolve_binders(stack, saw_mu))
                    .collect(),
            ),
            NormalTy::Tuple(elements) => NormalTy::Tuple(
                elements
                    .into_iter()
                    .map(|e| e.resolve_binders(stack, saw_mu))
                    .collect(),
            ),
            NormalTy::Function {
                kind,
                params,
                ret,
                lends,
                throws,
            } => NormalTy::Function {
                kind,
                params: params
                    .into_iter()
                    .map(|p| NormalParam {
                        name: p.name,
                        ty: p.ty.resolve_binders(stack, saw_mu),
                        mode: p.mode,
                        ownership: p.ownership,
                    })
                    .collect(),
                ret: Box::new(ret.resolve_binders(stack, saw_mu)),
                lends,
                throws: Box::new(throws.resolve_binders(stack, saw_mu)),
            },
            NormalTy::Future(value, error) => NormalTy::Future(
                Box::new(value.resolve_binders(stack, saw_mu)),
                Box::new(error.resolve_binders(stack, saw_mu)),
            ),
            NormalTy::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => NormalTy::AssociatedTypeProjection {
                base: Box::new(base.resolve_binders(stack, saw_mu)),
                interface: Box::new(interface.resolve_binders(stack, saw_mu)),
                member,
            },
            NormalTy::Int => NormalTy::Int,
            NormalTy::Bigint => NormalTy::Bigint,
            NormalTy::Float => NormalTy::Float,
            NormalTy::String => NormalTy::String,
            NormalTy::Bool => NormalTy::Bool,
            NormalTy::Null => NormalTy::Null,
            NormalTy::Uint8Array => NormalTy::Uint8Array,
            NormalTy::Type => NormalTy::Type,
            NormalTy::Resource => NormalTy::Resource,
            NormalTy::PromptAst => NormalTy::PromptAst,
            NormalTy::Literal(lit) => NormalTy::Literal(lit),
            NormalTy::Enum(qn) => NormalTy::Enum(qn),
            NormalTy::EnumVariant(qn, v) => NormalTy::EnumVariant(qn, v),
            NormalTy::TypeVar(name) => NormalTy::TypeVar(name),
            NormalTy::OpaqueAlias(qn) => NormalTy::OpaqueAlias(qn),
            NormalTy::Never => NormalTy::Never,
            NormalTy::Unknown => NormalTy::Unknown,
            NormalTy::Error => NormalTy::Error,
        }
    }
}

impl<H: Head> NormalTy<H> {
    fn canonicalize<C: TypeContext<H>>(
        self,
        ctx: &C,
        saw_mu: bool,
        assumptions: &mut HashSet<(NormalTy<H>, NormalTy<H>)>,
    ) -> NormalTy<H> {
        match self {
            NormalTy::Class(qn, args) => NormalTy::Class(
                qn,
                args.into_iter()
                    .map(|a| a.canonicalize(ctx, saw_mu, assumptions))
                    .collect(),
            ),
            NormalTy::Interface(qn, args, bindings) => {
                let mut bindings: Vec<_> = bindings
                    .into_iter()
                    .map(|(name, ty)| (name, ty.canonicalize(ctx, saw_mu, assumptions)))
                    .collect();
                bindings.sort_by(|(a, _), (b, _)| a.cmp(b));
                NormalTy::Interface(
                    qn,
                    args.into_iter()
                        .map(|a| a.canonicalize(ctx, saw_mu, assumptions))
                        .collect(),
                    bindings,
                )
            }
            NormalTy::List(inner) => {
                NormalTy::List(Box::new(inner.canonicalize(ctx, saw_mu, assumptions)))
            }
            NormalTy::Map { key, value } => NormalTy::Map {
                key: Box::new(key.canonicalize(ctx, saw_mu, assumptions)),
                value: Box::new(value.canonicalize(ctx, saw_mu, assumptions)),
            },
            NormalTy::Future(value, error) => NormalTy::Future(
                Box::new(value.canonicalize(ctx, saw_mu, assumptions)),
                Box::new(error.canonicalize(ctx, saw_mu, assumptions)),
            ),
            NormalTy::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => NormalTy::AssociatedTypeProjection {
                base: Box::new(base.canonicalize(ctx, saw_mu, assumptions)),
                interface: Box::new(interface.canonicalize(ctx, saw_mu, assumptions)),
                member,
            },
            NormalTy::Function {
                kind,
                params,
                ret,
                lends,
                throws,
            } => {
                // Required params are positional (names erased, order preserved);
                // optional params are keyed by name (order-insensitive, sorted).
                let mut required = Vec::new();
                let mut optional = Vec::new();
                for p in params {
                    let ty = p.ty.canonicalize(ctx, saw_mu, assumptions);
                    match p.mode {
                        FunctionParamMode::Required => required.push(NormalParam {
                            name: None,
                            ty,
                            mode: FunctionParamMode::Required,
                            ownership: p.ownership,
                        }),
                        FunctionParamMode::Optional => optional.push(NormalParam {
                            name: p.name,
                            ty,
                            mode: FunctionParamMode::Optional,
                            ownership: p.ownership,
                        }),
                    }
                }
                optional.sort();
                required.extend(optional);
                NormalTy::Function {
                    kind,
                    params: required,
                    ret: Box::new(ret.canonicalize(ctx, saw_mu, assumptions)),
                    lends,
                    throws: Box::new(throws.canonicalize(ctx, saw_mu, assumptions)),
                }
            }
            // A binder stays put here even if an algebra step strands it —
            // `unknown`-absorption can swallow a whole union including its
            // back-references, leaving a μ over a body that no longer mentions
            // it. That is harmless: the automaton's read-back emits binders only
            // for states that are actually back-referenced, so a vacuous binder
            // self-heals downstream.
            NormalTy::Mu { binder, body } => NormalTy::Mu {
                binder,
                body: Box::new(body.canonicalize(ctx, saw_mu, assumptions)),
            },
            NormalTy::Union(members) => {
                let members = members
                    .into_iter()
                    .map(|m| m.canonicalize(ctx, saw_mu, assumptions))
                    .collect();
                Self::canonicalize_union(members, ctx, saw_mu, assumptions)
            }
            NormalTy::Tuple(elements) => {
                let elements: Vec<_> = elements
                    .into_iter()
                    .map(|e| e.canonicalize(ctx, saw_mu, assumptions))
                    .collect();
                if elements.iter().any(|e| matches!(e, NormalTy::Never)) {
                    NormalTy::Never
                } else {
                    NormalTy::Tuple(elements)
                }
            }
            leaf @ (NormalTy::Int
            | NormalTy::Bigint
            | NormalTy::Float
            | NormalTy::String
            | NormalTy::Bool
            | NormalTy::Null
            | NormalTy::Uint8Array
            | NormalTy::Type
            | NormalTy::Resource
            | NormalTy::PromptAst
            | NormalTy::Literal(_)
            | NormalTy::Enum(_)
            | NormalTy::EnumVariant(..)
            | NormalTy::RecVar(_)
            | NormalTy::TypeVar(_)
            | NormalTy::OpaqueAlias(_)
            | NormalTy::Never
            | NormalTy::Unknown
            | NormalTy::Error) => leaf,
        }
    }

    /// Invariant-position compatibility for a generic type argument: the two
    /// types must be mutual subtypes (i.e. equivalent). Generic constructors —
    /// classes, lists, maps, futures, interface-existentials — are invariant in
    /// BAML (type arguments are real instance data), so `T<A>` relates to `T<B>`
    /// only when every `A`/`B` pair is compatible here.
    ///
    /// The error-recovery sentinel (`Error`) satisfies this either way via
    /// [`Self::is_subtype_of`]'s bidirectional escape, so an erroneous argument
    /// still matches anything. The `unknown` top type does *not* — it is a real,
    /// distinct argument (`Box<unknown>` is not `Box<int>`).
    fn invariant_compatible<C: TypeContext<H>>(
        &self,
        other: &NormalTy<H>,
        ctx: &C,
        assumptions: &mut HashSet<(NormalTy<H>, NormalTy<H>)>,
    ) -> bool {
        self.is_subtype_of(other, ctx, assumptions) && other.is_subtype_of(self, ctx, assumptions)
    }

    /// Whether pin `(member, value)` required of `var <: qn<args, …>` is *tautological* —
    /// the value is `var`'s own projection of that same member through that same
    /// interface, `(var as qn<args>).member`. Any `var` implementing `qn<args>` satisfies
    /// it definitionally, so the [`Self::is_subtype_of`] type-variable arm strips it
    /// before delegating to the variable's bounds. Extra pins on the projection's own
    /// qualifier don't disqualify: a qualifier narrows which interface view is meant, it
    /// never changes the member's value.
    fn pin_is_tautological<C: TypeContext<H>>(
        var: &ParamTy,
        qn: &H,
        args: &[NormalTy<H>],
        pin: &(Name, NormalTy<H>),
        ctx: &C,
        assumptions: &mut HashSet<(NormalTy<H>, NormalTy<H>)>,
    ) -> bool {
        let (member, value) = pin;
        let NormalTy::AssociatedTypeProjection {
            base,
            interface: iface,
            member: proj_member,
        } = value
        else {
            return false;
        };
        proj_member == member
            && matches!(&**base, NormalTy::TypeVar(base_var) if base_var == var)
            && matches!(&**iface, NormalTy::Interface(iface_qn, iface_args, _)
                if iface_qn == qn
                    && iface_args.len() == args.len()
                    && iface_args
                        .iter()
                        .zip(args)
                        .all(|(a, b)| a.invariant_compatible(b, ctx, assumptions)))
    }

    /// Equirecursive subtyping with co-inductive assumptions. Operands must
    /// already be canonical.
    ///
    /// Purely structural except for the nominal facts drawn from the context
    /// (`C <: I`, `A <: B` via requires, `T <: I` via bound). There are no
    /// representation-changing coercions: `int` is a subtype of neither `bigint`
    /// nor `float`; the only widenings are literal-into-base and variant-into-enum.
    fn is_subtype_of<C: TypeContext<H>>(
        &self,
        sup: &NormalTy<H>,
        ctx: &C,
        assumptions: &mut HashSet<(NormalTy<H>, NormalTy<H>)>,
    ) -> bool {
        if self == sup {
            return true;
        }
        if matches!(self, NormalTy::Never) {
            return true;
        }
        if matches!(sup, NormalTy::Unknown) {
            return true;
        }
        if matches!(self, NormalTy::Unknown) {
            return false;
        }
        if matches!(self, NormalTy::Error) || matches!(sup, NormalTy::Error) {
            return true;
        }

        // ── Termination argument ──────────────────────────────────────────
        // The co-inductive assumption set exists *only* to terminate cycles,
        // and a cycle can only arise through an arm that *expands* (regenerates)
        // a type rather than descending into a strictly-smaller subterm:
        //   * μ-unfolding — `unfold` can reproduce the same pair (`(_, Mu)` on
        //     the right, `(Mu, _)` on the left);
        //   * a `TypeVar` / `AssociatedTypeProjection` on the left — its bound is
        //     looked up through the context and may mention the variable itself.
        // Every *structural* arm (unions, invariant containers, functions,
        // literals, enum-variant, the nominal interface facts) either recurses
        // into a strictly-smaller subterm of a finite regular tree or is
        // terminal, so those arms terminate WITHOUT any assumption bookkeeping.
        // Any infinite derivation must therefore pass through an expanding arm
        // infinitely often, and the pairs seen at those arms are drawn from the
        // finite subterm closure of the (regular) operands — so recording pairs
        // only at the expanding arms still guarantees a repeat is detected and
        // the recursion is capped. Restricting the bookkeeping this way spares
        // the deep `NormalTy` clone + full-tree hash on the millions of purely
        // structural steps, which profiling showed dominated subtype-checking
        // cost (this is now the *only* equivalence path post-unification).
        let expanding = matches!(
            self,
            NormalTy::Mu { .. } | NormalTy::TypeVar(_) | NormalTy::AssociatedTypeProjection { .. }
        ) || matches!(sup, NormalTy::Mu { .. });
        if !expanding {
            return self.is_subtype_of_inner(sup, ctx, assumptions);
        }
        // On the (few) expanding arms, probe by linear scan rather than cloning
        // to hash: the pairs on the current path are bounded by the
        // expanding-arm recursion depth, so a scan beats hashing the whole tree.
        if assumptions.iter().any(|(a, b)| a == self && b == sup) {
            return true;
        }
        let pair = (self.clone(), sup.clone());
        assumptions.insert(pair.clone());
        let result = self.is_subtype_of_inner(sup, ctx, assumptions);
        assumptions.remove(&pair);
        result
    }

    /// The structural rules of [`Self::is_subtype_of`]. Callers MUST go through
    /// `is_subtype_of`, which owns the reflexivity / sentinel fast paths and the
    /// co-inductive assumption bookkeeping (only performed on the expanding
    /// arms — see the termination argument there).
    fn is_subtype_of_inner<C: TypeContext<H>>(
        &self,
        sup: &NormalTy<H>,
        ctx: &C,
        assumptions: &mut HashSet<(NormalTy<H>, NormalTy<H>)>,
    ) -> bool {
        match (self, sup) {
            (NormalTy::Mu { .. }, _) => self.unfold().is_subtype_of(sup, ctx, assumptions),
            (_, NormalTy::Mu { .. }) => self.is_subtype_of(&sup.unfold(), ctx, assumptions),

            // Union decomposition. `Union <: T` must precede `T <: Union` so a
            // union on the left is not mistaken for a single member of the right.
            (NormalTy::Union(members), _) => members
                .iter()
                .all(|m| m.is_subtype_of(sup, ctx, assumptions)),
            (_, NormalTy::Union(members)) => members
                .iter()
                .any(|m| self.is_subtype_of(m, ctx, assumptions)),

            // A type variable is a subtype of `sup` if *any* of its bounds is.
            // The bounds are a conjunction (Rust's `T: A + B`): a value filling
            // `T` implements every listed interface, so it suffices that one bound
            // already proves membership in `sup`. (Same-var reflexivity and
            // `T <: T | U` are handled by the rules above.)
            //
            // When `sup` is an interface, a *tautological* pin — one that merely names
            // the variable's own member under that same interface, `T <:
            // I<m = (T as I).m>` — is stripped first: any `T: I` satisfies it
            // definitionally (Rust's `T: Iterator` proves `T: Iterator<Item =
            // <T as Iterator>::Item>`). Such pins arise when an interface's own
            // signature (`-> Iterator<Item = Self.Item>`) is realized at a rigid `Self`.
            (NormalTy::TypeVar(name), NormalTy::Interface(qn, args, pins))
                if pins.iter().any(|pin| {
                    Self::pin_is_tautological(name, qn, args, pin, ctx, assumptions)
                }) =>
            {
                let stripped = NormalTy::Interface(
                    qn.clone(),
                    args.clone(),
                    pins.iter()
                        .filter(|pin| {
                            !Self::pin_is_tautological(name, qn, args, pin, ctx, assumptions)
                        })
                        .cloned()
                        .collect(),
                );
                ctx.type_var_bound(name).iter().any(|bound| {
                    NormalTy::canonical_with(&bound.to_ty(), ctx, assumptions).is_subtype_of(
                        &stripped,
                        ctx,
                        assumptions,
                    )
                }) || match &stripped {
                    NormalTy::Interface(sqn, sargs, spins) => ctx
                        .interface_has_unconditional_default(&Self::interface_constraint(
                            sqn, sargs, spins,
                        )),
                    _ => false,
                }
            }
            (NormalTy::TypeVar(name), _) => {
                ctx.type_var_bound(name).iter().any(|bound| {
                    NormalTy::canonical_with(&bound.to_ty(), ctx, assumptions).is_subtype_of(
                        sup,
                        ctx,
                        assumptions,
                    )
                }) || match sup {
                    NormalTy::Interface(qn, args, bindings) => ctx
                        .interface_has_unconditional_default(&Self::interface_constraint(
                            qn, args, bindings,
                        )),
                    _ => false,
                }
            }

            // A still-symbolic associated-type projection is a subtype of `sup` if
            // any of its associated type's declared bounds is — the projection
            // analogue of the `TypeVar` rule above. The projection always carries
            // its declaring interface; a realized-base projection is intended to be
            // resolved to a concrete type by an upstream pre-pass before reaching
            // here. Must precede the interface arms below, which would otherwise ask
            // `implements_interface` about a non-concrete projection.
            (
                NormalTy::AssociatedTypeProjection {
                    interface: iface,
                    member,
                    ..
                },
                _,
            ) => {
                (**iface).clone().into_interface().is_some_and(|i| {
                    ctx.associated_type_bound(&i, member.clone())
                        .iter()
                        .any(|bound| {
                            NormalTy::canonical_with(&bound.to_ty(), ctx, assumptions)
                                .is_subtype_of(sup, ctx, assumptions)
                        })
                }) || match sup {
                    NormalTy::Interface(qn, args, bindings) => ctx
                        .interface_has_unconditional_default(&Self::interface_constraint(
                            qn, args, bindings,
                        )),
                    _ => false,
                }
            }

            // `reflect.AnyClass` is compiler-derived for class values. The stdlib
            // blanket impl supplies default-method dispatch, but cannot define
            // membership by itself without also admitting primitives and
            // containers. Keep this before the general impl-registry arm so
            // static coercion and the VM's shared runtime type matcher agree.
            (sub, NormalTy::Interface(qn, _, _))
                if is_any_class(qn, ctx) && !matches!(sub, NormalTy::Interface(..)) =>
            {
                matches!(sub, NormalTy::Class(..))
            }

            // BEP-062 + Ownership: `reflect.AnyFunction`, `reflect.SharedFunction`,
            // `reflect.MutFunction`, and `reflect.OnceFunction` are compiler builtins
            // implemented automatically by function types, with parameter lists erased
            // and covariant `Returns`/`Throws` pins. `AnyFunction` accepts any closure
            // kind; each capability interface accepts only its exact closure kind.
            (
                NormalTy::Function {
                    kind, ret, throws, ..
                },
                NormalTy::Interface(qn, _, bindings),
            ) if function_interface_kind(qn, ctx).is_some() => {
                let expected = function_interface_kind(qn, ctx).expect("checked above");
                if matches!(expected, FunctionInterfaceKind::Exact(ek) if *kind != ek) {
                    return false;
                }
                let pin = |name: &str| {
                    bindings
                        .iter()
                        .find_map(|(n, ty)| (n.as_str() == name).then_some(ty))
                };
                pin("Returns").is_none_or(|r| ret.is_subtype_of(r, ctx, assumptions))
                    && pin("Throws").is_none_or(|t| throws.is_subtype_of(t, ctx, assumptions))
            }

            // BEP-062 + Ownership: function-interface subtyping.
            // - Each of `SharedFunction`, `MutFunction`, `OnceFunction` is a subtype of
            //   `AnyFunction` (and of itself), with covariant `Returns`/`Throws` pins.
            // - `SharedFunction`, `MutFunction`, and `OnceFunction` are pairwise disjoint
            //   (none is a subtype of another).
            (
                NormalTy::Interface(sub_qn, _, sub_bindings),
                NormalTy::Interface(sup_qn, _, sup_bindings),
            ) if function_interface_kind(sub_qn, ctx).is_some()
                && function_interface_kind(sup_qn, ctx).is_some() =>
            {
                let sub_k = function_interface_kind(sub_qn, ctx).expect("checked above");
                let sup_k = function_interface_kind(sup_qn, ctx).expect("checked above");
                if !(sup_k == FunctionInterfaceKind::Any || sub_k == sup_k) {
                    return false;
                }
                sup_bindings.iter().all(|(name, sup_pin)| {
                    match sub_bindings.iter().find(|(n, _)| n == name) {
                        Some((_, sub_pin)) => sub_pin.is_subtype_of(sup_pin, ctx, assumptions),
                        None => NormalTy::Unknown.is_subtype_of(sup_pin, ctx, assumptions),
                    }
                })
            }

            (sub, NormalTy::Interface(qn, args, bindings))
                if !matches!(sub, NormalTy::Interface(..)) =>
            {
                ctx.implements_interface(
                    &sub.clone().into_ty(),
                    &Self::interface_constraint(qn, args, bindings),
                )
            }
            (
                NormalTy::Interface(sub_qn, sub_args, sub_bindings),
                NormalTy::Interface(sup_qn, sup_args, sup_bindings),
            ) => ctx.interface_requires(
                &Self::interface_constraint(sub_qn, sub_args, sub_bindings),
                &Self::interface_constraint(sup_qn, sup_args, sup_bindings),
            ),

            // Generic arguments are invariant — for classes, lists, and maps
            // alike. This is load-bearing for soundness: with covariant elements
            // `list<Dog> <: list<Animal>` would hold, and mutating through the
            // `Animal` view could store a non-`Dog` (TYPE_SYSTEM.md §Variance). A
            // "hole" (inference placeholder) matches anything; otherwise the
            // arguments must be mutual subtypes (of which structural equality is
            // the special case). An empty `[]`/`{}` is given a concrete element
            // type at its inference site, so it needs no widening here.
            (NormalTy::Class(q1, a1), NormalTy::Class(q2, a2))
                if q1 == q2 && a1.len() == a2.len() =>
            {
                a1.iter()
                    .zip(a2.iter())
                    .all(|(a, b)| a.invariant_compatible(b, ctx, assumptions))
            }
            (NormalTy::List(a), NormalTy::List(b)) => a.invariant_compatible(b, ctx, assumptions),
            (NormalTy::Map { key: k1, value: v1 }, NormalTy::Map { key: k2, value: v2 }) => {
                k1.invariant_compatible(k2, ctx, assumptions)
                    && v1.invariant_compatible(v2, ctx, assumptions)
            }

            (NormalTy::Tuple(a), NormalTy::Tuple(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .zip(b.iter())
                        .all(|(x, y)| x.invariant_compatible(y, ctx, assumptions))
            }

            (NormalTy::Future(v1, e1), NormalTy::Future(v2, e2)) => {
                v1.invariant_compatible(v2, ctx, assumptions)
                    && e1.invariant_compatible(e2, ctx, assumptions)
            }
            (NormalTy::Literal(Literal::Int(_)), NormalTy::Int) => true,
            (NormalTy::Literal(Literal::Bigint(_)), NormalTy::Bigint) => true,
            (NormalTy::Literal(Literal::Float(_)), NormalTy::Float) => true,
            (NormalTy::Literal(Literal::String(_)), NormalTy::String) => true,
            (NormalTy::Literal(Literal::Bool(_)), NormalTy::Bool) => true,

            (NormalTy::EnumVariant(e, _), NormalTy::Enum(sup_e)) => e == sup_e,

            (
                NormalTy::Function {
                    kind: k1,
                    params: p1,
                    ret: r1,
                    lends: l1,
                    throws: t1,
                },
                NormalTy::Function {
                    kind: k2,
                    params: p2,
                    ret: r2,
                    lends: l2,
                    throws: t2,
                },
            ) => {
                let ret_ok = if l1.as_ref().is_some_and(|l| l.ret_mut) {
                    r1.invariant_compatible(r2, ctx, assumptions)
                } else {
                    r1.is_subtype_of(r2, ctx, assumptions)
                };
                k1 <= k2
                    && l1 == l2
                    && ret_ok
                    && t1.is_subtype_of(t2, ctx, assumptions)
                    && NormalParam::list_subtype(p1, p2, ctx, assumptions)
            }

            _ => false,
        }
    }

    /// Render a **closed** canonical form back as a [`Ty`]. Surface syntax has no
    /// μ-binder, so a μ-subterm renders as its precomputed [`MuDisplay`] payload
    /// (recursion spelled via alias names) — this never descends into a μ body,
    /// which is why a `RecVar` (always under its binder in a closed term) is
    /// unreachable here.
    fn into_ty(self) -> Ty<H> {
        match self {
            NormalTy::Int => Ty::Int,
            NormalTy::Bigint => Ty::Bigint,
            NormalTy::Float => Ty::Float,
            NormalTy::String => Ty::String,
            NormalTy::Bool => Ty::Bool,
            NormalTy::Null => Ty::Null,
            NormalTy::Uint8Array => Ty::Uint8Array,
            NormalTy::Type => Ty::Type,
            NormalTy::Resource => Ty::Resource,
            NormalTy::PromptAst => Ty::PromptAst,
            NormalTy::Unknown => Ty::Unknown,
            NormalTy::Never => Ty::Never,
            NormalTy::Error => Ty::Error,
            NormalTy::Literal(lit) => Ty::Literal(lit, crate::Freshness::Regular),
            NormalTy::Class(qn, args) => Ty::Class(qn, Self::into_tys(args)),
            NormalTy::Interface(qn, args, bindings) => Ty::Interface(
                qn,
                Self::into_tys(args),
                bindings
                    .into_iter()
                    .map(|(name, ty)| (name, ty.into_ty()))
                    .collect(),
            ),
            NormalTy::Enum(qn) => Ty::Enum(qn),
            NormalTy::EnumVariant(qn, v) => Ty::EnumVariant(qn, v),
            NormalTy::List(inner) => Ty::List(Box::new(inner.into_ty())),
            NormalTy::Map { key, value } => Ty::Map {
                key: Box::new(key.into_ty()),
                value: Box::new(value.into_ty()),
            },
            NormalTy::Union(members) => Ty::Union(Self::into_tys(members)),
            NormalTy::Tuple(elements) => Ty::Tuple(Self::into_tys(elements)),
            NormalTy::Function {
                kind,
                params,
                ret,
                lends,
                throws,
            } => Ty::Function {
                kind,
                params: params
                    .into_iter()
                    .map(|p| FunctionParamTy {
                        name: p.name,
                        ty: p.ty.into_ty(),
                        mode: p.mode,
                        ownership: p.ownership,
                    })
                    .collect(),
                ret: Box::new(ret.into_ty()),
                lends,
                throws: Box::new(throws.into_ty()),
            },
            NormalTy::Future(value, error) => {
                Ty::Future(Box::new(value.into_ty()), Box::new(error.into_ty()))
            }
            NormalTy::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => Ty::AssociatedTypeProjection {
                base: Box::new(base.into_ty()),
                // The projection's qualifier is always a normalized interface, so
                // it round-trips back to an `Interface` here. (A qualifier
                // argument capturing an enclosing recursion variable is fine: the
                // enclosing μ renders as its display, so this arm only ever sees
                // qualifiers whose free variables were closed off above.)
                interface: Box::new(
                    interface
                        .into_interface()
                        .unwrap_or_else(|| unreachable!("projection qualifier is an interface")),
                ),
                member,
            },
            NormalTy::TypeVar(name) => Ty::TypeVar(name),
            NormalTy::Mu { binder, .. } => *binder.rendered,
            NormalTy::RecVar(_) => unreachable!(
                "into_ty on a free RecVar; canonical forms at public boundaries \
                 are closed and render recursion via their binder's display"
            ),
            NormalTy::OpaqueAlias(qn) => Ty::TypeAlias(qn),
        }
    }
}

impl<H: Head> NormalTy<H> {
    /// This form with every union in the order `ctx` writes heads in.
    ///
    /// The algebra keeps a union sorted by the derived `Ord`, which compares
    /// heads by their own `Ord`. That is what makes equal forms equal, and it
    /// is the order of nothing outside the call. This is the last step before
    /// a form is rendered, and nothing compares its result as a normal form.
    fn in_written_order<C: TypeContext<H>>(self, ctx: &C) -> Self {
        match ctx.head_order() {
            Some(order) => self.order_unions(order),
            None => self,
        }
    }

    fn order_unions(self, order: &dyn WrittenOrder<H>) -> Self {
        let all = |tys: Vec<NormalTy<H>>| -> Vec<NormalTy<H>> {
            tys.into_iter().map(|ty| ty.order_unions(order)).collect()
        };
        let boxed = |ty: Box<NormalTy<H>>| Box::new(ty.order_unions(order));
        match self {
            NormalTy::Int
            | NormalTy::Bigint
            | NormalTy::Float
            | NormalTy::String
            | NormalTy::Bool
            | NormalTy::Null
            | NormalTy::Uint8Array
            | NormalTy::Type
            | NormalTy::Resource
            | NormalTy::PromptAst
            | NormalTy::Literal(_)
            | NormalTy::Enum(_)
            | NormalTy::EnumVariant(..)
            | NormalTy::RecVar(_)
            | NormalTy::TypeVar(_)
            | NormalTy::OpaqueAlias(_)
            | NormalTy::Never
            | NormalTy::Unknown
            | NormalTy::Error => self,
            // A binder renders as its display, which the automaton wrote in
            // this order already, and never as its body.
            NormalTy::Mu { .. } => self,
            NormalTy::Class(head, args) => NormalTy::Class(head, all(args)),
            NormalTy::Interface(head, args, bindings) => NormalTy::Interface(
                head,
                all(args),
                bindings
                    .into_iter()
                    .map(|(name, ty)| (name, ty.order_unions(order)))
                    .collect(),
            ),
            NormalTy::List(inner) => NormalTy::List(boxed(inner)),
            NormalTy::Map { key, value } => NormalTy::Map {
                key: boxed(key),
                value: boxed(value),
            },
            NormalTy::Union(members) => {
                let mut members = all(members);
                members.sort_by(|a, b| a.cmp_written(b, order));
                NormalTy::Union(members)
            }
            NormalTy::Tuple(elements) => NormalTy::Tuple(all(elements)),
            NormalTy::Function {
                kind,
                params,
                ret,
                lends,
                throws,
            } => NormalTy::Function {
                kind,
                params: params
                    .into_iter()
                    .map(|param| NormalParam {
                        name: param.name,
                        ty: param.ty.order_unions(order),
                        mode: param.mode,
                        ownership: param.ownership,
                    })
                    .collect(),
                ret: boxed(ret),
                lends,
                throws: boxed(throws),
            },
            NormalTy::Future(value, error) => NormalTy::Future(boxed(value), boxed(error)),
            NormalTy::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => NormalTy::AssociatedTypeProjection {
                base: boxed(base),
                interface: boxed(interface),
                member,
            },
        }
    }

    /// The derived `Ord` with every head compared by `order` in place of its
    /// own `Ord`: two forms of different shapes, or without heads, compare as
    /// they always do. The answer does not depend on the order either form
    /// keeps the members of its unions in, a binder's body included.
    fn cmp_written(&self, other: &Self, order: &dyn WrittenOrder<H>) -> std::cmp::Ordering {
        let heads = |a: &H, b: &H| order.ordering(a, b);
        let each = |a: &[NormalTy<H>], b: &[NormalTy<H>]| Self::cmp_all_written(a, b, order);
        match (self, other) {
            (NormalTy::Class(a, a_args), NormalTy::Class(b, b_args)) => {
                heads(a, b).then_with(|| each(a_args, b_args))
            }
            (
                NormalTy::Interface(a, a_args, a_bindings),
                NormalTy::Interface(b, b_args, b_bindings),
            ) => heads(a, b)
                .then_with(|| each(a_args, b_args))
                .then_with(|| {
                    a_bindings
                        .iter()
                        .zip(b_bindings)
                        .map(|((a_name, a_ty), (b_name, b_ty))| {
                            a_name
                                .cmp(b_name)
                                .then_with(|| a_ty.cmp_written(b_ty, order))
                        })
                        .find(|ordering| ordering.is_ne())
                        .unwrap_or_else(|| a_bindings.len().cmp(&b_bindings.len()))
                }),
            (NormalTy::Enum(a), NormalTy::Enum(b))
            | (NormalTy::OpaqueAlias(a), NormalTy::OpaqueAlias(b)) => heads(a, b),
            (NormalTy::EnumVariant(a, a_variant), NormalTy::EnumVariant(b, b_variant)) => {
                heads(a, b).then_with(|| a_variant.cmp(b_variant))
            }
            (NormalTy::List(a), NormalTy::List(b)) => a.cmp_written(b, order),
            (
                NormalTy::Map {
                    key: a_key,
                    value: a_value,
                },
                NormalTy::Map {
                    key: b_key,
                    value: b_value,
                },
            ) => a_key
                .cmp_written(b_key, order)
                .then_with(|| a_value.cmp_written(b_value, order)),
            (NormalTy::Tuple(a), NormalTy::Tuple(b)) => each(a, b),
            // A union's members are a set, kept here in the algebra's order
            // or in `order`'s, by whoever built the form. Neither may
            // decide this answer, so each side is read in `order`'s.
            (NormalTy::Union(a), NormalTy::Union(b)) => {
                let written = |members: &'_ [NormalTy<H>]| -> Vec<NormalTy<H>> {
                    let mut members = members.to_vec();
                    members.sort_by(|a, b| a.cmp_written(b, order));
                    members
                };
                each(&written(a), &written(b))
            }
            (
                NormalTy::Function {
                    kind: a_kind,
                    params: a_params,
                    ret: a_ret,
                    lends: a_lends,
                    throws: a_throws,
                },
                NormalTy::Function {
                    kind: b_kind,
                    params: b_params,
                    ret: b_ret,
                    lends: b_lends,
                    throws: b_throws,
                },
            ) => a_kind
                .cmp(b_kind)
                .then_with(|| {
                    a_params
                        .iter()
                        .zip(b_params)
                        .map(|(a, b)| {
                            a.name
                                .cmp(&b.name)
                                .then_with(|| a.ty.cmp_written(&b.ty, order))
                                .then_with(|| a.mode.cmp(&b.mode))
                                .then_with(|| a.ownership.cmp(&b.ownership))
                        })
                        .find(|ordering| ordering.is_ne())
                        .unwrap_or_else(|| a_params.len().cmp(&b_params.len()))
                })
                .then_with(|| a_ret.cmp_written(b_ret, order))
                .then_with(|| a_lends.cmp(b_lends))
                .then_with(|| a_throws.cmp_written(b_throws, order)),
            (NormalTy::Future(a_value, a_error), NormalTy::Future(b_value, b_error)) => a_value
                .cmp_written(b_value, order)
                .then_with(|| a_error.cmp_written(b_error, order)),
            (
                NormalTy::AssociatedTypeProjection {
                    base: a_base,
                    interface: a_interface,
                    member: a_member,
                },
                NormalTy::AssociatedTypeProjection {
                    base: b_base,
                    interface: b_interface,
                    member: b_member,
                },
            ) => a_base
                .cmp_written(b_base, order)
                .then_with(|| a_interface.cmp_written(b_interface, order))
                .then_with(|| a_member.cmp(b_member)),
            (NormalTy::Mu { body: a, .. }, NormalTy::Mu { body: b, .. }) => a.cmp_written(b, order),
            (
                NormalTy::Int
                | NormalTy::Bigint
                | NormalTy::Float
                | NormalTy::String
                | NormalTy::Bool
                | NormalTy::Null
                | NormalTy::Uint8Array
                | NormalTy::Type
                | NormalTy::Resource
                | NormalTy::PromptAst
                | NormalTy::Literal(_)
                | NormalTy::RecVar(_)
                | NormalTy::TypeVar(_)
                | NormalTy::Never
                | NormalTy::Unknown
                | NormalTy::Error
                | NormalTy::Class(..)
                | NormalTy::Interface(..)
                | NormalTy::Enum(_)
                | NormalTy::EnumVariant(..)
                | NormalTy::OpaqueAlias(_)
                | NormalTy::List(_)
                | NormalTy::Map { .. }
                | NormalTy::Union(_)
                | NormalTy::Tuple(_)
                | NormalTy::Function { .. }
                | NormalTy::Future(..)
                | NormalTy::AssociatedTypeProjection { .. }
                | NormalTy::Mu { .. },
                _,
            ) => self.cmp(other),
        }
    }

    fn cmp_all_written(
        a: &[NormalTy<H>],
        b: &[NormalTy<H>],
        order: &dyn WrittenOrder<H>,
    ) -> std::cmp::Ordering {
        a.iter()
            .zip(b)
            .map(|(a, b)| a.cmp_written(b, order))
            .find(|ordering| ordering.is_ne())
            .unwrap_or_else(|| a.len().cmp(&b.len()))
    }
}

impl<H: Head> NormalTy<H> {
    fn into_tys(tys: Vec<NormalTy<H>>) -> Box<[Ty<H>]> {
        tys.into_iter().map(NormalTy::into_ty).collect()
    }

    fn interface_constraint(
        name: &H,
        generics: &[NormalTy<H>],
        bindings: &[(Name, NormalTy<H>)],
    ) -> Interface<H> {
        Interface {
            name: name.clone(),
            generics: generics.iter().cloned().map(NormalTy::into_ty).collect(),
            associated_types: bindings
                .iter()
                .map(|(name, ty)| (name.clone(), ty.clone().into_ty()))
                .collect(),
        }
    }

    /// Consume a normalized interface (`NormalTy::Interface`) and rebuild the
    /// [`Interface`] constraint; `None` for any other variant. Used to put the
    /// `as I` annotation of an associated-type projection back into a `Ty`.
    ///
    /// A μ-wrapped interface recovers the constraint from its **display**: when
    /// a projection's qualifier mentions the enclosing recursive alias
    /// (`type A = I<A> | (C as I<A>).M`), minimization merges the qualifier
    /// state with the standalone `I<A>` member's, so the canonical qualifier is
    /// `μX.I<…X…>`. Unfolding here would loop — each unfold re-injects the μ
    /// into the argument that contains the projection, whose qualifier unfolds
    /// again — but the display is a finite alias-based spelling of the whole
    /// qualifier (`I<A>`), computed by the renderer, so its parts are read off
    /// directly. A display that is not interface-shaped (an exotic cover
    /// rendering) degrades to `None`, conservative.
    fn into_interface(self) -> Option<Interface<H>> {
        match self {
            NormalTy::Interface(name, generics, bindings) => Some(Interface {
                name,
                generics: Self::into_tys(generics),
                associated_types: bindings
                    .into_iter()
                    .map(|(name, ty)| (name, ty.into_ty()))
                    .collect(),
            }),
            NormalTy::Mu { binder, .. } => match *binder.rendered {
                Ty::Interface(name, generics, associated_types) => Some(Interface {
                    name,
                    generics,
                    associated_types,
                }),
                _ => None,
            },
            _ => None,
        }
    }

    /// An error-recovery sentinel, excluded from union absorption (it would
    /// otherwise swallow real members during error recovery and fabricate
    /// equivalences).
    fn is_sentinel(&self) -> bool {
        matches!(self, NormalTy::Error)
    }
}

impl<H: Head> NormalTy<H> {
    fn canonicalize_union<C: TypeContext<H>>(
        members: Vec<NormalTy<H>>,
        ctx: &C,
        saw_mu: bool,
        assumptions: &mut HashSet<(NormalTy<H>, NormalTy<H>)>,
    ) -> NormalTy<H> {
        let mut flat: Vec<NormalTy<H>> = Vec::new();
        for m in members {
            match m {
                NormalTy::Union(inner) => flat.extend(inner),
                NormalTy::Never => {}
                other => flat.push(other),
            }
        }

        if flat.iter().any(|m| matches!(m, NormalTy::Unknown)) {
            return NormalTy::Unknown;
        }

        flat.sort();
        flat.dedup();

        Self::collapse_complete_enums(&mut flat, ctx);
        Self::collapse_complete_bools(&mut flat);
        let mut flat = Self::absorb_subtypes(&flat, ctx, saw_mu, assumptions);

        flat.sort();
        flat.dedup();
        match flat.len() {
            0 => NormalTy::Never,
            1 => flat.pop().unwrap_or_else(|| unreachable!("len checked")),
            _ => NormalTy::Union(flat),
        }
    }

    fn collapse_complete_enums<C: TypeContext<H>>(members: &mut Vec<NormalTy<H>>, ctx: &C) {
        let mut enums: Vec<H> = members
            .iter()
            .filter_map(|m| match m {
                NormalTy::EnumVariant(e, _) => Some(e.clone()),
                _ => None,
            })
            .collect();
        enums.sort();
        enums.dedup();

        for e in enums {
            let Some(all) = ctx.enum_variants(&e) else {
                continue;
            };
            let present: HashSet<&Name> = members
                .iter()
                .filter_map(|m| match m {
                    NormalTy::EnumVariant(en, v) if *en == e => Some(v),
                    _ => None,
                })
                .collect();
            if all.iter().all(|v| present.contains(v)) {
                members.retain(|m| !matches!(m, NormalTy::EnumVariant(en, _) if *en == e));
                members.push(NormalTy::Enum(e));
            }
        }
    }

    /// Whether any μ-binder in this term is **non-contractive**: its body
    /// reaches a back-reference to that same binder through union spines alone
    /// (an unguarded member, e.g. the μ of `type A = A | A[]`). The coinductive
    /// subtype checker is sound only on contractive operands — on an unguarded μ
    /// the assumption probe can close a derivation without ever crossing a
    /// constructor and prove `T <: μ` for arbitrary `T` — so such members must
    /// not reach it until the automaton's ε-closure has resolved the spine.
    fn has_unguarded_mu(&self) -> bool {
        fn spine_has_rec<H: Head>(t: &NormalTy<H>, depth: u32) -> bool {
            match t {
                NormalTy::RecVar(i) => *i == depth,
                NormalTy::Union(members) => members.iter().any(|m| spine_has_rec(m, depth)),
                NormalTy::Mu { body, .. } => spine_has_rec(body, depth + 1),
                _ => false,
            }
        }
        match self {
            NormalTy::Mu { body, .. } => spine_has_rec(body, 0) || body.has_unguarded_mu(),
            NormalTy::RecVar(_) => false,
            NormalTy::List(inner) => inner.has_unguarded_mu(),
            NormalTy::Map { key, value } | NormalTy::Future(key, value) => {
                key.has_unguarded_mu() || value.has_unguarded_mu()
            }
            NormalTy::Union(members) | NormalTy::Tuple(members) => {
                members.iter().any(NormalTy::has_unguarded_mu)
            }
            NormalTy::Class(_, args) => args.iter().any(NormalTy::has_unguarded_mu),
            NormalTy::Interface(_, args, bindings) => {
                args.iter().any(NormalTy::has_unguarded_mu)
                    || bindings.iter().any(|(_, t)| t.has_unguarded_mu())
            }
            NormalTy::Function {
                params,
                ret,
                throws,
                ..
            } => {
                params.iter().any(|p| p.ty.has_unguarded_mu())
                    || ret.has_unguarded_mu()
                    || throws.has_unguarded_mu()
            }
            NormalTy::AssociatedTypeProjection {
                base, interface, ..
            } => base.has_unguarded_mu() || interface.has_unguarded_mu(),
            NormalTy::Int
            | NormalTy::Bigint
            | NormalTy::Float
            | NormalTy::String
            | NormalTy::Bool
            | NormalTy::Null
            | NormalTy::Uint8Array
            | NormalTy::Type
            | NormalTy::Resource
            | NormalTy::PromptAst
            | NormalTy::Literal(_)
            | NormalTy::Enum(_)
            | NormalTy::EnumVariant(_, _)
            | NormalTy::TypeVar(_)
            | NormalTy::OpaqueAlias(_)
            | NormalTy::Never
            | NormalTy::Unknown
            | NormalTy::Error => false,
        }
    }

    fn collapse_complete_bools(members: &mut Vec<NormalTy<H>>) {
        let has = |members: &[NormalTy<H>], b: bool| {
            members
                .iter()
                .any(|m| matches!(m, NormalTy::Literal(Literal::Bool(x)) if *x == b))
        };
        if has(members, true) && has(members, false) {
            members.retain(|m| !matches!(m, NormalTy::Literal(Literal::Bool(_))));
            members.push(NormalTy::Bool);
        }
    }

    /// Remove any member subsumed by another (`X | Y == Y` when `X <: Y`). Covers
    /// literal-into-base, variant-into-enum, `C | I == I`, `A | B == B`, and
    /// `T | I == I`. Error-recovery sentinels never absorb or are absorbed.
    ///
    /// Pairs involving a **deferred** member are skipped, for two reasons that
    /// share one guard:
    /// - an *open* member (a free `RecVar` — this bottom-up pass runs inside
    ///   μ-bodies) must never reach the subtype checker or a [`TypeContext`]
    ///   callback: its recursion variables are bound by a binder we cannot see;
    /// - a member containing a *non-contractive* μ (an unguarded spine, e.g.
    ///   `type A = A | A[]` before ε-closure) would let the coinductive
    ///   assumption probe prove `T <: μ` for arbitrary `T` without crossing a
    ///   constructor, silently absorbing real siblings.
    ///
    /// Closed, contractive members participate normally. Deferring is
    /// conservative (a union keeps a member another semantically covers) — the
    /// μ-canonicalization automaton re-runs absorption over closed, ε-closed
    /// per-state read-backs and completes it.
    fn absorb_subtypes<C: TypeContext<H>>(
        members: &[NormalTy<H>],
        ctx: &C,
        saw_mu: bool,
        assumptions: &mut HashSet<(NormalTy<H>, NormalTy<H>)>,
    ) -> Vec<NormalTy<H>> {
        let n = members.len();
        let open: Vec<bool> = if saw_mu {
            members
                .iter()
                .map(|m| m.has_free_rec_var(0) || m.has_unguarded_mu())
                .collect()
        } else {
            vec![false; n]
        };
        let cats: Vec<Option<Category>> = members.iter().map(Self::head_category).collect();
        let mut keep = vec![true; n];
        for i in 0..n {
            if members[i].is_sentinel() || open[i] {
                continue;
            }
            let cat_i = cats[i];
            for j in 0..n {
                if i == j || !keep[j] || members[j].is_sentinel() || open[j] {
                    continue;
                }
                if !Self::can_possibly_be_subtype(&members[i], cat_i, &members[j], cats[j]) {
                    continue;
                }
                if !members[i].is_subtype_of(&members[j], ctx, assumptions) {
                    continue;
                }
                // `members[i] <: members[j]`. Drop `i`, unless they are mutual
                // subtypes (equivalent but not structurally equal — e.g. cyclic
                // `requires`); then keep the lower index deterministically.
                let mutual = members[j].is_subtype_of(&members[i], ctx, assumptions);
                if !mutual || j < i {
                    keep[i] = false;
                    break;
                }
            }
        }
        (0..n)
            .filter(|&i| keep[i])
            .map(|i| members[i].clone())
            .collect()
    }

    /// Cheap O(1) filter for `absorb_subtypes`: returns `false` only when
    /// `sub <: sup` is provably impossible from their canonical heads alone.
    ///
    /// Concrete categories never relate across different categories (literals
    /// share their base's category, enum variants share `Category::Enum`), and
    /// distinct nominal class/enum heads never subtype each other. Whenever
    /// either side has no concrete category (`Interface`, `Unknown`, `Never`,
    /// `TypeVar`, `AssociatedTypeProjection`, `Mu`, `Union`), this returns
    /// `true` and falls back to full `is_subtype_of`.
    fn can_possibly_be_subtype(
        sub: &Self,
        sub_cat: Option<Category>,
        sup: &Self,
        sup_cat: Option<Category>,
    ) -> bool {
        let (Some(ca), Some(cb)) = (sub_cat, sup_cat) else {
            return true;
        };
        if ca != cb {
            return false;
        }
        match (sub, sup) {
            (Self::Class(a, _), Self::Class(b, _))
            | (Self::Enum(a), Self::Enum(b))
            | (Self::EnumVariant(a, _), Self::Enum(b))
            | (Self::Enum(a), Self::EnumVariant(b, _))
            | (Self::EnumVariant(a, _), Self::EnumVariant(b, _)) => a == b,
            _ => true,
        }
    }
}

impl<H: Head> NormalTy<H> {
    /// One unfold step of a closed canonical μ: `μX.body ↦ body[μX.body/X]`,
    /// i.e. every `RecVar` bound by *this* binder is replaced with the whole μ-term.
    ///
    /// Because `self` is closed (the public canonical-form invariant), the
    /// replacement is closed too, so grafting it under deeper binders can neither
    /// capture nor be captured — no de Bruijn shifting is needed, and the result
    /// is again closed with a unique (α-canonical) representation, keeping the
    /// derived-`==` probes of the co-inductive assumption set exact.
    fn unfold(&self) -> NormalTy<H> {
        let NormalTy::Mu { body, .. } = self else {
            unreachable!("unfold on a non-μ canonical form");
        };
        debug_assert!(
            self.is_closed(),
            "unfold on an open term violates the closed-term invariant"
        );
        body.replace_rec_var(0, self)
    }

    fn is_closed(&self) -> bool {
        !self.has_free_rec_var(0)
    }

    fn has_free_rec_var(&self, depth: u32) -> bool {
        match self {
            NormalTy::RecVar(i) => *i >= depth,
            NormalTy::Mu { body, .. } => body.has_free_rec_var(depth + 1),
            NormalTy::List(inner) => inner.has_free_rec_var(depth),
            NormalTy::Map { key, value } | NormalTy::Future(key, value) => {
                key.has_free_rec_var(depth) || value.has_free_rec_var(depth)
            }
            NormalTy::Union(members) | NormalTy::Tuple(members) => {
                members.iter().any(|m| m.has_free_rec_var(depth))
            }
            NormalTy::Class(_, args) => args.iter().any(|a| a.has_free_rec_var(depth)),
            NormalTy::Interface(_, args, bindings) => {
                args.iter().any(|a| a.has_free_rec_var(depth))
                    || bindings.iter().any(|(_, t)| t.has_free_rec_var(depth))
            }
            NormalTy::Function {
                params,
                ret,
                throws,
                ..
            } => {
                params.iter().any(|p| p.ty.has_free_rec_var(depth))
                    || ret.has_free_rec_var(depth)
                    || throws.has_free_rec_var(depth)
            }
            NormalTy::AssociatedTypeProjection {
                base, interface, ..
            } => base.has_free_rec_var(depth) || interface.has_free_rec_var(depth),
            NormalTy::Int
            | NormalTy::Bigint
            | NormalTy::Float
            | NormalTy::String
            | NormalTy::Bool
            | NormalTy::Null
            | NormalTy::Uint8Array
            | NormalTy::Type
            | NormalTy::Resource
            | NormalTy::PromptAst
            | NormalTy::Literal(_)
            | NormalTy::Enum(_)
            | NormalTy::EnumVariant(_, _)
            | NormalTy::TypeVar(_)
            | NormalTy::OpaqueAlias(_)
            | NormalTy::Never
            | NormalTy::Unknown
            | NormalTy::Error => false,
        }
    }

    fn replace_rec_var(&self, depth: u32, replacement: &NormalTy<H>) -> NormalTy<H> {
        match self {
            NormalTy::RecVar(i) if *i == depth => replacement.clone(),
            NormalTy::Mu { binder, body } => NormalTy::Mu {
                binder: binder.clone(),
                body: Box::new(body.replace_rec_var(depth + 1, replacement)),
            },
            NormalTy::Class(qn, args) => NormalTy::Class(
                qn.clone(),
                args.iter()
                    .map(|a| a.replace_rec_var(depth, replacement))
                    .collect(),
            ),
            NormalTy::Interface(qn, args, bindings) => NormalTy::Interface(
                qn.clone(),
                args.iter()
                    .map(|a| a.replace_rec_var(depth, replacement))
                    .collect(),
                bindings
                    .iter()
                    .map(|(n, t)| (n.clone(), t.replace_rec_var(depth, replacement)))
                    .collect(),
            ),
            NormalTy::List(inner) => {
                NormalTy::List(Box::new(inner.replace_rec_var(depth, replacement)))
            }
            NormalTy::Map { key, value } => NormalTy::Map {
                key: Box::new(key.replace_rec_var(depth, replacement)),
                value: Box::new(value.replace_rec_var(depth, replacement)),
            },
            NormalTy::Union(members) => NormalTy::Union(
                members
                    .iter()
                    .map(|m| m.replace_rec_var(depth, replacement))
                    .collect(),
            ),
            NormalTy::Tuple(elements) => NormalTy::Tuple(
                elements
                    .iter()
                    .map(|e| e.replace_rec_var(depth, replacement))
                    .collect(),
            ),
            NormalTy::Function {
                kind,
                params,
                ret,
                lends,
                throws,
            } => NormalTy::Function {
                kind: *kind,
                params: params
                    .iter()
                    .map(|p| NormalParam {
                        name: p.name.clone(),
                        ty: p.ty.replace_rec_var(depth, replacement),
                        mode: p.mode,
                        ownership: p.ownership,
                    })
                    .collect(),
                ret: Box::new(ret.replace_rec_var(depth, replacement)),
                lends: lends.clone(),
                throws: Box::new(throws.replace_rec_var(depth, replacement)),
            },
            NormalTy::Future(value, error) => NormalTy::Future(
                Box::new(value.replace_rec_var(depth, replacement)),
                Box::new(error.replace_rec_var(depth, replacement)),
            ),
            NormalTy::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => NormalTy::AssociatedTypeProjection {
                base: Box::new(base.replace_rec_var(depth, replacement)),
                interface: Box::new(interface.replace_rec_var(depth, replacement)),
                member: member.clone(),
            },
            NormalTy::RecVar(_)
            | NormalTy::Int
            | NormalTy::Bigint
            | NormalTy::Float
            | NormalTy::String
            | NormalTy::Bool
            | NormalTy::Null
            | NormalTy::Uint8Array
            | NormalTy::Type
            | NormalTy::Resource
            | NormalTy::PromptAst
            | NormalTy::Literal(_)
            | NormalTy::Enum(_)
            | NormalTy::EnumVariant(..)
            | NormalTy::TypeVar(_)
            | NormalTy::OpaqueAlias(_)
            | NormalTy::Never
            | NormalTy::Unknown
            | NormalTy::Error => self.clone(),
        }
    }
}

impl<H: Head, P: MuPhase<H>> NormalParam<H, P> {
    fn is_required(&self) -> bool {
        matches!(self.mode, FunctionParamMode::Required)
    }
}

impl<H: Head> NormalParam<H> {
    fn list_subtype<C: TypeContext<H>>(
        sub: &[NormalParam<H>],
        sup: &[NormalParam<H>],
        ctx: &C,
        assumptions: &mut HashSet<(NormalTy<H>, NormalTy<H>)>,
    ) -> bool {
        let sub_required: Vec<&NormalParam<H>> = sub.iter().filter(|p| p.is_required()).collect();
        let sup_required: Vec<&NormalParam<H>> = sup.iter().filter(|p| p.is_required()).collect();
        if sub_required.len() != sup_required.len() {
            return false;
        }
        for (sub, sup) in sub_required.iter().zip(sup_required.iter()) {
            if sub.ownership != sup.ownership {
                return false;
            }
            let ok = if sup.ownership == ParamOwnership::Mut {
                sup.ty.invariant_compatible(&sub.ty, ctx, assumptions)
            } else {
                sup.ty.is_subtype_of(&sub.ty, ctx, assumptions)
            };
            if !ok {
                return false;
            }
        }
        for sup in sup.iter().filter(|p| !p.is_required()) {
            let Some(name) = &sup.name else {
                return false;
            };
            let Some(sub) = sub
                .iter()
                .find(|p| !p.is_required() && p.name.as_ref() == Some(name))
            else {
                return false;
            };
            if sub.ownership != sup.ownership {
                return false;
            }
            let ok = if sup.ownership == ParamOwnership::Mut {
                sup.ty.invariant_compatible(&sub.ty, ctx, assumptions)
            } else {
                sup.ty.is_subtype_of(&sub.ty, ctx, assumptions)
            };
            if !ok {
                return false;
            }
        }
        true
    }
}

mod mu;

#[cfg(all(test, feature = "salsa"))]
mod tests;

use crate::interned;

/// Memoizes canonical forms and normalized spellings for interned types evaluated
/// under one immutable [`TypeContext`]. The cache deliberately takes the
/// context at each call rather than owning it; callers are responsible for
/// keeping one cache scoped to one fact set (compiler inference uses one per
/// body). Inference-bearing types should be resolved before entering because
/// their meaning is table-relative rather than a property of the handle alone.
#[derive(Default)]
pub struct InternedCanonicalCache {
    resolved: RefCell<FxHashMap<interned::ClosedTy, ResolvedTy>>,
}

#[derive(Default)]
struct ResolvedTy {
    canonical: Option<NormalTy>,
    normalized: Option<interned::ClosedTy>,
}

impl InternedCanonicalCache {
    fn get_canonical(&self, ty: &interned::ClosedTy) -> Option<NormalTy> {
        self.resolved.borrow().get(ty)?.canonical.clone()
    }

    fn set_canonical(&self, ty: &interned::ClosedTy, canonical: NormalTy) {
        self.resolved
            .borrow_mut()
            .entry(ty.clone())
            .or_default()
            .canonical = Some(canonical);
    }

    fn get_normalized(&self, ty: &interned::ClosedTy) -> Option<interned::ClosedTy> {
        self.resolved.borrow().get(ty)?.normalized.clone()
    }

    fn set_normalized(&self, ty: &interned::ClosedTy, normalized: interned::ClosedTy) {
        self.resolved
            .borrow_mut()
            .entry(ty.clone())
            .or_default()
            .normalized = Some(normalized);
    }

    pub fn normalize<C: TypeContext>(
        &self,
        ty: &interned::ClosedTy,
        ctx: &C,
    ) -> interned::ClosedTy {
        if let Some(normalized) = self.get_normalized(ty) {
            return normalized;
        }
        let normalized = normalize_interned(ty, ctx);
        self.set_normalized(ty, normalized.clone());
        normalized
    }

    fn canonical<C: TypeContext>(&self, ty: &interned::ClosedTy, ctx: &C) -> NormalTy {
        if let Some(canonical) = self.get_canonical(ty) {
            return canonical;
        }
        let canonical = NormalTy::canonical_interned(ty, ctx);
        self.set_canonical(ty, canonical.clone());
        canonical
    }

    pub fn equivalent<C: TypeContext>(
        &self,
        a: &interned::ClosedTy,
        b: &interned::ClosedTy,
        ctx: &C,
    ) -> bool {
        if a == b {
            return true;
        }
        if interned_heads_definitely_differ(a, b) {
            return false;
        }
        self.canonical(a, ctx) == self.canonical(b, ctx)
    }

    pub fn is_subtype<C: TypeContext>(
        &self,
        sub: &interned::ClosedTy,
        sup: &interned::ClosedTy,
        ctx: &C,
    ) -> bool {
        if fast_is_subtype_interned_direct(sub.as_ty(), sup.as_ty()) {
            return true;
        }
        if !matches!(
            (sub.kind(), sup.kind()),
            (
                interned::InferTy::Interface(..),
                interned::InferTy::Interface(..)
            )
        ) && interned_heads_definitely_differ(sub, sup)
        {
            return false;
        }
        self.canonical(sub, ctx)
            .is_subtype_of(&self.canonical(sup, ctx), ctx, &mut HashSet::new())
    }
}

impl NormalTy {
    fn canonical_bottom_up_interned<C: TypeContext>(
        ty: &interned::ClosedTy,
        ctx: &C,
    ) -> (NormalTy, bool) {
        let named = NormalTy::from_interned(
            ty.as_ty(),
            ctx,
            &mut HashSet::new(),
            PROJECTION_REDUCTION_FUEL,
        );
        let mut saw_mu = false;
        let resolved = named.resolve_binders(&mut Vec::new(), &mut saw_mu);
        (
            resolved.canonicalize(ctx, saw_mu, &mut HashSet::new()),
            saw_mu,
        )
    }

    fn canonical_interned<C: TypeContext>(ty: &interned::ClosedTy, ctx: &C) -> NormalTy {
        let (t, saw_mu) = Self::canonical_bottom_up_interned(ty, ctx);
        if saw_mu && t.contains_mu() {
            mu::canonicalize_mu(t, ctx)
        } else {
            t
        }
    }

    fn into_interned(self) -> interned::Ty {
        use interned::InferTy as K;
        interned::Ty::intern(match self {
            NormalTy::Int => K::Int,
            NormalTy::Bigint => K::Bigint,
            NormalTy::Float => K::Float,
            NormalTy::String => K::String,
            NormalTy::Bool => K::Bool,
            NormalTy::Null => K::Null,
            NormalTy::Uint8Array => K::Uint8Array,
            NormalTy::Type => K::Type,
            NormalTy::Resource => K::Resource,
            NormalTy::PromptAst => K::PromptAst,
            NormalTy::Unknown => K::Unknown,
            NormalTy::Never => K::Never,
            NormalTy::Error => K::Error,
            NormalTy::Literal(lit) => K::Literal(lit, crate::Freshness::Regular),
            NormalTy::Class(qn, args) => K::Class(qn, Self::into_interned_all(args)),
            NormalTy::Interface(qn, args, bindings) => K::Interface(
                qn,
                Self::into_interned_all(args),
                bindings
                    .into_iter()
                    .map(|(name, ty)| (name, ty.into_interned()))
                    .collect(),
            ),
            NormalTy::Enum(qn) => K::Enum(qn),
            NormalTy::EnumVariant(qn, v) => K::EnumVariant(qn, v),
            NormalTy::List(inner) => K::List(inner.into_interned()),
            NormalTy::Map { key, value } => K::Map {
                key: key.into_interned(),
                value: value.into_interned(),
            },
            NormalTy::Union(members) => K::Union(Self::into_interned_all(members)),
            NormalTy::Tuple(elements) => K::Tuple(Self::into_interned_all(elements)),
            NormalTy::Function {
                kind,
                params,
                ret,
                lends,
                throws,
            } => K::Function {
                kind,
                params: params
                    .into_iter()
                    .map(|p| interned::InferFunctionParamTy {
                        name: p.name,
                        ty: p.ty.into_interned(),
                        mode: p.mode,
                        ownership: p.ownership,
                    })
                    .collect(),
                ret: ret.into_interned(),
                lends,
                throws: throws.into_interned(),
            },
            NormalTy::Future(value, error) => {
                K::Future(value.into_interned(), error.into_interned())
            }
            NormalTy::AssociatedTypeProjection {
                base,
                interface,
                member,
            } => K::AssociatedTypeProjection {
                base: base.into_interned(),
                interface: interface
                    .into_infer_interface()
                    .unwrap_or_else(|| unreachable!("projection qualifier is an interface")),
                member,
            },
            NormalTy::TypeVar(name) => K::TypeVar(name),
            NormalTy::Mu { binder, .. } => return interned::Ty::from_plain(&binder.rendered),
            NormalTy::RecVar(_) => unreachable!(
                "into_interned on a free RecVar; canonical forms at public boundaries \
                 are closed and render recursion via their binder's display"
            ),
            NormalTy::OpaqueAlias(qn) => K::TypeAlias(qn),
        })
    }

    fn into_interned_all(tys: Vec<NormalTy>) -> Box<[interned::Ty]> {
        tys.into_iter().map(NormalTy::into_interned).collect()
    }

    fn into_infer_interface(self) -> Option<interned::InferInterface> {
        match self {
            NormalTy::Interface(name, generics, bindings) => Some(interned::InferInterface::new(
                name,
                Self::into_interned_all(generics),
                bindings
                    .into_iter()
                    .map(|(name, ty)| (name, ty.into_interned()))
                    .collect(),
            )),
            NormalTy::Mu { binder, .. } => match *binder.rendered {
                Ty::Interface(name, generics, associated_types) => {
                    Some(interned::InferInterface::new(
                        name,
                        generics.iter().map(interned::Ty::from_plain).collect(),
                        associated_types
                            .iter()
                            .map(|(name, ty)| (name.clone(), interned::Ty::from_plain(ty)))
                            .collect(),
                    ))
                }
                _ => None,
            },
            _ => None,
        }
    }
}

impl NormalTy<DefaultCompilerHead, Named> {
    fn from_interned<C: TypeContext>(
        ty: &interned::Ty,
        ctx: &C,
        expanding: &mut HashSet<DefaultCompilerHead>,
        fuel: u32,
    ) -> NormalTy<DefaultCompilerHead, Named> {
        use interned::InferTy as K;
        match ty.kind() {
            K::Int => NormalTy::Int,
            K::Bigint => NormalTy::Bigint,
            K::Float => NormalTy::Float,
            K::String => NormalTy::String,
            K::Bool => NormalTy::Bool,
            K::Null => NormalTy::Null,
            K::Uint8Array => NormalTy::Uint8Array,
            K::Type => NormalTy::Type,
            K::Resource => NormalTy::Resource,
            K::PromptAst => NormalTy::PromptAst,
            K::Unknown => NormalTy::Unknown,
            K::Never => NormalTy::Never,
            K::Error => NormalTy::Error,
            K::InferVar { .. } => {
                unreachable!("ClosedTy invariant: no live inference variables")
            }
            K::Literal(lit, _freshness) => NormalTy::Literal(lit.clone()),
            K::Class(qn, args) => NormalTy::Class(
                qn.clone(),
                Self::from_interned_all(args, ctx, expanding, fuel),
            ),
            K::Interface(qn, args, bindings) => {
                let mut bindings: Vec<_> = bindings
                    .iter()
                    .map(|(name, ty)| (name.clone(), Self::from_interned(ty, ctx, expanding, fuel)))
                    .collect();
                bindings.sort_by(|(a, _), (b, _)| a.cmp(b));
                NormalTy::Interface(
                    qn.clone(),
                    Self::from_interned_all(args, ctx, expanding, fuel),
                    bindings,
                )
            }
            K::Enum(qn) => NormalTy::Enum(qn.clone()),
            K::EnumVariant(qn, variant) | K::FreshEnumVariant(qn, variant) => {
                Self::enum_variant(qn, variant, ctx)
            }
            K::List(inner) => {
                NormalTy::List(Box::new(Self::from_interned(inner, ctx, expanding, fuel)))
            }
            K::Map { key, value, .. } => NormalTy::Map {
                key: Box::new(Self::from_interned(key, ctx, expanding, fuel)),
                value: Box::new(Self::from_interned(value, ctx, expanding, fuel)),
            },
            K::Union(members) => {
                NormalTy::Union(Self::from_interned_all(members, ctx, expanding, fuel))
            }
            K::Tuple(elements) => {
                NormalTy::Tuple(Self::from_interned_all(elements, ctx, expanding, fuel))
            }
            K::Function {
                kind,
                params,
                ret,
                lends,
                throws,
            } => NormalTy::Function {
                kind: *kind,
                params: params
                    .iter()
                    .map(|p| NormalParam {
                        name: p.name.clone(),
                        ty: Self::from_interned(&p.ty, ctx, expanding, fuel),
                        mode: p.mode,
                        ownership: p.ownership,
                    })
                    .collect(),
                ret: Box::new(Self::from_interned(ret, ctx, expanding, fuel)),
                lends: lends.clone(),
                throws: Box::new(Self::from_interned(throws, ctx, expanding, fuel)),
            },
            K::Future(value, error) => NormalTy::Future(
                Box::new(Self::from_interned(value, ctx, expanding, fuel)),
                Box::new(Self::from_interned(error, ctx, expanding, fuel)),
            ),
            K::TypeVar(param) => NormalTy::TypeVar(param.clone()),
            K::AssociatedTypeProjection {
                base,
                interface,
                member,
                ..
            } => {
                let closed = |ty: &interned::Ty| {
                    interned::ClosedTy::try_from(ty)
                        .unwrap_or_else(|_| {
                            unreachable!(
                                "inference variable reached type normalization inside a projection"
                            )
                        })
                        .to_plain()
                };
                let plain_base = closed(base);
                let plain_interface = crate::Interface::new(
                    interface.name.clone(),
                    interface.generics.iter().map(&closed).collect(),
                    interface
                        .associated_types
                        .iter()
                        .map(|(name, ty)| (name.clone(), closed(ty)))
                        .collect(),
                );
                if fuel > 0
                    && let ProjectionStep::Reduced(reduced) =
                        ctx.project(&plain_base, &plain_interface, member, fuel)
                {
                    return Self::from_ty(&reduced, ctx, expanding, fuel - 1);
                }
                let mut bindings: Vec<_> = interface
                    .associated_types
                    .iter()
                    .map(|(name, ty)| (name.clone(), Self::from_interned(ty, ctx, expanding, fuel)))
                    .collect();
                bindings.sort_by(|(a, _), (b, _)| a.cmp(b));
                NormalTy::AssociatedTypeProjection {
                    base: Box::new(Self::from_interned(base, ctx, expanding, fuel)),
                    interface: Box::new(NormalTy::Interface(
                        interface.name.clone(),
                        Self::from_interned_all(&interface.generics, ctx, expanding, fuel),
                        bindings,
                    )),
                    member: member.clone(),
                }
            }
            K::TypeAlias(qn) => {
                if expanding.contains(qn) {
                    return NormalTy::RecVar(qn.clone());
                }
                let Some(def) = ctx.alias_def(qn) else {
                    return NormalTy::OpaqueAlias(qn.clone());
                };
                expanding.insert(qn.clone());
                let body = Self::from_ty(&def, ctx, expanding, fuel);
                expanding.remove(qn);
                if body.mentions_rec_var(qn) {
                    NormalTy::Mu {
                        binder: qn.clone(),
                        body: Box::new(body),
                    }
                } else {
                    body
                }
            }
        }
    }

    fn from_interned_all<C: TypeContext>(
        tys: &[interned::Ty],
        ctx: &C,
        expanding: &mut HashSet<DefaultCompilerHead>,
        fuel: u32,
    ) -> Vec<NormalTy<DefaultCompilerHead, Named>> {
        tys.iter()
            .map(|ty| Self::from_interned(ty, ctx, expanding, fuel))
            .collect()
    }
}

fn interned_can_normalize_to_unknown(ty: &interned::Ty) -> bool {
    use interned::InferTy as K;
    matches!(
        ty.kind(),
        K::Unknown
            | K::Union(_)
            | K::TypeAlias(_)
            | K::AssociatedTypeProjection { .. }
            | K::TypeVar(_)
            | K::InferVar { .. }
    )
}

fn fast_is_subtype_interned_direct(sub: &interned::Ty, sup: &interned::Ty) -> bool {
    use interned::InferTy as K;
    if sub == sup {
        return true;
    }
    if matches!(sub.kind(), K::Never) || matches!(sup.kind(), K::Unknown) {
        return true;
    }
    if matches!(sub.kind(), K::Unknown) {
        return matches!(
            sup.kind(),
            K::Union(members) if members.iter().any(|m| fast_is_subtype_interned_direct(sub, m))
        );
    }
    if matches!(sub.kind(), K::Error) {
        return true;
    }
    if matches!(sup.kind(), K::Error) {
        return !interned_can_normalize_to_unknown(sub);
    }
    match (sub.kind(), sup.kind()) {
        (K::Literal(Literal::Int(_), _), K::Int)
        | (K::Literal(Literal::Bigint(_), _), K::Bigint)
        | (K::Literal(Literal::Float(_), _), K::Float)
        | (K::Literal(Literal::String(_), _), K::String)
        | (K::Literal(Literal::Bool(_), _), K::Bool) => return true,
        (K::EnumVariant(e1, _), K::Enum(e2)) if e1 == e2 => return true,
        _ => {}
    }
    if let K::Union(members) = sup.kind() {
        return members
            .iter()
            .any(|m| fast_is_subtype_interned_direct(sub, m));
    }
    false
}

pub fn is_subtype_interned<C: TypeContext>(
    sub: &interned::ClosedTy,
    sup: &interned::ClosedTy,
    ctx: &C,
) -> bool {
    if fast_is_subtype_interned_direct(sub.as_ty(), sup.as_ty()) {
        return true;
    }
    if !matches!(
        (sub.kind(), sup.kind()),
        (
            interned::InferTy::Interface(..),
            interned::InferTy::Interface(..)
        )
    ) && interned_heads_definitely_differ(sub, sup)
    {
        return false;
    }
    let sub = NormalTy::canonical_interned(sub, ctx);
    let sup = NormalTy::canonical_interned(sup, ctx);
    sub.is_subtype_of(&sup, ctx, &mut HashSet::new())
}

pub fn equivalent_interned<C: TypeContext>(
    a: &interned::ClosedTy,
    b: &interned::ClosedTy,
    ctx: &C,
) -> bool {
    if a == b {
        return true;
    }
    if interned_heads_definitely_differ(a, b) {
        return false;
    }
    NormalTy::canonical_interned(a, ctx) == NormalTy::canonical_interned(b, ctx)
}

fn interned_heads_definitely_differ(a: &interned::Ty, b: &interned::Ty) -> bool {
    use interned::InferTy as K;
    match (a.kind(), b.kind()) {
        (K::Class(q1, ..), K::Class(q2, ..))
        | (K::Interface(q1, ..), K::Interface(q2, ..))
        | (K::Enum(q1, ..), K::Enum(q2, ..)) => q1 != q2,
        (
            K::EnumVariant(q1, v1) | K::FreshEnumVariant(q1, v1),
            K::EnumVariant(q2, v2) | K::FreshEnumVariant(q2, v2),
        ) => q1 != q2 || v1 != v2,
        (a, b) => categories_differ(Category::of_interned_head(a), Category::of_interned_head(b)),
    }
}

pub fn normalize_interned<C: TypeContext>(ty: &interned::ClosedTy, ctx: &C) -> interned::ClosedTy {
    let (t, saw_mu) = NormalTy::canonical_bottom_up_interned(ty, ctx);
    interned::ClosedTy::closed_by_construction(if saw_mu && t.contains_mu() {
        interned::Ty::from_plain(&mu::canonicalize_mu_with_render(t, ctx).1)
    } else {
        t.in_written_order(ctx).into_interned()
    })
}

pub fn canonical_union_interned<C: TypeContext>(
    members: &[interned::ClosedTy],
    ctx: &C,
) -> interned::ClosedTy {
    let named = NormalTy::Union(
        members
            .iter()
            .map(|member| {
                NormalTy::from_interned(
                    member.as_ty(),
                    ctx,
                    &mut HashSet::new(),
                    PROJECTION_REDUCTION_FUEL,
                )
            })
            .collect(),
    );
    let mut saw_mu = false;
    let resolved = named.resolve_binders(&mut Vec::new(), &mut saw_mu);
    let t = resolved.canonicalize(ctx, saw_mu, &mut HashSet::new());
    let t = if saw_mu && t.contains_mu() {
        mu::canonicalize_mu(t, ctx)
    } else {
        t
    };
    interned::ClosedTy::closed_by_construction(t.in_written_order(ctx).into_interned())
}
