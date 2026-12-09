//! Scalar replacement of class instances that never leave their function,
//! plus Salsa-free type-change classification (`Use` / `Widen` / `Narrow`)
//! over [`LinkedMirProgram`](crate::LinkedMirProgram).
//!
//! Pure, Salsa-free port of `baml_compiler2_mir::optimize::scalar_replace` and
//! `baml_compiler2_mir::optimize::contract::type_change`.

use std::collections::VecDeque;

use baml_base::{LangPackage, Name};
use baml_bcu::{
    LocalClassDecl, LocalGlobal, LocalTypeDecl, LocalTypeDef, TypeDefId,
    mir::{
        AggregateKind, BlockId, CellId, Constant, Declared, Local, LocalDecl, MirFunctionBody,
        Operand, OperandKind, Place, RealizedTy, RuntimeInterface, RuntimeTy, Rvalue, Statement,
        StatementKind, Terminator, TyTemplate,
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
    any_class: Option<TypeDefId>,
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
        if self
            .impl_index
            .resolve_rule_realized(&realized_concrete, interface.name, &req_args, &req_assoc, 0)
            .is_some()
        {
            return true;
        }
        // Unconditional structural language interfaces (`ToString`, `ToJson`,
        // `FromJson`, `Equals`) are implemented by every concrete type even
        // without an explicit `impl` rule. Conditional ones (`Hash`, `Compare`)
        // stay conservatively false here unless backed by an explicit impl rule.
        if req_args.is_empty()
            && req_assoc.is_empty()
            && let Some((_, td)) = self.type_defs.get(interface.name.as_usize())
            && let LocalTypeDecl::Interface(decl) = &td.decl
            && let Some((kind, _)) = decl.structural_default
            && !kind.is_conditional()
        {
            return true;
        }
        false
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

/// Replace every non-escaping instance in `body` with one local per field.
/// Returns `true` if at least one instance was replaced.
pub(super) fn run(env: &LinkedTypeEnv<'_>, body: &mut MirFunctionBody, arity: usize) -> bool {
    let mut changed = false;
    while replace_once(env, body, arity) {
        changed = true;
    }
    changed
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

fn replace_once(env: &LinkedTypeEnv<'_>, body: &mut MirFunctionBody, arity: usize) -> bool {
    let Some(mut groups) = Groups::find(env, body, arity) else {
        return false;
    };
    groups.find_escapes(body);
    if groups.objects.iter().flatten().all(|object| object.escaped) {
        return false;
    }
    groups.rewrite(env, body)
}

/// An instance the body builds into a root local.
struct Object {
    class: TypeDefId,
    /// Slot count of `class`.
    fields: usize,
    /// Common concrete type-arg templates across all `AggregateKind::Class`
    /// constructions of this root, if all constructions agree and are concrete.
    concrete_args: Option<Vec<RuntimeTy>>,
    /// The locals that alias the root.
    aliases: Vec<Local>,
    /// Per slot: whether the body stores to it after construction.
    written: Vec<bool>,
    /// Whether some mention of a member is not a field access.
    escaped: bool,
}

struct Groups {
    /// Per local: the instance it is a root of.
    objects: Vec<Option<Object>>,
    /// Per local: the root of the group it belongs to. A root is its own.
    root: Vec<Option<Local>>,
    /// Per alias: the local its defining copy reads.
    source: Vec<Option<Local>>,
}

impl Groups {
    fn find(env: &LinkedTypeEnv<'_>, body: &MirFunctionBody, arity: usize) -> Option<Self> {
        let n = body.locals.len();
        // Whole-local definitions; a store to a projection is not one.
        let mut defs = vec![0usize; n];
        let mut built = vec![0usize; n];
        let mut class: Vec<Option<TypeDefId>> = vec![None; n];
        let mut one_class = vec![true; n];
        // Track concrete `AggregateKind::Class::type_arg_templates` across constructions.
        let mut agg_args: Vec<Option<Option<Vec<RuntimeTy>>>> = vec![None; n];
        let mut copied: Vec<Option<Local>> = vec![None; n];

        for (_, landing) in body.handlers() {
            defs[landing.error_local.0] += 1;
            defs[landing.context_local.0] += 1;
        }
        for block in &body.blocks {
            for statement in &block.statements {
                match &statement.kind {
                    StatementKind::Assign {
                        destination: Place::Local(local),
                        value,
                    } => {
                        defs[local.0] += 1;
                        match value {
                            Rvalue::Aggregate {
                                kind:
                                    AggregateKind::Class {
                                        class: built_as,
                                        type_arg_templates,
                                        ..
                                    },
                                ..
                            } => {
                                built[local.0] += 1;
                                one_class[local.0] &= class[local.0]
                                    .replace(*built_as)
                                    .is_none_or(|c| c == *built_as);
                                let parsed: Option<Vec<RuntimeTy>> = type_arg_templates
                                    .iter()
                                    .map(|t| {
                                        RealizedTy::try_from(t.clone()).ok().map(RuntimeTy::from)
                                    })
                                    .collect();
                                match &mut agg_args[local.0] {
                                    slot @ None => *slot = Some(parsed),
                                    Some(existing) => {
                                        if *existing != parsed {
                                            *existing = None;
                                        }
                                    }
                                }
                            }
                            value => {
                                if let Some(source) = value.moved_local() {
                                    copied[local.0] = Some(source);
                                }
                            }
                        }
                    }
                    StatementKind::FreshCell { local, .. } => defs[local.0] += 1,
                    _ => {}
                }
            }
            match &block.terminator {
                Some(Terminator::NarrowBind { destination, .. }) => defs[destination.0] += 1,
                Some(terminator) => {
                    if let Some(Place::Local(local)) = terminator_destination(terminator) {
                        defs[local.0] += 1;
                    }
                }
                None => {}
            }
        }
        if built.iter().all(|&count| count == 0) {
            return None;
        }

        let eligible = |local: usize| local > arity && !body.locals[local].is_captured;
        let mut objects: Vec<Option<Object>> = (0..n).map(|_| None).collect();
        for local in 0..n {
            let Some(class_id) = class[local] else {
                continue;
            };
            if !eligible(local) || built[local] != defs[local] || !one_class[local] {
                continue;
            }
            let Some((_, td)) = env.type_defs.get(class_id.as_usize()) else {
                continue;
            };
            let LocalTypeDecl::Class(class_decl) = &td.decl else {
                continue;
            };
            // Finalizers (BEP-042 `cleanup`) and host media classes are observable
            // heap objects and must not be scalar-replaced.
            if class_decl.cleanup.is_some() || class_decl.media.is_some() {
                continue;
            }
            let fields = class_decl.fields.len();
            objects[local] = Some(Object {
                class: class_id,
                fields,
                concrete_args: agg_args[local].take().flatten(),
                aliases: Vec::new(),
                written: vec![false; fields],
                escaped: false,
            });
        }

        let mut root: Vec<Option<Local>> = (0..n)
            .map(|local| objects[local].is_some().then_some(Local(local)))
            .collect();
        let mut source: Vec<Option<Local>> = vec![None; n];
        let alias = |local: usize| eligible(local) && defs[local] == 1 && copied[local].is_some();
        for local in 0..n {
            if !alias(local) {
                continue;
            }
            let mut at = local;
            let mut steps = 0;
            while alias(at) && steps <= n {
                at = copied[at].map_or(at, |next| next.0);
                steps += 1;
            }
            if objects[at].is_some() && steps <= n {
                root[local] = Some(Local(at));
                source[local] = copied[local];
                if let Some(object) = &mut objects[at] {
                    object.aliases.push(Local(local));
                }
            }
        }
        Some(Self {
            objects,
            root,
            source,
        })
    }

    fn is_alias(&self, local: Local) -> bool {
        self.source[local.0].is_some()
    }

    fn transfer(&self, statement: &StatementKind, valid: &mut [bool]) {
        let StatementKind::Assign {
            destination: Place::Local(local),
            ..
        } = statement
        else {
            return;
        };
        if let Some(object) = &self.objects[local.0] {
            for alias in &object.aliases {
                valid[alias.0] = false;
            }
        } else if let Some(source) = self.source[local.0] {
            valid[local.0] = !self.is_alias(source) || valid[source.0];
        }
    }

    fn valid_aliases(&self, body: &MirFunctionBody) -> Vec<Option<Vec<bool>>> {
        fn join(
            target: BlockId,
            state: &[bool],
            entries: &mut [Option<Vec<bool>>],
            work: &mut VecDeque<BlockId>,
        ) {
            let changed = match &mut entries[target.0] {
                Some(entry) => {
                    let mut changed = false;
                    for (mine, theirs) in entry.iter_mut().zip(state) {
                        changed |= *mine && !*theirs;
                        *mine &= *theirs;
                    }
                    changed
                }
                entry @ None => {
                    *entry = Some(state.to_vec());
                    true
                }
            };
            if changed {
                work.push_back(target);
            }
        }

        let mut entries: Vec<Option<Vec<bool>>> = vec![None; body.blocks.len()];
        if self.source.iter().all(Option::is_none) {
            return entries;
        }
        let mut work = VecDeque::new();
        join(
            body.entry,
            &vec![false; body.locals.len()],
            &mut entries,
            &mut work,
        );
        while let Some(id) = work.pop_front() {
            let block = &body.blocks[id.0];
            let mut state = entries[id.0].clone().unwrap_or_default();
            if let Some(handler) = block.unwind {
                join(handler, &state, &mut entries, &mut work);
            }
            for statement in &block.statements {
                self.transfer(&statement.kind, &mut state);
                if let Some(handler) = block.unwind {
                    join(handler, &state, &mut entries, &mut work);
                }
            }
            for successor in block.terminator.iter().flat_map(Terminator::successors) {
                join(successor, &state, &mut entries, &mut work);
            }
        }
        entries
    }

    fn find_escapes(&mut self, body: &mut MirFunctionBody) {
        let entries = self.valid_aliases(body);
        for block in &mut body.blocks {
            let mut valid = entries[block.id.0]
                .clone()
                .unwrap_or_else(|| vec![true; self.root.len()]);
            for statement in &mut block.statements {
                match &mut statement.kind {
                    StatementKind::Assign {
                        destination: Place::Local(local),
                        value: Rvalue::Aggregate { fields, .. },
                    } if self.objects[local.0].is_some() => {
                        if self.objects[local.0]
                            .as_ref()
                            .is_some_and(|object| object.fields != fields.len())
                        {
                            self.leak(*local);
                        }
                        for field in fields {
                            visit_operand(field, &mut |place, access| {
                                self.mention(place, Some(access), &valid);
                            });
                        }
                    }
                    StatementKind::Assign {
                        destination: Place::Local(local),
                        value: Rvalue::Use(_) | Rvalue::Narrow(_) | Rvalue::Widen(_),
                    } if self.is_alias(*local) => {}
                    StatementKind::Drop(Place::Local(local)) if self.root[local.0].is_some() => {}
                    kind => visit_statement(kind, &mut |place, access| {
                        self.mention(place, Some(access), &valid);
                    }),
                }
                self.transfer(&statement.kind, &mut valid);
            }
            if let Some(terminator) = &mut block.terminator {
                visit_terminator(terminator, &mut |place, access| {
                    self.mention(place, Some(access), &valid);
                });
            }
        }
    }

    fn mention(&mut self, place: &Place, access: Option<Access>, valid: &[bool]) {
        match place {
            Place::Local(local) => self.leak(*local),
            Place::Capture(_) => {}
            Place::Deref(cell) => {
                if let Some(local) = cell.local() {
                    self.leak(local);
                }
            }
            Place::Field { base, field } => {
                let member = match &**base {
                    Place::Local(local) => self.root[local.0].map(|root| (*local, root)),
                    _ => None,
                };
                let Some((local, root)) = member else {
                    return self.mention(base, None, valid);
                };
                let current = !self.is_alias(local) || valid[local.0];
                let Some(object) = &mut self.objects[root.0] else {
                    return;
                };
                if !current || *field >= object.fields {
                    object.escaped = true;
                } else if access == Some(Access::Write) {
                    object.written[*field] = true;
                }
            }
            Place::Index { base, index, .. } => {
                self.leak(*index);
                self.mention(base, None, valid);
            }
        }
    }

    fn leak(&mut self, local: Local) {
        if let Some(root) = self.root[local.0]
            && let Some(object) = &mut self.objects[root.0]
        {
            object.escaped = true;
        }
    }

    fn rewrite(&self, env: &LinkedTypeEnv<'_>, body: &mut MirFunctionBody) -> bool {
        let n = body.locals.len();
        let mut replaced: Vec<Option<Local>> = self
            .root
            .iter()
            .map(|root| {
                root.filter(|root| {
                    self.objects[root.0]
                        .as_ref()
                        .is_some_and(|object| !object.escaped)
                })
            })
            .collect();

        let mut initial: Vec<Vec<Initial>> = (0..n)
            .map(|local| match (&self.objects[local], replaced[local]) {
                (Some(object), Some(_)) => vec![Initial::Unseen; object.fields],
                _ => Vec::new(),
            })
            .collect();
        for statement in body.blocks.iter().flat_map(|block| &block.statements) {
            if let StatementKind::Assign {
                destination: Place::Local(local),
                value: Rvalue::Aggregate { fields, .. },
            } = &statement.kind
                && replaced[local.0] == Some(*local)
            {
                for (initial, field) in initial[local.0].iter_mut().zip(fields) {
                    initial.merge(operand_initial_ty(&body.locals, field));
                }
            }
        }

        let mut slot_tys: Vec<Vec<(RuntimeTy, bool)>> = vec![Vec::new(); n];
        for root in 0..n {
            let (Some(object), Some(_)) = (&self.objects[root], replaced[root]) else {
                continue;
            };
            let Some((_, td)) = env.type_defs.get(object.class.as_usize()) else {
                continue;
            };
            let LocalTypeDecl::Class(class_decl) = &td.decl else {
                continue;
            };
            // Obtain class generic arguments from `root`'s declared type first
            // (which handles both concrete `Box<int>` and symbolic `Box<T>`),
            // falling back to concrete `AggregateKind::Class::type_arg_templates`.
            let expected_generics = class_decl.generic_param_count as usize;
            let stripped_root = body.locals[root].ty.strip_null();
            let class_args: Option<&[RuntimeTy]> = match &stripped_root {
                RuntimeTy::Class(id, args)
                    if *id == object.class && args.len() == expected_generics =>
                {
                    Some(args.as_ref())
                }
                _ => object
                    .concrete_args
                    .as_deref()
                    .filter(|args| args.len() == expected_generics),
            };
            let tys: Option<Vec<(RuntimeTy, bool)>> = initial[root]
                .iter()
                .enumerate()
                .map(|(field_idx, init)| {
                    let declared_field = class_decl.fields.get(field_idx);
                    match (init, declared_field) {
                        // Only the constructions store here, so the slot holds what they hold.
                        (Initial::Known(ty), _) if !object.written[field_idx] => Some((
                            ty.clone(),
                            matches!(ty, RuntimeTy::Unknown)
                                && declared_field
                                    .is_some_and(|f| matches!(f.ty, RuntimeTy::Unknown)),
                        )),
                        // A later store is checked against the declared primitive type.
                        (Initial::Known(ty), Some(declared_field))
                            if matches!(
                                (&declared_field.ty, ty),
                                (RuntimeTy::Int, RuntimeTy::Int)
                                    | (RuntimeTy::Float, RuntimeTy::Float)
                                    | (RuntimeTy::Bool, RuntimeTy::Bool)
                            ) =>
                        {
                            Some((ty.clone(), false))
                        }
                        (_, Some(declared_field)) => {
                            let args = class_args?;
                            let ty = instantiate_field_ty(env, class_decl, declared_field, args)?;
                            let checked_unknown = matches!(ty, RuntimeTy::Unknown);
                            Some((ty, checked_unknown))
                        }
                        (_, None) => None,
                    }
                })
                .collect();
            match tys {
                Some(tys) => slot_tys[root] = tys,
                None => {
                    for member in &mut replaced {
                        if *member == Some(Local(root)) {
                            *member = None;
                        }
                    }
                }
            }
        }
        if replaced.iter().all(Option::is_none) {
            return false;
        }

        let mut slots: Vec<Vec<Local>> = vec![Vec::new(); n];
        for (root, tys) in slot_tys.into_iter().enumerate() {
            if replaced[root] != Some(Local(root)) {
                continue;
            }
            for (ty, checked_unknown) in tys {
                slots[root].push(Local(body.locals.len()));
                body.locals.push(LocalDecl {
                    name: None,
                    ty: canonicalize_runtime_ty(ty),
                    span: body.locals[root].span,
                    scope_span: None,
                    is_captured: false,
                    maybe_omitted: false,
                    checked_unknown,
                });
            }
        }

        let slot_of = |place: &mut Place| replace_field(place, &replaced, &slots);
        let MirFunctionBody {
            blocks,
            locals,
            captures,
            ..
        } = body;
        for block in blocks {
            let statements = std::mem::take(&mut block.statements);
            block.statements.reserve(statements.len());
            for mut statement in statements {
                let span = statement.span;
                let assign = |locals: &[LocalDecl], local: Local, operand: Operand| -> Statement {
                    let declared = Declared { locals, captures };
                    let value = match operand_declared_ty(env, declared, &operand) {
                        Some(from) => {
                            let to = &locals[local.0].ty;
                            type_change(env, operand, &from, to)
                        }
                        None => Rvalue::Use(operand),
                    };
                    Statement {
                        kind: StatementKind::Assign {
                            destination: Place::Local(local),
                            value,
                        },
                        span,
                    }
                };
                match &mut statement.kind {
                    StatementKind::Assign {
                        destination: Place::Local(local),
                        value: Rvalue::Aggregate { fields, .. },
                    } if replaced[local.0] == Some(*local) => {
                        let slots = &slots[local.0];
                        let mut stores = Vec::with_capacity(slots.len());
                        for (slot, mut field) in slots.iter().zip(std::mem::take(fields)) {
                            visit_operand(&mut field, &mut |place, _| slot_of(place));
                            let direct = match &field {
                                Operand::Constant(_) => true,
                                Operand::Copy(Place::Local(read))
                                | Operand::Move(Place::Local(read)) => !slots.contains(read),
                                Operand::Copy(_) | Operand::Move(_) => false,
                            };
                            if !direct {
                                let read = Local(locals.len());
                                locals.push(locals[slot.0].clone());
                                block.statements.push(assign(locals, read, field));
                                field = Operand::Copy(Place::Local(read));
                            }
                            stores.push(assign(locals, *slot, field));
                        }
                        block.statements.extend(stores);
                    }
                    StatementKind::Assign {
                        destination: Place::Local(local),
                        value: Rvalue::Use(_) | Rvalue::Narrow(_) | Rvalue::Widen(_),
                    } if self.is_alias(*local) && replaced[local.0].is_some() => {}
                    StatementKind::Drop(Place::Local(local)) if replaced[local.0].is_some() => {}
                    kind => {
                        let mut replaced_any = false;
                        visit_statement(kind, &mut |place, _| {
                            let before = place.clone();
                            slot_of(place);
                            replaced_any |= *place != before;
                        });
                        if replaced_any
                            && let StatementKind::Assign {
                                destination,
                                value: value @ Rvalue::Use(_),
                            } = kind
                            && let Rvalue::Use(operand) = value.clone()
                        {
                            let declared = Declared { locals, captures };
                            if let (Some(to), Some(from)) = (
                                place_ty(env, declared, destination),
                                operand_declared_ty(env, declared, &operand),
                            ) {
                                *value = type_change(env, operand, &from, &to);
                            }
                        }
                        block.statements.push(statement);
                    }
                }
            }
            if let Some(terminator) = &mut block.terminator {
                visit_terminator(terminator, &mut |place, _| slot_of(place));
            }
        }
        true
    }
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

// ============================================================================
// Place rewriting & visitors
// ============================================================================

fn replace_field(place: &mut Place, replaced: &[Option<Local>], slots: &[Vec<Local>]) {
    match place {
        Place::Field { base, field } => {
            if let Place::Local(local) = &**base
                && let Some(root) = replaced[local.0]
            {
                *place = Place::Local(slots[root.0][*field]);
            } else {
                replace_field(base, replaced, slots);
            }
        }
        Place::Index { base, .. } => replace_field(base, replaced, slots),
        Place::Local(_) | Place::Capture(_) | Place::Deref(_) => {}
    }
}

#[derive(Clone)]
enum Initial {
    Unseen,
    Known(RuntimeTy),
    Mixed,
}

impl Initial {
    fn merge(&mut self, ty: Option<RuntimeTy>) {
        *self = match (&*self, ty) {
            (Initial::Unseen, Some(ty)) => Initial::Known(ty),
            (Initial::Known(known), Some(ty)) if *known == ty => return,
            _ => Initial::Mixed,
        };
    }
}

fn operand_initial_ty(locals: &[LocalDecl], operand: &Operand) -> Option<RuntimeTy> {
    let ty = match operand {
        Operand::Constant(Constant::Int(_)) => RuntimeTy::Int,
        Operand::Constant(Constant::Float(_)) => RuntimeTy::Float,
        Operand::Constant(Constant::Bool(_)) => RuntimeTy::Bool,
        Operand::Constant(Constant::String(_)) => RuntimeTy::String,
        Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local)) => {
            locals[local.0].ty.clone()
        }
        Operand::Constant(_) | Operand::Copy(_) | Operand::Move(_) => return None,
    };
    match ty {
        RuntimeTy::Literal(Literal::Int(_), _) => Some(RuntimeTy::Int),
        RuntimeTy::Literal(Literal::Float(_), _) => Some(RuntimeTy::Float),
        RuntimeTy::Literal(Literal::Bool(_), _) => Some(RuntimeTy::Bool),
        RuntimeTy::Literal(Literal::String(_), _) => Some(RuntimeTy::String),
        RuntimeTy::Null => None,
        ty => Some(ty),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Access {
    Read,
    Write,
}

fn terminator_destination(terminator: &Terminator) -> Option<&Place> {
    match terminator {
        Terminator::Call { destination, .. }
        | Terminator::CallValue { destination, .. }
        | Terminator::VirtualCall { destination, .. }
        | Terminator::Await { destination, .. }
        | Terminator::HeapCall { destination, .. } => Some(destination),
        Terminator::Spawn { future, .. } => Some(future),
        Terminator::Goto { .. }
        | Terminator::Branch { .. }
        | Terminator::NarrowBind { .. }
        | Terminator::Switch { .. }
        | Terminator::Return
        | Terminator::Unreachable
        | Terminator::Throw { .. }
        | Terminator::Rethrow { .. } => None,
    }
}

fn visit_operand(operand: &mut Operand, f: &mut impl FnMut(&mut Place, Access)) {
    match operand {
        Operand::Copy(place) | Operand::Move(place) => f(place, Access::Read),
        Operand::Constant(_) => {}
    }
}

fn visit_rvalue(value: &mut Rvalue, f: &mut impl FnMut(&mut Place, Access)) {
    match value {
        Rvalue::Use(operand)
        | Rvalue::Narrow(operand)
        | Rvalue::Widen(operand)
        | Rvalue::UnaryOp { operand, .. }
        | Rvalue::Convert { operand, .. }
        | Rvalue::IsType { operand, .. }
        | Rvalue::IsTypeTag { operand, .. }
        | Rvalue::SatisfiesBound { ty: operand, .. }
        | Rvalue::MakeBoundMethod {
            receiver: operand, ..
        }
        | Rvalue::MakeVirtualBoundMethod {
            receiver: operand, ..
        }
        | Rvalue::VirtualFieldAccess {
            receiver: operand, ..
        }
        | Rvalue::MakeGenericFunctionFromValue { value: operand, .. } => visit_operand(operand, f),
        Rvalue::BinaryOp { left, right, .. } => {
            visit_operand(left, f);
            visit_operand(right, f);
        }
        Rvalue::ConcatStrings(operands)
        | Rvalue::Array(_, operands)
        | Rvalue::Aggregate {
            fields: operands, ..
        }
        | Rvalue::MakeClosure {
            captures: operands, ..
        }
        | Rvalue::MakeVirtualFunction {
            type_args: operands,
            ..
        } => {
            for operand in operands {
                visit_operand(operand, f);
            }
        }
        Rvalue::Map(_, _, entries) => {
            for (key, value) in entries {
                visit_operand(key, f);
                visit_operand(value, f);
            }
        }
        Rvalue::Heap { args, .. } => {
            for operand in args {
                visit_operand(operand, f);
            }
        }
        Rvalue::Discriminant(place)
        | Rvalue::TypeTag(place)
        | Rvalue::Len(place)
        | Rvalue::IsOmitted(place)
        | Rvalue::Take(place) => {
            f(place, Access::Read);
        }
        Rvalue::TraceHookSettings { .. }
        | Rvalue::Uint8Array(_)
        | Rvalue::MakeGenericFunction { .. }
        | Rvalue::LoadType { .. }
        | Rvalue::CurrentPackage => {}
    }
}

fn visit_statement(statement: &mut StatementKind, f: &mut impl FnMut(&mut Place, Access)) {
    match statement {
        StatementKind::Assign { destination, value } => {
            visit_rvalue(value, f);
            f(destination, Access::Write);
        }
        StatementKind::Drop(place) => f(place, Access::Read),
        StatementKind::FreshCell { local, .. } => f(&mut Place::Local(*local), Access::Write),
        StatementKind::Intrinsic { args, .. } => {
            for arg in args {
                visit_operand(arg, f);
            }
        }
        StatementKind::VirtualFieldStore {
            receiver, value, ..
        } => {
            visit_operand(receiver, f);
            visit_operand(value, f);
        }
        StatementKind::StoreGlobal { value, .. } => visit_operand(value, f),
        StatementKind::Nop => {}
    }
}

fn visit_terminator(terminator: &mut Terminator, f: &mut impl FnMut(&mut Place, Access)) {
    match terminator {
        Terminator::Goto { .. } | Terminator::Return | Terminator::Unreachable => {}
        Terminator::Branch {
            condition: operand, ..
        }
        | Terminator::Switch {
            discriminant: operand,
            ..
        }
        | Terminator::Throw { value: operand } => visit_operand(operand, f),
        Terminator::NarrowBind {
            source,
            destination,
            ..
        } => {
            visit_operand(source, f);
            f(&mut Place::Local(*destination), Access::Write);
        }
        Terminator::Call {
            callee,
            args,
            destination,
            ..
        }
        | Terminator::CallValue {
            callee,
            args,
            destination,
            ..
        } => {
            visit_operand(callee, f);
            for arg in args {
                visit_operand(arg, f);
            }
            f(destination, Access::Write);
        }
        Terminator::VirtualCall {
            args, destination, ..
        } => {
            for arg in args {
                visit_operand(arg, f);
            }
            f(destination, Access::Write);
        }
        Terminator::HeapCall {
            type_args,
            args,
            destination,
            ..
        } => {
            for arg in type_args {
                visit_operand(arg, f);
            }
            for arg in args {
                visit_operand(arg, f);
            }
            f(destination, Access::Write);
        }
        Terminator::Spawn { plan, future, .. } => {
            visit_operand(plan, f);
            f(future, Access::Write);
        }
        Terminator::Await {
            future,
            destination,
            ..
        } => {
            f(future, Access::Read);
            f(destination, Access::Write);
        }
        Terminator::Rethrow { value, context } => {
            visit_operand(value, f);
            visit_operand(context, f);
        }
    }
}
