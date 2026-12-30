//! Structural validation of MIR and its declarations, over any id space: a
//! [`crate::BcuModule`]'s local-or-import tables, a `.bmeta`'s inline section, or a
//! linked program's global ones.

use std::{fmt::Write as _, ops::ControlFlow};

use baml_type::{WireName, wire::DepSlot};

use crate::{
    BcuMeta, ExportedType, InlineMirSection, TableEntry,
    ids::{BcuFileId, BcuSpan, FuncId, GlobalId, TypeDefId},
    mir::{
        BlockId, BlockUse, Constant, FuncUse, GlobalUse, InlineScopeId, Local, LocalUse,
        MirFunction, MirFunctionBody, MirFunctionKind, MirVisitor, Operand, Rvalue, Terminator,
    },
    module::FuncKey,
};

/// Structural invariant violation detected by [`crate::BcuModuleTables::validate`] or a
/// linked program's validation.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BcuValidationError {
    #[error("{context}: dependency slot {slot} is out of bounds (dependencies len = {len})")]
    DepSlotOutOfBounds {
        context: String,
        slot: u32,
        len: usize,
    },
    #[error("{context}: imported entry uses DepSlot::SELF, which is only allowed for sessions")]
    SelfImportNotAllowed { context: String },
    #[error("{context}: local function key uses non-self dependency slot {slot}")]
    LocalFuncNonSelfSlot { context: String, slot: u32 },
    #[error("{context}: {kind} cannot appear as an imported function")]
    InvalidImportedFuncKey { context: String, kind: &'static str },
    #[error("{context}: TypeDefId({id}) out of bounds (len = {len})")]
    TypeDefOutOfBounds {
        context: String,
        id: u32,
        len: usize,
    },
    #[error("{context}: GlobalId({id}) out of bounds (len = {len})")]
    GlobalOutOfBounds {
        context: String,
        id: u32,
        len: usize,
    },
    #[error("{context}: GlobalId({id}) must be local (local_len = {local_len})")]
    GlobalNotLocal {
        context: String,
        id: u32,
        local_len: usize,
    },
    #[error("{context}: FuncId({id}) out of bounds (len = {len})")]
    FuncOutOfBounds {
        context: String,
        id: u32,
        len: usize,
    },
    #[error("{context}: FuncId({id}) must be local (local_len = {local_len})")]
    FuncNotLocal {
        context: String,
        id: u32,
        local_len: usize,
    },
    #[error("{context}: BcuFileId({id}) out of bounds (files len = {len})")]
    FileOutOfBounds {
        context: String,
        id: u32,
        len: usize,
    },
    #[error("file_line_starts len ({line_starts_len}) != files len ({files_len})")]
    FileLineStartsLenMismatch {
        files_len: usize,
        line_starts_len: usize,
    },
    #[error(
        "file_line_starts[{file_idx}] must be non-empty, start with 0, and be strictly ascending"
    )]
    InvalidFileLineStarts { file_idx: usize },
    #[error("{context}: invalid span range start ({start}) > end ({end})")]
    InvalidSpanRange {
        context: String,
        start: u32,
        end: u32,
    },
    #[error("{context}: BlockId({id}) out of bounds (blocks len = {len})")]
    BlockOutOfBounds {
        context: String,
        id: usize,
        len: usize,
    },
    #[error("{context}: block at index {index} has mismatched id BlockId({actual})")]
    BlockIdMismatch {
        context: String,
        index: usize,
        actual: usize,
    },
    #[error("{context}: Local({id}) out of bounds (locals len = {len})")]
    LocalOutOfBounds {
        context: String,
        id: usize,
        len: usize,
    },
    #[error("{context}: capture index {index} out of bounds (captures len = {len})")]
    CaptureOutOfBounds {
        context: String,
        index: usize,
        len: usize,
    },
    #[error("{context}: lambda index {index} out of bounds (lambdas len = {len})")]
    LambdaOutOfBounds {
        context: String,
        index: usize,
        len: usize,
    },
    #[error("{context}: InlineScopeId({id}) out of bounds (inline_scopes len = {len})")]
    InlineScopeOutOfBounds {
        context: String,
        id: u32,
        len: usize,
    },
    #[error("{context}: InlineScopeId({id}) participates in a parent cycle")]
    InlineScopeCycle { context: String, id: u32 },
    #[error(
        "{context}: {constant}(FuncId({id})) names a function of the wrong kind (a \
         GlobalInitializer must name a GlobalInit key, a Function must not)"
    )]
    InvalidConstantFuncKind {
        context: String,
        constant: &'static str,
        id: u32,
    },
    #[error("{context}: heap op `{op}` expects {expected} {what} args, got {got}")]
    HeapArity {
        context: String,
        op: &'static str,
        what: &'static str,
        expected: usize,
        got: usize,
    },
    #[error(
        "{context}: unresolved deferred site token `Rvalue::Site({token:?})` in finalized .bcu"
    )]
    UnresolvedSiteToken {
        context: String,
        token: crate::mir::SiteToken,
    },
    #[error("{context}: InlineBodyId({id}) out of bounds (bodies len = {len})")]
    InlineBodyOutOfBounds {
        context: String,
        id: u32,
        len: usize,
    },
    #[error("{context}: an exported inline body {problem}")]
    InlineBody { context: String, problem: String },
}

/// The extent of one id table: ids below `local` are defined by the space
/// itself, ids below `len` exist.
#[derive(Clone, Copy, Debug)]
pub struct Bounds {
    pub local: usize,
    pub len: usize,
}

impl Bounds {
    /// A table whose every entry is defined by the space itself.
    pub const fn all_local(len: usize) -> Self {
        Self { local: len, len }
    }
}

/// The id tables MIR in a space refers to.
pub trait IdSpace {
    fn type_defs(&self) -> Bounds;
    fn globals(&self) -> Bounds;
    fn funcs(&self) -> Bounds;
    fn files(&self) -> usize;
    /// Total valid dependency/package slots (`0..dep_slots()`): in a `.bcu`
    /// module this is `dependencies.len() + 1` (slot 0 = `DepSlot::SELF`),
    /// and in a linked program this is `packages.len()`.
    fn dep_slots(&self) -> usize;
    /// The key of an in-bounds function.
    fn func_key(&self, id: FuncId) -> &FuncKey;
}

impl IdSpace for crate::BcuModuleTables {
    fn type_defs(&self) -> Bounds {
        Bounds {
            local: self.type_defs.local_len(),
            len: self.type_defs.len(),
        }
    }

    fn globals(&self) -> Bounds {
        Bounds {
            local: self.globals.local_len(),
            len: self.globals.len(),
        }
    }

    fn funcs(&self) -> Bounds {
        Bounds {
            local: self.funcs.local_len(),
            len: self.funcs.len(),
        }
    }

    fn files(&self) -> usize {
        self.files.len()
    }

    fn dep_slots(&self) -> usize {
        self.dependencies.len() + 1
    }

    fn func_key(&self, id: FuncId) -> &FuncKey {
        match self.funcs.get(id) {
            Some(TableEntry::Local(local)) => &local.key,
            Some(TableEntry::Import(key)) => key,
            None => unreachable!("func_key of an out-of-bounds FuncId({})", id.raw()),
        }
    }
}

/// The tables of a `.bmeta`'s inline section. It has no imports: a row of
/// another package is in the same table, under that package's slot.
struct InlineSpace<'m> {
    section: &'m InlineMirSection,
    dep_slots: usize,
}

impl IdSpace for InlineSpace<'_> {
    fn type_defs(&self) -> Bounds {
        Bounds::all_local(self.section.type_defs.len())
    }

    fn globals(&self) -> Bounds {
        Bounds::all_local(self.section.globals.len())
    }

    fn funcs(&self) -> Bounds {
        Bounds::all_local(self.section.funcs.len())
    }

    fn files(&self) -> usize {
        self.section.files.len()
    }

    fn dep_slots(&self) -> usize {
        self.dep_slots
    }

    fn func_key(&self, id: FuncId) -> &FuncKey {
        &self.section.funcs[id.as_usize()]
    }
}

type Flow = ControlFlow<BcuValidationError>;

/// What the MIR being checked is part of.
#[derive(Clone, Copy)]
enum Mode<'s> {
    /// A `.bcu` module: a function it defines is its own package's, and no
    /// call-site token is left.
    Module,
    /// A linked program: a module's rules, and heap ops have their arity.
    Linked,
    /// A `.bmeta`'s inline section: its keys name any package's functions, its
    /// bodies may hold call-site tokens, and expanding one must not fail.
    Inline {
        /// Per function of the section, whether it is one of the package's
        /// own inline functions. A body has those expanded already.
        own_inline: &'s [bool],
    },
}

/// Whether an id must be one the space defines itself.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Locality {
    Any,
    Local,
}

/// Counts of the function whose body is being checked.
#[derive(Clone, Copy, Default)]
struct FunctionScope {
    lambdas: usize,
    inline_scopes: usize,
}

/// Counts of the body being checked.
#[derive(Clone, Copy, Default)]
struct BodyScope {
    blocks: usize,
    locals: usize,
    captures: usize,
}

/// Checks that every id, span, local, capture, block, lambda and inline scope
/// a declaration or MIR body refers to is in bounds for its space, that inline
/// scopes are acyclic, and function constants name functions of the right
/// kind; and what its [`Mode`] adds.
struct Validator<'s, S: ?Sized> {
    space: &'s S,
    mode: Mode<'s>,
    context: String,
    function: FunctionScope,
    body: BodyScope,
    /// Per enclosing function, the index the next lambda visited has.
    lambda_path: Vec<usize>,
}

impl<'s, S: IdSpace + ?Sized> Validator<'s, S> {
    fn new(space: &'s S, mode: Mode<'s>) -> Self {
        Self {
            space,
            mode,
            context: String::new(),
            function: FunctionScope::default(),
            body: BodyScope::default(),
            lambda_path: Vec::new(),
        }
    }

    /// Run `walk`, naming the declaration it checks `context` in errors.
    fn check(
        &mut self,
        context: impl Into<String>,
        walk: impl FnOnce(&mut Self) -> Flow,
    ) -> Result<(), BcuValidationError> {
        self.context = context.into();
        self.lambda_path.clear();
        match walk(self) {
            ControlFlow::Continue(()) => Ok(()),
            ControlFlow::Break(err) => Err(err),
        }
    }

    fn fail(&self, err: impl FnOnce(String) -> BcuValidationError) -> Flow {
        ControlFlow::Break(err(self.context.clone()))
    }

    fn within(
        &self,
        index: usize,
        len: usize,
        err: impl FnOnce(String) -> BcuValidationError,
    ) -> Flow {
        if index < len {
            ControlFlow::Continue(())
        } else {
            self.fail(err)
        }
    }

    fn type_def(&self, id: TypeDefId) -> Flow {
        let len = self.space.type_defs().len;
        self.within(id.as_usize(), len, |context| {
            BcuValidationError::TypeDefOutOfBounds {
                context,
                id: id.raw(),
                len,
            }
        })
    }

    fn global(&self, id: GlobalId, locality: Locality) -> Flow {
        let Bounds { local, len } = self.space.globals();
        self.within(id.as_usize(), len, |context| {
            BcuValidationError::GlobalOutOfBounds {
                context,
                id: id.raw(),
                len,
            }
        })?;
        if locality == Locality::Local {
            self.within(id.as_usize(), local, |context| {
                BcuValidationError::GlobalNotLocal {
                    context,
                    id: id.raw(),
                    local_len: local,
                }
            })?;
        }
        ControlFlow::Continue(())
    }

    fn func(&self, id: FuncId, locality: Locality) -> Flow {
        let Bounds { local, len } = self.space.funcs();
        self.within(id.as_usize(), len, |context| {
            BcuValidationError::FuncOutOfBounds {
                context,
                id: id.raw(),
                len,
            }
        })?;
        if locality == Locality::Local {
            self.within(id.as_usize(), local, |context| {
                BcuValidationError::FuncNotLocal {
                    context,
                    id: id.raw(),
                    local_len: local,
                }
            })?;
        }
        ControlFlow::Continue(())
    }

    fn file(&self, id: BcuFileId) -> Flow {
        let len = self.space.files();
        self.within(id.as_usize(), len, |context| {
            BcuValidationError::FileOutOfBounds {
                context,
                id: id.raw(),
                len,
            }
        })
    }

    fn slot(&self, slot: DepSlot) -> Flow {
        let slots = self.space.dep_slots();
        self.within(slot.0 as usize, slots, |context| {
            BcuValidationError::DepSlotOutOfBounds {
                context,
                slot: slot.0,
                len: slots.saturating_sub(1),
            }
        })
    }

    /// `func` can be expanded at a call: it has code, and a local for its
    /// result and each argument.
    fn expandable(&self, func: &MirFunction) -> Flow {
        let problem = match &func.kind {
            MirFunctionKind::Bytecode(body) if body.blocks.is_empty() => "has no blocks".to_owned(),
            MirFunctionKind::Bytecode(body) if body.locals.len() <= func.arity => format!(
                "has {} locals, too few for its result and arity {}",
                body.locals.len(),
                func.arity
            ),
            MirFunctionKind::Bytecode(_) => return ControlFlow::Continue(()),
            _ => "is not MirFunctionKind::Bytecode".to_owned(),
        };
        self.fail(|context| BcuValidationError::InlineBody { context, problem })
    }

    /// What expanding an inline body relies on of the calls in it.
    fn inline_call(&self, terminator: &Terminator, own_inline: &[bool]) -> Flow {
        let Terminator::Call {
            callee,
            args,
            ntypeargs,
            has_trace,
            ..
        } = terminator
        else {
            return ControlFlow::Continue(());
        };
        let reserved = ntypeargs.saturating_add(usize::from(*has_trace));
        let problem = if reserved > args.len() {
            format!(
                "has a call whose ntypeargs ({ntypeargs}) + has_trace ({}) exceeds args.len() ({})",
                usize::from(*has_trace),
                args.len()
            )
        } else if let Operand::Constant(Constant::Function(func)) = callee
            && own_inline.get(func.as_usize()) == Some(&true)
        {
            format!(
                "contains an unflattened direct call to its own package's inline FuncId({})",
                func.raw()
            )
        } else {
            return ControlFlow::Continue(());
        };
        self.fail(|context| BcuValidationError::InlineBody { context, problem })
    }

    fn heap_arity(
        &self,
        op: &'static str,
        what: &'static str,
        expected: usize,
        got: usize,
    ) -> Flow {
        if !matches!(self.mode, Mode::Linked) || expected == got {
            ControlFlow::Continue(())
        } else {
            self.fail(|context| BcuValidationError::HeapArity {
                context,
                op,
                what,
                expected,
                got,
            })
        }
    }

    /// Parent ids of `func`'s inline scopes never lead back to the scope.
    fn inline_scopes_acyclic(&self, func: &MirFunction) -> Flow {
        let len = func.inline_scopes.len();
        for (idx, scope) in func.inline_scopes.iter().enumerate() {
            let mut cursor = scope.parent;
            let mut steps = 0;
            while let Some(id) = cursor {
                if id.as_usize() == idx || steps >= len {
                    return self.fail(|context| BcuValidationError::InlineScopeCycle {
                        context,
                        id: u32::try_from(idx).unwrap_or(u32::MAX),
                    });
                }
                steps += 1;
                cursor = func.inline_scopes.get(id.as_usize()).and_then(|s| s.parent);
            }
        }
        ControlFlow::Continue(())
    }
}

impl<'m, S: IdSpace + ?Sized> MirVisitor<'m, BcuValidationError> for Validator<'_, S> {
    fn visit_type_def(&mut self, id: &TypeDefId) -> Flow {
        self.type_def(*id)
    }

    fn visit_func(&mut self, id: &FuncId, use_: FuncUse) -> Flow {
        let locality = if use_ == FuncUse::ImplMethod {
            Locality::Local
        } else {
            Locality::Any
        };
        self.func(*id, locality)?;
        let names_global_init = matches!(self.space.func_key(*id), FuncKey::GlobalInit(_));
        let constant = match use_ {
            FuncUse::Constant if names_global_init => "Constant::Function",
            FuncUse::GlobalInitializer if !names_global_init => "Constant::GlobalInitializer",
            _ => return ControlFlow::Continue(()),
        };
        self.fail(|context| BcuValidationError::InvalidConstantFuncKind {
            context,
            constant,
            id: id.raw(),
        })
    }

    fn visit_global(&mut self, id: &GlobalId, use_: GlobalUse) -> Flow {
        let locality = if use_ == GlobalUse::Init {
            Locality::Local
        } else {
            Locality::Any
        };
        self.global(*id, locality)
    }

    fn visit_file(&mut self, id: &BcuFileId) -> Flow {
        self.file(*id)
    }

    fn visit_span(&mut self, span: &'m Option<BcuSpan>) -> Flow {
        let Some(span) = span else {
            return ControlFlow::Continue(());
        };
        self.file(span.file)?;
        if span.start > span.end {
            return self.fail(|context| BcuValidationError::InvalidSpanRange {
                context,
                start: span.start,
                end: span.end,
            });
        }
        ControlFlow::Continue(())
    }

    fn visit_local(&mut self, local: &Local, _use: LocalUse) -> Flow {
        let len = self.body.locals;
        self.within(local.0, len, |context| {
            BcuValidationError::LocalOutOfBounds {
                context,
                id: local.0,
                len,
            }
        })
    }

    fn visit_capture(&mut self, index: &usize) -> Flow {
        let len = self.body.captures;
        self.within(*index, len, |context| {
            BcuValidationError::CaptureOutOfBounds {
                context,
                index: *index,
                len,
            }
        })
    }

    fn visit_block_ref(&mut self, block: &BlockId, _use: BlockUse) -> Flow {
        let len = self.body.blocks;
        self.within(block.0, len, |context| {
            BcuValidationError::BlockOutOfBounds {
                context,
                id: block.0,
                len,
            }
        })
    }

    fn visit_lambda_ref(&mut self, index: &usize) -> Flow {
        let len = self.function.lambdas;
        self.within(*index, len, |context| {
            BcuValidationError::LambdaOutOfBounds {
                context,
                index: *index,
                len,
            }
        })
    }

    fn visit_inline_scope_ref(&mut self, scope: &InlineScopeId) -> Flow {
        let len = self.function.inline_scopes;
        self.within(scope.as_usize(), len, |context| {
            BcuValidationError::InlineScopeOutOfBounds {
                context,
                id: scope.0,
                len,
            }
        })
    }

    fn visit_rvalue(&mut self, rvalue: &'m Rvalue) -> Flow {
        match rvalue {
            Rvalue::Heap { op, args } => {
                self.heap_arity(op.name(), "value", op.value_arity(), args.len())?;
            }
            Rvalue::Site(token) if !matches!(self.mode, Mode::Inline { .. }) => {
                return self.fail(|context| BcuValidationError::UnresolvedSiteToken {
                    context,
                    token: *token,
                });
            }
            Rvalue::PackageConst(slot) => self.slot(*slot)?,
            _ => {}
        }
        self.super_rvalue(rvalue)
    }

    fn visit_terminator(&mut self, terminator: &'m Terminator) -> Flow {
        if let Terminator::HeapCall {
            op,
            type_args,
            args,
            ..
        } = terminator
        {
            self.heap_arity(op.name(), "type", op.type_arity(), type_args.len())?;
            self.heap_arity(op.name(), "value", op.value_arity(), args.len())?;
        }
        if let Mode::Inline { own_inline } = self.mode {
            self.inline_call(terminator, own_inline)?;
        }
        self.super_terminator(terminator)
    }

    fn visit_func_key(&mut self, key: &'m FuncKey) -> Flow {
        let slot = match key {
            FuncKey::Free(wire) => wire.slot(),
            FuncKey::ImplMethod { slot, .. } => *slot,
            _ => DepSlot::SELF,
        };
        if matches!(self.mode, Mode::Inline { .. }) {
            self.slot(slot)?;
        } else if !slot.is_self() {
            return self.fail(|context| BcuValidationError::LocalFuncNonSelfSlot {
                context,
                slot: slot.0,
            });
        }
        self.super_func_key(key)
    }

    fn visit_function(&mut self, func: &'m MirFunction) -> Flow {
        let context_len = self.context.len();
        if let Some(next) = self.lambda_path.last_mut() {
            let _ = write!(self.context, " lambda[{next}]");
            *next += 1;
        }
        self.inline_scopes_acyclic(func)?;
        if matches!(self.mode, Mode::Inline { .. }) {
            self.expandable(func)?;
        }
        let outer = std::mem::replace(
            &mut self.function,
            FunctionScope {
                lambdas: func.lambdas.len(),
                inline_scopes: func.inline_scopes.len(),
            },
        );
        self.lambda_path.push(0);
        self.super_function(func)?;
        self.lambda_path.pop();
        self.function = outer;
        self.context.truncate(context_len);
        ControlFlow::Continue(())
    }

    fn visit_body(&mut self, body: &'m MirFunctionBody) -> Flow {
        let outer = std::mem::replace(
            &mut self.body,
            BodyScope {
                blocks: body.blocks.len(),
                locals: body.locals.len(),
                captures: body.captures.len(),
            },
        );
        if !body.blocks.is_empty() {
            self.visit_block_ref(&body.entry, BlockUse::Successor)?;
        }
        for (index, block) in body.blocks.iter().enumerate() {
            if block.id.0 != index {
                return self.fail(|context| BcuValidationError::BlockIdMismatch {
                    context,
                    index,
                    actual: block.id.0,
                });
            }
        }
        self.super_body(body)?;
        self.body = outer;
        ControlFlow::Continue(())
    }
}

/// Every file has its line starts: ascending from 0.
fn check_line_starts(files: &[String], line_starts: &[Vec<u32>]) -> Result<(), BcuValidationError> {
    if line_starts.len() != files.len() {
        return Err(BcuValidationError::FileLineStartsLenMismatch {
            files_len: files.len(),
            line_starts_len: line_starts.len(),
        });
    }
    for (file_idx, starts) in line_starts.iter().enumerate() {
        if starts.first() != Some(&0) || starts.windows(2).any(|w| w[0] >= w[1]) {
            return Err(BcuValidationError::InvalidFileLineStarts { file_idx });
        }
    }
    Ok(())
}

impl BcuMeta {
    /// Verify that every id, slot and span of the inline section is in bounds,
    /// that every inline row has a body, and that each body can be expanded.
    /// A body may hold call-site tokens (`Rvalue::Site`).
    pub(crate) fn validate_inline_mir(&self) -> Result<(), BcuValidationError> {
        let section = &self.inline_mir;
        check_line_starts(&section.files, &section.file_line_starts)?;
        for function in self.inline_candidates() {
            if let Some(inline) = function.inline
                && inline.body.as_usize() >= section.bodies.len()
            {
                return Err(BcuValidationError::InlineBodyOutOfBounds {
                    context: format!("exported function `{}`", function.name),
                    id: inline.body.raw(),
                    len: section.bodies.len(),
                });
            }
        }

        let own_inline: Vec<bool> = (section.funcs.iter())
            .map(|key| self.is_own_inline(key))
            .collect();
        let space = InlineSpace {
            section,
            dep_slots: self.dependencies.len() + 1,
        };
        let mut v = Validator::new(
            &space,
            Mode::Inline {
                own_inline: &own_inline,
            },
        );
        for &(file, owner) in &section.foreign_file_owners {
            v.check(format!("inline file owner {}", file.raw()), |v| {
                v.file(file)?;
                v.slot(owner)
            })?;
        }
        for (idx, type_def) in section.type_defs.iter().enumerate() {
            v.check(format!("inline type_def {idx}"), |v| {
                v.slot(type_def.wire_name().slot())
            })?;
        }
        for (idx, global) in section.globals.iter().enumerate() {
            v.check(format!("inline global {idx}"), |v| {
                v.slot(global.wire_name().slot())
            })?;
        }
        for (idx, key) in section.funcs.iter().enumerate() {
            v.check(format!("inline func {idx}"), |v| v.visit_func_key(key))?;
        }
        for (idx, body) in section.bodies.iter().enumerate() {
            v.check(format!("inline body {idx}"), |v| v.visit_function(body))?;
        }
        Ok(())
    }

    /// The rows an `inline function` can be: free functions and class methods.
    fn inline_candidates(&self) -> impl Iterator<Item = &crate::ExportedFunction<WireName>> {
        let functions = self.rows.functions.values().flat_map(|rows| rows.values());
        let types = self.rows.types.values().flat_map(|rows| rows.values());
        let methods = types.flat_map(|row| match row {
            ExportedType::Class { methods, .. } => methods.as_slice(),
            _ => &[],
        });
        functions.chain(methods)
    }

    /// Whether `key` names one of this package's own inline functions.
    fn is_own_inline(&self, key: &FuncKey) -> bool {
        let row = match key {
            FuncKey::Free(name) if name.slot().is_self() => {
                (self.rows.functions.get(name.namespace())).and_then(|rows| rows.get(name.name()))
            }
            FuncKey::Method { class, name } => (self.inline_mir.type_defs.get(class.as_usize()))
                .map(crate::TypeDefRef::wire_name)
                .filter(|class| class.slot().is_self())
                .and_then(|class| self.rows.types.get(class.namespace())?.get(class.name()))
                .and_then(|row| match row {
                    ExportedType::Class { methods, .. } => {
                        methods.iter().find(|method| method.name == *name)
                    }
                    _ => None,
                }),
            _ => None,
        };
        row.is_some_and(|row| row.inline.is_some())
    }
}

impl crate::BcuModuleTables {
    /// Verify all internal table bounds, span ranges, CFG references, and
    /// local/import invariants.
    ///
    /// Pass `allow_self_imports = false` for compiled packages (rejects
    /// imported entries carrying [`DepSlot::SELF`]), and
    /// `allow_self_imports = true` for `Session.eval` submissions (which
    /// import declarations from earlier submissions at [`DepSlot::SELF`]).
    pub fn validate(&self, allow_self_imports: bool) -> Result<(), BcuValidationError> {
        check_line_starts(&self.files, &self.file_line_starts)?;

        let import_slot = |slot: DepSlot, context: &str| -> Result<(), BcuValidationError> {
            if slot.is_self() {
                return if allow_self_imports {
                    Ok(())
                } else {
                    Err(BcuValidationError::SelfImportNotAllowed {
                        context: context.to_owned(),
                    })
                };
            }
            let index = slot
                .dependency_index()
                .unwrap_or_else(|| unreachable!("non-self DepSlot has dependency_index"));
            if index >= self.dependencies.len() {
                return Err(BcuValidationError::DepSlotOutOfBounds {
                    context: context.to_owned(),
                    slot: slot.0,
                    len: self.dependencies.len(),
                });
            }
            Ok(())
        };
        // An imported key naming a local declaration is only legal in sessions.
        let foreign = |is_local: bool, context: &str| -> Result<(), BcuValidationError> {
            if is_local && !allow_self_imports {
                return Err(BcuValidationError::SelfImportNotAllowed {
                    context: context.to_owned(),
                });
            }
            Ok(())
        };

        let mut v = Validator::new(self, Mode::Module);
        for &(file_id, dep_slot) in &self.foreign_file_owners {
            let ctx = format!("foreign_file_owner file {}", file_id.raw());
            v.check(ctx.clone(), |v| v.file(file_id))?;
            import_slot(dep_slot, &ctx)?;
        }

        for (id, local) in self.type_defs.iter_locals() {
            v.check(format!("local type_def {}", id.raw()), |v| {
                v.visit_local_type_def(local)
            })?;
        }
        for (id, import) in self.type_defs.iter_imports() {
            import_slot(
                import.wire_name().slot(),
                &format!("imported type_def {}", id.raw()),
            )?;
        }

        for (id, local) in self.globals.iter_locals() {
            v.check(format!("local global {}", id.raw()), |v| {
                v.visit_local_global(local)
            })?;
        }
        for (id, import) in self.globals.iter_imports() {
            import_slot(
                import.wire_name().slot(),
                &format!("imported global {}", id.raw()),
            )?;
        }

        for (id, local) in self.funcs.iter_locals() {
            v.check(format!("local func {}", id.raw()), |v| {
                v.visit_local_func(local)
            })?;
        }
        for (id, key) in self.funcs.iter_imports() {
            let ctx = format!("imported func {}", id.raw());
            match key {
                FuncKey::Free(wire) => import_slot(wire.slot(), &ctx)?,
                FuncKey::Method { class: owner, .. }
                | FuncKey::InterfaceDefault {
                    interface: owner, ..
                }
                | FuncKey::DefaultImplMethod {
                    interface: owner, ..
                } => {
                    v.check(ctx.clone(), |v| v.type_def(*owner))?;
                    foreign(self.type_defs.is_local(*owner), &ctx)?;
                }
                FuncKey::ImplMethod { slot, impl_key, .. } => {
                    import_slot(*slot, &ctx)?;
                    v.check(ctx, |v| v.visit_impl_key(impl_key))?;
                }
                FuncKey::GlobalInit(global) => {
                    v.check(ctx.clone(), |v| v.global(*global, Locality::Any))?;
                    foreign(self.globals.is_local(*global), &ctx)?;
                }
                FuncKey::PackageInit
                | FuncKey::TagThunk { .. }
                | FuncKey::FunctionTagThunk { .. } => {
                    return Err(BcuValidationError::InvalidImportedFuncKey {
                        context: ctx,
                        kind: match key {
                            FuncKey::PackageInit => "PackageInit",
                            FuncKey::TagThunk { .. } => "TagThunk",
                            FuncKey::FunctionTagThunk { .. } => "FunctionTagThunk",
                            _ => unreachable!(),
                        },
                    });
                }
            }
        }

        for (idx, rule) in self.impl_rules.iter().enumerate() {
            v.check(format!("impl_rule {idx}"), |v| v.visit_impl_rule(rule))?;
        }

        if let Some(func) = self.init_func {
            v.check("init_func", |v| v.func(func, Locality::Local))?;
        }
        for &(wk, id) in &self.well_known_types {
            v.check(format!("well_known_types[{wk:?}]"), |v| v.type_def(id))?;
        }
        Ok(())
    }
}

/// Check every local declaration and MIR body of a whole space whose tables
/// are all local, as a linked program's are, and that its heap ops have
/// their arity.
pub fn validate_local_tables<'m, S: IdSpace + ?Sized>(
    space: &S,
    type_defs: impl IntoIterator<Item = &'m crate::LocalTypeDef>,
    globals: impl IntoIterator<Item = &'m crate::LocalGlobal>,
    funcs: impl IntoIterator<Item = &'m crate::LocalFunc>,
    impl_rules: impl IntoIterator<Item = &'m crate::mir::ImplRule>,
) -> Result<(), BcuValidationError> {
    let mut v = Validator::new(space, Mode::Linked);
    for (idx, def) in type_defs.into_iter().enumerate() {
        v.check(format!("type_def {idx}"), |v| v.visit_local_type_def(def))?;
    }
    for (idx, global) in globals.into_iter().enumerate() {
        v.check(format!("global {idx}"), |v| v.visit_local_global(global))?;
    }
    for (idx, func) in funcs.into_iter().enumerate() {
        v.check(format!("func {idx}"), |v| v.visit_local_func(func))?;
    }
    for (idx, rule) in impl_rules.into_iter().enumerate() {
        v.check(format!("impl_rule {idx}"), |v| v.visit_impl_rule(rule))?;
    }
    Ok(())
}
