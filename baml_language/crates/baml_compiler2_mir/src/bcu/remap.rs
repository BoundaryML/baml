//! ID remapping of MIR from a worker's interner into the main one, for
//! parallel lowering.

use baml_bcu::{
    BcuFileId, BcuSpan, FuncId, FuncKey, GlobalId, LocalFunc, TypeDefId,
    mir::{self as bcu_mir, FuncUse, GlobalUse, MirVisitorMut},
};
use baml_type::WireName;

use super::intern::DeltaRemap;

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

/// The walk that puts what each id becomes in its place.
struct Remap<'a>(&'a DeltaRemap);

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

impl MirVisitorMut for Remap<'_> {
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
        if let Some(span) = span {
            span.file = self.0.file(span.file);
        }
    }

    fn visit_file(&mut self, id: &mut BcuFileId) {
        *id = self.0.file(*id);
    }

    fn visit_inline_callee(&mut self, callee: &mut bcu_mir::InlineCallee) {
        if let bcu_mir::InlineCallee::Inline { file, .. } = callee {
            *file = file.map(|file| self.0.file(file));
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
