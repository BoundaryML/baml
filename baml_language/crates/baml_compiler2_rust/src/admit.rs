//! Admission and reachability for Rust emission.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    sync::Arc,
};

use baml_base::SourceRoot;
use baml_compiler2_hir::{loc::DeclRef, package::world_files};
use baml_compiler2_mir::{
    BcuLookup, BcuModule, BcuResolver, FuncKey, InlineCallee, MirFunction, MirFunctionBody,
    MirFunctionKind, OptLevel, ResolvedFunc, lower_package,
};
use bex_vm_types::{FunctionKind, Program};

use crate::{
    analysis::{Analysis, Repr, Signature, capture_reprs, value_reprs},
    codegen::{Generator, ProgramContext},
    index::ProgramIndex,
    reach::{reachable, references},
    render::render_module,
};

/// Why a function stays bytecode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rejection {
    /// Outside the supported subset; execution stays in bytecode.
    Unsupported(String),
    /// A compiler invariant failed: a backend bug. It falls back to bytecode
    /// in release builds and panics in debug builds, so tests catch it.
    Invalid(String),
    /// Unreachable from the requested entry points.
    Unreached,
}

/// Record that `name` stays bytecode.
fn reject(rejected: &mut Vec<(String, Rejection)>, name: String, rejection: Rejection) {
    debug_assert!(
        !matches!(rejection, Rejection::Invalid(_)),
        "Rust backend bug in {name}: {rejection}"
    );
    rejected.push((name, rejection));
}

impl std::fmt::Display for Rejection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsupported(reason) => write!(f, "unsupported: {reason}"),
            Self::Invalid(reason) => write!(f, "invalid MIR: {reason}"),
            Self::Unreached => write!(f, "unreached from the entry points"),
        }
    }
}

/// One admitted function in the generated module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompiledFunction {
    /// Loader name, checked when binding the body to its program.
    pub name: String,
    /// Package-qualified name for reports, including closure bodies.
    pub display: String,
    /// The Rust symbol of the body (`bex_vm::compiled_rt::InlineBody`).
    pub symbol: String,
    /// Object index of that bytecode function in the program.
    pub object: usize,
    /// Its arity.
    pub arity: usize,
    /// Number of frame slots.
    pub slots: u32,
    /// Frame slot holding the active catch cause.
    pub cause_slot: Option<u32>,
    /// Whether the body must run with a VM frame rather than a frame record.
    pub framed: bool,
}

/// The generated Rust module for one program.
#[derive(Debug, Clone)]
pub struct RustModule {
    /// Rust source of the module.
    pub source: String,
    /// The functions it compiles, in emission order.
    pub functions: Vec<CompiledFunction>,
    /// Functions of any package it does not compile, with the reason.
    pub rejected: Vec<(String, Rejection)>,
}

/// Compile the reachable supported functions in the linked program.
///
/// `artifact_path` embeds that program, and `fingerprint` is its authenticated
/// digest from `baml_artifact::encode_with_digest`. Names and object indices
/// must come from the same build.
///
/// `entries` selects roots for reachability, along with top-level initializers
/// and non-stdlib methods that may be dispatched dynamically. `None` attempts
/// every function.
pub fn compile_program(
    db: &dyn baml_compiler2_mir::Db,
    root: SourceRoot,
    program: &Program,
    opt: OptLevel,
    artifact_path: &str,
    fingerprint: [u8; 32],
    entries: Option<&[usize]>,
) -> Result<RustModule, String> {
    crate::analysis::validate_builtin_metadata()?;
    let index = ProgramIndex::new(db, root, program);
    let mut lowered = lower_program(db, root, program, &index, opt, entries);
    if entries.is_some() {
        retain_reachable(&index, &mut lowered);
    }
    let (bodies, functions, builtins) = admission_fixpoint(
        db,
        &index,
        &lowered.modules,
        &mut lowered.units,
        &mut lowered.rejected,
    );

    let source = render_module(&bodies, &functions, &builtins, artifact_path, fingerprint);
    Ok(RustModule {
        source,
        functions,
        rejected: lowered.rejected,
    })
}

struct LoweredProgram {
    modules: HashMap<SourceRoot, Arc<BcuModule>>,
    units: BTreeMap<usize, Unit>,
    rejected: Vec<(String, Rejection)>,
    refs: HashMap<usize, BTreeSet<usize>>,
    seeds: BTreeSet<usize>,
}

fn lower_program(
    db: &dyn baml_compiler2_mir::Db,
    root: SourceRoot,
    program: &Program,
    index: &ProgramIndex,
    opt: OptLevel,
    entries: Option<&[usize]>,
) -> LoweredProgram {
    // Rendered names can collide across and within packages.
    let mut units: BTreeMap<usize, Unit> = BTreeMap::new();
    let mut rejected: Vec<(String, Rejection)> = Vec::new();
    // Rejected bodies still contribute edges to reachability.
    let mut refs: HashMap<usize, BTreeSet<usize>> = HashMap::new();
    let mut seeds: BTreeSet<usize> = entries.into_iter().flatten().copied().collect();

    let mut seen_roots: HashSet<SourceRoot> = HashSet::new();
    let mut source_roots: Vec<SourceRoot> = Vec::new();
    for &file in world_files(db, root) {
        let pkg_root = file.source_root(db);
        if seen_roots.insert(pkg_root) {
            source_roots.push(pkg_root);
        }
    }

    // Lower every source-backed package once so `BcuResolver` can be bound once
    // per package and shared across both the body pass and the `$init` pass.
    let mut modules: HashMap<SourceRoot, Arc<BcuModule>> = HashMap::new();
    let mut lowered_roots: Vec<SourceRoot> = Vec::new();
    for pkg_root in source_roots {
        match lower_package(db, pkg_root, opt) {
            Ok(module) => {
                modules.insert(pkg_root, Arc::clone(module));
                lowered_roots.push(pkg_root);
            }
            Err(error) => {
                reject(
                    &mut rejected,
                    pkg_root.path(db).display().to_string(),
                    Rejection::Invalid(format!("lowering failed: {error:?}")),
                );
            }
        }
    }

    let mut failed_bind: Vec<SourceRoot> = Vec::new();
    let mut resolvers: HashMap<SourceRoot, BcuResolver<'_, '_>> = HashMap::new();
    for &pkg_root in &lowered_roots {
        match BcuResolver::new(db, pkg_root, &modules[&pkg_root]) {
            Ok(resolver) => {
                resolvers.insert(pkg_root, resolver);
            }
            Err(error) => {
                reject(
                    &mut rejected,
                    pkg_root.path(db).display().to_string(),
                    Rejection::Invalid(format!("resolving BCU module failed: {error}")),
                );
                failed_bind.push(pkg_root);
            }
        }
    }

    let mut admission = Admission {
        opt,
        index,
        units: &mut units,
        rejected: &mut rejected,
    };

    for &pkg_root in &lowered_roots {
        let Some(resolver) = resolvers.get(&pkg_root) else {
            continue;
        };
        let module = &modules[&pkg_root];
        let package = index.package_of(pkg_root);

        for (func_id, local_func) in module.funcs.iter_locals() {
            let mir = &local_func.body;
            let callee = InlineCallee::Func(func_id);
            match &local_func.key {
                FuncKey::Free { .. }
                | FuncKey::Method { .. }
                | FuncKey::InterfaceDefault { .. }
                | FuncKey::ImplMethod { .. } => {
                    let MirFunctionKind::Bytecode(body) = &mir.kind else {
                        continue;
                    };
                    // Lambdas are admitted independently of their parent.
                    admission.admit_lambdas(resolver, &callee, body, &mir.lambdas, &[], package);
                    let Some(ResolvedFunc::Function(DeclRef::Source(function))) =
                        resolver.resolve_func(func_id)
                    else {
                        reject(
                            admission.rejected,
                            resolver.func_display_name(func_id),
                            Rejection::Invalid("local function did not resolve to source".into()),
                        );
                        continue;
                    };
                    let Some(object) = index.declared(db, function) else {
                        reject(
                            admission.rejected,
                            resolver.func_display_name(func_id),
                            Rejection::Invalid(
                                "no function of this identity in the program".into(),
                            ),
                        );
                        continue;
                    };
                    if entries.is_some() {
                        refs.insert(
                            object,
                            references(resolver, index, &callee, body, &mir.lambdas),
                        );
                    }
                    admission.admit_unit(
                        resolver,
                        callee,
                        object,
                        mir.arity,
                        body,
                        &mir.lambdas,
                        Vec::new(),
                        package,
                    );
                }
                FuncKey::GlobalInit(_) => {
                    let name = resolver.func_display_name(func_id);
                    let Some(ResolvedFunc::GlobalInit(DeclRef::Source(binding))) =
                        resolver.resolve_func(func_id)
                    else {
                        reject(
                            admission.rejected,
                            name,
                            Rejection::Invalid(
                                "local initializer did not resolve to source".into(),
                            ),
                        );
                        continue;
                    };
                    let Some(object) = index.let_helper(db, binding) else {
                        reject(
                            admission.rejected,
                            name,
                            Rejection::Invalid(
                                "no initializer of this identity in the program".into(),
                            ),
                        );
                        continue;
                    };
                    let MirFunctionKind::Bytecode(body) = &mir.kind else {
                        continue;
                    };
                    if entries.is_some() {
                        seeds.insert(object);
                        refs.insert(
                            object,
                            references(resolver, index, &callee, body, &mir.lambdas),
                        );
                    }
                    admission.admit_lambdas(resolver, &callee, body, &mir.lambdas, &[], package);
                    admission.admit_unit(
                        resolver,
                        callee,
                        object,
                        0,
                        body,
                        &mir.lambdas,
                        Vec::new(),
                        package,
                    );
                }
                FuncKey::PackageInit | FuncKey::TestInit => {
                    // PackageInit is handled in the sorted `$init` pass below; TestInit is not emitted here.
                }
            }
        }
    }

    // Each package's `$init`, which runs outside the selected entry points.
    let mut inits: Vec<(usize, SourceRoot, u32)> = index
        .packages()
        .filter_map(|(root, ordinal)| {
            let object = program.packages.get(ordinal as usize)?.init?;
            Some((object.raw(), root, ordinal))
        })
        .collect();
    inits.sort_unstable();
    for (object, package_root, ordinal) in inits {
        let Some(resolver) = resolvers.get(&package_root) else {
            continue;
        };
        let module = &modules[&package_root];
        let Some(init_func_id) = module.init_func else {
            reject(
                admission.rejected,
                index.display(object).to_owned(),
                Rejection::Invalid("a `$init` for a package without globals".into()),
            );
            continue;
        };
        let Some(local_func) = module.funcs.get_local(init_func_id) else {
            reject(
                admission.rejected,
                index.display(object).to_owned(),
                Rejection::Invalid("`$init` FuncId missing from BcuModule".into()),
            );
            continue;
        };
        let mir = &local_func.body;
        let MirFunctionKind::Bytecode(body) = &mir.kind else {
            continue;
        };
        let callee = InlineCallee::Func(init_func_id);
        if entries.is_some() {
            seeds.insert(object);
            refs.insert(
                object,
                references(resolver, index, &callee, body, &mir.lambdas),
            );
        }
        admission.admit_unit(
            resolver,
            callee,
            object,
            0,
            body,
            &mir.lambdas,
            Vec::new(),
            Some(ordinal),
        );
    }

    drop(resolvers);
    for pkg_root in failed_bind {
        modules.remove(&pkg_root);
    }

    LoweredProgram {
        modules,
        units,
        rejected,
        refs,
        seeds,
    }
}

fn retain_reachable(index: &ProgramIndex, lowered: &mut LoweredProgram) {
    let LoweredProgram {
        units,
        rejected,
        refs,
        seeds,
        ..
    } = lowered;
    seeds.extend(index.user_methods.iter().copied());
    let reached = reachable(std::mem::take(seeds), refs);
    units.retain(|object, _| {
        let keep = reached.contains(object);
        if !keep {
            reject(
                rejected,
                index.name(*object).to_owned(),
                Rejection::Unreached,
            );
        }
        keep
    });
}

fn admission_fixpoint(
    db: &dyn baml_compiler2_mir::Db,
    index: &ProgramIndex,
    modules: &HashMap<SourceRoot, Arc<BcuModule>>,
    units: &mut BTreeMap<usize, Unit>,
    rejected: &mut Vec<(String, Rejection)>,
) -> (String, Vec<CompiledFunction>, BTreeMap<String, usize>) {
    let resolvers: HashMap<SourceRoot, BcuResolver<'_, '_>> = modules
        .iter()
        .map(|(&pkg_root, module)| {
            let resolver = BcuResolver::new(db, pkg_root, module).unwrap_or_else(|err| {
                unreachable!(
                    "module for `{}` already bound in lower_program: {err}",
                    pkg_root.path(db).display()
                )
            });
            (pkg_root, resolver)
        })
        .collect();
    // Every failed round removes at least one unit.
    loop {
        let graph: BTreeMap<usize, BTreeSet<usize>> = units
            .iter()
            .map(|(&object, unit)| (object, unit.analysis.user_callees.clone()))
            .collect();
        let recursive = recursive_functions(&graph);
        for (&object, unit) in units.iter_mut() {
            unit.recursive = recursive.contains(&object);
        }
        // A body suspends if it polls at a loop, suspends directly, or calls a
        // body that does; callers root their live values around such calls.
        let mut pausing: BTreeSet<usize> = units
            .iter()
            .filter(|(_, unit)| unit.recursive || unit.analysis.pauses())
            .map(|(&object, _)| object)
            .collect();
        propagate_pausing(units, &mut pausing);
        // Bodies that keep VM-frame state: a trace hook prologue, type
        // bindings, or a pass-through span scope. A model invoke's return
        // charges model usage, which the VM-frame call paths do.
        let framed: BTreeSet<usize> = units
            .iter()
            .filter(|&(&object, unit)| {
                let info = index.info(object);
                // `$init` keeps its VM frame, as interpreted initialization does.
                matches!(info.identity, bex_vm_types::types::FunctionIdentity::Init)
                    || unit.analysis.hooked
                    || unit.analysis.binds_types
                    || info.trace_passthrough
                    || matches!(
                        info.body_meta,
                        Some(bex_vm_types::FunctionMeta::ModelInvoke)
                    )
            })
            .map(|(&object, _)| object)
            .collect();
        let signatures: HashMap<usize, Signature> = units
            .iter()
            .map(|(&object, unit)| (object, unit.analysis.signature(&unit.body)))
            .collect();
        let masks = mask_bits(units);
        let symbols: HashMap<usize, String> = units
            .keys()
            .map(|&object| (object, symbol_for(index.display(object), object)))
            .collect();
        let mut bodies = String::new();
        let mut functions = Vec::new();
        let mut builtins: BTreeMap<String, usize> = BTreeMap::new();
        let mut failed = Vec::new();
        for (&object, unit) in units.iter() {
            let program = ProgramContext {
                index,
                symbols: &symbols,
                pausing: &pausing,
                framed: &framed,
                signatures: &signatures,
                masks: &masks,
            };
            let lookup: &dyn BcuLookup<'_> = &resolvers[&unit.root];
            let mut generator = Generator::new(&program, lookup, &mut builtins, object, unit);
            match generator.function(&symbols[&object]) {
                Ok(code) => {
                    let Ok(slots) = u32::try_from(generator.slots) else {
                        failed.push((
                            object,
                            Rejection::Unsupported("compiled frame slot count exceeds u32".into()),
                        ));
                        continue;
                    };
                    bodies.push_str(&code);
                    functions.push(CompiledFunction {
                        name: index.name(object).to_owned(),
                        display: index.display(object).to_owned(),
                        symbol: symbols[&object].clone(),
                        object,
                        arity: index.info(object).arity,
                        slots,
                        cause_slot: generator
                            .cause_slot
                            .map(|slot| u32::try_from(slot).expect("bounded MIR slots")),
                        framed: framed.contains(&object),
                    });
                }
                Err(rejection) => failed.push((object, rejection)),
            }
        }
        if failed.is_empty() {
            break (bodies, functions, builtins);
        }
        for (object, rejection) in failed {
            units.remove(&object);
            reject(rejected, index.display(object).to_owned(), rejection);
        }
    }
}

struct Admission<'a> {
    opt: OptLevel,
    index: &'a ProgramIndex<'a>,
    units: &'a mut BTreeMap<usize, Unit>,
    rejected: &'a mut Vec<(String, Rejection)>,
}

impl Admission<'_> {
    #[allow(clippy::too_many_arguments)]
    fn admit_unit<'db>(
        &mut self,
        lookup: &(impl BcuLookup<'db> + ?Sized),
        callee: InlineCallee,
        object: usize,
        arity: usize,
        body: &MirFunctionBody,
        lambdas: &[MirFunction],
        captures: Vec<Repr>,
        package: Option<u32>,
    ) {
        let info = self.index.info(object);
        if !matches!(info.kind, FunctionKind::Bytecode) {
            return;
        }
        match Analysis::new(lookup, self.opt, self.index, arity, body, captures) {
            Ok(analysis) => {
                self.units.insert(
                    object,
                    Unit {
                        root: lookup.root(),
                        callee,
                        body: body.clone(),
                        lambdas: lambdas.to_vec(),
                        analysis,
                        package,
                        recursive: false,
                    },
                );
            }
            Err(rejection) => reject(
                self.rejected,
                self.index.display(object).to_owned(),
                rejection,
            ),
        }
    }

    /// Admit nested lambdas with their enclosing capture representations.
    fn admit_lambdas<'db>(
        &mut self,
        lookup: &(impl BcuLookup<'db> + ?Sized),
        parent_callee: &InlineCallee,
        parent_body: &MirFunctionBody,
        lambdas: &[MirFunction],
        captures: &[Repr],
        package: Option<u32>,
    ) {
        let values = value_reprs(parent_body);
        for (lambda_idx, lambda) in lambdas.iter().enumerate() {
            let MirFunctionKind::Bytecode(body) = &lambda.kind else {
                continue;
            };
            let Some((kind, ordinal)) = lambda.synthetic else {
                reject(
                    self.rejected,
                    format!("{parent_callee:?}[{lambda_idx}]"),
                    Rejection::Invalid("lambda missing synthetic identity metadata".into()),
                );
                continue;
            };
            let lambda_callee = InlineCallee::synthetic(parent_callee.clone(), kind, ordinal);
            let captures = capture_reprs(parent_body, lambda_idx, &values, captures);
            let Some(object) = self.index.lambda(lookup, &lambda_callee) else {
                reject(
                    self.rejected,
                    lookup.inline_callee_display_name(&lambda_callee),
                    Rejection::Invalid("no function of this identity in the program".into()),
                );
                continue;
            };
            self.admit_lambdas(
                lookup,
                &lambda_callee,
                body,
                &lambda.lambdas,
                &captures,
                package,
            );
            self.admit_unit(
                lookup,
                lambda_callee,
                object,
                lambda.arity,
                body,
                &lambda.lambdas,
                captures,
                package,
            );
        }
    }
}

/// Per compiled body, the locality-mask bits some compiled caller can set:
/// the least fixed point over direct calls, from entries the VM makes with
/// mask 0. Only pruning: the mask a call passes at run time decides.
fn mask_bits(units: &BTreeMap<usize, Unit>) -> HashMap<usize, u64> {
    let mut bits: HashMap<usize, u64> = HashMap::new();
    loop {
        let mut changed = false;
        for (caller, unit) in units {
            let have = bits.get(caller).copied().unwrap_or(0);
            for block in &unit.body.blocks {
                let Some(callee) = unit.analysis.user_callees_at.get(&block.id.0) else {
                    continue;
                };
                let Some(needs) = unit.analysis.escape.call_arg_needs(block.id) else {
                    continue;
                };
                let mut passed = 0;
                for (i, &needs) in needs
                    .iter()
                    .enumerate()
                    .take(baml_compiler2_mir::escape::MASKED_PARAMS)
                {
                    if needs != baml_compiler2_mir::escape::NEVER && needs & !have == 0 {
                        passed |= 1 << i;
                    }
                }
                let entry = bits.entry(*callee).or_default();
                if passed & !*entry != 0 {
                    *entry |= passed;
                    changed = true;
                }
            }
        }
        if !changed {
            return bits;
        }
    }
}

/// Object indices disambiguate functions whose display names collide.
fn symbol_for(name: &str, object: usize) -> String {
    let symbol: String = name
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect();
    format!("{symbol}_{object}")
}

pub(crate) struct Unit {
    pub(crate) root: SourceRoot,
    pub(crate) callee: InlineCallee,
    pub(crate) recursive: bool,
    pub(crate) body: MirFunctionBody,
    pub(crate) lambdas: Vec<MirFunction>,
    pub(crate) analysis: Analysis,
    /// Ordinal of the package that owns the function.
    pub(crate) package: Option<u32>,
}

/// Functions in a call cycle, including a one-function cycle.
fn recursive_functions(graph: &BTreeMap<usize, BTreeSet<usize>>) -> BTreeSet<usize> {
    let mut reverse: BTreeMap<usize, Vec<usize>> =
        graph.keys().map(|&object| (object, Vec::new())).collect();
    for (&caller, callees) in graph {
        for callee in callees {
            if let Some(callers) = reverse.get_mut(callee) {
                callers.push(caller);
            }
        }
    }
    let mut seen = BTreeSet::new();
    let mut order = Vec::new();
    for &root in graph.keys() {
        if !seen.insert(root) {
            continue;
        }
        let mut stack = vec![(root, graph[&root].iter())];
        while let Some((object, callees)) = stack.last_mut() {
            if let Some(&callee) = callees.next() {
                if graph.contains_key(&callee) && seen.insert(callee) {
                    stack.push((callee, graph[&callee].iter()));
                }
            } else {
                order.push(*object);
                stack.pop();
            }
        }
    }
    seen.clear();
    let mut recursive = BTreeSet::new();
    for &root in order.iter().rev() {
        if !seen.insert(root) {
            continue;
        }
        let mut component = Vec::new();
        let mut stack = vec![root];
        while let Some(object) = stack.pop() {
            component.push(object);
            for &caller in &reverse[&object] {
                if seen.insert(caller) {
                    stack.push(caller);
                }
            }
        }
        if component.len() > 1 || graph[&root].contains(&root) {
            recursive.extend(component);
        }
    }
    recursive
}

/// Propagate a call effect until the set stops growing.
fn propagate_pausing(units: &BTreeMap<usize, Unit>, set: &mut BTreeSet<usize>) {
    loop {
        let grown: Vec<usize> = units
            .iter()
            .filter(|(object, unit)| {
                !set.contains(*object)
                    && unit
                        .analysis
                        .user_callees
                        .iter()
                        .any(|&callee| !units.contains_key(&callee) || set.contains(&callee))
            })
            .map(|(&object, _)| object)
            .collect();
        if grown.is_empty() {
            return;
        }
        set.extend(grown);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recursive_components_exclude_callers_and_callees() {
        let graph = BTreeMap::from([
            (0, BTreeSet::from([1])),
            (1, BTreeSet::from([2])),
            (2, BTreeSet::from([1, 3])),
            (3, BTreeSet::new()),
            (4, BTreeSet::from([4])),
            (5, BTreeSet::from([6])),
        ]);
        assert_eq!(recursive_functions(&graph), BTreeSet::from([1, 2, 4]));
    }

    #[test]
    fn symbols_are_identifiers() {
        for (name, object, expected) in [
            ("user.Add", 3, "user_Add_3"),
            ("user.<lambda(f, 0)>", 7, "user__lambda_f__0___7"),
            ("pkg.ns.Class.m", 0, "pkg_ns_Class_m_0"),
            (
                "user.<(user.A as baml.Show)>.show",
                12,
                "user___user_A_as_baml_Show___show_12",
            ),
        ] {
            assert_eq!(symbol_for(name, object), expected);
        }
    }
}
