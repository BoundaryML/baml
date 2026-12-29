//! ID remapping of MIR: from one package's `.bcu` into another's for O2
//! inlining, and from a worker's interner into the main one for parallel
//! lowering and inlining.
//!
//! [`Remap`] is the one walk. An [`IdMap`] says what each id becomes.

use baml_bcu::{
    BcuFileId, BcuSpan, FuncId, FuncKey, GlobalId, LocalFunc, TypeDefId,
    mir::{self as bcu_mir, FuncUse, GlobalUse, MirVisitorMut},
};
use baml_type::{WireName, wire::DepSlot};

use super::{BcuResolver, ModuleInterner, intern::DeltaRemap};

/// Remap every module-local ID (`TypeDefId`, `GlobalId`, `FuncId`, `BcuFileId`,
/// `BcuSpan`) in `body` from `src` into `dst`, re-canonicalizing union ordering
/// in local/capture types for `dst`'s `TypeDefId` order.
///
/// Only touches the executable `MirFunctionBody` — skips `signature`,
/// `span`, and `lambdas` so unused foreign imports are never
/// pulled into `dst`.
pub(crate) fn remap_mir_body<'db>(
    body: &bcu_mir::MirFunctionBody,
    src: &BcuResolver<'_, 'db>,
    dst: &mut ModuleInterner<'db>,
) -> bcu_mir::MirFunctionBody {
    let mut body = body.clone();
    Remap(Reintern { src, dst }).visit_body(&mut body);
    body
}

/// Remap a foreign function's `inline_scopes` (e.g. from Step-1 mandatory
/// `inline` expansion) from `src` into `dst`.
pub(crate) fn remap_inline_scopes<'db>(
    scopes: &[bcu_mir::InlineScope],
    src: &BcuResolver<'_, 'db>,
    dst: &mut ModuleInterner<'db>,
) -> Vec<bcu_mir::InlineScope> {
    let mut scopes = scopes.to_vec();
    let mut remap = Remap(Reintern { src, dst });
    for scope in &mut scopes {
        remap.visit_inline_scope(scope);
    }
    scopes
}

/// Remap a worker-local [`FuncKey`] into the main interner's ID space using a
/// [`DeltaRemap`] whose `deps`, `types`, and `globals` tables are populated.
pub(super) fn remap_func_key_with_delta(key: &FuncKey, remap: &DeltaRemap) -> FuncKey {
    let mut key = key.clone();
    Remap(remap).visit_func_key(&mut key);
    key
}

/// Remap every worker-local import ID (`>= base.*`) inside a lowered
/// [`LocalFunc`] into the main interner's ID space in place.
pub(super) fn remap_local_func_in_place(local_func: &mut LocalFunc, remap: &DeltaRemap) {
    if !remap.is_identity() {
        Remap(remap).visit_local_func(local_func);
    }
}

/// Remap every worker-local import ID (`>= base.*`) inside a [`MirFunction`]
/// (including nested `lambdas`, `signature`, and `inline_scopes`)
/// into the main interner's ID space in place.
///
/// [`MirFunction`]: bcu_mir::MirFunction
pub(super) fn remap_mir_function_in_place(func: &mut bcu_mir::MirFunction, remap: &DeltaRemap) {
    if !remap.is_identity() {
        Remap(remap).visit_function(func);
    }
}

trait IdMap {
    fn type_def(&mut self, id: TypeDefId) -> TypeDefId;
    fn global(&mut self, id: GlobalId) -> GlobalId;
    fn func(&mut self, id: FuncId) -> FuncId;
    fn dep_slot(&mut self, slot: DepSlot) -> DepSlot;
    /// `None` when the file is unknown, which drops the spans in it.
    fn file(&mut self, id: BcuFileId) -> Option<BcuFileId>;
    /// Whether `type_def` returns every id as it is.
    fn types_are_identity(&self) -> bool;
}

/// Resolves each id in `src`, and interns what it stands for in `dst`.
struct Reintern<'a, 'b, 'db> {
    src: &'a BcuResolver<'b, 'db>,
    dst: &'a mut ModuleInterner<'db>,
}

impl IdMap for Reintern<'_, '_, '_> {
    fn type_def(&mut self, id: TypeDefId) -> TypeDefId {
        let decl = self
            .src
            .resolve_type_def(id)
            .unwrap_or_else(|| panic!("remap: unresolved TypeDefId({})", id.raw()));
        self.dst.intern_type_def(&decl)
    }

    fn global(&mut self, id: GlobalId) -> GlobalId {
        let global = self
            .src
            .resolve_global(id)
            .unwrap_or_else(|| panic!("remap: unresolved GlobalId({})", id.raw()));
        self.dst.intern_global(global)
    }

    fn func(&mut self, id: FuncId) -> FuncId {
        let target = self
            .src
            .resolve_func(id)
            .unwrap_or_else(|| panic!("remap: unresolved FuncId({})", id.raw()));
        self.dst.intern_resolved_func(target)
    }

    fn dep_slot(&mut self, slot: DepSlot) -> DepSlot {
        let target = self.src.resolve_dep_slot(slot);
        self.dst.intern_dep_slot(target)
    }

    fn file(&mut self, id: BcuFileId) -> Option<BcuFileId> {
        if let Some(file) = self.src.resolve_file(id) {
            return Some(self.dst.intern_file(file));
        }
        let (owner, path, line_starts) = self.src.file_meta(id)?;
        Some(
            self.dst
                .intern_foreign_file_entry(owner, path.to_owned(), line_starts.to_vec()),
        )
    }

    fn types_are_identity(&self) -> bool {
        false
    }
}

impl IdMap for &DeltaRemap {
    fn type_def(&mut self, id: TypeDefId) -> TypeDefId {
        DeltaRemap::type_def(self, id)
    }

    fn global(&mut self, id: GlobalId) -> GlobalId {
        DeltaRemap::global(self, id)
    }

    fn func(&mut self, id: FuncId) -> FuncId {
        DeltaRemap::func(self, id)
    }

    fn dep_slot(&mut self, slot: DepSlot) -> DepSlot {
        DeltaRemap::dep_slot(self, slot)
    }

    fn file(&mut self, id: BcuFileId) -> Option<BcuFileId> {
        Some(DeltaRemap::file(self, id))
    }

    fn types_are_identity(&self) -> bool {
        DeltaRemap::types_are_identity(self)
    }
}

struct Remap<M>(M);

/// Rebuilds a type with `map_heads`, which also puts unions in the order of the
/// new ids.
macro_rules! remap_heads {
    ($($visit:ident: $ty:ident),* $(,)?) => {$(
        fn $visit(&mut self, ty: &mut bcu_mir::$ty) {
            if self.0.types_are_identity() {
                return;
            }
            let mut changed = false;
            let mapped = ty.map_heads(&mut |id: &TypeDefId| {
                let new_id = self.0.type_def(*id);
                changed |= new_id != *id;
                new_id
            });
            if changed {
                *ty = mapped;
            }
        }
    )*};
}

impl<M: IdMap> MirVisitorMut for Remap<M> {
    remap_heads! {
        visit_runtime_ty: RuntimeTy,
        visit_realized_ty: RealizedTy,
        visit_template: TyTemplate,
        visit_template_interface: TyTemplateInterface,
    }

    fn visit_type_def(&mut self, id: &mut TypeDefId) {
        *id = self.0.type_def(*id);
    }

    fn visit_func(&mut self, id: &mut FuncId, _use: FuncUse) {
        *id = self.0.func(*id);
    }

    fn visit_global(&mut self, id: &mut GlobalId, _use: GlobalUse) {
        *id = self.0.global(*id);
    }

    fn visit_span(&mut self, span: &mut Option<BcuSpan>) {
        *span = span.and_then(|span| {
            let file = self.0.file(span.file)?;
            Some(BcuSpan { file, ..span })
        });
    }

    fn visit_file(&mut self, id: &mut BcuFileId) {
        if let Some(file) = self.0.file(*id) {
            *id = file;
        }
    }

    fn visit_inline_callee(&mut self, callee: &mut bcu_mir::InlineCallee) {
        if let bcu_mir::InlineCallee::Inline { file, .. } = callee {
            *file = file.and_then(|file| self.0.file(file));
        } else {
            self.super_inline_callee(callee);
        }
    }

    fn visit_rvalue(&mut self, rvalue: &mut bcu_mir::Rvalue) {
        if let bcu_mir::Rvalue::PackageConst(slot) = rvalue {
            *slot = self.0.dep_slot(*slot);
        } else {
            self.super_rvalue(rvalue);
        }
    }

    fn visit_func_key(&mut self, key: &mut FuncKey) {
        match key {
            FuncKey::Free(name) => {
                let slot = self.0.dep_slot(name.slot());
                if slot != name.slot() {
                    *name =
                        WireName::qualified(slot, name.namespace().clone(), name.name().clone());
                }
            }
            FuncKey::ImplMethod { slot, .. } => *slot = self.0.dep_slot(*slot),
            _ => {}
        }
        self.super_func_key(key);
    }
}
