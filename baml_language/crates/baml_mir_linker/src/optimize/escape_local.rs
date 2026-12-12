//! Salsa-free local thread-locality (escape) analysis for loop-invariant
//! hoisting ([`super::loops::hoist_invariants`]).
//!
//! Mirrors `baml_compiler2_mir::escape::analyze_local` verbatim: Steensgaard
//! unification over abstract object nodes within a single function body, where
//! every call to a source function is opaque (leaking its arguments and
//! returning a shared node), while modeled VM builtins (`EFFECTS`) and
//! `baml.ops.equals_equals` against an immutable value keep their exact
//! effects. Every parameter, captured local, handler landing slot, cell,
//! closure, global, spawn, await, throw, log, or finalizable class instance's
//! contents is conservatively marked shared.

use baml_base::LangPackage;
use baml_bcu::{
    FuncId, FuncKey, LocalTypeDecl, LocalTypeDef, TypeDefId,
    mir::{
        AggregateKind, BuiltinKind, CellId, Constant, HeapEscapeEffect, HeapEscapeReturn,
        IndexKind, IntrinsicOp, Local, MirFunctionBody, MirFunctionKind, Operand, Place, RuntimeTy,
        Rvalue, StatementKind, Terminator,
    },
};
use baml_type::Literal;

use crate::types::{LinkedMirProgram, PackageIdx, PackageKind};

/// Read-only program-level metadata extracted once before parallel per-function
/// optimization so [`analyze_local`] runs with zero Salsa queries and zero
/// borrows of `program.funcs`.
pub(crate) struct EscapeLocalEnv<'a> {
    type_defs: &'a [(PackageIdx, LocalTypeDef)],
    equals_driver: Option<FuncId>,
    builtin_effects: &'a [Option<&'static Effect>],
}

/// Precomputed owned portion of [`EscapeLocalEnv`] that can be extracted before
/// split-borrowing `program.type_defs` and `program.funcs`.
pub(crate) struct EscapeProgramMeta {
    equals_driver: Option<FuncId>,
    builtin_effects: Vec<Option<&'static Effect>>,
}

impl EscapeProgramMeta {
    pub(crate) fn extract(program: &LinkedMirProgram) -> Self {
        let mut equals_driver = None;
        if let Some(baml_pkg) = program
            .packages
            .iter()
            .find(|p| p.kind == PackageKind::Language(LangPackage::Baml))
        {
            for fid_raw in baml_pkg.func_range.clone() {
                let (_, lf) = &program.funcs[fid_raw as usize];
                if let FuncKey::Free(wire) = &lf.key {
                    let ns = wire.namespace();
                    if ns.len() == 1
                        && ns[0].as_str() == "ops"
                        && wire.name().as_str() == "equals_equals"
                    {
                        equals_driver = Some(FuncId::new(fid_raw));
                        break;
                    }
                }
            }
        }

        let builtin_effects = program
            .funcs
            .iter()
            .map(|(_, lf)| match &lf.body.kind {
                MirFunctionKind::Builtin {
                    kind: BuiltinKind::Vm,
                    native_key__vm_only: Some(key),
                    ..
                } => lookup_effect(key),
                _ => None,
            })
            .collect();

        Self {
            equals_driver,
            builtin_effects,
        }
    }

    pub(crate) fn env<'a>(
        &'a self,
        type_defs: &'a [(PackageIdx, LocalTypeDef)],
    ) -> EscapeLocalEnv<'a> {
        EscapeLocalEnv {
            type_defs,
            equals_driver: self.equals_driver,
            builtin_effects: &self.builtin_effects,
        }
    }
}

/// Which arrays of a body compiled code may index through a remembered
/// `(len, storage)` pair: the ones only the running task can reach.
///
/// Nothing else in the program can resize an array no other task can reach, so
/// its length and storage change only where the task itself changes them (a
/// resize in this body or in a callee) or where a collection moves the storage.
/// A backend that forgets the pair at those two places reads exactly what a
/// fresh read of the array would give.
pub struct TaskLocalArrays {
    meta: EscapeProgramMeta,
}

impl TaskLocalArrays {
    pub fn new(program: &LinkedMirProgram) -> Self {
        Self {
            meta: EscapeProgramMeta::extract(program),
        }
    }

    /// For each local of `body`: whether it is declared a `T[]`, every object
    /// it holds while the function runs is reachable by the running task only,
    /// and some statement indexes it or a copy of it.
    pub fn indexed_locals(
        &self,
        program: &LinkedMirProgram,
        body: &MirFunctionBody,
        arity: usize,
    ) -> Vec<bool> {
        let mut indexed = vec![false; body.locals.len()];
        let mut mark = |place: &Place| {
            let mut place = place;
            while let Place::Field { base, .. } | Place::Index { base, .. } = place {
                if let (
                    Place::Index {
                        kind: IndexKind::Array,
                        ..
                    },
                    Place::Local(local),
                ) = (place, base.as_ref())
                {
                    indexed[local.0] = true;
                }
                place = base.as_ref();
            }
        };
        for block in &body.blocks {
            for statement in &block.statements {
                if let StatementKind::Assign { destination, value } = &statement.kind {
                    mark(destination);
                    crate::memory::walk_rvalue_places(value, &mut mark);
                }
            }
        }
        if !indexed.contains(&true) {
            return indexed;
        }
        // An index expression reads its array into a temporary first
        // (`_9 = copy _2; _9[_10]`), so the local that holds the array for
        // the whole loop is the one copied from.
        let mut grew = true;
        while grew {
            grew = false;
            for block in &body.blocks {
                for statement in &block.statements {
                    if let StatementKind::Assign {
                        destination: Place::Local(copy),
                        value: Rvalue::Use(Operand::Copy(Place::Local(source))),
                    } = &statement.kind
                        && indexed[copy.0]
                        && !indexed[source.0]
                    {
                        indexed[source.0] = true;
                        grew = true;
                    }
                }
            }
        }

        let facts = analyze_local(&self.meta.env(&program.type_defs), body, arity);
        for (index, decl) in body.locals.iter().enumerate() {
            indexed[index] = indexed[index]
                && !decl.is_captured
                && matches!(decl.ty, RuntimeTy::List(_))
                && facts.object_is_thread_local(&Place::Local(Local(index)));
        }
        indexed
    }
}

/// Local thread-locality facts for one function body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LocalEscapeFacts {
    local_node: Vec<usize>,
    shared: Vec<bool>,
    contents: Vec<Option<usize>>,
}

impl LocalEscapeFacts {
    /// Whether the object `place` evaluates to is provably thread-local.
    pub(crate) fn object_is_thread_local(&self, place: &Place) -> bool {
        self.object_node(place)
            .is_some_and(|node| !self.shared[node])
    }

    fn object_node(&self, place: &Place) -> Option<usize> {
        match place {
            Place::Local(local) => self.local_node.get(local.0).copied(),
            Place::Field { base, .. } | Place::Index { base, .. } => {
                self.contents[self.object_node(base)?]
            }
            Place::Capture(_) | Place::Deref(_) => None,
        }
    }
}

/// Classify every object `body` names using local dataflow only (matching
/// `baml_compiler2_mir::escape::analyze_local`).
pub(crate) fn analyze_local(
    env: &EscapeLocalEnv<'_>,
    body: &MirFunctionBody,
    arity: usize,
) -> LocalEscapeFacts {
    let types = LocalTypes { env, body };
    let mut graph = Graph::new(body.locals.len(), &types);

    for (index, decl) in body.locals.iter().enumerate() {
        if decl.is_captured {
            graph.mark_shared(index);
        }
    }
    for (_, landing) in body.handlers() {
        graph.mark_shared(landing.error_local.0);
        graph.mark_shared(landing.context_local.0);
    }

    for block in &body.blocks {
        for statement in &block.statements {
            graph.statement(&statement.kind);
        }
        if let Some(terminator) = &block.terminator {
            walk_terminator(env, &types, &mut graph, terminator);
        }
    }

    graph.finish(arity)
}

fn walk_terminator(
    env: &EscapeLocalEnv<'_>,
    types: &LocalTypes<'_>,
    graph: &mut Graph<'_>,
    terminator: &Terminator,
) {
    match terminator {
        Terminator::Goto { .. }
        | Terminator::Branch { .. }
        | Terminator::Switch { .. }
        | Terminator::Return
        | Terminator::Unreachable => {}
        Terminator::NarrowBind {
            source,
            destination,
            ..
        } => {
            let value = graph.operand(source);
            graph.flow(Some(destination.0), value);
        }
        Terminator::Call {
            has_trace,
            callee,
            args,
            ntypeargs,
            destination,
            ..
        } => {
            let positional = !has_trace;
            let values = args.get(*ntypeargs..).unwrap_or_default();
            let fid = static_callee_id(callee);
            if positional && compares_against_immutable(env, types, fid, values) {
                // Reads both operands; the result is a bool.
            } else if let Some(effect) = fid
                .and_then(|f| env.builtin_effects.get(f.as_usize()).copied().flatten())
                .filter(|effect| positional && matches_builtin(types, effect, values))
            {
                let result = graph.apply_builtin(effect.as_heap_effect(), values);
                graph.write(destination, result);
            } else {
                graph.unknown(args, destination, Some(callee));
            }
        }
        Terminator::CallValue {
            callee,
            args,
            destination,
            ..
        } => graph.unknown(args, destination, Some(callee)),
        Terminator::VirtualCall {
            args, destination, ..
        } => graph.unknown(args, destination, None),
        Terminator::HeapCall {
            op,
            type_args,
            args,
            destination,
            ..
        } => {
            if let Some(effect) = op.escape_effect()
                && matches_heap_effect(types, effect, op.value_arity(), args)
            {
                for arg in type_args {
                    graph.leak(arg);
                }
                let result = graph.apply_builtin(effect, args);
                graph.write(destination, result);
            } else {
                for arg in type_args {
                    graph.leak(arg);
                }
                graph.unknown(args, destination, None);
            }
        }
        Terminator::Spawn { plan, future, .. } => {
            graph.leak(plan);
            graph.write_shared(future);
        }
        Terminator::Await { destination, .. } => graph.write_shared(destination),
        Terminator::Throw { value } => graph.leak(value),
        Terminator::Rethrow { value, context } => {
            graph.leak(value);
            graph.leak(context);
        }
    }
}

fn static_callee_id(callee: &Operand) -> Option<FuncId> {
    match callee {
        Operand::Constant(Constant::Function(func) | Constant::GenericFunction { func, .. }) => {
            Some(*func)
        }
        _ => None,
    }
}

fn compares_against_immutable(
    env: &EscapeLocalEnv<'_>,
    types: &LocalTypes<'_>,
    fid: Option<FuncId>,
    values: &[Operand],
) -> bool {
    fid.is_some()
        && fid == env.equals_driver
        && values.len() == 2
        && values.iter().any(|value| match value {
            Operand::Constant(Constant::GlobalItem(_)) => false,
            Operand::Constant(_) => true,
            Operand::Copy(place) | Operand::Move(place) => types.immutable(place),
        })
}

fn matches_builtin(types: &LocalTypes<'_>, effect: &Effect, args: &[Operand]) -> bool {
    let Some(Operand::Copy(receiver) | Operand::Move(receiver)) = args.first() else {
        return false;
    };
    args.len() == effect.arity && (!effect.compares_keys || types.primitive_map_keys(receiver))
}

fn matches_heap_effect(
    types: &LocalTypes<'_>,
    effect: HeapEscapeEffect,
    arity: usize,
    args: &[Operand],
) -> bool {
    if args.len() != arity || args.is_empty() {
        return false;
    }
    if effect.compares_keys {
        let Some(Operand::Copy(receiver) | Operand::Move(receiver)) = args.first() else {
            return false;
        };
        if !types.primitive_map_keys(receiver) {
            return false;
        }
    }
    true
}

struct LocalTypes<'a> {
    env: &'a EscapeLocalEnv<'a>,
    body: &'a MirFunctionBody,
}

impl<'a> LocalTypes<'a> {
    fn may_finalize(&self, class: TypeDefId) -> bool {
        match self.env.type_defs.get(class.as_usize()) {
            Some((_, td)) => match &td.decl {
                LocalTypeDecl::Class(cls) => cls.cleanup.is_some(),
                _ => true,
            },
            None => true,
        }
    }

    fn local_ty(&self, place: &Place) -> Option<&'a RuntimeTy> {
        match place {
            Place::Local(local) if !self.body.locals[local.0].is_captured => {
                Some(&self.body.locals[local.0].ty)
            }
            _ => None,
        }
    }

    fn immutable(&self, place: &Place) -> bool {
        match place {
            Place::Local(local) => {
                let decl = &self.body.locals[local.0];
                !decl.is_captured && immutable(&decl.ty)
            }
            Place::Deref(CellId::Local(local)) => immutable(&self.body.locals[local.0].ty),
            Place::Field { base, field } => {
                if let Place::Local(_) = base.as_ref()
                    && let Some(RuntimeTy::Class(class_id, _)) = self.local_ty(base)
                    && let Some((_, td)) = self.env.type_defs.get(class_id.as_usize())
                    && let LocalTypeDecl::Class(cls) = &td.decl
                {
                    cls.fields
                        .get(*field)
                        .is_some_and(|f| immutable_value(&f.ty))
                } else {
                    false
                }
            }
            Place::Index { base, .. } => match self.local_ty(base) {
                Some(RuntimeTy::List(element)) => immutable(element),
                Some(RuntimeTy::Map { value, .. }) => immutable(value),
                _ => false,
            },
            Place::Capture(_) | Place::Deref(CellId::Capture(_)) => false,
        }
    }

    fn primitive_map_keys(&self, place: &Place) -> bool {
        match place {
            Place::Field { base, field } => {
                if let Place::Local(_) = base.as_ref()
                    && let Some(RuntimeTy::Class(class_id, _)) = self.local_ty(base)
                    && let Some((_, td)) = self.env.type_defs.get(class_id.as_usize())
                    && let LocalTypeDecl::Class(cls) = &td.decl
                {
                    cls.fields.get(*field).is_some_and(
                        |f| matches!(&f.ty, RuntimeTy::Map { key, .. } if is_primitive(key)),
                    )
                } else {
                    false
                }
            }
            _ => {
                matches!(self.local_ty(place), Some(RuntimeTy::Map { key, .. }) if is_primitive(key))
            }
        }
    }
}

fn immutable(ty: &RuntimeTy) -> bool {
    !matches!(ty, RuntimeTy::Null) && immutable_value(ty)
}

fn immutable_value(ty: &RuntimeTy) -> bool {
    match ty {
        RuntimeTy::Int
        | RuntimeTy::Bigint
        | RuntimeTy::Float
        | RuntimeTy::String
        | RuntimeTy::Bool
        | RuntimeTy::Null
        | RuntimeTy::Literal(..)
        | RuntimeTy::Enum(_)
        | RuntimeTy::EnumVariant(..) => true,
        RuntimeTy::Union(members) => members.iter().all(immutable_value),
        _ => false,
    }
}

fn is_primitive(ty: &RuntimeTy) -> bool {
    match ty {
        RuntimeTy::Int | RuntimeTy::String | RuntimeTy::Bool => true,
        RuntimeTy::Literal(literal, _) => {
            matches!(
                literal,
                Literal::Int(_) | Literal::String(_) | Literal::Bool(_)
            )
        }
        _ => false,
    }
}

struct Graph<'a> {
    types: &'a LocalTypes<'a>,
    parent: Vec<usize>,
    shared: Vec<bool>,
    contents: Vec<Option<usize>>,
    locals: usize,
}

impl<'a> Graph<'a> {
    fn new(locals: usize, types: &'a LocalTypes<'a>) -> Self {
        Self {
            types,
            parent: (0..locals).collect(),
            shared: vec![false; locals],
            contents: vec![None; locals],
            locals,
        }
    }

    fn fresh(&mut self) -> usize {
        let node = self.parent.len();
        self.parent.push(node);
        self.shared.push(false);
        self.contents.push(None);
        node
    }

    fn shared(&mut self) -> usize {
        let node = self.fresh();
        self.shared[node] = true;
        node
    }

    fn find(&mut self, mut node: usize) -> usize {
        while self.parent[node] != node {
            let grandparent = self.parent[self.parent[node]];
            self.parent[node] = grandparent;
            node = grandparent;
        }
        node
    }

    fn mark_shared(&mut self, node: usize) {
        let root = self.find(node);
        self.shared[root] = true;
    }

    fn contents_of(&mut self, node: Option<usize>) -> usize {
        let Some(node) = node else {
            return self.shared();
        };
        let root = self.find(node);
        if let Some(contents) = self.contents[root] {
            return self.find(contents);
        }
        let contents = self.fresh();
        self.contents[root] = Some(contents);
        contents
    }

    fn operand(&mut self, operand: &Operand) -> Option<usize> {
        match operand {
            Operand::Copy(place) | Operand::Move(place) => {
                (!self.types.immutable(place)).then(|| self.read(place))
            }
            Operand::Constant(constant) => match constant {
                Constant::Int(_)
                | Constant::Float(_)
                | Constant::Bool(_)
                | Constant::Null
                | Constant::OmittedArg
                | Constant::Bigint(_)
                | Constant::String(_)
                | Constant::Function(_)
                | Constant::GenericFunction { .. }
                | Constant::GlobalInitializer(_)
                | Constant::EnumVariant { .. } => None,
                Constant::GlobalItem(_) => Some(self.shared()),
            },
        }
    }

    fn read(&mut self, place: &Place) -> usize {
        match place {
            Place::Local(local) => local.0,
            Place::Field { base, .. } | Place::Index { base, .. } => {
                let base = self.read(base);
                self.contents_of(Some(base))
            }
            Place::Capture(_) | Place::Deref(_) => self.shared(),
        }
    }

    fn write(&mut self, place: &Place, value: Option<usize>) {
        if self.types.immutable(place) {
            return;
        }
        let into = match place {
            Place::Local(local) => local.0,
            Place::Field { base, .. } | Place::Index { base, .. } => {
                let base = self.read(base);
                self.contents_of(Some(base))
            }
            Place::Capture(_) | Place::Deref(_) => self.shared(),
        };
        self.flow(Some(into), value);
    }

    fn write_shared(&mut self, place: &Place) {
        let shared = self.shared();
        self.write(place, Some(shared));
    }

    fn leak(&mut self, operand: &Operand) {
        let value = self.operand(operand);
        let shared = self.shared();
        self.flow(Some(shared), value);
    }

    fn unknown(&mut self, args: &[Operand], destination: &Place, callee: Option<&Operand>) {
        for arg in args.iter().chain(callee) {
            self.leak(arg);
        }
        self.write_shared(destination);
    }

    fn statement(&mut self, kind: &StatementKind) {
        match kind {
            StatementKind::Assign { destination, value } => {
                let value = self.rvalue(value);
                self.write(destination, value);
            }
            StatementKind::Drop(_) | StatementKind::Nop => {}
            StatementKind::FreshCell { local, .. } => {
                self.mark_shared(local.0);
            }
            StatementKind::Intrinsic { op, args } => match op {
                IntrinsicOp::Log(_) | IntrinsicOp::ApplyTraceHook => {
                    for arg in args {
                        self.leak(arg);
                    }
                }
                IntrinsicOp::BindType { .. } | IntrinsicOp::BuiltinTraceHook(_) => {}
            },
            StatementKind::VirtualFieldStore {
                receiver, value, ..
            } => {
                let receiver = self.operand(receiver);
                let value = self.operand(value);
                let contents = Some(self.contents_of(receiver));
                self.flow(contents, value);
            }
            StatementKind::StoreGlobal { value, .. } => self.leak(value),
        }
    }

    fn rvalue(&mut self, rvalue: &Rvalue) -> Option<usize> {
        match rvalue {
            Rvalue::Use(operand) | Rvalue::Narrow(operand) | Rvalue::Widen(operand) => {
                self.operand(operand)
            }
            Rvalue::Take(place) => self.operand(&Operand::Copy(place.clone())),
            Rvalue::Array(_, elements) => {
                let array = self.fresh();
                let contents = Some(self.contents_of(Some(array)));
                for element in elements {
                    let element = self.operand(element);
                    self.flow(contents, element);
                }
                Some(array)
            }
            Rvalue::Map(_, _, entries) => {
                let map = self.fresh();
                let contents = Some(self.contents_of(Some(map)));
                for (key, value) in entries {
                    let key = self.operand(key);
                    let value = self.operand(value);
                    self.flow(contents, key);
                    self.flow(contents, value);
                }
                Some(map)
            }
            Rvalue::Aggregate { kind, fields } => {
                let object = self.fresh();
                let contents = Some(self.contents_of(Some(object)));
                for field in fields {
                    let field = self.operand(field);
                    self.flow(contents, field);
                }
                if let AggregateKind::Class { class, .. } = kind
                    && self.types.may_finalize(*class)
                {
                    let shared = self.shared();
                    self.flow(Some(shared), contents);
                }
                Some(object)
            }
            Rvalue::Uint8Array(_) => Some(self.fresh()),
            Rvalue::VirtualFieldAccess { receiver, .. } => {
                let receiver = self.operand(receiver);
                Some(self.contents_of(receiver))
            }
            Rvalue::MakeBoundMethod { receiver, .. }
            | Rvalue::MakeVirtualBoundMethod { receiver, .. }
            | Rvalue::MakeGenericFunctionFromValue {
                value: receiver, ..
            } => {
                self.leak(receiver);
                Some(self.shared())
            }
            Rvalue::MakeClosure { .. }
            | Rvalue::MakeVirtualFunction { .. }
            | Rvalue::MakeGenericFunction { .. }
            | Rvalue::LoadType { .. }
            | Rvalue::CurrentPackage
            | Rvalue::TraceHookSettings { .. } => Some(self.shared()),
            Rvalue::Heap { op, args } => {
                if let Some(effect) = op.escape_effect()
                    && matches_heap_effect(self.types, effect, op.value_arity(), args)
                {
                    self.apply_builtin(effect, args)
                } else {
                    for arg in args {
                        self.leak(arg);
                    }
                    Some(self.shared())
                }
            }
            Rvalue::BinaryOp { .. }
            | Rvalue::UnaryOp { .. }
            | Rvalue::Convert { .. }
            | Rvalue::Discriminant(_)
            | Rvalue::TypeTag(_)
            | Rvalue::Len(_)
            | Rvalue::IsType { .. }
            | Rvalue::IsTypeTag { .. }
            | Rvalue::IsOmitted(_)
            | Rvalue::ConcatStrings(_)
            | Rvalue::SatisfiesBound { .. } => None,
        }
    }

    fn apply_builtin(&mut self, effect: HeapEscapeEffect, args: &[Operand]) -> Option<usize> {
        if let HeapEscapeReturn::FreshHolding(elements) = effect.returns {
            let holder = self.fresh();
            let contents = Some(self.contents_of(Some(holder)));
            for &element in elements {
                let element = self.operand(&args[element]);
                self.flow(contents, element);
            }
            return Some(holder);
        }
        let receiver = self.operand(&args[0]);
        let contents = receiver.map(|receiver| self.contents_of(Some(receiver)));
        if effect.leaks_contents
            && let Some(contents) = contents
        {
            self.mark_shared(contents);
        }
        for &kept in effect.keeps {
            if contents.is_some() {
                let value = self.operand(&args[kept]);
                self.flow(contents, value);
            } else {
                self.leak(&args[kept]);
            }
        }
        match effect.returns {
            HeapEscapeReturn::Nothing => None,
            HeapEscapeReturn::Element => contents,
            HeapEscapeReturn::FreshHolding(_) => unreachable!("returned above"),
            HeapEscapeReturn::Fresh(sources) => {
                let copy = self.fresh();
                let copy_contents = Some(self.contents_of(Some(copy)));
                self.flow(copy_contents, contents);
                for &source in sources {
                    let source = self.operand(&args[source]);
                    let source_contents = Some(self.contents_of(source));
                    self.flow(copy_contents, source_contents);
                }
                Some(copy)
            }
        }
    }

    fn flow(&mut self, into: Option<usize>, value: Option<usize>) {
        if let (Some(into), Some(value)) = (into, value) {
            self.union(into, value);
        }
    }

    fn union(&mut self, a: usize, b: usize) {
        let mut pending = vec![(a, b)];
        while let Some((a, b)) = pending.pop() {
            let (a, b) = (self.find(a), self.find(b));
            if a == b {
                continue;
            }
            self.parent[b] = a;
            self.shared[a] |= self.shared[b];
            match (self.contents[a], self.contents[b]) {
                (Some(x), Some(y)) => pending.push((x, y)),
                (None, Some(y)) => self.contents[a] = Some(y),
                (_, None) => {}
            }
        }
    }

    fn finish(mut self, arity: usize) -> LocalEscapeFacts {
        let params = arity.min(self.locals.saturating_sub(1));
        for local in 1..=params {
            self.mark_shared(local);
        }
        let nodes = self.parent.len();
        let roots: Vec<usize> = (0..nodes).map(|node| self.find(node)).collect();
        let mut contents: Vec<Option<usize>> = vec![None; nodes];
        for node in 0..nodes {
            if let Some(inner) = self.contents[node] {
                contents[roots[node]] = Some(roots[inner]);
            }
        }
        let mut shared = vec![false; nodes];
        let mut pending: Vec<usize> = (0..nodes)
            .filter(|&node| self.shared[node])
            .map(|node| roots[node])
            .collect();
        for &node in &pending {
            shared[node] = true;
        }
        while let Some(node) = pending.pop() {
            if let Some(inner) = contents[node]
                && !std::mem::replace(&mut shared[inner], true)
            {
                pending.push(inner);
            }
        }

        LocalEscapeFacts {
            local_node: roots[..self.locals].to_vec(),
            shared,
            contents,
        }
    }
}

#[derive(Debug)]
pub(crate) struct Effect {
    arity: usize,
    keeps: &'static [usize],
    returns: Returns,
    compares_keys: bool,
    leaks_contents: bool,
}

impl Effect {
    const fn as_heap_effect(&self) -> HeapEscapeEffect {
        HeapEscapeEffect {
            keeps: self.keeps,
            returns: match self.returns {
                Returns::Nothing => HeapEscapeReturn::Nothing,
                Returns::Element => HeapEscapeReturn::Element,
                Returns::Fresh(sources) => HeapEscapeReturn::Fresh(sources),
            },
            compares_keys: self.compares_keys,
            leaks_contents: self.leaks_contents,
        }
    }
}

#[derive(Debug)]
enum Returns {
    Nothing,
    Element,
    Fresh(&'static [usize]),
}

fn lookup_effect(native_key: &str) -> Option<&'static Effect> {
    EFFECTS
        .iter()
        .find(|(name, _)| *name == native_key)
        .map(|(_, effect)| effect)
}

const EFFECTS: &[(&str, Effect)] = &[
    (
        "baml.String.length",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Nothing,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.Array.length",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Nothing,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.Array.at",
        Effect {
            arity: 2,
            keeps: &[],
            returns: Returns::Element,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.Array.push",
        Effect {
            arity: 2,
            keeps: &[1],
            returns: Returns::Nothing,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.Array.pop",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Element,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.Array.remove_at",
        Effect {
            arity: 2,
            keeps: &[],
            returns: Returns::Element,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.Array.concat",
        Effect {
            arity: 2,
            keeps: &[],
            returns: Returns::Fresh(&[1]),
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.Array.reverse",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Fresh(&[]),
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.Array.slice",
        Effect {
            arity: 3,
            keeps: &[],
            returns: Returns::Fresh(&[]),
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.Array.clear",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Nothing,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.Array.shift",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Element,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.Array.unshift",
        Effect {
            arity: 2,
            keeps: &[1],
            returns: Returns::Nothing,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.Array.insert",
        Effect {
            arity: 3,
            keeps: &[1],
            returns: Returns::Nothing,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.Map.length",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Nothing,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.Map.has",
        Effect {
            arity: 2,
            keeps: &[],
            returns: Returns::Nothing,
            compares_keys: true,
            leaks_contents: false,
        },
    ),
    (
        "baml.Map.keys",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Fresh(&[]),
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.Map.values",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Fresh(&[]),
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.Map.set",
        Effect {
            arity: 3,
            keeps: &[1, 2],
            returns: Returns::Element,
            compares_keys: true,
            leaks_contents: false,
        },
    ),
    (
        "baml.Map.get",
        Effect {
            arity: 2,
            keeps: &[],
            returns: Returns::Element,
            compares_keys: true,
            leaks_contents: false,
        },
    ),
    (
        "baml.Map.index",
        Effect {
            arity: 2,
            keeps: &[],
            returns: Returns::Element,
            compares_keys: true,
            leaks_contents: false,
        },
    ),
    (
        "baml.Map.delete",
        Effect {
            arity: 2,
            keeps: &[],
            returns: Returns::Element,
            compares_keys: true,
            leaks_contents: false,
        },
    ),
    (
        "baml.Map.get_or_insert",
        Effect {
            arity: 3,
            keeps: &[1, 2],
            returns: Returns::Element,
            compares_keys: true,
            leaks_contents: false,
        },
    ),
    (
        "baml.Map.clear",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Nothing,
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.String.split",
        Effect {
            arity: 2,
            keeps: &[],
            returns: Returns::Fresh(&[]),
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.String.chars",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Fresh(&[]),
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.String.lines",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Fresh(&[]),
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.String.to_utf8",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Fresh(&[]),
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.String.to_code_points",
        Effect {
            arity: 1,
            keeps: &[],
            returns: Returns::Fresh(&[]),
            compares_keys: false,
            leaks_contents: false,
        },
    ),
    (
        "baml.Array.join",
        Effect {
            arity: 2,
            keeps: &[],
            returns: Returns::Nothing,
            compares_keys: false,
            leaks_contents: true,
        },
    ),
];
