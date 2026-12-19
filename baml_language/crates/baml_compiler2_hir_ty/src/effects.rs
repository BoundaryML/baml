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

use crate::{
    extern_loc::{FunctionRef, InterfaceRef},
    infer::{InferenceResult, MemberResolution, MethodCallee, ParamBinding, Receiver},
};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Hole<'db> {
    InterfaceMethod {
        interface: InterfaceRef<'db>,
        method: Name,
    },
    Dispatch(Name),
    Param(Name),
    Indirect,
    Top,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Effects<'db> {
    pub tags: EffectTags,
    pub holes: HashSet<Hole<'db>>,
}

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

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BodyAnalysis<'db> {
    pub effects: Effects<'db>,
    pub returns: Effects<'db>,
    pub mutates: HashMap<Name, Effects<'db>>,
    pub bindings: HashMap<BindingId, Effects<'db>>,
    pub defaults: HashMap<Name, Effects<'db>>,
    pub all_code: Effects<'db>,
    pub call_effects: HashMap<ExprId, Effects<'db>>,
    pub default_call_effects: HashMap<ExprId, Effects<'db>>,
    pub called_params: HashSet<Name>,
    returned_params: HashSet<Name>,
    virtual_callbacks: HashSet<VirtualCallback>,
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
    argument_maps: BTreeMap<VirtualSlot, Option<ReflectiveArguments>>,
}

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

#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for BodyAnalysis<'_> {}

pub fn builtin_effect_tags<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func: FunctionLoc<'db>,
) -> Option<EffectTags> {
    let is_stdlib = func.file(db).source_root(db).kind(db) == baml_base::SourceRootKind::Stdlib;
    let io = |declared: Option<EffectTags>| {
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

pub fn function_effects<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> &'db Effects<'db> {
    &function_analysis(db, function).effects
}

pub fn body_analysis<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> Option<&'db BodyAnalysis<'db>> {
    match owner {
        BodyOwnerId::Function(function) => Some(function_analysis(db, function)),
        BodyOwnerId::Let(binding) => Some(let_analysis(db, binding)),
        BodyOwnerId::ParameterDefaults(_) => None,
    }
}

pub fn body_call_effects<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
) -> &'db HashMap<ExprId, Effects<'db>> {
    match owner {
        BodyOwnerId::Function(function) => &function_analysis(db, function).call_effects,
        BodyOwnerId::ParameterDefaults(function) => {
            &function_analysis(db, function).default_call_effects
        }
        BodyOwnerId::Let(binding) => &let_analysis(db, binding).call_effects,
    }
}

fn function_analysis_cycle_initial<'db>(
    _db: &'db dyn baml_compiler2_hir::Db,
    _id: salsa::Id,
    _function: FunctionLoc<'db>,
) -> Arc<BodyAnalysis<'db>> {
    Arc::default()
}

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

#[salsa::tracked(returns(ref), cycle_initial = package_effects_cycle_initial)]
pub fn package_effects(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
) -> Effects<'_> {
    node_analysis(db, root, Node::Package).effects.clone()
}

fn root_of(db: &dyn baml_compiler2_hir::Db, file: baml_base::SourceFile) -> baml_base::SourceRoot {
    baml_compiler2_hir::file_package::file_package(db, file).root
}

fn node_analysis<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    node: Node<'db>,
) -> Arc<BodyAnalysis<'db>> {
    match effect_graph(db, root).cycle_of.get(&node) {
        Some(&head) => cycle_analysis(db, root, head)
            .0
            .get(&node)
            .cloned()
            .unwrap_or_default(),
        None => Arc::new(Table::new(root, Vec::new()).evaluate(db, node)),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Node<'db> {
    Function(FunctionLoc<'db>),
    Let(LetLoc<'db>),
    Package,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct EffectGraph<'db> {
    nodes: Vec<Node<'db>>,
    cycle_of: HashMap<Node<'db>, u32>,
    cycles: HashMap<u32, Vec<Node<'db>>>,
}

#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for EffectGraph<'_> {}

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

fn named_nodes<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
    index: &HashMap<Node<'db>, usize>,
    out: &mut Vec<usize>,
) {
    if baml_compiler2_hir::body::body(db, owner)
        .expr_body()
        .is_none()
    {
        return;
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
        let DeclRef::Source(func) = func else {
            continue;
        };
        if is_current_package(db, DeclRef::Source(*func))
            && let Some(&i) = index.get(&Node::Package)
        {
            out.push(i);
        }
        if let Some(&i) = index.get(&Node::Function(*func)) {
            out.push(i);
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct CycleAnalysis<'db>(HashMap<Node<'db>, Arc<BodyAnalysis<'db>>>);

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

struct Table<'db> {
    root: baml_base::SourceRoot,
    index: HashMap<Node<'db>, usize>,
    values: Vec<Arc<BodyAnalysis<'db>>>,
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

    fn read(&self, db: &'db dyn baml_compiler2_hir::Db, node: Node<'db>) -> &BodyAnalysis<'db> {
        if let Some(&i) = self.index.get(&node) {
            self.reads.borrow_mut().push(i);
            return &self.values[i];
        }
        match node {
            Node::Function(function) => function_analysis(db, function),
            Node::Let(binding) => let_analysis(db, binding),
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

    fn evaluate(&self, db: &'db dyn baml_compiler2_hir::Db, node: Node<'db>) -> BodyAnalysis<'db> {
        match node {
            Node::Function(function) => {
                if let Some(tags) = builtin_effect_tags(db, function) {
                    return builtin_analysis(db, function, tags);
                }
                let mut analysis =
                    analyze(db, self, BodyOwnerId::Function(function), Some(function));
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
    let may_yield = data
        .directives
        .has(baml_compiler2_ast::RustDirective::ObjectWrites)
        && data
            .directives
            .has(baml_compiler2_ast::RustDirective::Async);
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
        OwnerBody::ParameterDefaults(defaults) => {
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
    table: &'a Table<'db>,
    body: &'a ExprBody,
    inference: &'a InferenceResult<'db>,
    index: &'db FileSemanticIndex<'db>,
    package: baml_base::SourceRoot,
    owner_scope: FileScopeId,
    defaults: bool,
    function: Option<FunctionLoc<'db>>,
    scope_of: HashMap<ExprId, FileScopeId>,
    stmt_scope: HashMap<StmtId, FileScopeId>,
    class_of: HashMap<BindingId, usize>,
    parent: Vec<usize>,
    bags: RefCell<Vec<Effects<'db>>>,
    written: RefCell<Vec<Option<Effects<'db>>>>,
    class_reads: RefCell<Option<Vec<usize>>>,
    calls: RefCell<Option<HashMap<(ExprId, FileScopeId), Effects<'db>>>>,
    definite: Cell<bool>,
}

type FlowList<'db> = Vec<(usize, FlowAt<'db>)>;

enum FlowAt<'db> {
    Value {
        expr: ExprId,
        scope: FileScopeId,
        write: bool,
    },
    CallStore {
        call: ExprId,
        scope: FileScopeId,
        func: FunctionLoc<'db>,
        param: Name,
    },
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

    fn collect_bindings(&mut self) -> HashMap<PatId, Vec<BindingId>> {
        let mut by_pattern: HashMap<PatId, Vec<BindingId>> = HashMap::new();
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
                    let stored = self
                        .table
                        .function(self.db, *func)
                        .mutates
                        .get(param)
                        .cloned()
                        .unwrap_or_default();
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
        *self.calls.borrow_mut() = Some(HashMap::new());
    }

    fn call_flows(
        &self,
        call: ExprId,
        callee: ExprId,
        args: &[CallArg],
        scope: FileScopeId,
        flows: &mut FlowList<'db>,
        unions: &mut Vec<(usize, usize)>,
    ) {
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
                let DeclRef::Source(func) = func else {
                    untraced(flows, true);
                    return;
                };
                let receiver_kind = self.receiver_kind(callee);
                let mutated: Vec<Name> = self
                    .table
                    .function(self.db, *func)
                    .mutates
                    .keys()
                    .cloned()
                    .collect();
                for param in mutated {
                    let Some(arg) = self.argument_for(call, *func, receiver_kind, callee, &param)
                    else {
                        continue;
                    };
                    let Some(class) = self.root_class(arg, scope) else {
                        continue;
                    };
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
                        match self.argument_for(call, func, receiver, callee, name) {
                            Some(expr) => self.reflective_arguments(expr, scope),
                            None => literal_default_map(self.db, func, name)
                                .map(ReflectiveArguments::Known),
                        }
                    }
                };
                for forwarded in &forwarded_analysis.reflective_callbacks {
                    let Some(arg) =
                        self.argument_for(call, func, receiver, callee, &forwarded.callback)
                    else {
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
                    let Some(arg) =
                        self.argument_for(call, func, receiver, callee, &forwarded.callback)
                    else {
                        continue;
                    };
                    let receivers = match &forwarded.receiver {
                        DispatchReceiver::Parameter(name) => {
                            let Some(recv) = self.argument_for(call, func, receiver, callee, name)
                            else {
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

    fn argument_for(
        &self,
        call: ExprId,
        func: FunctionLoc<'db>,
        receiver: Receiver,
        callee: ExprId,
        name: &Name,
    ) -> Option<ExprId> {
        let params = &crate::lower::function_signature(self.db, func).params;
        let offset = usize::from(
            receiver == Receiver::Bound
                && crate::callable::callable_takes_self(self.db, DeclRef::Source(func)),
        );
        if offset == 1 && params.first().map(|p| &p.name) == Some(name) {
            return self.receiver_expr(callee);
        }
        let plan = self.inference.call_plans.get(&call)?;
        plan.bindings.iter().find_map(|binding| match binding {
            ParamBinding::Provided { param_index, arg }
                if params.get(param_index + offset).map(|p| &p.name) == Some(name) =>
            {
                Some(*arg)
            }
            _ => None,
        })
    }

    fn instantiate_at(
        &self,
        effects: &Effects<'db>,
        call: ExprId,
        func: FunctionLoc<'db>,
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
                for arg in args {
                    out.join(&self.value(arg.expr, scope));
                }
            } else if let Some(default) = self.table.function(self.db, func).defaults.get(name) {
                out.join(default);
            }
        }
        out
    }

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

    fn dispatch(&self, node: BodyNode) -> Option<(ExprId, Effects<'db>)> {
        let non_primitive = |expr: &ExprId| {
            self.inference
                .type_of_expr
                .get(expr)
                .is_none_or(may_hold_callable)
        };
        let (at, methods): (ExprId, &[&str]) = match node {
            BodyNode::Stmt(stmt) => match &self.body.stmts[stmt] {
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

    fn has_non_primitive_key(&self, expr: ExprId) -> bool {
        matches!(
            self.inference.type_of_expr.get(&expr),
            Some(baml_type::Ty::Map { key, .. }) if may_hold_callable(key)
        )
    }

    fn lambda(&self, lambda: ExprId, scope: FileScopeId, out: &mut Effects<'db>) {
        let Expr::Lambda(def) = &self.body.exprs[lambda] else {
            return;
        };
        let Some(body) = def.body else { return };
        match self.index.lambda_scope(self.key(scope, lambda)) {
            Some(inner) => self.region(body, inner, out),
            None => {
                out.holes.insert(Hole::Indirect);
            }
        }
    }

    fn call(&self, call: ExprId, scope: FileScopeId, out: &mut Effects<'db>) {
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
            ) => match func {
                DeclRef::Source(func) => {
                    if is_runtime_compile(self.db, DeclRef::Source(*func)) {
                        out.holes.insert(Hole::Top);
                    }
                    let analysis = self.table.function(self.db, *func);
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
                DeclRef::External(_) => {
                    out.holes.insert(Hole::Top);
                    self.handed_as_called(callee, args, scope, out);
                }
            },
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
                self.handed_as_called(callee, args, scope, out);
            }
            Some(MemberResolution::Variant { .. }) => {}
            Some(
                MemberResolution::Field { .. } | MemberResolution::InterfaceVirtualField { .. },
            )
            | None => out.join(&self.value(callee, scope)),
        }
    }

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

    fn path_root_value(&self, expr: ExprId, scope: FileScopeId) -> Effects<'db> {
        if self.inference.global_roots.contains_key(&expr) {
            return Effects::hole(Hole::Indirect);
        }
        match self.path_binding(expr, scope) {
            Some(binding) => self.binding_value(binding),
            None => Effects::default(),
        }
    }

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
                    Some(MemberResolution::Free { func }) => out.join(&self.function_value(*func)),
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
            Expr::Call { callee, .. } | Expr::OptionalCall { callee, .. } => {
                out.join(&self.call_result(expr, self.peel(*callee), scope));
            }
            Expr::Literal(_) | Expr::Null | Expr::ByteStringLiteral(_) | Expr::Missing => {}
            _ => {
                out.holes.insert(Hole::Indirect);
            }
        }
        out
    }

    fn function_value(&self, func: FunctionRef<'db>) -> Effects<'db> {
        match func {
            DeclRef::Source(func) => self
                .table
                .function(self.db, func)
                .effects
                .clone()
                .without_params(),
            DeclRef::External(_) => Effects::hole(Hole::Top),
        }
    }

    fn call_result(&self, call: ExprId, callee: ExprId, scope: FileScopeId) -> Effects<'db> {
        match self.inference.callee_resolution(callee) {
            Some(
                MemberResolution::Free { func }
                | MemberResolution::Method {
                    callee: MethodCallee::Inherent(func) | MethodCallee::Concrete { func, .. },
                    ..
                },
            ) => match func {
                DeclRef::Source(func) => {
                    if is_runtime_compile(self.db, DeclRef::Source(*func))
                        || is_root_package(self.db, DeclRef::Source(*func))
                    {
                        return Effects::hole(Hole::Top);
                    }
                    if is_current_package(self.db, DeclRef::Source(*func)) {
                        return self.table.package(self.db, self.package);
                    }
                    let analysis = self.table.function(self.db, *func);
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
                DeclRef::External(_) => Effects::hole(Hole::Top),
            },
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
    let implementation = crate::impls::resolve_impl(db, &concrete, &goal)?;
    let (DeclRef::Source(func), _) = implementation.method_with_frame(db, &concrete, method)?
    else {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Callback {
    Arg(ExprId),
    Untraced,
}

fn bound_receiver(body: &ExprBody, callee: ExprId) -> Option<ExprId> {
    match &body.exprs[callee] {
        Expr::MemberAccess { base, .. } | Expr::OptionalMemberAccess { base, .. } => Some(*base),
        Expr::Path(parts) if parts.len() > 1 => Some(callee),
        _ => None,
    }
}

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

pub fn is_runtime_compile(db: &dyn baml_compiler2_hir::Db, func: FunctionRef<'_>) -> bool {
    let name = crate::callable::callable_display_name(db, func);
    let lang = baml_compiler2_hir::package::lang_roots(db);
    crate::callable::callable_owner_type(db, func).is_some_and(|owner| {
        matches!(name.as_str(), "compile" | "_finish")
            && owner.is_lang_root_type(lang, baml_base::LangPackage::Reflect, "Package")
    })
}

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

        assert_eq!(
            builtin_effect_tags(&db, find_fn(&db, stdlib_file, "std_sync")),
            Some(EffectTags::NONE),
        );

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

        assert_eq!(
            builtin_effect_tags(&db, find_fn(&db, user_file, "user_pure_sync")),
            Some(EffectTags::NONE),
        );
        assert_eq!(
            builtin_effect_tags(&db, find_fn(&db, user_file, "user_pure_gc_async")),
            Some(EffectTags::NONE.with(EffectTag::RustIo)),
        );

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
}
