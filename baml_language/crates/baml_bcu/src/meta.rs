//! `.bmeta` wire schema: [`BcuMeta`] and [`PackageInterface`].
//!
//! Every type here is pure data with deterministic Borsh serialization and no
//! dependency on Salsa or compiler internals.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
};

use baml_base::{ClaimedIdentity, Name, RustPayloadKind};
use baml_type::{
    BuiltinKind, ClassCrossing, DefaultCompilerHead, FunctionParamTy, Head, Interface, ParamTy, Ty,
    WireName, wire::Dependencies,
};
use indexmap::IndexMap;

use crate::{
    ids::{BcuFileId, GlobalRef, TypeDefRef},
    mir::{FunctionOrigin, MirFunction},
    module::FuncKey,
};

/// The version every interface this compiler exports is stamped with.
pub const COMPILER_VERSION: &str = baml_version::CANONICAL_VERSION;

/// A package interface as an artifact carries it (`.bmeta`): the rows, with
/// every head addressed by a slot of the blob's own dependency table.
///
/// The table is the blob's whole view of the world outside the exporting
/// package: a [`Locator::Package`] entry for EVERY direct non-prelude edge,
/// carrying the digest of the interface the export read, so this blob's
/// digest is Merkle over its dependencies' (a change anywhere in the closure
/// that reaches this package's surface changes it); a [`Locator::Prelude`]
/// entry for each language package a row names; and a [`Locator::Package`]
/// entry for each further package a row names or an edge to one starts at.
/// Every slot, this package's own included, holds the edges it was followed
/// out by to reach another ([`baml_type::wire`]). A reader binds a slot by
/// following an edge to it and checks it by digest
/// ([`baml_type::wire::bind`]); no row is ever resolved by a
/// spelling, so the same bytes mean the same declarations in every database.
///
/// [`Locator::Package`]: baml_type::wire::Locator::Package
/// [`Locator::Prelude`]: baml_type::wire::Locator::Prelude
///
/// # Determinism
///
/// Bytes are refused on decode unless the dependency table is in the order
/// [`Self::in_deterministic_form`] gives it, so a stored interface has one
/// table for what its rows name. An exporter arranges before it encodes.
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize)]
pub struct BcuMeta {
    /// Which package the exporting manifest claims to be (BEP-085). Part of
    /// the payload, so the interface digest covers it: the same rows under
    /// another name are another interface. Under another version they are not,
    /// so the version is in the `.bcu` alone.
    pub claimed: ClaimedIdentity,
    /// The compiler that exported the interface ([`COMPILER_VERSION`]), in
    /// the payload for the same reason.
    pub compiler_version: String,
    /// Package dependency table:
    /// - `DepSlot(0)` = SELF, of which the table stores only its edges
    /// - `DepSlot(k)` = `dependencies[k - 1]`
    pub dependencies: Dependencies,
    /// All exported declarations, with every head addressed as [`WireName`].
    pub rows: PackageInterface<WireName>,
    /// Exported `inline function` pre-flattened BMIR bodies and the minimal
    /// symbol tables they index into (empty for packages with no exported
    /// `inline` functions).
    pub inline_mir: InlineMirSection,
}

impl borsh::BorshDeserialize for BcuMeta {
    fn deserialize_reader<R: std::io::Read>(reader: &mut R) -> std::io::Result<Self> {
        let meta = Self {
            claimed: borsh::BorshDeserialize::deserialize_reader(reader)?,
            compiler_version: borsh::BorshDeserialize::deserialize_reader(reader)?,
            dependencies: borsh::BorshDeserialize::deserialize_reader(reader)?,
            rows: borsh::BorshDeserialize::deserialize_reader(reader)?,
            inline_mir: borsh::BorshDeserialize::deserialize_reader(reader)?,
        };
        match meta.dependencies.arrangement_fault() {
            None => {}
            Some(fault) => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("the interface is not in deterministic form: {fault}"),
                ));
            }
        }
        if let Err(err) = meta.validate_inline_mir() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("invalid inline MIR section in .bmeta: {err}"),
            ));
        }
        Ok(meta)
    }
}

impl BcuMeta {
    /// Validate that every inline-body ID, table reference, dependency slot,
    /// and span in `self.inline_mir` is in bounds (while permitting deferred
    /// `Rvalue::Site(_)` values).
    pub fn validate_inline_mir(&self) -> Result<(), String> {
        let sec = &self.inline_mir;
        let dep_slots = self.dependencies.len() + 1;
        let check_slot = |slot: baml_type::wire::DepSlot, what: &str| -> Result<(), String> {
            if (slot.0 as usize) >= dep_slots {
                Err(format!(
                    "{what}: DepSlot({}) out of bounds (dependencies.len() == {})",
                    slot.0,
                    self.dependencies.len()
                ))
            } else {
                Ok(())
            }
        };

        if sec.file_line_starts.len() != sec.files.len() {
            return Err(format!(
                "file_line_starts.len() ({}) != files.len() ({})",
                sec.file_line_starts.len(),
                sec.files.len()
            ));
        }
        for (i, line_starts) in sec.file_line_starts.iter().enumerate() {
            if line_starts.first().copied() != Some(0)
                || line_starts.windows(2).any(|w| w[0] >= w[1])
            {
                return Err(format!(
                    "inline_mir.file_line_starts[{i}] must start with 0 and be strictly increasing"
                ));
            }
        }
        for &(fid, slot) in &sec.foreign_file_owners {
            if fid.as_usize() >= sec.files.len() {
                return Err(format!(
                    "foreign_file_owners BcuFileId({}) out of bounds (files.len() == {})",
                    fid.raw(),
                    sec.files.len()
                ));
            }
            check_slot(slot, "foreign_file_owners")?;
        }
        for (i, td) in sec.type_defs.iter().enumerate() {
            check_slot(td.wire_name().slot(), &format!("inline_mir.type_defs[{i}]"))?;
        }
        for (i, g) in sec.globals.iter().enumerate() {
            check_slot(g.wire_name().slot(), &format!("inline_mir.globals[{i}]"))?;
        }

        // Check every ExportedFunction::inline body index in `rows`.
        for funcs in self.rows.functions.values() {
            for exp_fn in funcs.values() {
                if let Some(inl) = exp_fn.inline
                    && inl.body.as_usize() >= sec.bodies.len()
                {
                    return Err(format!(
                        "exported function `{}` InlineBodyId({}) out of bounds (bodies.len() == {})",
                        exp_fn.name,
                        inl.body.raw(),
                        sec.bodies.len()
                    ));
                }
            }
        }
        for types in self.rows.types.values() {
            for exp_ty in types.values() {
                if let ExportedType::Class { methods, .. } = exp_ty {
                    for m in methods {
                        if let Some(inl) = m.inline
                            && inl.body.as_usize() >= sec.bodies.len()
                        {
                            return Err(format!(
                                "exported method `{}` InlineBodyId({}) out of bounds (bodies.len() == {})",
                                m.name,
                                inl.body.raw(),
                                sec.bodies.len()
                            ));
                        }
                    }
                }
            }
        }

        let self_inline_funcs: Vec<bool> = sec
            .funcs
            .iter()
            .map(|key| match key {
                crate::FuncKey::Free(wn) if wn.slot().is_self() => self
                    .rows
                    .functions
                    .get(wn.namespace())
                    .and_then(|ns| ns.get(wn.name()))
                    .is_some_and(|f| f.inline.is_some()),
                crate::FuncKey::Method { class, name } => sec
                    .type_defs
                    .get(class.as_usize())
                    .filter(|td| td.wire_name().slot().is_self())
                    .and_then(|td| {
                        self.rows
                            .types
                            .get(td.wire_name().namespace())
                            .and_then(|ns| ns.get(td.wire_name().name()))
                    })
                    .is_some_and(|ty| match ty {
                        ExportedType::Class { methods, .. } => methods
                            .iter()
                            .any(|m| &m.name == name && m.inline.is_some()),
                        _ => false,
                    }),
                _ => false,
            })
            .collect();

        let mut v = InlineMirBoundsValidator {
            dep_slots,
            files: sec.files.len(),
            type_defs: sec.type_defs.len(),
            globals: sec.globals.len(),
            funcs: sec.funcs.len(),
            self_inline_funcs,
            lambdas: 0,
            inline_scopes: 0,
            blocks: 0,
            locals: 0,
            captures: 0,
        };
        for key in &sec.funcs {
            if let std::ops::ControlFlow::Break(err) =
                crate::mir::visit::MirVisitor::visit_func_key(&mut v, key)
            {
                return Err(err);
            }
        }
        for body in &sec.bodies {
            if let std::ops::ControlFlow::Break(err) =
                crate::mir::visit::MirVisitor::visit_function(&mut v, body)
            {
                return Err(err);
            }
        }
        Ok(())
    }
}

struct InlineMirBoundsValidator {
    dep_slots: usize,
    files: usize,
    type_defs: usize,
    globals: usize,
    funcs: usize,
    self_inline_funcs: Vec<bool>,
    lambdas: usize,
    inline_scopes: usize,
    blocks: usize,
    locals: usize,
    captures: usize,
}

impl InlineMirBoundsValidator {
    fn check_inline_scopes_acyclic(
        func: &crate::mir::MirFunction,
    ) -> std::ops::ControlFlow<String> {
        let len = func.inline_scopes.len();
        for (idx, scope) in func.inline_scopes.iter().enumerate() {
            let mut cursor = scope.parent;
            let mut steps = 0;
            while let Some(id) = cursor {
                if id.as_usize() == idx || steps >= len {
                    return std::ops::ControlFlow::Break(format!(
                        "inline scope cycle at InlineScopeId({idx})"
                    ));
                }
                steps += 1;
                cursor = func.inline_scopes.get(id.as_usize()).and_then(|s| s.parent);
            }
        }
        std::ops::ControlFlow::Continue(())
    }
}

impl<'m> crate::mir::visit::MirVisitor<'m, String> for InlineMirBoundsValidator {
    fn visit_file(&mut self, id: &crate::BcuFileId) -> std::ops::ControlFlow<String> {
        if id.as_usize() >= self.files {
            return std::ops::ControlFlow::Break(format!(
                "BcuFileId({}) out of bounds (files.len() == {})",
                id.raw(),
                self.files
            ));
        }
        std::ops::ControlFlow::Continue(())
    }

    fn visit_span(&mut self, span: &'m Option<crate::BcuSpan>) -> std::ops::ControlFlow<String> {
        let Some(span) = span else {
            return std::ops::ControlFlow::Continue(());
        };
        self.visit_file(&span.file)?;
        if span.start > span.end {
            return std::ops::ControlFlow::Break(format!(
                "invalid span range {}..{}",
                span.start, span.end
            ));
        }
        std::ops::ControlFlow::Continue(())
    }

    fn visit_type_def(&mut self, id: &crate::TypeDefId) -> std::ops::ControlFlow<String> {
        if id.as_usize() >= self.type_defs {
            return std::ops::ControlFlow::Break(format!(
                "TypeDefId({}) out of bounds (type_defs.len() == {})",
                id.raw(),
                self.type_defs
            ));
        }
        std::ops::ControlFlow::Continue(())
    }

    fn visit_global(
        &mut self,
        id: &crate::GlobalId,
        _use: crate::mir::visit::GlobalUse,
    ) -> std::ops::ControlFlow<String> {
        if id.as_usize() >= self.globals {
            return std::ops::ControlFlow::Break(format!(
                "GlobalId({}) out of bounds (globals.len() == {})",
                id.raw(),
                self.globals
            ));
        }
        std::ops::ControlFlow::Continue(())
    }

    fn visit_func(
        &mut self,
        id: &crate::FuncId,
        _use: crate::mir::visit::FuncUse,
    ) -> std::ops::ControlFlow<String> {
        if id.as_usize() >= self.funcs {
            return std::ops::ControlFlow::Break(format!(
                "FuncId({}) out of bounds (funcs.len() == {})",
                id.raw(),
                self.funcs
            ));
        }
        std::ops::ControlFlow::Continue(())
    }

    fn visit_local(
        &mut self,
        local: &crate::mir::Local,
        _use: crate::mir::visit::LocalUse,
    ) -> std::ops::ControlFlow<String> {
        if local.0 >= self.locals {
            return std::ops::ControlFlow::Break(format!(
                "Local({}) out of bounds (locals.len() == {})",
                local.0, self.locals
            ));
        }
        std::ops::ControlFlow::Continue(())
    }

    fn visit_capture(&mut self, index: &usize) -> std::ops::ControlFlow<String> {
        if *index >= self.captures {
            return std::ops::ControlFlow::Break(format!(
                "capture index {index} out of bounds (captures.len() == {})",
                self.captures
            ));
        }
        std::ops::ControlFlow::Continue(())
    }

    fn visit_block_ref(
        &mut self,
        block: &crate::mir::BlockId,
        _use: crate::mir::visit::BlockUse,
    ) -> std::ops::ControlFlow<String> {
        if block.0 >= self.blocks {
            return std::ops::ControlFlow::Break(format!(
                "BlockId({}) out of bounds (blocks.len() == {})",
                block.0, self.blocks
            ));
        }
        std::ops::ControlFlow::Continue(())
    }

    fn visit_lambda_ref(&mut self, index: &usize) -> std::ops::ControlFlow<String> {
        if *index >= self.lambdas {
            return std::ops::ControlFlow::Break(format!(
                "lambda index {index} out of bounds (lambdas.len() == {})",
                self.lambdas
            ));
        }
        std::ops::ControlFlow::Continue(())
    }

    fn visit_inline_scope_ref(
        &mut self,
        scope: &crate::mir::InlineScopeId,
    ) -> std::ops::ControlFlow<String> {
        if scope.as_usize() >= self.inline_scopes {
            return std::ops::ControlFlow::Break(format!(
                "InlineScopeId({}) out of bounds (inline_scopes.len() == {})",
                scope.0, self.inline_scopes
            ));
        }
        std::ops::ControlFlow::Continue(())
    }

    fn visit_function(
        &mut self,
        func: &'m crate::mir::MirFunction,
    ) -> std::ops::ControlFlow<String> {
        Self::check_inline_scopes_acyclic(func)?;
        let crate::mir::MirFunctionKind::Bytecode(body) = &func.kind else {
            return std::ops::ControlFlow::Break(
                "exported inline body must be MirFunctionKind::Bytecode".to_string(),
            );
        };
        let min_locals = func
            .arity
            .checked_add(1)
            .ok_or_else(|| format!("inline function arity overflow ({})", func.arity));
        let min_locals = match min_locals {
            Ok(v) => v,
            Err(e) => return std::ops::ControlFlow::Break(e),
        };
        if body.locals.len() < min_locals {
            return std::ops::ControlFlow::Break(format!(
                "inline function has {} locals but requires at least {} (return slot + arity {})",
                body.locals.len(),
                min_locals,
                func.arity
            ));
        }
        let outer_lambdas = std::mem::replace(&mut self.lambdas, func.lambdas.len());
        let outer_scopes = std::mem::replace(&mut self.inline_scopes, func.inline_scopes.len());
        let res = self.super_function(func);
        self.lambdas = outer_lambdas;
        self.inline_scopes = outer_scopes;
        res
    }

    fn visit_body(
        &mut self,
        body: &'m crate::mir::MirFunctionBody,
    ) -> std::ops::ControlFlow<String> {
        let outer_blocks = std::mem::replace(&mut self.blocks, body.blocks.len());
        let outer_locals = std::mem::replace(&mut self.locals, body.locals.len());
        let outer_captures = std::mem::replace(&mut self.captures, body.captures.len());
        let res = (|| {
            if body.blocks.is_empty() {
                return std::ops::ControlFlow::Break(
                    "exported inline bytecode body has no blocks".to_string(),
                );
            }
            self.visit_block_ref(&body.entry, crate::mir::visit::BlockUse::Successor)?;
            for (index, block) in body.blocks.iter().enumerate() {
                if block.id.0 != index {
                    return std::ops::ControlFlow::Break(format!(
                        "block at index {index} has mismatched id BlockId({})",
                        block.id.0
                    ));
                }
            }
            self.super_body(body)
        })();
        self.blocks = outer_blocks;
        self.locals = outer_locals;
        self.captures = outer_captures;
        res
    }

    fn visit_terminator(
        &mut self,
        terminator: &'m crate::mir::Terminator,
    ) -> std::ops::ControlFlow<String> {
        if let crate::mir::Terminator::Call {
            callee,
            args,
            ntypeargs,
            has_trace,
            ..
        } = terminator
        {
            let reserved = ntypeargs
                .checked_add(usize::from(*has_trace))
                .ok_or_else(|| {
                    format!(
                        "call terminator ntypeargs ({ntypeargs}) + has_trace ({has_trace}) overflow"
                    )
                });
            let reserved = match reserved {
                Ok(n) => n,
                Err(e) => return std::ops::ControlFlow::Break(e),
            };
            if reserved > args.len() {
                return std::ops::ControlFlow::Break(format!(
                    "call terminator ntypeargs ({ntypeargs}) + has_trace ({}) exceeds args.len() ({})",
                    usize::from(*has_trace),
                    args.len()
                ));
            }
            if let crate::mir::Operand::Constant(crate::mir::Constant::Function(fid)) = callee
                && self
                    .self_inline_funcs
                    .get(fid.as_usize())
                    .copied()
                    .unwrap_or(false)
            {
                return std::ops::ControlFlow::Break(format!(
                    "exported inline body contains unflattened direct call to same-package inline FuncId({})",
                    fid.raw()
                ));
            }
        }
        self.super_terminator(terminator)
    }

    fn visit_rvalue(&mut self, rvalue: &'m crate::mir::Rvalue) -> std::ops::ControlFlow<String> {
        if let crate::mir::Rvalue::PackageConst(slot) = rvalue
            && (slot.0 as usize) >= self.dep_slots
        {
            return std::ops::ControlFlow::Break(format!(
                "Rvalue::PackageConst(DepSlot({})) out of bounds (dependencies.len() == {})",
                slot.0,
                self.dep_slots.saturating_sub(1)
            ));
        }
        self.super_rvalue(rvalue)
    }

    fn visit_func_key(&mut self, key: &'m crate::FuncKey) -> std::ops::ControlFlow<String> {
        match key {
            crate::FuncKey::Free(wn) if (wn.slot().0 as usize) >= self.dep_slots => {
                return std::ops::ControlFlow::Break(format!(
                    "FuncKey::Free DepSlot({}) out of bounds",
                    wn.slot().0
                ));
            }
            crate::FuncKey::ImplMethod { slot, .. } if (slot.0 as usize) >= self.dep_slots => {
                return std::ops::ControlFlow::Break(format!(
                    "FuncKey::ImplMethod DepSlot({}) out of bounds",
                    slot.0
                ));
            }
            _ => {}
        }
        self.super_func_key(key)
    }
}

/// Index into [`InlineMirSection::bodies`].
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    borsh::BorshSerialize,
    borsh::BorshDeserialize,
)]
pub struct InlineBodyId(pub u32);

impl InlineBodyId {
    pub const fn new(raw: u32) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u32 {
        self.0
    }

    pub const fn as_usize(self) -> usize {
        self.0 as usize
    }
}

/// Metadata carried on an exported `inline function` in `.bmeta` (BEP-105).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, borsh::BorshSerialize, borsh::BorshDeserialize,
)]
pub struct ExportedInline {
    /// Index into [`BcuMeta::inline_mir`]'s `bodies` vector.
    pub body: InlineBodyId,
    /// True iff the pre-flattened body contains any `Rvalue::Site(_)` token.
    /// When `true`, bare value capture is a compile error and no `.bcu` slot is emitted.
    /// When `false`, the function also has an ordinary `.bcu` slot for value captures.
    pub uses_call_site: bool,
    /// True iff the function captures the caller's `reflect.Package` directly
    /// (via `site_package()` in `reflect.Package.current()`) or transitively
    /// through another `inline` call. Preserved from source analysis so
    /// downstream callers inherit caller-package effects accurately.
    pub uses_package: bool,
}

/// Self-contained BMIR section stored inside `.bmeta` for exported `inline function`s.
#[derive(Debug, Clone, Default, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct InlineMirSection {
    /// Package-relative source files referenced by spans inside `bodies`
    /// (with owning `DepSlot` for foreign files pulled in by `inline -> inline` flattening).
    pub files: Vec<String>,
    /// UTF-8 byte offsets of line starts for each file in `files`.
    pub file_line_starts: Vec<Vec<u32>>,
    /// For files owned by a dependency rather than `DepSlot::SELF`.
    pub foreign_file_owners: Vec<(BcuFileId, baml_type::wire::DepSlot)>,
    /// Nominal types referenced by `bodies`, indexed by `TypeDefId`.
    pub type_defs: Vec<TypeDefRef>,
    /// Globals referenced by `bodies`, indexed by `GlobalId`.
    pub globals: Vec<GlobalRef>,
    /// Callables referenced by `bodies` (including package-private helpers),
    /// indexed by `FuncId`.
    pub funcs: Vec<FuncKey>,
    /// Pre-flattened `MirFunction` bodies, indexed by [`InlineBodyId`].
    pub bodies: Vec<MirFunction>,
}

impl InlineMirSection {
    pub fn is_empty(&self) -> bool {
        self.bodies.is_empty()
            && self.files.is_empty()
            && self.type_defs.is_empty()
            && self.globals.is_empty()
            && self.funcs.is_empty()
    }
}

artifact_methods!(BcuMeta, PackageInterface, ".bmeta");

impl BcuMeta {
    /// Render a deterministic, sigil-free, human-readable text view of this
    /// `.bmeta` artifact using plain BAML syntax.
    pub fn format_text(&self) -> String {
        crate::text::format_bcu_meta(self)
    }
}

impl fmt::Display for BcuMeta {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        crate::text::fmt_bcu_meta(self, f)
    }
}

/// Fully-resolved typed interface for a package.
/// Consumers never touch dependency `ItemTree` or raw `TypeExpr`.
///
/// Serializes with Borsh so package interfaces can cross build and mount
/// boundaries without re-deriving from source. Export maps preserve
/// deterministic source declaration order through serialization.
///
/// Generic over the head like the types it holds: in the database it is
/// root-headed (`DeclName`, the default); on the wire — inside a [`BcuMeta`] —
/// it is slot-headed (`PackageInterface<WireName>`), every head a slot of the
/// blob's own dependency table, bound back to roots through the importing
/// root's edges.
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct PackageInterface<N: Head = DefaultCompilerHead> {
    /// All exported types: namespace path -> name -> `ExportedType`
    pub types: IndexMap<Vec<Name>, IndexMap<Name, ExportedType<N>>>,
    /// All exported free functions: namespace path -> name -> `ExportedFunction`
    pub functions: IndexMap<Vec<Name>, IndexMap<Name, ExportedFunction<N>>>,
    /// All exported global variables:
    /// namespace path -> name -> `ExportedValue`. A consumer reads one by the
    /// slot its package's `$init` filled.
    pub values: IndexMap<Vec<Name>, IndexMap<Name, ExportedValue<N>>>,
    /// Throw sets for all functions in this package (transitive, fully inferred).
    pub throw_sets: FunctionThrowSets<N>,
    /// Complete namespace set, including namespaces whose only declaration is
    /// an interface. A source-less resolver cannot reconstruct this from HIR.
    pub namespaces: BTreeSet<Vec<Name>>,
    /// Every implementation block in this package, normalized to its free,
    /// location-free matching shape. Mounted consumers use these rows in the
    /// same impl registry as source-backed blocks.
    pub impls: Vec<ExportedImpl<N>>,
    /// Declarations of other packages this package exports under names of
    /// its own: namespace path -> name -> the defining declaration (Rust's
    /// `pub use`). An entry is a name only, never a row: a consumer that
    /// looks the name up reads the defining package's row, and the
    /// declaration's identity is the defining pair, so two packages
    /// re-exporting one declaration name one type. A name is exported once: as
    /// a row or as a re-export.
    pub reexports: IndexMap<Vec<Name>, IndexMap<Name, ReExport<N>>>,
}

impl<N: Head> Default for PackageInterface<N> {
    fn default() -> Self {
        Self {
            types: IndexMap::new(),
            functions: IndexMap::new(),
            values: IndexMap::new(),
            throw_sets: FunctionThrowSets::default(),
            namespaces: BTreeSet::new(),
            impls: Vec::new(),
            reexports: IndexMap::new(),
        }
    }
}

impl<N: Head> PackageInterface<N> {
    /// This interface with every head replaced by what `f` resolves it to,
    /// failing on the first head `f` rejects: the one operation that moves an
    /// interface between the database's root-headed form and the wire's
    /// slot-headed form.
    pub fn try_map_heads<M: Head, E>(
        &self,
        f: &mut impl FnMut(&N) -> Result<M, E>,
    ) -> Result<PackageInterface<M>, E> {
        MapHeads::try_map_heads(self, f)
    }

    /// Look up a type by explicit namespace and item name.
    ///
    /// Single hash lookup — no split-loop ambiguity.
    pub fn lookup_type(&self, namespace: &[Name], item: &Name) -> Option<&ExportedType<N>> {
        self.types.get(namespace)?.get(item)
    }

    /// Look up a function by explicit namespace and item name.
    pub fn lookup_function(&self, namespace: &[Name], item: &Name) -> Option<&ExportedFunction<N>> {
        self.functions.get(namespace)?.get(item)
    }

    /// Look up an exported top-level binding by explicit namespace and name.
    pub fn lookup_value(&self, namespace: &[Name], item: &Name) -> Option<&ExportedValue<N>> {
        self.values.get(namespace)?.get(item)
    }

    /// The re-export at `namespace.item`, if the package exports one there.
    pub fn lookup_reexport(&self, namespace: &[Name], item: &Name) -> Option<&ReExport<N>> {
        self.reexports.get(namespace)?.get(item)
    }

    /// Visit every exported `inline` metadata entry in deterministic row order
    /// (free functions first, then class methods).
    pub fn for_each_inline_mut(&mut self, mut f: impl FnMut(&mut ExportedInline)) {
        for funcs in self.functions.values_mut() {
            for func in funcs.values_mut() {
                if let Some(inline) = &mut func.inline {
                    f(inline);
                }
            }
        }
        for types in self.types.values_mut() {
            for ty in types.values_mut() {
                if let ExportedType::Class { methods, .. } = ty {
                    for m in methods {
                        if let Some(inline) = &mut m.inline {
                            f(inline);
                        }
                    }
                }
            }
        }
    }
}

/// What a re-export names: a type declaration, or a free function.
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum ReExport<N: Head = DefaultCompilerHead> {
    Type(N),
    Function(N),
}

impl<N: Head, M: Head> MapHeads<N, M> for ReExport<N> {
    type Out = ReExport<M>;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<ReExport<M>, E> {
        Ok(match self {
            Self::Type(of) => ReExport::Type(f(of)?),
            Self::Function(of) => ReExport::Function(f(of)?),
        })
    }
}

impl<N: Head> ReExport<N> {
    /// The declaration named, whichever kind.
    pub fn of(&self) -> &N {
        match self {
            Self::Type(of) | Self::Function(of) => of,
        }
    }
}

/// Head mapping over everything an interface row holds: the one operation
/// that moves rows between the database's root-headed form and the wire's
/// slot-headed form. Every field is mapped in declaration order, so the
/// first head `f` rejects is the first in that order.
trait MapHeads<N: Head, M: Head> {
    type Out;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E>;
}

/// [`MapHeads`] for the `baml_type` family members a row holds.
macro_rules! map_heads_by_family {
    ($($ty:ident),*) => {$(
        impl<N: Head, M: Head> MapHeads<N, M> for $ty<N> {
            type Out = $ty<M>;
            fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<$ty<M>, E> {
                $ty::try_map_heads(self, f)
            }
        }
    )*};
}

map_heads_by_family!(Ty, Interface, FunctionParamTy);

/// [`MapHeads`] for a row struct: `mapped` fields in declaration order,
/// `cloned` fields copied.
macro_rules! map_heads_by_fields {
    ($ty:ident { $($mapped:ident),* ; $($cloned:ident),* }) => {
        impl<N: Head, M: Head> MapHeads<N, M> for $ty<N> {
            type Out = $ty<M>;
            fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<$ty<M>, E> {
                Ok($ty {
                    $($mapped: MapHeads::try_map_heads(&self.$mapped, f)?,)*
                    $($cloned: self.$cloned.clone(),)*
                })
            }
        }
    };
}

map_heads_by_fields!(PackageInterface { types, functions, values, throw_sets, impls, reexports; namespaces });
map_heads_by_fields!(ExportedAssociatedType { bound, default; name });
map_heads_by_fields!(ExportedImpl {
    interface, for_ty_pattern, param_bounds, associated_types, origin, methods;
    generic_params, field_links
});
map_heads_by_fields!(ExportedValue { ty; name });
map_heads_by_fields!(ExportedFunction {
    params, return_type, callable_throws, generic_param_bounds, target;
    name, docstring, generic_params, builtin_kind, linkability, effects, is_llm, is_language_internal, origin, inline
});
map_heads_by_fields!(FunctionThrowSets { direct, transitive; });

impl<N: Head, M: Head, T: MapHeads<N, M>> MapHeads<N, M> for Vec<T> {
    type Out = Vec<T::Out>;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
        self.iter().map(|item| item.try_map_heads(f)).collect()
    }
}

impl<N: Head, M: Head, T: MapHeads<N, M>> MapHeads<N, M> for Option<T> {
    type Out = Option<T::Out>;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
        self.as_ref().map(|item| item.try_map_heads(f)).transpose()
    }
}

impl<N: Head, M: Head, T: MapHeads<N, M>> MapHeads<N, M> for BTreeSet<T>
where
    T::Out: Ord,
{
    type Out = BTreeSet<T::Out>;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
        self.iter().map(|item| item.try_map_heads(f)).collect()
    }
}

impl<N: Head, M: Head, K: Clone + std::hash::Hash + Eq, T: MapHeads<N, M>> MapHeads<N, M>
    for IndexMap<K, T>
{
    type Out = IndexMap<K, T::Out>;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
        self.iter()
            .map(|(key, item)| Ok((key.clone(), item.try_map_heads(f)?)))
            .collect()
    }
}

impl<N: Head, M: Head, K: Clone + Ord, T: MapHeads<N, M>> MapHeads<N, M> for BTreeMap<K, T> {
    type Out = BTreeMap<K, T::Out>;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
        self.iter()
            .map(|(key, item)| Ok((key.clone(), item.try_map_heads(f)?)))
            .collect()
    }
}

impl<N: Head, M: Head, T: MapHeads<N, M>> MapHeads<N, M> for (Name, T) {
    type Out = (Name, T::Out);
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
        Ok((self.0.clone(), self.1.try_map_heads(f)?))
    }
}

impl<N: Head, M: Head, T: MapHeads<N, M>> MapHeads<N, M> for (Name, T, ExportedFieldAttrs) {
    type Out = (Name, T::Out, ExportedFieldAttrs);
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
        Ok((self.0.clone(), self.1.try_map_heads(f)?, self.2.clone()))
    }
}

/// What an exported class holds: its fields, or Rust-owned state in their
/// place. A class has one or the other, never both.
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum ExportedClassBody<N: Head = DefaultCompilerHead> {
    /// A plain class: its fields, in declaration order.
    Fields(Vec<(Name, Ty<N>, ExportedFieldAttrs)>),
    /// A `rust class`: its state lives in Rust, of this kind, and only
    /// its own functions create an instance, so a dependent may not write a
    /// literal of it.
    RustType(RustPayloadKind),
}

impl<N: Head> ExportedClassBody<N> {
    /// The fields, of which a `rust class` has none.
    pub fn fields(&self) -> &[(Name, Ty<N>, ExportedFieldAttrs)] {
        match self {
            Self::Fields(fields) => fields,
            Self::RustType(_) => &[],
        }
    }

    /// Whether this is a `rust class`.
    pub const fn is_rust_type(&self) -> bool {
        matches!(self, Self::RustType(_))
    }
}

impl<N: Head, M: Head> MapHeads<N, M> for ExportedClassBody<N> {
    type Out = ExportedClassBody<M>;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
        Ok(match self {
            Self::Fields(fields) => ExportedClassBody::Fields(fields.try_map_heads(f)?),
            Self::RustType(kind) => ExportedClassBody::RustType(*kind),
        })
    }
}

/// A type exported from a package.
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum ExportedType<N: Head = DefaultCompilerHead> {
    Class {
        qtn: N,
        docstring: Option<String>,
        body: ExportedClassBody<N>,
        methods: Vec<ExportedFunction<N>>,
        generic_params: Vec<ParamTy>,
        generic_param_bounds: Vec<Vec<Interface<N>>>,
        /// True iff the class declares an in-body `implements baml.panics.Panic {}`.
        is_panic: bool,
        /// How instances of this class cross the host/runtime boundary.
        crossing: ClassCrossing,
        /// True when the class carries `@@baml.json.OmitNulls`.
        json_omit_nulls: bool,
    },
    Enum {
        qtn: N,
        docstring: Option<String>,
        variants: Vec<Name>,
        /// Per-variant attributes (docstring, `@baml.json.Rename`), parallel to `variants`.
        variant_attrs: Vec<ExportedEnumVariantAttrs>,
    },
    TypeAlias {
        qtn: N,
        generic_params: Vec<ParamTy>,
        generic_param_bounds: Vec<Vec<Interface<N>>>,
        resolved: Ty<N>,
    },
    Interface {
        qtn: N,
        docstring: Option<String>,
        self_param: ParamTy,
        generic_params: Vec<ParamTy>,
        param_bounds: Vec<Vec<Interface<N>>>,
        /// Transitive `requires` closure at identity arguments with symbolic
        /// `Self`; cycle-safe and duplicate-free.
        requires: Vec<Interface<N>>,
        associated_types: Vec<ExportedAssociatedType<N>>,
        fields: Vec<(Name, Ty<N>, ExportedFieldAttrs)>,
        required_methods: Vec<ExportedFunction<N>>,
        default_methods: Vec<ExportedFunction<N>>,
        /// True when the interface carries `//baml:in_class_only`.
        in_class_only: bool,
        /// Universal `default implements<T> I for T` block owned by this
        /// interface's package, if any (BEP-104).
        default_impl: Option<Box<ExportedImpl<N>>>,
    },
}

impl<N: Head, M: Head> MapHeads<N, M> for ExportedType<N> {
    type Out = ExportedType<M>;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
        Ok(match self {
            Self::Class {
                qtn,
                docstring,
                body,
                methods,
                generic_params,
                generic_param_bounds,
                is_panic,
                crossing,
                json_omit_nulls,
            } => ExportedType::Class {
                qtn: f(qtn)?,
                docstring: docstring.clone(),
                body: body.try_map_heads(f)?,
                methods: methods.try_map_heads(f)?,
                generic_params: generic_params.clone(),
                generic_param_bounds: generic_param_bounds.try_map_heads(f)?,
                is_panic: *is_panic,
                crossing: *crossing,
                json_omit_nulls: *json_omit_nulls,
            },
            Self::Enum {
                qtn,
                docstring,
                variants,
                variant_attrs,
            } => ExportedType::Enum {
                qtn: f(qtn)?,
                docstring: docstring.clone(),
                variants: variants.clone(),
                variant_attrs: variant_attrs.clone(),
            },
            Self::TypeAlias {
                qtn,
                generic_params,
                generic_param_bounds,
                resolved,
            } => ExportedType::TypeAlias {
                qtn: f(qtn)?,
                generic_params: generic_params.clone(),
                generic_param_bounds: generic_param_bounds.try_map_heads(f)?,
                resolved: resolved.try_map_heads(f)?,
            },
            Self::Interface {
                qtn,
                docstring,
                self_param,
                generic_params,
                param_bounds,
                requires,
                associated_types,
                fields,
                required_methods,
                default_methods,
                in_class_only,
                default_impl,
            } => ExportedType::Interface {
                qtn: f(qtn)?,
                docstring: docstring.clone(),
                self_param: self_param.clone(),
                generic_params: generic_params.clone(),
                param_bounds: param_bounds.try_map_heads(f)?,
                requires: requires.try_map_heads(f)?,
                associated_types: associated_types.try_map_heads(f)?,
                fields: fields.try_map_heads(f)?,
                required_methods: required_methods.try_map_heads(f)?,
                default_methods: default_methods.try_map_heads(f)?,
                in_class_only: *in_class_only,
                default_impl: default_impl
                    .as_deref()
                    .map(|imp| imp.try_map_heads(f).map(Box::new))
                    .transpose()?,
            },
        })
    }
}

impl<N: Head> ExportedType<N> {
    pub fn try_map_heads<M: Head, E>(
        &self,
        f: &mut impl FnMut(&N) -> Result<M, E>,
    ) -> Result<ExportedType<M>, E> {
        MapHeads::try_map_heads(self, f)
    }

    /// Convert to a [`Ty`] (for type resolution results).
    pub fn to_ty(&self) -> Ty<N> {
        match self {
            // Declared generics live on the type as `TypeVar` args (an
            // unspecialized generic class is `Foo<T>`), not on the name.
            ExportedType::Class {
                qtn,
                generic_params,
                ..
            } => Ty::Class(
                qtn.clone(),
                generic_params
                    .iter()
                    .map(|p| Ty::TypeVar(p.clone()))
                    .collect(),
            ),
            ExportedType::Enum { qtn, .. } => Ty::Enum(qtn.clone()),
            ExportedType::TypeAlias {
                qtn,
                generic_params,
                ..
            } => {
                if generic_params.is_empty() {
                    Ty::TypeAlias(qtn.clone())
                } else {
                    Ty::GenericTypeAlias(
                        qtn.clone(),
                        generic_params
                            .iter()
                            .map(|p| Ty::TypeVar(p.clone()))
                            .collect(),
                    )
                }
            }
            ExportedType::Interface { qtn, .. } => {
                Ty::Interface(qtn.clone(), Box::new([]), Box::new([]))
            }
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct ExportedFieldAttrs {
    pub alias: Option<String>,
    pub description: Option<String>,
    pub docstring: Option<String>,
    pub json_rename: Option<String>,
    pub json_flatten: bool,
    pub json_fallback: bool,
}

/// Per-variant attributes on an [`ExportedType::Enum`], sourced from docstrings
/// and typed stdlib tags (`@baml.json.Rename`).
#[derive(Debug, Clone, Default, PartialEq, Eq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct ExportedEnumVariantAttrs {
    pub docstring: Option<String>,
    pub json_rename: Option<String>,
}

#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct ExportedAssociatedType<N: Head = DefaultCompilerHead> {
    pub name: Name,
    pub bound: Option<Interface<N>>,
    pub default: Option<Ty<N>>,
}

/// A location-free implementation block. All types are lowered over
/// `generic_params`; matching binds those rigid parameters exactly as the
/// source registry binds an `ImplFacts` row.
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct ExportedImpl<N: Head = DefaultCompilerHead> {
    pub interface: Interface<N>,
    pub for_ty_pattern: Ty<N>,
    pub generic_params: Vec<ParamTy>,
    pub param_bounds: Vec<Vec<Interface<N>>>,
    pub associated_types: Vec<(Name, Ty<N>)>,
    pub field_links: Vec<(Name, Name)>,
    pub origin: ExportedImplOrigin<N>,
    pub methods: Vec<ExportedFunction<N>>,
}

impl<N: Head> ExportedImpl<N> {
    pub fn try_map_heads<M: Head, E>(
        &self,
        f: &mut impl FnMut(&N) -> Result<M, E>,
    ) -> Result<ExportedImpl<M>, E> {
        MapHeads::try_map_heads(self, f)
    }
}

/// Source provenance is retained only for diagnostics. Resolution and
/// dispatch deliberately treat both forms identically.
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum ExportedImplOrigin<N: Head = DefaultCompilerHead> {
    InBodyClass { class_qtn: N },
    OutOfBody,
}

impl<N: Head, M: Head> MapHeads<N, M> for ExportedImplOrigin<N> {
    type Out = ExportedImplOrigin<M>;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
        Ok(match self {
            Self::InBodyClass { class_qtn } => ExportedImplOrigin::InBodyClass {
                class_qtn: f(class_qtn)?,
            },
            Self::OutOfBody => ExportedImplOrigin::OutOfBody,
        })
    }
}

/// A top-level global variable exported from a package. Only its type crosses
/// the boundary; its value lives in the slot the exporting package's `$init`
/// fills, which a consumer imports by path.
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct ExportedValue<N: Head = DefaultCompilerHead> {
    pub name: Name,
    /// The type every reader sees: the annotation, or the initializer's
    /// widened type.
    pub ty: Ty<N>,
}

/// Wire-serializable summary of a BEP-91 effect set: bitmask of
/// `EffectTags`, `opaque` (`Hole::Top`), `indirect` (`Hole::Indirect`),
/// parameter-variable holes (`Hole::Param`), and dispatched interface method
/// names (`Hole::Dispatch` and method names of `Hole::InterfaceMethod`).
///
/// Vectors are kept sorted and deduplicated for deterministic Borsh bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct ExportedEffectSet {
    pub tags_bits: u16,
    pub opaque: bool,
    pub indirect: bool,
    pub params: Vec<Name>,
    pub dispatched_methods: Vec<Name>,
}

/// Summary of a function's BEP-91 effects carried across a package boundary
/// in `.bmeta` ([`ExportedFunction::effects`]).
#[derive(Debug, Clone, Default, PartialEq, Eq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct ExportedEffects {
    /// Effects incurred by calling the function.
    pub call: ExportedEffectSet,
    /// Value effect of what the function returns.
    pub returns: ExportedEffectSet,
    /// For each parameter the function may mutate/store into, the value effect
    /// of what it stores, sorted by parameter name.
    pub mutates: Vec<(Name, ExportedEffectSet)>,
    /// Value effect of any parameter default that can hold a callable, sorted
    /// by parameter name.
    pub defaults: Vec<(Name, ExportedEffectSet)>,
    /// Parameters unconditionally called on every path (for `$init` checks), sorted.
    pub called_params: Vec<Name>,
    /// Parameters unconditionally captured in the returned callable, sorted.
    pub returned_params: Vec<Name>,
}

/// A function exported from a package (free function or method).
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct ExportedFunction<N: Head = DefaultCompilerHead> {
    pub name: Name,
    pub docstring: Option<String>,
    pub params: Vec<FunctionParamTy<N>>,
    pub return_type: Ty<N>,
    pub callable_throws: Ty<N>,
    /// Function-level generic parameters, including any synthetic callback
    /// effect parameters introduced by bounded signature elaboration.
    pub generic_params: Vec<ParamTy>,
    pub generic_param_bounds: Vec<Vec<Interface<N>>>,
    pub builtin_kind: Option<BuiltinKind>,
    pub target: ExternalCallTarget<N>,
    pub linkability: ExternalLinkability,
    /// BEP-91 effect summary carried across package boundaries so callers into
    /// a served/cached package retain precise effect inference.
    pub effects: ExportedEffects,
    /// True for an LLM function (whose `client` parameter is compiler-injected).
    pub is_llm: bool,
    /// True for compiler/runtime-internal plumbing omitted from host SDKs.
    pub is_language_internal: bool,
    /// Syntactic / compiler origin of this function.
    pub origin: FunctionOrigin,
    /// `Some(meta)` iff this function is declared `inline function` (BEP-105).
    pub inline: Option<ExportedInline>,
}

impl<N: Head> ExportedFunction<N> {
    pub fn try_map_heads<M: Head, E>(
        &self,
        f: &mut impl FnMut(&N) -> Result<M, E>,
    ) -> Result<ExportedFunction<M>, E> {
        MapHeads::try_map_heads(self, f)
    }
}

/// The stable, source-location-free identity of a callable exported across a
/// package boundary. These names are exactly the material MIR needs to build
/// its linked item reference; consumers must never fabricate a `FunctionLoc`
/// for a source-less package.
#[derive(Debug, Clone, PartialEq, Eq, Hash, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum ExternalCallTarget<N: Head = DefaultCompilerHead> {
    /// A free function, named as an item: its package (the head's root at
    /// compile time, a slot on the wire), namespace, and name.
    Free { function: N },
    /// A class-inherent method: the owning class as a head, and the method.
    Method { class: N, name: Name },
    /// An interface method: the interface as a head, and the method.
    Interface { interface: N, method: Name },
}

impl<N: Head, M: Head> MapHeads<N, M> for ExternalCallTarget<N> {
    type Out = ExternalCallTarget<M>;
    fn try_map_heads<E>(&self, f: &mut impl FnMut(&N) -> Result<M, E>) -> Result<Self::Out, E> {
        Ok(match self {
            Self::Free { function } => ExternalCallTarget::Free {
                function: f(function)?,
            },
            Self::Method { class, name } => ExternalCallTarget::Method {
                class: f(class)?,
                name: name.clone(),
            },
            Self::Interface { interface, method } => ExternalCallTarget::Interface {
                interface: f(interface)?,
                method: method.clone(),
            },
        })
    }
}

/// Whether an exported callable has a symbol that a source-less consumer may
/// link. Builtin bodies currently require source-owned lowering and therefore
/// remain deliberately reserved until a builtin supplies an explicit ABI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub enum ExternalLinkability {
    Linkable,
    ReservedBuiltin,
}

/// One throw fact: a single (leaf) thrown type.
pub type ThrowFact<N = DefaultCompilerHead> = Ty<N>;

/// Per-package throw sets, keyed by the dotted function key
/// ([`throw_set_key`]). Derived from `callable_throws` — the transitive
/// caller-facing surface — so `direct` and `transitive` coincide here.
#[derive(Debug, Clone, PartialEq, borsh::BorshSerialize, borsh::BorshDeserialize)]
pub struct FunctionThrowSets<N: Head = DefaultCompilerHead> {
    pub direct: BTreeMap<Name, BTreeSet<ThrowFact<N>>>,
    pub transitive: BTreeMap<Name, BTreeSet<ThrowFact<N>>>,
}

impl<N: Head> Default for FunctionThrowSets<N> {
    fn default() -> Self {
        Self {
            direct: BTreeMap::new(),
            transitive: BTreeMap::new(),
        }
    }
}

impl<N: Head> FunctionThrowSets<N> {
    pub fn transitive_for(&self, key: &Name) -> Option<&BTreeSet<ThrowFact<N>>> {
        self.transitive.get(key)
    }
}

/// Build the throw-set lookup key for a function given its namespace path
/// and short name: the short name alone at top level, dotted otherwise.
pub fn throw_set_key(namespace_path: &[Name], short_name: &Name) -> Name {
    if namespace_path.is_empty() {
        short_name.clone()
    } else {
        let mut parts: Vec<&str> = namespace_path.iter().map(Name::as_str).collect();
        parts.push(short_name.as_str());
        Name::new(parts.join("."))
    }
}
