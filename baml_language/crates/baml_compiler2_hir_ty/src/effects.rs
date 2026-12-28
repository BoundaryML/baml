//! BEP-91 effects: what a function can do outside the engine.
//!
//! An effect is a set of [`EffectTag`]s plus a set of [`Hole`]s. Users never
//! write one and a program is never rejected because of one: each consumer
//! reads the tags it cares about, and decides what a hole means for it.
//!
//! # Leaves
//!
//! Every `$rust_io_function` declares its tags with `//baml:effects`
//! (lowering rejects one that does not), and the compiler adds
//! [`EffectTag::RustIo`] to each, because each yields a sysop to the host.
//! `$spawn` and `$await_any` suspend. A native function touches nothing
//! itself. One marked `//baml:may_yield` can call back into BAML code: it
//! calls the callables it is handed (`list.map`, `reflect.call_any`) and the
//! interface methods it declares with `//baml:dispatches` (a map hashes its
//! keys). A native returns values built from its arguments, and a native
//! method marked `//baml:mut_self` stores its arguments into its receiver
//! (`list.push`).
//!
//! # Running code
//!
//! A body's effects are the union, over the code it runs, of:
//!
//! * the effects of each function it calls, with the callee's parameter
//!   variables ([`Hole::Param`]) instantiated by the arguments of that call;
//! * the effects of each function value it calls (below);
//! * `Suspend` for each `await`, and for each `spawn` plus its body's effects.
//!
//! "The code it runs" follows [`ExprBody::reachable_excluding_lambdas`]:
//! creating a closure has no effect; calling it does. Panics are not effects
//! and `catch` removes none. Mutually recursive functions are solved together,
//! by iterating to a fixpoint in a fixed order in the package's effect graph.
//!
//! # Function values
//!
//! Every value has a *value effect*: what calling any callable it is or
//! holds, at any depth, can do. A field, element or index of a value has the
//! value's own value effect, so a list of callbacks, a class with a function
//! field and a map of handlers are all tracked by what flowed into them
//! (BEP-91 page B, with one variable per value rather than per field). A value
//! whose type can hold no callable has none.
//!
//! * A local's value effect is the join of everything that flows into it: its
//!   initializer, the scrutinee it was bound from, every assignment, and every
//!   value a mutating call stores into it. Locals that can alias each other
//!   (`let ys = xs`, `xs.push(ys)`) share one value.
//! * A parameter's value effect is the variable [`Hole::Param`], which each
//!   call instantiates with its argument's value effect.
//! * A call's result has the callee's [`BodyAnalysis::returns`], instantiated.
//! * A callee that stores into a parameter ([`BodyAnalysis::mutates`]) widens
//!   the argument's value at each call. A value handed to code of this
//!   program the analysis does not trace (an interface method, a function
//!   value) is widened by [`Hole::Indirect`]. A package served from its
//!   interface carries its [`baml_bcu::ExportedEffects`] on the wire, so calls
//!   into it instantiate its exact tags, parameter flows, returns, and
//!   mutations.
//! * `Package.current()`'s value is everything its package can run
//!   ([`package_effects`]), so a function reached through reflection costs the
//!   package's effects; code compiled at run time is [`Hole::Top`].
//!
//! # Holes
//!
//! A call whose code this per-package inference cannot pick leaves a hole
//! naming where the rest is decided. A consumer that sees one package reads
//! any hole as "can do anything"; one that sees the whole program resolves it
//! against its candidates.

mod purity;
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque},
    sync::Arc,
};

use baml_base::Name;
use baml_compiler2_ast::{
    ArrayExprElement, BodyNode, BuiltinKind, CallArg, EffectTag, EffectTags, Expr, ExprBody,
    ExprId, MapExprMember, PatId, Pattern, Stmt, StmtId,
};
use baml_compiler2_hir::{
    body::{BodyOwnerId, FunctionBody, OwnerBody},
    loc::{DeclRef, FunctionLoc, LetLoc},
    scope::FileScopeId,
    semantic_index::{
        BindingId, BindingKind, DefinitionSite, ExprMetadataKey, ExprMetadataScope,
        FileSemanticIndex, PathResolution,
    },
};
pub(crate) use purity::callable_is_pure;

use crate::{
    extern_loc::{FunctionRef, InterfaceRef, extern_function_row},
    infer::{InferenceResult, MemberResolution, MethodCallee, ParamBinding, Receiver},
};

/// A place whose code is chosen outside this package's inference.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Hole<'db> {
    /// A call of `method` on a value of interface type `interface`: decided
    /// by every `implements` block of the program.
    InterfaceMethod {
        interface: InterfaceRef<'db>,
        method: Name,
    },
    /// A call of interface method `method` that a construct makes without a
    /// call expression: a `for` loop's `iter` and `next`, an operator's
    /// `eq`, `cmp`, `add`, …, a map hashing its keys, and a native function's
    /// declared dispatch (`//baml:dispatches`). Decided,
    /// like [`Hole::InterfaceMethod`], by the implementations of `method`.
    Dispatch(Name),
    /// Whatever the owner's parameter holds: its implicit effect variable
    /// (`TYPE_SYSTEM.md` rule 4, for effects, in every position). Each call of
    /// the owner replaces it with the value effect of its argument.
    Param(Name),
    /// A function value the inference does not trace to its creation: a
    /// global's, a lambda's own parameter, a value handed to code it cannot
    /// see. Decided by every function value of the program.
    Indirect,
    /// Code no analysis of this program can see, so it can do anything: code
    /// compiled at run time (`reflect.Package.compile`), and calls
    /// into a package served from its interface, whose bodies are not loaded.
    Top,
}

/// What running some code can do: tags, plus holes for what is decided
/// elsewhere.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Effects<'db> {
    pub tags: EffectTags,
    pub holes: HashSet<Hole<'db>>,
}

// SAFETY: This type owns its data. Its database lifetime only appears
// in Salsa identities; it contains no references into query storage.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for Effects<'_> {}

impl<'db> Effects<'db> {
    pub fn hole(hole: Hole<'db>) -> Self {
        Self {
            tags: EffectTags::NONE,
            holes: HashSet::from([hole]),
        }
    }

    pub fn join(&mut self, other: &Effects<'db>) {
        self.tags = self.tags.union(other.tags);
        self.holes.extend(other.holes.iter().cloned());
    }

    pub fn is_empty(&self) -> bool {
        self.tags.is_empty() && self.holes.is_empty()
    }

    /// [`Self::join`], reporting whether `self` grew.
    fn absorb(&mut self, other: &Effects<'db>) -> bool {
        let tags = self.tags.union(other.tags);
        let mut grew = tags != self.tags;
        self.tags = tags;
        for hole in &other.holes {
            if !self.holes.contains(hole) {
                self.holes.insert(hole.clone());
                grew = true;
            }
        }
        grew
    }

    /// The same effects with every parameter variable replaced by
    /// [`Hole::Indirect`]: for code whose arguments no call site here spells.
    #[must_use]
    pub fn without_params(mut self) -> Self {
        let before = self.holes.len();
        self.holes.retain(|hole| !matches!(hole, Hole::Param(_)));
        if self.holes.len() != before {
            self.holes.insert(Hole::Indirect);
        }
        self
    }
}

/// What one body does, and what its values hold.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BodyAnalysis<'db> {
    /// Running the body.
    pub effects: Effects<'db>,
    /// The value effect of what the body evaluates to (a function's returns).
    pub returns: Effects<'db>,
    /// For each parameter the body can store into, the value effect of what
    /// it stores there.
    pub mutates: HashMap<Name, Effects<'db>>,
    /// The value effect of each binding of the body (and of its lambdas) whose
    /// type can hold a callable.
    pub bindings: HashMap<BindingId, Effects<'db>>,
    /// The value effect of each parameter default a call can omit.
    pub defaults: HashMap<Name, Effects<'db>>,
    /// Running every piece of code in the body, lambdas included, as if each
    /// were called: what reflection over the package can reach.
    pub all_code: Effects<'db>,
    /// What each call in the body does, lambdas included: its callee's
    /// effects instantiated at that call. Interface methods a construct calls
    /// without a call expression ([`Hole::Dispatch`]) are recorded at that
    /// construct (a `for` loop at its collection). Keyed by the call expression, so a
    /// consumer can attribute each call to the code it sits in (test impact
    /// gives each `test` block, a lambda of its file's registrar, its own).
    pub call_effects: HashMap<ExprId, Effects<'db>>,
    /// The same for the calls in the function's parameter defaults, which
    /// live in their own expression arena.
    pub default_call_effects: HashMap<ExprId, Effects<'db>>,
    /// The parameters called on the body's unconditional paths, directly or
    /// through a known callee. Used by the initializer check.
    pub called_params: HashSet<Name>,
    /// The callback parameters captured in the function's returned callable,
    /// proven without the may-alias unions used for the full effect summary.
    returned_params: HashSet<Name>,
    /// Callback invocations whose receiver implementation is selected at the
    /// call site. Kept separate from unconditional callback invocations.
    virtual_callbacks: HashSet<VirtualCallback>,
    /// Callback parameters passed to reflective calls, with the argument
    /// requirements that must be checked at the caller.
    reflective_callbacks: HashSet<ReflectiveCallback>,
}

type ReflectiveArgs = BTreeMap<String, baml_type::Ty>;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum ReflectiveArguments {
    Known(ReflectiveArgs),
    Parameter(Name),
}

impl ReflectiveArguments {
    fn bind(
        &self,
        argument: impl FnOnce(&Name) -> Option<ReflectiveArgs>,
    ) -> Option<ReflectiveArgs> {
        match self {
            Self::Known(arguments) => Some(arguments.clone()),
            Self::Parameter(name) => argument(name),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ReflectiveCallback {
    callback: Name,
    arguments: ReflectiveArguments,
    /// Earlier unchecked validations of this callback in the same block.
    /// Reaching this call requires each of them to succeed.
    prior_validations: Vec<ReflectiveArguments>,
}

impl ReflectiveCallback {
    fn is_invoked(
        &self,
        argument: impl Fn(&Name) -> Option<ReflectiveArgs>,
        accepts: impl Fn(&ReflectiveArgs) -> bool,
    ) -> bool {
        self.prior_validations
            .iter()
            .chain(std::iter::once(&self.arguments))
            .all(|args| args.bind(&argument).is_some_and(|bound| accepts(&bound)))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum DispatchReceiver {
    Parameter(Name),
    Concrete(baml_type::Ty),
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct VirtualCallback {
    receiver: DispatchReceiver,
    view: baml_type::Ty,
    method: Name,
    slot: VirtualSlot,
    callback: Name,
    // An absent entry is omitted. A present None is supplied but untraced.
    argument_maps: BTreeMap<VirtualSlot, Option<ReflectiveArguments>>,
}

/// Required slots pair by position and optional slots by name, as in the
/// runtime's call-layout mapping. The receiver is outside this numbering.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum VirtualSlot {
    Required(usize),
    Optional(Name),
}

fn virtual_arguments(
    plan: &crate::infer::CallPlan,
    receiver: Receiver,
) -> impl Iterator<Item = (VirtualSlot, ExprId)> + '_ {
    plan.bindings.iter().filter_map(move |binding| {
        let ParamBinding::Provided { param_index, arg } = binding else {
            return None;
        };
        Some((VirtualSlot::from_call(plan, receiver, *param_index)?, *arg))
    })
}

impl VirtualSlot {
    fn from_call(plan: &crate::infer::CallPlan, receiver: Receiver, index: usize) -> Option<Self> {
        let layout = &plan.argument_layout.0;
        let start = usize::from(receiver == Receiver::Unbound);
        let required_before = layout.get(start..index)?;
        Some(match layout.get(index)? {
            Some(name) => Self::Optional(name.clone()),
            None => Self::Required(required_before.iter().filter(|slot| slot.is_none()).count()),
        })
    }
}

// SAFETY: as for `Effects`.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for BodyAnalysis<'_> {}

/// The tags calling `func` incurs by itself when it is a builtin; `None` for
/// a function with a body, whose effects are its body's.
pub fn builtin_effect_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func: FunctionLoc<'db>,
) -> Option<EffectTags> {
    let is_stdlib = func.file(db).source_root(db).kind(db) == baml_base::SourceRootKind::Stdlib;
    // The declared tags of an I/O builtin, plus `RustIo` - except for
    // `baml.sync._wait`, which parks on a lock another task holds: `$init`
    // runs with no other task alive, so the wait never runs there.
    let io = |declared: Option<EffectTags>| {
        // Unreachable for compiled sources (lowering requires the
        // declaration); assume the worst if it is ever missing.
        let declared = declared.unwrap_or(EffectTags::IO);
        if is_sync_wait(db, func) {
            declared
        } else {
            declared.with(EffectTag::RustIo)
        }
    };
    match baml_compiler2_hir::body::function_body(db, func).as_ref() {
        FunctionBody::Builtin(BuiltinKind::Io) => Some(io(
            baml_compiler2_hir::item_data::function_data(db, func).effects,
        )),
        FunctionBody::Builtin(BuiltinKind::Spawn) => {
            Some(EffectTags::NONE.with(EffectTag::Suspend))
        }
        FunctionBody::Builtin(BuiltinKind::Vm) if is_await_any(db, func) => {
            Some(EffectTags::NONE.with(EffectTag::Suspend))
        }
        FunctionBody::Builtin(BuiltinKind::Vm) if !is_stdlib => {
            // Non-stdlib `rust function`s execute arbitrary user Rust code, so
            // even sync / `//rust:allow_object_writes` / `//rust:allow_object_writes + //rust:async` declarations
            // conservatively report `EffectTags::IO` + `EffectTag::RustIo`
            // (blocking them from top-level `$init` initializers) unless
            // explicitly annotated pure (`//baml:effects none`) on a sync fn.
            let data = baml_compiler2_hir::item_data::function_data(db, func);
            let declared = data.effects.unwrap_or(EffectTags::IO);
            let is_async = data
                .directives
                .has(baml_compiler2_ast::RustDirective::Async);
            Some(if declared.is_empty() && !is_async {
                EffectTags::NONE
            } else {
                declared.with(EffectTag::RustIo)
            })
        }
        FunctionBody::Builtin(BuiltinKind::Vm | BuiltinKind::Intrinsic) => Some(EffectTags::NONE),
        FunctionBody::Expr(_) => {
            let data = baml_compiler2_hir::item_data::function_data(db, func);
            match data.trust_me_bro {
                Some(baml_compiler2_ast::TrustMeBroKind::Suspend) => {
                    if is_await_any(db, func) {
                        Some(EffectTags::NONE.with(EffectTag::Suspend))
                    } else {
                        Some(io(data.effects))
                    }
                }
                Some(baml_compiler2_ast::TrustMeBroKind::Sync) => {
                    Some(data.effects.unwrap_or(EffectTags::NONE))
                }
                None => None,
            }
        }
        FunctionBody::Missing => None,
    }
}

fn is_await_any<'db>(db: &'db dyn baml_compiler2_hir::Db, func: FunctionLoc<'db>) -> bool {
    is_baml_function(db, func, "future", "__await_any")
}

fn is_sync_wait<'db>(db: &'db dyn baml_compiler2_hir::Db, func: FunctionLoc<'db>) -> bool {
    is_baml_function(db, func, "sync", "_wait")
}

/// `baml.sys.collect_garbage`, which runs queued `cleanup()` finalizers:
/// arbitrary code no declaration names.
fn is_collect_garbage<'db>(db: &'db dyn baml_compiler2_hir::Db, func: FunctionLoc<'db>) -> bool {
    is_baml_function(db, func, "sys", "collect_garbage")
}

fn is_reflect_call_any(db: &dyn baml_compiler2_hir::Db, func: FunctionLoc<'_>) -> bool {
    baml_compiler2_hir::package::lang_roots(db).is(
        baml_base::LangPackage::Reflect,
        func.file(db).source_root(db),
    ) && baml_compiler2_hir::item_data::function_data(db, func)
        .name
        .as_str()
        == "call_any"
        && baml_compiler2_hir::item_data::method_owner(db, func).is_none()
}

/// Whether `func` is `baml.<namespace>.<name>`.
fn is_baml_function<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func: FunctionLoc<'db>,
    namespace: &str,
    name: &str,
) -> bool {
    let file = func.file(db);
    let pkg = baml_compiler2_hir::file_package::file_package(db, file);
    baml_compiler2_hir::package::lang_roots(db)
        .is(baml_base::LangPackage::Baml, file.source_root(db))
        && matches!(pkg.namespace_path.as_slice(), [ns] if ns.as_str() == namespace)
        && baml_compiler2_hir::item_data::function_data(db, func)
            .name
            .as_str()
            == name
}

/// What calling `function` can do, with its parameter variables left as
/// [`Hole::Param`] for each caller to instantiate.
pub fn function_effects<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> &'db Effects<'db> {
    &function_analysis(db, function).effects
}

/// The analysis of `owner`'s body.
pub fn body_analysis<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> Option<&'db BodyAnalysis<'db>> {
    match owner {
        BodyOwnerId::Function(function) => Some(function_analysis(db, function)),
        BodyOwnerId::Let(binding) => Some(let_analysis(db, binding)),
        BodyOwnerId::ParameterDefaults(_)
        | BodyOwnerId::ClassTags(_)
        | BodyOwnerId::EnumTags(_) => None,
    }
}

/// What each call in `owner`'s body does ([`BodyAnalysis::call_effects`]).
pub fn body_call_effects<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> &'db HashMap<ExprId, Effects<'db>> {
    static EMPTY: std::sync::LazyLock<HashMap<ExprId, Effects<'static>>> =
        std::sync::LazyLock::new(HashMap::new);
    match owner {
        BodyOwnerId::Function(function) => &function_analysis(db, function).call_effects,
        BodyOwnerId::ParameterDefaults(function) => {
            &function_analysis(db, function).default_call_effects
        }
        BodyOwnerId::Let(binding) => &let_analysis(db, binding).call_effects,
        BodyOwnerId::ClassTags(_) | BodyOwnerId::EnumTags(_) => &EMPTY,
    }
}

fn function_analysis_cycle_initial<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _function: FunctionLoc<'db>,
) -> Arc<BodyAnalysis<'db>> {
    // Only reached when `effect_graph` misses an edge the analysis reads,
    // which it should not: salsa's fixpoint then solves that cycle from this
    // seed. Every part only grows, over a finite set, so the iteration ends.
    Arc::default()
}

/// Serialize a function's inferred BEP-91 [`BodyAnalysis`] into the
/// deterministic wire-format [`baml_bcu::ExportedEffects`] carried in `.bmeta`.
pub(crate) fn exported_function_effects<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> baml_bcu::ExportedEffects {
    let analysis = function_analysis(db, function);
    let mut mutates: Vec<(Name, baml_bcu::ExportedEffectSet)> = analysis
        .mutates
        .iter()
        .map(|(param, eff)| (param.clone(), export_effect_set(eff)))
        .collect();
    mutates.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));

    let mut defaults: Vec<(Name, baml_bcu::ExportedEffectSet)> = analysis
        .defaults
        .iter()
        .filter(|(_, eff)| !eff.is_empty())
        .map(|(param, eff)| (param.clone(), export_effect_set(eff)))
        .collect();
    defaults.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));

    let mut called_params: Vec<Name> = analysis.called_params.iter().cloned().collect();
    called_params.sort_by(|a, b| a.as_str().cmp(b.as_str()));

    let mut returned_params: Vec<Name> = analysis.returned_params.iter().cloned().collect();
    returned_params.sort_by(|a, b| a.as_str().cmp(b.as_str()));

    baml_bcu::ExportedEffects {
        call: export_effect_set(&analysis.effects),
        returns: export_effect_set(&analysis.returns),
        mutates,
        defaults,
        called_params,
        returned_params,
    }
}

fn export_effect_set(effects: &Effects<'_>) -> baml_bcu::ExportedEffectSet {
    let mut opaque = false;
    let mut indirect = false;
    let mut params = BTreeSet::new();
    let mut dispatched_methods = BTreeSet::new();
    for hole in &effects.holes {
        match hole {
            Hole::Top => opaque = true,
            Hole::Indirect => indirect = true,
            Hole::Param(name) => {
                params.insert(name.as_str().to_owned());
            }
            Hole::Dispatch(method) | Hole::InterfaceMethod { method, .. } => {
                dispatched_methods.insert(method.as_str().to_owned());
            }
        }
    }
    baml_bcu::ExportedEffectSet {
        tags_bits: effects.tags.bits(),
        opaque,
        indirect,
        params: params.into_iter().map(Name::new).collect(),
        dispatched_methods: dispatched_methods.into_iter().map(Name::new).collect(),
    }
}

fn effects_from_exported<'db>(set: &baml_bcu::ExportedEffectSet) -> Effects<'db> {
    let mut holes = HashSet::new();
    if set.opaque {
        holes.insert(Hole::Top);
    }
    if set.indirect {
        holes.insert(Hole::Indirect);
    }
    for param in &set.params {
        holes.insert(Hole::Param(param.clone()));
    }
    for method in &set.dispatched_methods {
        holes.insert(Hole::Dispatch(method.clone()));
    }
    Effects {
        tags: EffectTags::from_bits_truncate(set.tags_bits),
        holes,
    }
}

/// The analysis of `function`'s body. An acyclic function uses its callees'
/// final analyses. A recursive function uses the result of analyzing its
/// cycle as a group.
#[salsa::tracked(returns(ref), cycle_initial = function_analysis_cycle_initial)]
pub fn function_analysis<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> Arc<BodyAnalysis<'db>> {
    node_analysis(db, root_of(db, function.file(db)), Node::Function(function))
}

fn let_analysis_cycle_initial<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _binding: LetLoc<'db>,
) -> Arc<BodyAnalysis<'db>> {
    Arc::default()
}

#[salsa::tracked(returns(ref), cycle_initial = let_analysis_cycle_initial)]
pub fn let_analysis<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: LetLoc<'db>,
) -> Arc<BodyAnalysis<'db>> {
    node_analysis(db, root_of(db, binding.file(db)), Node::Let(binding))
}

fn package_effects_cycle_initial(
    _db: &dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _root: baml_base::SourceRoot,
) -> Effects<'_> {
    Effects::default()
}

/// `E_P`: everything code of package `root` can run, lambdas and test bodies
/// included, with parameter variables read as [`Hole::Indirect`]. The value
/// of `Package.current()` in `root`: whatever reflection finds there costs at
/// most this.
#[salsa::tracked(returns(ref), cycle_initial = package_effects_cycle_initial)]
pub fn package_effects(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> Effects<'_> {
    node_analysis(db, root, Node::Package).effects.clone()
}

/// Returns `true` iff values of `ty` are deeply immutable (cannot be mutated
/// in place across concurrent test leaves sharing `VmGlobals::Shared`).
fn ty_is_deeply_immutable<N: baml_type::Head>(ty: &baml_type::Ty<N>) -> bool {
    use baml_type::Ty;
    match ty {
        Ty::Int
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Bigint
        | Ty::Enum(_)
        | Ty::EnumVariant(_, _)
        | Ty::Literal(_, _)
        | Ty::Never => true,
        Ty::Union(members) | Ty::Tuple(members) => members.iter().all(ty_is_deeply_immutable),
        _ => false,
    }
}

/// Returns `true` iff any function in source-served package `root` has a
/// `FunctionBody::Builtin` (e.g. a user `rust function` whose native code lives
/// outside `.baml` and is therefore not fingerprinted by `.baml` source/AST
/// hashes).
pub fn source_package_has_user_rust_functions(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> bool {
    for &file in root.files(db) {
        for &func in baml_compiler2_hir::item_data::file_functions(db, file) {
            if matches!(
                baml_compiler2_hir::body::function_body(db, func).as_ref(),
                baml_compiler2_hir::body::FunctionBody::Builtin(_)
            ) {
                return true;
            }
        }
    }
    false
}

/// Returns `true` iff every function and top-level `let` in source-served
/// package `root` is proven pure for closed-world test caching: no user
/// `rust function` / builtin bodies, no BEP-91 effect tags, no `Hole::Top`,
/// no `Hole::Indirect` in user functions or top-level `let` bindings
/// (including `let_analysis.returns`, so top-level aliases like
/// `let g = baml.env.get` are rejected), and no mutable shared top-level
/// globals (e.g. `let state: int[] = []`) that concurrent test leaves could
/// mutate via `VmGlobals::Shared`.
///
/// Compiler-synthesized test registry wrappers (`$init_test_*` and `$tests*`)
/// inherently carry `Hole::Indirect` from reading the global `TestRegistry`,
/// so those synthetic items are gated on `tags.is_empty()` and `!Hole::Top`
/// while every user function and top-level `let` binding is also checked for
/// `Hole::Indirect` and deep immutability.
pub fn source_package_is_pure(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> bool {
    if source_package_has_user_rust_functions(db, root) {
        return false;
    }
    let effects_strictly_pure = |eff: &Effects<'_>| {
        eff.tags.is_empty()
            && !eff
                .holes
                .iter()
                .any(|h| matches!(h, Hole::Top | Hole::Indirect))
    };
    let effects_no_tags_or_top =
        |eff: &Effects<'_>| eff.tags.is_empty() && !eff.holes.contains(&Hole::Top);

    for &file in root.files(db) {
        for &func in baml_compiler2_hir::item_data::file_functions(db, file) {
            let name = baml_compiler2_hir::item_data::function_data(db, func)
                .name
                .as_str();
            let analysis = function_analysis(db, func);
            let ok = if name.starts_with("$init_test_") {
                effects_no_tags_or_top(&analysis.all_code)
            } else {
                effects_strictly_pure(&analysis.all_code)
            };
            if !ok {
                return false;
            }
        }
        for &binding in baml_compiler2_hir::item_data::file_lets(db, file) {
            let name = baml_compiler2_hir::item_data::let_data(db, binding)
                .name
                .as_str();
            let analysis = let_analysis(db, binding);
            let ok = if name == "$tests" || name.starts_with("$tests_") {
                effects_no_tags_or_top(&analysis.all_code)
                    && effects_no_tags_or_top(&analysis.returns)
            } else {
                let is_immutable = match baml_compiler2_hir::body::let_body(db, binding).as_ref() {
                    baml_compiler2_hir::body::LetBody::Expr(expr_body) => expr_body
                        .root_expr
                        .and_then(|root_expr| {
                            crate::infer::infer_body(db, BodyOwnerId::Let(binding))
                                .type_of_expr
                                .get(&root_expr)
                        })
                        .is_some_and(ty_is_deeply_immutable),
                    baml_compiler2_hir::body::LetBody::Missing => false,
                };
                is_immutable
                    && effects_strictly_pure(&analysis.all_code)
                    && effects_strictly_pure(&analysis.returns)
            };
            if !ok {
                return false;
            }
        }
    }
    true
}

/// Returns `true` iff every exported function, method, default interface
/// method, impl method, and top-level global of interface-served package
/// `root` is proven pure (no BEP-91 effect tags, not opaque, no user
/// `rust function` / builtin whose native code lives outside `.baml`, and no
/// mutable shared top-level globals).
pub fn mounted_package_is_pure(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> bool {
    use crate::package_interface::{
        ExportedEffectSet, ExportedFunction, ExportedType, package_interface,
    };

    let iface = package_interface(db, root);
    let set_is_pure = |s: &ExportedEffectSet| s.tags_bits == 0 && !s.opaque && !s.indirect;
    let fn_is_pure = |f: &ExportedFunction| {
        f.builtin_kind.is_none()
            && set_is_pure(&f.effects.call)
            && set_is_pure(&f.effects.returns)
            && f.effects.mutates.iter().all(|(_, s)| set_is_pure(s))
            && f.effects.defaults.iter().all(|(_, s)| set_is_pure(s))
    };

    for ns in iface.functions.values() {
        if !ns.values().all(fn_is_pure) {
            return false;
        }
    }
    for ns in iface.values.values() {
        for (name, val) in ns {
            let s = name.as_str();
            if s != "$tests" && !s.starts_with("$tests_") && !ty_is_deeply_immutable(&val.ty) {
                return false;
            }
        }
    }
    for ns in iface.types.values() {
        for ty in ns.values() {
            match ty {
                ExportedType::Class { methods, .. } => {
                    if !methods.iter().all(fn_is_pure) {
                        return false;
                    }
                }
                ExportedType::Interface {
                    default_methods,
                    default_impl,
                    ..
                } => {
                    if !default_methods.iter().all(fn_is_pure)
                        || !default_impl
                            .as_ref()
                            .is_none_or(|imp| imp.methods.iter().all(fn_is_pure))
                    {
                        return false;
                    }
                }
                ExportedType::Enum { .. } | ExportedType::TypeAlias { .. } => {}
            }
        }
    }
    for imp in &iface.impls {
        if !imp.methods.iter().all(fn_is_pure) {
            return false;
        }
    }
    true
}

/// The effects of calling `func` with unknown arguments (used when `func` is
/// referenced as a first-class function value across a package boundary).
pub fn function_ref_value_effects<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func: FunctionRef<'db>,
) -> Effects<'db> {
    match func {
        DeclRef::Source(src) => function_effects(db, src).clone().without_params(),
        DeclRef::External(ext) => {
            if is_runtime_compile(db, func) {
                Effects::hole(Hole::Top)
            } else {
                effects_from_exported(&extern_function_row(db, ext).effects.call).without_params()
            }
        }
    }
}

/// Returns `true` iff source-served dependency package `root` is safe for
/// per-test caching in a downstream consumer:
/// - zero user `rust function`s,
/// - every top-level `let` binding (excluding `$tests*`) is deeply immutable
///   and strictly pure (so `$init` has no side effects and exposes no mutable
///   shared state),
/// - every `impl` block method and `interface` default method has strictly pure
///   `all_code`, `returns`, `mutates`, and `defaults` (so virtual dispatch into
///   `root` cannot reach impure code or smuggle impure callables), and
/// - no non-test function in `root` can smuggle an impure callable to a caller
///   via `returns`, `mutates`, `defaults`, or by passing an impure function to
///   a callback parameter without already incurring effect tags on the call.
///
/// Unlike [`source_package_is_pure`], unused impure free functions or tests
/// inside `root` (such as a CLI/filesystem helper not called by a downstream
/// test) do not disqualify downstream pure tests — direct calls into `root`
/// are already attributed per call site by [`body_call_effects`].
pub fn source_package_has_pure_init_and_impls(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> bool {
    if source_package_has_user_rust_functions(db, root) {
        return false;
    }
    let effects_strictly_pure = |eff: &Effects<'_>| {
        eff.tags.is_empty()
            && !eff
                .holes
                .iter()
                .any(|h| matches!(h, Hole::Top | Hole::Indirect))
    };
    let effects_no_tags_or_top =
        |eff: &Effects<'_>| eff.tags.is_empty() && !eff.holes.contains(&Hole::Top);
    let effects_has_indirect = |eff: &Effects<'_>| eff.holes.contains(&Hole::Indirect);
    let resolution_has_impure_fn = |resolution: &crate::infer::MemberResolution<'_>| -> bool {
        let callee = match resolution {
            crate::infer::MemberResolution::Free { func } => Some(*func),
            crate::infer::MemberResolution::Method { callee, .. } => match callee {
                crate::infer::MethodCallee::Inherent(func)
                | crate::infer::MethodCallee::Concrete { func, .. } => Some(*func),
                crate::infer::MethodCallee::Virtual { .. } => None,
            },
            _ => None,
        };
        callee.is_some_and(|func| {
            let eff = function_ref_value_effects(db, func);
            !eff.tags.is_empty() || eff.holes.contains(&Hole::Top)
        })
    };

    for &file in root.files(db) {
        for &binding in baml_compiler2_hir::item_data::file_lets(db, file) {
            let name = baml_compiler2_hir::item_data::let_data(db, binding)
                .name
                .as_str();
            if name == "$tests" || name.starts_with("$tests_") {
                continue;
            }
            let is_immutable = match baml_compiler2_hir::body::let_body(db, binding).as_ref() {
                baml_compiler2_hir::body::LetBody::Expr(expr_body) => expr_body
                    .root_expr
                    .and_then(|root_expr| {
                        crate::infer::infer_body(db, BodyOwnerId::Let(binding))
                            .type_of_expr
                            .get(&root_expr)
                    })
                    .is_some_and(ty_is_deeply_immutable),
                baml_compiler2_hir::body::LetBody::Missing => false,
            };
            let analysis = let_analysis(db, binding);
            if !is_immutable
                || !effects_strictly_pure(&analysis.all_code)
                || !effects_strictly_pure(&analysis.returns)
            {
                return false;
            }
        }
        for &block in baml_compiler2_hir::item_data::file_impls(db, file) {
            for &method in &baml_compiler2_hir::item_data::impl_block_data(db, block).methods {
                let analysis = function_analysis(db, method);
                if !effects_strictly_pure(&analysis.all_code)
                    || !effects_strictly_pure(&analysis.returns)
                    || !analysis.mutates.values().all(effects_strictly_pure)
                    || !analysis.defaults.values().all(effects_strictly_pure)
                {
                    return false;
                }
            }
        }
        for &iface in baml_compiler2_hir::item_data::file_interfaces(db, file) {
            for &method in &baml_compiler2_hir::item_data::interface_data(db, iface).default_methods
            {
                let analysis = function_analysis(db, method);
                if !effects_strictly_pure(&analysis.all_code)
                    || !effects_strictly_pure(&analysis.returns)
                    || !analysis.mutates.values().all(effects_strictly_pure)
                    || !analysis.defaults.values().all(effects_strictly_pure)
                {
                    return false;
                }
            }
        }
        for &func in baml_compiler2_hir::item_data::file_functions(db, file) {
            let name = baml_compiler2_hir::item_data::function_data(db, func)
                .name
                .as_str();
            if name.starts_with("$init_test_") {
                continue;
            }
            let analysis = function_analysis(db, func);
            // Any function that directly returns, stores, or defaults to an
            // impure/opaque callable can hand it to callers.
            if !effects_no_tags_or_top(&analysis.returns)
                || !analysis.mutates.values().all(effects_no_tags_or_top)
                || !analysis.defaults.values().all(effects_no_tags_or_top)
            {
                return false;
            }
            // If calling `func` incurs no direct effect tags (`analysis.effects.tags`,
            // NOT `all_code.tags` which includes uncalled lambdas) and `func` invokes a
            // callback parameter or carries `Hole::Indirect` in its call, returns,
            // mutates, or defaults (e.g. iterating a generic `P[]`), ensure it has no
            // `Hole::Top` and its body cannot reference any impure function (otherwise
            // it could hand that impure function to a callback or return it through an
            // untraced hole without tainting the caller).
            let has_untraced_channel = effects_has_indirect(&analysis.returns)
                || analysis.mutates.values().any(effects_has_indirect)
                || analysis.defaults.values().any(effects_has_indirect)
                || analysis
                    .effects
                    .holes
                    .iter()
                    .chain(&analysis.all_code.holes)
                    .any(|h| matches!(h, Hole::Param(_) | Hole::Indirect | Hole::Top));
            if analysis.effects.tags.is_empty() && has_untraced_channel {
                if analysis.effects.holes.contains(&Hole::Top)
                    || analysis.all_code.holes.contains(&Hole::Top)
                {
                    return false;
                }
                let inf = crate::infer::infer_body(db, BodyOwnerId::Function(func));
                if inf
                    .member_resolutions
                    .values()
                    .any(resolution_has_impure_fn)
                    || inf.path_resolutions.values().any(|p| {
                        p.segments
                            .iter()
                            .filter_map(|s| s.resolution.as_ref())
                            .any(resolution_has_impure_fn)
                    })
                {
                    return false;
                }
            }
        }
    }
    true
}

/// Interface-served counterpart to [`source_package_has_pure_init_and_impls`].
pub fn mounted_package_has_pure_init_and_impls(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> bool {
    use crate::package_interface::{
        ExportedEffectSet, ExportedFunction, ExportedType, package_interface,
    };

    if mounted_package_is_pure(db, root) {
        return true;
    }

    let iface = package_interface(db, root);
    let set_is_pure = |s: &ExportedEffectSet| s.tags_bits == 0 && !s.opaque && !s.indirect;
    let fn_is_pure = |f: &ExportedFunction| {
        f.builtin_kind.is_none()
            && set_is_pure(&f.effects.call)
            && set_is_pure(&f.effects.returns)
            && f.effects.mutates.iter().all(|(_, s)| set_is_pure(s))
            && f.effects.defaults.iter().all(|(_, s)| set_is_pure(s))
    };
    let fn_cannot_smuggle = |f: &ExportedFunction| {
        f.builtin_kind.is_none()
            && set_is_pure(&f.effects.returns)
            && f.effects.mutates.iter().all(|(_, s)| set_is_pure(s))
            && f.effects.defaults.iter().all(|(_, s)| set_is_pure(s))
            && !(f.effects.call.tags_bits == 0
                && (f.effects.call.opaque
                    || f.effects.call.indirect
                    || !f.effects.call.params.is_empty()))
    };

    for ns in iface.functions.values() {
        if !ns.values().all(fn_cannot_smuggle) {
            return false;
        }
    }
    for ns in iface.values.values() {
        for (name, val) in ns {
            let s = name.as_str();
            if s != "$tests" && !s.starts_with("$tests_") && !ty_is_deeply_immutable(&val.ty) {
                return false;
            }
        }
    }
    for ns in iface.types.values() {
        for ty in ns.values() {
            match ty {
                ExportedType::Class { methods, .. } => {
                    if !methods.iter().all(fn_cannot_smuggle) {
                        return false;
                    }
                }
                ExportedType::Interface {
                    default_methods,
                    default_impl,
                    ..
                } => {
                    if !default_methods.iter().all(fn_is_pure)
                        || !default_impl
                            .as_ref()
                            .is_none_or(|imp| imp.methods.iter().all(fn_is_pure))
                    {
                        return false;
                    }
                }
                ExportedType::Enum { .. } | ExportedType::TypeAlias { .. } => {}
            }
        }
    }
    for imp in &iface.impls {
        if !imp.methods.iter().all(fn_is_pure) {
            return false;
        }
    }
    true
}

fn root_of(db: &dyn baml_compiler2_hir::Db, file: baml_base::SourceFile) -> baml_base::SourceRoot {
    baml_compiler2_hir::file_package::file_package(db, file).root
}

/// `node`'s analysis: from its cycle's solution when it is in one, else
/// evaluated once against the final analyses of what it reads.
fn node_analysis<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    node: Node<'db>,
) -> Arc<BodyAnalysis<'db>> {
    match effect_graph(db, root).cycle_of.get(&node) {
        // Missing only while salsa iterates a cycle the graph did not see.
        Some(&head) => cycle_analysis(db, root, head)
            .0
            .get(&node)
            .cloned()
            .unwrap_or_default(),
        None => Arc::new(Table::new(root, Vec::new()).evaluate(db, node)),
    }
}

/// One unknown of a package's effects system.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Node<'db> {
    Function(FunctionLoc<'db>),
    Let(LetLoc<'db>),
    /// [`package_effects`], held as a body analysis's `effects`.
    Package,
}

/// What each node of a package's effects system reads, folded into its
/// cycles: the groups of nodes that must be solved together.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct EffectGraph<'db> {
    /// Every function and top-level `let` of the package, in source order,
    /// then [`Node::Package`].
    nodes: Vec<Node<'db>>,
    /// Each node in a cycle (a strongly connected component of several
    /// nodes, or of one that reads itself), to its cycle's head: the index
    /// in `nodes` of the cycle's first member.
    cycle_of: HashMap<Node<'db>, u32>,
    /// Each cycle's members in source order, by head.
    cycles: HashMap<u32, Vec<Node<'db>>>,
}

// SAFETY: as for `Effects`.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for EffectGraph<'_> {}

/// The cycles of package `root`'s effects system.
///
/// The edges come from inference's resolutions: every function a body names
/// (called, or used as a value) is one the analysis of that body may read,
/// and `Package.current()` reads [`Node::Package`], which reads every node.
/// That over-approximates what the analysis reads, so each real cycle lies
/// within one of these.
///
/// Mutually recursive functions used to be left to salsa's fixpoint. A
/// compiler written in BAML has a cycle of over a hundred functions, inside
/// which the number of salsa iterations depended on the order salsa entered
/// it, which follows hash order, and sometimes passed salsa's limit of 200.
/// [`cycle_analysis`] solves each cycle in a fixed order instead.
#[salsa::tracked(returns(ref))]
fn effect_graph<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> EffectGraph<'db> {
    let mut nodes = Vec::new();
    for &file in root.files(db) {
        let functions = baml_compiler2_hir::item_data::file_functions(db, file);
        nodes.extend(functions.iter().map(|&function| Node::Function(function)));
        let lets = baml_compiler2_hir::item_data::file_lets(db, file);
        nodes.extend(lets.iter().map(|&binding| Node::Let(binding)));
    }
    nodes.push(Node::Package);
    let index: HashMap<Node<'db>, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, &node)| (node, i))
        .collect();
    let edges: Vec<Vec<usize>> = nodes
        .iter()
        .enumerate()
        .map(|(i, &node)| {
            let mut reads = Vec::new();
            match node {
                Node::Function(function) => {
                    if builtin_effect_tags(db, function).is_none() {
                        named_nodes(db, BodyOwnerId::Function(function), &index, &mut reads);
                        named_nodes(
                            db,
                            BodyOwnerId::ParameterDefaults(function),
                            &index,
                            &mut reads,
                        );
                    }
                }
                Node::Let(binding) => {
                    named_nodes(db, BodyOwnerId::Let(binding), &index, &mut reads);
                }
                Node::Package => reads.extend((0..nodes.len()).filter(|&j| j != i)),
            }
            reads.sort_unstable();
            reads.dedup();
            reads
        })
        .collect();
    let mut graph = EffectGraph::default();
    for component in crate::globals::strongly_connected_components(&edges) {
        let head = component[0];
        if component.len() == 1 && !edges[head].contains(&head) {
            continue;
        }
        #[allow(clippy::cast_possible_truncation)]
        let key = head as u32;
        let members: Vec<Node<'db>> = component.iter().map(|&i| nodes[i]).collect();
        for &member in &members {
            graph.cycle_of.insert(member, key);
        }
        graph.cycles.insert(key, members);
    }
    graph.nodes = nodes;
    graph
}

/// The nodes of `index` that `owner`'s body names: each function of the
/// package it resolves a call or a value to, and [`Node::Package`] for
/// `Package.current()`.
fn named_nodes<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
    index: &HashMap<Node<'db>, usize>,
    out: &mut Vec<usize>,
) {
    let owner_body = baml_compiler2_hir::body::body(db, owner);
    let Some(expr_body) = owner_body.expr_body() else {
        return;
    };
    if expr_body
        .exprs
        .iter()
        .any(|(_, e)| matches!(e, Expr::SiteToken(baml_compiler2_ast::SiteToken::Package)))
        && let Some(&i) = index.get(&Node::Package)
    {
        out.push(i);
    }
    let inference = crate::infer::infer_body(db, owner);
    let paths = inference.path_resolutions.values().flat_map(|path| {
        path.segments
            .iter()
            .filter_map(|segment| segment.resolution.as_ref())
    });
    for resolution in inference.member_resolutions.values().chain(paths) {
        let (MemberResolution::Free { func }
        | MemberResolution::Method {
            callee: MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. },
            ..
        }) = resolution
        else {
            continue;
        };
        if (is_current_package(db, *func)
            || crate::inline_analysis::function_uses_package_token(db, *func))
            && let Some(&i) = index.get(&Node::Package)
        {
            out.push(i);
        }
        if let DeclRef::Source(func) = func
            && let Some(&i) = index.get(&Node::Function(*func))
        {
            out.push(i);
        }
    }
}

/// Each member's analysis of one cycle of [`effect_graph`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct CycleAnalysis<'db>(HashMap<Node<'db>, Arc<BodyAnalysis<'db>>>);

// SAFETY: as for `Effects`.
#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for CycleAnalysis<'_> {}

fn cycle_analysis_cycle_initial(
    _db: &dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _root: baml_base::SourceRoot,
    _head: u32,
) -> CycleAnalysis<'_> {
    CycleAnalysis::default()
}

/// The cycle of package `root`'s [`effect_graph`] headed by node `head`,
/// solved by iterating its members in source order, each again whenever
/// something it read has grown, from nothing up. What a member reads outside
/// the cycle is final already ([`function_analysis`]). Every part only
/// grows, over a finite set, so this ends, at the least fixpoint, in a fixed
/// number of steps.
#[salsa::tracked(returns(ref), cycle_initial = cycle_analysis_cycle_initial)]
fn cycle_analysis(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    head: u32,
) -> CycleAnalysis<'_> {
    let members = effect_graph(db, root)
        .cycles
        .get(&head)
        .cloned()
        .unwrap_or_default();
    let mut table = Table::new(root, members.clone());
    // `dependents[j]`: each member whose evaluation read member `j`.
    let mut dependents: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); members.len()];
    let mut queue: VecDeque<usize> = (0..members.len()).collect();
    let mut queued = vec![true; members.len()];
    while let Some(i) = queue.pop_front() {
        queued[i] = false;
        let value = table.evaluate(db, members[i]);
        for j in table.reads.take() {
            dependents[j].insert(i);
        }
        if *table.values[i] != value {
            table.values[i] = Arc::new(value);
            for &k in &dependents[i] {
                if !std::mem::replace(&mut queued[k], true) {
                    queue.push_back(k);
                }
            }
        }
    }
    CycleAnalysis(members.into_iter().zip(table.values).collect())
}

/// The current value of each member of a cycle while it is solved; every
/// other node is read through salsa.
struct Table<'db> {
    root: baml_base::SourceRoot,
    index: HashMap<Node<'db>, usize>,
    values: Vec<Arc<BodyAnalysis<'db>>>,
    /// The members the evaluation in progress has read.
    reads: RefCell<Vec<usize>>,
}

impl<'db> Table<'db> {
    fn new(root: baml_base::SourceRoot, members: Vec<Node<'db>>) -> Self {
        Self {
            root,
            values: vec![Arc::default(); members.len()],
            index: members
                .into_iter()
                .enumerate()
                .map(|(i, node)| (node, i))
                .collect(),
            reads: RefCell::new(Vec::new()),
        }
    }

    /// `node`'s analysis: its current value when it is a member, otherwise
    /// its final one.
    fn read(&self, db: &'db dyn baml_compiler2_hir::Db, node: Node<'db>) -> &BodyAnalysis<'db> {
        if let Some(&i) = self.index.get(&node) {
            self.reads.borrow_mut().push(i);
            return &self.values[i];
        }
        match node {
            Node::Function(function) => function_analysis(db, function),
            Node::Let(binding) => let_analysis(db, binding),
            // Read through `package`, and by no other node.
            Node::Package => unreachable!("the package node is read through `Table::package`"),
        }
    }

    fn function(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        function: FunctionLoc<'db>,
    ) -> &BodyAnalysis<'db> {
        self.read(db, Node::Function(function))
    }

    /// [`package_effects`] of `root`.
    fn package(
        &self,
        db: &'db dyn baml_compiler2_hir::Db,
        root: baml_base::SourceRoot,
    ) -> Effects<'db> {
        match self.index.get(&Node::Package) {
            Some(&i) if root == self.root => {
                self.reads.borrow_mut().push(i);
                self.values[i].effects.clone()
            }
            _ => package_effects(db, root).clone(),
        }
    }

    /// `node`'s value given the current values of the rest.
    fn evaluate(&self, db: &'db dyn baml_compiler2_hir::Db, node: Node<'db>) -> BodyAnalysis<'db> {
        match node {
            Node::Function(function) => {
                if let Some(tags) = builtin_effect_tags(db, function) {
                    return builtin_analysis(db, function, tags);
                }
                let mut analysis =
                    analyze(db, self, BodyOwnerId::Function(function), Some(function));
                // A default runs at each call that omits it; counted for every call.
                let defaults = analyze(
                    db,
                    self,
                    BodyOwnerId::ParameterDefaults(function),
                    Some(function),
                );
                analysis.effects.join(&defaults.all_code);
                analysis.all_code.join(&defaults.all_code);
                analysis.defaults = defaults.defaults;
                analysis.default_call_effects = defaults.call_effects;
                analysis
            }
            Node::Let(binding) => analyze(db, self, BodyOwnerId::Let(binding), None),
            Node::Package => {
                let mut out = Effects::default();
                for &node in &effect_graph(db, self.root).nodes {
                    if node != Node::Package {
                        out.join(&self.read(db, node).all_code);
                    }
                }
                BodyAnalysis {
                    effects: out.without_params(),
                    ..BodyAnalysis::default()
                }
            }
        }
    }
}

/// A native function: its tags, a call of each parameter that can hold a
/// callable it could invoke, a result built from its arguments, and, for a
/// method, its arguments stored into its receiver.
fn builtin_analysis<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
    tags: EffectTags,
) -> BodyAnalysis<'db> {
    let mut analysis = BodyAnalysis {
        effects: Effects {
            tags,
            holes: HashSet::new(),
        },
        ..BodyAnalysis::default()
    };
    let lang = baml_compiler2_hir::package::lang_roots(db);
    let params = &crate::lower::function_signature(db, function).params;
    let data = baml_compiler2_hir::item_data::function_data(db, function);
    // Only a native that can call back into BAML code (`//rust:allow_object_writes` + `//rust:async`)
    // runs any of it: the callables it is handed, and the interface methods it
    // declares (`//baml:dispatches`).
    let may_yield = data
        .directives
        .has(baml_compiler2_ast::RustDirective::ObjectWrites)
        && data
            .directives
            .has(baml_compiler2_ast::RustDirective::Async);
    // Only a method that accesses the heap (`//rust:allow_object_writes` or `//baml:trust_me_bro`)
    // can store into its receiver.
    let mut_self = data
        .directives
        .has(baml_compiler2_ast::RustDirective::ObjectWrites)
        || data.trust_me_bro.is_some();
    let mut stored = Effects::default();
    for (index, param) in params.iter().enumerate() {
        if may_yield && may_call(&param.ty, lang) {
            analysis
                .effects
                .holes
                .insert(Hole::Param(param.name.clone()));
            if !is_reflect_call_any(db, function) {
                analysis.called_params.insert(param.name.clone());
            }
        }
        if may_hold_callable(&param.ty) {
            analysis
                .returns
                .holes
                .insert(Hole::Param(param.name.clone()));
            if index > 0 {
                stored.holes.insert(Hole::Param(param.name.clone()));
            }
        }
    }
    if mut_self
        && let Some(receiver) = params.first()
        && receiver.name.as_str() == "self"
        && may_hold_callable(&receiver.ty)
        && !stored.is_empty()
    {
        analysis.mutates.insert(receiver.name.clone(), stored);
    }
    if (may_yield || data.trust_me_bro.is_some())
        && let Some(dispatches) = data.dispatches
    {
        for method in dispatches.iter() {
            analysis
                .effects
                .holes
                .insert(Hole::Dispatch(Name::new(method)));
        }
    }
    if is_collect_garbage(db, function) || is_root_package(db, DeclRef::Source(function)) {
        analysis.effects.holes.insert(Hole::Top);
    }
    analysis.all_code = analysis.effects.clone();
    analysis
}

/// The interface methods an operator dispatches to when an operand is not a
/// primitive (`baml.ops`): `==` through `Equals`, ordering through `Compare`,
/// arithmetic and bitwise operators through their interfaces.
fn operator_methods(op: baml_compiler2_ast::BinaryOp) -> &'static [&'static str] {
    use baml_compiler2_ast::BinaryOp as Op;
    match op {
        Op::Eq | Op::Ne => &["eq", "neq"],
        Op::Lt | Op::Le | Op::Gt | Op::Ge => &["lt", "le", "gt", "ge", "cmp"],
        Op::Add => &["add"],
        Op::Sub => &["sub"],
        Op::Mul => &["mul"],
        Op::Div => &["div"],
        Op::Mod => &["rem"],
        Op::BitAnd => &["bit_and"],
        Op::BitOr => &["bit_or"],
        Op::BitXor => &["bit_xor"],
        Op::Shl => &["shl"],
        Op::Shr => &["shr"],
        _ => &[],
    }
}

/// Whether a native function given a value of type `ty` could run code it
/// holds: a function type, `reflect.AnyFunction`, or a `reflect.Package`
/// (whose tests `Package.tests` registers), anywhere in it.
fn may_call(ty: &baml_type::Ty, lang: baml_base::LangRoots) -> bool {
    baml_type::contains_ty_where(ty, &|ty| match ty {
        baml_type::Ty::Function { .. } => true,
        baml_type::Ty::Interface(name, ..) => {
            name.is_lang_root_type(lang, baml_base::LangPackage::Reflect, "AnyFunction")
        }
        baml_type::Ty::Class(name, _) => {
            name.is_lang_root_type(lang, baml_base::LangPackage::Reflect, "Package")
        }
        _ => false,
    })
}

/// Whether a value of type `ty` can be or hold a callable at any depth: false
/// only for scalars, enums and literals, and containers of them.
pub fn may_hold_callable(ty: &baml_type::Ty) -> bool {
    use baml_type::Ty;
    match ty {
        Ty::Int
        | Ty::Bigint
        | Ty::Float
        | Ty::String
        | Ty::Bool
        | Ty::Null
        | Ty::Literal(..)
        | Ty::Enum(_)
        | Ty::EnumVariant(..)
        | Ty::Type
        | Ty::PromptAst
        | Ty::Never => false,
        Ty::List(element) => may_hold_callable(element),
        Ty::Map { value, .. } => may_hold_callable(value),
        Ty::Union(members) => members.iter().any(may_hold_callable),
        Ty::Future(value, _) => may_hold_callable(value),
        _ => true,
    }
}

/// The effects analysis of one body: a separate pass over inference's
/// results (`infer_body`), walking the body again.
// ponytail: a second walk per body. A future performance optimization is to
// fold this into inference's `throws` analysis (the effect channel in
// `infer.rs`), computing effects in the same pass, as BEP-91 describes
// ("one more component of the per-body inference result, next to `throws`").
// Inference would then also record the calls a construct implies (a `for`
// loop's `iter`/`next`, an operator's method), which `Walker::dispatch`
// re-derives here.
fn analyze<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    table: &Table<'db>,
    owner: BodyOwnerId<'db>,
    function: Option<FunctionLoc<'db>>,
) -> BodyAnalysis<'db> {
    let owner_body = baml_compiler2_hir::body::body(db, owner);
    let Some(body) = owner_body.expr_body() else {
        return BodyAnalysis::default();
    };
    let Some(owner_scope) =
        baml_compiler2_hir::body::body_scope(db, owner).map(|scope| scope.file_scope_id(db))
    else {
        return BodyAnalysis::default();
    };
    let mut walker = Walker {
        db,
        table,
        body,
        inference: crate::infer::infer_body(db, owner),
        index: baml_compiler2_hir::file_semantic_index(db, owner.file(db)),
        package: baml_compiler2_hir::file_package::file_package(db, owner.file(db)).root,
        owner_scope,
        defaults: matches!(owner, BodyOwnerId::ParameterDefaults(_)),
        function,
        scope_of: HashMap::new(),
        stmt_scope: HashMap::new(),
        class_of: HashMap::new(),
        parent: Vec::new(),
        bags: RefCell::new(Vec::new()),
        written: RefCell::new(Vec::new()),
        class_reads: RefCell::new(None),
        calls: RefCell::new(None),
        definite: Cell::new(false),
    };
    let mut analysis = BodyAnalysis::default();
    match &owner_body {
        OwnerBody::ClassTags(_) | OwnerBody::EnumTags(_) => {}
        OwnerBody::ParameterDefaults(defaults) => {
            // Each default is its own root.
            let names: Vec<Name> = function
                .map(|f| {
                    crate::lower::function_signature(db, f)
                        .params
                        .iter()
                        .map(|p| p.name.clone())
                        .collect()
                })
                .unwrap_or_default();
            let roots: Vec<(Name, ExprId)> = defaults
                .params
                .iter()
                .enumerate()
                .filter_map(|(index, default)| {
                    Some((names.get(index)?.clone(), default.as_ref()?.expr.expr()))
                })
                .collect();
            for (_, root) in &roots {
                walker.visit(*root, owner_scope);
            }
            walker.solve();
            for (name, root) in roots {
                analysis
                    .defaults
                    .insert(name, walker.value(root, owner_scope).without_params());
            }
        }
        OwnerBody::Function(_) | OwnerBody::Let(_) => {
            let Some(root) = body.root_expr else {
                return analysis;
            };
            walker.visit(root, owner_scope);
            walker.solve();
            walker.region(root, owner_scope, &mut analysis.effects);
            analysis.returns = walker.value(root, owner_scope);
            for value in walker.returns_in(owner_scope).flatten() {
                analysis.returns.join(&walker.value(value, owner_scope));
            }
            for (&binding, &class) in &walker.class_of {
                let class = walker.find(class);
                analysis
                    .bindings
                    .insert(binding, walker.bags.borrow()[class].clone());
                if binding.scope == owner_scope
                    && let BindingKind::Parameter(_) = binding.kind
                    && let Some(name) = walker.param_name(binding)
                    && let Some(stored) = walker.written.borrow()[class].as_ref()
                {
                    analysis.mutates.insert(name, stored.clone());
                }
            }
        }
    }
    // Every piece of code, as if called: calls and suspensions anywhere,
    // lambda bodies included.
    let mut dispatch: Vec<(ExprId, Effects<'db>)> = walker
        .scope_of
        .keys()
        .map(|&expr| BodyNode::Expr(expr))
        .chain(walker.stmt_scope.keys().map(|&stmt| BodyNode::Stmt(stmt)))
        .filter_map(|node| walker.dispatch(node))
        .collect();
    for (at, effects) in dispatch.drain(..) {
        analysis.all_code.join(&effects);
        analysis.call_effects.entry(at).or_default().join(&effects);
    }
    for (&expr, &scope) in &walker.scope_of {
        match &body.exprs[expr] {
            Expr::Call { .. } | Expr::OptionalCall { .. } => {
                let mut effects = Effects::default();
                walker.call(expr, scope, &mut effects);
                analysis.all_code.join(&effects);
                analysis
                    .call_effects
                    .entry(expr)
                    .or_default()
                    .join(&effects);
            }
            Expr::Await { .. } => {
                analysis.all_code.tags = analysis.all_code.tags.with(EffectTag::Suspend);
            }
            _ => {}
        }
    }
    analysis.all_code.join(&analysis.effects);
    if let Some(func) = function
        && let OwnerBody::Function(_) = &owner_body
        && let Some(root) = body.root_expr
        && crate::lower::function_signature(db, func)
            .params
            .iter()
            .any(|param| may_hold_callable(&param.ty))
    {
        walker.definite.set(true);
        walker.class_of.clear();
        walker.parent.clear();
        walker.solve();
        let mut definite = Effects::default();
        walker.region(root, owner_scope, &mut definite);
        analysis.called_params = param_holes(definite);
        (analysis.virtual_callbacks, analysis.reflective_callbacks) =
            walker.callback_summaries(root, owner_scope);

        let mut returned = param_holes(walker.value(root, owner_scope));
        for value in walker.returns_in(owner_scope) {
            returned.retain(|name| {
                value.is_some_and(|value| {
                    walker
                        .value(value, owner_scope)
                        .holes
                        .contains(&Hole::Param(name.clone()))
                })
            });
        }
        analysis.returned_params = returned;
    }
    analysis
}

fn param_holes(effects: Effects<'_>) -> HashSet<Name> {
    effects
        .holes
        .into_iter()
        .filter_map(|hole| match hole {
            Hole::Param(name) => Some(name),
            _ => None,
        })
        .collect()
}

/// Walk only the children evaluated regardless of branch or loop decisions.
/// Lambda bodies are entered separately when the lambda is actually called.
fn unconditional_nodes(body: &ExprBody, root: ExprId) -> Vec<BodyNode> {
    use baml_compiler2_ast::BinaryOp;

    let mut seen = HashSet::new();
    let mut pending = vec![BodyNode::Expr(root)];
    let mut out = Vec::new();
    let mut children = Vec::new();
    let mut early_exits = HashMap::new();
    while let Some(node) = pending.pop() {
        if !seen.insert(node) {
            continue;
        }
        out.push(node);
        children.clear();
        match node {
            BodyNode::Expr(expr) => match &body.exprs[expr] {
                Expr::If { condition, .. }
                | Expr::IfLet {
                    scrutinee: condition,
                    ..
                }
                | Expr::Match {
                    scrutinee: condition,
                    ..
                }
                | Expr::Catch {
                    base: condition, ..
                }
                | Expr::Binary {
                    op: BinaryOp::And | BinaryOp::Or | BinaryOp::NullCoalesce,
                    lhs: condition,
                    ..
                }
                | Expr::OptionalCall {
                    callee: condition, ..
                }
                | Expr::OptionalIndex {
                    base: condition, ..
                } => {
                    children.push(BodyNode::Expr(*condition));
                }
                Expr::OptionalChain { .. } => {}
                Expr::Block { stmts, tail_expr } => {
                    let mut falls_through = true;
                    for &stmt in stmts {
                        let child = BodyNode::Stmt(stmt);
                        children.push(child);
                        if may_exit_early(body, child, false, &mut early_exits) {
                            falls_through = false;
                            break;
                        }
                    }
                    if falls_through {
                        children.extend(tail_expr.map(BodyNode::Expr));
                    }
                }
                _ => body.expr_children(expr, &mut children),
            },
            BodyNode::Stmt(stmt) => match &body.stmts[stmt] {
                Stmt::While { condition, .. }
                | Stmt::WhileLet {
                    scrutinee: condition,
                    ..
                }
                | Stmt::For {
                    collection: condition,
                    ..
                }
                | Stmt::TypeBinding {
                    operand: condition, ..
                } => {
                    children.push(BodyNode::Expr(*condition));
                }
                Stmt::Let { initializer, .. } => children.extend(initializer.map(BodyNode::Expr)),
                _ => body.stmt_children(stmt, &mut children),
            },
        }
        pending.extend(children.iter().rev().copied());
    }
    out
}

/// Explicit control transfers can make the rest of a block conditional.
/// Conservatively stop at a possible exit, including one nested in a branch.
fn may_exit_early(
    body: &ExprBody,
    node: BodyNode,
    loop_local: bool,
    memo: &mut HashMap<(BodyNode, bool), bool>,
) -> bool {
    if let Some(&exit) = memo.get(&(node, loop_local)) {
        return exit;
    }
    let mut children = Vec::new();
    let direct_exit = match node {
        BodyNode::Expr(expr) => match &body.exprs[expr] {
            Expr::Return { .. } | Expr::Throw { .. } => true,
            _ => {
                body.expr_children(expr, &mut children);
                false
            }
        },
        BodyNode::Stmt(stmt) => match &body.stmts[stmt] {
            Stmt::Return(_) | Stmt::Throw { .. } => true,
            Stmt::Break | Stmt::Continue => !loop_local,
            Stmt::Defer { .. } => false,
            _ => {
                body.stmt_children(stmt, &mut children);
                false
            }
        },
    };
    let child_loop_local = loop_local
        || matches!(
            node,
            BodyNode::Stmt(stmt) if matches!(body.stmts[stmt], Stmt::While { .. } | Stmt::WhileLet { .. } | Stmt::For { .. })
        );
    let exit = direct_exit
        || children
            .into_iter()
            .any(|child| may_exit_early(body, child, child_loop_local, memo));
    memo.insert((node, loop_local), exit);
    exit
}

struct Walker<'a, 'db> {
    db: &'db dyn baml_compiler2_hir::Db,
    /// Where the analyses of the functions this body calls are read.
    table: &'a Table<'db>,
    body: &'a ExprBody,
    inference: &'a InferenceResult<'db>,
    index: &'db FileSemanticIndex<'db>,
    package: baml_base::SourceRoot,
    /// The owner's own callable scope: a parameter bound here is a
    /// [`Hole::Param`].
    owner_scope: FileScopeId,
    /// Whether the owner is a parameter-defaults arena, whose expressions are
    /// keyed under `ExprMetadataScope::ParameterDefault` at the owner scope.
    defaults: bool,
    function: Option<FunctionLoc<'db>>,
    /// The callable scope (the owner's, or a lambda's) of every expression
    /// and statement, lambda bodies included.
    scope_of: HashMap<ExprId, FileScopeId>,
    stmt_scope: HashMap<StmtId, FileScopeId>,
    /// Each binding that can hold a callable, to its alias class.
    class_of: HashMap<BindingId, usize>,
    /// Union-find over alias classes.
    parent: Vec<usize>,
    /// Each class's value effect, by root.
    bags: RefCell<Vec<Effects<'db>>>,
    /// What stores into each class change in place, by root; `None` when
    /// nothing does.
    written: RefCell<Vec<Option<Effects<'db>>>>,
    /// While `solve` evaluates a flow, the classes it reads, by root.
    class_reads: RefCell<Option<Vec<usize>>>,
    /// Each call's effects ([`Self::call`]), once `solve` has fixed every
    /// class's value: `region` and the per-call loop of `analyze` both ask.
    calls: RefCell<Option<HashMap<(ExprId, FileScopeId), Effects<'db>>>>,
    /// Computing [`BodyAnalysis::called_params`]: a callable handed to code
    /// the analysis cannot see is not counted as called, and a callee's
    /// parameters count only when they are in its `called_params`.
    definite: Cell<bool>,
}

/// Each flow into an alias class, by class.
type FlowList<'db> = Vec<(usize, FlowAt<'db>)>;

/// Something that flows into an alias class; `write` when it changes the
/// class's value in place (visible to whoever else holds it).
enum FlowAt<'db> {
    /// A value: an initializer, a scrutinee, an assigned value.
    Value {
        expr: ExprId,
        scope: FileScopeId,
        write: bool,
    },
    /// What the call's callee `func` stores into the argument for `param`.
    CallStore {
        call: ExprId,
        scope: FileScopeId,
        func: FunctionRef<'db>,
        param: Name,
    },
    /// Something the analysis cannot see: code of this program it does not
    /// trace ([`Hole::Indirect`]), or a served package's (`top`, [`Hole::Top`]).
    Untraced { write: bool, top: bool },
}

impl<'db> Walker<'_, 'db> {
    fn key(&self, scope: FileScopeId, expr: ExprId) -> ExprMetadataKey {
        let scope = if self.defaults && scope == self.owner_scope {
            ExprMetadataScope::ParameterDefault(scope)
        } else {
            ExprMetadataScope::Body(scope)
        };
        ExprMetadataKey::new(scope, expr)
    }

    fn peel(&self, expr: ExprId) -> ExprId {
        peel(self.body, expr)
    }

    fn find(&self, class: usize) -> usize {
        let mut class = class;
        while self.parent[class] != class {
            class = self.parent[class];
        }
        class
    }

    fn union(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        if a != b {
            self.parent[b] = a;
        }
    }

    /// Records the scope of every expression and statement under `root`,
    /// descending into lambda bodies with their own scope.
    fn visit(&mut self, root: ExprId, scope: FileScopeId) {
        for node in self.body.reachable_excluding_lambdas(root) {
            match node {
                BodyNode::Expr(id) => {
                    self.scope_of.insert(id, scope);
                    if let Expr::Lambda(lambda) = &self.body.exprs[id]
                        && let Some(body) = lambda.body
                        && let Some(inner) = self.index.lambda_scope(self.key(scope, id))
                    {
                        self.visit(body, inner);
                    }
                }
                BodyNode::Stmt(id) => {
                    self.stmt_scope.insert(id, scope);
                }
            }
        }
    }

    /// The bindings of the body's scopes (the owner's and everything inside
    /// it), each that can hold a callable given an alias class.
    fn collect_bindings(&mut self) -> HashMap<PatId, Vec<BindingId>> {
        let mut by_pattern: HashMap<PatId, Vec<BindingId>> = HashMap::new();
        // The owner, then its descendants: a contiguous range in pre-order.
        let owner = self.owner_scope.index() as usize;
        let descendants = self.index.scopes.get(owner).map_or(0..0, |scope| {
            scope.descendants.start.index() as usize..scope.descendants.end.index() as usize
        });
        for raw in std::iter::once(owner).chain(descendants) {
            #[allow(clippy::cast_possible_truncation)]
            let scope = FileScopeId::new(raw as u32);
            let Some(bindings) = self.index.scope_bindings.get(raw) else {
                continue;
            };
            for (i, local) in bindings.bindings.iter().enumerate() {
                let typed = self.inference.type_of_pat.get(&local.bind_pattern);
                if typed.is_some_and(|ty| !may_hold_callable(ty)) {
                    continue;
                }
                let id = BindingId::local(scope, i);
                self.new_class(id);
                by_pattern.entry(local.pattern).or_default().push(id);
            }
            for &(_, param_index) in &bindings.params {
                let id = BindingId::parameter(scope, param_index);
                if scope == self.owner_scope
                    && let Some(ty) = self.param_type(id)
                    && !may_hold_callable(&ty)
                {
                    continue;
                }
                self.new_class(id);
            }
        }
        by_pattern
    }

    fn new_class(&mut self, binding: BindingId) {
        let class = self.parent.len();
        self.parent.push(class);
        self.class_of.insert(binding, class);
    }

    fn param_name(&self, binding: BindingId) -> Option<Name> {
        let BindingKind::Parameter(index) = binding.kind else {
            return None;
        };
        self.index
            .scope_bindings
            .get(binding.scope.index() as usize)?
            .params
            .iter()
            .find(|(_, i)| *i == index)
            .map(|(name, _)| name.clone())
    }

    fn param_type(&self, binding: BindingId) -> Option<baml_type::Ty> {
        let name = self.param_name(binding)?;
        let function = self.function?;
        crate::lower::function_signature(self.db, function)
            .params
            .iter()
            .find(|param| param.name == name)
            .map(|param| param.ty.clone())
    }

    /// The local binding the single-name path `expr` reads, if any.
    fn path_binding(&self, expr: ExprId, scope: FileScopeId) -> Option<BindingId> {
        match self.index.path_resolution(self.key(scope, expr)) {
            Some(PathResolution::Local(binding)) => Some(binding),
            Some(PathResolution::Item(_)) | None => None,
        }
    }

    fn direct_binding(&self, expr: ExprId, scope: FileScopeId) -> Option<BindingId> {
        let expr = self.peel(expr);
        match &self.body.exprs[expr] {
            Expr::Path(parts) if parts.len() == 1 => self.path_binding(expr, scope),
            _ => None,
        }
    }

    /// The classes of the locals `expr` reads (outside lambda bodies): the
    /// values that can end up wherever `expr`'s value goes.
    fn mentions(&self, expr: ExprId, scope: FileScopeId) -> Vec<usize> {
        let mut out = Vec::new();
        let mut seen: HashSet<BodyNode> = HashSet::new();
        let mut stack = vec![BodyNode::Expr(expr)];
        let mut children = Vec::new();
        while let Some(node) = stack.pop() {
            if !seen.insert(node) {
                continue;
            }
            children.clear();
            match node {
                BodyNode::Expr(id) => match &self.body.exprs[id] {
                    Expr::Path(_) => {
                        if let Some(binding) = self.path_binding(id, scope)
                            && let Some(&class) = self.class_of.get(&binding)
                        {
                            out.push(class);
                        }
                    }
                    Expr::Call { callee, args, .. } | Expr::OptionalCall { callee, args } => {
                        let peeled = self.peel(*callee);
                        match self.inference.callee_resolution(peeled) {
                            Some(MemberResolution::Method {
                                receiver: Receiver::Bound,
                                ..
                            }) => {
                                if let Some(recv) = self.receiver_expr(peeled) {
                                    children.push(BodyNode::Expr(recv));
                                }
                            }
                            Some(
                                MemberResolution::Free { .. }
                                | MemberResolution::Method {
                                    receiver: Receiver::Unbound,
                                    ..
                                }
                                | MemberResolution::Variant { .. },
                            ) => {}
                            Some(
                                MemberResolution::Field { .. }
                                | MemberResolution::InterfaceVirtualField { .. },
                            ) => {
                                children.push(BodyNode::Expr(peeled));
                            }
                            None => {
                                // Skip bare single-segment local callable references (`f(x)`)
                                // so calling a callback parameter (e.g. `out.push(f(items[i]))`
                                // in pure-BAML `Array.map`) does not union the callback binding
                                // with its return-value container. Walk computed callees
                                // (`get(xs)()`) and multi-segment field chains (`box.get()`).
                                if !matches!(
                                    &self.body.exprs[peeled],
                                    Expr::Path(parts) if parts.len() == 1
                                ) {
                                    children.push(BodyNode::Expr(peeled));
                                }
                            }
                        }
                        for arg in args {
                            children.push(BodyNode::Expr(arg.expr));
                        }
                    }
                    _ => self.body.expr_children(id, &mut children),
                },
                BodyNode::Stmt(id) => self.body.stmt_children(id, &mut children),
            }
            stack.extend(children.iter().rev().copied());
        }
        out
    }

    /// The local an assignment target or a mutated value is rooted at.
    fn root_class(&self, expr: ExprId, scope: FileScopeId) -> Option<usize> {
        let mut expr = self.peel(expr);
        loop {
            match &self.body.exprs[expr] {
                Expr::MemberAccess { base, .. }
                | Expr::OptionalMemberAccess { base, .. }
                | Expr::Index { base, .. }
                | Expr::OptionalIndex { base, .. }
                | Expr::Upcast { base, .. } => expr = self.peel(*base),
                Expr::OptionalChain { expr: inner } => expr = self.peel(*inner),
                Expr::Path(_) => {
                    let binding = self.path_binding(expr, scope)?;
                    return self.class_of.get(&binding).copied();
                }
                _ => return None,
            }
        }
    }

    /// Builds the alias classes and solves every class's value effect.
    fn solve(&mut self) {
        let by_pattern = self.collect_bindings();
        let mut flows: FlowList<'db> = Vec::new();
        let mut unions: Vec<(usize, usize)> = Vec::new();
        let mut reassigned = HashSet::new();
        let bind = |flows: &mut FlowList<'db>,
                    unions: &mut Vec<(usize, usize)>,
                    this: &Self,
                    pattern: PatId,
                    flow: FlowAt<'db>| {
            let Some(bindings) = by_pattern.get(&pattern) else {
                return;
            };
            let mentions = match &flow {
                FlowAt::Value { expr, scope, .. } if !this.definite.get() => {
                    this.mentions(*expr, *scope)
                }
                _ => Vec::new(),
            };
            for binding in bindings {
                let class = this.class_of[binding];
                for &other in &mentions {
                    unions.push((class, other));
                }
                flows.push((class, clone_flow(&flow)));
            }
        };
        let stmts: Vec<(StmtId, FileScopeId)> =
            self.stmt_scope.iter().map(|(s, sc)| (*s, *sc)).collect();
        for (stmt, scope) in stmts {
            match &self.body.stmts[stmt] {
                Stmt::Let {
                    pattern,
                    initializer: Some(init),
                    ..
                } => bind(
                    &mut flows,
                    &mut unions,
                    self,
                    *pattern,
                    FlowAt::Value {
                        expr: *init,
                        scope,
                        write: false,
                    },
                ),
                Stmt::For {
                    binding,
                    collection,
                    ..
                } => bind(
                    &mut flows,
                    &mut unions,
                    self,
                    *binding,
                    FlowAt::Value {
                        expr: *collection,
                        scope,
                        write: false,
                    },
                ),
                Stmt::WhileLet {
                    pattern, scrutinee, ..
                } => bind(
                    &mut flows,
                    &mut unions,
                    self,
                    *pattern,
                    FlowAt::Value {
                        expr: *scrutinee,
                        scope,
                        write: false,
                    },
                ),
                Stmt::Assign { target, value } => {
                    let target = self.peel(*target);
                    let rebinding = matches!(&self.body.exprs[target], Expr::Path(segments) if segments.len() == 1);
                    if let Some(class) = self.root_class(target, scope) {
                        if self.definite.get() {
                            reassigned.insert(class);
                            continue;
                        }
                        for other in self.mentions(*value, scope) {
                            unions.push((class, other));
                        }
                        flows.push((
                            class,
                            FlowAt::Value {
                                expr: *value,
                                scope,
                                write: !rebinding,
                            },
                        ));
                    }
                }
                _ => {}
            }
        }
        let exprs: Vec<(ExprId, FileScopeId)> =
            self.scope_of.iter().map(|(e, sc)| (*e, *sc)).collect();
        for (expr, scope) in exprs {
            match &self.body.exprs[expr] {
                Expr::IfLet {
                    pattern, scrutinee, ..
                }
                | Expr::Is { scrutinee, pattern } => {
                    bind(
                        &mut flows,
                        &mut unions,
                        self,
                        *pattern,
                        FlowAt::Value {
                            expr: *scrutinee,
                            scope,
                            write: false,
                        },
                    );
                }
                Expr::Match {
                    scrutinee, arms, ..
                } => {
                    for arm in arms {
                        let pattern = self.body.match_arms[*arm].pattern;
                        bind(
                            &mut flows,
                            &mut unions,
                            self,
                            pattern,
                            FlowAt::Value {
                                expr: *scrutinee,
                                scope,
                                write: false,
                            },
                        );
                    }
                }
                // A thrown value can be anything.
                Expr::Catch { clause, .. } => {
                    let mut patterns = vec![clause.binding];
                    patterns.extend(clause.stack_trace_binding);
                    patterns.extend(
                        clause
                            .arms
                            .iter()
                            .map(|arm| self.body.catch_arms[*arm].pattern),
                    );
                    for pattern in patterns {
                        bind(
                            &mut flows,
                            &mut unions,
                            self,
                            pattern,
                            FlowAt::Untraced {
                                write: false,
                                top: false,
                            },
                        );
                    }
                }
                Expr::Call { callee, args, .. } | Expr::OptionalCall { callee, args, .. } => {
                    self.call_flows(
                        expr,
                        self.peel(*callee),
                        args,
                        scope,
                        &mut flows,
                        &mut unions,
                    );
                }
                _ => {}
            }
        }
        for (a, b) in unions {
            self.union(a, b);
        }
        let classes = self.parent.len();
        *self.bags.borrow_mut() = vec![Effects::default(); classes];
        *self.written.borrow_mut() = vec![None; classes];
        // The owner's parameters hold whatever their callers pass.
        for (&binding, &class) in &self.class_of {
            if reassigned.contains(&class) {
                continue;
            }
            if binding.scope == self.owner_scope
                && let Some(name) = self.param_name(binding)
            {
                let class = self.find(class);
                self.bags.borrow_mut()[class]
                    .holes
                    .insert(Hole::Param(name));
            } else if let BindingKind::Parameter(_) = binding.kind {
                // A lambda's parameter: whatever its callers pass, untraced.
                let class = self.find(class);
                self.bags.borrow_mut()[class].holes.insert(Hole::Indirect);
            }
        }
        if self.definite.get() {
            flows.retain(|(class, flow)| {
                !reassigned.contains(class) && matches!(flow, FlowAt::Value { write: false, .. })
            });
            self.calls.borrow_mut().take();
        }
        // Each flow again whenever a class it read has grown, from every flow
        // once, in order. Every part only grows, so this ends at the same
        // least fixpoint as re-running every flow until none changes.
        let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); classes];
        let mut queue: VecDeque<usize> = (0..flows.len()).collect();
        let mut queued = vec![true; flows.len()];
        while let Some(index) = queue.pop_front() {
            queued[index] = false;
            let (class, flow) = &flows[index];
            let class = self.find(*class);
            *self.class_reads.borrow_mut() = Some(Vec::new());
            let (value, write) = match flow {
                FlowAt::Value { expr, scope, write } => (self.value(*expr, *scope), *write),
                FlowAt::CallStore {
                    call,
                    scope,
                    func,
                    param,
                } => {
                    let stored = match func {
                        DeclRef::Source(func) => self
                            .table
                            .function(self.db, *func)
                            .mutates
                            .get(param)
                            .cloned()
                            .unwrap_or_default(),
                        DeclRef::External(ext) => extern_function_row(self.db, *ext)
                            .effects
                            .mutates
                            .iter()
                            .find(|(name, _)| name == param)
                            .map(|(_, set)| effects_from_exported(set))
                            .unwrap_or_default(),
                    };
                    (self.instantiate_at(&stored, *call, *func, *scope), true)
                }
                FlowAt::Untraced { write, top } => {
                    let hole = if *top { Hole::Top } else { Hole::Indirect };
                    (Effects::hole(hole), *write)
                }
            };
            for read in self.class_reads.borrow_mut().take().unwrap_or_default() {
                if !dependents[read].contains(&index) {
                    dependents[read].push(index);
                }
            }
            // What `written` holds is output only: no flow reads it.
            if write {
                self.written.borrow_mut()[class]
                    .get_or_insert_with(Effects::default)
                    .absorb(&value);
            }
            if self.bags.borrow_mut()[class].absorb(&value) {
                for &dependent in &dependents[class] {
                    if !std::mem::replace(&mut queued[dependent], true) {
                        queue.push_back(dependent);
                    }
                }
            }
        }
        // Every class's value is final: calls can be memoized.
        *self.calls.borrow_mut() = Some(HashMap::new());
    }

    /// The stores a call makes into the values it is handed.
    fn call_flows(
        &self,
        call: ExprId,
        callee: ExprId,
        args: &[CallArg],
        scope: FileScopeId,
        flows: &mut FlowList<'db>,
        unions: &mut Vec<(usize, usize)>,
    ) {
        // A lambda called in place: its parameters hold the arguments, so a
        // call of one inside reaches what the caller passed (and, in the
        // definite pass, the caller's own parameters).
        if matches!(self.body.exprs[callee], Expr::Lambda(_))
            && let Some(inner) = self.index.lambda_scope(self.key(scope, callee))
        {
            for (&binding, &class) in &self.class_of {
                if binding.scope == inner
                    && let BindingKind::Parameter(index) = binding.kind
                    && let Some(arg) = match self.inference.call_plans.get(&call) {
                        Some(plan) => provided_argument(plan, index),
                        None => args.get(index).map(|arg| arg.expr),
                    }
                {
                    flows.push((
                        class,
                        FlowAt::Value {
                            expr: arg,
                            scope,
                            write: false,
                        },
                    ));
                }
            }
        }
        if self.definite.get() {
            return;
        }
        let resolution = self.inference.callee_resolution(callee);
        let mut handed: Vec<ExprId> = args.iter().map(|arg| arg.expr).collect();
        // A method is handed its receiver; a function value read from a field
        // is not handed the object it was read from.
        if matches!(resolution, Some(MemberResolution::Method { .. })) {
            handed.extend(self.receiver_expr(callee));
        }
        let untraced = |flows: &mut FlowList<'db>, top: bool| {
            for &expr in &handed {
                if let Some(class) = self.root_class(expr, scope) {
                    flows.push((class, FlowAt::Untraced { write: true, top }));
                }
            }
        };
        match resolution {
            Some(
                MemberResolution::Free { func }
                | MemberResolution::Method {
                    callee: MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. },
                    ..
                },
            ) => {
                let receiver_kind = self.receiver_kind(callee);
                if is_string_from(self.db, *func)
                    && let [arg] = args
                    && self
                        .inference
                        .type_of_expr
                        .get(&arg.expr)
                        .is_some_and(is_primitive_to_string_type)
                {
                    return;
                }
                let mutated: Vec<Name> = match func {
                    DeclRef::Source(func) => self
                        .table
                        .function(self.db, *func)
                        .mutates
                        .keys()
                        .cloned()
                        .collect(),
                    DeclRef::External(ext) => extern_function_row(self.db, *ext)
                        .effects
                        .mutates
                        .iter()
                        .map(|(name, _)| name.clone())
                        .collect(),
                };
                for param in mutated {
                    let Some(arg) = self.argument_for(call, *func, receiver_kind, callee, &param)
                    else {
                        continue;
                    };
                    let Some(class) = self.root_class(arg, scope) else {
                        continue;
                    };
                    // What it stores can alias anything else it was handed.
                    for &other in &handed {
                        for mention in self.mentions(other, scope) {
                            unions.push((class, mention));
                        }
                    }
                    flows.push((
                        class,
                        FlowAt::CallStore {
                            call,
                            scope,
                            func: *func,
                            param,
                        },
                    ));
                }
            }
            Some(MemberResolution::Variant { .. }) => {}
            // Code this analysis does not see may store anything into what it
            // is handed.
            _ => untraced(flows, false),
        }
    }

    fn receiver_expr(&self, callee: ExprId) -> Option<ExprId> {
        bound_receiver(self.body, callee)
    }

    fn receiver_kind(&self, callee: ExprId) -> Receiver {
        match self.inference.callee_resolution(callee) {
            Some(MemberResolution::Method { receiver, .. }) => *receiver,
            _ => Receiver::Unbound,
        }
    }

    fn dispatch_receivers(
        &self,
        expr: ExprId,
        scope: FileScopeId,
        path_receiver: bool,
    ) -> Vec<DispatchReceiver> {
        if let Some(ty) = concrete_receiver_type(self.body, self.inference, expr, path_receiver) {
            return vec![DispatchReceiver::Concrete(ty.clone())];
        }
        let value = if path_receiver {
            match &self.body.exprs[expr] {
                Expr::Path(parts) if parts.len() == 2 => self.path_root_value(expr, scope),
                _ => return Vec::new(),
            }
        } else {
            self.value(expr, scope)
        };
        param_holes(value)
            .into_iter()
            .map(DispatchReceiver::Parameter)
            .collect()
    }

    fn callback_summaries(
        &self,
        root: ExprId,
        scope: FileScopeId,
    ) -> (HashSet<VirtualCallback>, HashSet<ReflectiveCallback>) {
        let mut out = HashSet::new();
        let mut reflective = HashSet::new();
        let nodes = unconditional_nodes(self.body, root);
        let prior_calls = self.prior_reflective_calls(&nodes);
        for node in nodes {
            let BodyNode::Expr(call) = node else { continue };
            let Expr::Call { callee, .. } = &self.body.exprs[call] else {
                continue;
            };
            let callee = self.peel(*callee);
            if let Expr::Lambda(lambda) = &self.body.exprs[callee]
                && let Some(body) = lambda.body
                && let Some(inner) = self.index.lambda_scope(self.key(scope, callee))
            {
                let (virtual_calls, reflective_calls) = self.callback_summaries(body, inner);
                out.extend(virtual_calls);
                reflective.extend(reflective_calls);
            }
            let Some(resolution) = self.inference.callee_resolution(callee) else {
                continue;
            };
            if let MemberResolution::Method {
                callee: MethodCallee::Virtual { view, method, .. },
                receiver,
                ..
            } = resolution
            {
                let Some(plan) = self.inference.call_plans.get(&call) else {
                    continue;
                };
                let Some(recv) = (match receiver {
                    Receiver::Bound => self.receiver_expr(callee),
                    Receiver::Unbound => provided_argument(plan, 0),
                }) else {
                    continue;
                };
                let receivers = self.dispatch_receivers(recv, scope, recv == callee);
                let argument_maps: BTreeMap<_, _> = virtual_arguments(plan, *receiver)
                    .map(|(slot, arg)| (slot, self.reflective_arguments(arg, scope)))
                    .collect();
                for (slot, arg) in virtual_arguments(plan, *receiver) {
                    for callback in param_holes(self.value(arg, scope)) {
                        out.extend(receivers.iter().cloned().map(|receiver| VirtualCallback {
                            receiver,
                            view: view.clone(),
                            method: method.clone(),
                            slot: slot.clone(),
                            callback: callback.clone(),
                            argument_maps: argument_maps.clone(),
                        }));
                    }
                }
            } else if let Some(func) = crate::init_io::resolved_function(resolution) {
                if is_reflect_call_any(self.db, func) {
                    let Some(plan) = self.inference.call_plans.get(&call) else {
                        continue;
                    };
                    let Some(callback) = provided_argument(plan, 0) else {
                        continue;
                    };
                    let Some(arguments) = provided_argument(plan, 1)
                        .and_then(|args| self.reflective_arguments(args, scope))
                    else {
                        continue;
                    };
                    let prior_validations = prior_calls
                        .get(&call)
                        .into_iter()
                        .flatten()
                        .map(|&(arguments, scope)| self.reflective_arguments(arguments, scope))
                        .collect::<Option<Vec<_>>>();
                    let Some(prior_validations) = prior_validations else {
                        continue;
                    };
                    for callback in param_holes(self.value(callback, scope)) {
                        reflective.insert(ReflectiveCallback {
                            callback,
                            arguments: arguments.clone(),
                            prior_validations: prior_validations.clone(),
                        });
                    }
                    continue;
                }
                let receiver = self.receiver_kind(callee);
                let forwarded_analysis = self.table.function(self.db, func);
                let forwarded_arguments = |arguments: &ReflectiveArguments| match arguments {
                    ReflectiveArguments::Known(_) => Some(arguments.clone()),
                    ReflectiveArguments::Parameter(name) => {
                        match self.argument_for(call, DeclRef::Source(func), receiver, callee, name)
                        {
                            Some(expr) => self.reflective_arguments(expr, scope),
                            None => literal_default_map(self.db, func, name)
                                .map(ReflectiveArguments::Known),
                        }
                    }
                };
                for forwarded in &forwarded_analysis.reflective_callbacks {
                    let Some(arg) = self.argument_for(
                        call,
                        DeclRef::Source(func),
                        receiver,
                        callee,
                        &forwarded.callback,
                    ) else {
                        continue;
                    };
                    if let Some(arguments) = forwarded_arguments(&forwarded.arguments) {
                        let Some(prior_validations) = forwarded
                            .prior_validations
                            .iter()
                            .map(forwarded_arguments)
                            .collect::<Option<Vec<_>>>()
                        else {
                            continue;
                        };
                        reflective.extend(param_holes(self.value(arg, scope)).into_iter().map(
                            |callback| ReflectiveCallback {
                                callback,
                                arguments: arguments.clone(),
                                prior_validations: prior_validations.clone(),
                            },
                        ));
                    }
                }
                for forwarded in &forwarded_analysis.virtual_callbacks {
                    let Some(arg) = self.argument_for(
                        call,
                        DeclRef::Source(func),
                        receiver,
                        callee,
                        &forwarded.callback,
                    ) else {
                        continue;
                    };
                    let receivers = match &forwarded.receiver {
                        DispatchReceiver::Parameter(name) => {
                            let Some(recv) = self.argument_for(
                                call,
                                DeclRef::Source(func),
                                receiver,
                                callee,
                                name,
                            ) else {
                                continue;
                            };
                            self.dispatch_receivers(recv, scope, recv == callee)
                        }
                        DispatchReceiver::Concrete(_) => vec![forwarded.receiver.clone()],
                    };
                    let argument_maps: BTreeMap<_, _> = forwarded
                        .argument_maps
                        .iter()
                        .map(|(slot, arguments)| {
                            (
                                slot.clone(),
                                arguments.as_ref().and_then(forwarded_arguments),
                            )
                        })
                        .collect();
                    for callback in param_holes(self.value(arg, scope)) {
                        out.extend(receivers.iter().cloned().map(|receiver| VirtualCallback {
                            receiver,
                            callback: callback.clone(),
                            argument_maps: argument_maps.clone(),
                            ..forwarded.clone()
                        }));
                    }
                }
            }
        }
        (out, reflective)
    }

    fn prior_reflective_calls(
        &self,
        nodes: &[BodyNode],
    ) -> HashMap<ExprId, Vec<(ExprId, FileScopeId)>> {
        let reassigned: HashSet<_> = self
            .stmt_scope
            .iter()
            .filter_map(|(&stmt, &scope)| match self.body.stmts[stmt] {
                Stmt::Assign { target, .. } | Stmt::AssignOp { target, .. } => {
                    self.direct_binding(target, scope)
                }
                _ => None,
            })
            .collect();
        let mut out = HashMap::new();
        for &node in nodes {
            let BodyNode::Expr(block) = node else {
                continue;
            };
            let Expr::Block { stmts, tail_expr } = &self.body.exprs[block] else {
                continue;
            };
            let statements = stmts
                .iter()
                .filter_map(|&stmt| match self.body.stmts[stmt] {
                    Stmt::Expr(expr)
                    | Stmt::Let {
                        initializer: Some(expr),
                        ..
                    } => Some(expr),
                    _ => None,
                });
            let mut preceding: HashMap<_, Vec<_>> = HashMap::new();
            for expr in statements.chain(*tail_expr) {
                // A call caught in its own expression does not guard later
                // statements. Only consider calls that can exit this block.
                let Expr::Call { callee, .. } = self.body.exprs[expr] else {
                    continue;
                };
                let Some(func) = self
                    .inference
                    .callee_resolution(callee)
                    .and_then(crate::init_io::resolved_function)
                else {
                    continue;
                };
                if !is_reflect_call_any(self.db, func) {
                    continue;
                }
                let Some(plan) = self.inference.call_plans.get(&expr) else {
                    continue;
                };
                let (Some(callback), Some(arguments), Some(&scope)) = (
                    provided_argument(plan, 0),
                    provided_argument(plan, 1),
                    self.scope_of.get(&expr),
                ) else {
                    continue;
                };
                if let Some(binding) = self.callback_identity(callback, scope, &reassigned) {
                    let prior = preceding.entry(binding).or_default();
                    if !prior.is_empty() {
                        out.insert(expr, prior.clone());
                    }
                    prior.push((arguments, scope));
                }
            }
        }
        out
    }

    /// An immutable let alias keeps the callable's identity. A wrapper can
    /// invoke that callable while accepting a different argument map itself.
    fn callback_identity(
        &self,
        expr: ExprId,
        scope: FileScopeId,
        reassigned: &HashSet<BindingId>,
    ) -> Option<BindingId> {
        let mut binding = self.direct_binding(expr, scope)?;
        if reassigned.contains(&binding) {
            return None;
        }
        while let Some((source, scope)) = self.local_initializer(binding)
            && let Some(source) = self.direct_binding(source, scope)
            && !reassigned.contains(&source)
        {
            binding = source;
        }
        Some(binding)
    }

    fn local_initializer(&self, binding: BindingId) -> Option<(ExprId, FileScopeId)> {
        let local = self.index.local_binding(binding)?;
        let DefinitionSite::Statement(stmt) = local.site else {
            return None;
        };
        let scope = *self.stmt_scope.get(&stmt)?;
        match self.body.stmts[stmt] {
            Stmt::Let {
                pattern,
                initializer: Some(source),
                ..
            } if matches!(self.body.patterns[pattern], Pattern::Bind { .. }) => {
                Some((source, scope))
            }
            _ => None,
        }
    }

    fn reflective_arguments(
        &self,
        expr: ExprId,
        scope: FileScopeId,
    ) -> Option<ReflectiveArguments> {
        let expr = self.peel(expr);
        if let Some(args) = literal_reflective_arguments(self.body, self.inference, expr) {
            return Some(ReflectiveArguments::Known(args));
        }
        let binding = self.direct_binding(expr, scope)?;
        // Other uses can mutate or expose the map. Reusing it as the argument
        // map to call_any is safe because reflection only reads its entries.
        if self.scope_of.iter().any(|(&other, &scope)| {
            other != expr
                && self.path_binding(other, scope) == Some(binding)
                && !self.is_reflective_map_argument(other)
        }) {
            return None;
        }
        if binding.scope == self.owner_scope
            && let Some(name) = self.param_name(binding)
        {
            return Some(ReflectiveArguments::Parameter(name));
        }
        let (initializer, scope) = self.local_initializer(binding)?;
        self.reflective_arguments(initializer, scope)
    }

    fn is_reflective_map_argument(&self, expr: ExprId) -> bool {
        self.inference.call_plans.iter().any(|(&call, plan)| {
            if provided_argument(plan, 1).is_none_or(|arg| self.peel(arg) != expr) {
                return false;
            }
            let (Expr::Call { callee, .. } | Expr::OptionalCall { callee, .. }) =
                self.body.exprs[call]
            else {
                return false;
            };
            self.inference
                .callee_resolution(self.peel(callee))
                .and_then(crate::init_io::resolved_function)
                .is_some_and(|func| is_reflect_call_any(self.db, func))
        })
    }

    /// The expression a call passes for the callee's parameter `name`: its
    /// argument, or the receiver for a bound `self`.
    fn argument_for(
        &self,
        call: ExprId,
        func: FunctionRef<'db>,
        receiver: Receiver,
        callee: ExprId,
        name: &Name,
    ) -> Option<ExprId> {
        let offset = usize::from(
            receiver == Receiver::Bound && crate::callable::callable_takes_self(self.db, func),
        );
        let param_matches = |idx: usize| -> bool {
            match func {
                DeclRef::Source(src) => crate::lower::function_signature(self.db, src)
                    .params
                    .get(idx)
                    .is_some_and(|p| &p.name == name),
                DeclRef::External(ext) => extern_function_row(self.db, ext)
                    .params
                    .get(idx)
                    .and_then(|p| p.name.as_ref())
                    .is_some_and(|p| p == name),
            }
        };
        if offset == 1 && param_matches(0) {
            return self.receiver_expr(callee);
        }
        let plan = self.inference.call_plans.get(&call)?;
        plan.bindings.iter().find_map(|binding| match binding {
            ParamBinding::Provided { param_index, arg } if param_matches(param_index + offset) => {
                Some(*arg)
            }
            _ => None,
        })
    }

    /// `effects` at the call `call` of `func`: each parameter variable
    /// replaced by the value effect of what the call passes for it.
    fn instantiate_at(
        &self,
        effects: &Effects<'db>,
        call: ExprId,
        func: FunctionRef<'db>,
        scope: FileScopeId,
    ) -> Effects<'db> {
        let (callee, args) = match &self.body.exprs[call] {
            Expr::Call { callee, args, .. } | Expr::OptionalCall { callee, args, .. } => {
                (self.peel(*callee), args.as_slice())
            }
            _ => return effects.clone().without_params(),
        };
        let receiver = self.receiver_kind(callee);
        let mut out = Effects {
            tags: effects.tags,
            holes: HashSet::new(),
        };
        let plan = self.inference.call_plans.get(&call);
        for hole in &effects.holes {
            let Hole::Param(name) = hole else {
                out.holes.insert(hole.clone());
                continue;
            };
            if let Some(arg) = self.argument_for(call, func, receiver, callee, name) {
                let value = if self.receiver_expr(callee) == Some(arg) && arg == callee {
                    self.path_root_value(arg, scope)
                } else {
                    self.value(arg, scope)
                };
                out.join(&value);
            } else if plan.is_none() {
                // An ill-formed call: any argument could be it.
                for arg in args {
                    out.join(&self.value(arg.expr, scope));
                }
            } else {
                match func {
                    DeclRef::Source(src) => {
                        if let Some(default) = self.table.function(self.db, src).defaults.get(name)
                        {
                            out.join(default);
                        }
                    }
                    DeclRef::External(ext) => {
                        if let Some((_, set)) = extern_function_row(self.db, ext)
                            .effects
                            .defaults
                            .iter()
                            .find(|(param, _)| param == name)
                        {
                            out.join(&effects_from_exported(set));
                        }
                    }
                }
            }
            // Otherwise an optional parameter left out: `null`.
        }
        out
    }

    /// The effects of running the code under `root`, evaluated in the
    /// callable scope `scope` (the owner's, or a lambda's).
    fn region(&self, root: ExprId, scope: FileScopeId, out: &mut Effects<'db>) {
        let nodes = if self.definite.get() {
            unconditional_nodes(self.body, root)
        } else {
            self.body.reachable_excluding_lambdas(root)
        };
        for node in nodes {
            if let Some((_, dispatch)) = self.dispatch(node) {
                out.join(&dispatch);
            }
            let BodyNode::Expr(id) = node else { continue };
            match &self.body.exprs[id] {
                // A spawn starts running at the spawn: its body's effects, and
                // the suspension of launching it.
                Expr::Lambda(lambda) if lambda.kind == baml_compiler2_ast::LambdaKind::Spawn => {
                    out.tags = out.tags.with(EffectTag::Suspend);
                    self.lambda(id, scope, out);
                }
                Expr::Await { .. } => out.tags = out.tags.with(EffectTag::Suspend),
                Expr::Call { .. } => self.call(id, scope, out),
                Expr::OptionalCall { .. } if !self.definite.get() => self.call(id, scope, out),
                _ => {}
            }
        }
    }

    /// The interface methods `node` calls without a call expression, keyed by
    /// the expression it is attributed to (a `for` loop's collection): `None`
    /// when it calls none.
    fn dispatch(&self, node: BodyNode) -> Option<(ExprId, Effects<'db>)> {
        let non_primitive = |expr: &ExprId| {
            self.inference
                .type_of_expr
                .get(expr)
                .is_none_or(may_hold_callable)
        };
        let (at, methods): (ExprId, &[&str]) = match node {
            BodyNode::Stmt(stmt) => match &self.body.stmts[stmt] {
                // A list or a map iterates through the standard library's own
                // `Iterable`, which touches nothing.
                Stmt::For { collection, .. }
                    if !matches!(
                        self.inference.type_of_expr.get(collection),
                        Some(baml_type::Ty::List(_) | baml_type::Ty::Map { .. })
                    ) =>
                {
                    (*collection, &["iter", "next"])
                }
                _ => return None,
            },
            BodyNode::Expr(id) => match &self.body.exprs[id] {
                Expr::Binary { op, lhs, rhs } if non_primitive(lhs) || non_primitive(rhs) => {
                    (id, operator_methods(*op))
                }
                Expr::Unary {
                    op: baml_compiler2_ast::UnaryOp::Neg,
                    expr,
                } if non_primitive(expr) => (id, &["neg"]),
                // A list is indexed natively; a map hashes and compares its
                // key, which for a non-primitive key dispatches.
                Expr::Index { base, .. } | Expr::OptionalIndex { base, .. }
                    if self.has_non_primitive_key(*base) =>
                {
                    (id, &["hash", "eq"])
                }
                Expr::Map { .. } if self.has_non_primitive_key(id) => (id, &["hash", "eq"]),
                _ => return None,
            },
        };
        if methods.is_empty() {
            return None;
        }
        let mut effects = Effects::default();
        for method in methods {
            effects.holes.insert(Hole::Dispatch(Name::new(*method)));
        }
        Some((at, effects))
    }

    /// Whether `expr` is a map whose keys can be non-primitive values, which
    /// hashing and comparing dispatch on.
    fn has_non_primitive_key(&self, expr: ExprId) -> bool {
        matches!(
            self.inference.type_of_expr.get(&expr),
            Some(baml_type::Ty::Map { key, .. }) if may_hold_callable(key)
        )
    }

    /// The effects of running the body of the lambda expression `lambda`,
    /// written in `scope`.
    fn lambda(&self, lambda: ExprId, scope: FileScopeId, out: &mut Effects<'db>) {
        let Expr::Lambda(def) = &self.body.exprs[lambda] else {
            return;
        };
        let Some(body) = def.body else { return };
        match self.index.lambda_scope(self.key(scope, lambda)) {
            Some(inner) => self.region(body, inner, out),
            // No scope to resolve its paths in: every call is untraced.
            None => {
                out.holes.insert(Hole::Indirect);
            }
        }
    }

    fn call(&self, call: ExprId, scope: FileScopeId, out: &mut Effects<'db>) {
        // The cache holds the full effects; the definite pass computes its own.
        if self.definite.get() || self.calls.borrow().is_none() {
            self.call_uncached(call, scope, out);
            return;
        }
        if let Some(effects) = self
            .calls
            .borrow()
            .as_ref()
            .and_then(|calls| calls.get(&(call, scope)))
        {
            out.join(effects);
            return;
        }
        let mut effects = Effects::default();
        self.call_uncached(call, scope, &mut effects);
        out.join(&effects);
        if let Some(calls) = self.calls.borrow_mut().as_mut() {
            calls.insert((call, scope), effects);
        }
    }

    fn call_uncached(&self, call: ExprId, scope: FileScopeId, out: &mut Effects<'db>) {
        let (Expr::Call { callee, args, .. } | Expr::OptionalCall { callee, args, .. }) =
            &self.body.exprs[call]
        else {
            return;
        };
        let callee = self.peel(*callee);
        // Called in place: the lambda's body runs now.
        if matches!(self.body.exprs[callee], Expr::Lambda(_)) {
            self.lambda(callee, scope, out);
            return;
        }
        match self.inference.callee_resolution(callee) {
            Some(
                MemberResolution::Free { func }
                | MemberResolution::Method {
                    callee: MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. },
                    ..
                },
            ) => {
                // `baml.String.from(x)` (including template string holes) on a
                // primitive lowers directly to identity or
                // `baml._to_string_primitive` because primitives cannot
                // override `baml.ToString` (E0139).
                if is_string_from(self.db, *func)
                    && let [arg] = args.as_slice()
                    && self
                        .inference
                        .type_of_expr
                        .get(&arg.expr)
                        .is_some_and(is_primitive_to_string_type)
                {
                    return;
                }
                match func {
                    DeclRef::Source(src) => {
                        if is_runtime_compile(self.db, *func) {
                            out.holes.insert(Hole::Top);
                        }
                        let analysis = self.table.function(self.db, *src);
                        if self.definite.get() {
                            let called = Effects {
                                tags: EffectTags::NONE,
                                holes: analysis
                                    .called_params
                                    .iter()
                                    .cloned()
                                    .map(Hole::Param)
                                    .collect(),
                            };
                            out.join(&self.instantiate_at(&called, call, *func, scope));
                        } else {
                            out.join(&self.instantiate_at(&analysis.effects, call, *func, scope));
                        }
                    }
                    DeclRef::External(ext) => {
                        if is_runtime_compile(self.db, *func) {
                            out.holes.insert(Hole::Top);
                        }
                        let exported = &extern_function_row(self.db, *ext).effects;
                        if self.definite.get() {
                            let called = Effects {
                                tags: EffectTags::NONE,
                                holes: exported
                                    .called_params
                                    .iter()
                                    .cloned()
                                    .map(Hole::Param)
                                    .collect(),
                            };
                            out.join(&self.instantiate_at(&called, call, *func, scope));
                        } else {
                            let call_effects = effects_from_exported(&exported.call);
                            out.join(&self.instantiate_at(&call_effects, call, *func, scope));
                        }
                    }
                }
                // A call-site-sensitive `inline function` reading `__PACKAGE__`
                // can look up and invoke functions from the caller's package
                // even when its own return type is not `reflect.Package`.
                if !self.definite.get()
                    && crate::inline_analysis::function_uses_package_token(self.db, *func)
                    && !is_current_package(self.db, *func)
                {
                    out.join(&self.table.package(self.db, self.package));
                }
            }
            Some(MemberResolution::Method {
                callee:
                    MethodCallee::Virtual {
                        interface, method, ..
                    },
                ..
            }) => {
                out.holes.insert(Hole::InterfaceMethod {
                    interface: *interface,
                    method: method.clone(),
                });
                // The implementation may call what it is handed; resolving the
                // hole cannot instantiate it, so the arguments count here.
                self.handed_as_called(callee, args, scope, out);
            }
            Some(MemberResolution::Variant { .. }) => {}
            // A field, or no declaration at all: a function value.
            Some(
                MemberResolution::Field { .. } | MemberResolution::InterfaceVirtualField { .. },
            )
            | None => out.join(&self.value(callee, scope)),
        }
    }

    /// Every argument and the receiver, as if the callee called them; in the
    /// definite pass, nothing, since the callee may only store them.
    fn handed_as_called(
        &self,
        callee: ExprId,
        args: &[CallArg],
        scope: FileScopeId,
        out: &mut Effects<'db>,
    ) {
        if self.definite.get() {
            return;
        }
        for arg in args {
            out.join(&self.value(arg.expr, scope));
        }
        if let Some(receiver) = self.receiver_expr(callee) {
            if receiver == callee {
                out.join(&self.path_root_value(receiver, scope));
            } else {
                out.join(&self.value(receiver, scope));
            }
        }
    }

    /// The value effect of a binding.
    fn binding_value(&self, binding: BindingId) -> Effects<'db> {
        match self.class_of.get(&binding) {
            Some(&class) => {
                let class = self.find(class);
                if let Some(reads) = self.class_reads.borrow_mut().as_mut() {
                    reads.push(class);
                }
                self.bags.borrow()[class].clone()
            }
            None => Effects::default(),
        }
    }

    /// The value effect of the root of the path `expr`: the value every
    /// segment after it is a part of.
    fn path_root_value(&self, expr: ExprId, scope: FileScopeId) -> Effects<'db> {
        if self.inference.global_roots.contains_key(&expr) {
            // A global can be changed from anywhere.
            return Effects::hole(Hole::Indirect);
        }
        match self.path_binding(expr, scope) {
            Some(binding) => self.binding_value(binding),
            None => Effects::default(),
        }
    }

    /// The value of each `return` (expression or statement) directly in
    /// `scope`; `None` for a bare `return`.
    fn returns_in(&self, scope: FileScopeId) -> impl Iterator<Item = Option<ExprId>> + '_ {
        let exprs =
            self.scope_of
                .iter()
                .filter_map(move |(&expr, &at)| match &self.body.exprs[expr] {
                    Expr::Return { value } if at == scope => Some(*value),
                    _ => None,
                });
        let stmts =
            self.stmt_scope
                .iter()
                .filter_map(move |(&stmt, &at)| match &self.body.stmts[stmt] {
                    Stmt::Return(value) if at == scope => Some(*value),
                    _ => None,
                });
        exprs.chain(stmts)
    }

    /// The value effect of `expr`: what calling any callable its value is or
    /// holds can do.
    fn value(&self, expr: ExprId, scope: FileScopeId) -> Effects<'db> {
        let expr = self.peel(expr);
        if self
            .inference
            .type_of_expr
            .get(&expr)
            .is_some_and(|ty| !may_hold_callable(ty))
        {
            return Effects::default();
        }
        if self.definite.get() {
            return match &self.body.exprs[expr] {
                Expr::Lambda(_) => {
                    let mut out = Effects::default();
                    self.lambda(expr, scope, &mut out);
                    out
                }
                Expr::Path(parts) if parts.len() == 1 => self.path_root_value(expr, scope),
                Expr::Upcast { base, .. } => self.value(*base, scope),
                Expr::Block {
                    tail_expr: Some(tail),
                    ..
                } => self.value(*tail, scope),
                Expr::Call { callee, .. } => self.call_result(expr, self.peel(*callee), scope),
                _ => Effects::default(),
            };
        }
        let mut out = Effects::default();
        match &self.body.exprs[expr] {
            Expr::Lambda(_) => self.lambda(expr, scope, &mut out),
            Expr::Path(_) => {
                match self.inference.callee_resolution(expr) {
                    // A function named as a value: its effects, whoever calls
                    // it with whatever.
                    Some(MemberResolution::Free { func }) => out.join(&self.function_value(*func)),
                    // A bound method: the receiver's value is part of it.
                    Some(MemberResolution::Method {
                        callee: MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. },
                        ..
                    }) => {
                        out.join(&self.function_value(*func));
                        out.join(&self.path_root_value(expr, scope));
                    }
                    Some(MemberResolution::Method {
                        callee:
                            MethodCallee::Virtual {
                                interface, method, ..
                            },
                        ..
                    }) => {
                        out.holes.insert(Hole::InterfaceMethod {
                            interface: *interface,
                            method: method.clone(),
                        });
                        out.join(&self.path_root_value(expr, scope));
                    }
                    _ => out.join(&self.path_root_value(expr, scope)),
                }
            }
            Expr::MemberAccess { base, .. }
            | Expr::OptionalMemberAccess { base, .. }
            | Expr::Index { base, .. }
            | Expr::OptionalIndex { base, .. }
            | Expr::Upcast { base, .. }
            | Expr::OptionalChain { expr: base }
            | Expr::Await { future: base } => {
                out.join(&self.value(*base, scope));
                if let Some(MemberResolution::Method { callee, .. }) =
                    self.inference.member_resolutions.get(&expr)
                {
                    match callee {
                        MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. } => {
                            out.join(&self.function_value(*func));
                        }
                        MethodCallee::Virtual {
                            interface, method, ..
                        } => {
                            out.holes.insert(Hole::InterfaceMethod {
                                interface: *interface,
                                method: method.clone(),
                            });
                        }
                    }
                }
            }
            Expr::Array { elements } => {
                for element in elements {
                    let (ArrayExprElement::Item(e) | ArrayExprElement::Spread(e)) = element;
                    out.join(&self.value(*e, scope));
                }
            }
            Expr::Tuple { elements } => {
                for e in elements {
                    out.join(&self.value(*e, scope));
                }
            }
            Expr::Map { members } => {
                for member in members {
                    match member {
                        MapExprMember::Entry(entry) => out.join(&self.value(entry.value, scope)),
                        MapExprMember::Spread(e) => out.join(&self.value(*e, scope)),
                    }
                }
            }
            Expr::Object {
                fields, spreads, ..
            } => {
                for field in fields {
                    out.join(&self.value(field.value, scope));
                }
                for spread in spreads {
                    out.join(&self.value(spread.expr, scope));
                }
            }
            Expr::If {
                then_branch,
                else_branch,
                ..
            }
            | Expr::IfLet {
                then_branch,
                else_branch,
                ..
            } => {
                out.join(&self.value(*then_branch, scope));
                if let Some(e) = else_branch {
                    out.join(&self.value(*e, scope));
                }
            }
            Expr::Match { arms, .. } => {
                for arm in arms {
                    out.join(&self.value(self.body.match_arms[*arm].body, scope));
                }
            }
            Expr::Catch { base, clause } => {
                out.join(&self.value(*base, scope));
                for arm in &clause.arms {
                    out.join(&self.value(self.body.catch_arms[*arm].body, scope));
                }
            }
            Expr::Block { tail_expr, .. } => {
                if let Some(tail) = tail_expr {
                    out.join(&self.value(*tail, scope));
                }
            }
            Expr::Call { callee, .. } | Expr::OptionalCall { callee, .. } => {
                out.join(&self.call_result(expr, self.peel(*callee), scope));
            }
            Expr::SiteToken(baml_compiler2_ast::SiteToken::Package) => {
                out.join(&self.table.package(self.db, self.package));
            }
            Expr::Literal(_)
            | Expr::Null
            | Expr::ByteStringLiteral(_)
            | Expr::SiteToken(_)
            | Expr::Missing => {}
            _ => {
                out.holes.insert(Hole::Indirect);
            }
        }
        out
    }

    /// What a function used as a value can do when called: no call site here
    /// spells its arguments.
    fn function_value(&self, func: FunctionRef<'db>) -> Effects<'db> {
        match func {
            DeclRef::Source(func) => self
                .table
                .function(self.db, func)
                .effects
                .clone()
                .without_params(),
            DeclRef::External(ext) => {
                if is_runtime_compile(self.db, func) {
                    Effects::hole(Hole::Top)
                } else {
                    effects_from_exported(&extern_function_row(self.db, ext).effects.call)
                        .without_params()
                }
            }
        }
    }

    /// The value effect of the result of the call `call`.
    fn call_result(&self, call: ExprId, callee: ExprId, scope: FileScopeId) -> Effects<'db> {
        match self.inference.callee_resolution(callee) {
            Some(
                MemberResolution::Free { func }
                | MemberResolution::Method {
                    callee: MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. },
                    ..
                },
            ) => {
                if is_runtime_compile(self.db, *func) || is_root_package(self.db, *func) {
                    return Effects::hole(Hole::Top);
                }
                if is_current_package(self.db, *func) {
                    return self.table.package(self.db, self.package);
                }
                let mut res = match func {
                    DeclRef::Source(src) => {
                        let analysis = self.table.function(self.db, *src);
                        if self.definite.get() {
                            let returns = Effects {
                                tags: EffectTags::NONE,
                                holes: analysis
                                    .returned_params
                                    .iter()
                                    .cloned()
                                    .map(Hole::Param)
                                    .collect(),
                            };
                            self.instantiate_at(&returns, call, *func, scope)
                        } else {
                            self.instantiate_at(&analysis.returns, call, *func, scope)
                        }
                    }
                    DeclRef::External(ext) => {
                        let exported = &extern_function_row(self.db, *ext).effects;
                        if self.definite.get() {
                            let returns = Effects {
                                tags: EffectTags::NONE,
                                holes: exported
                                    .returned_params
                                    .iter()
                                    .cloned()
                                    .map(Hole::Param)
                                    .collect(),
                            };
                            self.instantiate_at(&returns, call, *func, scope)
                        } else {
                            let returns = effects_from_exported(&exported.returns);
                            self.instantiate_at(&returns, call, *func, scope)
                        }
                    }
                };
                // Join (never replace!) caller-package effects when an `inline`
                // function reads `__PACKAGE__` so returned callback holes
                // (`Hole::Param(f)`) are always preserved.
                if !self.definite.get()
                    && crate::inline_analysis::function_uses_package_token(self.db, *func)
                {
                    res.join(&self.table.package(self.db, self.package));
                }
                res
            }
            Some(MemberResolution::Variant { .. }) => Effects::default(),
            _ => Effects::hole(Hole::Indirect),
        }
    }
}

fn clone_flow<'db>(flow: &FlowAt<'db>) -> FlowAt<'db> {
    match flow {
        FlowAt::Value { expr, scope, write } => FlowAt::Value {
            expr: *expr,
            scope: *scope,
            write: *write,
        },
        FlowAt::CallStore {
            call,
            scope,
            func,
            param,
        } => FlowAt::CallStore {
            call: *call,
            scope: *scope,
            func: *func,
            param: param.clone(),
        },
        FlowAt::Untraced { write, top } => FlowAt::Untraced {
            write: *write,
            top: *top,
        },
    }
}

fn provided_argument(plan: &crate::infer::CallPlan, index: usize) -> Option<ExprId> {
    plan.bindings.iter().find_map(|binding| match binding {
        ParamBinding::Provided { param_index, arg } if *param_index == index => Some(*arg),
        _ => None,
    })
}

fn concrete_receiver_type<'a>(
    body: &ExprBody,
    inference: &'a InferenceResult<'_>,
    expr: ExprId,
    path_receiver: bool,
) -> Option<&'a baml_type::Ty> {
    use baml_type::Ty;

    let expr = peel(body, expr);
    let ty = if path_receiver {
        let path = inference.path_resolutions.get(&expr)?;
        path.segments.iter().rev().nth(1).map(|segment| &segment.ty)
    } else if let Expr::Upcast { base, .. } = &body.exprs[expr] {
        return concrete_receiver_type(body, inference, *base, false);
    } else {
        inference.type_of_expr.get(&expr)
    }?;
    match ty {
        Ty::Interface(..) | Ty::Union(_) | Ty::TypeVar(..) | Ty::Unknown => None,
        _ => Some(ty),
    }
}

fn source_implementation<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    concrete: &baml_type::Ty,
    view: &baml_type::Ty,
    method: &Name,
) -> Option<FunctionLoc<'db>> {
    let concrete = crate::impls::try_interned_ty(concrete)?;
    let goal = baml_type::interned::InferInterface::from_constraint(&view.as_interface()?);
    let func_ref = match crate::impls::resolve_implementation(db, &concrete, &goal)? {
        crate::impls::ResolvedImplementation::Explicit(implementation) => {
            implementation.method_with_frame(db, &concrete, method)?.0
        }
        crate::impls::ResolvedImplementation::DefaultImpl(default_impl) => {
            default_impl.method_body(db, &goal.name, method)?
        }
        crate::impls::ResolvedImplementation::DerivedTupleCompare => return None,
    };
    let DeclRef::Source(func) = func_ref else {
        return None;
    };
    Some(func)
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct VirtualInvocation<'db> {
    implementation: FunctionLoc<'db>,
    concrete: baml_type::Ty,
    slot: VirtualSlot,
    argument_maps: BTreeMap<VirtualSlot, Option<ReflectiveArgs>>,
}

fn implementation_calls<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    initial: VirtualInvocation<'db>,
    accepts: impl Fn(&ReflectiveArgs) -> bool,
) -> bool {
    let mut pending = vec![initial];
    let mut seen = HashSet::new();
    while let Some(invocation) = pending.pop() {
        if !seen.insert(invocation.clone()) {
            continue;
        }
        let VirtualInvocation {
            implementation,
            concrete,
            slot,
            argument_maps,
        } = invocation;
        let signature = crate::lower::function_signature(db, implementation);
        let mut required = 0;
        let parameter_slots: HashMap<_, _> = signature
            .params
            .iter()
            .skip(1)
            .map(|param| {
                let slot = if param.has_default {
                    VirtualSlot::Optional(param.name.clone())
                } else {
                    let slot = VirtualSlot::Required(required);
                    required += 1;
                    slot
                };
                (&param.name, slot)
            })
            .collect();
        let Some((&param, _)) = parameter_slots
            .iter()
            .find(|(_, candidate)| **candidate == slot)
        else {
            continue;
        };
        let supplied_map = |name: &Name| {
            let slot = parameter_slots.get(name)?;
            match argument_maps.get(slot) {
                Some(arguments) => arguments.clone(),
                None => literal_default_map(db, implementation, name),
            }
        };
        let analysis = function_analysis(db, implementation);
        if analysis.called_params.contains(param)
            || analysis.reflective_callbacks.iter().any(|forwarded| {
                forwarded.callback == *param && forwarded.is_invoked(supplied_map, &accepts)
            })
        {
            return true;
        }
        for forwarded in &analysis.virtual_callbacks {
            if forwarded.callback != *param {
                continue;
            }
            let receiver = match &forwarded.receiver {
                DispatchReceiver::Concrete(receiver) => receiver,
                DispatchReceiver::Parameter(name)
                    if signature
                        .params
                        .first()
                        .is_some_and(|param| param.name == *name) =>
                {
                    &concrete
                }
                DispatchReceiver::Parameter(_) => continue,
            };
            if let Some(next) =
                source_implementation(db, receiver, &forwarded.view, &forwarded.method)
            {
                pending.push(VirtualInvocation {
                    implementation: next,
                    concrete: receiver.clone(),
                    slot: forwarded.slot.clone(),
                    argument_maps: forwarded
                        .argument_maps
                        .iter()
                        .map(|(slot, arguments)| {
                            (
                                slot.clone(),
                                arguments.as_ref().and_then(|args| args.bind(supplied_map)),
                            )
                        })
                        .collect(),
                });
            }
        }
    }
    false
}

/// What a call hands a callee for one of its callback variables.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Callback {
    /// The argument expression bound to it.
    Arg(ExprId),
    /// A callable the call site does not spell: a default, or the bound
    /// receiver itself.
    Untraced,
}

fn bound_receiver(body: &ExprBody, callee: ExprId) -> Option<ExprId> {
    match &body.exprs[callee] {
        Expr::MemberAccess { base, .. } | Expr::OptionalMemberAccess { base, .. } => Some(*base),
        Expr::Path(parts) if parts.len() > 1 => Some(callee),
        _ => None,
    }
}

/// Resolve the initializer's callback arguments using the call plan. A virtual
/// call can contribute callbacks when its concrete implementation is known.
pub fn callback_arguments<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    body: &ExprBody,
    inference: &InferenceResult<'db>,
    call: ExprId,
    callee: ExprId,
    args: &[CallArg],
    resolve_local: impl Fn(ExprId) -> ExprId,
) -> Vec<Callback> {
    let Some(resolution) = inference.callee_resolution(callee) else {
        return Vec::new();
    };
    let receiver = match resolution {
        MemberResolution::Method { receiver, .. } => *receiver,
        _ => Receiver::Unbound,
    };
    let plan = inference.call_plans.get(&call);
    if let MemberResolution::Method {
        callee: MethodCallee::Virtual { view, method, .. },
        ..
    } = resolution
    {
        let Some(plan) = plan else { return Vec::new() };
        let recv = match receiver {
            Receiver::Bound => bound_receiver(body, callee),
            Receiver::Unbound => provided_argument(plan, 0),
        };
        let Some(concrete) =
            recv.and_then(|recv| concrete_receiver_type(body, inference, recv, recv == callee))
        else {
            return Vec::new();
        };
        let Some(implementation) = source_implementation(db, concrete, view, method) else {
            return Vec::new();
        };
        let argument_maps: BTreeMap<_, _> = virtual_arguments(plan, receiver)
            .map(|(slot, arg)| (slot, literal_reflective_arguments(body, inference, arg)))
            .collect();
        return virtual_arguments(plan, receiver)
            .filter_map(|(slot, arg)| {
                let initial = VirtualInvocation {
                    implementation,
                    concrete: concrete.clone(),
                    slot,
                    argument_maps: argument_maps.clone(),
                };
                implementation_calls(db, initial, |arguments| {
                    accepts_reflective_arguments(db, body, inference, resolve_local(arg), arguments)
                })
                .then_some(Callback::Arg(arg))
            })
            .collect();
    }
    let Some(func) = crate::init_io::resolved_function(resolution) else {
        return Vec::new();
    };
    if is_reflect_call_any(db, func) {
        return plan
            .and_then(|plan| {
                let callback = peel(body, provided_argument(plan, 0)?);
                let arguments =
                    literal_reflective_arguments(body, inference, provided_argument(plan, 1)?)?;
                accepts_reflective_arguments(
                    db,
                    body,
                    inference,
                    resolve_local(callback),
                    &arguments,
                )
                .then_some(callback)
            })
            .map(Callback::Arg)
            .into_iter()
            .collect();
    }
    if matches!(
        crate::callable::callable_display_name(db, DeclRef::Source(func)).as_str(),
        "map"
            | "filter"
            | "filter_map"
            | "flat_map"
            | "for_each"
            | "some"
            | "every"
            | "find"
            | "find_index"
            | "find_last"
            | "find_last_index"
            | "reduce"
    ) && crate::callable::callable_owner_type(db, DeclRef::Source(func)).is_some_and(|owner| {
        owner.is_lang_root_type(
            baml_compiler2_hir::package::lang_roots(db),
            baml_base::LangPackage::Baml,
            "Array",
        )
    }) {
        let recv = match receiver {
            Receiver::Bound => bound_receiver(body, callee),
            Receiver::Unbound => plan.and_then(|plan| provided_argument(plan, 0)),
        };
        if recv.is_some_and(|expr| matches!(&body.exprs[peel(body, expr)], Expr::Array { elements } if elements.is_empty())) {
            return Vec::new();
        }
        let Some(plan) = plan else {
            return args.iter().map(|arg| Callback::Arg(arg.expr)).collect();
        };
        let callback_index = usize::from(receiver != Receiver::Bound);
        return provided_argument(plan, callback_index)
            .map(Callback::Arg)
            .into_iter()
            .collect();
    }
    let analysis = function_analysis(db, func);
    if analysis.called_params.is_empty()
        && analysis.virtual_callbacks.is_empty()
        && analysis.reflective_callbacks.is_empty()
    {
        return Vec::new();
    }
    let Some(plan) = plan else {
        return args.iter().map(|arg| Callback::Arg(arg.expr)).collect();
    };
    let params = &crate::lower::function_signature(db, func).params;
    // The plan's indices skip a bound receiver.
    let offset = usize::from(
        receiver == Receiver::Bound
            && crate::callable::callable_takes_self(db, DeclRef::Source(func)),
    );
    let bound_arg = |name: &Name| {
        let index = params.iter().position(|param| param.name == *name)?;
        match index.checked_sub(offset) {
            Some(index) => provided_argument(plan, index),
            None => bound_receiver(body, callee),
        }
    };
    let literal_arg = |name: &Name| match bound_arg(name) {
        Some(expr) => literal_reflective_arguments(body, inference, expr),
        None => literal_default_map(db, func, name),
    };
    let mut callbacks = analysis.called_params.clone();
    for invocation in &analysis.reflective_callbacks {
        let Some(callback) = bound_arg(&invocation.callback) else {
            continue;
        };
        if invocation.is_invoked(literal_arg, |arguments| {
            accepts_reflective_arguments(db, body, inference, resolve_local(callback), arguments)
        }) {
            callbacks.insert(invocation.callback.clone());
        }
    }
    for virtual_call in &analysis.virtual_callbacks {
        let concrete = match &virtual_call.receiver {
            DispatchReceiver::Concrete(ty) => Some(ty),
            DispatchReceiver::Parameter(name) => bound_arg(name)
                .and_then(|expr| concrete_receiver_type(body, inference, expr, expr == callee)),
        };
        let Some(concrete) = concrete else { continue };
        let Some(implementation) =
            source_implementation(db, concrete, &virtual_call.view, &virtual_call.method)
        else {
            continue;
        };
        let initial = VirtualInvocation {
            implementation,
            concrete: concrete.clone(),
            slot: virtual_call.slot.clone(),
            argument_maps: virtual_call
                .argument_maps
                .iter()
                .map(|(slot, arguments)| {
                    (
                        slot.clone(),
                        arguments.as_ref().and_then(|args| args.bind(literal_arg)),
                    )
                })
                .collect(),
        };
        if implementation_calls(db, initial, |arguments| {
            bound_arg(&virtual_call.callback).is_some_and(|arg| {
                accepts_reflective_arguments(db, body, inference, resolve_local(arg), arguments)
            })
        }) {
            callbacks.insert(virtual_call.callback.clone());
        }
    }
    params
        .iter()
        .enumerate()
        .filter_map(|(index, param)| {
            if !callbacks.contains(&param.name) {
                return None;
            }
            Some(match index.checked_sub(offset) {
                Some(index) => Callback::Arg(provided_argument(plan, index)?),
                None => Callback::Untraced,
            })
        })
        .collect()
}

/// Types of entries in a statically known map, with initialization order
/// preserved so a later member takes precedence over a spread.
fn literal_reflective_arguments(
    body: &ExprBody,
    inference: &InferenceResult<'_>,
    expr: ExprId,
) -> Option<ReflectiveArgs> {
    let Expr::Map { members } = &body.exprs[peel(body, expr)] else {
        return None;
    };
    let mut arguments = BTreeMap::new();
    for member in members {
        match member {
            MapExprMember::Spread(expr) => {
                arguments.extend(literal_reflective_arguments(body, inference, *expr)?);
            }
            MapExprMember::Entry(entry) => {
                let Expr::Literal(baml_compiler2_ast::Literal::String(name)) =
                    &body.exprs[peel(body, entry.key)]
                else {
                    return None;
                };
                let value = peel(body, entry.value);
                let ty = match body.exprs[value] {
                    Expr::Literal(baml_compiler2_ast::Literal::Int(n)) => baml_type::Ty::Literal(
                        baml_type::Literal::Int(n),
                        baml_type::Freshness::Regular,
                    ),
                    _ => inference.type_of_expr.get(&value)?.clone(),
                };
                arguments.insert(name.clone(), ty);
            }
        }
    }
    Some(arguments)
}

fn literal_default_map<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
    name: &Name,
) -> Option<ReflectiveArgs> {
    let signature = crate::lower::function_signature(db, function);
    let index = signature
        .params
        .iter()
        .position(|param| param.name == *name)?;
    let defaults = baml_compiler2_hir::signature::function_parameter_defaults(db, function);
    let expr = defaults.param_default(index)?.expr.expr();
    let inference = crate::infer::infer_body(db, BodyOwnerId::ParameterDefaults(function));
    literal_reflective_arguments(&defaults.defaults.exprs, inference, expr)
}

/// Reflective dispatch validates all arguments before invoking its callback.
fn accepts_reflective_arguments<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    body: &ExprBody,
    inference: &InferenceResult<'db>,
    callback: ExprId,
    arguments: &ReflectiveArgs,
) -> bool {
    if let Expr::Lambda(lambda) = &body.exprs[callback] {
        let Some(baml_type::Ty::Function { params, .. }) = inference.type_of_expr.get(&callback)
        else {
            return false;
        };
        return lambda.params.len() == params.len()
            && accepts_named_arguments(
                db,
                arguments,
                lambda
                    .params
                    .iter()
                    .zip(params)
                    .map(|(declared, inferred)| {
                        (&declared.name, &inferred.ty, declared.default.is_some())
                    }),
            );
    }
    let Some(MemberResolution::Free {
        func: DeclRef::Source(function),
    }) = inference.callee_resolution(callback)
    else {
        return false;
    };
    let signature = crate::lower::function_signature(db, *function);
    accepts_named_arguments(
        db,
        arguments,
        signature
            .params
            .iter()
            .map(|param| (&param.name, &param.ty, param.has_default)),
    )
}

fn accepts_named_arguments<'a>(
    db: &dyn baml_compiler2_hir::Db,
    arguments: &ReflectiveArgs,
    params: impl IntoIterator<Item = (&'a Name, &'a baml_type::Ty, bool)>,
) -> bool {
    let facts = crate::facts::Facts::judging(db, rustc_hash::FxHashMap::default());
    let mut remaining = arguments.len();
    for (name, expected, defaulted) in params {
        if let Some(ty) = arguments.get(name.as_str()) {
            if !baml_type::normalize::is_subtype(ty, expected, &facts)
                && !widens_reflective_integer(ty, expected)
            {
                return false;
            }
            remaining -= 1;
        } else if !defaulted {
            return false;
        }
    }
    remaining == 0
}

/// Mirror the reflective VM boundary's exact int-to-float conversion.
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "check exact integer round trip through float"
)]
fn widens_reflective_integer(actual: &baml_type::Ty, expected: &baml_type::Ty) -> bool {
    use baml_type::{Literal, Ty};
    fn is_float_slot(ty: &Ty) -> bool {
        match ty {
            Ty::Float => true,
            Ty::Union(members) => {
                members.iter().any(is_float_slot)
                    && members
                        .iter()
                        .all(|member| matches!(member, Ty::Null) || is_float_slot(member))
            }
            _ => false,
        }
    }
    matches!(actual, Ty::Literal(Literal::Int(n), _) if is_float_slot(expected) && (*n as f64) as i128 == i128::from(*n))
}

/// The value `expr` evaluates to, through parentheses (a block of no
/// statements) and the tail of any block, whose statements a walk of the
/// enclosing code already counts.
pub fn peel(body: &ExprBody, mut expr: ExprId) -> ExprId {
    while let Expr::Block {
        tail_expr: Some(tail),
        ..
    } = &body.exprs[expr]
    {
        expr = *tail;
    }
    expr
}

/// The reflection calls that run code compiled at run time, which no
/// analysis sees: `Package.compile` and its `_finish` step.
/// `Package._compile` alone only
/// compiles and reports diagnostics, so it is not one of them.
pub fn is_runtime_compile(db: &dyn baml_compiler2_hir::Db, func: FunctionRef<'_>) -> bool {
    let name = crate::callable::callable_display_name(db, func);
    let lang = baml_compiler2_hir::package::lang_roots(db);
    crate::callable::callable_owner_type(db, func).is_some_and(|owner| {
        matches!(name.as_str(), "compile" | "_finish")
            && owner.is_lang_root_type(lang, baml_base::LangPackage::Reflect, "Package")
    })
}

/// `baml.String.from`: template string holes and explicit `string.from(x)` calls.
fn is_string_from(db: &dyn baml_compiler2_hir::Db, func: FunctionRef<'_>) -> bool {
    crate::callable::callable_display_name(db, func).as_str() == "from"
        && crate::callable::callable_owner_type(db, func).is_some_and(|owner| {
            owner.is_lang_root_type(
                baml_compiler2_hir::package::lang_roots(db),
                baml_base::LangPackage::Baml,
                "String",
            )
        })
}

/// Types whose `baml.String.from` MIR lowers without `baml.ToString` dispatch
/// (matching `primitive_rendering` in `baml_compiler2_mir`).
fn is_primitive_to_string_type(ty: &baml_type::Ty) -> bool {
    use baml_type::Ty;
    match ty {
        Ty::Int | Ty::Float | Ty::String | Ty::Bool | Ty::Null | Ty::Literal(..) | Ty::Never => {
            true
        }
        Ty::Union(members) => {
            !members.is_empty() && members.iter().all(is_primitive_to_string_type)
        }
        _ => false,
    }
}

/// `reflect.Package.current()`: the caller's package, which is `self.package`.
pub fn is_current_package(db: &dyn baml_compiler2_hir::Db, func: FunctionRef<'_>) -> bool {
    crate::callable::callable_display_name(db, func).as_str() == "current"
        && crate::callable::callable_owner_type(db, func).is_some_and(|owner| {
            owner.is_lang_root_type(
                baml_compiler2_hir::package::lang_roots(db),
                baml_base::LangPackage::Reflect,
                "Package",
            )
        })
}

/// `reflect.Package.root()`: the host's root package, which is not necessarily
/// the package containing this call.
fn is_root_package(db: &dyn baml_compiler2_hir::Db, func: FunctionRef<'_>) -> bool {
    crate::callable::callable_display_name(db, func).as_str() == "root"
        && crate::callable::callable_owner_type(db, func).is_some_and(|owner| {
            owner.is_lang_root_type(
                baml_compiler2_hir::package::lang_roots(db),
                baml_base::LangPackage::Reflect,
                "Package",
            )
        })
}

#[cfg(test)]
mod tests {
    use baml_base::{
        FileId, Name, SourceFile, SourcePath, SourceRoot, SourceRootKind, SourceRootTable,
    };
    use baml_compiler2_ast::{EffectTag, EffectTags};
    use salsa::Setter;

    use super::builtin_effect_tags;

    #[salsa::db]
    #[derive(Clone)]
    struct EffectsTestDb {
        storage: salsa::Storage<Self>,
        roots: Option<SourceRootTable>,
    }

    #[salsa::db]
    impl salsa::Database for EffectsTestDb {}

    #[salsa::db]
    impl baml_compiler2_hir::Db for EffectsTestDb {
        fn source_roots(&self) -> SourceRootTable {
            self.roots.expect("roots initialized")
        }
    }

    fn setup_db(stdlib_src: &str, user_src: &str) -> (EffectsTestDb, SourceFile, SourceFile) {
        let mut db = EffectsTestDb {
            storage: salsa::Storage::default(),
            roots: None,
        };
        let stdlib_root = SourceRoot::new(
            &db,
            SourceRootKind::Stdlib,
            Some(Name::new("std_test")),
            Vec::new(),
            None,
            Vec::new(),
        );
        let user_root = SourceRoot::new(
            &db,
            SourceRootKind::Workspace,
            None,
            Vec::new(),
            None,
            Vec::new(),
        );
        let stdlib_file = SourceFile::new(
            &db,
            stdlib_src.to_string(),
            SourcePath::new("lib.baml").unwrap(),
            FileId::new(1),
            stdlib_root,
        );
        let user_file = SourceFile::new(
            &db,
            user_src.to_string(),
            SourcePath::new("main.baml").unwrap(),
            FileId::new(2),
            user_root,
        );
        stdlib_root.set_files(&mut db).to(vec![stdlib_file]);
        user_root.set_files(&mut db).to(vec![user_file]);
        db.roots = Some(SourceRootTable::new(&db, vec![stdlib_root, user_root]));
        (db, stdlib_file, user_file)
    }

    fn find_fn<'db>(
        db: &'db dyn baml_compiler2_hir::Db,
        file: SourceFile,
        name: &str,
    ) -> baml_compiler2_hir::loc::FunctionLoc<'db> {
        *baml_compiler2_hir::item_data::file_functions(db, file)
            .iter()
            .find(|&&f| {
                baml_compiler2_hir::item_data::function_data(db, f)
                    .name
                    .as_str()
                    == name
            })
            .unwrap_or_else(|| panic!("missing function `{name}`"))
    }

    #[test]
    fn non_stdlib_rust_functions_report_io_effects_and_block_init_unless_annotated_pure() {
        let stdlib_src = r#"
rust function std_sync(x: int) -> int
"#;
        let user_src = r#"
rust function user_sync(x: int) -> int

//rust:allow_object_writes
rust function user_gc_sync(x: int) -> int

//rust:async
rust function user_async(x: int) -> int

//rust:allow_object_writes
//rust:async
rust function user_gc_async(x: int) -> int

//baml:effects none
rust function user_pure_sync(x: int) -> int

//baml:effects none
//rust:allow_object_writes
//rust:async
rust function user_pure_gc_async(x: int) -> int

let bad_init = user_sync(1)
let good_init = user_pure_sync(1)
"#;
        let (db, stdlib_file, user_file) = setup_db(stdlib_src, user_src);

        // Stdlib `BuiltinKind::Vm` stays `EffectTags::NONE`.
        assert_eq!(
            builtin_effect_tags(&db, find_fn(&db, stdlib_file, "std_sync")),
            Some(EffectTags::NONE),
        );

        // All unannotated non-stdlib `rust function`s conservatively report IO + RustIo.
        let expected_io = Some(EffectTags::IO.with(EffectTag::RustIo));
        assert_eq!(
            builtin_effect_tags(&db, find_fn(&db, user_file, "user_sync")),
            expected_io,
        );
        assert_eq!(
            builtin_effect_tags(&db, find_fn(&db, user_file, "user_gc_sync")),
            expected_io,
        );
        assert_eq!(
            builtin_effect_tags(&db, find_fn(&db, user_file, "user_async")),
            expected_io,
        );
        assert_eq!(
            builtin_effect_tags(&db, find_fn(&db, user_file, "user_gc_async")),
            expected_io,
        );

        // Explicit `//baml:effects none` on a sync user `rust function` opts into pure.
        assert_eq!(
            builtin_effect_tags(&db, find_fn(&db, user_file, "user_pure_sync")),
            Some(EffectTags::NONE),
        );
        // Async user `rust function` still carries `RustIo` even with `//baml:effects none`
        // so `$init` cannot suspend on it.
        assert_eq!(
            builtin_effect_tags(&db, find_fn(&db, user_file, "user_pure_gc_async")),
            Some(EffectTags::NONE.with(EffectTag::RustIo)),
        );

        // Verify `init_io` blocks unannotated user sync `rust function` in `$init`
        // and allows explicitly pure `//baml:effects none` sync `rust function`.
        let lets = baml_compiler2_hir::item_data::file_lets(&db, user_file);
        let bad_let = *lets
            .iter()
            .find(|&&l| {
                baml_compiler2_hir::item_data::let_data(&db, l)
                    .name
                    .as_str()
                    == "bad_init"
            })
            .expect("bad_init");
        let good_let = *lets
            .iter()
            .find(|&&l| {
                baml_compiler2_hir::item_data::let_data(&db, l)
                    .name
                    .as_str()
                    == "good_init"
            })
            .expect("good_init");

        assert!(
            !crate::init_io::let_init_io_diagnostics(&db, bad_let).is_empty(),
            "unannotated user sync rust function must be rejected in top-level $init"
        );
        assert!(
            crate::init_io::let_init_io_diagnostics(&db, good_let).is_empty(),
            "explicitly pure user sync rust function should be allowed in top-level $init"
        );
    }

    #[test]
    fn served_package_wire_effects_preserve_purity_io_callbacks_returns_and_mutations() {
        // 1. Compile dependency package `dep` from source and export its `.bmeta` artifact.
        let mut dep_db = EffectsTestDb {
            storage: salsa::Storage::default(),
            roots: None,
        };
        let dep_src = r#"
function add(a: int, b: int) -> int {
    a + b
}

//baml:effects FsRead
rust function read_disk(path: string) -> string

function read_wrapper(path: string) -> string {
    read_disk(path)
}

function apply(cb: (int) -> int, x: int) -> int {
    cb(x)
}

function wrap_cb(cb: (int) -> int) -> (int) -> int {
    (x: int) -> { cb(x) }
}
"#;
        let dep_src_root = SourceRoot::new(
            &dep_db,
            SourceRootKind::Workspace,
            Some(Name::new("dep")),
            Vec::new(),
            None,
            Vec::new(),
        );
        let dep_file = SourceFile::new(
            &dep_db,
            dep_src.to_string(),
            SourcePath::new("lib.baml").unwrap(),
            FileId::new(1),
            dep_src_root,
        );
        dep_src_root.set_files(&mut dep_db).to(vec![dep_file]);
        dep_db.roots = Some(SourceRootTable::new(&dep_db, vec![dep_src_root]));

        let dep_meta_bytes = crate::package_interface::export_interface(&dep_db, dep_src_root)
            .encode_artifact()
            .expect("dep .bmeta encodes");

        // 2. Mount `dep` solely via its `.bmeta` bytes (no source files!) in a fresh DB.
        let mut user_db = EffectsTestDb {
            storage: salsa::Storage::default(),
            roots: None,
        };
        let dep_mounted = SourceRoot::new(
            &user_db,
            SourceRootKind::Dependency,
            Some(Name::new("dep")),
            Vec::new(),
            Some(dep_meta_bytes),
            Vec::new(),
        );
        let user_root = SourceRoot::new(
            &user_db,
            SourceRootKind::Workspace,
            None,
            Vec::new(),
            None,
            vec![baml_base::Dependency {
                name: Name::new("dep"),
                root: dep_mounted,
            }],
        );
        let user_src = r#"
//baml:effects Net
rust function ping(x: int) -> int

function pure_inc(x: int) -> int {
    x + 1
}

function calls_pure() -> int {
    dep.add(1, 2)
}

function calls_io() -> string {
    dep.read_wrapper("a.txt")
}

function calls_apply_pure() -> int {
    dep.apply(pure_inc, 5)
}

function calls_apply_io() -> int {
    dep.apply(ping, 5)
}

function calls_fn_value() -> int {
    let f = dep.add;
    f(3, 4)
}

function calls_returned_pure() -> int {
    let f = dep.wrap_cb(pure_inc);
    f(10)
}

function calls_returned_io() -> int {
    let f = dep.wrap_cb(ping);
    f(10)
}

let pure_init = dep.add(10, 20)
let io_init = dep.read_wrapper("b.txt")
"#;
        let user_file = SourceFile::new(
            &user_db,
            user_src.to_string(),
            SourcePath::new("main.baml").unwrap(),
            FileId::new(2),
            user_root,
        );
        user_root.set_files(&mut user_db).to(vec![user_file]);
        user_db.roots = Some(SourceRootTable::new(&user_db, vec![dep_mounted, user_root]));

        // Pure external call has empty effects (no Hole::Top).
        let eff_pure =
            &super::function_analysis(&user_db, find_fn(&user_db, user_file, "calls_pure")).effects;
        assert!(
            eff_pure.is_empty(),
            "expected pure external call to have empty effects, got {eff_pure:?}"
        );

        // Effectful external call reports exact FsRead | RustIo (and no Hole::Top).
        let eff_io =
            &super::function_analysis(&user_db, find_fn(&user_db, user_file, "calls_io")).effects;
        assert_eq!(
            eff_io.tags,
            EffectTags::NONE
                .with(EffectTag::FsRead)
                .with(EffectTag::RustIo),
            "expected exact FsRead | RustIo tags, got {eff_io:?}"
        );
        assert!(
            eff_io.holes.is_empty(),
            "expected no holes on concrete external IO call, got {eff_io:?}"
        );

        // Higher-order external call instantiates callback parameter precisely.
        let eff_apply_pure =
            &super::function_analysis(&user_db, find_fn(&user_db, user_file, "calls_apply_pure"))
                .effects;
        assert!(
            eff_apply_pure.is_empty(),
            "expected dep.apply(pure_inc, 5) to be pure, got {eff_apply_pure:?}"
        );
        let eff_apply_io =
            &super::function_analysis(&user_db, find_fn(&user_db, user_file, "calls_apply_io"))
                .effects;
        assert_eq!(
            eff_apply_io.tags,
            EffectTags::NONE
                .with(EffectTag::Net)
                .with(EffectTag::RustIo),
            "expected dep.apply(ping, 5) to inherit Net | RustIo, got {eff_apply_io:?}"
        );
        assert!(eff_apply_io.holes.is_empty());

        // External function used as a value preserves purity.
        let eff_fn_val =
            &super::function_analysis(&user_db, find_fn(&user_db, user_file, "calls_fn_value"))
                .effects;
        assert!(
            eff_fn_val.is_empty(),
            "expected dep.add as function value to stay pure, got {eff_fn_val:?}"
        );

        // Returned callable value effects instantiate precisely across package boundary.
        let eff_ret_pure = &super::function_analysis(
            &user_db,
            find_fn(&user_db, user_file, "calls_returned_pure"),
        )
        .effects;
        assert!(
            eff_ret_pure.is_empty(),
            "expected dep.wrap_cb(pure_inc)(10) to be pure, got {eff_ret_pure:?}"
        );
        let eff_ret_io =
            &super::function_analysis(&user_db, find_fn(&user_db, user_file, "calls_returned_io"))
                .effects;
        assert_eq!(
            eff_ret_io.tags,
            EffectTags::NONE
                .with(EffectTag::Net)
                .with(EffectTag::RustIo),
            "expected dep.wrap_cb(ping)(10) to inherit Net | RustIo, got {eff_ret_io:?}"
        );
        assert!(eff_ret_io.holes.is_empty());

        // Top-level `let` effect inference sees pure vs IO across the served boundary.
        let lets = baml_compiler2_hir::item_data::file_lets(&user_db, user_file);
        let pure_init = *lets
            .iter()
            .find(|&&l| {
                baml_compiler2_hir::item_data::let_data(&user_db, l)
                    .name
                    .as_str()
                    == "pure_init"
            })
            .expect("pure_init");
        let io_init = *lets
            .iter()
            .find(|&&l| {
                baml_compiler2_hir::item_data::let_data(&user_db, l)
                    .name
                    .as_str()
                    == "io_init"
            })
            .expect("io_init");
        assert!(
            super::let_analysis(&user_db, pure_init).effects.is_empty(),
            "pure call into served package should have empty let effects"
        );
        assert_eq!(
            super::let_analysis(&user_db, io_init).effects.tags,
            EffectTags::NONE
                .with(EffectTag::FsRead)
                .with(EffectTag::RustIo),
            "IO call into served package should propagate FsRead | RustIo to let_analysis"
        );
    }
}
