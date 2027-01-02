//! Which classes a `drop` in MIR must finalize an instance of.
//!
//! Which heap objects another thread may reach is asked of the linked
//! program, by `baml_mir_linker::escape`.

use baml_base::{SourceRoot, SourceRootKind};
use baml_compiler2_hir::loc::DeclRef;
use baml_compiler2_hir_ty::extern_loc::ClassRef;

/// Whether an instance of `class` built in `caller` may have a finalizer.
/// Read from source only in `caller` and the stdlib, so a user dependency
/// answers the same mounted or not: anything else may.
pub(crate) fn may_finalize(
    db: &dyn baml_compiler2_hir::Db,
    caller: SourceRoot,
    class: &ClassRef<'_>,
) -> bool {
    let DeclRef::Source(class) = *class else {
        return true;
    };
    let root = class.file(db).source_root(db);
    if root != caller && root.kind(db) != SourceRootKind::Stdlib {
        return true;
    }
    baml_compiler2_hir_ty::layout::class_drop_method(db, class).is_some()
}
