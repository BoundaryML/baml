//! The linker's side of scalar replacement
//! ([`baml_bcu::mir::passes::scalar_replace`]), plus Salsa-free type-change
//! classification (`Use` / `Widen` / `Narrow`)
//! over [`LinkedMirProgram`](crate::LinkedMirProgram).
//!
//! The type-change half is a Salsa-free port of
//! `baml_compiler2_mir::optimize::contract::type_change`.

use std::collections::VecDeque;

use baml_base::{LangPackage, Name};
use baml_bcu::{
    LocalClassDecl, LocalGlobal, LocalTypeDecl, LocalTypeDef, TypeDefId,
    mir::{
        CellId, Constant, Declared, MirFunctionBody, Operand, OperandKind, Place, RealizedTy,
        RuntimeInterface, RuntimeTy, Rvalue, StatementKind, TyTemplate,
        passes::scalar_replace::{self, Instance, InstanceTypes},
    },
};
use baml_type::{
    Freshness, Interface, Literal, ParamTy, RuntimeFunctionParamTy, Ty,
    normalize::{ProjectionStep, TypeContext, WellKnownHead},
};
use rustc_hash::FxHashSet;

use super::{canonicalize_runtime_ty, devirtualize::ImplIndex};
use crate::types::{LinkedMirProgram, PackageIdx, PackageKind};

/// Cached [`TypeDefId`]s for well-known `reflect` interfaces extracted once
/// before parallel O2 optimization.
#[derive(Copy, Clone, Debug, Default)]
pub(crate) struct WellKnownTypes {
    pub(super) any_class: Option<TypeDefId>,
    any_function: Option<TypeDefId>,
}

impl WellKnownTypes {
    pub(crate) fn extract(program: &LinkedMirProgram) -> Self {
        let mut out = Self::default();
        for pkg in &program.packages {
            if pkg.kind != PackageKind::Language(LangPackage::Reflect) {
                continue;
            }
            let start = pkg.type_def_range.start as usize;
            let end = pkg.type_def_range.end as usize;
            for (offset, (_, td)) in program.type_defs[start..end].iter().enumerate() {
                if !td.namespace.is_empty() {
                    continue;
                }
                let id = TypeDefId::new(u32::try_from(start + offset).expect("type id fits u32"));
                if td.name == *WellKnownHead::AnyClass.item().name() {
                    out.any_class = Some(id);
                } else if td.name == *WellKnownHead::AnyFunction.item().name() {
                    out.any_function = Some(id);
                }
            }
        }
        out
    }
}

/// Read-only program-level type environment shared across parallel per-function
/// workers during O2 optimization.
pub(crate) struct LinkedTypeEnv<'a> {
    pub(crate) type_defs: &'a [(PackageIdx, LocalTypeDef)],
    pub(crate) globals: &'a [(PackageIdx, LocalGlobal)],
    pub(crate) impl_index: &'a ImplIndex<'a>,
    pub(crate) well_known: WellKnownTypes,
}

impl TypeContext<TypeDefId> for LinkedTypeEnv<'_> {
    fn well_known(&self, head: WellKnownHead) -> Option<TypeDefId> {
        match head {
            WellKnownHead::AnyClass => self.well_known.any_class,
            WellKnownHead::AnyFunction => self.well_known.any_function,
        }
    }

    fn alias_def(&self, name: &TypeDefId) -> Option<Ty<TypeDefId>> {
        let (_, td) = self.type_defs.get(name.as_usize())?;
        let LocalTypeDecl::RecursiveTypeAlias { definition } = &td.decl else {
            return None;
        };
        Some(Ty::from(definition))
    }

    fn implements_interface(
        &self,
        concrete: &Ty<TypeDefId>,
        interface: &Interface<TypeDefId>,
    ) -> bool {
        let Ok(realized_concrete) = RealizedTy::try_from(concrete) else {
            return false;
        };
        let Some(req_args): Option<Vec<RealizedTy>> = interface
            .generics
            .iter()
            .map(|g| RealizedTy::try_from(g).ok())
            .collect()
        else {
            return false;
        };
        let Some(req_assoc): Option<Vec<(Name, RealizedTy)>> = interface
            .associated_types
            .iter()
            .map(|(n, t)| Some((n.clone(), RealizedTy::try_from(t).ok()?)))
            .collect()
        else {
            return false;
        };
        if matches!(
            self.impl_index.resolve_rule_realized(
                &realized_concrete,
                interface.name,
                &req_args,
                &req_assoc,
                0,
            ),
            super::devirtualize::RuleMatch::Matched(..)
        ) {
            return true;
        }
        // Interfaces with `default implements<T> I for T` (BEP-104, including
        // `baml.ToString`, `ToJson`, `FromJson`, `Equals`) are implemented by
        // every concrete type even without an explicit `impl` rule. Conditional
        // tuple `Compare` stays conservatively false here unless backed by an
        // explicit impl rule.
        if self.interface_has_unconditional_default(interface) {
            return true;
        }
        false
    }

    fn interface_has_unconditional_default(&self, interface: &Interface<TypeDefId>) -> bool {
        interface.generics.is_empty()
            && interface.associated_types.is_empty()
            && self
                .type_defs
                .get(interface.name.as_usize())
                .is_some_and(|(_, td)| {
                    matches!(
                        &td.decl,
                        LocalTypeDecl::Interface(decl) if decl.default_impl.is_some()
                    )
                })
    }

    fn type_var_bound(&self, _param: &ParamTy) -> Vec<Interface<TypeDefId>> {
        Vec::new()
    }

    fn interface_requires(&self, sub: &Interface<TypeDefId>, sup: &Interface<TypeDefId>) -> bool {
        // Walk transitive `requires` on `LocalInterfaceDecl`. For non-generic
        // interfaces (or matching concrete args), check reachability of `sup`.
        let mut visited: FxHashSet<TypeDefId> = FxHashSet::default();
        let mut queue: VecDeque<TypeDefId> = VecDeque::new();
        if sub.generics.is_empty() && sup.generics.is_empty() && sup.associated_types.is_empty() {
            visited.insert(sub.name);
            queue.push_back(sub.name);
            while let Some(cur) = queue.pop_front() {
                let Some((_, td)) = self.type_defs.get(cur.as_usize()) else {
                    continue;
                };
                let LocalTypeDecl::Interface(decl) = &td.decl else {
                    continue;
                };
                for req in &decl.requires {
                    if req.generics.is_empty() && req.associated_types.is_empty() {
                        if req.name == sup.name {
                            return true;
                        }
                        if visited.insert(req.name) {
                            queue.push_back(req.name);
                        }
                    }
                }
            }
        }
        false
    }

    fn enum_variants(&self, name: &TypeDefId) -> Option<Vec<Name>> {
        let (_, td) = self.type_defs.get(name.as_usize())?;
        let LocalTypeDecl::Enum(decl) = &td.decl else {
            return None;
        };
        Some(decl.variants.iter().map(|v| v.name.clone()).collect())
    }

    fn associated_type_bound(
        &self,
        _interface: &Interface<TypeDefId>,
        _assoc: Name,
    ) -> Vec<Interface<TypeDefId>> {
        Vec::new()
    }

    fn project(
        &self,
        base: &Ty<TypeDefId>,
        interface: &Interface<TypeDefId>,
        member: &Name,
        _fuel: u32,
    ) -> ProjectionStep<TypeDefId> {
        let Ok(realized_base) = RealizedTy::try_from(base) else {
            return ProjectionStep::Opaque;
        };
        let Some(req_args): Option<Vec<RealizedTy>> = interface
            .generics
            .iter()
            .map(|g| RealizedTy::try_from(g).ok())
            .collect()
        else {
            return ProjectionStep::Opaque;
        };
        let Some(req_assoc): Option<Vec<(Name, RealizedTy)>> = interface
            .associated_types
            .iter()
            .map(|(n, t)| Some((n.clone(), RealizedTy::try_from(t).ok()?)))
            .collect()
        else {
            return ProjectionStep::Opaque;
        };
        match self.impl_index.reduce_projection(
            &realized_base,
            interface.name,
            &req_args,
            &req_assoc,
            member,
        ) {
            Some(reduced) => ProjectionStep::Reduced(Ty::from(&reduced)),
            None => ProjectionStep::Opaque,
        }
    }
}

pub(super) fn run(env: &LinkedTypeEnv<'_>, body: &mut MirFunctionBody, arity: usize) -> bool {
    scalar_replace::run(&mut Instances(env), body, arity)
}

struct Instances<'a, 'e>(&'a LinkedTypeEnv<'e>);

impl Instances<'_, '_> {
    fn class(&self, class: TypeDefId) -> Option<&LocalClassDecl> {
        match &self.0.type_defs.get(class.as_usize())?.1.decl {
            LocalTypeDecl::Class(class) => Some(class),
            _ => None,
        }
    }

    fn declared(&self, instance: Instance<'_>, field: usize) -> Option<&RuntimeTy> {
        Some(&self.class(instance.class)?.fields.get(field)?.ty)
    }
}

impl InstanceTypes for Instances<'_, '_> {
    /// Finalizers (BEP-042 `cleanup`) and host media classes are observable
    /// heap objects. The class table settles which have one, so a
    /// construction's own conservative flag is not needed.
    fn replaceable(&self, class: TypeDefId, _finalizable: bool) -> Option<usize> {
        let class = self.class(class)?;
        (class.cleanup.is_none() && class.media.is_none()).then_some(class.fields.len())
    }

    fn declared_primitive(&self, instance: Instance<'_>, field: usize) -> Option<RuntimeTy> {
        self.declared(instance, field)
            .filter(|ty| matches!(ty, RuntimeTy::Int | RuntimeTy::Float | RuntimeTy::Bool))
            .cloned()
    }

    fn declared_unknown(&self, instance: Instance<'_>, field: usize) -> bool {
        matches!(self.declared(instance, field), Some(RuntimeTy::Unknown))
    }

    /// The class arguments come from the instance's declared type first (which
    /// states both `Box<int>` and a symbolic `Box<T>`), then from its
    /// constructions.
    fn field_ty(&mut self, instance: Instance<'_>, field: usize) -> Option<RuntimeTy> {
        let class = self.class(instance.class)?;
        let declared = class.fields.get(field)?;
        let generics = class.generic_param_count as usize;
        let ty = instance.ty.strip_null();
        let args = match &ty {
            RuntimeTy::Class(id, args) if *id == instance.class && args.len() == generics => {
                args.as_ref()
            }
            _ => instance.type_args.filter(|args| args.len() == generics)?,
        };
        instantiate_field_ty(self.0, class, declared, args)
    }

    fn slot_ty(&self, ty: RuntimeTy) -> RuntimeTy {
        canonicalize_runtime_ty(ty)
    }

    fn moved(
        &self,
        declared: Declared<'_>,
        destination: &Place,
        operand: &Operand,
    ) -> Option<Rvalue> {
        let from = operand_declared_ty(self.0, declared, operand)?;
        let to = place_ty(self.0, declared, destination)?;
        Some(type_change(self.0, operand.clone(), &from, &to))
    }
}

/// Make each `narrow` or `widen` that no longer changes a type a plain `use`,
/// and each `narrow` of a constant a `widen` (matching
/// `baml_compiler2_mir::optimize::settle_type_changes`). Returns `true` if any
/// statement was rewritten.
pub(super) fn settle_type_changes(env: &LinkedTypeEnv<'_>, body: &mut MirFunctionBody) -> bool {
    let mut changed = false;
    for block in 0..body.blocks.len() {
        for index in 0..body.blocks[block].statements.len() {
            let StatementKind::Assign {
                destination,
                value: Rvalue::Narrow(operand) | Rvalue::Widen(operand),
            } = &body.blocks[block].statements[index].kind
            else {
                continue;
            };
            let is_narrow = matches!(
                body.blocks[block].statements[index].kind,
                StatementKind::Assign {
                    value: Rvalue::Narrow(_),
                    ..
                }
            );
            let declared = body.declared();
            let Some(to) = place_ty(env, declared, destination) else {
                continue;
            };
            let settled = match operand {
                Operand::Constant(constant) => {
                    let Some(fits) = constant_fits(env, constant, &to) else {
                        continue;
                    };
                    let subtype_ok = constant_ty(env, constant)
                        .is_some_and(|cty| env.is_subtype(&Ty::from(&cty), &Ty::from(&to)));
                    if is_narrow {
                        if !subtype_ok {
                            continue;
                        }
                        if fits {
                            Rvalue::Use(operand.clone())
                        } else {
                            Rvalue::Widen(operand.clone())
                        }
                    } else if fits && subtype_ok {
                        Rvalue::Use(operand.clone())
                    } else {
                        continue;
                    }
                }
                Operand::Copy(_) | Operand::Move(_) => {
                    match operand_declared_ty(env, declared, operand) {
                        Some(from) if same_type(&from, &to) => Rvalue::Use(operand.clone()),
                        _ => continue,
                    }
                }
            };
            if let StatementKind::Assign { value, .. } =
                &mut body.blocks[block].statements[index].kind
            {
                *value = settled;
                changed = true;
            }
        }
    }
    changed
}

/// Instantiate a class field's type at `args` (parallel to the class's generic
/// parameters). Returns `None` if `field.template` contains an unresolved
/// `TypeArgRef` out of bounds of `args` or a ground associated-type projection
/// that cannot be reduced.
fn instantiate_field_ty(
    env: &LinkedTypeEnv<'_>,
    class_decl: &LocalClassDecl,
    field: &baml_bcu::LocalClassField,
    args: &[RuntimeTy],
) -> Option<RuntimeTy> {
    if class_decl.generic_param_count == 0 {
        let mut has_ref = false;
        field
            .template
            .for_each_type_arg_ref(&mut |_| has_ref = true);
        if !has_ref {
            return Some(canonicalize_runtime_ty(field.ty.clone()));
        }
    }
    let mut out_of_bounds = false;
    field.template.for_each_type_arg_ref(&mut |slot| {
        if (slot as usize) >= args.len() {
            out_of_bounds = true;
        }
    });
    if out_of_bounds {
        return None;
    }
    let instantiated = substitute_template_to_runtime(env, &field.template, args)?;
    Some(canonicalize_runtime_ty(instantiated))
}

fn substitute_template_to_runtime(
    env: &LinkedTypeEnv<'_>,
    template: &TyTemplate,
    args: &[RuntimeTy],
) -> Option<RuntimeTy> {
    match template {
        TyTemplate::TypeArgRef(slot) => args.get(*slot as usize).cloned(),
        TyTemplate::List(inner) => Some(RuntimeTy::List(Box::new(substitute_template_to_runtime(
            env, inner, args,
        )?))),
        TyTemplate::Map { key, value } => Some(RuntimeTy::Map {
            key: Box::new(substitute_template_to_runtime(env, key, args)?),
            value: Box::new(substitute_template_to_runtime(env, value, args)?),
        }),
        TyTemplate::Union(parts) => {
            let mut out = Vec::with_capacity(parts.len());
            for part in parts {
                out.push(substitute_template_to_runtime(env, part, args)?);
            }
            Some(super::normalize_runtime_union(out))
        }
        TyTemplate::Tuple(parts) => {
            let mut out = Vec::with_capacity(parts.len());
            for part in parts {
                out.push(substitute_template_to_runtime(env, part, args)?);
            }
            Some(RuntimeTy::Tuple(out.into_boxed_slice()))
        }
        TyTemplate::Class(id, targs) => {
            let mut out = Vec::with_capacity(targs.len());
            for arg in targs {
                out.push(substitute_template_to_runtime(env, arg, args)?);
            }
            Some(RuntimeTy::Class(*id, out.into_boxed_slice()))
        }
        TyTemplate::Interface(id, targs, assoc) => {
            let mut out_args = Vec::with_capacity(targs.len());
            for arg in targs {
                out_args.push(substitute_template_to_runtime(env, arg, args)?);
            }
            let mut out_assoc = Vec::with_capacity(assoc.len());
            for (name, ty) in assoc {
                out_assoc.push((name.clone(), substitute_template_to_runtime(env, ty, args)?));
            }
            Some(RuntimeTy::Interface(
                *id,
                out_args.into_boxed_slice(),
                out_assoc.into_boxed_slice(),
            ))
        }
        TyTemplate::Function {
            params,
            ret,
            throws,
        } => {
            let mut out_params = Vec::with_capacity(params.len());
            for p in params {
                out_params.push(RuntimeFunctionParamTy {
                    name: p.name.clone(),
                    ty: substitute_template_to_runtime(env, &p.ty, args)?,
                    mode: p.mode,
                });
            }
            Some(RuntimeTy::Function {
                params: out_params.into_boxed_slice(),
                ret: Box::new(substitute_template_to_runtime(env, ret, args)?),
                throws: Box::new(substitute_template_to_runtime(env, throws, args)?),
            })
        }
        TyTemplate::Future(value, error) => Some(RuntimeTy::Future(
            Box::new(substitute_template_to_runtime(env, value, args)?),
            Box::new(substitute_template_to_runtime(env, error, args)?),
        )),
        TyTemplate::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => {
            let new_base = substitute_template_to_runtime(env, base, args)?;
            let mut new_generics = Vec::with_capacity(interface.generics.len());
            for g in &interface.generics {
                new_generics.push(substitute_template_to_runtime(env, g, args)?);
            }
            let mut new_assoc = Vec::with_capacity(interface.associated_types.len());
            for (n, t) in &interface.associated_types {
                new_assoc.push((n.clone(), substitute_template_to_runtime(env, t, args)?));
            }
            if let Ok(realized_base) = RealizedTy::try_from(new_base.clone()) {
                let realized_generics = new_generics
                    .iter()
                    .map(|g| RealizedTy::try_from(g.clone()).ok())
                    .collect::<Option<Vec<_>>>()?;
                let realized_assoc = new_assoc
                    .iter()
                    .map(|(n, t)| Some((n.clone(), RealizedTy::try_from(t.clone()).ok()?)))
                    .collect::<Option<Vec<_>>>()?;
                return env
                    .impl_index
                    .reduce_projection(
                        &realized_base,
                        interface.name,
                        &realized_generics,
                        &realized_assoc,
                        member,
                    )
                    .map(RuntimeTy::from);
            }
            Some(RuntimeTy::AssociatedTypeProjection {
                base: Box::new(new_base),
                interface: Box::new(RuntimeInterface::new(
                    interface.name,
                    new_generics.into_boxed_slice(),
                    new_assoc.into_boxed_slice(),
                )),
                member: member.clone(),
            })
        }
        other => RealizedTy::try_from(other.clone())
            .ok()
            .map(RuntimeTy::from),
    }
}

// ============================================================================
// Salsa-free type-change & place/operand type queries
// ============================================================================

fn operand_kind(ty: &RuntimeTy) -> Option<OperandKind> {
    match ty {
        RuntimeTy::Int => Some(OperandKind::Int),
        RuntimeTy::Bigint => Some(OperandKind::Bigint),
        RuntimeTy::Float => Some(OperandKind::Float),
        RuntimeTy::String => Some(OperandKind::String),
        RuntimeTy::Bool => Some(OperandKind::Bool),
        RuntimeTy::Literal(literal, _) => Some(match literal {
            Literal::Int(_) => OperandKind::Int,
            Literal::Bigint(_) => OperandKind::Bigint,
            Literal::Float(_) => OperandKind::Float,
            Literal::String(_) => OperandKind::String,
            Literal::Bool(_) => OperandKind::Bool,
        }),
        RuntimeTy::Union(members) => {
            let mut kinds = members.iter().map(operand_kind);
            let first = kinds.next()??;
            kinds.all(|kind| kind == Some(first)).then_some(first)
        }
        _ => None,
    }
}

fn enum_of(ty: &RuntimeTy) -> Option<TypeDefId> {
    match ty {
        RuntimeTy::Enum(id) | RuntimeTy::EnumVariant(id, _) => Some(*id),
        RuntimeTy::Union(members) => {
            let mut enums = members.iter().map(enum_of);
            let first = enums.next()??;
            enums.all(|id| id == Some(first)).then_some(first)
        }
        _ => None,
    }
}

fn strip_required_param_names(ty: &RuntimeTy) -> RuntimeTy {
    match ty {
        RuntimeTy::Function {
            params,
            ret,
            throws,
        } => RuntimeTy::Function {
            params: params
                .iter()
                .map(|p| RuntimeFunctionParamTy {
                    name: p.name.clone().filter(|_| p.is_optional()),
                    ty: strip_required_param_names(&p.ty),
                    mode: p.mode,
                })
                .collect(),
            ret: Box::new(strip_required_param_names(ret)),
            throws: Box::new(strip_required_param_names(throws)),
        },
        RuntimeTy::List(inner) => RuntimeTy::List(Box::new(strip_required_param_names(inner))),
        RuntimeTy::Map { key, value } => RuntimeTy::Map {
            key: Box::new(strip_required_param_names(key)),
            value: Box::new(strip_required_param_names(value)),
        },
        RuntimeTy::Union(members) => {
            RuntimeTy::Union(members.iter().map(strip_required_param_names).collect())
        }
        RuntimeTy::Tuple(members) => {
            RuntimeTy::Tuple(members.iter().map(strip_required_param_names).collect())
        }
        RuntimeTy::Class(id, args) => {
            RuntimeTy::Class(*id, args.iter().map(strip_required_param_names).collect())
        }
        RuntimeTy::Interface(id, args, assoc) => RuntimeTy::Interface(
            *id,
            args.iter().map(strip_required_param_names).collect(),
            assoc
                .iter()
                .map(|(n, t)| (n.clone(), strip_required_param_names(t)))
                .collect(),
        ),
        RuntimeTy::Future(val, err) => RuntimeTy::Future(
            Box::new(strip_required_param_names(val)),
            Box::new(strip_required_param_names(err)),
        ),
        RuntimeTy::AssociatedTypeProjection {
            base,
            interface,
            member,
        } => RuntimeTy::AssociatedTypeProjection {
            base: Box::new(strip_required_param_names(base)),
            interface: Box::new(RuntimeInterface::new(
                interface.name,
                interface
                    .generics
                    .iter()
                    .map(strip_required_param_names)
                    .collect(),
                interface
                    .associated_types
                    .iter()
                    .map(|(n, t)| (n.clone(), strip_required_param_names(t)))
                    .collect(),
            )),
            member: member.clone(),
        },
        _ => ty.clone(),
    }
}

fn same_type(a: &RuntimeTy, b: &RuntimeTy) -> bool {
    a == b
        || strip_required_param_names(&canonicalize_runtime_ty(a.clone()))
            == strip_required_param_names(&canonicalize_runtime_ty(b.clone()))
}

fn constant_fits(env: &LinkedTypeEnv<'_>, constant: &Constant, ty: &RuntimeTy) -> Option<bool> {
    let kind = match constant {
        Constant::Int(_) => OperandKind::Int,
        Constant::Bigint(_) => OperandKind::Bigint,
        Constant::Float(_) => OperandKind::Float,
        Constant::String(_) => OperandKind::String,
        Constant::Bool(_) => OperandKind::Bool,
        Constant::Null => return Some(matches!(ty, RuntimeTy::Null)),
        Constant::EnumVariant { enum_ref, .. } => {
            return Some(enum_of(ty) == Some(*enum_ref));
        }
        _ => {
            let own =
                operand_declared_ty(env, Declared::NONE, &Operand::Constant(constant.clone()))?;
            return Some(same_type(&own, ty));
        }
    };
    Some(operand_kind(ty) == Some(kind))
}

/// Exact value type of a constant: literal type for int/string/bool, variant
/// type for enum variants, else the constant's declared type.
fn constant_ty(env: &LinkedTypeEnv<'_>, constant: &Constant) -> Option<RuntimeTy> {
    let literal = match constant {
        Constant::Int(value) => Literal::Int(*value),
        Constant::String(value) => Literal::String(value.clone()),
        Constant::Bool(value) => Literal::Bool(*value),
        Constant::EnumVariant { enum_ref, index } => {
            let (_, td) = env.type_defs.get(enum_ref.as_usize())?;
            let LocalTypeDecl::Enum(decl) = &td.decl else {
                return None;
            };
            let variant = decl.variants.get(usize::try_from(*index).ok()?)?;
            return Some(RuntimeTy::EnumVariant(*enum_ref, variant.name.clone()));
        }
        _ => {
            return operand_declared_ty(env, Declared::NONE, &Operand::Constant(constant.clone()));
        }
    };
    Some(RuntimeTy::Literal(literal, Freshness::Regular))
}

fn operand_declared_ty(
    env: &LinkedTypeEnv<'_>,
    declared: Declared<'_>,
    operand: &Operand,
) -> Option<RuntimeTy> {
    match operand {
        Operand::Copy(place) | Operand::Move(place) => place_ty(env, declared, place),
        Operand::Constant(constant) => match constant {
            Constant::Int(_) => Some(RuntimeTy::Int),
            Constant::Bigint(_) => Some(RuntimeTy::Bigint),
            Constant::Float(_) => Some(RuntimeTy::Float),
            Constant::String(_) => Some(RuntimeTy::String),
            Constant::Bool(_) => Some(RuntimeTy::Bool),
            Constant::Null => Some(RuntimeTy::Null),
            Constant::EnumVariant { enum_ref, .. } => Some(RuntimeTy::Enum(*enum_ref)),
            Constant::GlobalItem(global_id) => env
                .globals
                .get(global_id.as_usize())
                .map(|(_, g)| g.ty.clone()),
            Constant::OmittedArg
            | Constant::Function(_)
            | Constant::GenericFunction { .. }
            | Constant::GlobalInitializer(_) => None,
        },
    }
}

fn place_ty(env: &LinkedTypeEnv<'_>, declared: Declared<'_>, place: &Place) -> Option<RuntimeTy> {
    match place {
        Place::Local(local) | Place::Deref(CellId::Local(local)) => {
            declared.locals.get(local.0).map(|d| d.ty.clone())
        }
        Place::Deref(CellId::Capture(capture)) => declared.captures.get(*capture)?.clone(),
        Place::Capture(_) => None,
        Place::Index { base, .. } => match place_ty(env, declared, base)? {
            RuntimeTy::List(element) => Some(*element),
            RuntimeTy::Map { value, .. } => Some(*value),
            RuntimeTy::Uint8Array => Some(RuntimeTy::Int),
            _ => None,
        },
        Place::Field { base, field } => match place_ty(env, declared, base)?.strip_null() {
            RuntimeTy::Tuple(elements) => elements.get(*field).cloned(),
            RuntimeTy::Class(class_id, args) => {
                let (_, td) = env.type_defs.get(class_id.as_usize())?;
                let LocalTypeDecl::Class(class_decl) = &td.decl else {
                    return None;
                };
                let declared_field = class_decl.fields.get(*field)?;
                if args.len() != class_decl.generic_param_count as usize {
                    return None;
                }
                instantiate_field_ty(env, class_decl, declared_field, &args)
            }
            _ => None,
        },
    }
}

fn type_change(
    env: &LinkedTypeEnv<'_>,
    operand: Operand,
    from: &RuntimeTy,
    to: &RuntimeTy,
) -> Rvalue {
    if let Operand::Constant(constant) = &operand {
        return match constant_fits(env, constant, to) {
            Some(false) => Rvalue::Widen(operand),
            _ => Rvalue::Use(operand),
        };
    }
    if same_type(from, to) {
        Rvalue::Use(operand)
    } else if !matches!(from, RuntimeTy::Unknown) && env.is_subtype(&Ty::from(from), &Ty::from(to))
    {
        Rvalue::Widen(operand)
    } else {
        Rvalue::Narrow(operand)
    }
}
