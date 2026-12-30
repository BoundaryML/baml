//! What inference records about a body: the output types of `infer_body`.

use super::*;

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
    pub(super) fn empty(throws: T) -> Self {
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
