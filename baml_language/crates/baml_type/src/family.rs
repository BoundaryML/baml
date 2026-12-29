//! The `Ty` type family, generated from a single tagged definition.
//!
//! [`ty_family!`](baml_type_macros::ty_family) expands the master `Ty` enum
//! below into the whole family — `Ty`, [`RuntimeTy`], [`CodegenTy`],
//! [`RealizedTy`], [`ConcreteTy`], [`ConcreteRealizedTy`], [`TyTemplate`] —
//! plus the per-member `FunctionParamTy` companion structs. Membership is by
//! axis: each variant is tagged with exactly one `#[axis(..)]`, and each
//! member includes a set of axes (a variant is present iff its axis is
//! included). Nested positions are
//! retargeted per member: deep members (`child: Self`) recurse into themselves;
//! the shallow `Concrete*` members nest their declared `child`.
//!
//! Every member is parameterized by `N`, the representation of a *nominal type
//! head* — the name a `Class`, `Enum`, `Interface`, or `TypeAlias` refers to.
//! Each member declares the default its layer works in: the compile-time
//! members (`Ty`, `LoweringTy`, `InferTy`, and the master's satellites) default
//! to [`DeclName`], whose package is the declaring source root, so a bare `Ty`
//! in the compiler is root-headed and cannot be spelled without a viewpoint;
//! the wire members default to [`TypeName`], the name-based head an artifact
//! carries. The parameter exists so the runtime can carry interned or
//! heap-anchored heads instead, without a parallel type family.
//! Note that `N` covers *heads only*: [`Name`] positions (a field, an enum
//! variant, an associated-type binding) are member names, not type references,
//! and stay concrete.
//!
//! `N: Clone` is required at the declaration because a family member is a
//! cloneable value tree — its `Clone` needs it, and so does `BorshDeserialize`
//! for the `Box<Ty<N>>` positions (via `ToOwned`). Any head
//! representation worth having (a name, an interned id, a heap handle) is
//! cloneable, so this rules out nothing real.
//!
//! The semantic impls (`render_with`, `Display`, the conversions, and the
//! `lower_to_runtime` boundary) stay hand-written in `lib.rs`,
//! `runtime_ty.rs`, and `realized_ty.rs`.

use baml_type_macros::ty_family;

use crate::{
    DefaultCompilerHead, Freshness, FunctionParamMode, Literal, MediaKind, Name, ParamTy, TypeName,
};

ty_family! {
    pointers crate::refs;

    axes { concrete, abstract, literal, never, typevar, projection, lower, infer, error, special, generic_alias, frame, media, readonly }

    // The FINALIZED compiler type: what type checking hands downstream (TIR
    // facts, throw-facts persistence, the normalize oracle, MIR input). It can
    // carry the `Error` sentinel — a diagnosed failure is a legitimate final
    // answer — but not an inference hole: a `_` is a question, and finalized
    // types are answers. Holes live in `LoweringTy` only.
    type Ty                 { includes: [concrete, abstract, literal, never, typevar, projection, error, special, generic_alias, readonly],        child: Self, head: DefaultCompilerHead }
    // The pre-inference lowering type: `Ty` plus the `_` hole (`Infer`). The
    // output vocabulary of pure type-expression lowering, consumed by the two
    // policy folds — signatures reject holes (`reject_holes`), inference
    // instantiates them as fresh table variables (`instantiate_holes`). The
    // widest plain member, so the hand-written renderer lives here and every
    // narrower member renders through its upcast.
    type LoweringTy         { includes: [concrete, abstract, literal, never, typevar, projection, lower, error, special, generic_alias, readonly], child: Self, head: DefaultCompilerHead }
    type RuntimeTy          { includes: [concrete, abstract, literal, never, typevar, projection, special],               child: Self }
    // A deep, generator-independent public API type. Unlike `RealizedTy`, it
    // retains named type variables for generic declarations. It carries an
    // associated-type projection only where the bound does not fix it, and
    // then the projection's base is a type parameter in scope (of the
    // function, the method or its class): `T.Item` with `T extends Source`.
    // A projection with a concrete base, or one a bound pins, is resolved
    // before it gets here. Type aliases are deliberately retained as nominal
    // references at public use sites.
    type CodegenTy          { includes: [concrete, abstract, literal, never, typevar, projection, special, media], child: Self }
    type RealizedTy         { includes: [concrete, abstract, literal, never, special],                           child: Self }
    // What a recording describes a value's type as: `RealizedTy` plus the
    // `media` axis, the type recordings have always written for a
    // `baml.media` class. Recorded bytes keep that form, so old recordings
    // decode and new ones are written the same.
    type RecordedTy         { includes: [concrete, abstract, literal, never, special, media],                    child: Self }
    type ConcreteTy         { includes: [concrete, never],                                                       child: RuntimeTy }
    type ConcreteRealizedTy { includes: [concrete, never],                                                       child: RealizedTy }
    // A *complete* `Ty`-shaped template: every leaf is either realized or a
    // positional `frame`-axis reference (`TypeArgRef`), so `substitute` always
    // has a single concrete answer per position. It swaps the `typevar` axis's
    // name-based `TypeVar` for `TypeArgRef`, while keeping the `projection`
    // axis so a symbolic associated projection can still be carried
    // structurally. `RealizedTy` is its fully-resolved subset (every
    // `RealizedTy` is a valid `TyTemplate`; narrowing back proves no template
    // leaf survives), giving the "is fully realized" check for free.
    type TyTemplate         { includes: [concrete, abstract, literal, never, projection, special, frame],        child: Self }
    // What a recording describes a declaration's field type as: `TyTemplate`
    // plus the `media` axis, as [`RecordedTy`] is to `RealizedTy`.
    type RecordedTemplate   { includes: [concrete, abstract, literal, never, projection, special, frame, media], child: Self }
    // The INTERNED member: the hash-cons pool's kind (see `crate::interned`).
    // Children are pool handles, so this is the one-level-deep structural
    // layer a handle dereferences to. It is the inference engine's working
    // representation: the finalized axes plus `infer` — a live table variable
    // is representable, the syntactic `_` hole is not (`lower` excluded), so
    // the F1 ruling ("during inference there are never var-less holes") holds
    // by construction. Excluded from the conversion matrix and walkers; its
    // boundary conversions (total interning, fallible finalization) are
    // hand-written in `interned.rs` alongside the pool.
    type InferTy            { includes: [concrete, abstract, literal, never, typevar, projection, infer, error, special, generic_alias, readonly], child: interned(crate::interned::Ty), head: DefaultCompilerHead }

    satellite FunctionParamTy<N: Clone = TypeName> {
        pub name: Option<Name>,
        pub ty: Ty<N>,
        pub mode: FunctionParamMode,
        pub pass_mode: baml_base::PassMode,
    } methods {
        pub fn required(name: Option<Name>, ty: Ty<N>) -> Self {
            Self {
                name,
                ty,
                mode: FunctionParamMode::Required,
                pass_mode: baml_base::PassMode::Read,
            }
        }

        pub fn required_with_pass_mode(
            name: Option<Name>,
            ty: Ty<N>,
            pass_mode: baml_base::PassMode,
        ) -> Self {
            Self {
                name,
                ty,
                mode: FunctionParamMode::Required,
                pass_mode,
            }
        }

        pub fn optional(name: Option<Name>, ty: Ty<N>) -> Self {
            Self {
                name,
                ty,
                mode: FunctionParamMode::Optional,
                pass_mode: baml_base::PassMode::Read,
            }
        }

        pub fn optional_with_pass_mode(
            name: Option<Name>,
            ty: Ty<N>,
            pass_mode: baml_base::PassMode,
        ) -> Self {
            Self {
                name,
                ty,
                mode: FunctionParamMode::Optional,
                pass_mode,
            }
        }

        pub fn is_required(&self) -> bool {
            matches!(self.mode, FunctionParamMode::Required)
        }

        pub fn is_optional(&self) -> bool {
            matches!(self.mode, FunctionParamMode::Optional)
        }
    }

    // An interface *constraint*: a reference to interface `name` at the given
    // input `generics`, plus any `associated_types` it pins. This is the
    // declaring interface of an `AssociatedTypeProjection` and the subject of a
    // generic bound — distinct from `Ty::Interface`, the interface *existential*
    // type, which requires every associated type to be specified. (A `//` comment,
    // not `///`: the `ty_family!` satellite grammar has no slot for a leading doc.)
    satellite Interface<N: Clone = TypeName> {
        pub name: N,
        /// The interface's generic *input* arguments, in declaration order.
        /// Resolved from context; never defaulted away — they are part of the
        /// interface's identity (`Converter<int>` ≠ `Converter<float>`).
        pub generics: Box<[Ty<N>]>,
        /// Associated-type bindings that further constrain the implementor (the
        /// `Item = int` in `Iterator<Item = int>`). Real constraints carried as
        /// part of the interface, never stripped; sorted by name for a
        /// deterministic order.
        pub associated_types: Box<[(Name, Ty<N>)]>,
    } methods {
        /// Build an interface constraint, sorting `associated_types` by name so the
        /// invariant the field documents holds and the derived `Eq`/`Hash`/`Ord`
        /// are order-insensitive. Normalization sorts bindings identically, so a
        /// constraint built here compares equal to its normalized form. Generated
        /// for every family member (`Interface`, `RuntimeInterface`, …), so every
        /// construction site — including the untrusted ctypes decode boundary —
        /// can route through it instead of sorting by hand.
        pub fn new(
            name: N,
            generics: Box<[Ty<N>]>,
            mut associated_types: Box<[(Name, Ty<N>)]>,
        ) -> Self {
            associated_types.sort_by(|(a, _), (b, _)| a.cmp(b));
            Self {
                name,
                generics,
                associated_types,
            }
        }

        /// The interface *existential* type (`Ty::Interface`) denoted by this
        /// constraint, with default attributes.
        ///
        /// A constraint may pin only some associated types whereas a
        /// fully-specified existential pins all of them; this lifts the
        /// constraint verbatim, so the result carries exactly the bindings the
        /// constraint holds. Generated for every member, so each member's
        /// renderer (and any other consumer of the existential view) reads it
        /// from its own satellite.
        pub fn to_ty(&self) -> Ty<N> {
            Ty::Interface(
                self.name.clone(),
                self.generics.clone(),
                self.associated_types.clone(),
            )
        }
    }

    /// The unified type representation for BAML, used from VIR through runtime.
    ///
    /// Contains both core runtime variants and compiler-only variants.
    /// Runtime code holds a [`RuntimeTy`], which has none of the latter:
    /// `lower_to_runtime` is the boundary that rejects them.
    ///
    #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, borsh::BorshSerialize, borsh::BorshDeserialize)]
    #[borsh(use_discriminant = true)]
    pub enum Ty<N: Clone = TypeName> {
        #[axis(concrete)]
        Int = 0,
        #[axis(concrete)]
        Bigint = 1,
        #[axis(concrete)]
        Float = 2,
        #[axis(concrete)]
        String = 3,
        #[axis(concrete)]
        Bool = 4,
        #[axis(concrete)]
        Null = 5,
        #[axis(concrete)]
        Uint8Array = 6,
        /// A host media value of a kind, as the SDK generators and recordings
        /// describe it. Only `CodegenTy` and the recorded members carry it:
        /// to the compiler and the runtime, media is the `baml.media` classes.
        #[axis(media)]
        Media(MediaKind) = 7,
        /// A literal type — a single value (`1`, `"hi"`, `true`) as a type. The
        /// [`Freshness`] flag is compiler-only (fresh literals widen at mutable
        /// binding sites); it is normalized to `Regular` at the runtime boundary.
        #[axis(literal)]
        Literal(Literal, Freshness) = 8,
        #[axis(concrete)]
        Class(N, Box<[Ty<N>]>) = 9,
        /// An interface existential type, equivalent to Rust `dyn Trait`.
        /// Must specify all generic type args and all associated types.
        #[axis(abstract)]
        Interface(N, Box<[Ty<N>]>, Box<[(Name, Ty<N>)]>) = 10,
        #[axis(concrete)]
        Enum(N) = 11,
        /// A specific enum variant — `Status.HttpError`.
        #[axis(literal)]
        EnumVariant(N, Name) = 12,
        #[axis(concrete)]
        List(Box<Ty<N>>) = 13,
        #[axis(concrete)]
        Map {
            key: Box<Ty<N>>,
            value: Box<Ty<N>>,
        } = 14,
        #[axis(abstract)]
        Union(Box<[Ty<N>]>) = 15,

        /// Function/arrow type: `(T1, T2, ...) -> R throws E`.
        #[axis(concrete)]
        Function {
            params: Box<[FunctionParamTy<N>]>,
            ret: Box<Ty<N>>,
            throws: Box<Ty<N>>,
        } = 16,
        /// A future handle — the result of `schedule_future` or `spawn`
        /// before `await`.
        ///
        /// Carries both the value type the future resolves to and the error
        /// type the future may throw. A future whose body statically cannot
        /// throw has error type `never`.
        #[axis(concrete)]
        Future(Box<Ty<N>>, Box<Ty<N>>) = 17,
        // reserved: 18 was `RustType`, the type of a field holding Rust-owned
        // state, which a `rust class` holds instead.
        /// The `reflect.Type` metatype — a runtime value that wraps a `Ty`
        /// (reflection). A leaf concrete type.
        #[axis(concrete)]
        Type = 19,
        /// Opaque resource handle — file, socket, or HTTP response body. A leaf
        /// concrete type whose *values* are concrete Rust types on the VM heap; the
        /// type system treats it nominally (no structural decomposition).
        ///
        /// Renders as its qualified name `ai.Resource`.
        #[axis(concrete)]
        Resource = 20,
        /// Opaque structured prompt tree for LLM calls. A leaf concrete type whose
        /// *values* are concrete Rust types on the VM heap; the type system treats
        /// it nominally (no structural decomposition).
        ///
        /// Renders as its qualified name `ai.Prompt`.
        #[axis(concrete)]
        PromptAst = 21,

        // reserved: 22 was `Void`, a second unit type beside `Null`. BAML has
        // one unit type (`null`); `void` is a source spelling of it.
        // reserved = 23
        /// Only recursive aliases survive lower_ty; non-recursive are expanded.
        #[axis(special)]
        TypeAlias(N) = 24,
        /// A type variable (generic parameter) — e.g. `T` in `Array<T>`. Bound
        /// during inference; can survive at runtime only inside reflective generic
        /// metadata.
        #[axis(typevar)]
        TypeVar(ParamTy) = 25,
        /// Associated type projection, e.g. `P.Output` or `(T as Iterator).Item`. Bound
        /// during inference; can survive at runtime only inside reflective generic
        /// metadata. Split into its own `projection` axis (distinct from `typevar`)
        /// so a template can carry an unresolved projection without also admitting
        /// a name-based `TypeVar`.
        #[axis(projection)]
        AssociatedTypeProjection {
            base: Box<Ty<N>>,
            /// The declaring interface of this projection — always known: the TIR
            /// resolves `(base as I).member` to its interface `I` (or lowers to
            /// `Ty::Error` when it cannot be determined), so a resolved projection
            /// never lacks its qualifier. This is what lets a realized-base
            /// projection reduce to the impl's binding at substitution time.
            interface: Box<Interface<N>>,
            member: Name,
        } = 26,
        /// The top type - may have any concrete value.
        ///
        /// Similar to TypeScript's `unknown` - any value can be passed where
        /// `Unknown` is expected, but `Unknown` cannot be used
        /// where a specific type is required.
        ///
        /// Used in llm.baml for functions like:
        /// ```baml
        /// function render_prompt(function_name: string, args: map<string, unknown>) -> PromptAst
        /// ```
        #[axis(abstract)]
        Unknown = 27,
        /// The bottom type — an expression that never produces a value (`return`,
        /// `break`, `continue`, diverging blocks). A subtype of every type.
        #[axis(never)]
        Never = 28,

        // --- Compiler-only sentinels: present during type checking, refused
        // at the runtime boundary (`lower_to_runtime`). Each sits on its own axis
        // because the pipeline's stages admit them differently: `error` is
        // carried by every compiler-side member (a diagnosed failure is a
        // legitimate final answer), while `lower` exists only in `LoweringTy`
        // (a finalized type is an answer, never a question).
        // reserved: 29 was `Unknown`, the TIR-era second error-recovery
        // sentinel. The inference engine has exactly one (`Error`); TIR's other
        // uses of `Unknown` are an absent expectation and a fresh inference
        // variable, neither of which is a type.
        /// Error sentinel: a hard type error was emitted for this expression.
        #[axis(error)]
        Error = 30,
        // reserved: 31 and 32 were `EvolvingList`/`EvolvingMap`, the TIR-era
        // empty-container refinement helpers. The inference engine expresses the
        // same thing honestly as `List`/`Map` over inference variables.
        /// Inference hole — the wildcard `_` written in a type-argument or
        /// `throws`-clause position. A leaf placeholder that asks the checker to
        /// infer the type at this slot from surrounding context (the initializer
        /// of a `let`, or the inferred effective throw set). Lowering mints it;
        /// the policy folds consume it — signatures reject survivors, inference
        /// instantiates each hole as a fresh table variable. It must never
        /// survive to a finalized `Ty` (the narrowing conversion rejects it).
        #[axis(lower)]
        Infer = 33,

        // --- Template-only: a positional reference into an enclosing frame's
        // type arguments, present only in `TyTemplate` (the `frame` axis). It
        // always materializes to exactly one type.
        /// A De Bruijn reference to the n-th type argument of the enclosing
        /// call frame. Materialized to a concrete type by `TyTemplate::substitute`
        /// against the frame's `type_args`; the template-space replacement for a
        /// name-based `TypeVar`.
        #[axis(frame)]
        TypeArgRef(u32) = 34,
        // reserved = 35 (the removed `TypeArgRefOrWildcard` dispatch-guard ref)
        // reserved = 36 (the removed `Wildcard` match-any hole)

        /// A live inference-table variable. ALWAYS a variable: the syntactic
        /// `_` hole is unrepresentable here (it lives on the `lower` axis,
        /// which the interned member excludes) — lowering never interns, so by
        /// the time a type is interned every hole has been instantiated
        /// (`ingest_lowered`) or rejected (`reject_holes`). Present only in
        /// [`InferTy`] (the `infer` axis): inference-engine-internal, must
        /// never survive `resolve_all`. The discriminant is nominal — the
        /// interned member is never transmuted or serialized — but stays
        /// unique so declaration order keeps `Ord` parity meaningful.
        #[axis(infer)]
        InferVar {
            var: crate::interned::InferVar,
        } = 37,
        #[axis(concrete)]
        Tuple(Box<[Ty<N>]>) = 38,
        /// A generic type alias application (`Message<Event>`). Present only in
        /// compiler-side types; expands before `lower_to_runtime`.
        #[axis(generic_alias)]
        GenericTypeAlias(N, Box<[Ty<N>]>) = 39,
        /// A fresh [`Self::EnumVariant`]: the type of a written `Color.Red`,
        /// which widens to `Color` where a fresh literal widens to its
        /// primitive. Only inference widens, so only its types say so; every
        /// conversion out of them gives the `EnumVariant`.
        #[axis(infer)]
        FreshEnumVariant(N, Name) = 40,
        /// Built-in deep read-only compiler type qualifier (`ReadOnly<T>`).
        /// Erased to `T` at the MIR / runtime boundary.
        #[axis(readonly)]
        ReadOnly(Box<Ty<N>>) = 41,
    }
}

#[cfg(test)]
mod tests {
    use borsh::BorshDeserialize;

    use crate::{
        CodegenTy, ConcreteRealizedTy, ConcreteTy, FunctionParamTy, LoweringTy, MediaKind, Name,
        NotRealizedTy, NotRuntimeTy, NotTy, RealizedTy, RuntimeTy, Ty, TyTemplate, TypeName,
    };

    fn qtn(s: &str) -> TypeName {
        TypeName::local(Name::new(s))
    }

    /// A deeply-nested type that is realized (no type variables) and has a
    /// concrete top-level variant, so it is representable in every member.
    /// Exercises `Map`/`List`/`Union`, the `Function` satellite +
    /// its parameters, and the `Interface<TypeName>` binding list.
    fn deep_concrete() -> Ty<TypeName> {
        Ty::Map {
            key: Box::new(Ty::String),
            value: Box::new(Ty::Function {
                params: Box::new([
                    FunctionParamTy::required(Some(Name::new("x")), Ty::Int),
                    FunctionParamTy::optional(Some(Name::new("y")), Ty::List(Box::new(Ty::Bool))),
                ]),
                ret: Box::new(Ty::Interface(
                    qtn("Iterator"),
                    Box::new([Ty::Union(Box::new([Ty::Int, Ty::Null]))]),
                    Box::new([(Name::new("Item"), Ty::String)]),
                )),
                throws: Box::new(Ty::Never),
            }),
        }
    }

    /// A head carrying a lifetime, as the runtime's heap-branded head will: an
    /// identity plus the epoch it was read in. Nothing along a conversion may
    /// demand `N: 'static`.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
    struct Branded<'p>(u32, std::marker::PhantomData<&'p u8>);

    fn brand<'p>(_epoch: &'p u8, id: u32) -> Branded<'p> {
        Branded(id, std::marker::PhantomData)
    }

    #[test]
    fn conversions_hold_at_a_head_carrying_a_lifetime() {
        // A real, non-`'static` lifetime: every head borrows `epoch`.
        let epoch = 0u8;
        let t: Ty<Branded<'_>> = Ty::Map {
            key: Box::new(Ty::Class(brand(&epoch, 7), Box::new([Ty::Int]))),
            value: Box::new(Ty::List(Box::new(Ty::Enum(brand(&epoch, 9))))),
        };

        let rt = RuntimeTy::<Branded<'_>>::try_from(&t).unwrap();
        let rz = RealizedTy::<Branded<'_>>::try_from(&t).unwrap();
        assert_eq!(Ty::from(&rt), t);
        assert_eq!(Ty::from(rt.clone()), t);
        assert_eq!(rt.as_ty(), &t);
        assert_eq!(rz.as_runtime_ty(), &rt);
        assert_eq!(<&RealizedTy<Branded<'_>>>::try_from(&t), Ok(&rz));

        let ct = ConcreteTy::<Branded<'_>>::try_from(&rt).unwrap();
        assert_eq!(RuntimeTy::from(&ct), rt);
        assert_eq!(Ty::from(&ct), t);
    }

    /// A stand-in for the interned/heap-anchored head the runtime will carry:
    /// a `Copy` id, laid out nothing like the default [`TypeName`].
    type Interned = Ty<u32>;

    /// The family is genuinely parameterized, not `TypeName` with a parameter
    /// bolted on. Worth its own test because the guarantees the generated code
    /// rests on are *per monomorphization*: each conversion carries a `const`
    /// size + align assert that is only evaluated at the instantiations actually
    /// used, so a family that silently only worked at `TypeName` would look
    /// perfectly healthy until the runtime introduced its own head. Exercising a
    /// second `N` end-to-end — every conversion shape, in both directions — is
    /// what makes that failure a compile error here rather than there.
    #[test]
    fn conversions_hold_at_a_non_default_head() {
        let t: Interned = Ty::Map {
            key: Box::new(Ty::Class(7, Box::new([Ty::Int]))),
            value: Box::new(Ty::Function {
                params: Box::new([FunctionParamTy::required(Some(Name::new("x")), Ty::Enum(9))]),
                ret: Box::new(Ty::Interface(
                    11,
                    Box::new([Ty::Bool]),
                    Box::new([(Name::new("Item"), Ty::String)]),
                )),
                throws: Box::new(Ty::Never),
            }),
        };

        // Deep, equal-size pairs: the reinterpreting conversions and the
        // borrowed upcast.
        let rt = RuntimeTy::<u32>::try_from(&t).unwrap();
        let rz = RealizedTy::<u32>::try_from(&t).unwrap();
        assert_eq!(Ty::from(&rt), t);
        assert_eq!(Ty::from(rt.clone()), t);
        assert_eq!(rt.as_ty(), &t);
        assert_eq!(rz.as_runtime_ty(), &rt);
        assert_eq!(<&RealizedTy<u32>>::try_from(&t), Ok(&rz));

        // A shallow member, whose conversions take the structural walk instead.
        let ct = ConcreteTy::<u32>::try_from(&rt).unwrap();
        assert_eq!(RuntimeTy::from(&ct), rt);
        assert_eq!(Ty::from(&ct), t);

        // Narrowing still rejects by name at a nested depth.
        let bad: Interned = Ty::List(Box::new(Ty::Error));
        assert_eq!(
            RuntimeTy::<u32>::try_from(&bad),
            Err(NotRuntimeTy { variant: "Error" })
        );

        // And the wire format round-trips over the substituted head.
        assert_eq!(
            Ty::<u32>::try_from_slice(&borsh::to_vec(&t).unwrap()).unwrap(),
            t
        );
    }

    /// Every head is reachable through `visit_heads`, at every nesting depth and
    /// through every shape that can carry one.
    ///
    /// This is the property a relocating collector rests on: a head the walk
    /// misses is a pointer that never gets forwarded, i.e. a dangling reference
    /// after the next move. The walk is generated from the same variant list as
    /// the enum, so it cannot drift — this test pins that the *shapes* are all
    /// descended into (behind `Box`, through `Box<[_]>`, through the recursive field
    /// of a satellite, and through the `Box<[(Name, _)]>` associated-type binding,
    /// whose head sits in a tuple element).
    #[test]
    fn visit_heads_reaches_every_head() {
        let t: Interned = Ty::Map {
            // Behind a `Box`, with a head nested inside its generic arguments.
            key: Box::new(Ty::Class(1, Box::new([Ty::Enum(2)]))),
            value: Box::new(Ty::Function {
                // Through a satellite's recursive field.
                params: Box::new([FunctionParamTy::required(
                    Some(Name::new("x")),
                    Ty::EnumVariant(3, Name::new("V")),
                )]),
                ret: Box::new(Ty::Interface(
                    4,
                    // Through a sequence of nested types...
                    Box::new([Ty::TypeAlias(5)]),
                    // ...and through the tuple element of a binding list.
                    Box::new([(Name::new("Item"), Ty::Class(6, Box::new([])))]),
                )),
                throws: Box::new(Ty::Never),
            }),
        };

        let mut seen = Vec::new();
        t.visit_heads(&mut |head| seen.push(*head));
        assert_eq!(seen, vec![1, 2, 3, 4, 5, 6]);

        // The unique-borrow walk reaches exactly the same positions, and writes
        // through them — the forwarding step a moving collector performs.
        let mut forwarded = t.clone();
        forwarded.visit_heads_mut(&mut |head| *head += 100);
        let mut seen_after = Vec::new();
        forwarded.visit_heads(&mut |head| seen_after.push(*head));
        assert_eq!(seen_after, vec![101, 102, 103, 104, 105, 106]);

        // A head-free type yields nothing rather than being skipped entirely.
        let leaf: Interned = Ty::List(Box::new(Ty::Int));
        let mut none = Vec::new();
        leaf.visit_heads(&mut |head| none.push(*head));
        assert!(none.is_empty());
    }

    /// `map_heads` rebuilds the whole tree at a different head type, carrying
    /// every head-free payload across unchanged.
    ///
    /// This is how the runtime will re-anchor a serialized `RuntimeTy<TypeName>`
    /// onto heap-backed heads at load, so the properties that matter are that no
    /// head is missed (the mapped-back value equals the original) and that
    /// nothing *but* the heads changes — a dropped `Name` would be a
    /// silent loss the head walkers cannot catch.
    #[test]
    fn map_heads_rebuilds_at_a_new_head() {
        // Covers a satellite in a sequence (`Function::params`), a satellite
        // behind a `Box` (the projection's `interface`), a head in a sequence
        // of nested types, and one in a binding's tuple.
        let t: Interned = Ty::AssociatedTypeProjection {
            base: Box::new(Ty::Function {
                params: Box::new([FunctionParamTy::required(
                    Some(Name::new("x")),
                    Ty::Class(1, Box::new([Ty::Enum(2)])),
                )]),
                ret: Box::new(Ty::Null),
                throws: Box::new(Ty::Never),
            }),
            interface: Box::new(crate::Interface::new(
                3,
                Box::new([Ty::TypeAlias(4)]),
                Box::new([(Name::new("Item"), Ty::EnumVariant(5, Name::new("V")))]),
            )),
            member: Name::new("Out"),
        };

        let renamed: Ty<String> = t.map_heads(&mut |head| format!("h{head}"));
        let mut seen = Vec::new();
        renamed.visit_heads(&mut |head| seen.push(head.clone()));
        assert_eq!(seen, ["h1", "h2", "h3", "h4", "h5"]);

        // Mapping back is the identity: every head was reached, and every
        // non-head field survived the round trip.
        let back: Interned = renamed.map_heads(&mut |head| head[1..].parse().unwrap());
        assert_eq!(back, t);

        // The fallible form stops at the first head it cannot resolve — a
        // failed head lookup must surface, not leave a stand-in behind.
        let rejected: Result<Ty<String>, u32> = t.try_map_heads(&mut |head| match head {
            3 => Err(*head),
            _ => Ok(format!("h{head}")),
        });
        assert_eq!(rejected, Err(3));
    }

    /// The child walkers reach every nested type position once, including the
    /// ones inside satellites, and `map_children` is the identity when `f` is.
    /// A pass over a whole tree is `f` recursing: the structural match lives
    /// in the macro, so no consumer re-lists the variants.
    #[test]
    fn child_walkers_reach_every_nested_type() {
        let t: Interned = Ty::AssociatedTypeProjection {
            base: Box::new(Ty::Function {
                params: Box::new([FunctionParamTy::required(
                    Some(Name::new("x")),
                    Ty::Class(1, Box::new([Ty::Enum(2)])),
                )]),
                ret: Box::new(Ty::Null),
                throws: Box::new(Ty::Never),
            }),
            interface: Box::new(crate::Interface::new(
                3,
                Box::new([Ty::TypeAlias(4)]),
                Box::new([(Name::new("Item"), Ty::EnumVariant(5, Name::new("V")))]),
            )),
            member: Name::new("Out"),
        };

        // Direct children only: the projection's base, then the interface's
        // generics and bindings; the function's own children are one level down.
        let mut direct = Vec::new();
        t.visit_children(&mut |child| direct.push(child.clone()));
        assert_eq!(direct.len(), 3);
        assert!(matches!(direct[0], Ty::Function { .. }));
        assert_eq!(direct[1], Ty::TypeAlias(4));
        assert_eq!(direct[2], Ty::EnumVariant(5, Name::new("V")));

        assert_eq!(t.map_children(&mut Clone::clone), t);

        // A whole-tree rewrite recurses through `f`.
        fn never_to_unknown(ty: &Interned) -> Interned {
            match ty {
                Ty::Never => Ty::Unknown,
                other => other.map_children(&mut never_to_unknown),
            }
        }
        let rewritten = never_to_unknown(&t);
        let Ty::AssociatedTypeProjection { base, .. } = &rewritten else {
            panic!("shape changed");
        };
        let Ty::Function { params, throws, .. } = &**base else {
            panic!("shape changed");
        };
        assert_eq!(**throws, Ty::Unknown);
        assert_eq!(params[0].name, Some(Name::new("x")));

        let mut none = Vec::new();
        Ty::<u32>::Literal(crate::Literal::Int(1), crate::Freshness::Regular)
            .visit_children(&mut |child| none.push(child.clone()));
        assert!(none.is_empty());
    }

    /// A type variable nested inside a concrete container: representable in
    /// `RuntimeTy<TypeName>` but not `RealizedTy<TypeName>`.
    fn with_typevar() -> Ty<TypeName> {
        Ty::List(Box::new(Ty::type_var("T")))
    }

    /// Widening (`From`) reaches every member above `deep_concrete()`, by ref
    /// and by owned move, and narrowing inverts it.
    #[test]
    fn conversion_matrix_round_trips() {
        let t = deep_concrete();
        let rt = RuntimeTy::try_from(&t).unwrap();
        let cg = CodegenTy::from(&RealizedTy::try_from(&t).unwrap());
        let rz = RealizedTy::try_from(&t).unwrap();
        let ct = ConcreteTy::try_from(&rt).unwrap();
        let crz = ConcreteRealizedTy::try_from(&rz).unwrap();

        // RealizedTy<TypeName> ≤ RuntimeTy<TypeName> ≤ Ty<TypeName> (deep), by ref + owned move.
        assert_eq!(Ty::from(&rt), t);
        assert_eq!(Ty::from(rt.clone()), t);
        assert_eq!(RealizedTy::try_from(&cg).unwrap(), rz);
        assert_eq!(Ty::from(&rz), t);
        assert_eq!(RuntimeTy::from(&rz), rt);
        assert_eq!(RuntimeTy::from(rz.clone()), rt);

        // ConcreteTy<TypeName> ≤ RuntimeTy<TypeName> ≤ Ty<TypeName> (ConcreteTy<TypeName>→RuntimeTy<TypeName> is shallow: same child).
        assert_eq!(RuntimeTy::from(&ct), rt);
        assert_eq!(RuntimeTy::from(ct.clone()), rt);
        assert_eq!(Ty::from(&ct), t);

        // ConcreteRealizedTy<TypeName> ≤ {ConcreteTy<TypeName>, RealizedTy<TypeName>, RuntimeTy<TypeName>, Ty<TypeName>}.
        assert_eq!(RealizedTy::from(&crz), rz);
        assert_eq!(ConcreteTy::from(&crz), ct);
        assert_eq!(ConcreteTy::from(crz.clone()), ct);
        assert_eq!(RuntimeTy::from(&crz), rt);
        assert_eq!(Ty::from(&crz), t);

        // Narrowing inverts widening for the remaining edges.
        assert_eq!(ConcreteTy::try_from(&t).unwrap(), ct);
        assert_eq!(ConcreteRealizedTy::try_from(&rt).unwrap(), crz);
        assert_eq!(ConcreteRealizedTy::try_from(&ct).unwrap(), crz);
        assert_eq!(ConcreteRealizedTy::try_from(&t).unwrap(), crz);
    }

    /// The finalized `Ty<TypeName>` ⊂ `LoweringTy<TypeName>` pair: widening is the zero-cost
    /// reinterpretation (every answer is a valid question-stage value), and
    /// narrowing rejects a hole at any depth — the type-level form of "a
    /// finalized type is an answer, never a question".
    #[test]
    fn finalized_ty_rejects_holes() {
        let t = deep_concrete();
        let lt = LoweringTy::from(&t);
        assert_eq!(t.as_lowering_ty(), &lt);
        assert_eq!(Ty::try_from(&lt).unwrap(), t);

        let open: LoweringTy<TypeName> = LoweringTy::List(Box::new(LoweringTy::Infer));
        assert_eq!(Ty::try_from(&open), Err(NotTy { variant: "Infer" }));
        // An `Error` is a finalized answer, so it narrows fine.
        let errored: LoweringTy<TypeName> = LoweringTy::List(Box::new(LoweringTy::Error));
        assert!(Ty::try_from(&errored).is_ok());
    }

    /// `RealizedTy<TypeName>` deeply rejects type variables (by name); `RuntimeTy<TypeName>` keeps
    /// them.
    #[test]
    fn realized_rejects_type_variables() {
        let t = with_typevar();
        assert!(RuntimeTy::try_from(&t).is_ok());
        assert_eq!(
            RealizedTy::try_from(&t),
            Err(NotRealizedTy { variant: "TypeVar" })
        );
    }

    /// Codegen types carry media, which no compiler or runtime member does:
    /// read as one of those, a kind is its `baml.media` class and media of
    /// any kind is the interface those classes implement.
    #[test]
    fn codegen_media_reads_as_what_it_names() {
        let codegen = CodegenTy::List(Box::new(CodegenTy::Media(MediaKind::Image)));
        assert_eq!(codegen.to_string(), "image[]");
        assert_eq!(
            codegen.to_runtime(),
            RuntimeTy::List(Box::new(RuntimeTy::Class(
                TypeName::from_dotted_path("baml.media.Image"),
                Box::new([])
            )))
        );
        assert_eq!(
            CodegenTy::Media(MediaKind::Generic).to_runtime(),
            RuntimeTy::Interface(
                TypeName::from_dotted_path(MediaKind::INTERFACE_NAME),
                Box::new([]),
                Box::new([])
            )
        );
    }

    /// Borsh serialization round-trips for every member.
    #[test]
    fn borsh_round_trips() {
        let t = deep_concrete();
        let rt = RuntimeTy::try_from(&t).unwrap();
        let cg = CodegenTy::from(&RealizedTy::try_from(&t).unwrap());
        let rz = RealizedTy::try_from(&t).unwrap();
        let ct = ConcreteTy::try_from(&rt).unwrap();
        let crz = ConcreteRealizedTy::try_from(&rz).unwrap();

        assert_eq!(Ty::try_from_slice(&borsh::to_vec(&t).unwrap()).unwrap(), t);
        assert_eq!(
            RuntimeTy::try_from_slice(&borsh::to_vec(&rt).unwrap()).unwrap(),
            rt
        );
        assert_eq!(
            CodegenTy::try_from_slice(&borsh::to_vec(&cg).unwrap()).unwrap(),
            cg
        );
        assert_eq!(
            RealizedTy::try_from_slice(&borsh::to_vec(&rz).unwrap()).unwrap(),
            rz
        );
        assert_eq!(
            ConcreteTy::try_from_slice(&borsh::to_vec(&ct).unwrap()).unwrap(),
            ct
        );
        assert_eq!(
            ConcreteRealizedTy::try_from_slice(&borsh::to_vec(&crz).unwrap()).unwrap(),
            crz
        );
    }

    /// Serialize at an explicitly named member. Variant construction alone
    /// leaves the head parameter `N` open, and these assertions are about one
    /// member at the default head — so each names the member it locks.
    fn tag<T: borsh::BorshSerialize>(value: T) -> u8 {
        borsh::to_vec(&value).unwrap()[0]
    }

    /// Lock the Borsh wire format. Every family member uses the explicit master
    /// discriminants, with the slots of removed variants (18, 22, 23, 29, 31,
    /// 32, 35, 36) left reserved.
    /// `Infer`'s tag of 33 is what proves a removed variant leaves a gap rather
    /// than renumbering the tail.
    #[test]
    fn borsh_uses_explicit_discriminants() {
        assert_eq!(tag::<Ty<TypeName>>(Ty::Int), 0);
        assert_eq!(
            tag::<CodegenTy<TypeName>>(CodegenTy::Media(MediaKind::Image)),
            7
        );
        // Tag 7 stays reserved in the members without media: bytes that carry
        // it do not decode as one of them.
        let media = borsh::to_vec(&CodegenTy::<TypeName>::Media(MediaKind::Image)).unwrap();
        assert!(RuntimeTy::<TypeName>::try_from_slice(&media).is_err());
        assert_eq!(tag::<Ty<TypeName>>(Ty::List(Box::new(Ty::Bool))), 13);
        assert_eq!(tag::<Ty<TypeName>>(Ty::Type), 19);
        assert_eq!(tag::<LoweringTy<TypeName>>(LoweringTy::Infer), 33);
        assert_eq!(
            tag::<RuntimeTy<TypeName>>(RuntimeTy::TypeAlias(qtn("Alias"))),
            24
        );
        // Filtered family members use the same master tags rather than local
        // declaration-order indices.
        assert_eq!(tag::<RealizedTy<TypeName>>(RealizedTy::Unknown), 27);
        assert_eq!(
            tag::<TyTemplate<TypeName>>(TyTemplate::TypeAlias(qtn("Alias"))),
            24
        );
        assert_eq!(tag::<TyTemplate<TypeName>>(TyTemplate::TypeArgRef(0)), 34);
        assert_eq!(tag::<ConcreteTy<TypeName>>(ConcreteTy::Never), 28);
    }

    /// Lock the bytes of a whole tree, not only its tags: an artifact or a
    /// recording written by one build is read by another. A round trip cannot
    /// show a change, since it would write and read the new bytes alike.
    #[test]
    fn borsh_writes_these_bytes() {
        let tree: RuntimeTy<u32> = RuntimeTy::Function {
            params: Box::new([crate::RuntimeFunctionParamTy::optional(
                Some(Name::new("x")),
                RuntimeTy::List(Box::new(RuntimeTy::Int)),
            )]),
            ret: Box::new(RuntimeTy::Interface(
                7,
                Box::new([RuntimeTy::Enum(8)]),
                Box::new([(Name::new("Item"), RuntimeTy::String)]),
            )),
            throws: Box::new(RuntimeTy::Never),
        };
        assert_eq!(
            borsh::to_vec(&tree).unwrap(),
            [
                16, // Function
                1, 0, 0, 0, // params: one
                1, 1, 0, 0, 0, b'x', // name: Some("x")
                13, 0, // ty: List(Int)
                1, // mode: Optional
                0, // pass_mode: Read
                10, 7, 0, 0, 0, // ret: Interface(7, ..)
                1, 0, 0, 0, 11, 8, 0, 0, 0, // generics: [Enum(8)]
                1, 0, 0, 0, // associated types: one
                4, 0, 0, 0, b'I', b't', b'e', b'm', 3,  // ("Item", String)
                28, // throws: Never
            ]
        );
    }

    /// The leading byte of a `#[repr(C, u8)]` value is its discriminant. Reading
    /// it directly lets us assert a logical variant carries the same *in-memory*
    /// tag in every member — the premise the zero-cost `transmute` upcasts rest
    /// on. Borsh uses these same explicit discriminants for its wire tags.
    fn in_memory_tag<T>(v: &T) -> u8 {
        // SAFETY: every family member is `#[repr(C, u8)]`, so its first byte is
        // the `u8` discriminant.
        unsafe { *(v as *const T as *const u8) }
    }

    #[test]
    fn in_memory_discriminants_are_consistent_across_members() {
        // `Unknown` is master variant #27; `RealizedTy<TypeName>` drops the
        // `typevar` and `projection` variants before it, yet its tag stays 27.
        assert_eq!(in_memory_tag::<Ty<TypeName>>(&Ty::Unknown), 27);
        assert_eq!(
            in_memory_tag::<RuntimeTy<TypeName>>(&RuntimeTy::Unknown),
            27
        );
        assert_eq!(
            in_memory_tag::<CodegenTy<TypeName>>(&CodegenTy::Unknown),
            27
        );
        assert_eq!(
            in_memory_tag::<RealizedTy<TypeName>>(&RealizedTy::Unknown),
            27
        );
        // `Never` (#28) is shared and tag-stable across the deep members.
        assert_eq!(in_memory_tag::<Ty<TypeName>>(&Ty::Never), 28);
        assert_eq!(in_memory_tag::<CodegenTy<TypeName>>(&CodegenTy::Never), 28);
        assert_eq!(
            in_memory_tag::<RealizedTy<TypeName>>(&RealizedTy::Never),
            28
        );
        // A leaf concrete variant present in every member, shallow ones included.
        assert_eq!(in_memory_tag::<Ty<TypeName>>(&Ty::Int), 0);
        assert_eq!(in_memory_tag::<CodegenTy<TypeName>>(&CodegenTy::Int), 0);
        assert_eq!(in_memory_tag::<ConcreteTy<TypeName>>(&ConcreteTy::Int), 0);
        assert_eq!(
            in_memory_tag::<ConcreteRealizedTy<TypeName>>(&ConcreteRealizedTy::Int),
            0
        );
        // The template-only frame leaf keeps its master tag.
        assert_eq!(
            in_memory_tag::<TyTemplate<TypeName>>(&TyTemplate::TypeArgRef(0)),
            34
        );
    }

    /// The borrowed upcast (`RuntimeTy::as_ty`, `RealizedTy::as_runtime_ty`, …)
    /// reinterprets in place and yields a `&Super` structurally equal to the
    /// owned widening — proving the `transmute` produces the right *value*, not
    /// merely a same-sized one, at every nesting depth of `deep_concrete()`.
    #[test]
    fn borrowed_upcast_matches_owned_widening() {
        let t = deep_concrete();
        let rt = RuntimeTy::try_from(&t).unwrap();
        let cg = CodegenTy::from(&RealizedTy::try_from(&t).unwrap());
        let rz = RealizedTy::try_from(&t).unwrap();

        // Reinterpreting the narrower value yields the wider value by reference.
        assert_eq!(rt.as_ty(), &t);
        assert_eq!(rz.as_ty(), &t);
        assert_eq!(rz.as_codegen_ty(), &cg);
        assert_eq!(rz.as_runtime_ty(), &rt);

        // And it agrees with the owned `From` (also a transmute) on equal input.
        assert_eq!(rt.as_ty(), &Ty::from(rt.clone()));
        assert_eq!(rz.as_runtime_ty(), &RuntimeTy::from(rz.clone()));
    }

    /// Narrowing a representable value: the borrow-to-borrow `TryFrom<&Super>
    /// for &Sub` validates in place and reinterprets the borrow without copying;
    /// the owned `TryFrom` validates then moves the tree. Both agree with the
    /// narrower value at every depth.
    #[test]
    fn downcast_validates_then_reinterprets() {
        let t = deep_concrete();
        let rt = RuntimeTy::try_from(&t).unwrap();
        let cg = CodegenTy::from(&RealizedTy::try_from(&t).unwrap());
        let rz = RealizedTy::try_from(&t).unwrap();

        // Borrow-to-borrow narrowing yields `Ok(&narrower)` at every depth.
        assert_eq!(<&RuntimeTy<TypeName>>::try_from(&t), Ok(&rt));
        assert_eq!(<&RealizedTy<TypeName>>::try_from(&cg), Ok(&rz));
        assert_eq!(<&RealizedTy<TypeName>>::try_from(&t), Ok(&rz));
        assert_eq!(<&RealizedTy<TypeName>>::try_from(&rt), Ok(&rz));

        // Owned `TryFrom` (validate + move-transmute, no rebuild) agrees.
        assert_eq!(RuntimeTy::try_from(t.clone()).unwrap(), rt);
        assert_eq!(RealizedTy::try_from(t.clone()).unwrap(), rz);
        assert_eq!(RealizedTy::try_from(rt.clone()).unwrap(), rz);
    }

    /// The validation walk is complete: an unrepresentable variant nested at any
    /// depth makes the narrowing fail — with the offending variant named, since
    /// `TryFrom` carries an error — rather than transmute into an invalid
    /// discriminant.
    #[test]
    fn downcast_rejects_unrepresentable_at_depth() {
        // `TypeVar` under a `List`: a valid `RuntimeTy<TypeName>` (keeps `typevar`), not a
        // valid `RealizedTy<TypeName>` (drops it) — the error names the culprit.
        let tv = with_typevar();
        let tv_rt = <&RuntimeTy<TypeName>>::try_from(&tv).unwrap();
        assert_eq!(
            <&RealizedTy<TypeName>>::try_from(&tv),
            Err(NotRealizedTy { variant: "TypeVar" })
        );
        assert_eq!(
            <&RealizedTy<TypeName>>::try_from(tv_rt),
            Err(NotRealizedTy { variant: "TypeVar" })
        );

        // A `tir`-only `Error` buried in a map value: not even a `RuntimeTy<TypeName>`.
        let bad = Ty::Map {
            key: Box::new(Ty::String),
            value: Box::new(Ty::List(Box::new(Ty::Error))),
        };
        assert_eq!(
            <&RuntimeTy<TypeName>>::try_from(&bad),
            Err(NotRuntimeTy { variant: "Error" })
        );
        assert_eq!(
            <&RealizedTy<TypeName>>::try_from(&bad),
            Err(NotRealizedTy { variant: "Error" })
        );
        assert_eq!(
            RuntimeTy::try_from(bad),
            Err(NotRuntimeTy { variant: "Error" })
        );
    }

    /// A second family of indirections, sharing where `Boxed` owns: what a
    /// node over anything but boxes looks like to the traits written for it.
    enum Shared {}

    // SAFETY: an `Rc<T>` is an address and an `Rc<[T]>` an address and a
    // length, whatever `T` is. The counts are kept the same way for each, and
    // the last drop frees what was allocated, which has the same layout. An
    // `Rc` gives a `&mut` to its referent only while it is the only one.
    #[expect(unsafe_code)]
    unsafe impl crate::RefLike for Shared {
        type One<T> = std::rc::Rc<T>;
        type Many<T> = std::rc::Rc<[T]>;
    }

    // SAFETY: a cloned `Rc` has the same referent.
    #[expect(unsafe_code)]
    unsafe impl crate::CloneRef for Shared {
        fn clone_one<T: Clone>(one: &std::rc::Rc<T>) -> std::rc::Rc<T> {
            std::rc::Rc::clone(one)
        }

        fn clone_many<T: Clone>(many: &std::rc::Rc<[T]>) -> std::rc::Rc<[T]> {
            std::rc::Rc::clone(many)
        }
    }

    // SAFETY: an `Rc` gives out only its referent, which nothing writes while
    // it is shared.
    #[expect(unsafe_code)]
    unsafe impl crate::ReadRef for Shared {
        fn one<T>(one: &std::rc::Rc<T>) -> &T {
            one
        }

        fn many<T>(many: &std::rc::Rc<[T]>) -> &[T] {
            many
        }
    }

    // Named at the family, as `Ty` is at `Boxed`: a constructor reached
    // through the alias knows its field types, so an array still coerces to
    // the sequence the variant holds.
    type SharedTy = crate::TyIn<TypeName, Shared>;
    type SharedParam = crate::FunctionParamTyIn<TypeName, Shared>;

    /// `map<string, (x: int, y?: bool[]) -> Iterator<int | null, Item = string>>`
    /// over `Shared`: [`deep_concrete`], child for child.
    fn deep_shared() -> SharedTy {
        use std::rc::Rc;

        use crate::FunctionParamMode;

        SharedTy::Map {
            key: Rc::new(SharedTy::String),
            value: Rc::new(SharedTy::Function {
                params: Rc::new([
                    SharedParam {
                        name: Some(Name::new("x")),
                        ty: SharedTy::Int,
                        mode: FunctionParamMode::Required,
                        pass_mode: baml_base::PassMode::Read,
                    },
                    SharedParam {
                        name: Some(Name::new("y")),
                        ty: SharedTy::List(Rc::new(SharedTy::Bool)),
                        mode: FunctionParamMode::Optional,
                        pass_mode: baml_base::PassMode::Read,
                    },
                ]),
                ret: Rc::new(SharedTy::Interface(
                    qtn("Iterator"),
                    Rc::new([SharedTy::Union(Rc::new([SharedTy::Int, SharedTy::Null]))]),
                    Rc::new([(Name::new("Item"), SharedTy::String)]),
                )),
                throws: Rc::new(SharedTy::Never),
            }),
        }
    }

    /// The traits a node has at any readable family agree with the ones the
    /// boxed tree has: the same text, the same hash, the same order. A tree
    /// stored behind other pointers is the same type to everything that
    /// compares, hashes or prints it.
    #[test]
    fn a_node_over_another_family_reads_as_the_boxed_tree() {
        use std::hash::{BuildHasher, RandomState};

        let boxed = deep_concrete();
        let shared = deep_shared();

        assert_eq!(format!("{shared:?}"), format!("{boxed:?}"));
        let hasher = RandomState::new();
        assert_eq!(hasher.hash_one(&shared), hasher.hash_one(&boxed));

        // Cloning a sharing family copies pointers, and the copy is equal.
        let copy = shared.clone();
        assert_eq!(copy, shared);
        let (SharedTy::Map { value: a, .. }, SharedTy::Map { value: b, .. }) = (&shared, &copy)
        else {
            unreachable!("both are the map built above")
        };
        assert!(std::rc::Rc::ptr_eq(a, b));

        // The walks read through the family: the same heads and children,
        // in the same order.
        let mut shared_heads = Vec::new();
        shared.visit_heads(&mut |head| shared_heads.push(head.clone()));
        let mut boxed_heads = Vec::new();
        boxed.visit_heads(&mut |head| boxed_heads.push(head.clone()));
        assert_eq!(shared_heads, boxed_heads);
        let mut shared_children = Vec::new();
        shared.visit_children(&mut |child| shared_children.push(format!("{child:?}")));
        let mut boxed_children = Vec::new();
        boxed.visit_children(&mut |child| boxed_children.push(format!("{child:?}")));
        assert_eq!(shared_children, boxed_children);

        // Mapping heads reads any family and builds the boxed tree, so the
        // identity map is how a tree behind other pointers is copied out.
        assert_eq!(shared.map_heads(&mut TypeName::clone), boxed);

        // The conversions between members hold at any family: a narrower
        // member is read in place, and widening it back is the same tree.
        let realized = <&crate::RealizedTyIn<TypeName, Shared>>::try_from(&shared)
            .unwrap_or_else(|not| unreachable!("the tree is realized: {not}"));
        assert_eq!(realized.as_ty(), &shared);
        let with_error: SharedTy = SharedTy::List(std::rc::Rc::new(SharedTy::Error));
        assert_eq!(
            <&crate::RealizedTyIn<TypeName, Shared>>::try_from(&with_error),
            Err(NotRealizedTy { variant: "Error" })
        );

        // Ordered as the boxed tree orders: by variant, then by children.
        let shared_list: SharedTy = SharedTy::List(std::rc::Rc::new(SharedTy::Int));
        let boxed_list: Ty<TypeName> = Ty::List(Box::new(Ty::Int));
        assert_eq!(shared_list.cmp(&shared), boxed_list.cmp(&boxed));
        assert_eq!(shared.cmp(&shared_list), boxed.cmp(&boxed_list));
        assert_eq!(
            shared_list.partial_cmp(&shared),
            boxed_list.partial_cmp(&boxed)
        );
        let longer: SharedTy = SharedTy::List(std::rc::Rc::new(SharedTy::List(std::rc::Rc::new(
            SharedTy::Int,
        ))));
        assert!(shared_list < longer);
        assert_ne!(shared_list, longer);
    }
}
