use std::collections::BTreeSet;

use baml_base::{Name, PathOrigin};
use baml_compiler2_ast::{AstSourceMap, BodyNode, Expr, ExprBody, Literal};
use baml_compiler2_hir::{
    contributions::Definition,
    package::{PackageItems, PathHead, path_head_for},
};
use baml_type::{Ty, throw_facts::FunctionThrowFacts};

use crate::{
    lower::qualify_def,
    package_interface::{ThrowFact, throw_set_key},
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileThrowFacts(pub Vec<FunctionThrowFacts>);

#[salsa::tracked(returns(ref))]
pub fn file_throw_facts(
    db: &dyn baml_compiler2_hir::Db,
    file: baml_base::SourceFile,
) -> FileThrowFacts {
    let pkg_info = baml_compiler2_hir::file_package::file_package(db, file);
    if let Some(seeds) = db.seeded_throw_facts()
        && let Some(facts) = seeds.by_file(db).get(&file)
        && let Some(facts) = resolve_seeded_facts(db, pkg_info.root, facts)
    {
        return FileThrowFacts(facts);
    }

    let pkg_items = baml_compiler2_hir::package::package_items(db, pkg_info.root);
    let func_ns = pkg_info.namespace_path;

    let mut member_ids = std::collections::HashSet::new();
    for class_loc in baml_compiler2_hir::item_data::file_classes(db, file) {
        let class_data = baml_compiler2_hir::item_data::class_data(db, *class_loc);
        member_ids.extend(class_data.methods.iter().copied());
    }
    for iface_loc in baml_compiler2_hir::item_data::file_interfaces(db, file) {
        let iface_data = baml_compiler2_hir::item_data::interface_data(db, *iface_loc);
        member_ids.extend(iface_data.default_methods.iter().copied());
    }
    for impl_loc in baml_compiler2_hir::item_data::file_impls(db, file) {
        let block = baml_compiler2_hir::item_data::impl_block_data(db, *impl_loc);
        member_ids.extend(block.methods.iter().copied());
    }

    let mut out = Vec::new();

    for func_loc in baml_compiler2_hir::item_data::file_functions(db, file) {
        if baml_compiler2_hir::item_data::is_required_interface_method(db, *func_loc) {
            continue;
        }
        if member_ids.contains(func_loc) {
            continue;
        }
        let func_loc = *func_loc;
        let func_data = baml_compiler2_hir::item_data::function_data(db, func_loc);
        let short_name = &func_data.name;
        let key = function_key(db, func_loc, short_name);

        let (direct, has_declared_contract) = extract_direct_and_declared(
            db,
            pkg_items,
            &func_ns,
            func_loc,
            &func_data.type_refs,
            &func_data.params,
        );

        let body = baml_compiler2_hir::body::function_body(db, func_loc);
        let call_edges =
            if let baml_compiler2_hir::body::FunctionBody::Expr(expr_body) = body.as_ref() {
                collect_call_targets(expr_body)
            } else {
                BTreeSet::new()
            };

        out.push(FunctionThrowFacts {
            key,
            direct,
            call_edges,
            has_declared_contract,
        });
    }

    for class_loc in baml_compiler2_hir::item_data::file_classes(db, file) {
        let class_data = baml_compiler2_hir::item_data::class_data(db, *class_loc);
        let class_name = &class_data.name;
        for &func_loc in &class_data.methods {
            let method_data = baml_compiler2_hir::item_data::function_data(db, func_loc);
            let method_name = &method_data.name;
            let method_short = Name::new(format!("{class_name}.{method_name}"));
            let key = function_key(db, func_loc, &method_short);

            let (direct, has_declared_contract) = extract_direct_and_declared(
                db,
                pkg_items,
                &func_ns,
                func_loc,
                &method_data.type_refs,
                &method_data.params,
            );

            let body = baml_compiler2_hir::body::function_body(db, func_loc);
            let call_edges =
                if let baml_compiler2_hir::body::FunctionBody::Expr(expr_body) = body.as_ref() {
                    collect_call_targets(expr_body)
                        .into_iter()
                        .map(|t| rewrite_self_target(&t, class_name))
                        .collect()
                } else {
                    BTreeSet::new()
                };

            out.push(FunctionThrowFacts {
                key,
                direct,
                call_edges,
                has_declared_contract,
            });
        }
    }

    FileThrowFacts(out)
}

fn extract_direct_and_declared<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    pkg_items: &PackageItems<'db>,
    ns_context: &[Name],
    func_loc: baml_compiler2_hir::loc::FunctionLoc<'db>,
    type_refs: &baml_compiler2_hir::type_ref::TypeRefStore,
    params: &[baml_compiler2_hir::item_data::FunctionParamData],
) -> (BTreeSet<ThrowFact>, bool) {
    let sig = baml_compiler2_hir::signature::function_signature(db, func_loc);
    let body = baml_compiler2_hir::body::function_body(db, func_loc);
    let file = func_loc.file(db);

    let scope_ctx = || {
        crate::lower::lower_ctx_for_file(db, file)
            .with_frame(crate::lower::function_generic_frame(db, func_loc))
            .with_bounds(crate::lower::function_generic_bounds(db, func_loc))
    };

    let declared_throws = sig.throws.as_ref().map(|te| {
        let mut builder = baml_compiler2_hir::type_ref::TypeRefBuilder::new();
        let id = builder.lower(te);
        let (store, _spans) = builder.finish();
        let lowered = crate::lower::reject_holes(&scope_ctx().lower_type_ref(&store, id));
        flatten_declared_ty_to_facts(&lowered)
    });

    let direct = if let Some(declared) = declared_throws.clone() {
        declared
    } else if let baml_compiler2_hir::body::FunctionBody::Expr(expr_body) = body.as_ref() {
        let param_types = lower_param_types(&scope_ctx(), type_refs, params);
        collect_direct_throws(db, pkg_items, ns_context, func_loc, expr_body, &param_types)
    } else {
        BTreeSet::new()
    };

    (direct, declared_throws.is_some())
}

fn function_key<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    func: baml_compiler2_hir::loc::FunctionLoc<'db>,
    short_name: &Name,
) -> Name {
    let file = func.file(db);
    let pkg = baml_compiler2_hir::file_package::file_package(db, file);
    throw_set_key(&pkg.namespace_path, short_name)
}

pub fn collect_direct_throws<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    pkg_items: &PackageItems<'db>,
    ns_context: &[Name],
    func_loc: baml_compiler2_hir::loc::FunctionLoc<'db>,
    body: &ExprBody,
    param_types: &[(Name, Ty)],
) -> BTreeSet<ThrowFact> {
    let mut facts = BTreeSet::new();
    let catch_arm_bodies = collect_catch_arm_bodies(body);
    let source_map = (!catch_arm_bodies.is_empty())
        .then(|| baml_compiler2_hir::body::function_body_source_map(db, func_loc))
        .flatten();

    for node in body_nodes(body) {
        let value = match node {
            BodyNode::Expr(id) => match &body.exprs[id] {
                Expr::Throw { value } => *value,
                _ => continue,
            },
            BodyNode::Stmt(id) => match &body.stmts[id] {
                baml_compiler2_ast::Stmt::Throw { value } => *value,
                _ => continue,
            },
        };
        if !is_catch_rethrow(value, body, source_map.as_ref(), &catch_arm_bodies) {
            facts.insert(throw_fact_from_expr(
                db,
                pkg_items,
                ns_context,
                param_types,
                value,
                body,
            ));
        }
    }

    facts
}

fn lower_param_types(
    ctx: &crate::lower::LowerCtx<'_>,
    type_refs: &baml_compiler2_hir::type_ref::TypeRefStore,
    params: &[baml_compiler2_hir::item_data::FunctionParamData],
) -> Vec<(Name, Ty)> {
    params
        .iter()
        .filter_map(|param| {
            let type_ref = param.type_ref?;
            let ty = crate::lower::reject_holes(&ctx.lower_type_ref(type_refs, type_ref));
            Some((param.name.clone(), ty))
        })
        .collect()
}

fn is_catch_rethrow(
    value: baml_compiler2_ast::ExprId,
    body: &ExprBody,
    source_map: Option<&AstSourceMap>,
    catch_arm_bodies: &[(&str, baml_compiler2_ast::ExprId)],
) -> bool {
    let Some(source_map) = source_map else {
        return false;
    };
    let Expr::Path(path) = &body.exprs[value] else {
        return false;
    };
    let [name] = path.segments() else {
        return false;
    };
    let value_span = source_map.expr_span(value);
    catch_arm_bodies.iter().any(|(binding, arm_body)| {
        *binding == name.as_str() && source_map.expr_span(*arm_body).contains_range(value_span)
    })
}

pub fn collect_call_targets(body: &ExprBody) -> BTreeSet<Name> {
    let mut targets = BTreeSet::new();
    for node in body_nodes(body) {
        let BodyNode::Expr(id) = node else { continue };
        if let Expr::Call { callee, .. } = &body.exprs[id]
            && let Some(path) = expr_to_path(*callee, body)
        {
            let joined = path.iter().map(Name::as_str).collect::<Vec<_>>().join(".");
            targets.insert(Name::new(joined));
        }
    }
    targets
}

fn throw_fact_from_expr<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    pkg_items: &PackageItems<'db>,
    ns_context: &[Name],
    param_types: &[(Name, Ty)],
    expr_id: baml_compiler2_ast::ExprId,
    body: &ExprBody,
) -> Ty {
    let fact = match &body.exprs[expr_id] {
        Expr::Literal(Literal::String(_)) => Some(Ty::String),
        Expr::Literal(Literal::Int(_)) => Some(Ty::Int),
        Expr::Literal(Literal::Float(_)) => Some(Ty::Float),
        Expr::Literal(Literal::Bool(_)) => Some(Ty::Bool),
        Expr::Null => Some(Ty::Null),
        Expr::Path(path) if !path.is_empty() => {
            if let [name] = path.segments()
                && let Some((_, ty)) = param_types.iter().find(|(param, _)| param == name)
            {
                Some(ty.clone())
            } else {
                resolve_path_to_ty(db, pkg_items, ns_context, path.origin(), path)
            }
        }
        Expr::MemberAccess { .. } => expr_to_path(expr_id, body).and_then(|segments| {
            resolve_path_to_ty(db, pkg_items, ns_context, PathOrigin::Written, &segments)
        }),
        Expr::Object {
            type_name: path, ..
        } => resolve_path_to_ty(db, pkg_items, ns_context, path.origin(), path.segments()),
        _ => None,
    };
    fact.unwrap_or(Ty::Unknown)
}

fn rewrite_self_target(target: &Name, class_name: &Name) -> Name {
    let s = target.as_str();
    if let Some(rest) = s.strip_prefix("self.") {
        Name::new(format!("{class_name}.{rest}"))
    } else {
        target.clone()
    }
}

fn resolve_path_to_ty<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    pkg_items: &PackageItems<'db>,
    ns_context: &[Name],
    origin: PathOrigin,
    segments: &[Name],
) -> Option<Ty> {
    let head = path_head_for(db, pkg_items.root, ns_context, origin, segments);
    if let [enum_path @ .., variant] = segments
        && !enum_path.is_empty()
        && let Some(def @ Definition::Enum(_)) =
            lookup_type_in_scope(db, pkg_items, ns_context, head, enum_path)
    {
        let enum_name = enum_path.last().expect("enum_path is non-empty");
        let qtn = qualify_def(db, def, enum_name);
        return Some(Ty::EnumVariant(qtn, variant.clone()));
    }

    let name = segments.last().expect("segments is non-empty");
    let def = lookup_type_in_scope(db, pkg_items, ns_context, head, segments)?;
    match def {
        Definition::Class(_) => Some(Ty::Class(qualify_def(db, def, name), Box::new([]))),
        Definition::Enum(_) => Some(Ty::Enum(qualify_def(db, def, name))),
        Definition::TypeAlias(_) => Some(Ty::TypeAlias(qualify_def(db, def, name))),
        Definition::Interface(_) | Definition::Function(_) | Definition::Let(_) => None,
    }
}

fn lookup_type_in_scope<'db>(
    db: &'db dyn baml_compiler2_hir::Db,
    pkg_items: &PackageItems<'db>,
    ns_context: &[Name],
    head: PathHead,
    path: &[Name],
) -> Option<Definition<'db>> {
    if let PathHead::Package(package) | PathHead::Lang(package) = head
        && let Some((type_name, namespace)) = path[1..].split_last()
    {
        let items = if package == pkg_items.root {
            pkg_items
        } else {
            baml_compiler2_hir::package::package_items(db, package)
        };
        return items.lookup_type(namespace, type_name);
    }
    let [type_name] = path else {
        return None;
    };
    pkg_items.lookup_type(ns_context, type_name)
}

fn collect_catch_arm_bodies(body: &ExprBody) -> Vec<(&str, baml_compiler2_ast::ExprId)> {
    let mut arms = Vec::new();
    for node in body_nodes(body) {
        let BodyNode::Expr(id) = node else { continue };
        if let Expr::Catch { clause, .. } = &body.exprs[id] {
            if let Some(name) = body.patterns[clause.binding].binding_name(&body.patterns) {
                for &arm_id in &clause.arms {
                    arms.push((name.as_str(), body.catch_arms[arm_id].body));
                }
            }
        }
    }
    arms
}

fn body_nodes(body: &ExprBody) -> Vec<BodyNode> {
    body.root_expr
        .map(|root| body.reachable_excluding_lambdas(root))
        .unwrap_or_default()
}

fn expr_to_path(expr_id: baml_compiler2_ast::ExprId, body: &ExprBody) -> Option<Vec<Name>> {
    match &body.exprs[expr_id] {
        Expr::Path(path) if !path.is_empty() => Some(path.to_vec()),
        Expr::MemberAccess { base, member } => {
            let mut base_path = expr_to_path(*base, body)?;
            base_path.push(member.clone());
            Some(base_path)
        }
        _ => None,
    }
}

pub fn flatten_declared_ty_to_facts(ty: &Ty) -> BTreeSet<ThrowFact> {
    let mut out = BTreeSet::new();
    collect_widened_leaf_types(ty, &mut out);
    out
}

fn collect_widened_leaf_types(ty: &Ty, out: &mut BTreeSet<Ty>) {
    match ty {
        Ty::Union(members) => {
            for member in members {
                collect_widened_leaf_types(member, out);
            }
        }
        Ty::Literal(lit, _) => {
            out.insert(match lit {
                Literal::Int(_) => Ty::Int,
                Literal::Bigint(_) => Ty::Bigint,
                Literal::Float(_) => Ty::Float,
                Literal::String(_) => Ty::String,
                Literal::Bool(_) => Ty::Bool,
            });
        }
        Ty::Never => {}
        _ => {
            out.insert(ty.clone());
        }
    }
}

fn resolve_seeded_facts(
    db: &dyn baml_compiler2_hir::Db,
    root: baml_base::SourceRoot,
    facts: &[baml_type::throw_facts::FunctionThrowFacts<baml_type::PathName>],
) -> Option<Vec<baml_type::throw_facts::FunctionThrowFacts>> {
    facts
        .iter()
        .map(|fact| {
            fact.try_map_heads(&mut |name| {
                baml_compiler2_hir::package::resolve_located(db, root, name).ok_or(())
            })
        })
        .collect::<Result<Vec<_>, ()>>()
        .ok()
}

pub fn export_file_throw_facts(
    db: &dyn baml_compiler2_hir::Db,
    file: baml_base::SourceFile,
) -> Vec<baml_type::throw_facts::FunctionThrowFacts<baml_type::PathName>> {
    let root = baml_compiler2_hir::file_package::file_package(db, file).root;
    file_throw_facts(db, file)
        .0
        .iter()
        .map(|fact| {
            fact.try_map_heads::<_, std::convert::Infallible>(&mut |decl| {
                Ok(baml_compiler2_hir::package::located_head(db, root, decl))
            })
            .unwrap_or_else(|never| match never {})
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use baml_compiler2_ast::Stmt;

    use super::*;

    fn throwing_expr(body: &mut ExprBody, message: &str) -> baml_compiler2_ast::ExprId {
        let value = body
            .exprs
            .alloc(Expr::Literal(Literal::String(message.to_owned())));
        body.exprs.alloc(Expr::Throw { value })
    }

    #[test]
    fn a_type_binding_operand_is_a_structural_throw_fact_node_once() {
        let mut body = ExprBody::default();
        let binding_throw = throwing_expr(&mut body, "binding");
        let binding = body.stmts.alloc(Stmt::TypeBinding {
            name: Name::new("T"),
            operand: binding_throw,
            bounds: Vec::new(),
            else_branch: None,
        });
        let root = body.exprs.alloc(Expr::Block {
            stmts: vec![binding],
            tail_expr: None,
        });
        body.root_expr = Some(root);

        let nodes = body_nodes(&body);
        assert_eq!(
            nodes
                .iter()
                .filter(|node| **node == BodyNode::Expr(binding_throw))
                .count(),
            1,
            "the binding operand must participate exactly once",
        );
    }
}
