//! Conservative MIR reachability from a pack's entry points.
//! Interface dispatch reaches every method with the requested name.

use std::collections::{BTreeSet, HashMap, VecDeque};

use baml_compiler2_mir::{
    BcuLookup, Constant, FuncId, InlineCallee, MirFunction, MirFunctionBody, MirFunctionKind,
    Operand, Rvalue, StatementKind, Terminator,
};

use crate::{
    index::ProgramIndex,
    operands::{walk_statement_operands, walk_terminator_operands},
};

/// The function objects `body` (and the lambdas lowered inside it) refer to.
pub(crate) fn references(
    lookup: &dyn BcuLookup<'_>,
    index: &ProgramIndex,
    callee: &InlineCallee,
    body: &MirFunctionBody,
    lambdas: &[MirFunction],
) -> BTreeSet<usize> {
    let mut collector = Collector {
        lookup,
        index,
        out: BTreeSet::new(),
    };
    collector.body(callee, body, lambdas);
    collector.out
}

struct Collector<'a, 'db> {
    lookup: &'a dyn BcuLookup<'db>,
    index: &'a ProgramIndex<'a>,
    out: BTreeSet<usize>,
}

impl Collector<'_, '_> {
    fn function(&mut self, func: FuncId) {
        if let Some((object, _)) = self.index.func_id(self.lookup, func) {
            self.out.insert(object);
        }
    }

    fn operand(&mut self, operand: &Operand) {
        if let Operand::Constant(
            Constant::Function(func) | Constant::GenericFunction { func, .. },
        ) = operand
        {
            self.function(*func);
        }
    }

    fn dispatch(&mut self, method: &str) {
        self.out.extend(self.index.methods_named(method));
    }

    fn body(
        &mut self,
        parent_callee: &InlineCallee,
        body: &MirFunctionBody,
        lambdas: &[MirFunction],
    ) {
        for block in &body.blocks {
            for statement in &block.statements {
                walk_statement_operands(&statement.kind, &mut |operand| self.operand(operand));
                if let StatementKind::Assign { value, .. } = &statement.kind {
                    match value {
                        Rvalue::MakeClosure { lambda_idx, .. } => {
                            // Include closure bodies even if their calls cannot be resolved statically.
                            if let Some(lambda) = lambdas.get(*lambda_idx)
                                && let Some((kind, ordinal)) = lambda.synthetic
                            {
                                let lambda_callee =
                                    InlineCallee::synthetic(parent_callee.clone(), kind, ordinal);
                                self.out
                                    .extend(self.index.lambda(self.lookup, &lambda_callee));
                                if let MirFunctionKind::Bytecode(body) = &lambda.kind {
                                    self.body(&lambda_callee, body, &lambda.lambdas);
                                }
                            }
                        }
                        Rvalue::MakeBoundMethod { func, .. }
                        | Rvalue::MakeGenericFunction { func, .. } => self.function(*func),
                        Rvalue::MakeVirtualBoundMethod { method, .. }
                        | Rvalue::MakeVirtualFunction { method, .. } => self.dispatch(method),
                        _ => {}
                    }
                }
            }
            if let Some(terminator) = &block.terminator {
                if let Terminator::VirtualCall { method, .. } = terminator {
                    self.dispatch(method);
                }
                // Rethrow's context is VM exception state, not a callable reference.
                if let Terminator::Rethrow { value, .. } = terminator {
                    self.operand(value);
                } else {
                    walk_terminator_operands(terminator, &mut |operand| self.operand(operand));
                }
            }
        }
    }
}

/// Transitive reachability; objects absent from `references` end a path.
pub(crate) fn reachable(
    entries: impl IntoIterator<Item = usize>,
    references: &HashMap<usize, BTreeSet<usize>>,
) -> BTreeSet<usize> {
    let mut reached = BTreeSet::new();
    let mut queue: VecDeque<usize> = entries.into_iter().collect();
    while let Some(object) = queue.pop_front() {
        if !reached.insert(object) {
            continue;
        }
        if let Some(callees) = references.get(&object) {
            queue.extend(callees.iter().copied());
        }
    }
    reached
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reachable_is_the_closure_of_the_entries() {
        let references = HashMap::from([
            (1, BTreeSet::from([2, 3])),
            (2, BTreeSet::from([1])),
            (3, BTreeSet::from([4])),
            (5, BTreeSet::from([1])),
        ]);
        assert_eq!(reachable([1], &references), BTreeSet::from([1, 2, 3, 4]));
        assert_eq!(reachable([4], &references), BTreeSet::from([4]));
        assert_eq!(reachable([], &references), BTreeSet::new());
    }
}
