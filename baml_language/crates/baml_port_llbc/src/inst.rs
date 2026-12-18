//! Concrete uses of possibly generic items. A generic function or type
//! can't cross the BEP-092 boundary, but each concrete use of it can: the
//! port binds `f::<HiArgs>` as a `rust function` of its own, and
//! `ParseResult<HiArgs>` as a `rust class`, while other uses of the same
//! declarations still port to BAML.

use crate::cx::Cx;
use crate::iter::var;
use crate::visit::VisitOnce;
use charon_lib::ast::{
    AstVisitable, ClauseDbVar, ClauseReplacement, ConstGenericDbVar, ConstantExprKind, DeBruijnId,
    DeBruijnVar, FnPtr, FnPtrKind, FunDeclId, FunSig, GenericArgs, GenericParams, IndexVec,
    OutlivesPred, PolyTraitRef, Region, RegionDbVar, TraitImpl, TraitRef, TraitRefKind,
    TranslatedCrate, Ty, TyKind, TyVisitable, TypeDbVar, TypeDeclId, TypeDeclRef, VarsVisitor,
};
use std::cmp::Ordering;
use std::hash::{Hash, Hasher};

/// An item and the type arguments of one use of it, lifetimes erased. A
/// non-generic item has empty `args`; so does a type bound as a whole,
/// whatever its arguments.
#[derive(Clone, Debug)]
pub(crate) struct Inst<Id> {
    pub id: Id,
    pub args: GenericArgs,
    /// The printed type and const arguments: what identifies the use, as
    /// Charon's own types compare by allocation.
    key: String,
}

pub(crate) type FnInst = Inst<FunDeclId>;
pub(crate) type TypeInst = Inst<TypeDeclId>;

impl<Id: Ord> PartialEq for Inst<Id> {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl<Id: Ord> Eq for Inst<Id> {}

impl<Id: Ord> PartialOrd for Inst<Id> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl<Id: Ord> Ord for Inst<Id> {
    fn cmp(&self, other: &Self) -> Ordering {
        (&self.id, &self.key).cmp(&(&other.id, &other.key))
    }
}

impl<Id: Hash> Hash for Inst<Id> {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.id.hash(state);
        self.key.hash(state);
    }
}

impl<Id: Copy> Inst<Id> {
    /// Every use of `id`: a non-generic item, or a type bound whatever its
    /// arguments.
    pub(crate) fn whole(id: Id) -> Self {
        Inst {
            id,
            args: GenericArgs::empty(),
            key: String::new(),
        }
    }

    /// The use of `id` at `args`; `None` when they mention a type parameter
    /// or trait clause of the enclosing item, so they aren't concrete.
    pub(crate) fn concrete(cx: &Cx, id: Id, args: &GenericArgs) -> Option<Self> {
        if !is_concrete(args) {
            return None;
        }
        let mut args = args.clone();
        args.dyn_visit_mut(|r: &mut Region| *r = Region::Erased);
        let key = args
            .types
            .iter()
            .map(|t| cx.ty_str(t))
            .chain(args.const_generics.iter().map(|c| format!("{c:?}")))
            .collect::<Vec<_>>()
            .join(", ");
        Some(Inst { id, args, key })
    }

    /// Whether this is the whole item, not one use of it.
    pub(crate) fn is_whole(&self) -> bool {
        self.key.is_empty()
    }

    /// The printed arguments, empty for the whole item.
    pub(crate) fn key(&self) -> &str {
        &self.key
    }
}

/// `args` with each reference for a type parameter that must be `'static`
/// as one that is. A bound can say that it must, or the impl that meets one.
pub(crate) fn lasting(k: &TranslatedCrate, g: &GenericParams, args: &GenericArgs) -> GenericArgs {
    let outlives = g.outlives.iter().filter_map(|p| match &p.skip_binder {
        OutlivesPred(Region::Llo(t), Region::Static) => Some(t),
        _ => None,
    });
    let clauses = g.trait_clauses.iter().zip(&args.trait_refs);
    let met = clauses
        .filter(|(_, proof)| is_for_static(k, &proof.0.skip_binder))
        .filter_map(|(c, _)| c.trait_.skip_binder.generics.types.iter().next());
    let mut args = args.clone();
    for t in outlives.chain(met) {
        let TyKind::TypeVar(v) = t.kind() else {
            continue;
        };
        // A reference it holds lasts as long: `Option<&'static str>`.
        if let Some(arg) = args.types.get_mut(var(*v)) {
            arg.dyn_visit_mut(|r: &mut Region| {
                if *r == Region::Erased {
                    *r = Region::Static;
                }
            });
        }
    }
    args
}

/// Whether `proof` is an impl for a type with a `'static` reference, or needs
/// one.
fn is_for_static(k: &TranslatedCrate, proof: &TraitRef) -> bool {
    let TraitRefKind::TraitImpl(r) = &proof.kind else {
        return false;
    };
    // The lifetimes of a use are erased, but not those of the impl.
    let header = k.trait_impls.get(r.id).map(|i| &i.impl_trait.generics);
    let mut types = header.into_iter().flat_map(|g| &g.types);
    let mut within = r.generics.trait_refs.iter();
    let has_static = |t: &Ty| {
        let mut found = false;
        t.visit_once(|r: &Region| found |= *r == Region::Static);
        found
    };
    types.any(has_static) || within.any(|t| is_for_static(k, &t.0.skip_binder))
}

/// `x`, written inside an item, at the item's generic arguments `args`.
/// The merged crate refers to an item's own generics by free variables
/// (`--unbind-item-vars`), which Charon's `substitute` leaves alone, so they
/// are bound first.
pub(crate) fn instantiate<T: TyVisitable>(x: T, args: &GenericArgs) -> T {
    try_instantiate(x, args).expect("the arguments are the item's own")
}

/// [`instantiate`], or `None` when `x` mentions a parameter or a bound that
/// `args` don't give.
pub(crate) fn try_instantiate<T: TyVisitable>(x: T, args: &GenericArgs) -> Option<T> {
    bound(x).try_substitute(args).ok()
}

/// `x`, written inside a trait, for the use `of` of that trait; `None` as
/// [`try_instantiate`] has it.
pub(crate) fn try_instantiate_in_trait<T: TyVisitable>(x: T, of: &TraitRef) -> Option<T> {
    bound(x).try_substitute_with_tref(of).ok()
}

/// The arguments at which `imp` is the impl for the type `of`; `None` when it
/// is for other uses of that type. Only a use of the impl has the proofs of
/// its bounds, so these arguments have unknown ones, which still say what
/// they are of.
pub(crate) fn impl_args(imp: &TraitImpl, of: &TypeDeclRef) -> Option<GenericArgs> {
    let header = imp.impl_trait.generics.types.iter().next()?.as_adt()?;
    let g = &imp.generics;
    let mut regions = vec![Region::Erased; g.regions.len()];
    for (own, given) in header.generics.regions.iter().zip(&of.generics.regions) {
        if let Region::Var(v) = own {
            regions[var(*v).index()] = given.clone();
        }
    }
    let mut types = vec![None; g.types.len()];
    for (own, given) in header.generics.types.iter().zip(&of.generics.types) {
        match own.kind() {
            TyKind::TypeVar(v) => types[var(*v).index()] = Some(given.clone()),
            _ if own == given => {}
            _ => return None,
        }
    }
    let mut consts = vec![None; g.const_generics.len()];
    let given = &of.generics.const_generics;
    for (own, given) in header.generics.const_generics.iter().zip(given) {
        match own.kind() {
            ConstantExprKind::Var(v) => consts[var(*v).index()] = Some(given.clone()),
            _ if own == given => {}
            _ => return None,
        }
    }
    let mut args = GenericArgs {
        regions: regions.into_iter().collect(),
        types: types.into_iter().collect::<Option<_>>()?,
        const_generics: consts.into_iter().collect::<Option<_>>()?,
        trait_refs: IndexVec::new(),
    };
    for c in &g.trait_clauses {
        let proof = try_instantiate(c.trait_.clone(), &args)?.map(|of| {
            TraitRef::new(
                TraitRefKind::Unknown("only a use of the impl has it".into()),
                of,
            )
        });
        args.trait_refs.push(PolyTraitRef(proof));
    }
    Some(args)
}

/// `x` with its item's own generics bound, as Charon's `substitute` takes it.
fn bound<T: TyVisitable>(mut x: T) -> T {
    struct Bind;
    fn bind<Id>(v: DeBruijnVar<Id>) -> Option<DeBruijnVar<Id>> {
        match v {
            DeBruijnVar::Free(id) => Some(DeBruijnVar::Bound(DeBruijnId::zero(), id)),
            DeBruijnVar::Bound(..) => None,
        }
    }
    impl VarsVisitor for Bind {
        fn visit_region_var(&mut self, v: RegionDbVar) -> Option<Region> {
            bind(v).map(Region::Var)
        }
        fn visit_type_var(&mut self, v: TypeDbVar) -> Option<Ty> {
            bind(v).map(|v| TyKind::TypeVar(v).into_ty())
        }
        fn visit_const_generic_var(&mut self, v: ConstGenericDbVar) -> Option<ConstantExprKind> {
            bind(v).map(ConstantExprKind::Var)
        }
        fn visit_clause_var(&mut self, v: ClauseDbVar) -> Option<ClauseReplacement> {
            bind(v).map(ClauseReplacement::Var)
        }
    }
    x.visit_vars(&mut Bind);
    x
}

/// `args` without the lifetimes that the place they are written in binds.
pub(crate) fn without_lifetimes(mut args: GenericArgs) -> GenericArgs {
    struct Erase;
    impl VarsVisitor for Erase {
        fn visit_region_var(&mut self, _: RegionDbVar) -> Option<Region> {
            Some(Region::Erased)
        }
    }
    args.visit_vars(&mut Erase);
    args
}

/// Whether `args` mention nothing bound by the enclosing item. Variables a
/// type binds itself, as `dyn Trait` does, don't count.
pub(crate) fn is_concrete(args: &GenericArgs) -> bool {
    #[derive(Default)]
    struct Free(bool);
    impl VarsVisitor for Free {
        fn visit_type_var(&mut self, _: TypeDbVar) -> Option<Ty> {
            self.0 = true;
            None
        }
        fn visit_const_generic_var(&mut self, _: ConstGenericDbVar) -> Option<ConstantExprKind> {
            self.0 = true;
            None
        }
        fn visit_clause_var(&mut self, _: ClauseDbVar) -> Option<ClauseReplacement> {
            self.0 = true;
            None
        }
        fn visit_self_clause(&mut self) -> Option<TraitRefKind> {
            self.0 = true;
            None
        }
    }
    let mut free = Free::default();
    args.clone().visit_vars(&mut free);
    !free.0
}

/// The local function a call runs and its full type arguments: for a
/// trait method, the impl's arguments, then the method's own.
pub(crate) fn callee(cx: &Cx, f: &FnPtr) -> Option<(FunDeclId, GenericArgs)> {
    let id = cx.local_callee(f)?;
    resolved(cx, f).filter(|(found, _)| *found == id)
}

/// The function `f` names, local or not, as `callee` gives it.
fn resolved(cx: &Cx, f: &FnPtr) -> Option<(FunDeclId, GenericArgs)> {
    match &*f.kind {
        FnPtrKind::Fun(id) => Some((*id, f.generics.as_ref().clone())),
        FnPtrKind::Trait(tref, mid) => {
            let TraitRefKind::TraitImpl(iref) = &tref.kind else {
                return None;
            };
            let m = cx.k.trait_impls.get(iref.id)?.methods.get(*mid)?.clone();
            let m = instantiate(m, &iref.generics);
            // An impl's method can have other lifetimes than the trait's.
            let mut own = f.generics.clone();
            if own.regions.len() != m.params.regions.len() {
                own.regions = m.params.regions.iter().map(|_| Region::Erased).collect();
            }
            let fref = m.apply(&own);
            Some((fref.id, *fref.generics))
        }
    }
}

/// The signature of the function `f` names, for its type arguments: the
/// trait's own when a type parameter decides which function it is.
pub(crate) fn signature_of(cx: &Cx, f: &FnPtr) -> Option<FunSig> {
    if let FnPtrKind::Trait(tref, mid) = &*f.kind
        && !matches!(tref.kind, TraitRefKind::TraitImpl(_))
    {
        let decl = &tref.trait_decl_ref;
        let m = cx.k.trait_decls.get(decl.id)?.methods.get(*mid)?.clone();
        let m = bound(m).substitute_with_self(&decl.generics, &tref.kind);
        let m = m.apply(&f.generics);
        return Some(m.signature);
    }
    let (id, args) = resolved(cx, f)?;
    let sig = (*cx.k.fun_decls.get(id)?.signature).clone();
    try_instantiate(sig, &args)
}

/// The concrete use of the local function `f` calls, if its arguments are
/// concrete.
pub(crate) fn fn_call(cx: &Cx, f: &FnPtr) -> Option<FnInst> {
    let (id, args) = callee(cx, f)?;
    let g = &cx.k.fun_decls[id].generics;
    if g.types.is_empty() && g.const_generics.is_empty() {
        return Some(Inst::whole(id));
    }
    Inst::concrete(cx, id, &args)
}

/// The concrete use of a type, if its arguments are concrete.
pub(crate) fn type_use(cx: &Cx, r: &TypeDeclRef) -> Option<TypeInst> {
    if r.generics.types.is_empty() && r.generics.const_generics.is_empty() {
        return Some(Inst::whole(r.id));
    }
    Inst::concrete(cx, r.id, &r.generics)
}

/// A use's printed arguments as an identifier suffix: the last segment of
/// each path, lifetimes dropped, so `ParseResult<rg::flags::HiArgs>` is
/// named `ParseResult__HiArgs`.
pub(crate) fn mangle(key: &str) -> String {
    let is_ident = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut words = vec![];
    let mut start = None;
    for (i, c) in key.char_indices().chain([(key.len(), ' ')]) {
        match (start, is_ident(c)) {
            (None, true) => start = Some(i),
            (Some(s), false) => {
                let path = key[i..].starts_with("::");
                let lifetime = key[..s].ends_with('\'');
                if !path && !lifetime {
                    words.push(&key[s..i]);
                }
                start = None;
            }
            _ => {}
        }
    }
    words.join("_")
}

#[cfg(test)]
mod tests {
    use super::mangle;

    #[test]
    fn mangle_keeps_last_path_segments() {
        assert_eq!(mangle("rg::flags::hiargs::HiArgs"), "HiArgs");
        assert_eq!(
            mangle("&'_ alloc::vec::Vec<u8>, core::option::Option<String>"),
            "Vec_u8_Option_String"
        );
        assert_eq!(mangle("(u8, [i32; 4])"), "u8_i32_4");
    }
}
