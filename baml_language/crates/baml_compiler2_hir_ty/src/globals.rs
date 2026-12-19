use std::collections::{BTreeSet, VecDeque};

use baml_base::{Name, SourceFile, SourceRoot};
use baml_compiler2_ast::ExprId;
use baml_compiler2_hir::{
    body::BodyOwnerId,
    item_data::{file_lets, let_data},
    loc::{FunctionLoc, LetLoc},
};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::infer::InferenceResult;

pub fn global_value_type(
    db: &dyn baml_compiler2_hir::Db,
    binding: LetLoc<'_>,
) -> Option<baml_type::Ty> {
    if let Some(declared) = crate::lower::let_declared_type(db, binding) {
        return Some(declared.clone());
    }
    let body = baml_compiler2_hir::body::let_body(db, binding);
    let baml_compiler2_hir::body::LetBody::Expr(body) = body.as_ref() else {
        return None;
    };
    let inference = crate::infer::infer_body(db, BodyOwnerId::Let(binding));
    let root_ty = inference.type_of_expr.get(&body.root_expr?)?;
    Some(root_ty.clone().widen_fresh())
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InitRefs<'db> {
    pub globals: Vec<(ExprId, LetLoc<'db>)>,
    pub functions: Vec<(ExprId, FunctionLoc<'db>)>,
}

#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for InitRefs<'_> {}

fn body_init_refs<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    owner: BodyOwnerId<'db>,
    package: SourceRoot,
    out: &mut InitRefs<'db>,
) {
    let inference: &InferenceResult<'db> = crate::infer::infer_body(db, owner);
    let same_package =
        |file: SourceFile| baml_compiler2_hir::file_package::file_package(db, file).root == package;
    for (&expr, root) in &inference.global_roots {
        if let baml_compiler2_hir::loc::DeclRef::Source(binding) = root.binding
            && same_package(binding.file(db))
        {
            out.globals.push((expr, binding));
        }
    }
    let mut push_function = |expr: ExprId, resolution: &crate::infer::MemberResolution<'db>| {
        if let Some(function) = crate::init_io::resolved_function(resolution)
            && same_package(function.file(db))
        {
            out.functions.push((expr, function));
        }
    };
    for (&expr, resolution) in &inference.member_resolutions {
        push_function(expr, resolution);
    }
    for (&expr, path) in &inference.path_resolutions {
        for segment in &path.segments {
            if let Some(resolution) = &segment.resolution {
                push_function(expr, resolution);
            }
        }
    }
}

fn finish_refs(mut refs: InitRefs<'_>) -> InitRefs<'_> {
    refs.globals.sort_by_key(|(expr, _)| *expr);
    let mut seen = FxHashSet::default();
    refs.globals.retain(|(_, global)| seen.insert(*global));
    refs.functions.sort_by_key(|(expr, _)| *expr);
    let mut seen = FxHashSet::default();
    refs.functions
        .retain(|(_, function)| seen.insert(*function));
    refs
}

#[salsa::tracked(returns(ref))]
pub fn let_init_refs<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: LetLoc<'db>,
) -> InitRefs<'db> {
    let package = baml_compiler2_hir::file_package::file_package(db, binding.file(db)).root;
    let mut refs = InitRefs::default();
    body_init_refs(db, BodyOwnerId::Let(binding), package, &mut refs);
    finish_refs(refs)
}

#[salsa::tracked(returns(ref))]
pub fn function_init_refs<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    function: FunctionLoc<'db>,
) -> InitRefs<'db> {
    let package = baml_compiler2_hir::file_package::file_package(db, function.file(db)).root;
    let mut refs = InitRefs::default();
    body_init_refs(db, BodyOwnerId::Function(function), package, &mut refs);
    let has_defaults = baml_compiler2_hir::signature::function_parameter_defaults(db, function)
        .params
        .iter()
        .any(Option::is_some);
    if has_defaults {
        body_init_refs(
            db,
            BodyOwnerId::ParameterDefaults(function),
            package,
            &mut refs,
        );
    }
    finish_refs(refs)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalDep<'db> {
    pub global: LetLoc<'db>,
    pub anchor: ExprId,
    pub via: Vec<FunctionLoc<'db>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GlobalDeps<'db>(pub Vec<GlobalDep<'db>>);

#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for GlobalDeps<'_> {}

#[salsa::tracked(returns(ref))]
pub fn global_init_deps<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: LetLoc<'db>,
) -> GlobalDeps<'db> {
    if let_data(db, binding).origin == baml_compiler2_ast::LetOrigin::TestFile {
        return GlobalDeps(Vec::new());
    }
    let refs = let_init_refs(db, binding);
    let mut deps = Vec::new();
    let mut seen_globals = FxHashSet::default();
    for &(anchor, global) in &refs.globals {
        if seen_globals.insert(global) {
            deps.push(GlobalDep {
                global,
                anchor,
                via: Vec::new(),
            });
        }
    }
    let mut visited = FxHashSet::default();
    let mut queue = VecDeque::new();
    for &(anchor, function) in &refs.functions {
        if visited.insert(function) {
            queue.push_back((function, anchor, vec![function]));
        }
    }
    while let Some((function, anchor, via)) = queue.pop_front() {
        let refs = function_init_refs(db, function);
        for &(_, global) in &refs.globals {
            if seen_globals.insert(global) {
                deps.push(GlobalDep {
                    global,
                    anchor,
                    via: via.clone(),
                });
            }
        }
        for &(_, callee) in &refs.functions {
            if visited.insert(callee) {
                let mut path = via.clone();
                path.push(callee);
                queue.push_back((callee, anchor, path));
            }
        }
    }
    GlobalDeps(deps)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalCycle<'db> {
    pub global: LetLoc<'db>,
    pub anchor: ExprId,
    pub chain: Vec<Name>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GlobalInitPlan<'db> {
    pub order: Vec<LetLoc<'db>>,
    pub cycles: Vec<GlobalCycle<'db>>,
}

#[allow(unsafe_code)]
unsafe impl salsa::SalsaValue for GlobalInitPlan<'_> {}

#[salsa::tracked(returns(ref))]
pub fn package_global_init_plan<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    root: SourceRoot,
) -> GlobalInitPlan<'db> {
    let lets: Vec<LetLoc<'db>> = root
        .files(db)
        .iter()
        .flat_map(|&file| file_lets(db, file).iter().copied())
        .collect();
    plan_global_init(db, &lets)
}

fn source_key<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: LetLoc<'db>,
) -> (&'db baml_base::SourcePath, u32) {
    let span = baml_compiler2_hir::item_data::let_source_map(db, binding).span;
    (binding.file(db).path(db), u32::from(span.start()))
}

pub fn plan_global_init<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    lets: &[LetLoc<'db>],
) -> GlobalInitPlan<'db> {
    let mut sorted: Vec<LetLoc<'db>> = lets.to_vec();
    sorted.sort_by_cached_key(|&binding| source_key(db, binding));
    sorted.dedup();
    let index: FxHashMap<LetLoc<'db>, usize> = sorted
        .iter()
        .enumerate()
        .map(|(position, &binding)| (binding, position))
        .collect();
    let edges: Vec<Vec<usize>> = sorted
        .iter()
        .map(|&binding| {
            global_init_deps(db, binding)
                .0
                .iter()
                .filter_map(|dep| index.get(&dep.global).copied())
                .collect()
        })
        .collect();

    let components = strongly_connected_components(&edges);
    let mut component_of = vec![0usize; sorted.len()];
    for (component, members) in components.iter().enumerate() {
        for &member in members {
            component_of[member] = component;
        }
    }

    let mut needs = vec![FxHashSet::default(); components.len()];
    let mut needed_by = vec![Vec::new(); components.len()];
    for (from, targets) in edges.iter().enumerate() {
        for &to in targets {
            let (from_c, to_c) = (component_of[from], component_of[to]);
            if from_c != to_c && needs[from_c].insert(to_c) {
                needed_by[to_c].push(from_c);
            }
        }
    }
    let first_member = |component: usize| components[component][0];
    let mut ready: BTreeSet<(usize, usize)> = (0..components.len())
        .filter(|&component| needs[component].is_empty())
        .map(|component| (first_member(component), component))
        .collect();
    let mut order = Vec::with_capacity(sorted.len());
    let mut cycles = Vec::new();
    while let Some((_, component)) = ready.pop_first() {
        let members = &components[component];
        let cyclic = members.len() > 1 || edges[members[0]].contains(&members[0]);
        if cyclic {
            cycles.push(describe_cycle(db, &sorted, &index, members));
        }
        order.extend(members.iter().map(|&member| sorted[member]));
        for &dependent in &needed_by[component] {
            needs[dependent].remove(&component);
            if needs[dependent].is_empty() {
                ready.insert((first_member(dependent), dependent));
            }
        }
    }
    debug_assert_eq!(order.len(), sorted.len(), "the condensation is acyclic");
    GlobalInitPlan { order, cycles }
}

pub fn strongly_connected_components(edges: &[Vec<usize>]) -> Vec<Vec<usize>> {
    let n = edges.len();
    let mut index_of = vec![usize::MAX; n];
    let mut lowlink = vec![0usize; n];
    let mut on_stack = vec![false; n];
    let mut stack = Vec::new();
    let mut components = Vec::new();
    let mut next_index = 0usize;
    for start in 0..n {
        if index_of[start] != usize::MAX {
            continue;
        }
        let mut work = vec![(start, 0usize)];
        index_of[start] = next_index;
        lowlink[start] = next_index;
        next_index += 1;
        stack.push(start);
        on_stack[start] = true;
        while let Some(&mut (node, ref mut edge)) = work.last_mut() {
            if let Some(&target) = edges[node].get(*edge) {
                *edge += 1;
                if index_of[target] == usize::MAX {
                    index_of[target] = next_index;
                    lowlink[target] = next_index;
                    next_index += 1;
                    stack.push(target);
                    on_stack[target] = true;
                    work.push((target, 0));
                } else if on_stack[target] {
                    lowlink[node] = lowlink[node].min(index_of[target]);
                }
                continue;
            }
            work.pop();
            if let Some(&(parent, _)) = work.last() {
                lowlink[parent] = lowlink[parent].min(lowlink[node]);
            }
            if lowlink[node] == index_of[node] {
                let mut members = Vec::new();
                while let Some(member) = stack.pop() {
                    on_stack[member] = false;
                    members.push(member);
                    if member == node {
                        break;
                    }
                }
                members.sort_unstable();
                components.push(members);
            }
        }
    }
    components
}

fn describe_cycle<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    sorted: &[LetLoc<'db>],
    index: &FxHashMap<LetLoc<'db>, usize>,
    members: &[usize],
) -> GlobalCycle<'db> {
    let in_component: FxHashSet<usize> = members.iter().copied().collect();
    let start = members[0];
    let mut parent: FxHashMap<usize, (usize, GlobalDep<'db>)> = FxHashMap::default();
    let mut queue = VecDeque::from([start]);
    let mut closing: Option<(usize, GlobalDep<'db>)> = None;
    'search: while let Some(node) = queue.pop_front() {
        for dep in &global_init_deps(db, sorted[node]).0 {
            let Some(&target) = index.get(&dep.global) else {
                continue;
            };
            if !in_component.contains(&target) {
                continue;
            }
            if target == start {
                closing = Some((node, dep.clone()));
                break 'search;
            }
            if target != start && !parent.contains_key(&target) {
                parent.insert(target, (node, dep.clone()));
                queue.push_back(target);
            }
        }
    }
    let (last, closing_dep) =
        closing.unwrap_or_else(|| unreachable!("a cyclic component reaches its first member"));
    let mut hops = vec![(last, closing_dep)];
    let mut node = last;
    while node != start {
        let (previous, dep) = parent[&node].clone();
        hops.push((previous, dep));
        node = previous;
    }
    hops.reverse();
    let anchor = hops[0].1.anchor;
    let mut chain = vec![let_data(db, sorted[start]).name.clone()];
    for (_, dep) in &hops {
        chain.extend(
            dep.via
                .iter()
                .map(|&function| function_display_name(db, function)),
        );
        chain.push(let_data(db, dep.global).name.clone());
    }
    GlobalCycle {
        global: sorted[start],
        anchor,
        chain,
    }
}

fn function_display_name(db: &dyn baml_compiler2_hir::Db, function: FunctionLoc<'_>) -> Name {
    let name = baml_compiler2_hir::item_data::function_data(db, function)
        .name
        .clone();
    match baml_compiler2_hir::item_data::method_owner(db, function) {
        Some(baml_compiler2_hir::item_data::MethodOwner::Class(class)) => Name::new(format!(
            "{}.{name}",
            baml_compiler2_hir::item_data::class_data(db, class).name
        )),
        Some(baml_compiler2_hir::item_data::MethodOwner::Interface(interface)) => {
            Name::new(format!(
                "{}.{name}",
                baml_compiler2_hir::item_data::interface_data(db, interface).name
            ))
        }
        _ => name,
    }
}

pub fn let_init_cycle_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: LetLoc<'db>,
) -> Vec<(text_size::TextRange, crate::diagnostics::TirTypeError)> {
    let package = baml_compiler2_hir::file_package::file_package(db, binding.file(db)).root;
    let plan = package_global_init_plan(db, package);
    let Some(cycle) = plan.cycles.iter().find(|cycle| cycle.global == binding) else {
        return Vec::new();
    };
    let span = baml_compiler2_hir::body::body_source_map(db, BodyOwnerId::Let(binding))
        .map(|source_map| source_map.expr_span(cycle.anchor))
        .unwrap_or_else(|| baml_compiler2_hir::item_data::let_source_map(db, binding).name_span);
    vec![(
        span,
        crate::diagnostics::TirTypeError::GlobalInitializationCycle {
            chain: cycle.chain.clone(),
        },
    )]
}

pub fn let_init_throw_diagnostics<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    binding: LetLoc<'db>,
) -> Vec<(text_size::TextRange, crate::diagnostics::TirTypeError)> {
    let data = let_data(db, binding);
    if data.origin != baml_compiler2_ast::LetOrigin::Source {
        return Vec::new();
    }
    let inference = crate::infer::infer_body(db, BodyOwnerId::Let(binding));
    if matches!(inference.throws, baml_type::Ty::Never)
        || baml_type::contains_ty_where(&inference.throws, &|ty| matches!(ty, baml_type::Ty::Error))
    {
        return Vec::new();
    }
    vec![(
        baml_compiler2_hir::item_data::let_source_map(db, binding).name_span,
        crate::diagnostics::TirTypeError::InitThrowNotHandled {
            declaration: data.name.clone(),
            thrown: inference.throws.clone(),
        },
    )]
}
