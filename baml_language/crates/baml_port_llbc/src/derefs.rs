//! Which structs that dereference to another type can have their hidden
//! fields made public, so that the bindings can build and take apart their
//! values.
//!
//! Where the field `f` of `x`'s type is hidden, `x.f` is the `f` of what the
//! type dereferences to, if only through further dereferences. Public, the
//! type's own `f` would be read instead. That cannot happen to a type none
//! of whose fields has the name of a field `x.f` could reach that way.

use std::collections::{BTreeMap, BTreeSet};

use charon_lib::ast::{BuiltinAdt, Field, Ty, TyKind, TypeDeclId, TypeDeclKind};

use crate::cx::Cx;
use crate::patch::Sources;

/// The paths, among [`Sources::closed`], of the structs whose fields can be
/// made public without changing what any `x.f` reads.
pub(crate) fn openable(cx: &Cx, sources: &Sources) -> BTreeSet<String> {
    let closed: BTreeSet<&str> = sources.closed().collect();
    if closed.is_empty() {
        return BTreeSet::new();
    }
    let mut targets: BTreeMap<TypeDeclId, Vec<&Ty>> = BTreeMap::new();
    // The types that implement `Deref` with no target the translation has.
    let mut unknown = BTreeSet::new();
    for imp in &cx.k.trait_impls {
        if cx.item_key(imp.impl_trait.id) != "core::ops::deref::Deref" {
            continue;
        }
        let Some(TyKind::Adt(of)) = imp.impl_trait.generics.types.iter().next().map(Ty::kind)
        else {
            continue;
        };
        match imp.types.iter().next() {
            Some(target) => targets
                .entry(of.id)
                .or_default()
                .push(&target.skip_binder.value),
            None => {
                unknown.insert(of.id);
            }
        }
    }
    let reach = Reach {
        cx,
        sources,
        targets: &targets,
        unknown: &unknown,
    };
    let mut by_path: BTreeMap<String, Vec<TypeDeclId>> = BTreeMap::new();
    for d in &cx.k.type_decls {
        let path = crate::shim::source_path(cx, d.def_id);
        if closed.contains(path.as_str()) {
            by_path.entry(path).or_default().push(d.def_id);
        }
    }
    let safe = |id: &TypeDeclId| {
        let (Some(TypeDeclKind::Struct(fields)), Some(of)) = (
            cx.k.type_decls.get(*id).map(|d| &d.kind),
            targets.get(id).filter(|_| !unknown.contains(id)),
        ) else {
            return false;
        };
        let mut names = BTreeSet::new();
        let mut seen = BTreeSet::from([*id]);
        of.iter()
            .all(|t| reach.fields(t, false, &mut seen, &mut names))
            && (fields.iter().enumerate()).all(|(i, f)| !names.contains(&field_name(i, f)))
    };
    by_path
        .into_iter()
        .filter(|(_, ids)| ids.iter().all(safe))
        .map(|(path, _)| path)
        .collect()
}

/// What `x.<name>` calls the field `f`, the `i`th of its type.
fn field_name(i: usize, f: &Field) -> String {
    if f.is_positional {
        i.to_string()
    } else {
        f.name.clone()
    }
}

struct Reach<'a> {
    cx: &'a Cx<'a>,
    sources: &'a Sources,
    /// The `Target` of each `Deref` impl of a type.
    targets: &'a BTreeMap<TypeDeclId, Vec<&'a Ty>>,
    unknown: &'a BTreeSet<TypeDeclId>,
}

impl Reach<'_> {
    /// Adds to `names` those of the fields that `x.f` can read where `x` is
    /// a `t`, or anything a `t` dereferences to. False if they cannot all be
    /// told. `bound` says that a type parameter in `t` stands for a type that
    /// was already looked at.
    ///
    /// A type can dereference to one of its type arguments, so the fields of
    /// those count as well.
    fn fields(
        &self,
        t: &Ty,
        bound: bool,
        seen: &mut BTreeSet<TypeDeclId>,
        names: &mut BTreeSet<String>,
    ) -> bool {
        match t.kind() {
            TyKind::Ref(_, t, _) | TyKind::Pattern(t, _) => self.fields(t, bound, seen, names),
            TyKind::Adt(r) => match r.builtin {
                Some(BuiltinAdt::Tuple) => {
                    names.extend((0..r.generics.types.iter().count()).map(|i| i.to_string()));
                    true
                }
                Some(BuiltinAdt::Str) => true,
                Some(BuiltinAdt::Box) => {
                    (r.generics.types.iter()).all(|t| self.fields(t, bound, seen, names))
                }
                None => {
                    (r.generics.types.iter()).all(|t| self.fields(t, bound, seen, names))
                        && self.fields_of(r.id, seen, names)
                }
            },
            TyKind::TypeVar(_) => bound,
            TyKind::TraitType(..) | TyKind::Error(_) => false,
            TyKind::Scalar(_)
            | TyKind::Array(..)
            | TyKind::Slice(..)
            | TyKind::RawPtr(..)
            | TyKind::FnDef(_)
            | TyKind::FnPtr(_)
            | TyKind::DynTrait(_)
            | TyKind::PtrMetadata(_)
            | TyKind::Never => true,
        }
    }

    /// [`Reach::fields`] of a value of the type `id`, whatever its arguments.
    fn fields_of(
        &self,
        id: TypeDeclId,
        seen: &mut BTreeSet<TypeDeclId>,
        names: &mut BTreeSet<String>,
    ) -> bool {
        if !seen.insert(id) {
            return true;
        }
        let Some(decl) = self.cx.k.type_decls.get(id) else {
            return false;
        };
        let path = crate::shim::source_path(self.cx, id);
        let krate = path.split("::").next().unwrap_or_default();
        // Only what is public of a crate the port has no copy of can be read.
        let copied = self.sources.has_crate(krate);
        match &decl.kind {
            TypeDeclKind::Struct(fields) | TypeDeclKind::Union(fields) => {
                let read =
                    (fields.iter().enumerate()).filter(|(_, f)| copied || f.attr_info.public);
                names.extend(read.map(|(i, f)| field_name(i, f)));
            }
            TypeDeclKind::Enum(_) => {}
            TypeDeclKind::Alias(t) => {
                if !self.fields(t, true, seen, names) {
                    return false;
                }
            }
            TypeDeclKind::Opaque => {
                if copied {
                    return false;
                }
            }
            TypeDeclKind::Error(_) => return false,
        }
        match self.targets.get(&id) {
            _ if self.unknown.contains(&id) => false,
            Some(of) => of.iter().all(|t| self.fields(t, true, seen, names)),
            // The translation has the impls that the code it has uses, so
            // that it has none does not tell that the source has none.
            None => !(copied && self.sources.may_deref(&path)),
        }
    }
}
