use std::collections::HashMap;

use baml_base::Name;
use baml_compiler2_hir::item_data::impl_block_data;
use baml_compiler2_hir_ty::{
    impls::{ResolvedImplFacts, resolve_impl},
    layout,
};
use baml_type::interned::{InferInterface, Ty};

use super::inline::{defines, terminator_defines};
use crate::{
    AggregateKind, BcuLookup, BlockId, Local, MirFunctionBody, Operand, Place, Rvalue,
    StatementKind, Terminator, TyTemplate, TyTemplateInterface, TypeDefId,
};

const MAX_SPLIT_SIZE: usize = 16;

const MAX_SPLIT_WAYS: usize = 4;

const MAX_TRACE: usize = 64;

const MAX_COPIES: usize = 8;

pub(super) struct KnownClass {
    pub(super) class: TypeDefId,
    pub(super) args: Vec<TyTemplate>,
}

enum Trace {
    Known(KnownClass),
    Join {
        local: Local,
        chain: Vec<BlockId>,
    },
    Unknown,
}

fn predecessors(body: &MirFunctionBody) -> Vec<Vec<BlockId>> {
    let mut predecessors: Vec<Vec<BlockId>> = vec![Vec::new(); body.blocks.len()];
    for block in &body.blocks {
        let successors = block
            .terminator
            .iter()
            .flat_map(Terminator::successors)
            .chain(block.unwind);
        for successor in successors {
            if predecessors[successor.0].last() != Some(&block.id) {
                predecessors[successor.0].push(block.id);
            }
        }
    }
    predecessors
}

fn trace(
    body: &MirFunctionBody,
    predecessors: &[Vec<BlockId>],
    (mut block, mut end): (BlockId, usize),
    mut local: Local,
) -> Trace {
    let mut chain = vec![block];
    for _ in 0..MAX_TRACE {
        let statements = &body.blocks[block.0].statements[..end];
        if let Some(index) = statements
            .iter()
            .rposition(|statement| defines(&statement.kind, local))
        {
            let StatementKind::Assign {
                destination: Place::Local(_),
                value,
            } = &statements[index].kind
            else {
                return Trace::Unknown;
            };
            if let Some(source) = value.moved_local() {
                local = source;
                end = index;
                continue;
            }
            match value {
                Rvalue::Aggregate {
                    kind:
                        AggregateKind::Class {
                            class,
                            type_arg_templates,
                            ..
                        },
                    ..
                } if type_arg_templates.iter().all(TyTemplate::is_fully_concrete) => {
                    return Trace::Known(KnownClass {
                        class: *class,
                        args: type_arg_templates.clone(),
                    });
                }
                _ => return Trace::Unknown,
            }
        }
        match predecessors[block.0].as_slice() {
            [only] if !chain.contains(only) => {
                let terminator = body.blocks[only.0].terminator.as_ref();
                if terminator.is_some_and(|terminator| terminator_defines(terminator, local)) {
                    return Trace::Unknown;
                }
                if body.blocks[only.0].unwind == Some(block)
                    && body.blocks[only.0]
                        .statements
                        .iter()
                        .any(|statement| defines(&statement.kind, local))
                {
                    return Trace::Unknown;
                }
                block = *only;
                end = body.blocks[block.0].statements.len();
                chain.push(block);
            }
            [] | [_] => return Trace::Unknown,
            _ => {
                chain.reverse();
                return Trace::Join { local, chain };
            }
        }
    }
    Trace::Unknown
}

pub(super) fn class_of(
    body: &mut MirFunctionBody,
    arity: usize,
    at: (BlockId, usize),
    receiver: &Operand,
    growth: &mut usize,
    budget: usize,
) -> Option<KnownClass> {
    let (Operand::Copy(Place::Local(local)) | Operand::Move(Place::Local(local))) = receiver else {
        return None;
    };
    let preds = predecessors(body);
    let (joined, chain) = match trace(body, &preds, at, *local) {
        Trace::Known(class) => return Some(class),
        Trace::Unknown => return only_class(body, arity, *local),
        Trace::Join { local, chain } => (local, chain),
    };
    if let Some(class) = only_class(body, arity, *local) {
        return Some(class);
    }
    let (size, own) = split(body, &preds, joined, &chain, budget.saturating_sub(*growth))?;
    *growth += size;
    let local = if *local == joined {
        own.unwrap_or(joined)
    } else {
        *local
    };
    let preds = predecessors(body);
    match trace(body, &preds, at, local) {
        Trace::Known(class) => Some(class),
        Trace::Join { .. } | Trace::Unknown => None,
    }
}

fn only_class(body: &MirFunctionBody, arity: usize, mut local: Local) -> Option<KnownClass> {
    for _ in 0..MAX_COPIES {
        if local.0 <= arity || body.locals[local.0].is_captured {
            return None;
        }
        let mut only: Option<&Rvalue> = None;
        let mut writes = 0;
        for block in &body.blocks {
            if block.landing.is_some_and(|landing| {
                landing.error_local == local || landing.context_local == local
            }) {
                return None;
            }
            for statement in &block.statements {
                match &statement.kind {
                    StatementKind::Assign { destination, value }
                        if *destination == Place::Local(local) =>
                    {
                        only = Some(value);
                        writes += 1;
                    }
                    StatementKind::FreshCell { local: cell, .. } if *cell == local => return None,
                    _ => {}
                }
            }
            if block
                .terminator
                .as_ref()
                .is_some_and(|terminator| terminator_defines(terminator, local))
            {
                return None;
            }
        }
        if writes != 1 {
            return None;
        }
        let only = only?;
        if let Some(source) = only.moved_local() {
            local = source;
            continue;
        }
        match only {
            Rvalue::Aggregate {
                kind:
                    AggregateKind::Class {
                        class,
                        type_arg_templates,
                        ..
                    },
                ..
            } if type_arg_templates.iter().all(TyTemplate::is_fully_concrete) => {
                return Some(KnownClass {
                    class: *class,
                    args: type_arg_templates.clone(),
                });
            }
            _ => return None,
        }
    }
    None
}

fn split(
    body: &mut MirFunctionBody,
    preds: &[Vec<BlockId>],
    local: Local,
    chain: &[BlockId],
    budget: usize,
) -> Option<(usize, Option<Local>)> {
    let join = chain[0];
    let ways = preds[join.0].clone();
    let size: usize = chain
        .iter()
        .map(|block| body.blocks[block.0].statements.len() + 1)
        .sum();
    let copied = size * (ways.len() - 1);
    if ways.len() > MAX_SPLIT_WAYS
        || size > MAX_SPLIT_SIZE
        || copied > budget
        || chain
            .iter()
            .any(|block| *block == body.entry || body.blocks[block.0].landing.is_some())
        || ways.iter().any(|way| chain.contains(way))
    {
        return None;
    }
    for way in &ways {
        let block = &body.blocks[way.0];
        let terminator = block.terminator.as_ref()?;
        if terminator_defines(terminator, local)
            || !matches!(
                trace(body, preds, (*way, block.statements.len()), local),
                Trace::Known(_)
            )
        {
            return None;
        }
    }

    let own_local = renamable(body, local, chain, &ways);

    let blocks_before = body.blocks.len();
    let ways_before: Vec<_> = ways
        .iter()
        .map(|way| body.blocks[way.0].terminator.clone())
        .collect();
    let mut copies: Vec<Vec<BlockId>> = vec![chain.to_vec()];
    for way in &ways[1..] {
        let renumbered: HashMap<BlockId, BlockId> = chain
            .iter()
            .enumerate()
            .map(|(offset, block)| (*block, BlockId(body.blocks.len() + offset)))
            .collect();
        for block in chain {
            let mut copy = body.blocks[block.0].clone();
            copy.id = renumbered[block];
            if let Some(terminator) = &mut copy.terminator {
                super::rewrite_block_ids_in_terminator_with_map(terminator, &renumbered);
            }
            body.blocks.push(copy);
        }
        let entered = HashMap::from([(join, renumbered[&join])]);
        if let Some(terminator) = &mut body.blocks[way.0].terminator {
            super::rewrite_block_ids_in_terminator_with_map(terminator, &entered);
        }
        copies.push(chain.iter().map(|block| renumbered[block]).collect());
    }
    if crate::reducible::check(body).is_err() {
        body.blocks.truncate(blocks_before);
        for (way, terminator) in ways.iter().zip(ways_before) {
            body.blocks[way.0].terminator = terminator;
        }
        return None;
    }

    let mut kept_own = None;
    if let Some(built_at) = own_local {
        for ((way, built), copy) in ways.iter().zip(built_at).zip(&copies) {
            let own = Local(body.locals.len());
            kept_own.get_or_insert(own);
            let decl = body.locals[local.0].clone();
            body.locals.push(decl);
            let mut renamed: Vec<Option<Local>> = (0..body.locals.len())
                .map(|index| Some(Local(index)))
                .collect();
            renamed[local.0] = Some(own);
            let block = &mut body.blocks[way.0];
            for statement in &mut block.statements[built..] {
                super::rewrite_locals_in_statement(statement, &renamed);
            }
            if let Some(terminator) = &mut block.terminator {
                super::rewrite_locals_in_terminator(terminator, &renamed);
            }
            for block in copy {
                let block = &mut body.blocks[block.0];
                for statement in &mut block.statements {
                    super::rewrite_locals_in_statement(statement, &renamed);
                }
                if let Some(terminator) = &mut block.terminator {
                    super::rewrite_locals_in_terminator(terminator, &renamed);
                }
            }
        }
    }
    Some((copied, kept_own))
}

fn renamable(
    body: &MirFunctionBody,
    local: Local,
    chain: &[BlockId],
    ways: &[BlockId],
) -> Option<Vec<usize>> {
    if body.locals[local.0].is_captured || local.0 == 0 {
        return None;
    }
    let mut mentions = vec![0usize; body.locals.len()];
    let mut built_at = Vec::with_capacity(ways.len());
    for way in ways {
        let block = &body.blocks[way.0];
        let built = block
            .statements
            .iter()
            .rposition(|statement| defines(&statement.kind, local))?;
        let whole = match &block.statements[built].kind {
            StatementKind::Assign {
                destination: Place::Local(_),
                value,
            } => {
                matches!(
                    value,
                    Rvalue::Aggregate {
                        kind: AggregateKind::Class { .. },
                        ..
                    }
                ) || value.moved_local().is_some()
            }
            _ => false,
        };
        if !whole {
            return None;
        }
        let mut read_by_literal = vec![0usize; body.locals.len()];
        super::count_in_statement(&block.statements[built], &mut read_by_literal);
        if read_by_literal[local.0] > 0 {
            return None;
        }
        for statement in &block.statements[built..] {
            super::count_in_statement(statement, &mut mentions);
        }
        if let Some(terminator) = &block.terminator {
            super::count_in_terminator(terminator, &mut mentions);
        }
        built_at.push(built);
    }
    for block in chain {
        let block = &body.blocks[block.0];
        for statement in &block.statements {
            super::count_in_statement(statement, &mut mentions);
        }
        if let Some(terminator) = &block.terminator {
            super::count_in_terminator(terminator, &mut mentions);
        }
    }
    (super::count_local_defs(body)[local.0] == ways.len()
        && super::count_local_uses(body)[local.0] == mentions[local.0])
        .then_some(built_at)
}

fn goal<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    class: &KnownClass,
    interface: &TyTemplateInterface,
) -> Option<(Ty, InferInterface)> {
    let plain = |template: &TyTemplate| {
        template
            .is_fully_concrete()
            .then(|| lookup.resolve_template(template).to_display_ty())
    };
    let concrete = baml_type::Ty::Class(
        lookup.resolve_type_def(class.class)?,
        class.args.iter().map(plain).collect::<Option<_>>()?,
    );
    let interface = InferInterface::new(
        lookup.resolve_type_def(interface.name)?,
        interface
            .generics
            .iter()
            .map(|generic| plain(generic).map(|ty| Ty::from_plain(&ty)))
            .collect::<Option<_>>()?,
        interface
            .associated_types
            .iter()
            .map(|(name, binding)| Some((name.clone(), Ty::from_plain(&plain(binding)?))))
            .collect::<Option<_>>()?,
    );
    Some((Ty::from_plain(&concrete), interface))
}

pub(super) fn class_ty(class: &KnownClass) -> TyTemplate {
    TyTemplate::class(class.class, class.args.clone().into())
}

pub(super) fn field_slot<'db>(
    lookup: &(impl BcuLookup<'db> + ?Sized),
    class: &KnownClass,
    interface: &TyTemplateInterface,
    field: &Name,
) -> Option<usize> {
    let db = lookup.db();
    let class_ref = lookup.resolve_class(class.class)?;
    let (concrete, goal) = goal(lookup, class, interface)?;
    let resolved = resolve_impl(db, &concrete, &goal)?;
    let ResolvedImplFacts::Source { block, .. } = resolved.facts else {
        return None;
    };
    let block = impl_block_data(db, block);
    let class_field = block
        .field_links
        .iter()
        .find(|link| link.interface_field == *field)
        .map_or(field, |link| &link.class_field);
    let slot = layout::class_field_index(db, class_ref, class_field)?;
    usize::try_from(slot).ok()
}
