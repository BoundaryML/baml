//! Test priorities: how likely each test is to be affected by a change, read
//! from the call graph, so `baml test --since` starts the most likely affected
//! tests first and `--fail-fast` knows which failures are related.
//!
//! - Reach: personalized `PageRank` over the package's dependency graph, the
//!   one test selection uses (`baml_test_impact`), so prioritization and
//!   selection agree on what a test reaches, through values as well as calls
//!   (`c` reaches `b` when `c` calls `a()[0]()` and `a` returns `[b]`). A
//!   walker starts on what a test links to, follows a link with probability
//!   `ALPHA`, chosen among the current declaration's links in proportion to
//!   their weight (a call outweighs a mentioned type), and otherwise (or
//!   at a declaration that links to nothing) jumps back to the test's
//!   targets. `r_t(f)` is its stationary distribution, so reach decays with
//!   distance and is diluted by dispatchers. Only the package's own
//!   declarations are nodes; the standard library and dependencies are left
//!   out.
//! - Groups: tests that link to exactly the same declarations share one reach
//!   computation.
//! - Priority: 1 for a new or edited test, otherwise its strongest reach to an
//!   edited declaration (see [`test_priorities`]).

use std::collections::{BTreeMap, HashMap, HashSet};

use baml_base::{Name, SourceFile, line_index::LineIndex};
use baml_compiler2_ast::{BodyNode, Expr, ExprBody, ExprId, Literal};
use baml_compiler2_hir::{
    body::{FunctionBody, function_body, function_body_source_map},
    item_data::{file_functions, function_data},
};
use baml_test_impact::{EdgeKind, ImpactGraph};
use baml_type::{DeclName, Ty};
use text_size::TextRange;

/// Probability the walker follows a call rather than jumping back.
const ALPHA: f64 = 0.85;
/// Power-iteration rounds. `ALPHA^50` is under 0.0003.
const ITERATIONS: usize = 50;

/// One `test` block, found in its file's `$init_test` registrar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TestBlock {
    /// The registration declaration, independent of runtime name numbering.
    pub site: Option<String>,
    /// Enclosing testset names, then the test's own name, numbered as the
    /// runtime numbers repeated names (`name`, `name#2`, …). A name that is
    /// not a string literal reads [`COMPUTED_NAME`].
    pub path: Vec<String>,
    /// The test's owner, which prefixes its runtime id: `root`, or
    /// `root.<namespace>` for a file under `<namespace>/`. Empty when the
    /// registrar does not name one.
    pub owner: String,
    /// The registered `Expr::Lambda`.
    pub lambda: ExprId,
    /// That lambda's body.
    pub body: ExprId,
}

/// How many registered ids count as duplicates of each id: tests, then
/// testsets, as a `testing.TestCollector` keeps them.
pub type NameCounts = [HashMap<String, usize>; 2];

/// The path segment of a test or testset whose name is computed at run
/// time. The runtime reads `parent::*` for a leaf it finds no entry for.
pub const COMPUTED_NAME: &str = "*";

/// The `test` blocks registered in `body`, the body of a file's synthesized
/// `$init_test` function, in source order. Testsets are walked, not listed.
/// `counts` numbers repeated ids across the files of a run, in registration
/// order, as `testing._claim_test_name` does: tests in `counts[0]`, testsets
/// in `counts[1]` (a test and a testset may share a name).
pub fn test_blocks(body: &ExprBody, counts: &mut NameCounts) -> Vec<TestBlock> {
    let mut out = Vec::new();
    if let Some(root) = body.root_expr {
        registrations(body, root, "", None, &mut Vec::new(), counts, &mut out);
    }
    out
}

/// The id a registration of `full_name` takes, counting it: `name`, then
/// `name#2`, `name#3`, …. An id counts toward itself and toward its prefix
/// before every `#`, so an explicit `name#x` is a duplicate of `name`. Mirrors
/// `testing._claim_test_name`.
fn claim_test_name(counts: &mut HashMap<String, usize>, full_name: &str) -> String {
    let count = counts.get(full_name).copied().unwrap_or(0);
    let final_name = if count > 0 {
        format!("{full_name}#{}", count + 1)
    } else {
        full_name.to_owned()
    };
    let mut parts = final_name.split('#');
    let mut counted = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        *counts.entry(counted.clone()).or_default() += 1;
        counted.push('#');
        counted.push_str(part);
    }
    *counts.entry(counted).or_default() += 1;
    final_name
}

/// Walk the registration calls reachable from `root`, descending into each
/// testset's collector lambda.
fn registrations(
    body: &ExprBody,
    root: ExprId,
    owner: &str,
    parent_site: Option<&str>,
    prefix: &mut Vec<String>,
    counts: &mut NameCounts,
    out: &mut Vec<TestBlock>,
) {
    for node in body.reachable_excluding_lambdas(root) {
        let BodyNode::Expr(id) = node else { continue };
        let Expr::Call { callee, args, .. } = &body.exprs[id] else {
            continue;
        };
        let method = match &body.exprs[*callee] {
            Expr::Path(path) => path.segments().last(),
            Expr::MemberAccess { member, .. } => Some(member),
            _ => None,
        };
        let Some(method) = method.map(Name::as_str) else {
            continue;
        };
        let is_set = matches!(
            method,
            "register_test_set" | "_register_test_set" | "register_test_set_at"
        );
        if !is_set
            && !matches!(
                method,
                "register_test" | "_register_test" | "register_test_at"
            )
        {
            continue;
        }
        // `(owner?, name, lambda, runner)`: the name is the argument before
        // the lambda.
        let Some(at) = args
            .iter()
            .position(|arg| matches!(body.exprs[arg.expr], Expr::Lambda(_)))
        else {
            continue;
        };
        let Expr::Lambda(lambda) = &body.exprs[args[at].expr] else {
            continue;
        };
        let Some(lambda_body) = lambda.body else {
            continue;
        };
        let site = if method.ends_with("_at") {
            args.last().and_then(|arg| match &body.exprs[arg.expr] {
                Expr::Literal(Literal::String(site)) => Some(site.clone()),
                _ => None,
            })
        } else {
            parent_site
                .zip(args.get(at + 2))
                .and_then(|(base, arg)| match &body.exprs[arg.expr] {
                    Expr::Literal(Literal::Int(offset)) => Some(format!("{base}@{offset}")),
                    _ => None,
                })
        };
        // A top-level registration names its owner first: `(owner, name, …)`.
        let owner = match (at, args.first()) {
            (2, Some(arg)) => match &body.exprs[arg.expr] {
                Expr::Literal(Literal::String(owner)) => owner.as_str(),
                _ => owner,
            },
            _ => owner,
        };
        let literal = at
            .checked_sub(1)
            .and_then(|i| match &body.exprs[args[i].expr] {
                Expr::Literal(Literal::String(name)) => Some(name.clone()),
                _ => None,
            });
        let name = match literal {
            Some(name) => {
                let mut full = if owner.is_empty() {
                    String::new()
                } else {
                    format!("{owner}::")
                };
                for segment in prefix.iter() {
                    full.push_str(segment);
                    full.push_str("::");
                }
                let parent_len = full.len();
                full.push_str(&name);
                claim_test_name(&mut counts[usize::from(is_set)], &full)[parent_len..].to_owned()
            }
            None => COMPUTED_NAME.to_owned(),
        };
        prefix.push(name);
        if is_set {
            registrations(
                body,
                lambda_body,
                owner,
                site.as_deref(),
                prefix,
                counts,
                out,
            );
        } else {
            out.push(TestBlock {
                site,
                path: prefix.clone(),
                owner: owner.to_owned(),
                lambda: args[at].expr,
                body: lambda_body,
            });
        }
        prefix.pop();
    }
}

/// Each test's priority for a change, by leaf id (its owner, then its path,
/// joined with `::`, as the runtime names it), in registration order.
///
/// A test whose own lines changed, or that is new, gets 1. Otherwise its
/// priority is its strongest reach to an edited function: a function with a
/// changed line. 0 when it reaches none. `old_text` gives a file's text at the
/// base revision, `None` when the file did not exist there.
pub fn test_priorities(
    db: &dyn baml_compiler2_hir::Db,
    files: &[SourceFile],
    old_text: &dyn Fn(SourceFile) -> Option<String>,
) -> Vec<(String, f64)> {
    let graph = Graph::new(db, files);
    let tests = collect_tests(db, files, &graph);

    // `None`: the whole file is new.
    let changed: HashMap<SourceFile, Option<HashSet<u32>>> = files
        .iter()
        .map(|&file| {
            let lines = old_text(file).map(|old| changed_lines(&old, file.text(db)));
            (file, lines)
        })
        .collect();
    // One line index per file with changed lines.
    let indexes: HashMap<SourceFile, LineIndex> = changed
        .iter()
        .filter(|(_, lines)| lines.as_ref().is_some_and(|lines| !lines.is_empty()))
        .map(|(&file, _)| (file, LineIndex::new(file.text(db))))
        .collect();
    let touched = |file: SourceFile, span: TextRange| -> bool {
        match changed.get(&file) {
            Some(Some(lines)) => {
                let Some(index) = indexes.get(&file) else {
                    return false;
                };
                let first = index.line(span.start().into());
                let last = index.line(u32::from(span.end()).saturating_sub(1));
                (first..=last).any(|line| lines.contains(&line))
            }
            Some(None) => true,
            None => false,
        }
    };
    let edited: Vec<bool> = graph
        .nodes
        .iter()
        .map(|n| {
            touched(
                n.file,
                TextRange::new(n.span.start.into(), n.span.end.into()),
            )
        })
        .collect();
    // A group's priority is its reach at an edited function, and reach only
    // spreads along calls: a group none of whose targets leads to an edit
    // has priority 0 without iterating.
    let leads_to_edit = graph.reaching(&edited);
    let (groups, group_of_test) = group(&tests, &graph, &|targets: &[usize]| {
        targets.iter().any(|&target| leads_to_edit[target])
    });

    let mut out: Vec<(String, f64)> = Vec::new();
    // Tests with computed names share their `parent::*` entry: keep the
    // strongest, at its first position.
    let mut at: HashMap<String, usize> = HashMap::new();
    let each = tests.iter().zip(&group_of_test).map(|(test, &g)| {
        let priority = if touched(test.file, test.span) {
            1.0
        } else {
            groups[g]
                .reach
                .iter()
                .filter(|&&(f, _)| edited[f])
                .map(|&(_, r)| r)
                .fold(0.0, f64::max)
        };
        let id = test.path.join("::");
        let id = if test.owner.is_empty() {
            id
        } else {
            format!("{}::{id}", test.owner)
        };
        (id, priority, test.site.as_deref())
    });
    let mut containers: BTreeMap<String, f64> = BTreeMap::new();
    for (id, priority, site) in each {
        match at.get(&id) {
            Some(&i) => out[i].1 = out[i].1.max(priority),
            None => {
                at.insert(id.clone(), out.len());
                out.push((id, priority));
            }
        }
        if let Some(site) = site {
            out.push((format!("@site:{site}"), priority));
            let mut ancestor = site;
            while let Some((parent, offset)) = ancestor.rsplit_once('@') {
                if !offset.bytes().all(|byte| byte.is_ascii_digit()) {
                    break;
                }
                containers
                    .entry(format!("@set:{parent}"))
                    .and_modify(|p| *p = p.max(priority))
                    .or_insert(priority);
                ancestor = parent;
            }
        }
    }
    out.extend(containers);
    out
}

/// The zero-based lines of `new` that differ from `old`: each changed or
/// inserted line, and the lines on either side of a deletion.
fn changed_lines(old: &str, new: &str) -> HashSet<u32> {
    let mut lines = HashSet::new();
    for op in similar::TextDiff::from_lines(old, new).ops() {
        let (tag, _, range) = op.as_tag_tuple();
        match tag {
            similar::DiffTag::Equal => {}
            similar::DiffTag::Delete => {
                lines.insert(crate::count(range.start));
                lines.insert(crate::count(range.start.saturating_sub(1)));
            }
            similar::DiffTag::Insert | similar::DiffTag::Replace => {
                lines.extend(range.map(crate::count));
            }
        }
    }
    lines
}

/// Tests grouped by target set, each group's reach computed once, and the
/// group of each test.
fn group(
    tests: &[Test],
    graph: &Graph,
    needs_reach: &(dyn Fn(&[usize]) -> bool + Sync),
) -> (Vec<Group>, Vec<usize>) {
    use rayon::prelude::*;

    let mut group_of_targets: HashMap<&[usize], usize> = HashMap::new();
    let mut groups: Vec<Group> = Vec::new();
    let mut targets: Vec<&[usize]> = Vec::new();
    let mut group_of_test = Vec::with_capacity(tests.len());
    for test in tests {
        let g = *group_of_targets
            .entry(test.targets.as_slice())
            .or_insert_with(|| {
                targets.push(test.targets.as_slice());
                groups.push(Group { reach: Vec::new() });
                groups.len() - 1
            });
        group_of_test.push(g);
    }
    // Each group's reach is its own computation, so they run in parallel
    // with the same results.
    let reaches: Vec<Vec<(usize, f64)>> = targets
        .par_iter()
        .map(|targets| {
            if needs_reach(targets) {
                graph.reach(targets)
            } else {
                Vec::new()
            }
        })
        .collect();
    for (group, reach) in groups.iter_mut().zip(reaches) {
        group.reach = reach;
    }
    (groups, group_of_test)
}

struct Group {
    /// Sparse `r(f)`, nonzero entries only.
    reach: Vec<(usize, f64)>,
}

struct Test {
    site: Option<String>,
    file: SourceFile,
    path: Vec<String>,
    owner: String,
    span: TextRange,
    /// Sorted graph indices of the declarations the test links to.
    targets: Vec<usize>,
}

fn collect_tests(
    db: &dyn baml_compiler2_hir::Db,
    files: &[SourceFile],
    graph: &Graph,
) -> Vec<Test> {
    let mut tests = Vec::new();
    let mut counts = NameCounts::default();
    for &file in files {
        for &function in file_functions(db, file) {
            if !baml_compiler2_ast::is_init_test_function(&function_data(db, function).name) {
                continue;
            }
            let FunctionBody::Expr(body) = &*function_body(db, function) else {
                continue;
            };
            let spans = function_body_source_map(db, function);
            let Some(spans) = spans else { continue };
            let mut blocks: Vec<_> = test_blocks(body, &mut counts)
                .into_iter()
                .map(|block| (spans.expr_span(block.lambda), block))
                .collect();
            blocks.sort_by_key(|(span, _)| span.start());
            let inference = baml_compiler2_hir_ty::infer::infer_body(
                db,
                baml_compiler2_hir::body::BodyOwnerId::Function(function),
            );
            let mut by_leaf: HashMap<ExprId, HashSet<usize>> = HashMap::new();
            let mut shared: HashMap<usize, HashSet<usize>> = HashMap::new();
            let mut leaf_targets: HashMap<usize, HashSet<usize>> = HashMap::new();
            let mut place = |span: TextRange, target| {
                let Some(parent) = graph.node_at(file, span) else {
                    return;
                };
                let before =
                    blocks.partition_point(|(leaf_span, _)| leaf_span.start() <= span.start());
                if let Some((leaf_span, leaf)) = blocks[..before].last()
                    && leaf_span.contains_range(span)
                {
                    by_leaf.entry(leaf.lambda).or_default().insert(target);
                    leaf_targets.entry(parent).or_default().insert(target);
                } else {
                    shared.entry(parent).or_default().insert(target);
                }
            };
            let add_resolution =
                |resolution: &baml_compiler2_hir_ty::infer::MemberResolution<'_>| {
                    use baml_compiler2_hir::loc::DeclRef;
                    use baml_compiler2_hir_ty::infer::{MemberResolution, MethodCallee};
                    let function = match resolution {
                        MemberResolution::Free {
                            func: DeclRef::Source(func),
                        }
                        | MemberResolution::Method {
                            callee:
                                MethodCallee::Inherent(DeclRef::Source(func))
                                | MethodCallee::Concrete {
                                    func: DeclRef::Source(func),
                                    ..
                                },
                            ..
                        } => *func,
                        _ => return None,
                    };
                    let span =
                        baml_compiler2_hir::item_data::function_source_map(db, function).name_span;
                    graph.node_at(function.file(db), span)
                };
            for (&expr, resolution) in &inference.member_resolutions {
                if let Some(target) = add_resolution(resolution) {
                    place(spans.expr_span(expr), target);
                }
            }
            for (&expr, path) in &inference.path_resolutions {
                for segment in &path.segments {
                    if let Some(target) = segment.resolution.as_ref().and_then(add_resolution) {
                        place(spans.expr_span(expr), target);
                    }
                }
            }
            for (&expr, global) in &inference.global_roots {
                if let baml_compiler2_hir::loc::DeclRef::Source(global) = global.binding
                    && let Some(target) = graph.node_at(
                        global.file(db),
                        baml_compiler2_hir::item_data::let_source_map(db, global).span,
                    )
                {
                    place(spans.expr_span(expr), target);
                }
            }
            let call_types = inference.call_plans.iter().flat_map(|(&expr, plan)| {
                let span = spans.expr_span(expr);
                plan.type_args
                    .iter()
                    .chain(plan.slots.iter().map(|arg| &arg.ty))
                    .map(move |ty| (span, ty))
            });
            let type_spans = inference
                .type_of_expr
                .iter()
                .map(|(&expr, ty)| (spans.expr_span(expr), ty))
                .chain(
                    inference
                        .type_of_pat
                        .iter()
                        .map(|(&pat, ty)| (spans.pattern_span(pat), ty)),
                )
                .chain(call_types);
            let mut type_nodes = HashMap::new();
            for (span, ty) in type_spans {
                for_each_nominal_type(ty, &mut |name| {
                    if let Some(target) = *type_nodes
                        .entry(name.clone())
                        .or_insert_with(|| graph.node_for_type(db, name))
                    {
                        place(span, target);
                    }
                });
            }

            for (span, block) in blocks {
                // What the test links to, as the graph sees its declaration
                // (its own `"test"` node plus any enclosing `"testset"` setup nodes).
                let own = by_leaf.get(&block.lambda);
                let mut targets: Vec<usize> = Vec::new();
                for node in graph.nodes_containing(file, span) {
                    if !matches!(graph.nodes[node].kind, "test" | "testset") {
                        continue;
                    }
                    let node_leaf_targets = leaf_targets.get(&node);
                    let node_shared = shared.get(&node);
                    for &(target, _) in &graph.callees[node] {
                        let sibling_only = node_leaf_targets
                            .is_some_and(|targets| targets.contains(&target))
                            && own.is_none_or(|targets| !targets.contains(&target))
                            && node_shared.is_none_or(|targets| !targets.contains(&target));
                        if !sibling_only {
                            targets.push(target);
                        }
                    }
                }
                targets.sort_unstable();
                targets.dedup();
                tests.push(Test {
                    site: block.site,
                    file,
                    path: block.path,
                    owner: block.owner,
                    span,
                    targets,
                });
            }
        }
    }
    tests
}

fn for_each_nominal_type(ty: &Ty, visit: &mut impl FnMut(&DeclName)) {
    match ty {
        Ty::Class(name, _)
        | Ty::Interface(name, _, _)
        | Ty::Enum(name)
        | Ty::EnumVariant(name, _)
        | Ty::TypeAlias(name) => visit(name),
        _ => {}
    }
    ty.visit_children(&mut |child| for_each_nominal_type(child, visit));
}

/// How strongly a link carries reach: a call or a function value fully, a
/// dispatch or a global read partly, a mentioned type or a name matched by
/// text barely. A link of several kinds counts as its strongest.
// ponytail: starting weights; tune with `tools/test_order_sim.py`.
fn weight(kinds: &[EdgeKind]) -> f64 {
    kinds
        .iter()
        .map(|kind| match kind {
            EdgeKind::Call | EdgeKind::Value => 1.0,
            EdgeKind::Dispatch | EdgeKind::Global => 0.5,
            EdgeKind::Type | EdgeKind::Name => 0.1,
        })
        .fold(0.0, f64::max)
}

/// The package's dependency graph, by node index.
struct Graph {
    nodes: Vec<baml_test_impact::PackageNode>,
    by_file: HashMap<SourceFile, Vec<usize>>,
    /// Each node's out-links, with their weights.
    callees: Vec<Vec<(usize, f64)>>,
}

impl Graph {
    fn node_for_type(&self, db: &dyn baml_compiler2_hir::Db, name: &DeclName) -> Option<usize> {
        use baml_compiler2_hir::{contributions::Definition, item_data};
        let definition = baml_compiler2_hir_ty::facts::definition_of(db, name)?;
        let span = match definition {
            Definition::Class(class) => item_data::class_source_map(db, class).name_span,
            Definition::Enum(enumeration) => item_data::enum_source_map(db, enumeration).name_span,
            Definition::Interface(interface) => {
                item_data::interface_source_map(db, interface).name_span
            }
            Definition::TypeAlias(alias) => item_data::type_alias_source_map(db, alias).name_span,
            _ => return None,
        };
        self.node_at(definition.file(db), span)
    }

    /// The graph of the package `files` belong to, restricted to `files`.
    fn new(db: &dyn baml_compiler2_hir::Db, files: &[SourceFile]) -> Self {
        let Some(&first) = files.first() else {
            return Self {
                nodes: Vec::new(),
                by_file: HashMap::new(),
                callees: Vec::new(),
            };
        };
        let in_files: HashSet<SourceFile> = files.iter().copied().collect();
        let (nodes, edges) = ImpactGraph::build(db, first.source_root(db)).package_graph();
        let keep: Vec<bool> = nodes.iter().map(|n| in_files.contains(&n.file)).collect();
        let mut index = vec![usize::MAX; nodes.len()];
        let mut kept = Vec::new();
        let mut by_file: HashMap<SourceFile, Vec<usize>> = HashMap::new();
        for (i, node) in nodes.into_iter().enumerate() {
            if keep[i] {
                index[i] = kept.len();
                by_file.entry(node.file).or_default().push(kept.len());
                kept.push(node);
            }
        }
        let mut callees = vec![Vec::new(); kept.len()];
        for (from, out) in edges.into_iter().enumerate() {
            let from = index[from];
            if from == usize::MAX {
                continue;
            }
            for (to, kinds) in out {
                let to = index[to];
                if to == usize::MAX || to == from {
                    continue;
                }
                callees[from].push((to, weight(&kinds)));
            }
        }
        Self {
            nodes: kept,
            by_file,
            callees,
        }
    }

    /// The innermost declaration containing `span` of `file`. Nested `test` /
    /// `testset` declarations have nested spans, so scan backwards from the
    /// last node starting at or before `span.start()`.
    fn node_at(&self, file: SourceFile, span: TextRange) -> Option<usize> {
        let (start, end) = (u32::from(span.start()), u32::from(span.end()));
        let indices = self.by_file.get(&file)?;
        let before = indices.partition_point(|&index| self.nodes[index].span.start <= start);
        indices[..before]
            .iter()
            .rev()
            .copied()
            .find(|&index| end <= self.nodes[index].span.end)
    }

    /// Every declaration in `file` whose span contains `span` (from outermost
    /// enclosing `testset` down to the leaf `test`).
    fn nodes_containing(&self, file: SourceFile, span: TextRange) -> Vec<usize> {
        let (start, end) = (u32::from(span.start()), u32::from(span.end()));
        let Some(indices) = self.by_file.get(&file) else {
            return Vec::new();
        };
        let before = indices.partition_point(|&index| self.nodes[index].span.start <= start);
        indices[..before]
            .iter()
            .copied()
            .filter(|&index| end <= self.nodes[index].span.end)
            .collect()
    }

    fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Each function from which calls lead to a `marked` one, itself included.
    fn reaching(&self, marked: &[bool]) -> Vec<bool> {
        let mut callers: Vec<Vec<usize>> = vec![Vec::new(); self.len()];
        for (from, out) in self.callees.iter().enumerate() {
            for &(to, _) in out {
                callers[to].push(from);
            }
        }
        let mut seen = marked.to_vec();
        let mut stack: Vec<usize> = (0..self.len()).filter(|&f| marked[f]).collect();
        while let Some(to) = stack.pop() {
            for &from in &callers[to] {
                if !seen[from] {
                    seen[from] = true;
                    stack.push(from);
                }
            }
        }
        seen
    }

    /// Personalized `PageRank` from `targets`, by power iteration over only
    /// the functions holding mass, which stay near the targets.
    // ponytail: exact iteration; switch to a local push approximation
    // (Andersen-Chung-Lang) if projects reach tens of thousands of functions.
    fn reach(&self, targets: &[usize]) -> Vec<(usize, f64)> {
        if targets.is_empty() {
            return Vec::new();
        }
        let start = 1.0 / f64::from(crate::count(targets.len()));
        let mut r = vec![0.0; self.len()];
        let mut next = vec![0.0; self.len()];
        let mut active: Vec<usize> = targets.to_vec();
        let mut touched: Vec<usize> = Vec::new();
        for &t in targets {
            r[t] = start;
        }
        for _ in 0..ITERATIONS {
            // Mass that jumps back: the `1 − ALPHA` share everywhere, and all
            // of it at a function that calls nothing.
            let mut back = 0.0;
            for &f in &active {
                let mass = r[f];
                let out = &self.callees[f];
                let total: f64 = out.iter().map(|&(_, w)| w).sum();
                if out.is_empty() || total <= 0.0 {
                    back += mass;
                    continue;
                }
                back += (1.0 - ALPHA) * mass;
                for &(g, w) in out {
                    if next[g] == 0.0 {
                        touched.push(g);
                    }
                    next[g] += ALPHA * mass * w / total;
                }
            }
            for &t in targets {
                if next[t] == 0.0 {
                    touched.push(t);
                }
                next[t] += back * start;
            }
            for &f in &active {
                r[f] = 0.0;
            }
            std::mem::swap(&mut r, &mut next);
            std::mem::swap(&mut active, &mut touched);
            touched.clear();
        }
        let mut out: Vec<(usize, f64)> = active
            .into_iter()
            .map(|f| (f, r[f]))
            .filter(|&(_, mass)| mass > 1e-9)
            .collect();
        out.sort_unstable_by_key(|&(f, _)| f);
        out
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use baml_base::SourceRootKind;
    use baml_db::{ProjectDatabase, SourceRootSpec};

    use super::*;

    fn priorities(old: &str, new: &str) -> HashMap<String, f64> {
        let mut db = ProjectDatabase::new();
        db.ensure_stdlib_sources();
        let root = db
            .add_source_root(SourceRootSpec::new(
                PathBuf::from("/shadow-test"),
                SourceRootKind::Workspace,
            ))
            .unwrap_or_else(|e| unreachable!("fresh database accepts one workspace root: {e}"));
        db.add_or_update_file_in(root, Path::new("/shadow-test/main.baml"), new)
            .unwrap();
        let files = root.files(&db).clone();
        let old = old.to_owned();
        test_priorities(&db, &files, &|_| Some(old.clone()))
            .into_iter()
            .filter(|(key, _)| !key.starts_with('@'))
            .collect()
    }

    const CHANGE: &str = "\
function leaf(n: int) -> int {
    n + 1
}

function api(n: int) -> int {
    leaf(n)
}

function other() -> int {
    1
}

test \"leaf\" { leaf(1); }

test \"api\" { api(1); }

test \"other\" { other(); }
";

    #[test]
    fn priority_falls_with_distance_from_the_edit() {
        let edited = CHANGE.replace("n + 1", "n + 2");
        let p = priorities(CHANGE, &edited);
        assert!(p["root::leaf"] > p["root::api"], "{p:?}");
        assert!(p["root::api"] > 0.0, "{p:?}");
        assert!(p["root::other"] < 1e-12, "{p:?}");
    }

    #[test]
    fn ranks_each_testset_leaf_by_its_own_calls() {
        let base = r#"
function left() -> int { 1 }
function right() -> int { 2 }
function setup() -> int { 3 }
testset "siblings" {
    let before = setup();
    test "left" { assert.is_true(left() < before) }
    test "right" { assert.is_true(right() < before) }
}
"#;
        let p = priorities(base, &base.replace("{ 1 }", "{ 4 }"));
        assert!(p["root::siblings::left"] > 0.0, "{p:?}");
        assert!(p["root::siblings::right"] < 1e-12, "{p:?}");
        let p = priorities(base, &base.replace("{ 3 }", "{ 4 }"));
        assert!(p["root::siblings::left"] > 0.0, "{p:?}");
        assert!(p["root::siblings::right"] > 0.0, "{p:?}");
    }

    #[test]
    fn ranks_a_class_constructor_separately_from_a_sibling_method_call() {
        let base = r#"
class Widget {
    value: int,
    function make() -> Widget { Widget { value: 1 } }
}
testset "siblings" {
    test "method" { assert.equal(Widget.make().value, 1) }
    test "constructor" { assert.equal(Widget { value: 2 }.value, 2) }
    test "type annotation" {
        let _ = (widget: Widget) -> int { 0 };
    }
    test "reflected type" {
        let _ = reflect.Type.of<Widget>();
    }
}
"#;
        let p = priorities(base, &base.replace("value: 1", "value: 3"));
        assert!(p["root::siblings::method"] > 0.0, "{p:?}");
        assert!(p["root::siblings::constructor"] > 0.0, "{p:?}");
        assert!(p["root::siblings::type annotation"] > 0.0, "{p:?}");
        assert!(p["root::siblings::reflected type"] > 0.0, "{p:?}");
    }

    #[test]
    fn a_function_reached_through_a_returned_value_is_reached() {
        // `c` never calls `b`, but calls what `a` returns, which holds `b`.
        let base = "function b() -> int {
    1
}

function a() -> (() -> int throws never)[] {
    [b]
}

function c() -> int {
    a()[0]()
}

function other() -> int {
    3
}

test \"c\" { c(); }

test \"other\" { other(); }
";
        let edited = base.replace("    1\n", "    2\n");
        let p = priorities(base, &edited);
        assert!(p["root::c"] > 0.0, "{p:?}");
        assert!(p["root::other"] < 1e-12, "{p:?}");
    }

    #[test]
    fn an_unedited_function_in_a_changed_file_stays_cold() {
        let edited = CHANGE.replace("    1\n}", "    2\n}");
        let p = priorities(CHANGE, &edited);
        assert!(p["root::leaf"] < 1e-12 && p["root::api"] < 1e-12, "{p:?}");
        assert!(p["root::other"] > 0.5, "{p:?}");
    }

    #[test]
    fn a_new_or_edited_test_comes_first() {
        let edited = format!("{CHANGE}\ntest \"fresh\" {{ other(); }}\n")
            .replace("test \"api\" { api(1); }", "test \"api\" { api(2); }");
        let p = priorities(CHANGE, &edited);
        assert!((p["root::fresh"] - 1.0).abs() < 1e-12, "{p:?}");
        assert!((p["root::api"] - 1.0).abs() < 1e-12, "{p:?}");
        assert!(p["root::leaf"] < 1e-12, "{p:?}");
    }

    #[test]
    fn deletions_mark_the_surrounding_function() {
        let old = CHANGE.replace("    n + 1\n", "    let unused = n;\n    n + 1\n");
        let p = priorities(&old, CHANGE);
        assert!(p["root::leaf"] > 0.5, "{p:?}");
    }

    #[test]
    fn leaf_ids_join_testset_names() {
        let source = format!("{LEAF}\ntestset \"set\" {{\n    test \"inner\" {{ leaf(1); }}\n}}\n");
        let p = priorities("", &source);
        assert!((p["root::set::inner"] - 1.0).abs() < 1e-12, "{p:?}");
    }

    const LEAF: &str = "function leaf(n: int) -> int {\n    n + 1\n}\n";

    #[test]
    fn a_test_registered_in_a_loop_is_one_block() {
        let source = format!(
            "{LEAF}
testset \"cases\" {{
    for (let n in [1, 2, 3]) {{
        test \"case\" {{
            leaf(n);
        }}
    }}
    test `named ${{1}}` {{ leaf(1); }}
}}
"
        );
        let mut ids: Vec<String> = priorities("", &source).into_keys().collect();
        ids.sort();
        assert_eq!(ids, ["root::cases::*", "root::cases::case"]);
    }

    #[test]
    fn repeated_names_are_numbered_as_the_runtime_numbers_them() {
        let old = format!("{LEAF}\ntest \"same\" {{ 1; }}\ntest \"same\" {{ 2; }}\n");
        let new = old.replace("{ 2; }", "{ leaf(2); }");
        let p = priorities(&old, &new);
        assert!(p["root::same"] < 0.5, "{p:?}");
        assert!((p["root::same#2"] - 1.0).abs() < 1e-12, "{p:?}");
    }
}
