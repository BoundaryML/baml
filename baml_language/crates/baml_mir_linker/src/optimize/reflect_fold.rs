//! Compile-time answers to reflection queries on statically known types.
//!
//! `reflect.Type.of<Foo>()` with a concrete `Foo` is already a load of a static
//! object. This pass follows such loads through single-assignment locals and
//! answers the queries made of them:
//!
//! - `==` on two known types,
//! - `kind()`: the kind view is built inline, so a view that is only tested
//!   is never allocated,
//! - class and null tests of a known kind view (`as_class()`, `match`),
//! - `as_type()`, `implements()`, `Class.has_tag<T>()`,
//! - `to_string()` of a class or enum without type arguments, or a primitive.
//!
//! A query is left alone whenever its answer could differ from the runtime's:
//! equality and negative `implements` answers are given only for types on which
//! structural equality *is* equivalence ([`is_rigid`]). The pass does not run
//! under hot swapping, which can change declarations, nor with stub packages.

use baml_base::LangPackage;
use baml_bcu::{
    FuncId, FuncKey, LocalFunc, LocalTypeDecl, LocalTypeDef, TypeDefId,
    mir::{
        AggregateKind, BlockId, CallHeapOp, Constant, FallibleHeapOp, Local, LocalDecl,
        MirFunctionBody, Operand, Place, RealizedTy, RuntimeTy, Rvalue, Statement, StatementKind,
        Terminator, TyTemplate, TypeTest,
    },
};
use baml_type::type_kind::{TypeKind, classify_type_with};
use rustc_hash::FxHashMap;

use super::{
    count_local_defs,
    devirtualize::{ImplIndex, RuleMatch},
};
use crate::types::{LinkedPackage, PackageIdx, PackageKind};

/// A reflection function the pass can answer.
#[derive(Clone, Copy)]
enum Query {
    Kind,
    AsType,
    Implements,
    HasTag,
    ToString,
}

/// The `reflect` declarations the pass recognizes, by global ID.
pub(crate) struct ReflectIds {
    queries: FxHashMap<FuncId, Query>,
    /// Every function of `reflect`.
    funcs: std::ops::Range<u32>,
    kinds: FxHashMap<&'static str, TypeDefId>,
    type_view: Option<TypeDefId>,
    any_class: Option<TypeDefId>,
    any_function: Option<TypeDefId>,
}

impl ReflectIds {
    /// `None` when `reflect` is not linked.
    pub(crate) fn extract(
        packages: &[LinkedPackage],
        type_defs: &[(PackageIdx, LocalTypeDef)],
        funcs: &[(PackageIdx, LocalFunc)],
    ) -> Option<Self> {
        let pkg = packages
            .iter()
            .find(|p| p.kind == PackageKind::Language(LangPackage::Reflect))?;
        let mut root: FxHashMap<&str, TypeDefId> = FxHashMap::default();
        for raw in pkg.type_def_range.clone() {
            let td = &type_defs[raw as usize].1;
            if td.namespace.is_empty() {
                root.insert(td.name.as_str(), TypeDefId::new(raw));
            }
        }
        let kinds: FxHashMap<_, _> = TypeKind::ALL
            .into_iter()
            .filter_map(|kind| Some((kind_name(kind), *root.get(kind_name(kind))?)))
            .collect();
        let type_class = root.get("Type").copied();
        let class_view = root.get("Class").copied();
        let mut queries = FxHashMap::default();
        for raw in pkg.func_range.clone() {
            let FuncKey::Method { class, name } = &funcs[raw as usize].1.key else {
                continue;
            };
            let on_type = Some(*class) == type_class;
            let query = match name.as_str() {
                "kind" if on_type => Query::Kind,
                "_implements" if on_type => Query::Implements,
                "_to_string_impl" if on_type => Query::ToString,
                "has_tag" if Some(*class) == class_view => Query::HasTag,
                "_as_type" if kinds.values().any(|k| k == class) => Query::AsType,
                _ => continue,
            };
            queries.insert(FuncId::new(raw), query);
        }
        Some(Self {
            queries,
            funcs: pkg.func_range.clone(),
            kinds,
            type_view: root.get("TypeView").copied(),
            any_class: root.get("AnyClass").copied(),
            any_function: root.get("AnyFunction").copied(),
        })
    }

    /// Whether `body` loads one of its frame's type parameters and calls into
    /// `reflect`. Decided before inlining, when `Type.of<T>()` and helpers such
    /// as `as_class()` are still calls.
    pub(crate) fn queries_type_params(&self, body: &MirFunctionBody) -> bool {
        body.blocks.iter().flat_map(|b| &b.statements).any(|stmt| {
            matches!(
                &stmt.kind,
                StatementKind::Assign { value: Rvalue::LoadType { template, .. }, .. }
                    if !template.is_fully_concrete()
            )
        }) && body.blocks.iter().any(|b| {
            b.terminator
                .as_ref()
                .and_then(Terminator::direct_callee)
                .is_some_and(|f| self.funcs.contains(&f.raw()))
        })
    }
}

fn kind_name(kind: TypeKind) -> &'static str {
    match kind {
        TypeKind::Class => "Class",
        TypeKind::GenericClass => "GenericClass",
        TypeKind::Enum => "Enum",
        TypeKind::EnumVariant => "EnumVariant",
        TypeKind::Union => "Union",
        TypeKind::Literal => "Literal",
        TypeKind::Array => "Array",
        TypeKind::Map => "Map",
        TypeKind::Interface => "Interface",
        TypeKind::GenericInterface => "GenericInterface",
        TypeKind::Primitive => "Primitive",
        TypeKind::Function => "Function",
        TypeKind::Tuple => "Tuple",
        TypeKind::TypeAlias => "TypeAlias",
    }
}

/// What a local is known to hold wherever it is read.
#[derive(Clone, PartialEq)]
enum Known {
    Null,
    Type(RealizedTy),
    /// The kind view of a type, an instance of `class`.
    View {
        class: TypeDefId,
        ty: RealizedTy,
    },
}

/// Whether `ty` is equivalent to another rigid type only when the two are
/// structurally equal: it has no part that normalization rewrites or relates
/// (unions, aliases, interfaces, functions, literals, enum variants, ...).
fn is_rigid(ty: &RealizedTy) -> bool {
    match ty {
        RealizedTy::Int
        | RealizedTy::Bigint
        | RealizedTy::Float
        | RealizedTy::String
        | RealizedTy::Bool
        | RealizedTy::Null
        | RealizedTy::Uint8Array
        | RealizedTy::Enum(_) => true,
        RealizedTy::Class(_, args) => args.iter().all(is_rigid),
        RealizedTy::List(elem) => is_rigid(elem),
        RealizedTy::Map { key, value } => is_rigid(key) && is_rigid(value),
        RealizedTy::Tuple(slots) => slots.iter().all(is_rigid),
        _ => false,
    }
}

pub(crate) struct Env<'a> {
    pub(crate) ids: &'a ReflectIds,
    pub(crate) type_defs: &'a [(PackageIdx, LocalTypeDef)],
    pub(crate) impl_index: &'a ImplIndex<'a>,
    /// The package whose declarations render without a package prefix.
    pub(crate) unprefixed_package: Option<PackageIdx>,
}

impl Env<'_> {
    fn view(&self, ty: &RealizedTy) -> Option<TypeDefId> {
        let decl = |id: &TypeDefId| self.type_defs.get(id.as_usize()).map(|(_, td)| &td.decl);
        let kind = classify_type_with(
            ty,
            |id| match decl(id) {
                Some(LocalTypeDecl::Class(c)) => c.generic_param_count as usize,
                _ => 0,
            },
            |id| match decl(id) {
                Some(LocalTypeDecl::Interface(i)) => (i.args.len(), i.assoc.len()),
                _ => (0, 0),
            },
        );
        self.ids.kinds.get(kind_name(kind)).copied()
    }

    fn implements(&self, ty: &RealizedTy, iface: &RealizedTy) -> Option<bool> {
        let RealizedTy::Interface(id, args, assoc) = iface else {
            // An alias may stand for an interface.
            return is_rigid(iface).then_some(false);
        };
        if !matches!(ty, RealizedTy::Class(..) | RealizedTy::Enum(_)) || !is_rigid(ty) {
            return None;
        }
        if Some(*id) == self.ids.any_class || Some(*id) == self.ids.any_function {
            return None;
        }
        let LocalTypeDecl::Interface(decl) = &self.type_defs.get(id.as_usize())?.1.decl else {
            return None;
        };
        match self
            .impl_index
            .resolve_rule_realized(ty, *id, args, assoc, 0)
        {
            RuleMatch::Matched(..) => Some(true),
            RuleMatch::Refuted
                if args.is_empty() && assoc.is_empty() && decl.default_impl.is_none() =>
            {
                Some(false)
            }
            RuleMatch::Refuted | RuleMatch::Indeterminate => None,
        }
    }

    fn has_tag(&self, ty: &RealizedTy, tag: &RealizedTy) -> Option<bool> {
        let (RealizedTy::Class(class, _), RealizedTy::Class(tag, _)) = (ty, tag) else {
            return None;
        };
        let LocalTypeDecl::Class(decl) = &self.type_defs.get(class.as_usize())?.1.decl else {
            return None;
        };
        Some(decl.tags.iter().any(|entry| entry.tag_class == *tag))
    }

    fn test(&self, known: &Known, test: &TypeTest) -> Option<bool> {
        match (known, test) {
            (Known::Null, TypeTest::Template(TyTemplate::Null)) => Some(true),
            (Known::Null, TypeTest::Class { .. })
            | (Known::Type(_) | Known::View { .. }, TypeTest::Template(TyTemplate::Null)) => {
                Some(false)
            }
            (
                Known::View { class, .. },
                TypeTest::Class {
                    class: tested,
                    args,
                },
            ) if args.is_empty() => Some(class == tested),
            _ => None,
        }
    }
}

/// How `ty.to_string()` renders, for types whose name is their whole rendering.
fn display(env: &Env<'_>, ty: &RealizedTy) -> Option<String> {
    let id = match ty {
        RealizedTy::Int => return Some("int".into()),
        RealizedTy::Float => return Some("float".into()),
        RealizedTy::String => return Some("string".into()),
        RealizedTy::Bool => return Some("bool".into()),
        RealizedTy::Class(id, args) if args.is_empty() => id,
        RealizedTy::Enum(id) => id,
        _ => return None,
    };
    let (pkg, td) = env.type_defs.get(id.as_usize())?;
    // Other packages render behind a package prefix; left to the runtime.
    if Some(*pkg) != env.unprefixed_package {
        return None;
    }
    if let LocalTypeDecl::Class(decl) = &td.decl
        && decl.generic_param_count != 0
    {
        return None;
    }
    let mut path: Vec<&str> = td.namespace.iter().map(|n| n.as_str()).collect();
    path.push(td.name.as_str());
    Some(path.join("."))
}

struct Facts(Vec<Option<Known>>);

impl Facts {
    fn of(&self, operand: &Operand) -> Option<&Known> {
        match operand {
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => self.0[l.0].as_ref(),
            _ => None,
        }
    }

    fn ty(&self, operand: &Operand) -> Option<&RealizedTy> {
        match self.of(operand)? {
            Known::Type(ty) => Some(ty),
            _ => None,
        }
    }

    /// Locals with one definition, not a parameter and not shared with a
    /// closure, whose definition is a known value.
    fn compute(env: &Env<'_>, body: &MirFunctionBody, arity: usize) -> Self {
        let defs = count_local_defs(body);
        let mut facts = Self(vec![None; body.locals.len()]);
        loop {
            let mut grew = false;
            for stmt in body.blocks.iter().flat_map(|b| &b.statements) {
                let StatementKind::Assign {
                    destination: Place::Local(dest),
                    value,
                } = &stmt.kind
                else {
                    continue;
                };
                if dest.0 <= arity
                    || defs[dest.0] != 1
                    || body.locals[dest.0].is_captured
                    || facts.0[dest.0].is_some()
                {
                    continue;
                }
                let known = match value {
                    Rvalue::LoadType {
                        template,
                        scoped_ty: None,
                    } => RealizedTy::try_from(template.clone()).ok().map(Known::Type),
                    Rvalue::Use(Operand::Constant(Constant::Null))
                    | Rvalue::Widen(Operand::Constant(Constant::Null)) => Some(Known::Null),
                    Rvalue::Use(op) | Rvalue::Widen(op) | Rvalue::Narrow(op) => {
                        facts.of(op).cloned()
                    }
                    Rvalue::Aggregate {
                        kind: AggregateKind::Class { class, .. },
                        fields,
                    } if env.ids.kinds.values().any(|k| k == class) => match fields.as_slice() {
                        [field] => facts.ty(field).map(|ty| Known::View {
                            class: *class,
                            ty: ty.clone(),
                        }),
                        _ => None,
                    },
                    _ => None,
                };
                if known.is_some() {
                    facts.0[dest.0] = known;
                    grew = true;
                }
            }
            if !grew {
                return facts;
            }
        }
    }
}

fn load(ty: RealizedTy) -> Rvalue {
    Rvalue::LoadType {
        template: TyTemplate::from(ty),
        scoped_ty: None,
    }
}

fn boolean(value: bool) -> Rvalue {
    Rvalue::Use(Operand::Constant(Constant::Bool(value)))
}

/// Answer what `body` asks of known types. Returns whether anything changed.
pub(crate) fn run(env: &Env<'_>, body: &mut MirFunctionBody, arity: usize) -> bool {
    let facts = Facts::compute(env, body, arity);
    if facts.0.iter().all(Option::is_none) {
        return false;
    }
    let mut changed = false;
    for index in 0..body.blocks.len() {
        for stmt in &mut body.blocks[index].statements {
            if let StatementKind::Assign { value, .. } = &mut stmt.kind
                && let Rvalue::IsType { operand, test } = value
                && let Some(answer) = facts.of(operand).and_then(|known| env.test(known, test))
            {
                *value = boolean(answer);
                changed = true;
            }
        }
        changed |= fold_terminator(env, &facts, body, index);
    }
    changed
}

fn fold_terminator(env: &Env<'_>, facts: &Facts, body: &mut MirFunctionBody, index: usize) -> bool {
    let (destination, target, value): (Place, BlockId, Rvalue) = match &body.blocks[index]
        .terminator
    {
        Some(Terminator::NarrowBind {
            source,
            test,
            destination,
            then_block,
            else_block,
        }) => {
            let Some(answer) = facts.of(source).and_then(|known| env.test(known, test)) else {
                return false;
            };
            if !answer {
                let target = *else_block;
                body.blocks[index].terminator = Some(Terminator::Goto { target });
                return true;
            }
            (
                Place::Local(*destination),
                *then_block,
                Rvalue::Narrow(source.clone()),
            )
        }
        Some(Terminator::HeapCall {
            op:
                CallHeapOp::Fallible(
                    FallibleHeapOp::EqualsStructuralDefault | FallibleHeapOp::EqualsEquals,
                ),
            args,
            destination,
            target,
            ..
        }) => {
            let [lhs, rhs] = args.as_slice() else {
                return false;
            };
            let (Some(lhs), Some(rhs)) = (facts.ty(lhs), facts.ty(rhs)) else {
                return false;
            };
            if lhs != rhs && !(is_rigid(lhs) && is_rigid(rhs)) {
                return false;
            }
            (destination.clone(), *target, boolean(lhs == rhs))
        }
        Some(Terminator::VirtualCall {
            has_trace: false,
            iface,
            method,
            args,
            ntypeargs: 0,
            destination,
            target,
            ..
        }) if Some(iface.name) == env.ids.type_view && method == "as_type" => {
            let [receiver] = args.as_slice() else {
                return false;
            };
            let (Some(Known::Type(ty)) | Some(Known::View { ty, .. })) = facts.of(receiver) else {
                return false;
            };
            (destination.clone(), *target, load(ty.clone()))
        }
        Some(
            call @ Terminator::Call {
                has_trace: false,
                args,
                destination,
                target,
                ..
            },
        ) => {
            let Some(query) = call.direct_callee().and_then(|f| env.ids.queries.get(&f)) else {
                return false;
            };
            let value = match (query, args.as_slice()) {
                (Query::Kind, [receiver]) => facts.ty(receiver).and_then(|ty| {
                    Some(Rvalue::Aggregate {
                        kind: AggregateKind::Class {
                            class: env.view(ty)?,
                            type_arg_templates: Vec::new(),
                            finalizable: false,
                        },
                        fields: vec![receiver.clone()],
                    })
                }),
                (Query::AsType, [receiver]) => match facts.of(receiver) {
                    Some(Known::View { ty, .. }) => Some(load(ty.clone())),
                    _ => None,
                },
                (Query::Implements, [receiver, iface]) => facts
                    .ty(receiver)
                    .zip(facts.ty(iface))
                    .and_then(|(ty, iface)| env.implements(ty, iface))
                    .map(boolean),
                (Query::HasTag, [tag, receiver]) => match (facts.of(receiver), facts.ty(tag)) {
                    (Some(Known::View { ty, .. }), Some(tag)) => env.has_tag(ty, tag).map(boolean),
                    _ => None,
                },
                (Query::ToString, [receiver]) => facts
                    .ty(receiver)
                    .and_then(|ty| display(env, ty))
                    .map(|s| Rvalue::Use(Operand::Constant(Constant::String(s)))),
                _ => None,
            };
            let Some(value) = value else {
                return false;
            };
            (destination.clone(), *target, value)
        }
        _ => return false,
    };

    // A kind view is stored into a local of the `TypeKind` union: build it at
    // its own type first.
    let value = if let Rvalue::Aggregate {
        kind: AggregateKind::Class { class, .. },
        ..
    } = &value
    {
        let view = Local(body.locals.len());
        body.locals.push(LocalDecl {
            name: None,
            ty: RuntimeTy::Class(*class, Box::default()),
            span: None,
            scope_span: None,
            is_captured: false,
            maybe_omitted: false,
            checked_unknown: false,
        });
        push(body, index, Place::Local(view), value);
        Rvalue::Widen(Operand::Copy(Place::Local(view)))
    } else {
        value
    };
    push(body, index, destination, value);
    body.blocks[index].terminator = Some(Terminator::Goto { target });
    true
}

fn push(body: &mut MirFunctionBody, index: usize, destination: Place, value: Rvalue) {
    body.blocks[index].statements.push(Statement {
        kind: StatementKind::Assign { destination, value },
        span: None,
    });
}
