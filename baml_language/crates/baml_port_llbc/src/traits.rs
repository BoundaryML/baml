//! Local traits to BAML interfaces, and their impls to `implements` blocks.
//!
//! Each impl method is already ported as a free function (`Type_Trait_method`),
//! which calls resolved at compile time use; the `implements` block delegates
//! to it, so only calls through a generic bound dispatch on the interface.

use crate::boundary::{Access, Boundary};
use crate::cx::{Adt, Cx, takes_self};
use crate::visit::VisitOnce;
use baml_codegen as b;
use baml_codegen::Ty as B;
use charon_lib::ast::{
    Binder, Body, ClauseDbVar, ClauseReplacement, DeBruijnVar, FunDecl, FunDeclId, FunSig,
    FunSource, GenericParams, LocalId, TraitAssocTy, TraitClauseId, TraitDecl, TraitDeclId,
    TraitImpl, TraitImplId, TraitMethod, TraitRef, TraitRefKind, Ty, TyKind, TyVisitable,
    TypeDbVar, TypeDeclId, TypeDeclRef, TypeVarId, VarsVisitor,
};

pub(crate) fn trait_items(cx: &Cx, boundary: &Boundary) -> Vec<(Vec<String>, b::Item)> {
    let mut out = vec![];
    let throws = crate::emit::rust_throws(cx, boundary);
    let calls = |id| {
        let name = cx.fn_ref(id);
        let throws = throws.contains_key(&name);
        MethodBody::Calls {
            name,
            types: vec![],
            throws,
            gives: handed_back(cx, boundary, id),
        }
    };
    for d in cx.k.trait_decls.iter() {
        if !cx.is_local_trait(d.def_id) {
            continue;
        }
        let name = cx.trait_name(d.def_id);
        cx.current.borrow_mut().clone_from(&name);
        let requires = d
            .implied_clauses
            .iter()
            .filter(|c| is_self(c.trait_.skip_binder.generics.types.get(TypeVarId::new(0))))
            .filter_map(|c| cx.bound(c, &d.generics))
            .map(to_interface_self)
            .collect();
        let mut methods = vec![];
        for m in d.methods.iter() {
            let tm = &m.skip_binder;
            let g = merged_generics(&d.generics, &m.params);
            let sig = after(tm.signature.clone(), &d.generics);
            let provided = tm.default.as_ref().map(|f| f.id);
            let default = provided.filter(|id| callable(cx, boundary, *id));
            if let Some(id) = provided
                && default.is_none()
            {
                cx.hole(format!("default method {} kept in Rust", cx.item_key(id)));
            }
            let names = default.map(|id| arg_names(&cx.k.fun_decls[id], sig.inputs.len()));
            let has_self = takes_self(&tm.signature);
            let mut body = match (default, provided) {
                (Some(id), _) => calls(id),
                (None, Some(_)) => MethodBody::Hole,
                (None, None) => MethodBody::Declared,
            };
            if let MethodBody::Calls { types, .. } = &mut body
                && !has_self
            {
                let own = cx.fn_type_params(&g, 0).into_iter();
                *types = own.map(|p| to_interface_self(B::Named(p.name))).collect();
            }
            // A provided method stays provided: implementors rely on it.
            let f = b::Item::Function(method(
                cx,
                &MethodSig {
                    name: &tm.name.to_string(),
                    sig: &sig,
                    g: &g,
                    names: names.as_deref(),
                    receiver: has_self.then_some(Receiver::Itself),
                    in_out: &cx.declared_in_out(&tm.signature),
                    conforms: None,
                },
                body,
            ));
            let own = cx.fn_type_params(&g, d.generics.types.len());
            methods.push(bounded(own, f));
        }
        out.push((
            cx.ns_of(d.def_id),
            b::Item::Interface {
                name,
                params: cx.type_params(&d.generics)[1..].to_vec(),
                requires,
                types: d
                    .types
                    .iter()
                    .enumerate()
                    .map(|(t_index, t)| b::TypeParam {
                        name: t.skip_binder.name.to_string(),
                        bounds: assoc_bounds(cx, d, t_index, &t.skip_binder)
                            .into_iter()
                            .map(to_interface_self)
                            .collect(),
                    })
                    .collect(),
                methods,
            },
        ));
    }
    // Distinct Rust types can share a BAML type (`[u8]` and `Vec<u8>`); the
    // first impl wins, and calls that resolve statically still reach each.
    let mut seen = std::collections::BTreeSet::new();
    let blanket_uses = std::cell::OnceCell::new();
    for imp in by_claim(cx) {
        if imp.item_meta.is_local
            && cx.item_key(imp.impl_trait.id) == "core::fmt::Display"
            && let Some((ns, items)) = display(cx, boundary, imp, &mut seen)
        {
            out.extend(items.into_iter().map(|item| (ns.clone(), item)));
            continue;
        }
        if !imp.item_meta.is_local
            || !cx.is_interface(imp.impl_trait.id)
            || !cx.quiet(|| meets_bounds(cx, imp, boundary))
        {
            continue;
        }
        let Some(self_ty) = imp.impl_trait.generics.types.get(TypeVarId::new(0)) else {
            continue;
        };
        let blanket = matches!(self_ty.kind(), TyKind::TypeVar(_));
        let implementors = if blanket {
            let uses = blanket_uses.get_or_init(|| blanket_uses_of(cx));
            implementors(cx, boundary, imp, uses)
        } else if forwards(cx, self_ty) {
            vec![]
        } else {
            let params = cx.fn_type_params(&imp.generics, 0);
            targets(cx, self_ty, &imp.generics, boundary)
                .into_iter()
                .map(|t| (params.clone(), t))
                .collect()
        };
        if implementors.is_empty() {
            continue;
        }
        cx.current
            .borrow_mut()
            .clone_from(&cx.key(&imp.item_meta.name));
        let interface = impl_interface(cx, imp);
        let types = assoc_types(cx, imp);
        let methods =
            |class: Option<&B>| impl_methods(cx, boundary, imp, &calls, Receiver::Itself, class);
        // Each variant class has methods of its own where they name `Self`.
        let of_variants = !blanket && is_union(cx, self_ty, boundary);
        let shared = if of_variants { vec![] } else { methods(None) };
        for (params, target) in implementors {
            if target.any(&mut |t| matches!(t, B::Unknown)) {
                continue;
            }
            // A wrapper the port erases (`Cow<T>` is `T`) would make this a
            // blanket impl over every type; the inner type's own impl serves.
            if let B::Named(n) = &target
                && params.iter().any(|p| &p.name == n)
            {
                continue;
            }
            // An interface can only be implemented for one concrete type.
            if !implements(&target) {
                continue;
            }
            // BAML allows one impl per receiver head, so Rust impls for types
            // that share a BAML type (`AtomicUsize` and `Mutex<T>` are both
            // `Cell`) keep the first.
            if !seen.insert(format!("{interface:?} for {}", head(&target))) {
                // A stand-in serves those of local traits.
                let is_ref = matches!(self_ty.kind(), TyKind::Ref(..));
                if !is_ref && !cx.is_local_trait(imp.impl_trait.id) {
                    cx.hole(format!(
                        "impl {interface} for {target} shadowed by an earlier impl"
                    ));
                }
                continue;
            }
            let methods = if of_variants {
                methods(Some(&target))
            } else {
                shared.clone()
            };
            out.push((
                cx.ns_of(imp.def_id),
                b::Item::Implements {
                    params,
                    interface: interface.clone(),
                    target,
                    types: types.clone(),
                    methods,
                },
            ));
        }
    }
    out.extend(handle_displays(cx, boundary));
    out.extend(copy_texts(cx, boundary));
    out.extend(stand_ins(cx, boundary, &calls));
    out
}

/// `implements baml.ToString` for each type a `Display` accessor formats,
/// so `${x}` formats it as Rust does.
fn handle_displays(cx: &Cx, boundary: &Boundary) -> Vec<(Vec<String>, b::Item)> {
    let display = |id: TypeDeclId| {
        cx.impls_for(id)
            .find(|imp| cx.item_key(imp.impl_trait.id) == "core::fmt::Display")
    };
    cx.accessors
        .borrow()
        .iter()
        .filter(|((_, a), _)| *a == Access::Fmt { debug: false })
        .filter_map(|((t, _), accessor)| {
            let imp = display(t.id)?;
            let ns = cx.ns_of(t.id);
            let targets = match cx.rust_types.borrow().get(t) {
                Some(name) => vec![B::Named(Cx::qualify(&ns, name))],
                None => targets(
                    cx,
                    imp.impl_trait.generics.types.iter().next()?,
                    &imp.generics,
                    boundary,
                ),
            };
            let call = b::Expr::var(Cx::qualify(&ns, accessor))
                .call(vec![b::Expr::var("self"), b::Expr::Bool(false)]);
            let item = move |target| b::Item::Implements {
                params: vec![],
                interface: B::Named("baml.ToString".into()),
                target,
                types: vec![],
                methods: vec![b::Item::Function(b::Function {
                    name: "to_string".into(),
                    params: vec![("self".into(), B::Named("Self".into()))],
                    result: B::String,
                    body: b::Body::Value(vec![], call.clone()),
                })],
            };
            Some(targets.into_iter().map(move |t| (ns.clone(), item(t))))
        })
        .flatten()
        .collect()
}

/// `impl Display` as `implements baml.ToString`, so `${x}` formats through
/// the ported `fmt`. One for a trait object is a function, [`object_text`]:
/// an interface implements no other.
fn display(
    cx: &Cx,
    boundary: &Boundary,
    imp: &charon_lib::ast::TraitImpl,
    seen: &mut std::collections::BTreeSet<String>,
) -> Option<(Vec<String>, Vec<b::Item>)> {
    let self_ty = imp.impl_trait.generics.types.get(TypeVarId::new(0))?;
    if forwards(cx, self_ty) {
        return None;
    }
    let fmt = imp.methods.iter().next()?.skip_binder.id;
    if !emitted(cx, boundary, fmt) {
        return None;
    }
    let object = matches!(self_ty.kind(), TyKind::DynTrait(_));
    let interface = B::Named("baml.ToString".into());
    let params = cx.fn_type_params(&imp.generics, 0);
    let mut targets = cx.quiet(|| targets(cx, self_ty, &imp.generics, boundary));
    // One `implements` is for every use of a class: an impl for a class with
    // parameters must be for all of them.
    let whole = |t: &B| match t {
        B::Named(_) => params.is_empty(),
        B::Apply(_, args) => {
            let mut named = std::collections::BTreeSet::new();
            args.len() == params.len()
                && args.iter().all(|a| {
                    matches!(a, B::Named(n)
                        if params.iter().any(|p| &p.name == n) && named.insert(n))
                })
        }
        _ => false,
    };
    targets.retain(|t| whole(t) && seen.insert(format!("{interface:?} for {}", head(t))));
    if targets.is_empty() {
        return None;
    }
    cx.need(crate::cx::Support::Std);
    let (receiver, alternate) = if object {
        ("this", b::Expr::var("alternate"))
    } else {
        ("self", b::Expr::Bool(false))
    };
    let body = text_of(cx, fmt, receiver, alternate);
    let item = |target| {
        if object {
            return text_function(cx, fmt, target, body.clone());
        }
        b::Item::Implements {
            params: params.clone(),
            interface: interface.clone(),
            target,
            types: vec![],
            methods: vec![b::Item::Function(b::Function {
                name: "to_string".into(),
                params: vec![(receiver.into(), B::Named("Self".into()))],
                result: B::String,
                body: body.clone(),
            })],
        }
    };
    Some((cx.ns_of(fmt), targets.into_iter().map(item).collect()))
}

/// What `fmt` writes of `receiver` to a formatter that is `alternate` or not.
fn text_of(cx: &Cx, fmt: FunDeclId, receiver: &str, alternate: b::Expr) -> b::Body {
    let f = b::Expr::Construct(
        "root.rstd.Formatter".into(),
        vec![],
        vec![
            ("out".into(), b::Expr::String(String::new())),
            ("alternate".into(), alternate),
        ],
    );
    b::Body::Value(
        vec![
            b::Stmt::Let("f".into(), None, f),
            b::Stmt::Eval(
                b::Expr::var(cx.fn_ref(fmt)).call(vec![b::Expr::var(receiver), b::Expr::var("f")]),
            ),
        ],
        b::Expr::var("f").field("out"),
    )
}

/// The function that gives the text `fmt` writes of a `target`, as an
/// accessor that formats a handle does; `body` is [`text_of`] `this`.
fn text_function(cx: &Cx, fmt: FunDeclId, target: B, body: b::Body) -> b::Item {
    b::Item::Function(b::Function {
        name: format!("{}{OBJECT_TEXT}", cx.fn_name(fmt)),
        params: vec![("this".into(), target), ("alternate".into(), B::Bool)],
        result: B::String,
        body,
    })
}

/// What follows the name of a `fmt` in that of the function that gives the
/// text: of an `impl Display for dyn Trait`, or of a copy made of an impl's
/// for a use of a type with parameters.
const OBJECT_TEXT: &str = "_text";

/// The function that gives the text of a value of `r` by the copy of its
/// `Display` impl's `fmt` made for `r` (see [`Cx::shown_by_copy`]).
pub(crate) fn copy_text(cx: &Cx, r: &TypeDeclRef) -> Option<String> {
    let copy = cx.shown_by_copy(r)?;
    Some(format!("{}{OBJECT_TEXT}", cx.fn_ref(copy)))
}

/// The functions [`copy_text`] names, each for a copy that is ported.
fn copy_texts(cx: &Cx, boundary: &Boundary) -> Vec<(Vec<String>, b::Item)> {
    let display = |copy: &FunDeclId| {
        let (of, _) = cx.copy_origins.get(copy)?;
        let d = &cx.k.fun_decls[*copy];
        let FunSource::TraitImpl { trait_ref, .. } = &cx.k.fun_decls[*of].src else {
            return None;
        };
        let ported = cx.item_key(trait_ref.id) == "core::fmt::Display"
            && !boundary.in_rust(*copy)
            && matches!(d.body, Body::Structured(_));
        let target = crate::std_table::peeled(d.signature.inputs.first()?);
        let target = cx.ty(target, &GenericParams::empty());
        let body = text_of(cx, *copy, "this", b::Expr::var("alternate"));
        ported.then(|| (cx.ns_of(*copy), text_function(cx, *copy, target, body)))
    };
    cx.copy_ids.values().filter_map(display).collect()
}

/// The function that gives the text of a `t`, a trait object with an
/// `impl Display for dyn Trait`: it takes the object and whether the format
/// is the alternate one, as an accessor that formats a handle does.
pub(crate) fn object_text(cx: &Cx, t: &Ty, g: &GenericParams) -> Option<String> {
    let TyKind::DynTrait(_) = t.kind() else {
        return None;
    };
    let object = cx.ty(t, g);
    let fmt = cx.k.trait_impls.iter().find_map(|imp| {
        let self_ty = imp.impl_trait.generics.types.get(TypeVarId::new(0))?;
        let found = imp.item_meta.is_local
            && imp.generics.types.is_empty()
            && matches!(self_ty.kind(), TyKind::DynTrait(_))
            && cx.item_key(imp.impl_trait.id) == "core::fmt::Display"
            && cx.ty(self_ty, &imp.generics) == object;
        found.then(|| imp.methods.iter().next())?
    })?;
    Some(format!("{}{OBJECT_TEXT}", cx.fn_ref(fmt.skip_binder.id)))
}

/// Whether `id` has a BAML definition to delegate to.
fn emitted(cx: &Cx, boundary: &Boundary, id: FunDeclId) -> bool {
    boundary.is_bound(id)
        || (!boundary.in_rust(id)
            && cx
                .k
                .fun_decls
                .get(id)
                .is_some_and(|d| matches!(d.body, Body::Structured(_))))
}

/// Whether the interface method that `id` is a body of can call it: one that
/// returns new values does so as the interface declares.
fn callable(cx: &Cx, boundary: &Boundary, id: FunDeclId) -> bool {
    if !emitted(cx, boundary, id) {
        return false;
    }
    let sig = &cx.k.fun_decls[id].signature;
    let found = if boundary.is_bound(id) {
        let found = cx.in_out_params(sig);
        // Its error comes as a value of its own.
        let apart = !found.is_empty() || handed_back(cx, boundary, id).is_some();
        if apart && cx.result_args(&sig.output).is_some() {
            return false;
        }
        found
    } else {
        cx.in_out(id)
    };
    found == cx.method_in_out(id)
}

/// The argument that the `rust function` for `id` hands back, so that it
/// returns nothing itself (see `boundary::returned_param`).
fn handed_back(cx: &Cx, boundary: &Boundary, id: FunDeclId) -> Option<usize> {
    let whole = crate::inst::FnInst::whole(id);
    boundary
        .is_bound(id)
        .then(|| crate::boundary::returned_param(cx, &cx.k.fun_decls[id], &whole))
        .flatten()
}

/// For each `impl<T> Trait for T`, the types the functions of the program
/// use it for, each with the function, in the order they are found.
type BlanketUses = std::collections::BTreeMap<TraitImplId, Vec<(FunDeclId, Ty)>>;

/// One pass over the program for every such impl, not one for each.
fn blanket_uses_of(cx: &Cx) -> BlanketUses {
    let is_blanket = |i: &TraitImplId| {
        let imp = cx.k.trait_impls.get(*i);
        let self_ty = imp.and_then(|imp| imp.impl_trait.generics.types.get(TypeVarId::new(0)));
        self_ty.is_some_and(|t| matches!(t.kind(), TyKind::TypeVar(_)))
    };
    let mut uses = BlanketUses::new();
    for d in &cx.k.fun_decls {
        d.visit_once(|t: &TraitRefKind| {
            if let TraitRefKind::TraitImpl(i) = t
                && is_blanket(&i.id)
                && let Some(t) = i.generics.types.iter().next()
            {
                uses.entry(i.id).or_default().push((d.def_id, t.clone()));
            }
        });
    }
    uses
}

/// What implements the trait of `imp`, an `impl<T: Bound> Trait for T`: BAML
/// has no such impls, so each type that implements the bound and that the
/// program uses as a `Trait` gets one of its own.
fn implementors(
    cx: &Cx,
    boundary: &Boundary,
    imp: &TraitImpl,
    uses: &BlanketUses,
) -> Vec<(Vec<b::TypeParam>, B)> {
    // What BAML has no interface for says nothing about who implements it.
    let bounds = imp.generics.trait_clauses.iter();
    let bounds = bounds.map(|c| c.trait_.skip_binder.id);
    let mut bounds = bounds.filter(|id| cx.is_interface(*id));
    let (Some(bound), None, 1) = (bounds.next(), bounds.next(), imp.generics.types.len()) else {
        return vec![];
    };
    let mut used = std::collections::BTreeSet::new();
    for (f, t) in uses.get(&imp.def_id).into_iter().flatten() {
        used.insert(head(&cx.quiet(|| cx.ty(t, &cx.k.fun_decls[*f].generics))));
    }
    let mut out = vec![];
    for (class, needs) in cx.io_trait(bound).map_or(&[][..], |t| t.classes) {
        let name = format!("root.rstd.{class}");
        out.push(match needs {
            None => (vec![], B::Named(name)),
            Some(needs) => {
                let param = b::TypeParam {
                    name: "R".into(),
                    bounds: vec![B::Named(format!("root.rstd.{needs}"))],
                };
                (vec![param], B::Apply(name, vec![B::Named("R".into())]))
            }
        });
    }
    for i in cx.k.trait_impls.iter() {
        if i.item_meta.is_local
            && i.impl_trait.id == bound
            && let Some(t) = i.impl_trait.generics.types.iter().next()
            && !forwards(cx, t)
        {
            let params = cx.fn_type_params(&i.generics, 0);
            let targets = targets(cx, t, &i.generics, boundary);
            out.extend(targets.into_iter().map(|t| (params.clone(), t)));
        }
    }
    out.retain(|(_, t)| used.contains(&head(t)));
    out
}

/// Whether `self_ty` is an enum that BAML has as a union of more than one
/// class.
fn is_union(cx: &Cx, self_ty: &Ty, boundary: &Boundary) -> bool {
    matches!(self_ty.kind(), TyKind::Adt(r)
        if !boundary.is_bound_type(r.id)
            && matches!(cx.adt(r), Adt::DataEnum(_))
            && matches!(&cx.k.type_decls[r.id].kind,
                charon_lib::ast::TypeDeclKind::Enum(vs) if vs.iter().count() > 1))
}

/// What the interface of `d` declares for its method `m`.
fn declared_method(cx: &Cx, d: &TraitDecl, m: &Binder<TraitMethod>) -> b::Function {
    let tm = &m.skip_binder;
    method(
        cx,
        &MethodSig {
            name: &tm.name.to_string(),
            sig: &after(tm.signature.clone(), &d.generics),
            g: &merged_generics(&d.generics, &m.params),
            names: None,
            receiver: takes_self(&tm.signature).then_some(Receiver::Itself),
            in_out: &cx.declared_in_out(&tm.signature),
            conforms: None,
        },
        MethodBody::Declared,
    )
}

/// Puts `class` in `t` where `declared`, the same type as an interface
/// declares it, has `Self`. Whether that changed `t`.
fn self_to(t: &mut B, declared: &B, class: &B) -> bool {
    if matches!(declared, B::Named(n) if n == "Self") {
        let changed = t != class;
        t.clone_from(class);
        return changed;
    }
    let each = |ts: &mut [B], ds: &[B]| {
        ts.len() == ds.len()
            && ts
                .iter_mut()
                .zip(ds)
                .fold(false, |changed, (t, d)| self_to(t, d, class) | changed)
    };
    match (t, declared) {
        (B::Tuple(ts), B::Tuple(ds)) | (B::Union(ts), B::Union(ds)) => each(ts, ds),
        (B::Apply(n, ts), B::Apply(m, ds)) => n == m && each(ts, ds),
        (B::Array(t), B::Array(d)) | (B::Optional(t), B::Optional(d)) => self_to(t, d, class),
        (B::Map(k, v), B::Map(dk, dv)) => self_to(k, dk, class) | self_to(v, dv, class),
        (B::Function(ps, r), B::Function(dps, dr)) => each(ps, dps) | self_to(r, dr, class),
        _ => false,
    }
}

/// The types an impl's `implements` blocks attach to: a data enum is a
/// union, which can't implement an interface, so each variant class does.
fn targets(cx: &Cx, self_ty: &Ty, g: &GenericParams, boundary: &Boundary) -> Vec<B> {
    if let TyKind::Adt(r) = self_ty.kind()
        && !boundary.is_bound_type(r.id)
        && let Adt::DataEnum(n) = cx.adt(r)
        && let charon_lib::ast::TypeDeclKind::Enum(vs) = &cx.k.type_decls[r.id].kind
    {
        let args = cx.local_type_args(r, g);
        return vs
            .indices()
            .map(|v| {
                let class = cx.variant_class(&n, r.id, v);
                if args.is_empty() {
                    B::Named(class)
                } else {
                    B::Apply(class, args.clone())
                }
            })
            .collect();
    }
    vec![cx.ty(self_ty, g)]
}

/// What the methods of an `implements` block are called on.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Receiver {
    /// A value of the type the impl is for.
    Itself,
    /// A class that holds one as its `value`.
    StandIn,
}

/// The methods of the `implements` block for `imp`.
fn impl_methods(
    cx: &Cx,
    boundary: &Boundary,
    imp: &TraitImpl,
    calls: &impl Fn(FunDeclId) -> MethodBody,
    on: Receiver,
    class: Option<&B>,
) -> Vec<b::Item> {
    let trait_decl = &cx.k.trait_decls[imp.impl_trait.id];
    let mut methods = vec![];
    for (mid, fref) in imp.methods.iter_indexed() {
        let id = fref.skip_binder.id;
        let Some(fd) = cx.k.fun_decls.get(id) else {
            continue;
        };
        if matches!(
            fd.src,
            FunSource::TraitDefault { .. }
                | FunSource::TraitImpl {
                    reuses_default: true,
                    ..
                }
        ) {
            continue;
        }
        let Some(tm) = trait_decl.methods.get(mid) else {
            continue;
        };
        let name = tm.skip_binder.name.to_string();
        let io = cx.io_trait(imp.impl_trait.id);
        if io.is_some_and(|t| !t.methods.contains(&name.as_str())) {
            continue;
        }
        let has_self = takes_self(&tm.skip_binder.signature);
        let names = arg_names(fd, fd.signature.inputs.len());
        let target = callable(cx, boundary, id).then_some(id);
        if target.is_none() {
            cx.hole(format!("impl method {} kept in Rust", cx.item_key(id)));
        }
        let mut body = target.map_or(MethodBody::Hole, calls);
        // BAML does not infer them from an enum, a union of generic classes.
        if let MethodBody::Calls { types, .. } = &mut body
            && matches!(on, Receiver::StandIn)
        {
            let own = cx.fn_type_params(&fd.generics, 0).into_iter();
            *types = own.map(|p| B::Named(p.name)).collect();
        }
        let declared = class.map(|class| (declared_method(cx, trait_decl, tm), class));
        let mut f = method(
            cx,
            &MethodSig {
                name: &name,
                sig: &fd.signature,
                g: &fd.generics,
                names: Some(&names),
                receiver: has_self.then_some(on),
                in_out: &cx.method_in_out(id),
                conforms: declared.as_ref().map(|(declared, class)| Conforms {
                    declared,
                    class,
                    on,
                }),
            },
            body,
        );
        if let B::Throws(t, _) = &f.result {
            f.result = (**t).clone();
        }
        let f = b::Item::Function(f);
        let own = cx.fn_type_params(&fd.generics, imp.generics.types.len());
        methods.push(bounded(own, f));
    }
    methods
}

/// `imp`'s associated types, by name.
fn assoc_types(cx: &Cx, imp: &TraitImpl) -> Vec<(String, B)> {
    let decl = &cx.k.trait_decls[imp.impl_trait.id];
    let named = imp.types.iter_indexed().filter_map(|(aid, t)| {
        let name = decl.types.get(aid)?.skip_binder.name.to_string();
        Some((name, cx.ty(&t.skip_binder.value, &imp.generics)))
    });
    named.collect()
}

/// Whether what `imp` gives for an associated type of the interface can
/// implement the interfaces that must.
fn meets_bounds(cx: &Cx, imp: &TraitImpl, boundary: &Boundary) -> bool {
    let decl = &cx.k.trait_decls[imp.impl_trait.id];
    imp.types.iter_indexed().all(|(aid, t)| {
        decl.types.get(aid).is_none_or(|of| {
            assoc_bounds(cx, decl, aid.index(), &of.skip_binder).is_empty()
                || match cx.ty(&t.skip_binder.value, &imp.generics) {
                    // An enum with one variant is that variant's class.
                    B::Union(ts) if ts.len() == 1 => true,
                    // One with more that takes no types has a name.
                    B::Named(_) if is_union(cx, &t.skip_binder.value, boundary) => false,
                    t => implements(&t),
                }
        })
    })
}

/// The interface `imp` implements, with its type arguments.
fn impl_interface(cx: &Cx, imp: &TraitImpl) -> B {
    let of = &imp.impl_trait;
    let args = of.generics.types.iter().skip(1);
    let args: Vec<B> = args.map(|t| cx.ty(t, &imp.generics)).collect();
    let name = cx.trait_ref_name(of.id);
    if args.is_empty() {
        B::Named(name)
    } else {
        B::Apply(name, args)
    }
}

/// The impls in the order in which they claim the BAML type they are for: one
/// for `&T` has the type of one for `T`, which comes first.
fn by_claim<'k>(cx: &Cx<'k>) -> Vec<&'k TraitImpl> {
    let mut out: Vec<&TraitImpl> = cx.k.trait_impls.iter().collect();
    out.sort_by_key(|i| {
        let of = i.impl_trait.generics.types.iter().next();
        of.is_some_and(|t| matches!(t.kind(), TyKind::Ref(..)))
    });
    out
}

/// For each trait and [`head`] of a BAML type, the impl that its values are
/// dispatched to.
pub(crate) type Dispatched = std::collections::BTreeMap<(TraitDeclId, String), TraitImplId>;

/// Also notes the impls [`Cx::unmet`] is of.
pub(crate) fn dispatched(cx: &Cx, boundary: &Boundary) -> Dispatched {
    let mut out = Dispatched::new();
    let mut unmet = std::collections::BTreeSet::new();
    for imp in by_claim(cx) {
        if !imp.item_meta.is_local || !cx.is_interface(imp.impl_trait.id) {
            continue;
        }
        if !cx.quiet(|| meets_bounds(cx, imp, boundary)) {
            unmet.insert(imp.def_id);
            continue;
        }
        let Some(of) = imp.impl_trait.generics.types.iter().next() else {
            continue;
        };
        if forwards(cx, of) {
            continue;
        }
        if let [t] = cx
            .quiet(|| targets(cx, of, &imp.generics, boundary))
            .as_slice()
            && implements(t)
        {
            let key = (imp.impl_trait.id, head(t));
            out.entry(key).or_insert(imp.def_id);
        }
    }
    *cx.unmet.borrow_mut() = unmet;
    out
}

/// Whether an interface can be implemented for `t`, which takes one type.
fn implements(t: &B) -> bool {
    !matches!(
        t,
        B::Union(_) | B::Optional(_) | B::Tuple(_) | B::Null | B::Void | B::Unknown
    )
}

/// The classes of [`crate::stand_ins`] that calls make.
fn stand_ins(
    cx: &Cx,
    boundary: &Boundary,
    calls: &impl Fn(FunDeclId) -> MethodBody,
) -> Vec<(Vec<String>, b::Item)> {
    let mut out = vec![];
    let ids: Vec<TraitImplId> = cx.stand_ins.borrow().iter().copied().collect();
    for id in ids {
        let imp = &cx.k.trait_impls[id];
        cx.current
            .borrow_mut()
            .clone_from(&cx.key(&imp.item_meta.name));
        let ns = cx.ns_of(id);
        let class = cx.stand_in_class(id);
        let name = class.rsplit('.').next().unwrap_or(&class).to_owned();
        let params = cx.fn_type_params(&imp.generics, 0);
        let Some(of) = imp.impl_trait.generics.types.iter().next() else {
            continue;
        };
        let fields = vec![("value".to_owned(), cx.ty(of, &imp.generics))];
        out.push((
            ns.clone(),
            bounded(params.clone(), b::Item::Class(name, fields)),
        ));
        let target = if params.is_empty() {
            B::Named(class)
        } else {
            let args = params.iter().map(|p| B::Named(p.name.clone())).collect();
            B::Apply(class, args)
        };
        // The interfaces it requires are those of the impls for the same type
        // that it relies on.
        let value = cx.ty(of, &imp.generics);
        let mut work = vec![id];
        let mut seen = std::collections::BTreeSet::new();
        while let Some(id) = work.pop() {
            if !seen.insert(id) {
                continue;
            }
            let imp = &cx.k.trait_impls[id];
            if !cx.is_interface(imp.impl_trait.id) {
                continue;
            }
            work.extend(imp.implied_trait_refs.iter().filter_map(
                |t| match &t.0.skip_binder.kind {
                    TraitRefKind::TraitImpl(r) => {
                        let of = &t.0.skip_binder.trait_decl_ref.generics.types;
                        let of = cx.ty(of.iter().next()?, &imp.generics);
                        (of == value).then_some(r.id)
                    }
                    _ => None,
                },
            ));
            out.push((
                ns.clone(),
                b::Item::Implements {
                    params: params.clone(),
                    interface: impl_interface(cx, imp),
                    target: target.clone(),
                    types: assoc_types(cx, imp),
                    methods: impl_methods(
                        cx,
                        boundary,
                        imp,
                        calls,
                        Receiver::StandIn,
                        Some(&target),
                    ),
                },
            ));
        }
    }
    out
}

/// What an interface or `implements` method's body is.
enum MethodBody {
    /// Forwards to the ported function `name`. When that `throws`, the method
    /// still gives its `Result` as a value.
    Calls {
        name: String,
        /// Its type arguments, where the method's own don't tell them.
        types: Vec<B>,
        throws: bool,
        /// The argument that is its value, when `name` returns nothing for
        /// handing it back.
        gives: Option<usize>,
    },
    /// A method that needs a body but has no ported one.
    Hole,
    /// A method of a variant class that the interface requires and nothing
    /// calls: it takes or gives the enum where the interface says `Self`.
    Unreached,
    /// An interface method without a default.
    Declared,
}

/// What an interface or `implements` method looks like from outside.
struct MethodSig<'a> {
    name: &'a str,
    sig: &'a FunSig,
    g: &'a GenericParams,
    names: Option<&'a [String]>,
    receiver: Option<Receiver>,
    in_out: &'a [usize],
    conforms: Option<Conforms<'a>>,
}

/// For a method of a class that is not the type its impl is for: what makes
/// it conform to the interface, whose `Self` is the class.
#[derive(Clone, Copy)]
struct Conforms<'a> {
    declared: &'a b::Function,
    class: &'a B,
    /// A stand-in, or else a variant of an enum.
    on: Receiver,
}

/// One interface or `implements` method.
fn method(cx: &Cx, of: &MethodSig, kind: MethodBody) -> b::Function {
    let MethodSig {
        name,
        sig,
        g,
        names,
        receiver,
        in_out,
        conforms,
    } = *of;
    let is_self = |t: &B| matches!(t, B::Named(n) if n == "Self");
    // A stand-in holds the value that the impl's own method takes or gives.
    let stands_in = conforms.is_some_and(|c| c.on == Receiver::StandIn);
    let held = |declared: &B| stands_in && is_self(declared);
    // Whether the method has `Self` where its class can't be what the impl's
    // own method takes or gives.
    let mut unfit = false;
    let mut params = vec![];
    let mut args = vec![];
    for (i, t) in sig.inputs.iter().enumerate() {
        let is_receiver = i == 0 && receiver.is_some();
        let n = if is_receiver {
            "self".to_string()
        } else {
            names
                .and_then(|ns| ns.get(i).cloned())
                .unwrap_or_else(|| format!("arg{i}"))
        };
        let mut ty = to_interface_self(cx.ty(t, g));
        let mut arg = b::Expr::var(&n);
        if is_receiver {
            if receiver == Some(Receiver::StandIn) {
                arg = arg.field("value");
            }
        } else if let Some(Conforms {
            declared, class, ..
        }) = conforms
            && let Some((_, declared)) = declared.params.get(i)
        {
            if held(declared) {
                arg = arg.field("value");
                ty.clone_from(class);
            } else {
                unfit |= self_to(&mut ty, declared, class);
            }
        }
        args.push(arg);
        params.push((n, ty));
    }
    let mut result = cx.ret_ty(&sig.output, g);
    if !in_out.is_empty() {
        let news = in_out.iter().map(|i| cx.ty(&sig.inputs[*i], g));
        result = crate::writes::in_out_result(result, news);
    }
    let mut result = to_interface_self(result);
    let mut wraps = None;
    if let Some(Conforms {
        declared, class, ..
    }) = conforms
    {
        let declared = match &declared.result {
            B::Throws(t, _) => t,
            t => t,
        };
        if held(declared) {
            wraps = Some(class);
            result.clone_from(class);
        } else {
            unfit |= self_to(&mut result, declared, class);
        }
    }
    let kind = if !unfit || matches!(kind, MethodBody::Declared) {
        kind
    } else if stands_in {
        cx.hole(format!("stand-in method {name} with `Self` in a type"));
        MethodBody::Hole
    } else {
        // Nothing calls it through the interface: a union is no argument for
        // a bounded type parameter, and a trait object has no method that
        // names `Self`.
        MethodBody::Unreached
    };
    let body = match kind {
        MethodBody::Calls {
            name,
            types,
            throws,
            gives,
        } => {
            let given = gives.map(|i| args[i].clone());
            let mut callee = b::Expr::var(name);
            if !types.is_empty() {
                callee = b::Expr::TypeArgs(Box::new(callee), types);
            }
            let call = callee.call(args);
            let call = match wraps {
                Some(class) => {
                    let (class, types) = match class {
                        B::Apply(class, types) => (class.clone(), types.clone()),
                        class => (class.to_string(), vec![]),
                    };
                    b::Expr::Construct(class, types, vec![("value".to_owned(), call)])
                }
                None => call,
            };
            if let Some(given) = given {
                b::Body::Value(vec![b::Stmt::Eval(call)], given)
            } else if throws {
                b::Body::Value(vec![], caught_result(call))
            } else if result == B::Void {
                b::Body::Block(vec![b::Stmt::Eval(call)])
            } else {
                b::Body::Value(vec![], call)
            }
        }
        MethodBody::Hole => b::Body::Value(
            vec![],
            crate::emit::todo_value(&format!("{name} kept in Rust"), result.clone()),
        ),
        MethodBody::Unreached => {
            let what = format!("{name} of an enum is not called on a variant");
            let panic = b::Expr::var("baml.sys.panic").call(vec![b::Expr::String(what)]);
            b::Body::Value(vec![], panic)
        }
        MethodBody::Declared => b::Body::Declared,
    };
    b::Function {
        name: name.to_string(),
        params,
        result: B::Throws(Box::new(result), Box::new(B::Never)),
        body,
    }
}

/// `call`'s value as an `Ok`, or the error it throws as an `Err`.
fn caught_result(call: b::Expr) -> b::Expr {
    let class = |name: &str, field: &str, value| {
        b::Expr::Construct(name.to_string(), vec![], vec![(field.to_string(), value)])
    };
    b::Expr::Catch(
        Box::new(class("root.Ok", "value", call)),
        b::Catch::Errors,
        "error".into(),
        vec![b::Arm {
            pattern: b::Pattern::Wildcard,
            guard: None,
            body: class("root.Err", "error", b::Expr::var("error")),
        }],
    )
}

fn bounded(params: Vec<b::TypeParam>, item: b::Item) -> b::Item {
    if params.is_empty() {
        item
    } else {
        b::Item::Bounded(params, Box::new(item))
    }
}

/// The BAML names of a function's parameters, from its body's locals.
fn arg_names(d: &FunDecl, n: usize) -> Vec<String> {
    (0..n)
        .map(|i| {
            let rust = match &d.body {
                Body::Structured(body) => body
                    .locals
                    .locals
                    .get(LocalId::new(i + 1))
                    .and_then(|l| l.name.clone()),
                _ => None,
            };
            match rust {
                Some(n) if crate::emit::is_reserved(&n) || n == "self" => format!("{n}_"),
                Some(n) => n,
                None => format!("arg{i}"),
            }
        })
        .collect()
}

fn is_self(t: Option<&Ty>) -> bool {
    matches!(t.map(Ty::kind), Some(TyKind::TypeVar(DeBruijnVar::Free(id))) if id.index() == 0)
}

/// Inside an interface, the implementing type is `Self`.
/// The declared bounds of associated type `t_index`: its own clauses and the
/// trait-level clauses on it, each with the equalities the trait pins on it
/// (`type SerializeTuple: SerializeTuple<Error = Self::Error>`).
fn assoc_bounds(cx: &Cx, d: &TraitDecl, t_index: usize, t: &TraitAssocTy) -> Vec<B> {
    let is_self = |r: &TraitRef| matches!(r.kind, TraitRefKind::SelfId);
    let own = t.implied_clauses.iter().filter_map(|c| {
        cx.bound_pinned(c, &d.generics, |kind| {
            matches!(kind, TraitRefKind::ItemClause { trait_ref, type_id, clause_id, .. }
                if is_self(trait_ref) && type_id.index() == t_index && *clause_id == c.clause_id)
        })
    });
    let on_self =
        d.implied_clauses
            .iter()
            .filter(|c| {
                c.trait_.skip_binder.generics.types.get(TypeVarId::new(0)).is_some_and(
                |s| matches!(s.kind(), TyKind::TraitType(_, aid, _) if aid.index() == t_index),
            )
            })
            .filter_map(|c| {
                cx.bound_pinned(c, &d.generics, |kind| {
                    matches!(kind, TraitRefKind::ParentClause(trait_ref, id, _)
                    if is_self(trait_ref) && *id == c.clause_id)
                })
            });
    own.chain(on_self).collect()
}

fn to_interface_self(t: B) -> B {
    let mut item = b::Item::Alias(String::new(), t);
    item.visit_names(&mut |_, n| {
        if n == "Self_" {
            *n = "Self".into();
        } else if let Some(rest) = n.strip_prefix("Self_.") {
            *n = format!("Self.{rest}");
        }
    });
    let b::Item::Alias(_, t) = item else {
        unreachable!()
    };
    t
}

/// A trait's generics followed by a method's own, which the method's
/// signature refers to as bound variables.
fn merged_generics(trait_g: &GenericParams, method_g: &GenericParams) -> GenericParams {
    let own = after(method_g.clone(), trait_g);
    let mut g = trait_g.clone();
    for mut t in own.types {
        t.index = g.types.next_idx();
        g.types.push(t);
    }
    for mut c in own.trait_clauses {
        c.clause_id = g.trait_clauses.next_idx();
        g.trait_clauses.push(c);
    }
    for c in own.trait_type_constraints {
        g.trait_type_constraints.push(c);
    }
    g
}

/// `x` with the type and clause variables of its method numbered after those
/// of the trait, whose generics are `trait_g`.
fn after<T: TyVisitable>(mut x: T, trait_g: &GenericParams) -> T {
    struct After {
        types: usize,
        clauses: usize,
    }
    impl VarsVisitor for After {
        fn visit_type_var(&mut self, v: TypeDbVar) -> Option<Ty> {
            let DeBruijnVar::Bound(_, id) = v else {
                return None;
            };
            let id = TypeVarId::new(id.index() + self.types);
            Some(TyKind::TypeVar(DeBruijnVar::Free(id)).into_ty())
        }
        fn visit_clause_var(&mut self, v: ClauseDbVar) -> Option<ClauseReplacement> {
            let DeBruijnVar::Bound(_, id) = v else {
                return None;
            };
            let id = TraitClauseId::new(id.index() + self.clauses);
            Some(ClauseReplacement::Var(DeBruijnVar::Free(id)))
        }
    }
    x.visit_vars(&mut After {
        types: trait_g.types.len(),
        clauses: trait_g.trait_clauses.len(),
    });
    x
}

/// Impls on references, `Box`, `Rc` and `Arc` forward to the pointee; BAML
/// has no such wrappers, so the pointee's own impl serves, and a blanket
/// impl on a type parameter has no BAML counterpart.
/// The part of an impl target that BAML's overlap check compares.
pub(crate) fn head(t: &B) -> String {
    match t {
        B::Named(n) | B::Apply(n, _) => n.clone(),
        B::Array(_) => "[]".into(),
        B::Map(..) => "map".into(),
        B::Optional(_) => "?".into(),
        t => format!("{t}"),
    }
}

fn forwards(cx: &Cx, t: &Ty) -> bool {
    match t.kind() {
        TyKind::TypeVar(_) => true,
        TyKind::Ref(_, t, _) => forwards(cx, t),
        TyKind::Adt(r) => matches!(cx.adt(r), Adt::Box | Adt::Shared),
        _ => false,
    }
}
